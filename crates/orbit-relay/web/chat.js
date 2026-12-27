// The conversation of an agent tab as messages, read by the computer from the agent's own history.
// State and markup only; app.js draws it and talks to the computer. Tests in tests/chat.test.mjs.

import { t } from "./i18n.js";
import { renderNoteMarkdown } from "./ui.js";

/** An answer that does not come in this time was lost with the connection. */
const LOST_MS = 8000;
/** A message the history does not show by then was not one (`/model`, an answer to a menu). */
const PENDING_MS = 20000;

const flat = (text) => String(text ?? "").replace(/\s+/g, " ").trim();

const isUser = (item) => item.kind === "user";

/** A message and what came before it, to find its place again after the oldest ones leave. */
const anchor = (items, at) => (at < 0 ? null : JSON.stringify([items[at - 1] ?? null, items[at]]));

const MAX_TERMINAL_ITEMS = 60;
const MAX_GROUP_ACTIONS = 60;

const RULE_RE = /^[\s─━═\-_┄┈╌╍]+$/;
const BANNER_RULE_RE = /^\s*[─━═┄┈╌╍]{3,}\s+.*\s+[─━═┄┈╌╍]{3,}\s*$/;
const EMPTY_PROMPT_RE = /^\s*[>❯›$]\s*$/;
const MENU_ITEM_RE = /^\s*[>❯›]\s*\d+[.)]\s/;
const PROMPT_RE = /^\s*(?:[>❯›]\s+|(?:You|Você|User)\s*:\s*)(.+)$/i;
const QUEUED_HINT_RE = /^\s*[▸▶]\s+.+\(alt\+m\b/i;
const FOOTER_NOISE_RE = /^(?:Press up to edit queued messages\b.*|ctrl\+o to expand\b.*|alt\+m to send\b.*|\? for shortcuts\b.*|shift\+tab\b.*|esc to interrupt\b.*|executando|running|auto\s*·\s*\S+.*)$/i;
const MORE_ACTIONS_RE = /^\s*(?:\.{2,}|…)\s*(\d+)\s+more\s+actions?\b/i;
const STEP_PROGRESS_RE = /^\s*[⋮┆]\s*(\d+\/\d+\s+steps\b.*)$/i;
const TREE_STEP_RE = /^\s*[└├└│]\s*(.*)$/;
const BULLET_RE = /^\s*([●○•✓✔✗✘✻✶✳⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏⣷⣯⣟⡿⢿⣻⣽⣾])\s+(.+)$/;
const ACTION_VERB_RE = /^(?:Read|Explored|Viewed|Listed|Edit(?:ed)?|Writ(?:e|ten)|Updated|Created|Modified|Patched|Deleted|Removed|Ran|Running|Bash|Exec(?:uted)?|Shell|Command|Search(?:ed)?|Grep(?:ped)?|Glob(?:bed)?|Found|Find|Web(?:\s+Search|\s+Fetch)?|Fetch(?:ed)?|Browse(?:d)?|Agent|Subagent|Task|Thought(?:\s+for)?|Thinking|Tool|MCP|Called|Checked|Built|Tested|Compiled|[A-Z][A-Za-z0-9_.-]*\([^)]*\))\b/;

function isNoiseLine(raw) {
  const trimmed = raw.trim();
  if (!trimmed) return false;
  if (RULE_RE.test(trimmed)) return true;
  if (BANNER_RULE_RE.test(trimmed)) return true;
  if (EMPTY_PROMPT_RE.test(trimmed)) return true;
  if (QUEUED_HINT_RE.test(trimmed)) return true;
  if (FOOTER_NOISE_RE.test(trimmed)) return true;
  return false;
}

