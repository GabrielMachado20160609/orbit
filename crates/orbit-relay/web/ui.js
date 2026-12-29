// Pure helpers for the mobile UI (no DOM access, covered by tests/ui.test.mjs).

import { t } from "./i18n.js";

const STATUS = {
  idle: { label: t("Ocioso"), tone: "muted", attention: false },
  running: { label: t("Rodando"), tone: "accent", attention: false },
  awaiting_input: { label: t("Precisa de você"), tone: "warn", attention: true },
  awaiting_approval: { label: t("Pede permissão"), tone: "warn", attention: true },
  // The agent finished and is free: it tells, but nothing waits for an answer.
  finished: { label: t("Terminou"), tone: "ok", attention: false },
  done: { label: t("Concluído"), tone: "ok", attention: false },
  error: { label: t("Erro"), tone: "err", attention: false },
};

export function statusInfo(status) {
  return STATUS[status] ?? STATUS.idle;
}

// Status of a session or of an `agent_status` message. The computer says "finished" beside
// `awaiting_input`, so that older phones keep working.
export function statusOf(source) {
  return source?.finished ? "finished" : source?.status;
}

export function folderName(path = "") {
  const parts = String(path).split(/[\\/]+/).filter(Boolean);
  return parts.length ? parts[parts.length - 1] : "";
}

