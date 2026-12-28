//! Flow runs against real git repositories. A shell script stands in for the agent CLI.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orbit_core::flow::{FlowRunStatus, FlowView};
use orbit_core::worktree_setup::WorktreeSetup;
use orbit_core::{
    AgentKind, NodeOutcome, PlanSubtask, SubtaskRun, SubtaskState, TaskTier, Verdict,
};
use orbit_host::flow_process::OnLine;
use orbit_host::flow_runner::{FlowRunner, Phase, RunnerConfig};
use orbit_host::flow_worktree::{prepare, NodeError, NodeRequest, NodeWorkspace};

/// Temporary folder with a repository in `repo`, removed at the end.
struct Lab {
    base: PathBuf,
    repo: PathBuf,
}

impl Lab {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("orbit-flow-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let lab = Self {
            base: base.canonicalize().unwrap(),
            repo: repo.canonicalize().unwrap(),
        };
        lab.git(&["init", "-q", "-b", "main"]);
        lab.git(&["config", "user.name", "t"]);
        lab.git(&["config", "user.email", "t@t"]);
        lab.write("shared.txt", "original\n");
        lab.write(".gitignore", ".env\n");
        lab.git(&["add", "."]);
        lab.git(&["commit", "-qm", "init"]);
        lab
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.repo.join(rel), text).unwrap();
    }

    fn git_in(&self, dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.repo, args)
    }

    /// Runner in the middle of `plan`, where `script` plays every agent.
    fn start(&self, plan: &str, script: &str) -> FlowRunner {
        let path = self.base.join("plan.json");
        std::fs::write(&path, plan).unwrap();
        let mut flow = FlowRunner::new(self.base.join("history"));
        let cfg = RunnerConfig {
            kind: AgentKind::Claude,
            provider_name: "Claude Code".into(),
            program: "unused".into(),
            cwd: self.repo.clone(),
            fake_plan: Some(path),
            fake_cmd: Some(script.into()),
            manual: None,
            advisor: None,
            vault_context: None,
            linked_vaults: Vec::new(),
            session_env: Vec::new(),
            worktree_setup: WorktreeSetup::default(),
            skip_permissions: false,
        };
        flow.start(cfg, "task".into(), Vec::new());
        flow
    }

    fn run(&self, plan: &str, script: &str) -> FlowRunner {
        let mut flow = self.start(plan, script);
        finish(&mut flow);
        flow
    }

    fn worktree(&self, flow: &FlowRunner, id: &str) -> PathBuf {
        self.base
            .join(".orbit-worktrees")
            .join(flow.run_id())
            .join(id)
    }

    /// The person's own checkout must never change.
    fn assert_checkout_untouched(&self) {
        assert_eq!(self.git(&["status", "--porcelain"]), "");
        assert_eq!(self.git(&["rev-list", "--count", "main"]), "1");
        assert_eq!(self.git(&["rev-parse", "--abbrev-ref", "HEAD"]), "main");
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn finish(flow: &mut FlowRunner) {
    let started = Instant::now();
    while flow.is_active() {
        assert!(started.elapsed() < Duration::from_secs(30), "timed out");
        std::thread::sleep(Duration::from_millis(10));
        flow.poll(Instant::now());
    }
    assert_eq!(flow.phase, Phase::Finished);
}

/// `(id, changes_code, depends_on)`
fn plan(nodes: &[(&str, bool, &[&str])]) -> String {
    let nodes: Vec<_> = nodes
        .iter()
        .map(|(id, code, deps)| {
            serde_json::json!({
                "id": id, "title": format!("Step {id}"), "prompt": format!("task-{id}"),
                "tier": "light", "changes_code": code, "depends_on": deps,
            })
        })
        .collect();
    serde_json::json!({ "subtasks": nodes }).to_string()
}

fn run_of<'a>(flow: &'a FlowRunner, id: &str) -> &'a SubtaskRun {
    flow.runs.iter().find(|r| r.id == id).unwrap()
}

fn outcome<'a>(flow: &'a FlowRunner, id: &str) -> &'a NodeOutcome {
    let run = run_of(flow, id);
    assert_eq!(run.state, SubtaskState::Done, "{id}: {}", run.output_tail);
    run.outcome.as_ref().unwrap()
}

fn commit<'a>(flow: &'a FlowRunner, id: &str) -> &'a str {
    outcome(flow, id).commit.as_deref().unwrap()
}