function classifyAction(body) {
  const text = body.trim();
  const failed = /\((?:failed|falhou|error|erro|exit\s+[1-9]\d*)\)|\bfailed\b|\berror:/i.test(text);
  let what = "tool";
  if (/^(?:Read|Explored|Viewed|Listed)\b/i.test(text)) what = "read";
  else if (/^(?:Edit|Write|Updated|Created|Modified|Patched|Deleted|Removed)\b/i.test(text)) what = "edit";
  else if (/^(?:Ran|Running|Bash|Exec|Shell|Command|Built|Tested|Compiled)\b/i.test(text)) what = "run";
  else if (/^(?:Search|Grep|Glob|Find|Found)\b/i.test(text)) what = "search";
  else if (/^(?:Web|Fetch|Browse)\b/i.test(text)) what = "web";
  else if (/^(?:Agent|Subagent|Task)\b/i.test(text)) what = "agent";
  const cleaned = text.replace(/\s*\(ctrl\+o to expand\)\s*$/i, "").trim();
  const subject = cleaned.length > 120 ? `${cleaned.slice(0, 119)}…` : cleaned;
  return { what, subject, failed };
}

function isMarkdownBlockLine(line) {
  const trimmed = line.trim();
  return /^(?:#{1,6}\s|[-*+]\s|\d+[.)]\s|\||```|> )/.test(trimmed);
}

function joinWrappedLines(lines) {
  const out = [];
  let inCode = false;
  for (const raw of lines) {
    const trimmed = raw.trim();
    if (trimmed.startsWith("```")) {
      inCode = !inCode;
      out.push(raw);
      continue;
    }
    if (inCode) {
      out.push(raw);
      continue;
    }
    if (!trimmed) {
      if (out.length && out[out.length - 1] !== "") out.push("");
      continue;
    }
    if (!out.length || out[out.length - 1] === "" || isMarkdownBlockLine(raw) || isMarkdownBlockLine(out[out.length - 1])) {
      out.push(trimmed);
    } else {
      out[out.length - 1] = `${out[out.length - 1]} ${trimmed}`;
    }
  }
  while (out.length && out[out.length - 1] === "") out.pop();
  return out.join("\n");
}

/**
 * Parses raw terminal text from any CLI agent (Antigravity `agy`, Codex, Copilot, OpenCode,
 * Qwen, or custom agents) into `PhoneChat` items (`user`, `actions`, `agent`).
 * Pure function with no DOM access.
 */
export function parseTerminalChat(text = "") {
  const rawLines = String(text ?? "").replace(/\r\n?/g, "\n").split("\n");
  // Drop trailing blank lines and bottom TUI chrome/input box noise.
  let end = rawLines.length;
  while (end > 0) {
    const line = rawLines[end - 1];
    if (!line.trim() || isNoiseLine(line)) end -= 1;
    else break;
  }
  const lines = rawLines.slice(0, end);
  const items = [];
  let agentBuf = [];
  let inCode = false;
  let i = 0;

  const flushAgent = () => {
    const joined = joinWrappedLines(agentBuf);
    agentBuf = [];
    if (joined) items.push({ kind: "agent", text: joined });
  };

  const pushAction = (action) => {
    flushAgent();
    if (items.length && items[items.length - 1].kind === "actions") {
      const group = items[items.length - 1];
      if (group.actions.length < MAX_GROUP_ACTIONS) group.actions.push(action);
      else group.more = (group.more || 0) + 1;
    } else {
      items.push({ kind: "actions", actions: [action], more: 0 });
    }
  };

  const pushMoreActions = (count) => {
    flushAgent();
    if (items.length && items[items.length - 1].kind === "actions") {
      items[items.length - 1].more = (items[items.length - 1].more || 0) + count;
    } else {
      items.push({ kind: "actions", actions: [{ what: "tool", subject: `${count} actions`, failed: false }], more: 0 });
    }
  };

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (trimmed.startsWith("```")) {
      inCode = !inCode;
      agentBuf.push(line);
      i += 1;
      continue;
    }
    if (inCode) {
      agentBuf.push(line);
      i += 1;
      continue;
    }

    if (isNoiseLine(line)) {
      i += 1;
      continue;
    }

    if (!trimmed) {
      if (agentBuf.length) agentBuf.push("");
      i += 1;
      continue;
    }

    // User prompt (excluding numbered TUI approval menus like `❯ 1. Yes`).
    const promptMatch = !MENU_ITEM_RE.test(line) ? PROMPT_RE.exec(line) : null;
    if (promptMatch) {
      flushAgent();
      const parts = [promptMatch[1].trim()];
      i += 1;
      while (i < lines.length) {
        const next = lines[i];
        const nextTrim = next.trim();
        if (!nextTrim || isNoiseLine(next) || BANNER_RULE_RE.test(next)) break;
        if (!/^\s+/.test(next)) break;
        if (PROMPT_RE.test(next) && !MENU_ITEM_RE.test(next)) break;
        if (BULLET_RE.test(next) || MORE_ACTIONS_RE.test(next) || STEP_PROGRESS_RE.test(next) || TREE_STEP_RE.test(next)) break;
        parts.push(nextTrim);
        i += 1;
      }
      const userText = parts.join(" ").replace(/\s+/g, " ").trim();
      if (userText) items.push({ kind: "user", text: userText });
      continue;
    }

    const moreMatch = MORE_ACTIONS_RE.exec(line);
    if (moreMatch) {
      pushMoreActions(Number(moreMatch[1]) || 1);
      i += 1;
      continue;
    }

    const stepMatch = STEP_PROGRESS_RE.exec(line);
    if (stepMatch) {
      pushAction({ what: "tool", subject: stepMatch[1].trim().slice(0, 120), failed: false });
      i += 1;
      continue;
    }

    // Continuation lines of a step/action block (e.g. `  commands...` or `  └ ...`).
    if (items.length && items[items.length - 1].kind === "actions" && !agentBuf.length) {
      const treeMatch = TREE_STEP_RE.exec(line);
      if (treeMatch && treeMatch[1].trim()) {
        pushAction({ what: "tool", subject: treeMatch[1].trim().slice(0, 120), failed: false });
        i += 1;
        continue;
      }
    }

    const bulletMatch = BULLET_RE.exec(line);
    if (bulletMatch) {
      const body = bulletMatch[2].trim();
      if (ACTION_VERB_RE.test(body)) {
        const failed = bulletMatch[1] === "✗" || bulletMatch[1] === "✘";
        const action = classifyAction(body);
        if (failed) action.failed = true;
        pushAction(action);
        i += 1;
        continue;
      }
      // Prose bullet (e.g. Claude Code's `● Pronto. Todos os testes passam.`).
      flushAgent();
      agentBuf.push(body);
      i += 1;
      continue;
    }

    // Skip indented action continuation fragments right after an action line.
    if (items.length && items[items.length - 1].kind === "actions" && !agentBuf.length && /^\s{2,}/.test(line)) {
      if (/^[a-z].*\.{2,}$/i.test(trimmed)) {
        i += 1;
        continue;
      }
    }

    agentBuf.push(line);
    i += 1;
  }

  flushAgent();
  return items.slice(-MAX_TERMINAL_ITEMS);
}

