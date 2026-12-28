use super::*;
use crate::agent_usage::TokenUsage;
use crate::orchestrator_advisor::Usage;
use crate::orchestrator_history::AdvisorRunRecord;
use crate::{FileStat, NodeOutcome, TaskTier, TestResult};

fn at(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(1_700_000_000_000 + ms).unwrap()
}

fn node(id: &str, state: SubtaskState) -> SubtaskRecord {
    SubtaskRecord {
        id: id.into(),
        title: format!("Step {id}"),
        tier: TaskTier::Light,
        model: "sonnet".into(),
        changes_code: true,
        state,
        output_tail: Some("raw log".into()),
        duration_ms: Some(1200),
        start_ms: Some(0),
        depends_on: Vec::new(),
        reason: String::new(),
        provider: None,
        usage: None,
        outcome: None,
        role: None,
        reviews: None,
        review_rounds: 0,
    }
}

fn record(id: &str, started_at: &str, subtasks: Vec<SubtaskRecord>) -> OrchestratorRunRecord {
    OrchestratorRunRecord {
        id: id.into(),
        task: format!("Task {id}"),
        provider: "claude".into(),
        started_at: started_at.into(),
        finished_at: Some("2026-12-28T10:05:00-03:00".into()),
        summary: None,
        subtasks,
        stopped: false,
        advisor: None,
    }
}

fn agent(id: &str, status: RemoteAgentStatus) -> FlowAgentSummary {
    FlowAgentSummary {
        session_id: id.into(),
        workspace_id: "w".into(),
        title: format!("Agent {id}"),
        agent_kind: Some("claude".into()),
        status,
        finished: false,
        metrics: None,
    }
}

fn ask(id: &str, session: &str, kind: AskKind) -> FlowAttentionItem {
    let ask = RemoteAsk {
        kind,
        tab: "Tab".into(),
        wants: "wants to run a command".into(),
        subject: "npm test".into(),
        detail: String::new(),
        cut: false,
        questions: Vec::new(),
    };
    FlowAttentionItem::from_ask(id, session, "fallback", Some(&ask))
}

fn queued(id: u64, state: &str, text: &str) -> RemoteQueueTask {
    RemoteQueueTask {
        id,
        workspace_id: "w".into(),
        text: text.into(),
        truncated: false,
        target: Some("t".into()),
        state: state.into(),
        session_id: None,
        started_at: None,
        finished_at: None,
    }
}

#[test]
fn dollars_become_whole_micros() {
    assert_eq!(usd_to_micros(1.0), 1_000_000);
    assert_eq!(usd_to_micros(0.1 + 0.2), 300_000);
    assert_eq!(usd_to_micros(0.000_001), 1);
    assert_eq!(usd_to_micros(0.000_000_4), 0);
    assert_eq!(usd_to_micros(0.000_000_6), 1);
    for nothing in [0.0, -0.0, -3.5, f64::NAN, f64::NEG_INFINITY] {
        assert_eq!(usd_to_micros(nothing), 0, "{nothing}");
    }
    assert_eq!(usd_to_micros(f64::INFINITY), u64::MAX);
    assert_eq!(usd_to_micros(f64::MAX), u64::MAX);
}