export function relativeTime(then, now = Date.now()) {
  if (!Number.isFinite(then)) return "";
  const seconds = Math.max(0, Math.round((now - then) / 1000));
  if (seconds < 45) return t("agora");
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours} h`;
  const days = Math.round(hours / 24);
  return days === 1 ? t("ontem") : `${days} d`;
}

// How long until a moment ahead, such as a quota reset ("em 3 h").
export function timeUntil(then, now = Date.now()) {
  if (!Number.isFinite(then)) return "";
  const minutes = Math.ceil((then - now) / 60_000);
  if (minutes <= 0) return t("agora");
  if (minutes < 60) return t("em {0} min", minutes);
  const hours = Math.round(minutes / 60);
  if (hours < 48) return t("em {0} h", hours);
  return t("em {0} dias", Math.round(hours / 24));
}

// Who needs you first, then who finished, then the computer's order.
function urgency(row) {
  return row.info.attention ? 2 : row.status === "finished" ? 1 : 0;
}

// Projects hidden on the computer go to the end, so that the first one is never hidden.
export function hiddenLast(workspaces = []) {
  return [...workspaces.filter((workspace) => !workspace.hidden), ...workspaces.filter((workspace) => workspace.hidden)];
}

// Something is running, waits for the person or just finished.
export function sessionBusy(row) {
  return urgency(row) > 0 || row.status === "running";
}

// The hidden projects apart. Closed, their group still lists the ones with something going on.
export function splitHidden(projects = [], open = false) {
  const hidden = projects.filter((project) => project.hidden);
  return {
    shown: projects.filter((project) => !project.hidden),
    hidden,
    listed: open ? hidden : hidden.filter((project) => project.rows.some(sessionBusy)),
  };
}

// Flattens workspaces into one row per session, attention first (stable).
export function flattenSessions(workspaces = [], statuses = new Map(), activity = new Map()) {
  const rows = [];
  for (const workspace of workspaces) {
    for (const session of workspace.sessions ?? []) {
      const status = statuses.get(session.id) ?? statusOf(session);
      const info = statusInfo(status);
      rows.push({
        id: session.id,
        title: session.title,
        kind: session.kind,
        status,
        info,
        folder: folderName(workspace.path) || workspace.name || "",
        at: activity.get(session.id) ?? null,
        hidden: Boolean(workspace.hidden),
      });
    }
  }
  return rows
    .map((row, index) => ({ row, index }))
    .sort((a, b) => urgency(b.row) - urgency(a.row) || a.index - b.index)
    .map(({ row }) => row);
}

// Groups sessions by project (desktop workspace) for the project-first list.
// Projects that need you come first, then the desktop's order; projects with no
// open terminal go last (they still show, to start one there). Rows inside a
// project keep flattenSessions' order.
export function groupByProject(workspaces = [], statuses = new Map(), activity = new Map()) {
  const projects = workspaces.map((workspace, index) => {
    const rows = flattenSessions([workspace], statuses, activity);
    const attention = rows.filter((row) => row.info.attention).length;
    const running = rows.filter((row) => row.status === "running").length;
    const finished = rows.filter((row) => row.status === "finished").length;
    const failed = rows.filter((row) => row.status === "error").length;
    const times = rows.map((row) => row.at).filter(Number.isFinite);
    return {
      id: String(workspace.id ?? index),
      name: workspace.name || folderName(workspace.path) || t("Projeto"),
      path: workspace.path ?? "",
      hidden: Boolean(workspace.hidden),
      rows,
      attention,
      running,
      finished,
      tone: attention ? "warn" : running ? "accent" : failed ? "err" : finished ? "ok" : "",
      at: times.length ? Math.max(...times) : null,
      index,
    };
  });
  const rank = (project) => (project.attention ? 0 : project.rows.length ? 1 : 2);
  return projects
    .sort((a, b) => rank(a) - rank(b) || a.index - b.index)
    .map(({ index, ...project }) => project);
}

// One-line summary under a project's name: "3 terminais · 1 precisa de você".
export function projectSummary(project = {}) {
  const total = project.rows?.length ?? 0;
  if (!total) return t("Nenhum terminal aberto");
  const parts = [total === 1 ? t("1 terminal") : t("{0} terminais", total)];
  if (project.attention) {
    parts.push(project.attention === 1 ? t("1 precisa de você") : t("{0} precisam de você", project.attention));
  } else if (project.running) {
    parts.push(t("{0} rodando", project.running));
  } else if (project.finished) {
    parts.push(project.finished === 1 ? t("1 terminou") : t("{0} terminaram", project.finished));
  }
  return parts.join(" · ");
}

// "projects" (default) or "all", as saved by the toggle on Início.
export function sessionViewMode(value) {
  return value === "all" ? "all" : "projects";
}

// Pulls a pairing URL out of whatever a QR code or the clipboard produced.
export function extractPairingUrl(text = "") {
  const match = String(text).match(/https?:\/\/[^\s"'<>]+/);
  if (!match) return null;
  const url = match[0];
  const hash = url.split("#")[1] ?? "";
  const params = new URLSearchParams(hash);
  return params.get("code") && params.get("dpk") ? url : null;
}

export const KEY_SEQUENCES = {
  Esc: "\x1b",
  Tab: "\t",
  "Shift Tab": "\x1b[Z",
  "Ctrl C": "\x03",
  "Ctrl L": "\x0c",
  "Ctrl D": "\x04",
  Enter: "\r",
  Sim: "y\r",
  "Não": "n\r",
  "↑": "\x1b[A",
  "↓": "\x1b[B",
  "←": "\x1b[D",
  "→": "\x1b[C",
  PgUp: "\x1b[5~",
  PgDn: "\x1b[6~",
};

const PROMPT = /^(\S{0,40}?[$#%>❯])\s+(\S.*)$/;
const EXIT = /\bexit(?:\s+code)?[:\s]+(\d+)\b/i;

// Splits terminal text into command blocks like the desktop does: a prompt
// line starts a block, the rest is output; a non-zero exit marks the block.
export function parseBlocks(text = "", limit = 300) {
  const blocks = [];
  let current = null;
  const flush = () => { if (current) blocks.push(current); current = null; };
  const lines = String(text).replace(/\r\n?/g, "\n").split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  for (const line of lines) {
    const prompt = PROMPT.exec(line);
    if (prompt) {
      flush();
      current = { command: line, output: [], exit: null };
      continue;
    }
    if (!current) current = { command: "", output: [], exit: null };
    current.output.push(line);
    const exit = EXIT.exec(line);
    if (exit) current.exit = Number(exit[1]);
  }
  flush();
  return blocks.slice(-limit).map((block) => ({
    ...block,
    failed: block.exit !== null && block.exit !== 0,
  }));
}

// Orchestrator graph ------------------------------------------------------

const RUN_STATUS = {
  ok: { label: t("Concluída"), tone: "ok" },
  failed: { label: t("Falhou"), tone: "err" },
  stopped: { label: t("Parada"), tone: "muted" },
};

const SUBTASK_STATE = {
  pending: { label: t("Pendente"), tone: "muted" },
  running: { label: t("Rodando"), tone: "accent" },
  done: { label: t("Concluída"), tone: "ok" },
  failed: { label: t("Falhou"), tone: "err" },
  skipped: { label: t("Pulada"), tone: "muted" },
};

const TIER_LABEL = { light: t("Leve"), standard: t("Padrão"), heavy: t("Pesado") };

export function subtaskStateInfo(state) {
  return SUBTASK_STATE[state] ?? SUBTASK_STATE.pending;
}

export function tierLabel(tier) {
  return TIER_LABEL[tier] ?? String(tier ?? "");
}

// A run still running has no finished_at and no failed/stopped marker; the
// desktop reports "failed" for any non-all-done run, so check subtasks too.
export function runStatusInfo(run = {}) {
  const subtasks = run.subtasks ?? [];
  if (!run.stopped && !run.finished_at && subtasks.some((task) => task.state === "running" || task.state === "pending")) {
    return { label: t("Rodando"), tone: "accent", running: true };
  }
  return { ...(RUN_STATUS[run.status] ?? RUN_STATUS.failed), running: false };
}

export function runProgress(run = {}) {
  const subtasks = run.subtasks ?? [];
  return { done: subtasks.filter((task) => task.state === "done").length, total: subtasks.length };
}

export function truncate(text = "", max = 24) {
  const chars = Array.from(String(text));
  return chars.length <= max ? chars.join("") : `${chars.slice(0, Math.max(0, max - 1)).join("")}…`;
}

export const GRAPH = { column: 168, nodeWidth: 152, nodeHeight: 44, gap: 16, titleChars: 18 };

// Lays subtasks out in columns by dependency depth (depth = 1 + deepest
// dependency, like dependency_levels on the desktop). Unknown dependencies are
// ignored and cycles are cut defensively, so it always terminates.
export function layoutGraph(subtasks = [], options = {}) {
  const { column, nodeWidth, nodeHeight, gap, titleChars } = { ...GRAPH, ...options };
  const list = (Array.isArray(subtasks) ? subtasks : []).filter((task) => task && task.id != null);
  const byId = new Map();
  for (const task of list) if (!byId.has(String(task.id))) byId.set(String(task.id), task);
  const depth = new Map();
  const visiting = new Set();
  const depthOf = (id) => {
    if (depth.has(id)) return depth.get(id);
    if (visiting.has(id)) return 0;
    visiting.add(id);
    const deps = (byId.get(id).depends_on ?? []).map(String).filter((dep) => dep !== id && byId.has(dep));
    const value = deps.length ? 1 + Math.max(...deps.map(depthOf)) : 0;
    visiting.delete(id);
    depth.set(id, value);
    return value;
  };
  const rows = new Map();
  const nodes = [];
  for (const [id, task] of byId) {
    const level = depthOf(id);
    const row = rows.get(level) ?? 0;
    rows.set(level, row + 1);
    const label = String(task.title ?? "").trim() || id;
    nodes.push({
      id,
      title: truncate(label, titleChars),
      fullTitle: label,
      state: task.state ?? "pending",
      tier: task.tier ?? "",
      dependsOn: (task.depends_on ?? []).map(String).filter((dep) => byId.has(dep) && dep !== id),
      depth: level,
      x: level * column,
      y: row * (nodeHeight + gap),
    });
  }
  const edges = [];
  for (const node of nodes) {
    for (const dep of node.dependsOn) edges.push({ from: dep, to: node.id });
  }
  const columns = nodes.length ? Math.max(...nodes.map((node) => node.depth)) + 1 : 0;
  const maxRows = nodes.length ? Math.max(...rows.values()) : 0;
  return {
    nodes,
    edges,
    width: columns ? (columns - 1) * column + nodeWidth : 0,
    height: maxRows ? maxRows * nodeHeight + (maxRows - 1) * gap : 0,
  };
}

/** Longest wait between automatic reconnection attempts (same cap as the desktop). */
export const RECONNECT_MAX_MS = 30000;

/** Wait before reconnection attempt `attempt` (0-based): 1s, 2s, 4s ... up to 30s. */
export function reconnectDelay(attempt = 0) {
  const step = Math.max(0, Math.min(Number(attempt) || 0, 16));
  return Math.min(1000 * 2 ** step, RECONNECT_MAX_MS);
}

/**
 * Saved computer to reconnect to when the app opens: the one used last, or
 * the only one saved. With several and no record of the last, the user picks.
 */
export function pickAutoDesktop(desktops = [], lastId = null) {
  if (!desktops.length) return null;
  return desktops.find((desktop) => desktop.id === lastId) ?? (desktops.length === 1 ? desktops[0] : null);
}

/** Status line under the computer name: connected, reconnecting or offline. */
export function connectionLabel({ connected = false, reconnecting = false, revoked = false } = {}) {
  if (connected) return t("Conectado");
  if (revoked) return t("Acesso revogado no desktop");
  if (reconnecting) return t("Reconectando…");
  return t("Sem conexão");
}

// A drop shorter than this (the phone waking up) shows nothing.
const OFFLINE_GRACE_MS = 1500;

// The strip that says the screen is no longer live: what is lost and from when the data is.
// `null` while connected. `delay` is how long the strip still waits before it shows.
export function offlineNotice({ connected = false, revoked = false, name = "", lastHeard = 0, offlineAt = 0, now = Date.now() } = {}) {
  if (connected || !name) return null;
  const at = lastHeard ? new Date(lastHeard).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : "";
  return {
    title: revoked ? t("Este celular não tem mais acesso a {0}", name) : t("Sem conexão com {0}", name),
    detail: at ? t("A tela mostra o que havia às {0}.", at) : "",
    retry: !revoked,
    delay: Math.max(0, OFFLINE_GRACE_MS - (now - offlineAt)),
  };
}

// Line shown under a saved computer: the safety number and whether the user
// already compared it with the desktop. A stored number that no longer matches
// (new keys after pairing again) counts as not checked.
export function safetyLine(number, verifiedNumber) {
  if (!number) return { text: "", verified: false };
  const verified = Boolean(verifiedNumber) && verifiedNumber === number;
  return { text: verified ? t("{0} · conferido", number) : number, verified };
}

export const MAX_DESKTOP_NAME = 40;

// Name typed for a saved computer: spaces collapsed, at most 40 characters,
// null when nothing is left (the old name stays).
export function cleanDesktopName(value) {
  const name = String(value ?? "").replace(/\s+/g, " ").trim();
  if (!name) return null;
  return Array.from(name).slice(0, MAX_DESKTOP_NAME).join("").trim();
}

export const TERM_FONT_MIN = 10;
export const TERM_FONT_MAX = 18;
export const TERM_FONT_DEFAULT = 13;

export function clampTermFontSize(value) {
  const n = Math.round(Number(value));
  if (!Number.isFinite(n)) return TERM_FONT_DEFAULT;
  return Math.max(TERM_FONT_MIN, Math.min(TERM_FONT_MAX, n));
}

export function themeMode(value) {
  return value === "dark" || value === "light" ? value : "system";
}

export function terminalViewMode(value) {
  return value === "blocks" ? "blocks" : "screen";
}

export const DEFAULT_SNIPPETS = [
  { label: "Git status", command: "git status -sb" },
  { label: "Git diff", command: "git diff --stat" },
  { label: t("Status do agente"), command: "/status" },
  { label: t("Compactar contexto"), command: "/compact" },
  { label: t("Limpar terminal"), command: "clear" },
];

export const MAX_SNIPPETS = 24;

export function normalizeSnippets(list) {
  if (!Array.isArray(list)) return DEFAULT_SNIPPETS.map((item) => ({ ...item }));
  const cleaned = [];
  for (const item of list) {
    if (!item || typeof item !== "object") continue;
    const command = String(item.command ?? "").trim();
    if (!command) continue;
    const label = String(item.label ?? "").replace(/\s+/g, " ").trim() || truncate(command, 28);
    cleaned.push({ label: truncate(label, 40), command: command.slice(0, 500) });
    if (cleaned.length >= MAX_SNIPPETS) break;
  }
  return cleaned;
}

export function addSnippet(list, label, command) {
  const cmd = String(command ?? "").trim();
  if (!cmd) return normalizeSnippets(list);
  const name = String(label ?? "").replace(/\s+/g, " ").trim() || truncate(cmd, 28);
  const base = normalizeSnippets(list);
  return [{ label: truncate(name, 40), command: cmd.slice(0, 500) }, ...base].slice(0, MAX_SNIPPETS);
}

export function removeSnippet(list, index) {
  const base = normalizeSnippets(list);
  if (!Number.isInteger(index) || index < 0 || index >= base.length) return base;
  return [...base.slice(0, index), ...base.slice(index + 1)];
}

// Finds the workspace that owns a given session id (for the terminal tab switcher).
export function sessionProject(workspaces = [], sessionId = null) {
  if (!sessionId) return null;
  for (const workspace of workspaces) {
    const sessions = workspace.sessions ?? [];
    if (sessions.some((item) => item.id === sessionId)) {
      return {
        id: String(workspace.id ?? ""),
        name: workspace.name || folderName(workspace.path) || t("Projeto"),
        path: workspace.path ?? "",
        sessions,
      };
    }
  }
  return null;
}

// Official Orbit desktop accents (DESIGN-MINIMAL.md §2.3).
export const ORBIT_ACCENTS = [
  "#7B93FF",
  "#5EB1A6",
  "#C58AF9",
  "#E9965A",
  "#E5717F",
  "#9A9DA4",
];

export function normalizeAccent(value) {
  const upper = String(value ?? "").trim().toUpperCase();
  return ORBIT_ACCENTS.find((hex) => hex.toUpperCase() === upper) ?? ORBIT_ACCENTS[0];
}

export function formatBytes(bytes = 0) {
  const n = Number(bytes) || 0;
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(n < 10 * 1024 ? 1 : 0)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

export function pathCrumbs(relPath = "") {
  const parts = String(relPath).split("/").filter(Boolean);
  const out = [{ label: "", path: "" }];
  let acc = "";
  for (const part of parts) {
    acc = acc ? `${acc}/${part}` : part;
    out.push({ label: part, path: acc });
  }
  return out;
}

const CODE_KEYWORDS = new Set([
  "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "for", "while", "loop",
  "if", "else", "match", "return", "use", "mod", "const", "static", "async", "await",
  "move", "ref", "type", "where", "true", "false", "self", "Self", "super", "crate",
  "function", "var", "class", "import", "export", "from", "default", "new", "try",
  "catch", "finally", "throw", "null", "undefined", "def", "None", "True", "False",
  "in", "not", "and", "or", "with", "as", "pass", "break", "continue", "switch", "case",
]);

function escHtml(text) {
  return String(text).replace(/[&<>"']/g, (ch) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  })[ch]);
}

// Lightweight syntax highlighter matching DESIGN-MINIMAL.md palette (no external deps).
export function highlightCodeLine(line = "", filePath = "") {
  const raw = String(line);
  const ext = (filePath.split(".").pop() || "").toLowerCase();
  const hashComment = ["py", "sh", "bash", "zsh", "toml", "yaml", "yml", "rb", "ini"].includes(ext);
  let out = "";
  let i = 0;
  while (i < raw.length) {
    if (raw[i] === "/" && raw[i + 1] === "/") {
      out += `<span class="syn-com">${escHtml(raw.slice(i))}</span>`;
      break;
    }
    if (hashComment && raw[i] === "#") {
      out += `<span class="syn-com">${escHtml(raw.slice(i))}</span>`;
      break;
    }
    if (raw[i] === '"' || raw[i] === "'" || raw[i] === "`") {
      const q = raw[i];
      let j = i + 1;
      while (j < raw.length && raw[j] !== q) {
        if (raw[j] === "\\") j += 1;
        j += 1;
      }
      j = Math.min(raw.length, j + 1);
      out += `<span class="syn-str">${escHtml(raw.slice(i, j))}</span>`;
      i = j;
      continue;
    }
    if (/[0-9]/.test(raw[i]) && (i === 0 || !/[A-Za-z0-9_]/.test(raw[i - 1]))) {
      let j = i + 1;
      while (j < raw.length && /[0-9a-fA-FxX._]/.test(raw[j])) j += 1;
      out += `<span class="syn-num">${escHtml(raw.slice(i, j))}</span>`;
      i = j;
      continue;
    }
    if (/[A-Za-z_]/.test(raw[i])) {
      let j = i + 1;
      while (j < raw.length && /[A-Za-z0-9_]/.test(raw[j])) j += 1;
      const word = raw.slice(i, j);
      if (CODE_KEYWORDS.has(word)) {
        out += `<span class="syn-kw">${escHtml(word)}</span>`;
      } else {
        out += escHtml(word);
      }
      i = j;
      continue;
    }
    out += escHtml(raw[i]);
    i += 1;
  }
  return out;
}