#[test]
fn single_dependency_starts_from_its_commit_and_receives_its_outcome() {
    let lab = Lab::new();
    let script = r#"
        case "$ORBIT_SUBTASK_ID" in
          1) echo "RAW-LOG-LINE"; echo; echo one > one.txt
             echo '<node_outcome>{"summary":"added one","tests":{"passed":true,"summary":"3 ok"}}</node_outcome>';;
          2) cat one.txt; printf '%s' "$ORBIT_SUBTASK_PROMPT" > "$(git rev-parse --absolute-git-dir)/prompt"
             echo two > two.txt;;
        esac"#;
    let flow = lab.run(&plan(&[("1", true, &[]), ("2", true, &["1"])]), script);

    let first = outcome(&flow, "1");
    assert_eq!(first.summary, "added one");
    assert_eq!(first.tests.as_ref().unwrap().summary, "3 ok");
    assert_eq!(first.files.len(), 1);
    assert_eq!(
        (first.files[0].path.as_str(), first.files[0].additions),
        ("one.txt", 1)
    );
    assert!(!run_of(&flow, "1").output_tail.contains("node_outcome"));

    // The second commit sits right on top of the first and only counts its own file.
    let (one, two) = (commit(&flow, "1"), commit(&flow, "2"));
    assert_eq!(lab.git(&["rev-parse", &format!("{two}^")]), one);
    assert_eq!(outcome(&flow, "2").files[0].path, "two.txt");
    assert_eq!(outcome(&flow, "2").files.len(), 1);
    assert_eq!(lab.git(&["log", "-1", "--format=%s", one]), "Step 1");

    let tree = lab.worktree(&flow, "2");
    let git_dir = lab.git_in(&tree, &["rev-parse", "--absolute-git-dir"]);
    let prompt = std::fs::read_to_string(Path::new(&git_dir).join("prompt")).unwrap();
    assert!(prompt.starts_with("task-2"));
    assert!(prompt.contains("<dependency_outcome node_id=\"1\">"));
    assert!(prompt.contains("added one") && prompt.contains(one));
    assert!(!prompt.contains("RAW-LOG-LINE"));
    lab.assert_checkout_untouched();

    // The outcome is saved with the run.
    let record = flow.to_record().unwrap();
    assert_eq!(
        record.subtasks[0].outcome.as_ref(),
        Some(outcome(&flow, "1"))
    );
    let mut reopened = FlowRunner::new(lab.base.join("other"));
    reopened.open_record(&record, Instant::now());
    assert_eq!(outcome(&reopened, "1").summary, "added one");
}

#[test]
fn clients_follow_a_run_from_planning_to_the_step_that_needs_them() {
    let lab = Lab::new();
    assert_eq!(FlowRunner::new(lab.base.join("other")).flow_summary(), None);
    let mut flow = lab.start(&plan(&[("a", false, &[])]), "sleep 0.3; echo done");
    let planning = flow.flow_summary().unwrap();
    assert_eq!(planning.status, FlowRunStatus::Planning);
    assert_eq!((planning.task.as_str(), planning.nodes.len()), ("task", 0));
    let started = Instant::now();
    while flow.phase == Phase::Planning {
        assert!(started.elapsed() < Duration::from_secs(30), "timed out");
        std::thread::sleep(Duration::from_millis(5));
        flow.poll(Instant::now());
    }
    let running = flow.flow_summary().unwrap();
    assert_eq!(running.status, FlowRunStatus::Running);
    assert_eq!(running.id, planning.id);
    assert_eq!(running.started_at_ms, planning.started_at_ms);
    // Time alone does not change it.
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(flow.flow_summary().unwrap(), running);

    finish(&mut flow);
    let done = flow.flow_summary().unwrap();
    assert_eq!(done.status, FlowRunStatus::Completed);
    assert!(done.finished_at_ms.is_some());
    assert_eq!((done.nodes_done, done.nodes_total), (1, 1));
    assert_eq!(done.nodes[0].summary, "done");
    // It is the run of the history, so a view has it once.
    let view = FlowView::build(Vec::new(), Some(done), &flow.history, vec![], vec![]);
    assert_eq!(view.runs.len(), 1);

    flow.phase = Phase::Error("the planner did not answer".into());
    let failed = flow.flow_summary().unwrap();
    assert_eq!(failed.status, FlowRunStatus::Failed);
    assert_eq!(failed.error.as_deref(), Some("the planner did not answer"));
}

