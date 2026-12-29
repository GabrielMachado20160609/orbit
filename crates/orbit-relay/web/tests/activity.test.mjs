import assert from "node:assert/strict";
import test from "node:test";

import {
  ActivityController,
  addIsoDays,
  addIsoMonths,
  computeActivityKpis,
  formatCompactNumber,
  formatCostMicros,
  formatDayLong,
  formatDayShort,
  formatMonthYear,
  isoWeekday,
  niceCeiling,
  parseIsoDate,
  renderActivityView,
  seriesMetricValues,
} from "../activity.js";

const escapeHtml = (value = "") => String(value).replace(/[&<>"']/g, (char) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
})[char]);
const icon = (name) => `<svg data-icon="${name}"></svg>`;

function sampleReply({
  today = "2026-12-27",
  trackedSince = "2026-01-10",
  project = null,
  metric = "contributions",
  days = 30,
  empty = false,
  projects = [
    { id: "p1", name: "orbit" },
    { id: "p2", name: "very-long-workspace-name-for-edge-testing" },
  ],
} = {}) {
  const hmCount = 365;
  const hmStart = addIsoDays(today, -(hmCount - 1));
  const values = Array.from({ length: hmCount }, (_, i) => (empty ? 0 : (i % 7 === 0 ? 0 : (i % 13) + 1)));
  const levels = values.map((v) => (v === 0 ? "0" : String(Math.min(4, Math.ceil(v / 4))))).join("");
  const dailyStart = addIsoDays(today, -(days - 1));
  const dailySeries = {
    start: dailyStart,
    commits: Array.from({ length: days }, (_, i) => (empty ? 0 : (i % 5) + 1)),
    turns: Array.from({ length: days }, (_, i) => (empty ? 0 : (i % 4))),
    files: Array.from({ length: days }, (_, i) => (empty ? 0 : (i % 6) + 1)),
    added: Array.from({ length: days }, (_, i) => (empty ? 0 : (i + 1) * 20)),
    removed: Array.from({ length: days }, (_, i) => (empty ? 0 : (i + 1) * 7)),
    tokens: Array.from({ length: days }, (_, i) => (empty ? 0 : (i + 1) * 15_000)),
    cost_micros: Array.from({ length: days }, (_, i) => (empty ? 0 : (i + 1) * 250_000)),
  };
  const monthlyStart = addIsoMonths(today, -11);
  const monthlySeries = {
    start: monthlyStart,
    commits: Array.from({ length: 12 }, (_, i) => (empty ? 0 : (i + 1) * 10)),
    turns: Array.from({ length: 12 }, (_, i) => (empty ? 0 : (i + 1) * 8)),
    files: Array.from({ length: 12 }, (_, i) => (empty ? 0 : (i + 1) * 12)),
    added: Array.from({ length: 12 }, (_, i) => (empty ? 0 : (i + 1) * 500)),
    removed: Array.from({ length: 12 }, (_, i) => (empty ? 0 : (i + 1) * 180)),
    tokens: Array.from({ length: 12 }, (_, i) => (empty ? 0 : (i + 1) * 400_000)),
    cost_micros: Array.from({ length: 12 }, (_, i) => (empty ? 0 : (i + 1) * 3_500_000)),
  };
  return {
    type: "activity_metrics_result",
    today,
    tracked_since: trackedSince,
    project,
    metric,
    heatmap: {
      start: hmStart,
      values,
      levels,
      current_streak: empty ? 0 : 6,
      longest_streak: empty ? 0 : 19,
      active_days: empty ? 0 : values.filter((v) => v > 0).length,
    },
    daily: dailySeries,
    monthly: monthlySeries,
    projects,
  };
}

test("calendar date helpers work in UTC across leap days and year boundaries", () => {
  assert.deepEqual(parseIsoDate("2024-02-29"), { y: 2024, m: 2, d: 29 });
  assert.deepEqual(parseIsoDate("2026-01"), { y: 2026, m: 1, d: 1 });
  assert.equal(parseIsoDate("invalid"), null);

  assert.equal(addIsoDays("2024-02-28", 1), "2024-02-29");
  assert.equal(addIsoDays("2024-02-29", 1), "2024-03-01");
  assert.equal(addIsoDays("2025-12-31", 1), "2026-01-01");
  assert.equal(addIsoMonths("2026-12-27", -11), "2026-01-01");
  assert.equal(addIsoMonths("2026-01-01", 11), "2026-12-01");
  assert.equal(isoWeekday("2026-12-27"), 0); // Sunday

  assert.equal(formatDayShort("2026-12-27", "en"), "Dec 27");
  assert.equal(formatDayLong("2026-12-27", "en"), "Sun, Dec 27, 2026");
  assert.equal(formatMonthYear("2026-01-01", "en"), "Jan 2026");
  assert.equal(formatDayShort("2026-12-27", "pt"), "27 dez");
});