#[test]
fn a_run_carries_what_its_steps_reported() {
    let mut done = node("a", SubtaskState::Done);
    done.usage = Some(Usage {
        input_tokens: 10,
        output_tokens: 5,
        cost_usd: Some(0.25),
    });
    done.outcome = Some(NodeOutcome {
        summary: "Parser fixed".into(),
        verdict: Some(Verdict::Approved),
        files: vec![
            FileStat {
                path: "a.rs".into(),
                additions: 3,
                deletions: 1,
            },
            FileStat {
                path: "b.rs".into(),
                additions: 4,
                deletions: 0,
            },
        ],
        tests: Some(TestResult {
            passed: true,
            summary: "12 passed".into(),
        }),
        commit: Some("abc123".into()),
    });
    let mut rec = record(
        "r",
        "2026-12-28T10:00:00-03:00",
        vec![done, node("b", SubtaskState::Failed)],
    );
    let run = FlowRunSummary::from(&rec);
    assert_eq!(run.status, FlowRunStatus::Failed);
    assert_eq!((run.nodes_done, run.nodes_total), (1, 2));
    assert_eq!(run.cost_micros, 250_000);
    assert_eq!(
        run.finished_at_ms.unwrap() - run.started_at_ms.unwrap(),
        300_000
    );
    let first = &run.nodes[0];
    assert_eq!(first.summary, "Parser fixed");
    assert_eq!(first.verdict, Some(Verdict::Approved));
    assert_eq!(
        (first.files_changed, first.additions, first.deletions),
        (2, 7, 1)
    );
    assert_eq!(first.tests_passed, Some(true));
    assert_eq!(first.commit.as_deref(), Some("abc123"));
    // Raw logs never leave the host.
    assert!(!serde_json::to_string(&run).unwrap().contains("raw log"));

    // The planner and the advisor count too.
    let usage = |usd| Usage {
        cost_usd: Some(usd),
        ..Usage::default()
    };
    rec.advisor = Some(AdvisorRunRecord {
        limit: 3,
        calls: Vec::new(),
        executor_usage: usage(0.5),
        advisor_usage: usage(1.0),
    });
    assert_eq!(FlowRunSummary::from(&rec).cost_micros, 1_500_000);

    // A record written while the run goes on has a finish time that means nothing.
    let live = FlowRunSummary::from(&rec).at(FlowRunStatus::Running);
    assert_eq!(live.finished_at_ms, None);
}

#[test]
fn metrics_come_from_the_usage_the_cache_and_the_context_level() {
    let usage = SessionUsage {
        totals: TokenUsage {
            cache_creation: 900,
            cache_creation_1h: 600,
            ..TokenUsage::default()
        },
        responses: 1,
        last_prompt: 130_000,
        context_window: Some(200_000),
        cache: Some(CacheState {
            ttl_secs: 300,
            last_activity: at(0),
            cached_tokens: 120_000,
        }),
        ..SessionUsage::default()
    };
    let read = |now| {
        SessionMetrics::new("s", "w", Some("claude"))
            .with_usage(&usage, 60, now)
            .with_cost_usd(Some(1.5))
    };
    let warm = read(at(1000));
    assert_eq!(
        warm,
        SessionMetrics {
            session_id: "s".into(),
            workspace_id: "w".into(),
            agent_kind: Some("claude".into()),
            context_percent: Some(65),
            context_tokens: 130_000,
            context_limit: 200_000,
            cache_ttl_secs: Some(300),
            cache_warm: true,
            cache_expires_at_ms: Some(1_700_000_300_000),
            cached_tokens: 120_000,
            cache_creation_5m_tokens: 300,
            cache_creation_1h_tokens: 600,
            cost_micros: 1_500_000,
            context_alert: Some(ContextAlertLevel::Advisory),
        }
    );
    // Time alone changes nothing until the cache expires.
    assert_eq!(read(at(200_000)), warm);
    let cold = read(at(300_000));
    assert!(!cold.cache_warm);
    assert_eq!(cold.cache_expires_at_ms, warm.cache_expires_at_ms);

    assert_eq!(ContextAlertLevel::of(ContextHealth::Healthy), None);
    let nothing =
        SessionMetrics::new("s", "w", None).with_usage(&SessionUsage::default(), 60, at(0));
    assert_eq!(nothing, SessionMetrics::new("s", "w", None));
}

#[test]
fn attention_lists_each_problem_once_and_the_urgent_ones_first() {
    let mut blocked = node("b", SubtaskState::Attention);
    blocked.outcome = Some(NodeOutcome {
        summary: "Merge conflict".into(),
        ..NodeOutcome::default()
    });
    let current = record("now", "2026-12-28T12:00:00Z", vec![blocked.clone()]);
    let old = record("old", "2026-12-27T12:00:00Z", vec![blocked]);
    let mut free = agent("free", RemoteAgentStatus::AwaitingInput);
    free.finished = true;
    let agents = vec![
        agent("asks", RemoteAgentStatus::AwaitingApproval),
        agent("waits", RemoteAgentStatus::AwaitingInput),
        agent("works", RemoteAgentStatus::Running),
        free,
    ];
    let asks = vec![
        ask("2", "asks", AskKind::Question),
        ask("3", "asks", AskKind::Tool),
        ask("1", "asks", AskKind::Tool),
    ];
    let view = FlowView::build(asks, Some((&current).into()), &[old], agents, Vec::new());
    let ids: Vec<&str> = view.attention.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["1", "3", "2", "node:now:b", "agent:waits"]);
    assert_eq!(view.attention[0].detail, "npm test");
    assert_eq!(view.attention[3].detail, "Merge conflict");

    let review = FlowRunSummary::from(&current).at(FlowRunStatus::Review);
    let view = FlowView::build(Vec::new(), Some(review), &[], Vec::new(), Vec::new());
    assert_eq!(view.attention.len(), 1);
    assert_eq!(view.attention[0].kind, FlowAttentionKind::RunPlan);
}