/** `send` returns whether the message went out. */
export class PhoneChat {
  constructor({ send }) {
    this.send = send;
    this.clear();
  }

  /** Another computer. */
  clear() {
    /** View picked by the person in each tab. */
    this.picked = new Map();
    this.open(null);
  }

  /** Another tab. */
  open(session) {
    Object.assign(this, {
      session,
      revision: null,
      items: [],
      earlier: false,
      /** Whether the computer knows the conversation; `null` until it says. */
      known: null,
      /** Where current items come from: `"host"`, `"terminal"`, or `null`. */
      source: null,
      hostUnavailable: false,
      terminalKey: "",
      /** Sent from here and not in the history yet: `{ text, shown, after, at }`. */
      pending: [],
      expanded: new Set(),
      askedAt: 0,
      again: false,
    });
  }

  /** Asks for what changed. One question at a time: what changes meanwhile is asked after it. */
  ask(now = Date.now()) {
    if (!this.session) return false;
    if (this.askedAt && now - this.askedAt < LOST_MS) {
      this.again = true;
      return false;
    }
    const sent = this.send({
      type: "read_chat",
      session_id: this.session,
      ...(this.revision ? { revision: this.revision } : {}),
    });
    this.askedAt = sent ? now : 0;
    this.again = false;
    return sent;
  }

