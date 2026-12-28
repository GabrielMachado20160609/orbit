import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

import { EN } from "../en.js";
import {
  buildStartPayload,
  canRerunNode,
  FlowControl,
  flowErrorText,
  MAX_TASK_BYTES,
  parseUnifiedDiff,
  REPLY_TIMEOUT_MS,
  usdToMicros,
} from "../flow-control.js";
import { FlowController, renderFlowView } from "../flow.js";

const escapeHtml = (value = "") => String(value).replace(/[&<>"']/g, (char) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
})[char]);
const icon = (name) => `<svg data-icon="${name}"></svg>`;
const agentMark = () => "";
const tools = { escapeHtml, icon };

function setup() {
  const sent = [];
  const timers = [];
  let id = 0;
  let changes = 0;
  const control = new FlowControl({
    newId: () => `req-${++id}`,
    schedule: (fn, ms) => timers.push({ fn, ms }),
    onChange: () => { changes += 1; },
  });
  return {
    control,
    sent,
    timers,
    send: (message) => sent.push(message),
    changes: () => changes,
    fire: () => timers.splice(0).forEach((timer) => timer.fn()),
  };
}

const reviewRun = {
  id: "run-1",
  task: "Add webhook",
  provider: "claude",
  status: "review",
  nodes_done: 0,
  nodes_total: 2,
  nodes: [
    { id: "a", title: "Plan", state: "pending", depends_on: [] },
    { id: "b", title: "Code", state: "pending", depends_on: ["a"] },
  ],
};

test("usdToMicros converts dollars to integer micro-dollars without floating point", () => {
  assert.equal(usdToMicros(""), null);
  assert.equal(usdToMicros("2"), 2_000_000);
  assert.equal(usdToMicros("0.1"), 100_000);
  assert.equal(usdToMicros("1.234567"), 1_234_567);
  assert.equal(usdToMicros(".5"), 500_000);
  assert.equal(usdToMicros("2,50"), 2_500_000);
  assert.equal(usdToMicros("19.99"), 19_990_000);
  for (const bad of ["0", "-1", "abc", "1.2345678", "1,000", "1e3", ".", "$5", "99999999999999"]) {
    assert.ok(Number.isNaN(usdToMicros(bad)), bad);
  }
});

test("buildStartPayload validates the form and never carries permission settings", () => {
  const draft = { workspaceId: "w1", task: "  Ship it  ", mode: "", agent: "", cost: "", tokens: "", nodes: "" };
  assert.deepEqual(buildStartPayload(draft), { payload: { workspace_id: "w1", task: "Ship it" } });

  const full = buildStartPayload({ ...draft, mode: "squad", agent: "codex", cost: "4", tokens: "900000", nodes: "12", skip_permissions: true });
  assert.deepEqual(full.payload, {
    workspace_id: "w1", task: "Ship it", mode: "squad", agent: "codex",
    max_cost_micros: 4_000_000, max_tokens: 900_000, max_nodes: 12,
  });

  assert.equal(buildStartPayload({ ...draft, workspaceId: "" }).error, "WORKSPACE_REQUIRED");
  assert.equal(buildStartPayload({ ...draft, task: "   " }).error, "EMPTY_TASK");
  assert.ok(buildStartPayload({ ...draft, task: "a".repeat(MAX_TASK_BYTES) }).payload);
  assert.equal(buildStartPayload({ ...draft, task: "a".repeat(MAX_TASK_BYTES + 1) }).error, "TASK_TOO_LONG");
  // The limit is in bytes, not characters.
  assert.equal(buildStartPayload({ ...draft, task: "é".repeat(MAX_TASK_BYTES / 2 + 1) }).error, "TASK_TOO_LONG");
  for (const patch of [{ cost: "0" }, { tokens: "0" }, { tokens: "1.5" }, { nodes: "-2" }, { nodes: "4294967296" }]) {
    assert.equal(buildStartPayload({ ...draft, ...patch }).error, "INVALID_BUDGET", JSON.stringify(patch));
  }
  // Values outside the protocol are left to the computer's defaults.
  const unknown = buildStartPayload({ ...draft, mode: "yolo", agent: "other" });
  assert.deepEqual(unknown.payload, { workspace_id: "w1", task: "Ship it" });
});

