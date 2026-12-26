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
  return value === "screen" ? "screen" : "blocks";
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
      selectionBackground: "rgba(91, 108, 224, 0.22)",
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
    selectionBackground: "rgba(123, 147, 255, 0.25)",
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
};

/** Marca do agente pelo id ou pelo nome que o computador manda ("Codex CLI"); vazio se não há. */
export function agentMark(name = "") {
  const text = String(name).toLowerCase();
  if (text.includes("codex")) return AGENT_MARKS.codex;
  if (text.includes("claude")) return AGENT_MARKS.claude;
  if (text.includes("antigravity") || text === "agy") return AGENT_MARKS.agy;
  return "";
}