export const GIT_LANE_COLORS = ORBIT_ACCENTS;

export function gitLaneColor(index = 0) {
  const n = Math.abs(Math.trunc(Number(index) || 0));
  return GIT_LANE_COLORS[n % GIT_LANE_COLORS.length];
}

export function gitStatusTone(code = "M") {
  const c = String(code).trim().toUpperCase();
  if (c === "A" || c === "?") return "ok";
  if (c === "D" || c === "U") return "err";
  return "warn";
}

// Builds the inline SVG for one commit row's branch graph (matches Orbit desktop graph.rs).
export function gitGraphRowSvg(commit = {}, { rowHeight = 46, laneStep = 14, pad = 9, maxLanes = 1 } = {}) {
  const cols = Math.max(1, Number(maxLanes) || Number(commit.width) || 1);
  const w = pad * 2 + Math.max(0, cols - 1) * laneStep;
  const h = rowHeight;
  const mid = h / 2;
  const cx = (lane) => pad + lane * laneStep;
  const edges = Array.isArray(commit.edges) ? commit.edges : [];
  const paths = edges.map((edge) => {
    const color = gitLaneColor(edge.color);
    const x1 = cx(edge.from);
    const x2 = cx(edge.to);
    if (edge.half === "top") {
      const d = x1 === x2
        ? `M${x1} 0 L${x2} ${mid}`
        : `M${x1} 0 C${x1} ${mid * 0.55} ${x2} ${mid * 0.45} ${x2} ${mid}`;
      return `<path d="${d}" fill="none" stroke="${color}" stroke-width="1.6" stroke-linecap="round"/>`;
    }
    const d = x1 === x2
      ? `M${x1} ${mid} L${x2} ${h}`
      : `M${x1} ${mid} C${x1} ${mid + mid * 0.55} ${x2} ${mid + mid * 0.45} ${x2} ${h}`;
    return `<path d="${d}" fill="none" stroke="${color}" stroke-width="1.6" stroke-linecap="round"/>`;
  }).join("");
  const nx = cx(Number(commit.lane) || 0);
  const nodeColor = gitLaneColor(commit.color);
  const isMerge = Array.isArray(commit.parents) && commit.parents.length > 1;
  const node = isMerge
    ? `<circle cx="${nx}" cy="${mid}" r="4.2" fill="var(--surface)" stroke="${nodeColor}" stroke-width="2"/>`
    : `<circle cx="${nx}" cy="${mid}" r="3.6" fill="${nodeColor}"/>`;
  return `<svg class="git-graph-svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" aria-hidden="true">${paths}${node}</svg>`;
}