#[test]
fn several_dependencies_are_merged() {
    let lab = Lab::new();
    let script = r#"case "$ORBIT_SUBTASK_ID" in 3) cat 1.txt 2.txt > both.txt;; *) echo "$ORBIT_SUBTASK_ID" > "$ORBIT_SUBTASK_ID.txt";; esac"#;
    let nodes = plan(&[("1", true, &[]), ("2", true, &[]), ("3", true, &["1", "2"])]);
    let flow = lab.run(&nodes, script);
    let third = commit(&flow, "3");
    for id in ["1", "2"] {
        lab.git(&["merge-base", "--is-ancestor", commit(&flow, id), third]);
    }
    assert_eq!(lab.git(&["show", &format!("{third}:both.txt")]), "1\n2");
    // What came from the dependencies is not counted again.
    let files: Vec<_> = outcome(&flow, "3").files.iter().map(|f| &f.path).collect();
    assert_eq!(files, ["both.txt"]);
    lab.assert_checkout_untouched();
}

#[test]
fn merge_conflict_needs_attention_and_continues_once_solved() {
    let lab = Lab::new();
    let script = r#"case "$ORBIT_SUBTASK_ID" in 1|2) echo "$ORBIT_SUBTASK_ID" > shared.txt;; *) echo ran > "$ORBIT_SUBTASK_ID.txt";; esac"#;
    let nodes = plan(&[
        ("1", true, &[]),
        ("2", true, &[]),
        ("3", true, &["1", "2"]),
        ("4", true, &["3"]),
    ]);
    let mut flow = lab.run(&nodes, script);
    let third = run_of(&flow, "3");
    assert_eq!(third.state, SubtaskState::Attention);
    let report = third.outcome.as_ref().unwrap();
    assert_eq!(report.verdict, Some(Verdict::Blocked));
    assert_eq!(report.files[0].path, "shared.txt");
    assert!(third.output_tail.contains("shared.txt"));
    assert_eq!(run_of(&flow, "4").state, SubtaskState::Skipped);

    // The merge was aborted, the agent did not run and both commits are intact.
    let tree = lab.worktree(&flow, "3");
    assert_eq!(lab.git_in(&tree, &["status", "--porcelain"]), "");
    assert_eq!(
        lab.git_in(&tree, &["rev-parse", "HEAD"]),
        commit(&flow, "1")
    );
    assert!(!tree.join("3.txt").exists());

    // The person solves it in that worktree and runs the step again.
    let second = commit(&flow, "2").to_string();
    let merge = Command::new("git")
        .args(["merge", "--no-edit", &second])
        .current_dir(&tree)
        .output()
        .unwrap();
    assert!(!merge.status.success());
    std::fs::write(tree.join("shared.txt"), "1 and 2\n").unwrap();
    lab.git_in(&tree, &["commit", "-qam", "solve"]);
    flow.rerun_node("3");
    finish(&mut flow);
    assert!(flow.runs.iter().all(|r| r.state == SubtaskState::Done));
    let last = commit(&flow, "4");
    assert_eq!(lab.git(&["show", &format!("{last}:shared.txt")]), "1 and 2");
    assert_eq!(lab.git(&["show", &format!("{last}:3.txt")]), "ran");
    lab.assert_checkout_untouched();
}

#[test]
fn review_runs_detached_at_the_commit_and_the_fix_builds_on_it() {
    let lab = Lab::new();
    let script = r#"
        case "$ORBIT_SUBTASK_ID" in
          code) echo v1 > code.txt;;
          review) git rev-parse HEAD; git symbolic-ref -q HEAD || echo DETACHED; cat code.txt
             echo '<node_outcome>{"summary":"needs work","verdict":"changes_requested"}</node_outcome>';;
          fix) echo v2 >> code.txt;;
        esac"#;
    let nodes = plan(&[
        ("code", true, &[]),
        ("review", false, &["code"]),
        ("fix", true, &["review"]),
    ]);
    let flow = lab.run(&nodes, script);
    let code = commit(&flow, "code");
    let review = outcome(&flow, "review");
    let seen = &run_of(&flow, "review").output_tail;
    assert!(seen.contains(code) && seen.contains("DETACHED") && seen.contains("v1"));
    assert_eq!(review.verdict, Some(Verdict::ChangesRequested));
    assert_eq!(review.commit, None);
    // Nothing was left in the review checkout, so it is gone.
    assert!(!lab.worktree(&flow, "review").exists());
    assert_eq!(
        lab.git(&["rev-parse", &format!("{}^", commit(&flow, "fix"))]),
        code
    );
    lab.assert_checkout_untouched();
}

