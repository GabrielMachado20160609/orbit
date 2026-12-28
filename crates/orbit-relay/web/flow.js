// Flow view over Orbit Remote protocol v2 (`flow` and `session_metrics` capabilities). Read-only
// unless a `FlowControl` (flow-control.js) is passed for a host with `flow_control`.
// Follows the approved flow-v2 visual design: attention first, live Orchestrator pipeline with
// parallel stage grouping, open agents with context/cache/cost economy, and queued prompts.

import { t } from "./i18n.js";
import { formatCompactCount, relativeTime, statusInfo } from "./ui.js";

export const HOME_VIEW_KEY = "orbit-remote:home-view";

/** Resolves the initial home screen: Flow on new installs, classic Home on existing installs. */
export function resolveInitialHome({ savedHome = null, hasExistingData = false } = {}) {
  if (savedHome === "flow" || savedHome === "home") return savedHome;
  return hasExistingData ? "home" : "flow";
}

/** Formats integer micro-dollars (1 USD = 1,000,000) into a compact USD string. */
export function formatMicrosUsd(micros = 0, { showZero = false } = {}) {
  const n = Number(micros);
  if (!Number.isFinite(n) || n <= 0) return showZero ? "$0.00" : "";
  const usd = n / 1_000_000;
  if (usd < 0.01) return "<$0.01";
  return `$${usd.toFixed(2)}`;
}

/** Formats a duration in milliseconds as a compact human string (e.g. "42s", "2m 12s", "1h 04m"). */
export function formatDurationMs(ms) {
  const n = Number(ms);
  if (!Number.isFinite(n) || n < 0) return "";
  const totalSec = Math.floor(n / 1000);
  if (totalSec < 60) return `${totalSec}s`;
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  if (mins < 60) return `${mins}m ${String(secs).padStart(2, "0")}s`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  return `${hours}h ${String(remMins).padStart(2, "0")}m`;
}

/** Computes live prompt-cache status from `cache_expires_at_ms` and `cache_ttl_secs`. */
export function formatCacheCountdown(expiresAtMs, ttlSecs = 300, now = Date.now()) {
  const exp = Number(expiresAtMs);
  if (!Number.isFinite(exp) || exp <= 0) {
    return { label: "", remainingSecs: 0, warm: false, cooling: false, pct: 0 };
  }
  const remainingSecs = Math.max(0, Math.floor((exp - now) / 1000));
  const ttl = Number.isFinite(Number(ttlSecs)) && Number(ttlSecs) > 0 ? Number(ttlSecs) : 300;
  const warm = remainingSecs > 0;
  const cooling = warm && remainingSecs < 60;
  const pct = warm ? Math.min(100, Math.max(2, Math.round((remainingSecs / ttl) * 100))) : 0;
  const mins = Math.floor(remainingSecs / 60);
  const secs = remainingSecs % 60;
  const label = warm ? `${mins}m ${String(secs).padStart(2, "0")}s` : "0m 00s";
  return { label, remainingSecs, warm, cooling, pct };
}

/** Groups run nodes into ordered stages using topological depth from `depends_on`. */
export function groupRunStages(nodes = []) {
  if (!Array.isArray(nodes) || !nodes.length) return [];
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const depth = new Map();
  const visiting = new Set();

  function resolveDepth(id) {
    if (depth.has(id)) return depth.get(id);
    if (visiting.has(id)) return 0;
    visiting.add(id);
    const node = byId.get(id);
    let level = 0;
    for (const dep of node?.depends_on ?? []) {
      if (byId.has(dep) && dep !== id) {
        level = Math.max(level, resolveDepth(dep) + 1);
      }
    }
    visiting.delete(id);
    depth.set(id, level);
    return level;
  }

  const columns = new Map();
  for (const node of nodes) {
    const level = resolveDepth(node.id);
    if (!columns.has(level)) columns.set(level, []);
    columns.get(level).push(node);
  }
  return [...columns.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([level, list]) => ({ level, parallel: list.length > 1, nodes: list }));
}