export function formatUsdCents(cents = 0) {
  const n = Math.max(0, Number(cents) || 0) / 100;
  return `$${n.toFixed(2).replace(".", ",")}`;
}

export function formatCompactCount(value = 0) {
  const n = Math.max(0, Number(value) || 0);
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1).replace(".", ",")}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n < 10_000 ? 1 : 0).replace(".", ",")}k`;
  return String(Math.round(n));
}

const MAX_LINK_LABEL = 512;
const MAX_LINK_URL = 2048;
const HTML_STOP_ENTITY = /^&(?:lt|gt|quot|#39);/;

function safeHttpHref(escapedUrl) {
  if (!escapedUrl || escapedUrl.length > MAX_LINK_URL) return null;
  const raw = String(escapedUrl).replace(/&amp;/g, "&");
  try {
    const parsed = new URL(raw);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    return escHtml(parsed.href);
  } catch {
    return null;
  }
}

function replaceMarkdownLinks(text, hold) {
  let out = "";
  let pos = 0;
  while (pos < text.length) {
    const open = text.indexOf("[", pos);
    if (open < 0) {
      out += text.slice(pos);
      break;
    }
    if (text[open + 1] === "[") {
      out += text.slice(pos, open + 2);
      pos = open + 2;
      continue;
    }
    const close = text.indexOf("]", open + 1);
    if (close < 0) {
      out += text.slice(pos);
      break;
    }
    const labelLen = close - open - 1;
    if (labelLen === 0 || labelLen > MAX_LINK_LABEL || text[close + 1] !== "(") {
      out += text.slice(pos, open + 1);
      pos = open + 1;
      continue;
    }
    const label = text.slice(open + 1, close);
    const innerOpen = label.indexOf("[");
    if (innerOpen >= 0) {
      out += text.slice(pos, open + 1 + innerOpen);
      pos = open + 1 + innerOpen;
      continue;
    }
    const urlStart = close + 2;
    if (text.indexOf(")", urlStart) < 0) {
      out += text.slice(pos);
      break;
    }
    let end = urlStart;
    let depth = 0;
    let closed = false;
    let invalid = false;
    while (end < text.length && end - urlStart <= MAX_LINK_URL) {
      const ch = text[end];
      if (ch === "\u0000" || /\s/.test(ch)) {
        invalid = true;
        break;
      }
      if (ch === "&" && HTML_STOP_ENTITY.test(text.slice(end, end + 6))) {
        invalid = true;
        break;
      }
      if (ch === "(") {
        depth += 1;
        if (depth > 8) {
          invalid = true;
          break;
        }
      } else if (ch === ")") {
        if (depth === 0) {
          closed = true;
          break;
        }
        depth -= 1;
      }
      end += 1;
    }
    const rawUrl = closed && !invalid && end > urlStart ? text.slice(urlStart, end) : "";
    const href = rawUrl ? safeHttpHref(rawUrl) : null;
    if (!href) {
      out += text.slice(pos, open + 1);
      pos = open + 1;
      continue;
    }
    const renderedLabel = label
      .replace(/\*\*([^*]+)\*\*/g, (_m, inner) => `<strong>${inner}</strong>`)
      .replace(/\[\[([^\]|\[]{1,200})(?:\|([^\]\[]{1,200}))?\]\]/g, (_w, target, alias) => `<span class="note-wiki">${alias || target}</span>`);
    out += text.slice(pos, open);
    out += hold(`<a class="note-link" href="${href}" target="_blank" rel="noopener noreferrer">${renderedLabel}</a>`);
    pos = end + 1;
  }
  return out;
}

function splitTableRow(line) {
  const trimmed = line.trim();
  const inner = trimmed.replace(/^\|/, "").replace(/(^|[^\\])\|$/, "$1");
  const cells = [];
  let cur = "";
  let inCode = false;
  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i];
    if (ch === "\\" && !inCode && inner[i + 1] === "|") {
      cur += "|";
      i += 1;
      continue;
    }
    if (ch === "`") {
      inCode = !inCode;
      cur += ch;
      continue;
    }
    if (ch === "|" && !inCode) {
      cells.push(cur.trim());
      cur = "";
      continue;
    }
    cur += ch;
  }
  cells.push(cur.trim());
  return cells;
}