#[test]
fn copied_files_stay_out_of_the_commit() {
    let lab = Lab::new();
    lab.write(".env", "TOKEN=1\n");
    // The agent stops ignoring the file, so a plain `git add -A` would take it.
    let script = "test -f .env && : > .gitignore && echo code > code.txt";
    let flow = lab.run(&plan(&[("1", true, &[])]), script);
    let files = lab.git(&["ls-tree", "--name-only", commit(&flow, "1")]);
    assert_eq!(files, ".gitignore\ncode.txt\nshared.txt");
    assert!(lab.worktree(&flow, "1").join(".env").exists());
}

#[test]
fn secrets_block_the_commit_and_the_dependents() {
    let key = format!("sk-{}", "a1".repeat(12));
    let cases = [
        // A secret in a normal file, a credential file, and both committed by the agent itself.
        (format!("echo 'k = \"{key}\"' > a.rs"), "a.rs:1"),
        ("echo x > .env.production".to_string(), ".env.production"),
        (
            format!("echo '{key}' > b.txt; git add b.txt; git commit -qm x; echo clean > b.txt"),
            "b.txt:1",
        ),
        ("git add -f .env; git commit -qm x".to_string(), ".env"),
        (
            format!("git config color.diff always; echo 'k = \"{key}\"' > c.rs"),
            "c.rs:1",
        ),
        (
            "git checkout -qb side; git add -f .env; git commit -qm side; git checkout -q -; git merge --no-ff -qm m side".to_string(),
            ".env",
        ),
        (
            format!("git checkout -qb side; echo 'k = \"{key}\"' > m.rs; git add m.rs; git commit -qm side; git checkout -q -; git merge --no-ff -qm m side"),
            "m.rs:1",
        ),
        // Introduced by the merge commit itself, so only its first-parent diff shows it.
        (
            "git checkout -qb side; echo s > s.txt; git add s.txt; git commit -qm side; git checkout -q -; git merge --no-ff --no-commit -q side; git add -f .env; git commit -qm m".to_string(),
            ".env",
        ),
        (
            format!("git checkout -qb side; echo s > s.txt; git add s.txt; git commit -qm side; git checkout -q -; git merge --no-ff --no-commit -q side; echo 'k = \"{key}\"' > e.rs; git add e.rs; git commit -qm m; echo clean > e.rs"),
            "e.rs:1",
        ),
    ];
    for (script, place) in cases {
        let lab = Lab::new();
        lab.write(".env", "TOKEN=1\n");
        let nodes = plan(&[("1", true, &[]), ("2", true, &["1"])]);
        let flow = lab.run(&nodes, &script);
        let run = run_of(&flow, "1");
        assert_eq!(run.state, SubtaskState::Failed, "{script}");
        assert!(run.outcome.is_none());
        assert!(run.output_tail.contains("may expose secrets"));
        assert!(run.output_tail.contains(place), "{}", run.output_tail);
        assert!(!run.output_tail.contains(&key));
        assert_eq!(run_of(&flow, "2").state, SubtaskState::Skipped);
        // Nothing stays staged; the work is still in the worktree.
        let tree = lab.worktree(&flow, "1");
        assert_eq!(lab.git_in(&tree, &["diff", "--cached", "--name-only"]), "");
        lab.assert_checkout_untouched();
    }
}

#[test]
fn worktree_failure_fails_the_node_and_spares_the_project() {
    let lab = Lab::new();
    let blocker = lab.base.join(".orbit-worktrees");
    std::fs::write(&blocker, "not a folder").unwrap();
    let nodes = plan(&[("1", true, &[]), ("2", false, &["1"])]);
    let mut flow = lab.run(&nodes, "echo ran > ran.txt");
    let run = run_of(&flow, "1");
    assert_eq!(run.state, SubtaskState::Failed);
    assert!(run
        .output_tail
        .contains("Could not prepare the git worktree"));
    assert_eq!(run_of(&flow, "2").state, SubtaskState::Skipped);
    assert!(!lab.repo.join("ran.txt").exists());
    lab.assert_checkout_untouched();

    // With the cause gone, the same step can run.
    std::fs::remove_file(&blocker).unwrap();
    flow.rerun_node("1");
    finish(&mut flow);
    assert!(outcome(&flow, "1").commit.is_some());
}