#[test]
fn runs_have_one_order_whatever_the_input() {
    let mut history: Vec<OrchestratorRunRecord> = (0..30)
        .map(|n| record(&format!("r{n:02}"), "2026-12-28T10:00:00Z", Vec::new()))
        .collect();
    // The same instant in another offset, a newer one and one that cannot be read.
    history[3].started_at = "2026-12-28T07:00:00-03:00".into();
    history[5].started_at = "2026-12-28T11:00:00Z".into();
    history[7].started_at = "?".into();
    let live = FlowRunSummary::without_plan("r09", "Plan it", "claude", "2026-12-01T00:00:00Z");
    let build = |history: &[OrchestratorRunRecord]| {
        FlowView::build(
            Vec::new(),
            Some(live.clone()),
            history,
            Vec::new(),
            Vec::new(),
        )
    };
    let view = build(&history);
    history.reverse();
    assert_eq!(view, build(&history));
    history.swap(2, 20);
    assert_eq!(view, build(&history));

    assert_eq!(view.runs.len(), MAX_FLOW_RUNS);
    let ids: Vec<&str> = view.runs.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids[..4], ["r09", "r05", "r29", "r28"]);
    assert_eq!(ids.iter().filter(|id| **id == "r09").count(), 1);
}

#[test]
fn the_queue_shows_what_is_not_done() {
    let states: Vec<_> = ["waiting", "running", "done", "stopped", "later"]
        .iter()
        .map(|state| FlowQueueItem::from_task(&queued(1, state, "x")).map(|item| item.state))
        .collect();
    assert_eq!(
        states,
        [
            Some(FlowQueueState::Waiting),
            Some(FlowQueueState::Running),
            None,
            Some(FlowQueueState::Stopped),
            None
        ]
    );
    let long = FlowQueueItem::from_task(&queued(1, "waiting", &"é".repeat(5000))).unwrap();
    assert!(long.truncated && long.text.len() <= MAX_TEXT);
}

#[test]
fn a_view_survives_the_wire_and_newer_or_older_peers() {
    let mut with_metrics = agent("s", RemoteAgentStatus::Running);
    with_metrics.metrics = Some(SessionMetrics::new("s", "w", Some("claude")));
    let run = record(
        "r",
        "2026-12-28T10:00:00Z",
        vec![node("a", SubtaskState::Done)],
    );
    let view = FlowView::build(
        vec![ask("1", "s", AskKind::Plan)],
        None,
        &[run],
        vec![with_metrics],
        vec![FlowQueueItem::from_task(&queued(7, "waiting", "next")).unwrap()],
    );
    let json = serde_json::to_string(&view).unwrap();
    assert_eq!(serde_json::from_str::<FlowView>(&json).unwrap(), view);

    assert_eq!(
        serde_json::from_str::<FlowView>("{}").unwrap(),
        FlowView::default()
    );
    let newer = r#"{"attention":[{"id":"1","kind":"hologram"}],
        "runs":[{"id":"r","status":"paused","nodes":[{"id":"n","state":"dreaming","verdict":"maybe"}]}],
        "agents":[{"session_id":"s","status":"hibernating","metrics":{"context_alert":"purple","mood":1}}],
        "queue":[{"id":1,"state":"flying"}],"weather":"sunny"}"#;
    let view: FlowView = serde_json::from_str(newer).unwrap();
    assert_eq!(view.attention[0].kind, FlowAttentionKind::Unknown);
    assert_eq!(view.runs[0].status, FlowRunStatus::Unknown);
    assert_eq!(view.runs[0].nodes[0].state, FlowNodeState::Unknown);
    assert_eq!(view.runs[0].nodes[0].verdict, None);
    assert_eq!(view.agents[0].status, RemoteAgentStatus::Idle);
    let metrics = view.agents[0].metrics.as_ref().unwrap();
    assert_eq!(metrics.context_alert, Some(ContextAlertLevel::Unknown));
    assert_eq!(view.queue[0].state, FlowQueueState::Unknown);
}