test("flow_start keeps one request id until it is answered", () => {
  const { control, sent, send, fire, changes } = setup();
  control.openStart([{ id: "w1", name: "orbit" }]);
  assert.equal(control.draft.workspaceId, "w1");
  control.draft.task = "Ship it";

  assert.equal(control.submitStart(send), true);
  assert.equal(control.submitStart(send), false, "a double tap sends once");
  assert.equal(sent.length, 1);
  assert.deepEqual(sent[0], { type: "flow_start", request_id: "req-1", workspace_id: "w1", task: "Ship it" });

  // No answer: the retry reuses the id so the host does not start twice.
  fire();
  assert.equal(control.start.error, "NO_REPLY");
  assert.equal(changes(), 1);
  control.submitStart(send);
  assert.equal(sent[1].request_id, "req-1");

  // A dropped connection keeps the id too.
  control.disconnected();
  control.submitStart(send);
  assert.equal(sent[2].request_id, "req-1");

  // A different form is a different request.
  control.disconnected();
  control.draft.task = "Ship something else";
  control.submitStart(send);
  assert.equal(sent[3].request_id, "req-2");

  assert.equal(control.onStarted({ request_id: "req-1", ok: true, run_id: "old" }), null);
  assert.deepEqual(control.onStarted({ request_id: "req-2", ok: true, run_id: "run-9" }), { ok: true, runId: "run-9" });
  assert.equal(control.expectedRunId, "run-9");
  assert.equal(control.draft.task, "");
});

test("a refused flow_start keeps the form and shows the typed error", () => {
  const { control, sent, send } = setup();
  control.openStart([{ id: "w1", name: "a" }, { id: "w2", name: "b" }]);
  assert.equal(control.draft.workspaceId, "", "the project is never guessed among several");
  control.draft.task = "Ship it";
  assert.equal(control.submitStart(send), false);
  assert.equal(control.start.error, "WORKSPACE_REQUIRED");
  assert.equal(sent.length, 0);

  control.draft.workspaceId = "w2";
  control.submitStart(send);
  assert.deepEqual(control.onStarted({ request_id: "req-1", ok: false, error: "ORCHESTRATOR_BUSY" }), { ok: false });
  assert.equal(control.draft.task, "Ship it");
  assert.equal(control.start.error, "ORCHESTRATOR_BUSY");
  control.submitStart(send);
  assert.equal(sent[1].request_id, "req-2");

  const html = control.renderStartSheet({ ...tools, workspaces: [{ id: "w1", name: "<b>" }] });
  assert.match(html, /&lt;b&gt;/);
  assert.match(html, /nunca ignoram permissões/);
});

test("flow_control sends each action once and reports the acknowledgement", () => {
  const { control, sent, send, fire } = setup();
  assert.equal(control.sendControl("run-1", "approve_plan", "", send), true);
  assert.equal(control.sendControl("run-1", "stop", "", send), false, "one request per run at a time");
  assert.deepEqual(sent[0], { type: "flow_control", request_id: "req-1", run_id: "run-1", action: "approve_plan" });
  assert.equal(control.onControlAck({ request_id: "other", run_id: "run-1", ok: true }), false);
  assert.equal(control.onControlAck({ request_id: "req-1", run_id: "run-1", ok: true }), true);
  assert.match(control.renderRunActions(reviewRun, "run", tools), /Plano aprovado/);
  fire();
  assert.doesNotMatch(control.renderRunActions(reviewRun, "run", tools), /Plano aprovado/);

  control.sendControl("run-1", "rerun", "a", send);
  assert.equal(sent[1].node_id, "a");
  control.onControlAck({ request_id: "req-2", run_id: "run-1", ok: false, error: "CANNOT_RERUN" });
  assert.match(control.renderRunActions(reviewRun, "run", tools), /role="alert"/);

  control.sendControl("run-1", "stop", "", send);
  fire();
  assert.match(control.renderRunActions(reviewRun, "run", tools), new RegExp(flowErrorText("NO_REPLY")));
});

