import assert from "node:assert/strict";
import test from "node:test";

import {
  FlowController,
  formatCacheCountdown,
  formatDurationMs,
  formatMicrosUsd,
  groupRunStages,
  renderFlowNodeDetail,
  renderFlowView,
  resolveInitialHome,
  runProgressPercent,
} from "../flow.js";

const escapeHtml = (value = "") => String(value).replace(/[&<>"']/g, (char) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
})[char]);
const icon = (name) => `<svg data-icon="${name}"></svg>`;
const agentMark = (name) => (name ? `<span class="agent-mark" data-agent="${escapeHtml(name)}"></span>` : "");

test("resolveInitialHome defaults to flow on new installs and home on existing ones", () => {
  assert.equal(resolveInitialHome({ savedHome: null, hasExistingData: false }), "flow");
  assert.equal(resolveInitialHome({ savedHome: null, hasExistingData: true }), "home");
  assert.equal(resolveInitialHome({ savedHome: "flow", hasExistingData: true }), "flow");
  assert.equal(resolveInitialHome({ savedHome: "home", hasExistingData: false }), "home");
  assert.equal(resolveInitialHome({ savedHome: "invalid", hasExistingData: false }), "flow");
});

test("formatters handle micro-dollars, durations, and prompt cache countdowns", () => {
  assert.equal(formatMicrosUsd(0), "");
  assert.equal(formatMicrosUsd(0, { showZero: true }), "$0.00");
  assert.equal(formatMicrosUsd(2500), "<$0.01");
  assert.equal(formatMicrosUsd(680_000), "$0.68");
  assert.equal(formatMicrosUsd(12_345_678), "$12.35");

  assert.equal(formatDurationMs(42_000), "42s");
  assert.equal(formatDurationMs(132_000), "2m 12s");
  assert.equal(formatDurationMs(3_840_000), "1h 04m");
  assert.equal(formatDurationMs(-5), "");

  const now = 1_700_000_000_000;
  const warm = formatCacheCountdown(now + 150_000, 300, now);
  assert.equal(warm.warm, true);
  assert.equal(warm.cooling, false);
  assert.equal(warm.label, "2m 30s");
  assert.equal(warm.pct, 50);

  const cooling = formatCacheCountdown(now + 45_000, 300, now);
  assert.equal(cooling.warm, true);
  assert.equal(cooling.cooling, true);
  assert.equal(cooling.label, "0m 45s");

  const cold = formatCacheCountdown(now - 5_000, 300, now);
  assert.equal(cold.warm, false);
  assert.equal(cold.pct, 0);
});

test("groupRunStages orders DAG levels, detects parallel stages, and survives cycles", () => {
  const stages = groupRunStages([
    { id: "plan", depends_on: [] },
    { id: "code", depends_on: ["plan"] },
    { id: "test", depends_on: ["plan"] },
    { id: "crit", depends_on: ["code", "test"] },
  ]);
  assert.equal(stages.length, 3);
  assert.equal(stages[0].parallel, false);
  assert.deepEqual(stages[0].nodes.map((n) => n.id), ["plan"]);
  assert.equal(stages[1].parallel, true);
  assert.deepEqual(stages[1].nodes.map((n) => n.id), ["code", "test"]);
  assert.equal(stages[2].parallel, false);
  assert.deepEqual(stages[2].nodes.map((n) => n.id), ["crit"]);

  // Cycle and self-reference should not hang or throw.
  const cyclic = groupRunStages([
    { id: "a", depends_on: ["b", "a"] },
    { id: "b", depends_on: ["a"] },
  ]);
  assert.equal(cyclic.flatMap((s) => s.nodes).length, 2);
});

