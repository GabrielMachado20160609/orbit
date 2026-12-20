// Pure helpers for the mobile UI (no DOM access, covered by tests/ui.test.mjs).

const STATUS = {
  idle: { label: "Ocioso", tone: "muted", attention: false },
  running: { label: "Rodando", tone: "accent", attention: false },
  awaiting_input: { label: "Precisa de você", tone: "warn", attention: true },
  awaiting_approval: { label: "Aguardando", tone: "warn", attention: true },
  done: { label: "Concluído", tone: "ok", attention: false },
  error: { label: "Erro", tone: "err", attention: false },
};

export function statusInfo(status) {
  return STATUS[status] ?? STATUS.idle;
}

export function folderName(path = "") {
  const parts = String(path).split(/[\\/]+/).filter(Boolean);
  return parts.length ? parts[parts.length - 1] : "";
}

export function relativeTime(then, now = Date.now()) {
  if (!Number.isFinite(then)) return "";
  const seconds = Math.max(0, Math.round((now - then) / 1000));
  if (seconds < 45) return "agora";
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours} h`;
  const days = Math.round(hours / 24);
  return days === 1 ? "ontem" : `${days} d`;
}

// Flattens workspaces into one row per session, attention first (stable).
export function flattenSessions(workspaces = [], statuses = new Map(), activity = new Map()) {
  const rows = [];
  for (const workspace of workspaces) {
    for (const session of workspace.sessions ?? []) {
      const status = statuses.get(session.id) ?? session.status;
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
    .sort((a, b) => Number(b.row.info.attention) - Number(a.row.info.attention) || a.index - b.index)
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
    const failed = rows.filter((row) => row.status === "error").length;
    const times = rows.map((row) => row.at).filter(Number.isFinite);
    return {
      id: String(workspace.id ?? index),
      name: workspace.name || folderName(workspace.path) || "Projeto",
      path: workspace.path ?? "",
      rows,
      attention,
      running,
      tone: attention ? "warn" : running ? "accent" : failed ? "err" : "",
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
  if (!total) return "Nenhum terminal aberto";
  const parts = [`${total} ${total === 1 ? "terminal" : "terminais"}`];
  if (project.attention) {
    parts.push(`${project.attention} ${project.attention === 1 ? "precisa" : "precisam"} de você`);
  } else if (project.running) {
    parts.push(`${project.running} rodando`);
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
  "Ctrl C": "\x03",
  "Ctrl L": "\x0c",
  "Ctrl D": "\x04",
  Enter: "\r",
  Sim: "y\r",
  "Não": "n\r",
  "↑": "\x1b[A",
  "↓": "\x1b[B",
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
  ok: { label: "Concluída", tone: "ok" },
  failed: { label: "Falhou", tone: "err" },
  stopped: { label: "Parada", tone: "muted" },
};

const SUBTASK_STATE = {
  pending: { label: "Pendente", tone: "muted" },
  running: { label: "Rodando", tone: "accent" },
  done: { label: "Concluída", tone: "ok" },
  failed: { label: "Falhou", tone: "err" },
  skipped: { label: "Pulada", tone: "muted" },
};

const TIER_LABEL = { light: "Leve", standard: "Padrão", heavy: "Pesado" };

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
    return { label: "Rodando", tone: "accent", running: true };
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
  if (connected) return "Conectado";
  if (revoked) return "Acesso revogado no desktop";
  if (reconnecting) return "Reconectando…";
  return "Sem conexão";
}

// Line shown under a saved computer: the safety number and whether the user
// already compared it with the desktop. A stored number that no longer matches
// (new keys after pairing again) counts as not checked.
export function safetyLine(number, verifiedNumber) {
  if (!number) return { text: "", verified: false };
  const verified = Boolean(verifiedNumber) && verifiedNumber === number;
  return { text: verified ? `${number} · conferido` : number, verified };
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
  { label: "Status do agente", command: "/status" },
  { label: "Compactar contexto", command: "/compact" },
  { label: "Limpar terminal", command: "clear" },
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
        name: workspace.name || folderName(workspace.path) || "Projeto",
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

function inlineMd(escaped) {
  return escaped
    .replace(/`([^`]+)`/g, '<code class="note-code">$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
    .replace(/\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g, (_m, target, alias) => `<span class="note-wiki">${alias || target}</span>`);
}

// Minimal, XSS-safe Markdown renderer for vault notes on mobile.
export function renderNoteMarkdown(markdown = "") {
  const lines = String(markdown).replace(/\r\n?/g, "\n").split("\n");
  const out = [];
  let inCode = false;
  let codeBuf = [];
  let inList = false;
  const closeList = () => {
    if (inList) {
      out.push("</ul>");
      inList = false;
    }
  };
  for (const raw of lines) {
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
    const heading = trimmed.match(/^(#{1,3})\s+(.+)$/);
    if (heading) {
      closeList();
      const lvl = heading[1].length;
      out.push(`<h${lvl + 1} class="note-h${lvl}">${inlineMd(escHtml(heading[2]))}</h${lvl + 1}>`);
      continue;
    }
    const task = trimmed.match(/^[-*]\s+\[([ xX])\]\s+(.+)$/);
    if (task) {
      if (!inList) { out.push('<ul class="note-list">'); inList = true; }
      const checked = task[1].toLowerCase() === "x";
      out.push(`<li class="note-task${checked ? " done" : ""}"><span class="note-chk">${checked ? "✓" : "○"}</span><span>${inlineMd(escHtml(task[2]))}</span></li>`);
      continue;
    }
    const bullet = trimmed.match(/^[-*]\s+(.+)$/);
    if (bullet) {
      if (!inList) { out.push('<ul class="note-list">'); inList = true; }
      out.push(`<li>${inlineMd(escHtml(bullet[1]))}</li>`);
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
