// Flow and Squad control from the phone (`flow_control` capability): start a run, approve its plan,
// stop it, rerun a step and read the details and patch of each step. The host validates everything
// again (docs/REMOTE.md, "Flow control"). No message built here can skip agent permissions.

import { t } from "./i18n.js";
import { flowNodeStateInfo, formatDurationMs, formatMicrosUsd } from "./flow.js";

/** Longest task a host accepts, in bytes of UTF-8. */
export const MAX_TASK_BYTES = 8 * 1024;
const MAX_U32 = 4_294_967_295;
/** After this long without a reply the person may try again. */
export const REPLY_TIMEOUT_MS = 20_000;
/** How long a success notice stays on the run. */
const NOTICE_MS = 6_000;
/** Lines of a patch drawn at once; a phone cannot lay out many more without freezing. */
const MAX_DIFF_LINES = 4_000;

const BUDGET_PRESETS = ["1", "2", "4", "8"];
const MODES = ["", "sequential", "parallel", "squad"];
const AGENTS = {
  claude: "Claude",
  codex: "Codex",
  agy: "Antigravity",
  copilot: "Copilot",
  opencode: "OpenCode",
  qwen: "Qwen Code",
};
const ACTIVE = new Set(["planning", "review", "running"]);
const FINISHED_NODE = new Set(["done", "failed", "skipped", "attention"]);

export function taskBytes(text) {
  return new TextEncoder().encode(String(text ?? "").trim()).length;
}

/**
 * US dollars typed by the person to integer micro-dollars, without floating point. Empty is `null`
 * (no cap) and anything that is not a positive amount is `NaN`. A comma is taken as the decimal
 * mark, except before exactly three digits, where it may be a thousands separator.
 */
export function usdToMicros(input) {
  const text = String(input ?? "").trim();
  if (!text) return null;
  const match = /^(\d*)(?:(\.)(\d{1,6})|(,)(\d{1,2}|\d{4,6}))?$/.exec(text);
  if (!match) return Number.NaN;
  const whole = match[1] || "";
  const fraction = match[3] ?? match[5] ?? "";
  if (!whole && !fraction) return Number.NaN;
  const micros = Number(whole || 0) * 1_000_000 + Number(fraction.padEnd(6, "0") || 0);
  return Number.isSafeInteger(micros) && micros > 0 ? micros : Number.NaN;
}

function positiveInteger(input, max = Number.MAX_SAFE_INTEGER) {
  const text = String(input ?? "").trim();
  if (!text) return null;
  const value = /^\d+$/.test(text) ? Number(text) : Number.NaN;
  return Number.isSafeInteger(value) && value > 0 && value <= max ? value : Number.NaN;
}

/** Validates the form. Returns `{ payload }` for `flow_start`, or `{ error }` with a host code. */
export function buildStartPayload(draft) {
  const workspaceId = String(draft.workspaceId ?? "");
  const task = String(draft.task ?? "").trim();
  if (!workspaceId) return { error: "WORKSPACE_REQUIRED" };
  if (!task) return { error: "EMPTY_TASK" };
  if (taskBytes(task) > MAX_TASK_BYTES) return { error: "TASK_TOO_LONG" };
  const budget = {
    max_cost_micros: usdToMicros(draft.cost),
    max_tokens: positiveInteger(draft.tokens),
    max_nodes: positiveInteger(draft.nodes, MAX_U32),
  };
  if (Object.values(budget).some(Number.isNaN)) return { error: "INVALID_BUDGET" };
  const payload = { workspace_id: workspaceId, task };
  if (MODES.includes(draft.mode) && draft.mode) payload.mode = draft.mode;
  if (Object.hasOwn(AGENTS, draft.agent)) payload.agent = draft.agent;
  for (const [key, value] of Object.entries(budget)) {
    if (value !== null) payload[key] = value;
  }
  return { payload };
}