function parseTableAlignments(line) {
  const trimmed = line.trim();
  if (!trimmed.includes("|") || !/^[\s|:-]+$/.test(trimmed)) return null;
  const cells = splitTableRow(trimmed);
  if (!cells.length || !cells.every((cell) => /^:?-+:?$/.test(cell))) return null;
  return cells.map((cell) => {
    const left = cell.startsWith(":");
    const right = cell.endsWith(":");
    if (left && right) return "center";
    if (right) return "right";
    return "left";
  });
}

function inlineMd(escaped) {
  const tokens = [];
  const hold = (html) => {
    const id = `\u0000${tokens.length}\u0000`;
    tokens.push(html);
    return id;
  };
  let text = escaped
    .replace(/\u0000/g, "")
    .replace(/`([^`]+)`/g, (_m, code) => hold(`<code class="note-code">${code}</code>`));
  text = replaceMarkdownLinks(text, hold);
  text = text.replace(/\bhttps?:\/\/[^\s<>"'\u0000]+/g, (rawUrl) => {
    let url = rawUrl;
    let tail = "";
    const entityStop = url.search(/&(?:lt|gt|quot|#39);/);
    if (entityStop >= 0) {
      tail = url.slice(entityStop);
      url = url.slice(0, entityStop);
    }
    if (url.length > MAX_LINK_URL) return rawUrl;
    while (url.length > 0 && /[.,;:!?)]$/.test(url)) {
      const last = url[url.length - 1];
      if (last === ";" && /&amp;$/.test(url)) break;
      if (last === ")") {
        const opens = (url.match(/\(/g) || []).length;
        const closes = (url.match(/\)/g) || []).length;
        if (closes <= opens) break;
      }
      tail = last + tail;
      url = url.slice(0, -1);
    }
    const href = safeHttpHref(url);
    if (!href) return rawUrl;
    return `${hold(`<a class="note-link" href="${href}" target="_blank" rel="noopener noreferrer">${url}</a>`)}${tail}`;
  });
  text = text
    .replace(/\*\*([^*]+)\*\*/g, (_m, inner) => `<strong>${inner}</strong>`)
    .replace(/\[\[([^\]|\[]{1,200})(?:\|([^\]\[]{1,200}))?\]\]/g, (_m, target, alias) => `<span class="note-wiki">${alias || target}</span>`);
  for (let i = tokens.length - 1; i >= 0; i -= 1) {
    text = text.replaceAll(`\u0000${i}\u0000`, () => tokens[i]);
  }
  return text;
}

// Minimal, XSS-safe Markdown renderer for vault notes and agent messages on mobile.
export function renderNoteMarkdown(markdown = "") {
  const lines = String(markdown).replace(/\r\n?/g, "\n").split("\n");
  const out = [];
  let inCode = false;
  let codeBuf = [];
  let listTag = null;
  const closeList = () => {
    if (listTag) {
      out.push(`</${listTag}>`);
      listTag = null;
    }
  };
  const openList = (tag, start = 1) => {
    if (listTag === tag) return;
    closeList();
    const startAttr = tag === "ol" && start > 1 ? ` start="${start}"` : "";
    out.push(`<${tag} class="note-list"${startAttr}>`);
    listTag = tag;
  };
  for (let i = 0; i < lines.length; i += 1) {
    const raw = lines[i];
    if (raw.trim().startsWith("```")) {
      closeList();
      if (inCode) {
        out.push(`<pre class="note-pre">${escHtml(codeBuf.join("\n"))}</pre>`);
        codeBuf = [];
        inCode = false;
      } else {
        inCode = true;
      }
      continue;
    }
    if (inCode) {
      codeBuf.push(raw);
      continue;
    }
    const trimmed = raw.trim();
    if (!trimmed) {
      closeList();
      continue;
    }
    if (trimmed.includes("|") && i + 1 < lines.length) {
      const aligns = parseTableAlignments(lines[i + 1]);
      if (aligns) {
        const headers = splitTableRow(trimmed);
        if (headers.length === aligns.length) {
          closeList();
          const alignClass = (idx) => (aligns[idx] === "left" ? "" : ` class="align-${aligns[idx]}"`);
          const thead = `<thead><tr>${headers.map((cell, idx) => `<th${alignClass(idx)}>${inlineMd(escHtml(cell))}</th>`).join("")}</tr></thead>`;
          const bodyRows = [];
          i += 1;
          while (i + 1 < lines.length) {
            const nextTrimmed = lines[i + 1].trim();
            if (!nextTrimmed || nextTrimmed.startsWith("```") || !nextTrimmed.includes("|")) break;
            i += 1;
            const cells = splitTableRow(nextTrimmed);
            const row = headers.map((_h, idx) => `<td${alignClass(idx)}>${inlineMd(escHtml(cells[idx] ?? ""))}</td>`).join("");
            bodyRows.push(`<tr>${row}</tr>`);
          }
          const tbody = bodyRows.length ? `<tbody>${bodyRows.join("")}</tbody>` : "";
          out.push(`<div class="note-table-wrap"><table class="note-table">${thead}${tbody}</table></div>`);
          continue;
        }
      }
    }
    const heading = trimmed.match(/^(#{1,3})\s+(.+)$/);
    if (heading) {
      closeList();
      const lvl = heading[1].length;
      out.push(`<h${lvl + 1} class="note-h${lvl}">${inlineMd(escHtml(heading[2]))}</h${lvl + 1}>`);
      continue;
    }
    const task = trimmed.match(/^[-*]\s+\[([ xX])\]\s+(.+)$/);
    if (task) {
      openList("ul");
      const checked = task[1].toLowerCase() === "x";
      out.push(`<li class="note-task${checked ? " done" : ""}"><span class="note-chk">${checked ? "✓" : "○"}</span><span>${inlineMd(escHtml(task[2]))}</span></li>`);
      continue;
    }
    const bullet = trimmed.match(/^[-*]\s+(.+)$/);
    if (bullet) {
      openList("ul");
      out.push(`<li>${inlineMd(escHtml(bullet[1]))}</li>`);
      continue;
    }
    const ordered = trimmed.match(/^(\d+)[.)]\s+(.+)$/);
    if (ordered) {
      openList("ol", Number(ordered[1]));
      out.push(`<li>${inlineMd(escHtml(ordered[2]))}</li>`);
      continue;
    }
    closeList();
    out.push(`<p class="note-p">${inlineMd(escHtml(trimmed))}</p>`);
  }
  closeList();
  if (inCode && codeBuf.length) {
    out.push(`<pre class="note-pre">${escHtml(codeBuf.join("\n"))}</pre>`);
  }
  return out.join("");
}