test("stop needs a second tap and runs that skip permissions can only be stopped", () => {
  const { control, send } = setup();
  let html = control.renderRunActions(reviewRun, "run", tools);
  assert.match(html, /data-fc-action="approve_plan"/);
  assert.match(html, /data-fc-confirm="run"/);
  assert.doesNotMatch(html, /data-fc-action="stop"/);

  control.confirmStop = "run\nrun-1";
  html = control.renderRunActions(reviewRun, "run", tools);
  assert.match(html, /data-fc-action="stop"/);
  assert.match(html, /data-fc-keep/);
  control.onView({ runs: [{ ...reviewRun, status: "stopped" }] });
  assert.equal(control.confirmStop, "");

  control.sendControl("run-1", "approve_plan", "", send);
  control.onControlAck({ request_id: "req-1", run_id: "run-1", ok: false, error: "SKIPS_PERMISSIONS" });
  html = control.renderRunActions(reviewRun, "run", tools);
  assert.doesNotMatch(html, /approve_plan/);
  assert.match(html, /data-fc-confirm/);
  assert.match(html, /ignora as permissões/);
});

test("canRerunNode follows the host rules", () => {
  const nodes = [
    { id: "a", state: "done", depends_on: [] },
    { id: "b", state: "failed", depends_on: ["a"] },
    { id: "c", state: "skipped", depends_on: ["b"] },
    { id: "d", state: "running", depends_on: [] },
  ];
  const run = { status: "running", nodes };
  assert.equal(canRerunNode(run, "a"), true);
  assert.equal(canRerunNode(run, "b"), true);
  assert.equal(canRerunNode(run, "c"), false);
  assert.equal(canRerunNode(run, "d"), false);
  assert.equal(canRerunNode(run, "missing"), false);
  assert.equal(canRerunNode({ status: "review", nodes }, "a"), false);
  assert.equal(canRerunNode({ status: "failed", nodes }, "b"), true);
});

test("read_flow_node and read_flow_diff match replies by request id and escape host text", () => {
  const { control, sent, send } = setup();
  const run = { id: "run-1", provider: "claude", status: "running", nodes: [{ id: "a", title: "A", state: "done", depends_on: [] }] };
  control.openNode("run-1", "a", send);
  assert.deepEqual(sent[0], { type: "read_flow_node", request_id: "req-1", run_id: "run-1", node_id: "a" });
  assert.match(control.renderNodeSheet({ ...tools, run, isCurrent: true }), /Carregando etapa/);
  assert.equal(control.onNodeDetails({ request_id: "stale" }), false);
  const xss = "<script>alert(1)</script>";
  control.onNodeDetails({
    request_id: "req-1", run_id: "run-1", node_id: "a", title: xss, status: "done", role: "coder", agent: "codex",
    summary: xss, verdict: "changes_requested", files: [{ path: xss, additions: 3, deletions: 1 }],
    tests: `failed: ${xss}`, output: xss, truncated: true,
  });
  let html = control.renderNodeSheet({ ...tools, run, isCurrent: true });
  assert.doesNotMatch(html, /<script>/);
  assert.match(html, /Parte do conteúdo foi cortada/);
  assert.match(html, /Pediu mudanças/);
  assert.match(html, /Falharam/);
  assert.match(html, /data-fc-action="rerun"/);
  // A run that is no longer the one on the computer is read-only.
  assert.doesNotMatch(control.renderNodeSheet({ ...tools, run, isCurrent: false }), /data-fc-action/);

  control.setTab("diff", send);
  assert.equal(sent[1].type, "read_flow_diff");
  control.onDiff({ request_id: "req-2", diff: `diff --git a/x b/x\n@@ -1 +1 @@\n-${xss}\n+ok\n`, truncated: true });
  html = control.renderNodeSheet({ ...tools, run });
  assert.doesNotMatch(html, /<script>/);
  assert.match(html, /fc-line del/);
  assert.match(html, /fc-line add/);
  assert.match(html, /ainda sem commit/);
  assert.match(html, /O diff foi cortado/);
  control.setTab("details", send);
  control.setTab("diff", send);
  assert.equal(sent.length, 2, "what was already read is not asked again");
});