/** What the person reads for a code of `orbit_core::remote::flow_errors`. */
export function flowErrorText(code) {
  switch (code) {
    case "FLOW_CONTROL_UNSUPPORTED": return t("O computador não permite controlar o Flow por aqui.");
    case "WORKSPACE_REQUIRED": return t("Escolha um projeto.");
    case "WORKSPACE_NOT_FOUND": return t("Esse projeto não está mais aberto no computador.");
    case "EMPTY_TASK": return t("Descreva a tarefa.");
    case "TASK_TOO_LONG": return t("A tarefa passa de 8 KiB. Encurte o texto.");
    case "UNKNOWN_MODE": return t("O computador não conhece esse modo.");
    case "UNKNOWN_AGENT": return t("O computador não conhece esse agente.");
    case "AGENT_UNAVAILABLE": return t("Esse agente não está instalado no computador.");
    case "INVALID_BUDGET": return t("Os limites precisam ser números maiores que zero.");
    case "ORCHESTRATOR_BUSY": return t("Já há uma execução ativa. Conclua ou pare antes.");
    case "RUN_NOT_FOUND": return t("Essa execução não está mais aberta no computador.");
    case "NODE_NOT_FOUND": return t("Etapa não encontrada.");
    case "NOT_AWAITING_APPROVAL": return t("Esse plano não está mais aguardando aprovação.");
    case "NOT_RUNNING": return t("A execução já terminou.");
    case "CANNOT_RERUN": return t("Não dá para rodar essa etapa de novo: ela não terminou, uma dependência falhou ou o orçamento acabou.");
    case "SKIPS_PERMISSIONS": return t("Essa execução ignora as permissões dos agentes. Aprove ou rode de novo só no computador; daqui dá para parar.");
    case "UNKNOWN_ACTION": return t("O computador não conhece essa ação. Atualize o Orbit.");
    case "NO_DIFF": return t("Essa etapa não tem alterações para mostrar.");
    case "DIFF_FAILED": return t("O computador não conseguiu ler o diff.");
    case "NO_REPLY": return t("O computador não respondeu. Confira a execução antes de tentar de novo.");
    case "OFFLINE": return t("Sem conexão com o computador.");
    default: return t("O computador recusou o pedido.");
  }
}

/** Splits a unified diff into typed lines; `+` and `-` only mean something inside a hunk. */
export function parseUnifiedDiff(diff) {
  const lines = String(diff ?? "").split("\n");
  if (lines.at(-1) === "") lines.pop();
  let inHunk = false;
  return lines.map((text) => {
    if (text.startsWith("diff --git") || text.startsWith("diff --cc")) {
      inHunk = false;
      return { kind: "file", text };
    }
    if (text.startsWith("@@")) {
      inHunk = true;
      return { kind: "hunk", text };
    }
    if (inHunk && text.startsWith("+")) return { kind: "add", text };
    if (inHunk && text.startsWith("-")) return { kind: "del", text };
    if (inHunk && !text.startsWith("\\")) return { kind: "context", text };
    return { kind: "meta", text };
  });
}

/** Whether the host would accept running `nodeId` again. It still has the last word. */
export function canRerunNode(run, nodeId) {
  if (!run || run.status === "planning" || run.status === "review") return false;
  const nodes = run.nodes ?? [];
  const node = nodes.find((item) => item.id === nodeId);
  if (!node || !FINISHED_NODE.has(node.state)) return false;
  return (node.depends_on ?? []).every((id) => {
    const dep = nodes.find((item) => item.id === id);
    // A step cut from a large view cannot be judged here.
    return !dep || dep.state === "done";
  });
}

function emptyDraft() {
  return { workspaceId: "", task: "", mode: "", agent: "", cost: "", tokens: "", nodes: "", budgetOpen: false };
}

function emptyRead() {
  return { requestId: "", loading: false, data: null, error: "" };
}

/** Requests in flight and the forms of the `flow_control` screens. */
export class FlowControl {
  constructor({
    newId = () => globalThis.crypto.randomUUID(),
    schedule = (fn, ms) => setTimeout(fn, ms),
    onChange = () => {},
  } = {}) {
    this.newId = newId;
    this.schedule = schedule;
    this.onChange = onChange;
    this.clear();
  }