// Wide-screen desktop PWA layout (Orbit Server Phase 1c).
export const WIDE_BREAKPOINT = 900;
export const REMOTE_COLS_MIN = 20;
export const REMOTE_COLS_MAX = 500;
export const REMOTE_ROWS_MIN = 5;
export const REMOTE_ROWS_MAX = 200;

export function isWideViewport(width = 0) {
  return Number(width) >= WIDE_BREAKPOINT;
}

export function hasCapability(capabilities = [], name = "") {
  return Array.isArray(capabilities) && capabilities.includes(name);
}

/** Áreas que só o app do computador tem: o Orquestrador e a tela de uso não existem no
 *  orbit-server, e as telas delas ficariam vazias para sempre. */
export function desktopOnlyAreas(capabilities = []) {
  return !hasCapability(capabilities, "server");
}

export function clampRemoteSize(cols = 80, rows = 24) {
  const c = Math.round(Number(cols) || 80);
  const r = Math.round(Number(rows) || 24);
  return {
    cols: Math.max(REMOTE_COLS_MIN, Math.min(REMOTE_COLS_MAX, c)),
    rows: Math.max(REMOTE_ROWS_MIN, Math.min(REMOTE_ROWS_MAX, r)),
  };
}

export function computeTerminalSize(widthPx = 0, heightPx = 0, { cellWidth = 8.4, cellHeight = 19 } = {}) {
  const w = Math.max(0, Number(widthPx) || 0);
  const h = Math.max(0, Number(heightPx) || 0);
  const cols = Math.floor(w / Math.max(4, cellWidth));
  const rows = Math.floor(h / Math.max(10, cellHeight));
  return clampRemoteSize(cols, rows);
}

export function orbitXtermTheme(accent = ORBIT_ACCENTS[0], light = false) {
  if (light) {
    return {
      background: "#F9F9F8",
      foreground: "#1C1D20",
      cursor: accent,
      cursorAccent: "#F9F9F8",
      selectionBackground: "rgba(91, 108, 224, 0.22)",
      selectionInactiveBackground: "rgba(91, 108, 224, 0.12)",
      overviewRulerBorder: "transparent",
      black: "#1C1D20",
      red: "#D1434B",
      green: "#2E8B57",
      yellow: "#B7791F",
      blue: "#4F67E8",
      magenta: "#8E4EC6",
      cyan: "#2D8A80",
      white: "#6E717A",
      brightBlack: "#8E929B",
      brightRed: "#E0525A",
      brightGreen: "#3AA368",
      brightYellow: "#D69E2E",
      brightBlue: "#7B93FF",
      brightMagenta: "#A970D8",
      brightCyan: "#43A89C",
      brightWhite: "#1C1D20",
    };
  }
  return {
    background: "#111214",
    foreground: "#F0F1F4",
    cursor: accent,
    cursorAccent: "#111214",
    selectionBackground: "rgba(123, 147, 255, 0.25)",
    selectionInactiveBackground: "rgba(123, 147, 255, 0.14)",
    overviewRulerBorder: "transparent",
    black: "#18191C",
    red: "#EB6C78",
    green: "#72C686",
    yellow: "#E6AD55",
    blue: "#7B93FF",
    magenta: "#C58AF9",
    cyan: "#5EB1A6",
    white: "#D4D7DE",
    brightBlack: "#636773",
    brightRed: "#F28B94",
    brightGreen: "#8ED8A0",
    brightYellow: "#F0C37A",
    brightBlue: "#9BB0FF",
    brightMagenta: "#D7A9FF",
    brightCyan: "#7DC9BF",
    brightWhite: "#F8F9FB",
  };
}

// Same limit as `MAX_REMOTE_MESSAGE_BYTES` in orbit-core: encrypted and in base64 the message
// still has to fit the relay's 256 KiB frame.
export const MAX_REMOTE_MESSAGE_BYTES = 180 * 1024;

export function fitsRelayFrame(message) {
  const json = JSON.stringify(message);
  return json.length <= MAX_REMOTE_MESSAGE_BYTES
    && new TextEncoder().encode(json).length <= MAX_REMOTE_MESSAGE_BYTES;
}

/** Splits terminal input in parts of up to `max` UTF-16 units, never in the middle of a character. */
export function inputChunks(text, max = 16000) {
  const chunks = [];
  let start = 0;
  while (start < text.length) {
    let end = Math.min(start + max, text.length);
    const last = text.charCodeAt(end - 1);
    if (end < text.length && end - start > 1 && last >= 0xd800 && last <= 0xdbff) end -= 1;
    chunks.push(text.slice(start, end));
    start = end;
  }
  return chunks;
}