/** Computes progress percentage (0-100) for a FlowRunSummary. */
export function runProgressPercent(run) {
  if (!run) return 0;
  const total = Math.max(Number(run.nodes_total) || 0, Array.isArray(run.nodes) ? run.nodes.length : 0);
  if (total === 0) return run.status === "completed" ? 100 : 0;
  const done = Number(run.nodes_done) || 0;
  const active = (run.nodes ?? []).filter((n) => n.state === "running" || n.state === "attention").length;
  const raw = ((done + active * 0.45) / total) * 100;
  return Math.max(0, Math.min(100, Math.round(raw)));
}

export function flowRunStatusInfo(status) {
  switch (status) {
    case "planning": return { label: t("Planejando"), tone: "run", active: true };
    case "review": return { label: t("Aguardando revisão"), tone: "wait", active: true };
    case "running": return { label: t("Executando"), tone: "run", active: true };
    case "completed": return { label: t("Concluído"), tone: "ok", active: false };
    case "failed": return { label: t("Falhou"), tone: "err", active: false };
    case "stopped": return { label: t("Parado"), tone: "muted", active: false };
    default: return { label: t("Desconhecido"), tone: "muted", active: false };
  }
}

export function flowNodeStateInfo(state) {
  switch (state) {
    case "pending": return { label: t("Na fila"), tone: "pending" };
    case "running": return { label: t("Rodando"), tone: "run" };
    case "done": return { label: t("Concluído"), tone: "ok" };
    case "failed": return { label: t("Falhou"), tone: "err" };
    case "skipped": return { label: t("Pulado"), tone: "muted" };
    case "attention": return { label: t("Aguardando você"), tone: "wait" };
    default: return { label: t("Desconhecido"), tone: "muted" };
  }
}

export function flowAttentionKindLabel(kind) {
  switch (kind) {
    case "approval": return t("Permissão");
    case "question": return t("Pergunta");
    case "plan": return t("Plano");
    case "run_plan": return t("Plano do Flow");
    case "blocked_node": return t("Etapa bloqueada");
    case "waiting_agent": return t("Agente aguardando");
    default: return t("Atenção");
  }
}

export function flowQueueStateLabel(state) {
  switch (state) {
    case "running": return { label: t("Rodando"), tone: "run" };
    case "stopped": return { label: t("Parado"), tone: "wait" };
    case "waiting": return { label: t("Na fila"), tone: "muted" };
    default: return { label: t("Desconhecido"), tone: "muted" };
  }
}

function emptyView() {
  return { attention: [], runs: [], agents: [], queue: [] };
}

function normalizeView(raw) {
  if (!raw || typeof raw !== "object") return emptyView();
  return {
    attention: Array.isArray(raw.attention) ? raw.attention : [],
    runs: Array.isArray(raw.runs) ? raw.runs : [],
    agents: Array.isArray(raw.agents) ? raw.agents : [],
    queue: Array.isArray(raw.queue) ? raw.queue : [],
  };
}

/** State controller for protocol v2 `flow` and `session_metrics` subscriptions. */
export class FlowController {
  constructor() {
    this.view = emptyView();
    this.loaded = false;
    this.truncated = false;
    this.metricsTruncated = false;
    this.watching = false;
    this.selectedRunId = null;
    this.selectedNodeId = null;
  }

  clear() {
    this.view = emptyView();
    this.loaded = false;
    this.truncated = false;
    this.metricsTruncated = false;
    this.watching = false;
    this.selectedRunId = null;
    this.selectedNodeId = null;
  }

  /** Keeps the host `watch_flow` subscription aligned with connection, capability, and visibility. */
  syncWatch({ connected, capable, visible, send }) {
    const want = Boolean(connected && capable && visible);
    if (want && !this.watching) {
      this.watching = true;
      send({ type: "watch_flow" });
      return "watch";
    }
    if (!want && this.watching) {
      this.watching = false;
      if (connected && capable) send({ type: "unwatch_flow" });
      return "unwatch";
    }
    return "noop";
  }