  /** Another computer: nothing said to the previous one counts. */
  clear() {
    this.draft = emptyDraft();
    this.start = { requestId: "", signature: "", sending: false, error: "" };
    this.pending = new Map();
    this.notices = new Map();
    this.skipRuns = new Set();
    this.confirmStop = "";
    this.node = null;
    this.expectedRunId = "";
  }

  /** The replies of this connection will not come. A start keeps its id, so a retry is safe. */
  disconnected() {
    this.start.sending = false;
    this.pending.clear();
    this.confirmStop = "";
    for (const read of [this.node?.details, this.node?.diff]) {
      if (read?.loading) Object.assign(read, { loading: false, requestId: "", error: "OFFLINE" });
    }
  }

  /** Prepares the start form, keeping what was already typed. */
  openStart(workspaces, { workspaceId = "", task = "" } = {}) {
    const ids = workspaces.map((ws) => String(ws.id));
    if (workspaceId && ids.includes(String(workspaceId))) this.draft.workspaceId = String(workspaceId);
    if (!ids.includes(this.draft.workspaceId)) this.draft.workspaceId = ids.length === 1 ? ids[0] : "";
    if (task) this.draft.task = task;
    this.start.error = "";
  }

  submitStart(send) {
    if (this.start.sending) return false;
    const { payload, error } = buildStartPayload(this.draft);
    if (error) {
      this.start.error = error;
      return false;
    }
    const signature = JSON.stringify(payload);
    // The same form sent again before an answer keeps its id, so the host does not start twice.
    if (this.start.signature !== signature || !this.start.requestId) {
      this.start.requestId = this.newId();
      this.start.signature = signature;
    }
    const requestId = this.start.requestId;
    this.start.sending = true;
    this.start.error = "";
    send({ type: "flow_start", request_id: requestId, ...payload });
    this.schedule(() => {
      if (!this.start.sending || this.start.requestId !== requestId) return;
      this.start.sending = false;
      this.start.error = "NO_REPLY";
      this.onChange();
    }, REPLY_TIMEOUT_MS);
    return true;
  }

  /** Returns `null` for a reply nobody is waiting for. */
  onStarted(message) {
    if (!this.start.requestId || message?.request_id !== this.start.requestId) return null;
    this.start = { requestId: "", signature: "", sending: false, error: "" };
    if (!message.ok) {
      this.start.error = message.error || "UNKNOWN";
      return { ok: false };
    }
    this.draft = emptyDraft();
    this.expectedRunId = String(message.run_id ?? "");
    return { ok: true, runId: this.expectedRunId };
  }

  sendControl(runId, action, nodeId, send) {
    if (this.pending.has(runId)) return false;
    const requestId = this.newId();
    this.pending.set(runId, { requestId, action, nodeId: nodeId ?? "" });
    this.notices.delete(runId);
    this.confirmStop = "";
    const message = { type: "flow_control", request_id: requestId, run_id: runId, action };
    if (nodeId) message.node_id = nodeId;
    send(message);
    this.schedule(() => {
      if (this.pending.get(runId)?.requestId !== requestId) return;
      this.pending.delete(runId);
      this.notices.set(runId, { ok: false, error: "NO_REPLY" });
      this.onChange();
    }, REPLY_TIMEOUT_MS);
    return true;
  }

  onControlAck(message) {
    const runId = String(message?.run_id ?? "");
    const sent = this.pending.get(runId);
    if (!sent || sent.requestId !== message.request_id) return false;
    this.pending.delete(runId);
    if (message.error === "SKIPS_PERMISSIONS") this.skipRuns.add(runId);
    const notice = { ok: Boolean(message.ok), action: sent.action, error: message.ok ? "" : (message.error || "UNKNOWN") };
    this.notices.set(runId, notice);
    if (notice.ok) {
      this.schedule(() => {
        if (this.notices.get(runId) !== notice) return;
        this.notices.delete(runId);
        this.onChange();
      }, NOTICE_MS);
      // The step runs again: what was read about it is old.
      if (sent.action === "rerun" && this.node?.runId === runId) this.node.stale = true;
    }
    return true;
  }

  openNode(runId, nodeId, send) {
    this.node = { runId, nodeId, tab: "details", details: emptyRead(), diff: emptyRead(), seen: "", stale: false };
    this.read("details", send);
  }