  /** The connection is another one: the answer to the last question will not come. */
  reconnected() {
    this.askedAt = 0;
  }

  /** Returns whether there is something new to draw. */
  onChat(message) {
    if (message.session_id !== this.session) return false;
    this.askedAt = 0;
    const before = this.known;
    if (!message.revision) {
      this.hostUnavailable = true;
      // Keep terminal-derived chat active when the host has no native transcript.
      if (this.source === "terminal") return false;
      // `/clear` starts one with nothing in it yet: the view stays, empty.
      if (this.source === "host") {
        const had = this.items.length > 0;
        Object.assign(this, { revision: null, items: [], earlier: false, known: true });
        return had;
      }
      Object.assign(this, { revision: null, items: [], earlier: false, known: false });
      return before === null;
    }
    this.source = "host";
    this.hostUnavailable = false;
    this.terminalKey = "";
    this.known = true;
    this.revision = message.revision;
    if (!Array.isArray(message.items)) return !before;
    this.items = message.items;
    this.earlier = Boolean(message.earlier);
    this.settle();
    return true;
  }

  /** Uses the live terminal screen as a universal conversation fallback when the host has no native transcript. */
  onTerminal(text) {
    if (!this.session || this.source === "host") return false;
    if (!this.hostUnavailable && this.known === null) return false;
    const items = parseTerminalChat(text);
    if (!items.length) return false;
    const key = JSON.stringify(items);
    if (this.source === "terminal" && key === this.terminalKey) return false;
    this.source = "terminal";
    this.terminalKey = key;
    this.known = true;
    this.items = items;
    this.earlier = false;
    this.settle();
    return true;
  }

  /** The computer did not answer: the terminal is what there is. Returns whether that is new. */
  giveUp() {
    this.hostUnavailable = true;
    if (this.known !== null) return false;
    this.known = false;
    return true;
  }

  /** `"chat"` or `"terminal"`. While the computer does not say, the conversation is awaited. */
  view() {
    if (!this.session || this.known === false) return "terminal";
    return this.picked.get(this.session) ?? "chat";
  }

  pick(view) {
    this.picked.set(this.session, view);
  }

  /** A message sent from here shows at once, until the history has it. */
  sent(message, now = Date.now()) {
    const text = flat(message);
    if (!text || !this.known) return;
    this.pending.push({ text, shown: message.trim(), after: anchor(this.items, this.items.findLastIndex(isUser)), at: now });
  }

  /** Takes out of the pending ones those the history has now, and the ones sent before them: they
   *  arrive in order. Attached files add text to them. */
  settle() {
    const taken = new Set();
    let arrived = -1;
    this.pending.forEach(({ text, after }, index) => {
      const start = this.items.findLastIndex((item, at) => isUser(item) && anchor(this.items, at) === after);
      const found = this.items.findIndex((item, at) => at > start && !taken.has(at) && isUser(item) && flat(item.text).includes(text));
      if (found < 0) return;
      taken.add(found);
      arrived = index;
    });
    this.pending = this.pending.slice(arrived + 1);
  }

  /** The agent is free and these never came to the history. Returns whether any is gone. */
  dropStale(running, now = Date.now()) {
    const kept = running ? this.pending : this.pending.filter(({ at }) => now - at < PENDING_MS);
    const gone = kept.length < this.pending.length;
    this.pending = kept;
    return gone;
  }

  toggle(key) {
    if (!this.expanded.delete(key)) this.expanded.add(key);
  }
}

const VERBS = {
  read: [t("leu"), (n) => t("leu {0} arquivos", n)],
  edit: [t("editou"), (n) => t("editou {0} arquivos", n)],
  run: [t("rodou"), (n) => t("rodou {0} comandos", n)],
  search: [t("buscou"), (n) => t("fez {0} buscas", n)],
  web: [t("consultou"), (n) => t("consultou {0} páginas", n)],
  agent: [t("chamou um agente"), (n) => t("chamou {0} agentes", n)],
  tool: [t("usou"), (n) => t("usou {0} ferramentas", n)],
};