  /** Replaces the view with a fresh `flow_state` snapshot from the host. */
  onFlowState(message) {
    const next = normalizeView(message?.view);
    this.view = next;
    this.loaded = true;
    this.truncated = Boolean(message?.truncated);
    if (this.selectedRunId && !next.runs.some((r) => r.id === this.selectedRunId)) {
      this.selectedRunId = null;
      this.selectedNodeId = null;
    }
    if (!this.selectedRunId && next.runs.length) {
      this.selectedRunId = next.runs[0].id;
    }
    if (this.selectedNodeId) {
      const run = this.activeRun();
      if (!run?.nodes?.some((n) => n.id === this.selectedNodeId)) {
        this.selectedNodeId = null;
      }
    }
  }

  /** Applies an incremental `session_metrics` message to open agents without replacing the whole view. */
  onSessionMetrics(message) {
    const sessions = Array.isArray(message?.sessions) ? message.sessions : [];
    const truncated = Boolean(message?.truncated);
    this.metricsTruncated = truncated;
    const byId = new Map(sessions.map((item) => [item.session_id, item]));
    let changed = false;
    this.view.agents = this.view.agents.map((agent) => {
      if (truncated && !byId.has(agent.session_id)) return agent;
      const next = byId.get(agent.session_id) ?? null;
      if (JSON.stringify(agent.metrics ?? null) !== JSON.stringify(next)) {
        changed = true;
        return { ...agent, metrics: next };
      }
      return agent;
    });
    return changed;
  }

  selectRun(runId) {
    if (!runId) return;
    if (this.view.runs.some((r) => r.id === runId)) {
      this.selectedRunId = runId;
      this.selectedNodeId = null;
    }
  }

  selectNode(runId, nodeId) {
    if (runId && this.view.runs.some((r) => r.id === runId)) {
      this.selectedRunId = runId;
    }
    const run = this.activeRun();
    if (run?.nodes?.some((n) => n.id === nodeId)) {
      this.selectedNodeId = nodeId;
    }
  }

  closeNode() {
    this.selectedNodeId = null;
  }

  activeRun() {
    if (!this.view.runs.length) return null;
    if (this.selectedRunId) {
      const found = this.view.runs.find((r) => r.id === this.selectedRunId);
      if (found) return found;
    }
    return this.view.runs[0];
  }

  selectedNode() {
    if (!this.selectedNodeId) return null;
    const run = this.activeRun();
    if (!run) return null;
    const node = (run.nodes ?? []).find((n) => n.id === this.selectedNodeId);
    return node ? { run, node } : null;
  }

  hasLiveCacheTimer(now = Date.now()) {
    return this.view.agents.some((a) => {
      const exp = Number(a.metrics?.cache_expires_at_ms);
      return Number.isFinite(exp) && exp > now;
    });
  }
}

function providerLabel(provider = "") {
  const key = String(provider || "").toLowerCase();
  const names = {
    claude: "Claude",
    codex: "Codex",
    copilot: "Copilot",
    opencode: "OpenCode",
    qwen: "Qwen Code",
    antigravity: "Antigravity",
  };
  return names[key] || provider || "";
}

function renderBrandBox(provider, agentMark, icon) {
  const mark = agentMark ? agentMark(provider) : "";
  return `<span class="flow-brand">${mark || icon("bot", "icon-sm")}</span>`;
}