  closeNode() {
    this.node = null;
  }

  setTab(tab, send) {
    if (!this.node || (tab !== "details" && tab !== "diff")) return;
    this.node.tab = tab;
    const read = this.node[tab];
    if (!read.loading && !read.data) this.read(tab, send);
  }

  /** Asks the host for the details or the patch of the open step. */
  read(which, send) {
    const node = this.node;
    if (!node) return;
    const read = node[which];
    const requestId = this.newId();
    Object.assign(read, { requestId, loading: true, error: "" });
    send({
      type: which === "diff" ? "read_flow_diff" : "read_flow_node",
      request_id: requestId,
      run_id: node.runId,
      node_id: node.nodeId,
    });
    this.schedule(() => {
      if (!read.loading || read.requestId !== requestId) return;
      Object.assign(read, { loading: false, requestId: "", error: "NO_REPLY" });
      this.onChange();
    }, REPLY_TIMEOUT_MS);
  }

  onNodeDetails(message) {
    return this.settle("details", message);
  }

  onDiff(message) {
    return this.settle("diff", message);
  }

  settle(which, message) {
    const read = this.node?.[which];
    if (!read?.loading || message?.request_id !== read.requestId) return false;
    Object.assign(read, {
      loading: false,
      requestId: "",
      data: message.error && which === "details" && !message.status ? null : message,
      error: message.error && (which === "diff" || !message.status) ? message.error : "",
    });
    return true;
  }

  /** A new view of the host: drops what no longer applies and reads the open step again if it moved. */
  onView(view, { send, nodeOpen = false } = {}) {
    const runs = view?.runs ?? [];
    const confirming = runs.find((run) => `${run.id}` === this.confirmStop.split("\n")[1]);
    if (this.confirmStop && !ACTIVE.has(confirming?.status)) this.confirmStop = "";
    if (!nodeOpen || !this.node) return;
    const live = runs.find((run) => run.id === this.node.runId)?.nodes?.find((n) => n.id === this.node.nodeId);
    if (!live) return;
    const seen = `${live.state}:${live.commit ?? ""}`;
    const moved = this.node.seen && this.node.seen !== seen;
    this.node.seen = seen;
    if (!moved && !this.node.stale) return;
    this.node.stale = false;
    this.node.diff = emptyRead();
    this.read("details", send);
    if (this.node.tab === "diff") this.read("diff", send);
  }

  // ---- Rendering ----

  /** Approve and stop buttons of an active run, with the outcome of the last request. */
  renderRunActions(run, scope, { escapeHtml, online = true }) {
    const id = escapeHtml(run.id);
    const sent = this.pending.get(run.id);
    const notice = this.notices.get(run.id);
    const skips = this.skipRuns.has(run.id);
    const off = sent || !online ? " disabled" : "";
    let buttons = "";
    if (ACTIVE.has(run.status)) {
      if (this.confirmStop === `${scope}\n${run.id}`) {
        buttons = `<p class="fc-confirm-text">${t("Parar esta execução? O que está em andamento é interrompido.")}</p>
          <div class="fc-actions">
            <button type="button" class="button compact danger-soft" data-fc-action="stop" data-fc-run="${id}"${off}>${t("Parar execução")}</button>
            <button type="button" class="button compact subtle" data-fc-keep>${t("Manter")}</button>
          </div>`;
      } else {
        const stop = `<button type="button" class="button compact subtle fc-stop" data-fc-confirm="${scope}" data-fc-run="${id}"${off}>${sent?.action === "stop" ? t("Parando…") : t("Parar")}</button>`;
        const approve = run.status === "review" && !skips
          ? `<button type="button" class="button compact primary" data-fc-action="approve_plan" data-fc-run="${id}"${off}>${sent?.action === "approve_plan" ? t("Aprovando…") : t("Aprovar plano")}</button>`
          : "";
        buttons = `<div class="fc-actions">${stop}${approve}</div>`;
      }
    }
    const explain = skips && ACTIVE.has(run.status) && notice?.error !== "SKIPS_PERMISSIONS"
      ? `<p class="fc-note warn">${flowErrorText("SKIPS_PERMISSIONS")}</p>`
      : "";
    return `${buttons}${explain}${this.renderNotice(notice)}`;
  }