test("node and diff errors, empty diffs and timeouts are shown", () => {
  const { control, send, fire } = setup();
  control.openNode("run-1", "a", send);
  control.onNodeDetails({ request_id: "req-1", status: "", error: "NODE_NOT_FOUND" });
  assert.match(control.renderNodeSheet(tools), /Etapa não encontrada/);

  control.setTab("diff", send);
  control.onDiff({ request_id: "req-2", diff: "", error: "NO_DIFF" });
  assert.match(control.renderNodeSheet(tools), /não tem alterações/);

  control.read("diff", send);
  control.onDiff({ request_id: "req-3", diff: "", commit: "abcdef0123456789" });
  assert.match(control.renderNodeSheet(tools), /Diff vazio/);
  assert.match(control.renderNodeSheet(tools), /abcdef012345</);

  control.openNode("run-1", "b", send);
  fire();
  const html = control.renderNodeSheet(tools);
  assert.match(html, /data-fc-retry/);
  assert.match(html, /não respondeu/);
  assert.equal(REPLY_TIMEOUT_MS, 20_000);
});

test("the open step is read again only when it changes", () => {
  const { control, sent, send } = setup();
  const view = (state) => ({ runs: [{ id: "run-1", status: "running", nodes: [{ id: "a", state }] }] });
  control.openNode("run-1", "a", send);
  control.onView(view("running"), { send, nodeOpen: true });
  control.onView(view("running"), { send, nodeOpen: true });
  assert.equal(sent.length, 1);
  control.onView(view("done"), { send, nodeOpen: true });
  assert.equal(sent.length, 2);
  control.onView(view("failed"), { send, nodeOpen: false });
  assert.equal(sent.length, 2);
});

test("parseUnifiedDiff only reads + and - as changes inside a hunk", () => {
  const kinds = parseUnifiedDiff([
    "diff --git a/q.sql b/q.sql", "index 1..2 100644", "--- a/q.sql", "+++ b/q.sql",
    "@@ -1,2 +1,2 @@", "--- old comment", "+++ counter;", " same", "\\ No newline at end of file",
    "diff --git a/b b/b", "--- a/b",
  ].join("\n")).map((line) => line.kind);
  assert.deepEqual(kinds, ["file", "meta", "meta", "meta", "hunk", "del", "add", "context", "meta", "file", "meta"]);
});

test("the Flow view shows controls only when a control is given", () => {
  const controller = new FlowController();
  controller.onFlowState({
    view: {
      attention: [{ id: "run:run-1", kind: "run_plan", title: "Add webhook", run_id: "run-1" }],
      runs: [reviewRun],
    },
  });
  const base = { escapeHtml, icon, agentMark };
  // Guests and hosts without `flow_control` get no control object.
  const readOnly = renderFlowView(controller, base);
  assert.doesNotMatch(readOnly, /data-fc-/);

  const { control } = setup();
  const html = renderFlowView(controller, { ...base, control });
  assert.match(html, /data-fc-new/);
  assert.match(html, /data-fc-confirm="ask"/);
  assert.match(html, /data-fc-confirm="run"/);
  assert.equal(html.match(/data-fc-action="approve_plan"/g).length, 2);
  assert.match(renderFlowView(controller, { ...base, control, online: false }), /data-fc-new disabled/);
});

test("app.js gates Flow control on the capability and an owner session, and never skips permissions", async () => {
  const app = await readFile(new URL("../app.js", import.meta.url), "utf8");
  assert.match(app, /function hasFlowControl\(\) \{\s*return hasFlow\(\) && hasCapability\(state\.hostCapabilities, "flow_control"\);/);
  assert.match(app, /function hasFlow\(\) \{\s*return !readOnly\(\) &&/);
  // The legacy message stays only for hosts without `flow_control`.
  assert.match(app, /if \(hasFlowControl\(\)\) \{[\s\S]{0,200}openFlowStart\([\s\S]{0,100}return;\s*\}[\s\S]{0,150}send_orchestrator_task/);
  const source = await readFile(new URL("../flow-control.js", import.meta.url), "utf8");
  assert.doesNotMatch(source, /skip_permissions/);
});

test("the controls have English text", () => {
  assert.equal(EN["Aprovar plano"], "Approve plan");
  assert.equal(EN["Parar execução"], "Stop run");
  assert.equal(EN["Rodar etapa de novo"], "Rerun step");
});