function renderAttentionCard(item, { escapeHtml, icon, approvals, now, extra = "", shownRunId = "" }) {
  const kindLabel = flowAttentionKindLabel(item.kind);
  const when = item.since_ms ? relativeTime(item.since_ms, now) : "";
  const hasApproval = approvals && approvals.has(item.id);
  let action = "";
  if (hasApproval) {
    action = `<button type="button" class="button compact primary" data-flow-approval="${escapeHtml(item.id)}">${t("Revisar")}</button>`;
  } else if (item.session_id) {
    action = `<button type="button" class="button compact subtle" data-session="${escapeHtml(item.session_id)}">${t("Abrir sessão")}</button>`;
  } else if (item.run_id && item.node_id) {
    action = `<button type="button" class="button compact subtle" data-flow-run="${escapeHtml(item.run_id)}" data-flow-node="${escapeHtml(item.node_id)}">${t("Ver etapa")}</button>`;
  } else if (item.run_id && !(extra && item.run_id === shownRunId)) {
    action = `<button type="button" class="button compact subtle" data-flow-run-select="${escapeHtml(item.run_id)}">${t("Ver execução")}</button>`;
  }

  return `<article class="flow-ask">
    <div class="flow-ask-head">
      <span class="flow-dot wait" aria-hidden="true"></span>
      <div class="flow-ask-copy">
        <strong>${escapeHtml(item.title || kindLabel)}</strong>
        <small>${escapeHtml(kindLabel)}${when ? ` · ${escapeHtml(when)}` : ""}</small>
      </div>
      ${action}
    </div>
    ${item.detail ? `<code class="flow-ask-detail">${escapeHtml(item.detail)}</code>` : ""}
    ${extra}
  </article>`;
}

function renderStepRow(node, run, selectedNodeId, { escapeHtml, icon, agentMark }) {
  const info = flowNodeStateInfo(node.state);
  const provider = node.provider || run.provider || "";
  const metaParts = [];
  if (providerLabel(provider)) metaParts.push(providerLabel(provider));
  if (node.model) metaParts.push(node.model);
  if (node.files_changed > 0) {
    metaParts.push(`${node.files_changed}f +${node.additions || 0} −${node.deletions || 0}`);
  }
  if (node.tests_passed === true) metaParts.push(t("Testes ok"));
  else if (node.tests_passed === false) metaParts.push(t("Testes falharam"));
  const duration = formatDurationMs(node.duration_ms);
  const cost = formatMicrosUsd(node.cost_micros);
  const isSelected = selectedNodeId === node.id;

  return `<button type="button" class="flow-step${isSelected ? " selected" : ""}${node.state === "pending" ? " pending" : ""}" data-flow-run="${escapeHtml(run.id)}" data-flow-node="${escapeHtml(node.id)}" aria-pressed="${isSelected}" aria-label="${escapeHtml(`${node.title || node.id} · ${info.label}`)}">
    ${renderBrandBox(provider, agentMark, icon)}
    <span class="flow-step-copy">
      <strong><span class="flow-dot ${info.tone}" aria-hidden="true"></span><span class="flow-step-title">${escapeHtml(node.title || node.id)}</span></strong>
      <small>${escapeHtml(metaParts.join(" · ") || info.label)}</small>
    </span>
    <span class="flow-step-meta">
      ${duration ? `<span class="flow-step-dur">${escapeHtml(duration)}</span>` : `<span class="flow-step-dur">${escapeHtml(info.label)}</span>`}
      ${cost ? `<span class="flow-cost">${escapeHtml(cost)}</span>` : ""}
    </span>
  </button>`;
}