  renderNotice(notice) {
    if (!notice) return "";
    if (!notice.ok) return `<p class="fc-note err" role="alert">${flowErrorText(notice.error)}</p>`;
    const text = notice.action === "approve_plan"
      ? t("Plano aprovado.")
      : notice.action === "stop" ? t("Execução parada.") : t("Etapa na fila para rodar de novo.");
    return `<p class="fc-note ok" role="status">${text}</p>`;
  }

  renderStartSheet({ escapeHtml, icon, workspaces = [], busy = false, online = true }) {
    const draft = this.draft;
    const { sending, error } = this.start;
    const bytes = taskBytes(draft.task);
    const modeLabels = { "": t("Modo padrão"), sequential: t("Sequencial"), parallel: t("Paralelo"), squad: "Squad" };
    const option = (value, label, selected) => `<option value="${escapeHtml(value)}"${selected === value ? " selected" : ""}>${escapeHtml(label)}</option>`;
    const number = (id, label, value, mode, placeholder) => `<label class="fc-field"><span>${label}</span>
      <input id="${id}" class="field mono" inputmode="${mode}" autocomplete="off" maxlength="16" value="${escapeHtml(value)}" placeholder="${placeholder}"></label>`;
    return `<div class="approval-overlay fc-overlay" id="flow-sheet" data-action="sheet-close"><div class="approval-sheet fc-sheet" role="dialog" aria-modal="true" aria-label="${t("Nova execução do Flow")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Nova execução")}</h3><button type="button" class="icon-button" data-action="sheet-close" aria-label="${t("Fechar")}">${icon("x", "icon-sm")}</button></div>
      <form id="flow-start-form" class="fc-form" novalidate>
        <label class="fc-field"><span>${t("Projeto")}</span>
          <select id="fc-workspace" class="field" required>
            ${option("", t("Escolha um projeto"), draft.workspaceId)}
            ${workspaces.map((ws) => option(String(ws.id), ws.name, draft.workspaceId)).join("")}
          </select></label>
        <label class="fc-field"><span>${t("Tarefa")}</span>
          <textarea id="fc-task" class="field" rows="4" placeholder="${t("Descreva a tarefa…")}" required>${escapeHtml(draft.task)}</textarea>
          <small class="fc-count${bytes > MAX_TASK_BYTES ? " over" : ""}" id="fc-task-count">${t("{0} de {1} bytes", bytes, MAX_TASK_BYTES)}</small></label>
        <div class="fc-field"><span>${t("Modo")}</span>
          <div class="seg full" role="group" aria-label="${t("Modo")}">${MODES.map((mode) => `<button type="button" class="seg-option${draft.mode === mode ? " active" : ""}" data-fc-mode="${mode}" aria-pressed="${draft.mode === mode}">${modeLabels[mode]}</button>`).join("")}</div></div>
        <label class="fc-field"><span>${t("Agente que planeja")}</span>
          <select id="fc-agent" class="field">
            ${option("", t("Padrão do computador"), draft.agent)}
            ${Object.entries(AGENTS).map(([value, label]) => option(value, label, draft.agent)).join("")}
          </select></label>
        <details class="fc-budget" id="fc-budget"${draft.budgetOpen ? " open" : ""}>
          <summary>${t("Limites de orçamento (opcional)")}</summary>
          <div class="fc-presets" role="group" aria-label="${t("Teto de custo")}">${BUDGET_PRESETS.map((value) => `<button type="button" class="fc-preset${draft.cost === value ? " active" : ""}" data-fc-budget="${value}" aria-pressed="${draft.cost === value}">US$ ${value}</button>`).join("")}</div>
          ${number("fc-cost", t("Custo máximo (US$)"), draft.cost, "decimal", t("Sem limite"))}
          <div class="fc-pair">
            ${number("fc-tokens", t("Máximo de tokens"), draft.tokens, "numeric", t("Sem limite"))}
            ${number("fc-nodes", t("Máximo de etapas"), draft.nodes, "numeric", t("Sem limite"))}
          </div>
          <p class="fc-hint">${t("Custo e tokens são conferidos entre uma etapa e outra; uma etapa em andamento pode passar do teto.")}</p>
        </details>
        <p class="fc-safety">${icon("lock", "icon-sm")}<span>${t("O plano sempre espera a sua aprovação e os agentes nunca ignoram permissões.")}</span></p>
        ${busy && error !== "ORCHESTRATOR_BUSY" ? `<p class="fc-note warn">${flowErrorText("ORCHESTRATOR_BUSY")}</p>` : ""}
        ${error ? `<p class="fc-note err" role="alert">${flowErrorText(error)}</p>` : ""}
        <button type="submit" class="button primary large wide"${sending || !online ? " disabled" : ""}>${sending ? t("Enviando…") : t("Planejar execução")}</button>
      </form>
    </div></div>`;
  }