// Marca de cada agente, nas cores dela e sem tingir pelo estado. Origem e regras em
// `assets/brands/README.md`.
const AGENT_MARKS = {
  claude: '<svg class="agent-mark" viewBox="0 0 94 94" aria-hidden="true"><path fill="#D97757" d="M18.7657 62.4437L37.1822 52.1167L37.4857 51.2122L37.1822 50.7085H36.2715L33.1852 50.5208L22.6615 50.2391L13.5545 49.8636L4.70044 49.3942L2.47428 48.9248L0.399902 46.1553L0.602281 44.794L2.47428 43.5266L5.15579 43.7613L11.0754 44.1837L19.98 44.794L26.4055 45.1695L35.9679 46.1553H37.4857L37.6881 45.545L37.1822 45.1695L36.7774 44.794L27.5692 38.5508L17.6021 31.9791L12.3908 28.1769L9.60812 26.2524L8.19147 24.4686L7.58433 20.5256L10.1141 17.7091L13.5545 17.9438L14.4146 18.1785L17.9056 20.8542L25.343 26.6279L35.0572 33.7629L36.4739 34.9364L37.0443 34.5514L37.1316 34.2792L36.4739 33.1996L31.212 23.6706L25.596 13.9539L23.0663 9.91695L22.4086 7.52296C22.1538 6.51831 22.0038 5.68714 22.0038 4.65957L24.8877 0.716544L26.5067 0.200195L30.4025 0.716544L32.0215 2.12477L34.4501 7.66379L38.3458 16.3478L44.4172 28.1769L46.188 31.6975L47.1493 34.9364L47.5035 35.9222H48.1106V35.3589L48.6166 28.6933L49.5273 20.5256L50.438 10.0108L50.7415 7.05356L52.2088 3.48605L55.1433 1.56148L57.42 2.64112L59.292 5.31674L59.039 7.05356L57.926 14.2824L55.7504 25.5952L54.3337 33.1996H55.1433L56.1046 32.2138L59.9497 27.1442L66.3752 19.0704L69.2085 15.8784L72.5478 12.3579L74.6728 10.668H78.7203L81.6548 15.0804L80.3394 19.6337L76.1906 24.8911L72.7502 29.3504L67.8172 35.9595L64.7562 41.2734L65.0307 41.7118L65.7681 41.6489L76.8989 39.255L82.9197 38.1753L90.1041 36.9549L93.3422 38.457L93.6963 40.006L92.4315 43.151L84.7411 45.0287L75.7353 46.8594L62.3244 50.0164L62.1759 50.1358L62.3512 50.3958L68.399 50.9432L70.9794 51.084H77.3037L89.0922 51.9759L92.1785 53.9944L93.9999 56.4822L93.6963 58.4068L88.9404 60.8008L82.5655 59.2987L67.6401 55.7312L62.5301 54.4638H61.8217V54.8862L66.0717 59.064L73.9139 66.1051L83.6786 75.2116L84.1845 77.4648L82.9197 79.2485L81.6042 79.0608L73.0032 72.5829L69.6639 69.6726L62.1759 63.3356H61.67V63.9928L63.3902 66.5276L72.5478 80.2812L73.0032 84.5059L72.3454 85.8672L69.9675 86.7121L67.3871 86.2427L61.9735 78.6852L56.4587 70.2359L52.0064 62.6315L51.4687 62.971L48.8189 91.2654L47.6047 92.7206L44.7714 93.8002L42.3934 92.0164L41.1286 89.1061L42.3934 83.3324L43.9113 75.8219L45.1255 69.8604L46.2386 62.4437L46.9184 59.9661L46.8583 59.8003L46.3153 59.8916L40.7238 67.5603L32.2239 79.0608L25.4948 86.2427L23.8758 86.8999L21.0931 85.4447L21.3461 82.863L22.9145 80.5629L32.2239 68.7338L37.8399 61.3641L41.4594 57.1337L41.4242 56.5218L41.2244 56.5048L16.489 72.6299L12.0873 73.1932L10.1647 71.4094L10.4176 68.4991L11.3283 67.5603L18.7657 62.4437Z"/></svg>',
  codex: '<svg class="agent-mark official" viewBox="0 0 24 24" aria-hidden="true"><path d="M9.81648 9.47276V7.7074C9.81648 7.55872 9.87226 7.44716 10.0023 7.37291L13.5517 5.32883C14.0348 5.05012 14.6109 4.92009 15.2055 4.92009C17.4354 4.92009 18.8478 6.64833 18.8478 8.48794C18.8478 8.61797 18.8478 8.76665 18.8291 8.91534L15.1497 6.7597C14.9268 6.62967 14.7036 6.62967 14.4807 6.7597L9.81648 9.47276ZM18.1043 16.3484V12.13C18.1043 11.8698 17.9928 11.684 17.7698 11.554L13.1056 8.84091L14.6294 7.96746C14.7594 7.89321 14.871 7.89321 15.001 7.96746L18.5504 10.0115C19.5725 10.6063 20.26 11.8698 20.26 13.0962C20.26 14.5084 19.4238 15.8093 18.1043 16.3482V16.3484ZM8.7201 12.6319L7.19632 11.74C7.06629 11.6657 7.01052 11.5541 7.01052 11.4055V7.31731C7.01052 5.32901 8.53429 3.82371 10.597 3.82371C11.3776 3.82371 12.1021 4.08395 12.7155 4.54847L9.05477 6.66698C8.83183 6.79701 8.72028 6.98282 8.72028 7.24306V12.632L8.7201 12.6319ZM12 14.5273L9.81648 13.3009V10.6993L12 9.47294L14.1833 10.6993V13.3009L12 14.5273ZM13.403 20.1765C12.6224 20.1765 11.8979 19.9163 11.2845 19.4517L14.9452 17.3332C15.1682 17.2032 15.2797 17.0174 15.2797 16.7571V11.3682L16.8221 12.2601C16.9522 12.3343 17.008 12.4459 17.008 12.5946V16.6827C17.008 18.671 15.4655 20.1763 13.403 20.1763V20.1765ZM8.99881 16.0326L5.44944 13.9885C4.42731 13.3938 3.73985 12.1302 3.73985 10.9038C3.73985 9.47294 4.59465 8.19075 5.91396 7.6518V11.8886C5.91396 12.1489 6.02552 12.3347 6.24845 12.4647L10.8942 15.1591L9.37043 16.0326C9.2404 16.1068 9.12884 16.1068 8.99881 16.0326ZM8.79453 19.0801C6.69468 19.0801 5.15225 17.5006 5.15225 15.5494C5.15225 15.4007 5.1709 15.252 5.18938 15.1033L8.85013 17.2218C9.07307 17.3519 9.29618 17.3519 9.51911 17.2218L14.1833 14.5274V16.2928C14.1833 16.4415 14.1276 16.553 13.9975 16.6273L10.4482 18.6714C9.96498 18.9501 9.38891 19.0801 8.79435 19.0801H8.79453ZM13.403 21.2913C15.6515 21.2913 17.5283 19.6933 17.9558 17.5748C20.037 17.0359 21.375 15.0847 21.375 13.0964C21.375 11.7956 20.8176 10.532 19.8141 9.62144C19.907 9.23117 19.9628 8.84091 19.9628 8.45081C19.9628 5.79353 17.8071 3.80506 15.317 3.80506C14.8154 3.80506 14.3322 3.87931 13.849 4.04665C13.0127 3.22898 11.8606 2.70868 10.597 2.70868C8.34848 2.70868 6.47174 4.30671 6.04417 6.42521C3.96297 6.96416 2.625 8.91534 2.625 10.9036C2.625 12.2045 3.18243 13.468 4.1859 14.3786C4.093 14.7688 4.03722 15.1591 4.03722 15.5492C4.03722 18.2065 6.19285 20.195 8.68297 20.195C9.18462 20.195 9.6678 20.1207 10.151 19.9534C10.9871 20.771 12.1393 21.2913 13.403 21.2913Z"/></svg>',
  agy: '<img class="agent-mark" alt="" src="data:image/png;base64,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">',
  copilot: '<svg class="agent-mark mono" viewBox="0 0 24 24" aria-hidden="true"><path d="M23.922 16.992c-.861 1.495-5.859 5.023-11.922 5.023-6.063 0-11.061-3.528-11.922-5.023A.641.641 0 0 1 0 16.736v-2.869a.841.841 0 0 1 .053-.22c.372-.935 1.347-2.292 2.605-2.656.167-.429.414-1.055.644-1.517a10.195 10.195 0 0 1-.052-1.086c0-1.331.282-2.499 1.132-3.368.397-.406.89-.717 1.474-.952 1.399-1.136 3.392-2.093 6.122-2.093 2.731 0 4.767.957 6.166 2.093.584.235 1.077.546 1.474.952.85.869 1.132 2.037 1.132 3.368 0 .368-.014.733-.052 1.086.23.462.477 1.088.644 1.517 1.258.364 2.233 1.721 2.605 2.656a.832.832 0 0 1 .053.22v2.869a.641.641 0 0 1-.078.256ZM12.172 11h-.344a4.323 4.323 0 0 1-.355.508C10.703 12.455 9.555 13 7.965 13c-1.725 0-2.989-.359-3.782-1.259a2.005 2.005 0 0 1-.085-.104L4 11.741v6.585c1.435.779 4.514 2.179 8 2.179 3.486 0 6.565-1.4 8-2.179v-6.585l-.098-.104s-.033.045-.085.104c-.793.9-2.057 1.259-3.782 1.259-1.59 0-2.738-.545-3.508-1.492a4.323 4.323 0 0 1-.355-.508h-.016.016Zm.641-2.935c.136 1.057.403 1.913.878 2.497.442.544 1.134.938 2.344.938 1.573 0 2.292-.337 2.657-.751.384-.435.558-1.15.558-2.361 0-1.14-.243-1.847-.705-2.319-.477-.488-1.319-.862-2.824-1.025-1.487-.161-2.192.138-2.533.529-.269.307-.437.808-.438 1.578v.021c0 .265.021.562.063.893Zm-1.626 0c.042-.331.063-.628.063-.894v-.02c-.001-.77-.169-1.271-.438-1.578-.341-.391-1.046-.69-2.533-.529-1.505.163-2.347.537-2.824 1.025-.462.472-.705 1.179-.705 2.319 0 1.211.175 1.926.558 2.361.365.414 1.084.751 2.657.751 1.21 0 1.902-.394 2.344-.938.475-.584.742-1.44.878-2.497Z"/><path d="M14.5 14.25a1 1 0 0 1 1 1v2a1 1 0 0 1-2 0v-2a1 1 0 0 1 1-1Zm-5 0a1 1 0 0 1 1 1v2a1 1 0 0 1-2 0v-2a1 1 0 0 1 1-1Z"/></svg>',
  opencode: '<svg class="agent-mark" viewBox="0 0 384 384" aria-hidden="true"><path fill="var(--mark-muted)" d="M256 160V288H128V160H256Z"/><path fill="var(--mark)" fill-rule="evenodd" clip-rule="evenodd" d="M320 352H64V32H320V352ZM256 96H128V288H256V96Z"/></svg>',
  qwen: '<img class="agent-mark" alt="" src="data:image/png;base64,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">',
};