function renderRunCard(run, selectedNodeId, { escapeHtml, icon, agentMark, now, actions = "" }) {
  const info = flowRunStatusInfo(run.status);
  const stages = groupRunStages(run.nodes);
  const pct = runProgressPercent(run);
  const cost = formatMicrosUsd(run.cost_micros);
  const elapsed = run.started_at_ms
    ? formatDurationMs((run.finished_at_ms ?? now) - run.started_at_ms)
    : "";
  const total = Math.max(Number(run.nodes_total) || 0, (run.nodes ?? []).length);
  const done = Number(run.nodes_done) || 0;

  const stagesHtml = stages.length
    ? stages.map((stage) => {
      if (stage.parallel) {
        return `<div class="flow-par-label">${t("Em paralelo")}</div>
          <div class="flow-par">${stage.nodes.map((node) => renderStepRow(node, run, selectedNodeId, { escapeHtml, icon, agentMark })).join("")}</div>`;
      }
      return stage.nodes.map((node) => renderStepRow(node, run, selectedNodeId, { escapeHtml, icon, agentMark })).join("");
    }).join("")
    : `<p class="flow-empty-inline">${run.status === "planning" ? t("Montando o plano…") : t("Sem etapas detalhadas.")}</p>`;

  const cutNote = run.nodes_total > (run.nodes?.length ?? 0)
    ? `<p class="flow-hint">${t("Mostrando {0} de {1} etapas.", run.nodes?.length ?? 0, run.nodes_total)}</p>`
    : "";

  return `<article class="flow-card">
    <div class="flow-card-head">
      <div class="flow-card-meta">
        <span class="flow-dot ${info.tone}" aria-hidden="true"></span>
        <span>${t("{0} de {1} etapas", done, total)}</span>
        ${providerLabel(run.provider) ? `<span>· ${escapeHtml(providerLabel(run.provider))}</span>` : ""}
        ${elapsed ? `<span class="mono">· ${escapeHtml(elapsed)}</span>` : ""}
      </div>
      ${cost ? `<span class="flow-cost">${escapeHtml(cost)}</span>` : ""}
    </div>
    <h4 class="flow-card-task">${escapeHtml(run.task || run.id)}</h4>
    ${run.error ? `<p class="flow-run-error">${escapeHtml(run.error)}</p>` : ""}
    ${actions}
    <div class="flow-bar" role="progressbar" aria-valuenow="${pct}" aria-valuemin="0" aria-valuemax="100" aria-label="${t("Progresso do Flow")}"><i style="width:${pct}%"></i></div>
    <div class="flow-steps">${stagesHtml}</div>
    ${cutNote}
  </article>`;
}

function renderAgentCard(agent, workspaceName, { escapeHtml, icon, agentMark, now }) {
  const st = statusInfo(agent.status);
  const dotTone = agent.finished ? "ok" : (st.tone === "accent" ? "run" : st.tone === "warn" ? "wait" : st.tone === "danger" ? "err" : "");
  const stateLabel = agent.finished ? t("Pronto") : st.label;
  const m = agent.metrics;
  let metricsHtml = "";
  if (m) {
    const hasCtx = m.context_percent !== undefined && m.context_percent !== null;
    const ctxPct = hasCtx ? Math.max(0, Math.min(100, Number(m.context_percent) || 0)) : 0;
    const ctxTone = m.context_alert === "critical" ? "err" : m.context_alert === "advisory" ? "warn" : "ok";
    const ctxLabel = m.context_alert === "critical" ? t("Crítico") : m.context_alert === "advisory" ? t("Atenção") : t("Saudável");
    const ctxTokens = m.context_limit > 0
      ? `${formatCompactCount(m.context_tokens)} / ${formatCompactCount(m.context_limit)}`
      : (m.context_tokens > 0 ? formatCompactCount(m.context_tokens) : "");

    const cache = m.cache_expires_at_ms
      ? formatCacheCountdown(m.cache_expires_at_ms, m.cache_ttl_secs ?? 300, now)
      : null;
    const cacheStatus = cache
      ? (cache.warm ? (cache.cooling ? t("Esfriando") : t("Quente")) : t("Frio"))
      : "";
    const cacheTone = cache ? (cache.warm ? (cache.cooling ? "wait" : "ok") : "muted") : "muted";
    const cost = formatMicrosUsd(m.cost_micros);

    metricsHtml = `<div class="flow-metrics">
      ${hasCtx ? `<div class="flow-metric">
        <div class="flow-metric-row">
          <span>${t("Contexto")}</span>
          <span class="flow-pill ${ctxTone}">${ctxPct}% · ${escapeHtml(ctxLabel)}${ctxTokens ? ` <span class="mono">(${escapeHtml(ctxTokens)})</span>` : ""}</span>
        </div>
        <div class="flow-bar sm"><i class="${ctxTone}" style="width:${ctxPct}%"></i></div>
      </div>` : ""}
      ${cache ? `<div class="flow-metric">
        <div class="flow-metric-row">
          <span>${t("Cache de prompt")}</span>
          <span class="flow-pill ${cacheTone}"><span class="flow-dot ${cacheTone}" aria-hidden="true"></span><span data-flow-cache-state="${escapeHtml(String(m.cache_expires_at_ms))}">${escapeHtml(cacheStatus)}</span> · <span class="mono" data-flow-cache-exp="${escapeHtml(String(m.cache_expires_at_ms))}" data-flow-cache-ttl="${escapeHtml(String(m.cache_ttl_secs ?? 300))}">${escapeHtml(cache.label)}</span></span>
        </div>
        <div class="flow-bar sm"><i class="${cacheTone}" data-flow-cache-bar="${escapeHtml(String(m.cache_expires_at_ms))}" data-flow-cache-ttl="${escapeHtml(String(m.cache_ttl_secs ?? 300))}" style="width:${cache.pct}%"></i></div>
      </div>` : ""}
      ${cost ? `<div class="flow-metric-foot"><span>${t("Custo da sessão")}</span><span class="flow-cost">${escapeHtml(cost)}</span></div>` : ""}
    </div>`;
  }

  return `<button type="button" class="flow-agent-card" data-session="${escapeHtml(agent.session_id)}" aria-label="${escapeHtml(`${agent.title} · ${stateLabel}`)}">
    <div class="flow-agent-head">
      ${renderBrandBox(agent.agent_kind || agent.title, agentMark, icon)}
      <span class="flow-agent-copy">
        <strong>${escapeHtml(agent.title || agent.session_id)}</strong>
        <small>${escapeHtml(workspaceName ? `${workspaceName} · ${stateLabel}` : stateLabel)}</small>
      </span>
      <span class="flow-dot ${dotTone}" aria-hidden="true"></span>
    </div>
    ${metricsHtml}
  </button>`;
}