  renderNodeSheet({ escapeHtml, icon, run, isCurrent = false, online = true }) {
    const open = this.node;
    if (!open) return "";
    const live = run?.nodes?.find((item) => item.id === open.nodeId);
    const details = open.details.data;
    const info = flowNodeStateInfo(live?.state ?? details?.status);
    const title = details?.title || live?.title || open.nodeId;
    const agentId = details?.agent || live?.provider || run?.provider || "";
    const sub = [details?.role ? roleLabel(details.role) : "", AGENTS[agentId] ?? agentId, live?.model].filter(Boolean);
    const tab = (id, label) => `<button type="button" role="tab" class="seg-option${open.tab === id ? " active" : ""}" data-fc-tab="${id}" aria-selected="${open.tab === id}">${label}</button>`;

    let actions = "";
    if (run && isCurrent) {
      const sent = this.pending.get(run.id);
      const notice = this.notices.get(run.id);
      if (this.skipRuns.has(run.id)) {
        actions = `<p class="fc-note warn">${flowErrorText("SKIPS_PERMISSIONS")}</p>`;
      } else {
        const button = canRerunNode(run, open.nodeId)
          ? `<button type="button" class="button primary wide" data-fc-action="rerun" data-fc-run="${escapeHtml(run.id)}" data-fc-node="${escapeHtml(open.nodeId)}"${sent || !online ? " disabled" : ""}>${icon("refresh", "icon-sm")} ${sent?.action === "rerun" ? t("Enviando…") : t("Rodar etapa de novo")}</button>`
          : "";
        actions = `${button}${this.renderNotice(notice)}`;
      }
    }

    return `<div class="approval-overlay fc-overlay" id="flow-sheet" data-action="sheet-close"><div class="approval-sheet fc-sheet" role="dialog" aria-modal="true" aria-label="${t("Detalhe da etapa")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head fc-head">
        <div class="fc-title"><h3>${escapeHtml(title)}</h3>
          <small><span class="flow-dot ${info.tone}" aria-hidden="true"></span> ${escapeHtml([info.label, ...sub].join(" · "))}</small></div>
        <button type="button" class="icon-button" data-action="sheet-close" aria-label="${t("Fechar")}">${icon("x", "icon-sm")}</button>
      </div>
      <div class="seg full fc-tabs" role="tablist">${tab("details", t("Detalhes"))}${tab("diff", "Diff")}</div>
      <div class="fc-body">${open.tab === "diff" ? this.renderDiff({ escapeHtml, online }) : this.renderDetails({ escapeHtml, live, online })}</div>
      ${actions ? `<div class="fc-foot">${actions}</div>` : ""}
    </div></div>`;
  }

  renderReadState(read, loading, { online }) {
    if (read.error) {
      return `<p class="fc-note ${read.error === "NO_DIFF" ? "warn" : "err"}" role="alert">${flowErrorText(read.error)}</p>
        ${read.error === "NO_DIFF" ? "" : `<button type="button" class="button compact subtle" data-fc-retry${online ? "" : " disabled"}>${t("Tentar de novo")}</button>`}`;
    }
    return read.loading && !read.data ? `<p class="flow-empty-inline">${loading}</p>` : "";
  }