test("number, cost, series, and KPI formatters handle normal and edge values", () => {
  assert.equal(formatCompactNumber(0), "0");
  assert.equal(formatCompactNumber(9999), "9,999");
  assert.equal(formatCompactNumber(12_500), "12.5k");
  assert.equal(formatCompactNumber(2_400_000), "2.4M");
  assert.equal(formatCompactNumber(1_500_000_000), "1.5B");

  assert.equal(formatCostMicros(0), "$0.00");
  assert.equal(formatCostMicros(4_000), "<$0.01");
  assert.equal(formatCostMicros(12_345_678), "$12.35");
  assert.equal(formatCostMicros(15_200_000_000, { compact: true }), "$15.2k");

  assert.equal(niceCeiling(0), 1);
  assert.equal(niceCeiling(7), 10);
  assert.equal(niceCeiling(42), 50);

  const reply = sampleReply({ days: 14 });
  assert.deepEqual(
    seriesMetricValues(reply.daily, "contributions").slice(0, 3),
    [1, 3, 5],
  );
  assert.deepEqual(
    seriesMetricValues(reply.daily, "lines").slice(0, 2),
    [27, 54],
  );

  const kpis = computeActivityKpis(reply, "contributions");
  assert.equal(kpis.currentStreak, 6);
  assert.equal(kpis.longestStreak, 19);
  assert.ok(kpis.bestValue > 0);
  assert.match(kpis.bestDate, /^\d{4}-\d{2}-\d{2}$/);
});

test("ActivityController pulls on request, gates on capability, and drops stale replies", () => {
  const ctrl = new ActivityController();
  const sent = [];
  const send = (msg) => sent.push(msg);

  // Blocked when host lacks capability or disconnected.
  assert.equal(ctrl.request({ connected: true, capable: false, send }), false);
  assert.equal(ctrl.request({ connected: false, capable: true, send }), false);
  assert.equal(sent.length, 0);

  // Pulls on open.
  assert.equal(ctrl.request({ connected: true, capable: true, send }), true);
  assert.equal(ctrl.loading, true);
  assert.deepEqual(sent[0], {
    type: "get_activity_metrics",
    project: null,
    metric: "contributions",
    days: 30,
  });

  // Switch metric before the first reply arrives.
  assert.equal(ctrl.setMetric("tokens", { connected: true, capable: true, send }), true);
  assert.deepEqual(sent[1], {
    type: "get_activity_metrics",
    project: null,
    metric: "tokens",
    days: 30,
  });

  // Stale reply for previous metric is dropped.
  assert.equal(ctrl.onResult(sampleReply({ metric: "contributions" })), false);
  assert.equal(ctrl.data, null);
  assert.equal(ctrl.loading, true);

  // Stale reply for wrong project is dropped.
  assert.equal(ctrl.onResult(sampleReply({ metric: "tokens", project: "p1" })), false);
  assert.equal(ctrl.data, null);

  // Stale reply for wrong daily window is dropped.
  assert.equal(ctrl.onResult(sampleReply({ metric: "tokens", days: 14 })), false);
  assert.equal(ctrl.data, null);

  // Matching reply is accepted and selects host's today (last index).
  const okReply = sampleReply({ metric: "tokens", days: 30 });
  assert.equal(ctrl.onResult(okReply), true);
  assert.equal(ctrl.loading, false);
  assert.equal(ctrl.data, okReply);
  assert.equal(ctrl.selectedDay, okReply.heatmap.values.length - 1);

  // Switching days and project triggers pulls.
  assert.equal(ctrl.setDays(14, { connected: true, capable: true, send }), true);
  assert.equal(sent[2].days, 14);
  assert.equal(ctrl.setProject("p1", { connected: true, capable: true, send }), true);
  assert.equal(sent[3].project, "p1");

  // Error clears loading state.
  assert.equal(ctrl.onError({ code: "invalid_payload", message: "Unknown activity project" }), true);
  assert.equal(ctrl.loading, false);
  assert.equal(ctrl.error, "Unknown activity project");
});