/** Marca do agente pelo id ou pelo nome que o computador manda ("Codex CLI"); vazio se não há. */
export function agentMark(name = "") {
  const text = String(name).toLowerCase();
  if (text.includes("codex")) return AGENT_MARKS.codex;
  if (text.includes("claude")) return AGENT_MARKS.claude;
  if (text.includes("antigravity") || text === "agy") return AGENT_MARKS.agy;
  if (text.includes("copilot")) return AGENT_MARKS.copilot;
  if (text.includes("opencode") || text.includes("open code")) return AGENT_MARKS.opencode;
  if (text.includes("qwen")) return AGENT_MARKS.qwen;
  return "";
}

// Parses `major.minor.patch` with an optional leading `v`/`V`. Pre-release and
// build suffixes (`-rc.1`, `+abc`) are ignored to match `orbit_core::remote::is_newer_version`.
function parseSemver(version) {
  if (typeof version !== "string") return null;
  const trimmed = version.trim();
  const stripped = /^[vV]/.test(trimmed) ? trimmed.slice(1) : trimmed;
  const core = stripped.split(/[-+]/, 1)[0];
  const parts = core.split(".");
  if (parts.length !== 3) return null;
  const nums = [];
  for (const part of parts) {
    if (!/^\d+$/.test(part)) return null;
    nums.push(BigInt(part));
  }
  return nums;
}

// Returns whether `latest` is a higher `major.minor.patch` than `current`.
// Returns `false` when either string is missing or malformed.
export function isNewerVersion(current, latest) {
  const cur = parseSemver(current);
  const lat = parseSemver(latest);
  if (!cur || !lat) return false;
  for (let i = 0; i < 3; i += 1) {
    if (lat[i] !== cur[i]) return lat[i] > cur[i];
  }
  return false;
}

// Version without the leading `v`, or null when it is not a valid version.
export function cleanVersion(value) {
  return parseSemver(value) ? value.trim().replace(/^[vV]/, "") : null;
}

function safeHttpsUrl(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (!trimmed.startsWith("https://")) return null;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === "https:" ? parsed.href : null;
  } catch {
    return null;
  }
}

function inferHostKind(desktop, activeDesktopId, activeCapabilities) {
  if (desktop?.hostKind === "desktop" || desktop?.hostKind === "server") {
    return desktop.hostKind;
  }
  if (desktop?.id && desktop.id === activeDesktopId) {
    return desktopOnlyAreas(activeCapabilities) ? "desktop" : "server";
  }
  return null;
}

function versionStatus(version, latestVersion) {
  if (!version || !latestVersion) return "unknown";
  return isNewerVersion(version, latestVersion) ? "update" : "current";
}

// Summarizes Desktop, Server, and Relay versions and update availability.
// `status` is "update", "current" or "unknown"; `live` tells whether the version
// comes from the current connection or is the last one the host reported.
export function summarizeVersions({
  relayInfo = null,
  desktops = [],
  activeDesktopId = null,
  activeCapabilities = [],
  activeConnected = false,
} = {}) {
  const latestVersion = cleanVersion(relayInfo?.latest_version);
  const latestUrl = safeHttpsUrl(relayInfo?.latest_url);
  const list = Array.isArray(desktops) ? desktops : [];

  const pickHost = (kind) => {
    const matches = list.filter(
      (desktop) => inferHostKind(desktop, activeDesktopId, activeCapabilities) === kind,
    );
    if (!matches.length) return null;
    const active = matches.find((desktop) => desktop.id === activeDesktopId);
    if (active) return active;
    return matches.find((desktop) => cleanVersion(desktop.appVersion)) ?? matches[0];
  };

  const makeHostRow = (kind) => {
    const host = pickHost(kind);
    const version = cleanVersion(host?.appVersion);
    return {
      kind,
      version,
      latestVersion,
      latestUrl,
      status: versionStatus(version, latestVersion),
      live: Boolean(host && activeConnected && host.id === activeDesktopId),
      hostName: host?.name ? String(host.name) : null,
      paired: Boolean(host),
    };
  };

  const relayVersion = cleanVersion(relayInfo?.relay_version);
  const relayRow = {
    kind: "relay",
    version: relayVersion,
    latestVersion,
    latestUrl,
    status: versionStatus(relayVersion, latestVersion),
    live: Boolean(relayVersion),
    hostName: null,
    paired: true,
  };

  return [makeHostRow("desktop"), makeHostRow("server"), relayRow];
}