  renderDetails({ escapeHtml, live, online }) {
    const read = this.node.details;
    const data = read.data;
    const state = this.renderReadState(read, t("Carregando etapa…"), { online });
    if (!data) return state;
    const files = data.files ?? [];
    const block = (heading, html) => `<section class="fc-block"><h4>${heading}</h4>${html}</section>`;
    const facts = [
      live?.duration_ms != null ? [t("Duração"), formatDurationMs(live.duration_ms)] : null,
      live?.cost_micros > 0 ? [t("Custo"), formatMicrosUsd(live.cost_micros)] : null,
      data.verdict ? [t("Parecer"), verdictLabel(data.verdict)] : null,
      data.commit ? ["Commit", String(data.commit).slice(0, 12)] : null,
    ].filter(Boolean);
    return `${state}
      ${data.truncated ? `<p class="fc-note warn">${t("Parte do conteúdo foi cortada para caber na conexão.")}</p>` : ""}
      ${facts.length ? `<dl class="flow-kv">${facts.map(([key, value]) => `<dt>${key}</dt><dd>${escapeHtml(value)}</dd>`).join("")}</dl>` : ""}
      ${data.error ? block(t("Erro"), `<pre class="fc-out err">${escapeHtml(data.error)}</pre>`) : ""}
      ${data.summary ? block(t("Resumo"), `<p class="fc-text">${escapeHtml(data.summary)}</p>`) : ""}
      ${files.length ? block(t("Arquivos alterados ({0})", files.length), `<ul class="fc-files">${files.map((file) => `<li><span>${escapeHtml(file.path)}</span><b class="add">+${Number(file.additions) || 0}</b><b class="del">−${Number(file.deletions) || 0}</b></li>`).join("")}</ul>`) : ""}
      ${data.tests ? block(t("Testes"), `<p class="fc-text${String(data.tests).startsWith("failed") ? " err" : ""}">${escapeHtml(testsLabel(data.tests))}</p>`) : ""}
      ${data.output ? block(t("Fim da saída"), `<pre class="fc-out">${escapeHtml(data.output)}</pre>`) : ""}
      ${!facts.length && !data.summary && !data.error && !files.length && !data.tests && !data.output ? `<p class="flow-empty-inline">${t("Essa etapa ainda não relatou nada.")}</p>` : ""}`;
  }

  renderDiff({ escapeHtml, online }) {
    const read = this.node.diff;
    const state = this.renderReadState(read, t("Carregando diff…"), { online });
    const data = read.data;
    if (!data || read.error) return state;
    const lines = parseUnifiedDiff(data.diff);
    const shown = lines.slice(0, MAX_DIFF_LINES);
    return `<p class="fc-commit">${data.commit ? `Commit <span class="mono">${escapeHtml(String(data.commit).slice(0, 12))}</span>` : t("Alterações ainda sem commit")}</p>
      ${data.truncated || lines.length > shown.length ? `<p class="fc-note warn">${t("O diff foi cortado. Veja o restante no computador.")}</p>` : ""}
      ${shown.length
        ? `<div class="fc-diff" tabindex="0" role="region" aria-label="Diff"><div>${shown.map((line) => `<div class="fc-line ${line.kind}">${escapeHtml(line.text) || " "}</div>`).join("")}</div></div>`
        : `<p class="flow-empty-inline">${t("Diff vazio.")}</p>`}`;
  }
}

function roleLabel(role) {
  const names = {
    architect: t("Arquiteto"),
    coder: t("Programador"),
    researcher: t("Pesquisador"),
    tester: t("Testador"),
    critic: t("Revisor"),
    docs: t("Documentação"),
  };
  return names[role] ?? role;
}

function verdictLabel(verdict) {
  const names = { approved: t("Aprovado"), changes_requested: t("Pediu mudanças"), blocked: t("Bloqueado") };
  return names[verdict] ?? String(verdict);
}

function testsLabel(tests) {
  const match = /^(passed|failed): ?([\s\S]*)$/.exec(String(tests));
  if (!match) return String(tests);
  const result = match[1] === "passed" ? t("Passaram") : t("Falharam");
  return match[2] ? `${result}: ${match[2]}` : result;
}