test("FlowController manages watch_flow, flow_state, and incremental session_metrics", () => {
  const ctrl = new FlowController();
  const sent = [];
  const send = (msg) => sent.push(msg);

  assert.equal(ctrl.syncWatch({ connected: true, capable: false, visible: true, send }), "noop");
  assert.equal(sent.length, 0);

  assert.equal(ctrl.syncWatch({ connected: true, capable: true, visible: true, send }), "watch");
  assert.deepEqual(sent, [{ type: "watch_flow" }]);

  // Idempotent when already watching.
  assert.equal(ctrl.syncWatch({ connected: true, capable: true, visible: true, send }), "noop");
  assert.equal(sent.length, 1);

  const now = 1_700_000_000_000;
  ctrl.onFlowState({
    view: {
      attention: [{ id: "ask-1", kind: "approval", title: "Claude", detail: "git push", session_id: "s1" }],
      runs: [{
        id: "run-1",
        task: "Add webhook handler",
        provider: "claude",
        status: "running",
        nodes_done: 1,
        nodes_total: 3,
        cost_micros: 680_000,
        nodes: [
          { id: "n1", title: "Plan", state: "done", depends_on: [], cost_micros: 310_000 },
          { id: "n2", title: "Code", state: "running", depends_on: ["n1"], cost_micros: 280_000 },
          { id: "n3", title: "Test", state: "pending", depends_on: ["n1"], cost_micros: 90_000 },
        ],
      }],
      agents: [{
        session_id: "s1",
        workspace_id: "ws-1",
        title: "Claude Code",
        agent_kind: "claude",
        status: "running",
        finished: false,
        metrics: {
          session_id: "s1",
          workspace_id: "ws-1",
          context_percent: 58,
          context_tokens: 116_000,
          context_limit: 200_000,
          cache_ttl_secs: 300,
          cache_warm: true,
          cache_expires_at_ms: now + 240_000,
          cost_micros: 420_000,
          context_alert: "advisory",
        },
      }],
      queue: [{ id: 1, workspace_id: "ws-1", text: "Run lint", state: "waiting", truncated: false }],
    },
    truncated: false,
  });

  assert.equal(ctrl.loaded, true);
  assert.equal(ctrl.activeRun().id, "run-1");
  assert.equal(ctrl.hasLiveCacheTimer(now), true);
  assert.equal(runProgressPercent(ctrl.activeRun()), 48);

  // Incremental session_metrics updates only metrics without touching runs or attention.
  const changed = ctrl.onSessionMetrics({
    sessions: [{
      session_id: "s1",
      workspace_id: "ws-1",
      context_percent: 64,
      context_tokens: 128_000,
      context_limit: 200_000,
      cache_ttl_secs: 300,
      cache_warm: true,
      cache_expires_at_ms: now + 290_000,
      cost_micros: 510_000,
      context_alert: "advisory",
    }],
    truncated: true,
  });
  assert.equal(changed, true);
  assert.equal(ctrl.view.agents[0].metrics.context_percent, 64);
  assert.equal(ctrl.view.agents[0].metrics.cost_micros, 510_000);
  assert.equal(ctrl.metricsTruncated, true);

  // Leaving Flow sends unwatch_flow.
  assert.equal(ctrl.syncWatch({ connected: true, capable: true, visible: false, send }), "unwatch");
  assert.deepEqual(sent[1], { type: "unwatch_flow" });
});