/** Renders the read-only step detail card/panel for a selected Flow node. */
export function renderFlowNodeDetail(run, node, { escapeHtml, icon, agentMark }) {
  if (!run || !node) return "";
  const info = flowNodeStateInfo(node.state);
  const provider = node.provider || run.provider || "";
  const titles = new Map((run.nodes ?? []).map((item) => [item.id, item.title || item.id]));
  const deps = (node.depends_on ?? []).length
    ? node.depends_on.map((id) => titles.get(id) ?? id).join(", ")
    : t("Nenhuma");
  const duration = formatDurationMs(node.duration_ms) || "—";
  const cost = formatMicrosUsd(node.cost_micros, { showZero: true });
  const filesInfo = node.files_changed > 0
    ? `${node.files_changed} (+${node.additions || 0} / −${node.deletions || 0})`
    : "—";
  const testsInfo = node.tests_passed === true
    ? t("Passaram")
    : node.tests_passed === false
      ? t("Falharam")
      : "—";

  return `<section class="flow-detail" id="flow-node-detail" aria-label="${t("Detalhe da etapa")}">
    <div class="flow-detail-head">
      <div class="flow-detail-title">
        ${renderBrandBox(provider, agentMark, icon)}
        <div>
          <strong>${escapeHtml(node.title || node.id)}</strong>
          <small>${escapeHtml(providerLabel(provider) || run.id)}</small>
        </div>
      </div>
      <button type="button" class="icon-button" data-action="flow-node-close" aria-label="${t("Fechar detalhe")}">${icon("x", "icon-sm")}</button>
    </div>
    <dl class="flow-kv">
      <dt>${t("Estado")}</dt><dd><span class="flow-dot ${info.tone}" aria-hidden="true"></span> ${escapeHtml(info.label)}</dd>
      ${node.model ? `<dt>${t("Modelo")}</dt><dd class="mono">${escapeHtml(node.model)}</dd>` : ""}
      <dt>${t("Duração")}</dt><dd class="mono">${escapeHtml(duration)}</dd>
      <dt>${t("Custo")}</dt><dd class="mono">${escapeHtml(cost)}</dd>
      <dt>${t("Arquivos")}</dt><dd class="mono">${escapeHtml(filesInfo)}</dd>
      <dt>${t("Testes")}</dt><dd>${escapeHtml(testsInfo)}</dd>
      ${node.verdict ? `<dt>${t("Parecer")}</dt><dd>${escapeHtml(String(node.verdict))}</dd>` : ""}
      ${node.commit ? `<dt>Commit</dt><dd class="mono">${escapeHtml(String(node.commit).slice(0, 12))}</dd>` : ""}
      <dt>${t("Depende de")}</dt><dd>${escapeHtml(deps)}</dd>
    </dl>
    ${node.summary ? `<div class="flow-detail-summary"><h5>${t("Resumo")}</h5><pre class="flow-out" data-flow-out-node="${escapeHtml(node.id)}">${escapeHtml(node.summary)}</pre></div>` : ""}
  </section>`;
}