#[test]
fn only_a_change_of_metrics_counts_as_one() {
    let mut one = FlowView {
        agents: vec![agent("s", RemoteAgentStatus::Running)],
        ..FlowView::default()
    };
    let base = one.clone();
    assert!(!base.differs_only_in_metrics(&one));
    one.agents[0].metrics = Some(SessionMetrics::new("s", "w", None));
    assert!(base.differs_only_in_metrics(&one));
    assert_eq!(one.session_metrics().len(), 1);
    one.agents[0].status = RemoteAgentStatus::Done;
    assert!(!base.differs_only_in_metrics(&one));
}

/// Texts that take the most room in JSON or that must not be cut in the middle.
fn huge(runs: usize, nodes: usize, others: usize) -> FlowView {
    let text = "\u{1}\"ção 🚀\n".repeat(200);
    let nodes: Vec<FlowNodeSummary> = (0..nodes)
        .map(|n| FlowNodeSummary {
            id: format!("n{n}"),
            title: text.clone(),
            summary: text.clone(),
            ..FlowNodeSummary::default()
        })
        .collect();
    FlowView {
        attention: (0..others)
            .map(|n| FlowAttentionItem {
                id: format!("a{n}"),
                detail: text.clone(),
                ..FlowAttentionItem::default()
            })
            .collect(),
        runs: (0..runs)
            .map(|n| FlowRunSummary {
                id: format!("r{n}"),
                task: text.clone(),
                nodes_total: nodes.len() as u32,
                nodes: nodes.clone(),
                ..FlowRunSummary::default()
            })
            .collect(),
        agents: (0..others)
            .map(|n| FlowAgentSummary {
                title: text.clone(),
                ..agent(&n.to_string(), RemoteAgentStatus::Running)
            })
            .collect(),
        queue: (0..others)
            .map(|n| FlowQueueItem {
                id: n as u64,
                text: text.clone(),
                ..FlowQueueItem::default()
            })
            .collect(),
    }
}

#[test]
fn a_huge_view_is_cut_the_same_way_every_time() {
    for (runs, nodes, others) in [(20, 3, 2), (20, 12, 5), (1, 300, 0), (8, 10, 900)] {
        let view = huge(runs, nodes, others);
        let (fitted, truncated) = view.fit_bytes(MAX_FLOW_STATE_BYTES);
        let size = serde_json::to_vec(&fitted).unwrap().len();
        assert!(truncated);
        assert!(size <= MAX_FLOW_STATE_BYTES, "{size}");
        assert_eq!(view.fit_bytes(MAX_FLOW_STATE_BYTES).0, fitted);
        // Nothing disappears from the view altogether, and it says how large each run was.
        assert_eq!(fitted.attention.is_empty(), others == 0);
        assert_eq!(fitted.queue.is_empty(), others == 0);
        assert!(!fitted.runs.is_empty());
        assert_eq!(fitted.runs[0].nodes_total, nodes as u32);
        assert!(fitted.queue.iter().all(|item| item.truncated));
        // What is left fits as it is.
        assert_eq!(fitted.fit_bytes(MAX_FLOW_STATE_BYTES), (fitted, false));
    }
}

#[test]
fn any_budget_is_respected_down_to_an_empty_view() {
    let view = huge(3, 3, 3);
    let empty = json_len(&FlowView::default());
    assert!(empty < 64);
    for max in (empty..20_000).step_by(997) {
        let (fitted, _) = view.fit_bytes(max);
        assert!(json_len(&fitted) <= max, "{max}");
    }
    assert_eq!(view.fit_bytes(0), (FlowView::default(), true));
    assert_eq!(
        FlowView::default().fit_bytes(empty),
        (FlowView::default(), false)
    );
}