#[test]
fn several_code_nodes_outside_git_fail_instead_of_sharing_the_folder() {
    let lab = Lab::new();
    std::fs::remove_dir_all(lab.repo.join(".git")).unwrap();
    let flow = lab.run(
        &plan(&[("1", true, &[]), ("2", true, &[])]),
        "echo ran > ran.txt",
    );
    assert!(flow.runs.iter().all(|r| r.state == SubtaskState::Failed));
    assert!(run_of(&flow, "1")
        .output_tail
        .contains("not a git repository"));
    assert!(!lab.repo.join("ran.txt").exists());
    // A plan with one step has nothing to be isolated from.
    let flow = lab.run(&plan(&[("1", true, &[])]), "echo ran > ran.txt");
    assert_eq!(outcome(&flow, "1").commit, None);
    assert!(lab.repo.join("ran.txt").exists());
}

#[test]
fn a_node_without_changes_hands_over_no_commit() {
    let lab = Lab::new();
    let nodes = plan(&[("1", true, &[]), ("2", true, &["1"])]);
    let script = r#"[ "$ORBIT_SUBTASK_ID" = 1 ] || echo x > x.txt"#;
    let flow = lab.run(&nodes, script);
    assert_eq!(outcome(&flow, "1").commit, None);
    assert!(outcome(&flow, "1").files.is_empty());
    let parent = lab.git(&["rev-parse", &format!("{}^", commit(&flow, "2"))]);
    assert_eq!(parent, lab.git(&["rev-parse", "main"]));
}

#[test]
fn a_failing_commit_hook_fails_the_node() {
    use std::os::unix::fs::PermissionsExt as _;
    let lab = Lab::new();
    let hook = lab.repo.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho lint broke >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let flow = lab.run(&plan(&[("1", true, &[])]), "echo x > x.txt");
    let run = run_of(&flow, "1");
    assert_eq!(run.state, SubtaskState::Failed);
    assert!(run.output_tail.contains("could not commit"));
    assert!(run.output_tail.contains("lint broke"));
    assert!(lab.worktree(&flow, "1").join("x.txt").exists());
}

#[test]
fn setup_runs_once_and_again_after_an_interruption() {
    let lab = Lab::new();
    lab.write(".env", "A=1");
    let setup = WorktreeSetup {
        copy: None,
        command: "echo ready > setup.txt && echo setup-ran".into(),
    };
    let node = |id: &str, changes_code| PlanSubtask {
        id: id.into(),
        title: String::new(),
        prompt: "p".into(),
        tier: TaskTier::Light,
        reason: String::new(),
        depends_on: Vec::new(),
        changes_code,
    };
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let on_line: OnLine = Arc::new(move |_, s| sink.lock().unwrap().push(s));
    let cancel = AtomicBool::new(false);
    let start = |node: &PlanSubtask| -> Result<NodeWorkspace, NodeError> {
        let request = NodeRequest {
            run_id: "run1",
            node,
            commits: &[],
            multi_node: true,
        };
        prepare(&lab.repo, &setup, &request, &cancel, &on_line)
    };
    let count = |text: &str| {
        let lines = lines.lock().unwrap();
        lines.iter().filter(|l| *l == text).count()
    };

    let first = start(&node("s1", true)).unwrap();
    assert_eq!(first.cwd, lab.base.join(".orbit-worktrees/run1/s1"));
    assert_eq!(
        std::fs::read_to_string(first.cwd.join(".env")).unwrap(),
        "A=1"
    );
    assert!(first.cwd.join("setup.txt").exists() && !lab.repo.join("setup.txt").exists());
    // A rerun keeps the worktree, its base and the list of copied files.
    assert_eq!(start(&node("s1", true)).unwrap(), first);
    assert_eq!((count("setup-ran"), count("copied: .env")), (1, 1));
    // Read-only and independent of code: the project folder itself.
    let shared = start(&node("s2", false)).unwrap();
    assert_eq!((shared.cwd, shared.worktree), (lab.repo.clone(), None));

    // Interrupted during the setup: prepared again, once.
    cancel.store(true, Ordering::SeqCst);
    let third = start(&node("s3", true)).unwrap().cwd;
    assert!(!third.join("setup.txt").exists());
    cancel.store(false, Ordering::SeqCst);
    start(&node("s3", true)).unwrap();
    assert!(third.join("setup.txt").exists());
    std::fs::remove_file(third.join("setup.txt")).unwrap();
    start(&node("s3", true)).unwrap();
    assert!(!third.join("setup.txt").exists());

    // The branch exists but its worktree is gone: an error, never the project folder.
    std::fs::remove_dir_all(&first.cwd).unwrap();
    lab.git(&["worktree", "prune"]);
    assert!(matches!(
        start(&node("s1", true)),
        Err(NodeError::Failed(_))
    ));
}