/** Renders the complete Flow view (responsive for mobile, tablet, and wide desktop). */
export function renderFlowView(controller, {
  escapeHtml,
  icon,
  agentMark,
  workspaces = [],
  approvals = null,
  hasMetrics = false,
  onServer = false,
  now = Date.now(),
  wide = false,
  control = null,
  online = true,
}) {
  const wsName = new Map(workspaces.map((ws) => [String(ws.id), ws.name]));
  const { attention, runs, agents, queue } = controller.view;
  const activeRun = controller.activeRun();
  const picked = control ? null : controller.selectedNode();
  const runActions = (run, scope) => (control && run ? control.renderRunActions(run, scope, { escapeHtml, online }) : "");
  // A plan waiting for review can be answered where it asks for attention.
  const askActions = (item) => {
    if (!control || item.kind !== "run_plan") return "";
    return runActions(runs.find((run) => run.id === item.run_id), "ask");
  };
  const startButton = control
    ? `<button type="button" class="button compact primary fc-new" data-fc-new${online ? "" : " disabled"}>${icon("plus", "icon-sm")} ${t("Nova execução")}</button>`
    : "";

  const attentionSection = `<section class="flow-section" aria-label="${t("Precisa de você")}">
    <div class="flow-sec-head">
      <h3>${t("Precisa de você")}</h3>
      <span class="flow-count">${attention.length}</span>
    </div>
    ${attention.length
      ? `<div class="flow-ask-list">${attention.map((item) => renderAttentionCard(item, { escapeHtml, icon, approvals, now, extra: askActions(item), shownRunId: activeRun?.id })).join("")}</div>`
      : `<p class="flow-hint">${t("Nada pendente. Os agentes seguem sozinhos.")}</p>`}
  </section>`;

  let runsBody;
  if (!controller.loaded) {
    runsBody = `<div class="flow-card"><p class="flow-empty-inline">${t("Carregando Flow…")}</p></div>`;
  } else if (!activeRun) {
    runsBody = `<div class="flow-card"><p class="flow-empty-inline">${onServer ? t("Orbit Server não executa o Orquestrador.") : t("Nenhuma execução do Orquestrador ainda.")}</p></div>`;
  } else {
    const others = runs.filter((r) => r.id !== activeRun.id).slice(0, 6);
    const othersHtml = others.length
      ? `<div class="flow-past-runs">
          <div class="flow-sec-head"><h3>${t("Execuções anteriores")}</h3><span class="flow-count">${others.length}</span></div>
          <div class="list-group">${others.map((r) => {
            const st = flowRunStatusInfo(r.status);
            const cost = formatMicrosUsd(r.cost_micros);
            return `<button type="button" class="session-row run-row" data-flow-run-select="${escapeHtml(r.id)}" aria-label="${escapeHtml(`${r.task || r.id} · ${st.label}`)}">
              <span class="flow-dot ${st.tone}" aria-hidden="true"></span>
              <span class="session-copy"><strong>${escapeHtml(r.task || r.id)}</strong><small>${t("{0} · {1} de {2}", escapeHtml(providerLabel(r.provider) || r.provider), Number(r.nodes_done) || 0, Number(r.nodes_total) || 0)}</small></span>
              ${cost ? `<span class="flow-cost">${escapeHtml(cost)}</span>` : ""}
            </button>`;
          }).join("")}</div>
        </div>`
      : "";
    const selected = control?.node?.runId === activeRun.id ? control.node.nodeId : picked?.node?.id ?? null;
    runsBody = `${renderRunCard(activeRun, selected, { escapeHtml, icon, agentMark, now, actions: runActions(activeRun, "run") })}
      ${picked ? renderFlowNodeDetail(picked.run, picked.node, { escapeHtml, icon, agentMark }) : ""}
      ${othersHtml}`;
  }

  const runsSection = `<section class="flow-section" aria-label="${t("Flow ao vivo")}">
    <div class="flow-sec-head">
      <h3>${t("Flow ao vivo")}</h3>
      <span class="flow-sec-tools">${activeRun ? `<span class="flow-count">${escapeHtml(flowRunStatusInfo(activeRun.status).label)}</span>` : ""}${startButton}</span>
    </div>
    ${runsBody}
  </section>`;

  const totalCostMicros = agents.reduce((sum, a) => sum + (Number(a.metrics?.cost_micros) || 0), 0);
  const totalCost = formatMicrosUsd(totalCostMicros);

  const economySummary = hasMetrics && agents.some((a) => a.metrics)
    ? `<div class="flow-eco-summary">
        <div>
          <span class="flow-eco-label">${t("Sessões abertas")}</span>
          <strong class="flow-eco-val">${agents.length}</strong>
        </div>
        ${totalCost ? `<div>
          <span class="flow-eco-label">${t("Custo estimado")}</span>
          <strong class="flow-eco-val mono">${escapeHtml(totalCost)}</strong>
        </div>` : ""}
      </div>`
    : "";

  const agentsSection = `<section class="flow-section" aria-label="${t("Agentes abertos")}">
    <div class="flow-sec-head">
      <h3>${t("Agentes abertos")}</h3>
      <span class="flow-count">${agents.length}</span>
    </div>
    ${economySummary}
    ${agents.length
      ? `<div class="flow-agent-list">${agents.map((agent) => renderAgentCard(agent, wsName.get(String(agent.workspace_id)) ?? "", { escapeHtml, icon, agentMark, now })).join("")}</div>`
      : `<p class="flow-hint">${t("Nenhum agente aberto no momento.")}</p>`}
  </section>`;

  const queueSection = queue.length
    ? `<section class="flow-section" aria-label="${t("Fila de pedidos")}">
        <div class="flow-sec-head">
          <h3>${t("Fila de pedidos")}</h3>
          <span class="flow-count">${queue.length}</span>
        </div>
        <div class="list-group">
          ${queue.map((item) => {
            const st = flowQueueStateLabel(item.state);
            const ws = wsName.get(String(item.workspace_id)) ?? "";
            return `<div class="flow-queue-row">
              <span class="flow-dot ${st.tone}" aria-hidden="true"></span>
              <span class="flow-queue-copy">
                <strong>${escapeHtml(item.text || "—")}${item.truncated ? "…" : ""}</strong>
                <small>${escapeHtml(ws ? `${ws} · ${st.label}` : st.label)}</small>
              </span>
            </div>`;
          }).join("")}
        </div>
      </section>`
    : "";

  const truncatedNotice = (controller.truncated || controller.metricsTruncated)
    ? `<p class="flow-hint flow-trunc">${t("Parte dos itens antigos foi omitida para caber na conexão.")}</p>`
    : "";

  if (wide) {
    return `<div class="flow-layout wide" data-flow-root>
      <div class="flow-col-main">
        ${attentionSection}
        ${runsSection}
        ${queueSection}
        ${truncatedNotice}
      </div>
      <aside class="flow-col-side" aria-label="${t("Economia e agentes")}">
        ${agentsSection}
      </aside>
    </div>`;
  }

  return `<div class="flow-layout" data-flow-root>
    ${attentionSection}
    ${runsSection}
    ${agentsSection}
    ${queueSection}
    ${truncatedNotice}
  </div>`;
}