const verbOf = (action) => (Object.hasOwn(VERBS, action.what) ? action.what : "tool");

/** One action, such as "rodou cargo test (falhou)". */
export function actionText(action) {
  const [verb] = VERBS[verbOf(action)];
  const text = action.subject ? `${verb} ${action.subject}` : verb;
  return action.failed ? t("{0} (falhou)", text) : text;
}

const capital = (text) => text.charAt(0).toUpperCase() + text.slice(1);

/** What a group of actions did, in one line. The same file read twice counts once. */
export function actionsLine(actions, more = 0) {
  const groups = new Map();
  for (const action of actions) {
    const verb = verbOf(action);
    if (!groups.has(verb)) groups.set(verb, new Map());
    const group = groups.get(verb);
    const key = action.subject || group.size;
    // Tried again and worked: the last one tells.
    group.set(key, action);
  }
  const parts = [...groups].map(([verb, group]) => {
    const list = [...group.values()];
    if (list.length === 1) return actionText(list[0]);
    const text = VERBS[verb][1](list.length);
    const failed = list.filter((action) => action.failed).length;
    return failed ? t("{0} ({1} com falha)", text, failed) : text;
  });
  if (more) parts.push(t("mais {0}", more));
  return capital(parts.join(" · "));
}

/** Items have no id, and the oldest leave as others come: a group is known by how it starts. */
const groupKey = (item) => JSON.stringify(item.actions?.[0] ?? null);

function renderItem(item, chat, seen, { escapeHtml, icon }) {
  const cut = item.cut ? `<p class="chat-note">${t("Mensagem cortada. O resto está no terminal.")}</p>` : "";
  if (item.kind === "user") return `<div class="chat-me">${escapeHtml(item.text)}${cut}</div>`;
  if (item.kind === "agent") return `<div class="chat-agent">${renderNoteMarkdown(item.text)}${cut}</div>`;
  if (item.kind !== "actions" || !item.actions?.length) return "";
  const start = groupKey(item);
  const nth = seen.get(start) ?? 0;
  seen.set(start, nth + 1);
  const key = `${nth}${start}`;
  const line = escapeHtml(actionsLine(item.actions, item.more));
  const failed = item.actions.some((action) => action.failed) ? " failed" : "";
  if (item.actions.length === 1 && !item.more) return `<p class="chat-did${failed}"><span>${line}</span></p>`;
  const open = chat.expanded.has(key);
  const list = open
    ? `<ul class="chat-steps">${item.actions.map((action) => `<li${action.failed ? ' class="failed"' : ""}>${escapeHtml(capital(actionText(action)))}</li>`).join("")}</ul>`
    : "";
  return `<button class="chat-did${failed}" data-chat-more="${escapeHtml(key)}" aria-expanded="${open}"><span>${line}</span>${icon("chev-down", "icon-xs")}</button>${list}`;
}

/** The messages. `running`: the agent is at work. */
export function renderChat(chat, { running }, helpers) {
  const { escapeHtml } = helpers;
  if (chat.known === null) return `<p class="chat-empty">${t("Lendo a conversa…")}</p>`;
  const seen = new Map();
  const items = chat.items.map((item) => renderItem(item, chat, seen, helpers)).join("");
  const pending = chat.pending.map(({ shown }) => `<div class="chat-me pending">${escapeHtml(shown)}</div>`).join("");
  const earlier = chat.earlier ? `<p class="chat-note first">${t("As mensagens mais antigas ficam no computador.")}</p>` : "";
  const working = running ? `<p class="chat-working" role="status">${t("Trabalhando…")}</p>` : "";
  return `${earlier}${items}${pending}${working}` || `<p class="chat-empty">${t("Nenhuma mensagem ainda.")}</p>`;
}

/** "Conversa | Terminal". */
export function renderViewTabs(view) {
  const tab = (name, label) => `<button role="tab" data-chat-view="${name}" aria-selected="${view === name}">${label}</button>`;
  return `<div class="view-tabs" role="tablist" aria-label="${t("Modo de exibição")}">${tab("chat", t("Conversa"))}${tab("terminal", t("Terminal"))}</div>`;
}