test("renderFlowView escapes untrusted host strings and stays read-only", () => {
  const ctrl = new FlowController();
  const xss = '<img src=x onerror="alert(1)">';
  ctrl.onFlowState({
    view: {
      attention: [{ id: "a1", kind: "blocked_node", title: xss, detail: xss, run_id: "r1", node_id: "n1" }],
      runs: [{
        id: "r1",
        task: xss,
        provider: "claude",
        status: "running",
        nodes_done: 0,
        nodes_total: 2,
        cost_micros: 150_000,
        nodes: [
          { id: "n1", title: xss, state: "attention", summary: xss, depends_on: [], files_changed: 2, additions: 10, deletions: 3 },
          { id: "n2", title: "Step 2", state: "pending", depends_on: [] },
        ],
      }],
      agents: [{ session_id: "s1", workspace_id: "w1", title: xss, status: "running", finished: false }],
      queue: [{ id: 1, workspace_id: "w1", text: xss, state: "waiting", truncated: true }],
    },
    truncated: true,
  });
  ctrl.selectNode("r1", "n1");

  const html = renderFlowView(ctrl, {
    escapeHtml,
    icon,
    agentMark,
    workspaces: [{ id: "w1", name: xss }],
    hasMetrics: true,
    wide: true,
  });

  assert.doesNotMatch(html, /<img src=x/);
  assert.match(html, /&lt;img src=x onerror=&quot;alert\(1\)&quot;&gt;/);
  assert.match(html, /flow-par/);
  assert.match(html, /flow-node-detail/);
  // Read-only: no E7 FlowStart / FlowControl / ReadFlowDiff controls.
  assert.doesNotMatch(html, /flow_start|flow_control|read_flow_diff|approve_plan/i);

  const detail = renderFlowNodeDetail(ctrl.activeRun(), ctrl.activeRun().nodes[0], { escapeHtml, icon, agentMark });
  assert.doesNotMatch(detail, /<img src=x/);
});

test("onSessionMetrics preserves omitted agents when truncated and clears them when complete", () => {
  const ctrl = new FlowController();
  const now = 1_700_000_000_000;
  ctrl.onFlowState({
    view: {
      attention: [],
      runs: [],
      agents: [
        {
          session_id: "s1",
          workspace_id: "ws-1",
          title: "Claude",
          status: "running",
          finished: false,
          metrics: { session_id: "s1", context_percent: 40, cost_micros: 100_000, cache_expires_at_ms: now + 60_000 },
        },
        {
          session_id: "s2",
          workspace_id: "ws-1",
          title: "Codex",
          status: "running",
          finished: false,
          metrics: { session_id: "s2", context_percent: 72, cost_micros: 350_000, cache_expires_at_ms: now + 90_000 },
        },
      ],
      queue: [],
    },
    truncated: false,
  });

  // Truncated frame with only s1 must keep s2's existing metrics intact.
  const changedTrunc = ctrl.onSessionMetrics({
    sessions: [{ session_id: "s1", context_percent: 45, cost_micros: 120_000 }],
    truncated: true,
  });
  assert.equal(changedTrunc, true);
  assert.equal(ctrl.metricsTruncated, true);
  assert.equal(ctrl.view.agents[0].metrics.context_percent, 45);
  assert.equal(ctrl.view.agents[1].metrics.context_percent, 72);
  assert.equal(ctrl.view.agents[1].metrics.cost_micros, 350_000);

  // Non-truncated frame with only s1 clears omitted s2 metrics.
  const changedFull = ctrl.onSessionMetrics({
    sessions: [{ session_id: "s1", context_percent: 45, cost_micros: 120_000 }],
    truncated: false,
  });
  assert.equal(changedFull, true);
  assert.equal(ctrl.metricsTruncated, false);
  assert.equal(ctrl.view.agents[0].metrics.context_percent, 45);
  assert.equal(ctrl.view.agents[1].metrics, null);
});

test("renderFlowView coerces non-numeric previous-run counts safely", () => {
  const ctrl = new FlowController();
  ctrl.onFlowState({
    view: {
      attention: [],
      runs: [
        { id: "r1", task: "Active run", provider: "claude", status: "running", nodes_done: 1, nodes_total: 2, nodes: [] },
        { id: "r2", task: "Past run", provider: "codex", status: "completed", nodes_done: "<script>", nodes_total: "NaN", nodes: [] },
      ],
      agents: [],
      queue: [],
    },
    truncated: false,
  });
  const html = renderFlowView(ctrl, { escapeHtml, icon, agentMark, workspaces: [], hasMetrics: false, wide: false });
  assert.doesNotMatch(html, /<script>/);
  assert.match(html, /class="session-row run-row"/);
  assert.match(html, /0 de 0/);
});