test("renderActivityView handles unsupported, guest, loading, empty, and populated states", () => {
  const ctrl = new ActivityController();
  const base = { connected: true, escapeHtml, icon, lang: "en" };

  // Unsupported host.
  const unsupported = renderActivityView(ctrl, { ...base, capable: false, readOnly: false });
  assert.match(unsupported, /act-state/);
  assert.doesNotMatch(unsupported, /data-act-metric/);

  // Guest / read-only session.
  const guest = renderActivityView(ctrl, { ...base, capable: true, readOnly: true });
  assert.match(guest, /act-state/);
  assert.doesNotMatch(guest, /data-action="activity-refresh"/);

  // Loading state.
  ctrl.loading = true;
  const loading = renderActivityView(ctrl, { ...base, capable: true, readOnly: false });
  assert.match(loading, /act-state/);

  // Empty state.
  ctrl.onResult(sampleReply({ empty: true }));
  assert.equal(ctrl.isEmpty(), true);
  const emptyHtml = renderActivityView(ctrl, { ...base, capable: true, readOnly: false });
  assert.match(emptyHtml, /act-state/);
  assert.match(emptyHtml, /2026-12-27|Dec 27, 2026/);

  // Populated state (contributions).
  ctrl.onResult(sampleReply({ today: "2026-12-27", metric: "contributions", days: 30 }));
  assert.equal(ctrl.isEmpty(), false);
  ctrl.selectedDaily = 0;
  ctrl.selectedMonth = 11;
  const populated = renderActivityView(ctrl, { ...base, capable: true, readOnly: false });
  assert.match(populated, /id="activity-heatwrap"/);
  assert.match(populated, /data-act-day="364"/);
  assert.match(populated, /data-act-days="14"/);
  assert.match(populated, /data-act-days="30"/);
  assert.match(populated, /act-bar partial/);
  assert.match(populated, /Dec 27, 2026/);

  // Lines metric renders split added/removed bars.
  ctrl.metric = "lines";
  ctrl.onResult(sampleReply({ metric: "lines", days: 30 }));
  const linesHtml = renderActivityView(ctrl, { ...base, capable: true, readOnly: false });
  assert.match(linesHtml, /act-plot-split/);
  assert.match(linesHtml, /act-split-pos/);
  assert.match(linesHtml, /act-split-neg/);
  // Edge X-axis labels flush left/right on both normal and split bar plots.
  assert.match(populated, /style="left:0;transform:none"/);
  assert.match(populated, /style="right:0;transform:none"/);
  assert.match(linesHtml, /style="left:0;transform:none"/);
  assert.match(linesHtml, /style="right:0;transform:none"/);
});

test("switching metric or project never renders previous data under the new label (loading, offline, error)", () => {
  const ctrl = new ActivityController();
  const sent = [];
  const send = (msg) => sent.push(msg);
  const viewOpts = { capable: true, readOnly: false, escapeHtml, icon, lang: "en" };

  // Load initial contributions data (all projects).
  ctrl.request({ connected: true, capable: true, send });
  ctrl.onResult(sampleReply({ metric: "contributions", project: null, days: 30 }));
  assert.equal(ctrl.hasMatchingData(), true);

  // 1) Switch metric to cost while online -> waiting for reply (loading state, no stale KPIs/cost format).
  ctrl.setMetric("cost", { connected: true, capable: true, send });
  assert.equal(ctrl.loading, true);
  assert.equal(ctrl.hasMatchingData(), false);
  const loadingCost = renderActivityView(ctrl, { ...viewOpts, connected: true });
  assert.match(loadingCost, /act-state/);
  assert.match(loadingCost, /data-act-metric="cost" aria-pressed="true"/);
  assert.doesNotMatch(loadingCost, /act-kpis/);
  assert.doesNotMatch(loadingCost, /<\$0\.01/);

  // 2) Error arrives for the cost request -> error shown, still no stale contributions rendered as cost.
  ctrl.onError({ code: "internal", message: "Host busy" });
  assert.equal(ctrl.loading, false);
  assert.equal(ctrl.hasMatchingData(), false);
  const erroredCost = renderActivityView(ctrl, { ...viewOpts, connected: true });
  assert.match(erroredCost, /Host busy/);
  assert.doesNotMatch(erroredCost, /act-kpis/);
  assert.doesNotMatch(erroredCost, /<\$0\.01/);

  // 3) Switch metric to tokens while offline -> offline notice shown, no stale numbers as tokens.
  ctrl.setMetric("tokens", { connected: false, capable: true, send });
  assert.equal(ctrl.loading, false);
  assert.equal(ctrl.hasMatchingData(), false);
  const offlineTokens = renderActivityView(ctrl, { ...viewOpts, connected: false });
  assert.match(offlineTokens, /act-state/);
  assert.doesNotMatch(offlineTokens, /act-kpis/);

  // Switching back to the already-loaded metric while offline restores matching data cleanly.
  ctrl.setMetric("contributions", { connected: false, capable: true, send });
  assert.equal(ctrl.hasMatchingData(), true);
  const restored = renderActivityView(ctrl, { ...viewOpts, connected: false });
  assert.match(restored, /act-kpis/);

  // 4) Switch project while online -> waiting for reply, no old project data shown under new project name.
  ctrl.setProject("p1", { connected: true, capable: true, send });
  assert.equal(ctrl.loading, true);
  assert.equal(ctrl.hasMatchingData(), false);
  const loadingProject = renderActivityView(ctrl, { ...viewOpts, connected: true });
  assert.match(loadingProject, /act-state/);
  assert.match(loadingProject, /act-wsbtn-name">orbit</);
  assert.doesNotMatch(loadingProject, /act-kpis/);

  // Project switch while offline also refuses to display old project's data.
  ctrl.setProject("p2", { connected: false, capable: true, send });
  assert.equal(ctrl.hasMatchingData(), false);
  const offlineProject = renderActivityView(ctrl, { ...viewOpts, connected: false });
  assert.match(offlineProject, /act-state/);
  assert.doesNotMatch(offlineProject, /act-kpis/);
});
