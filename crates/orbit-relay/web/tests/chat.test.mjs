import assert from "node:assert/strict";
import test from "node:test";

import { PhoneChat, actionText, actionsLine, parseTerminalChat, renderChat } from "../chat.js";

const helpers = { escapeHtml: (value) => String(value).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/"/g, "&quot;"), icon: () => "" };
const user = (text) => ({ kind: "user", text });
const agent = (text) => ({ kind: "agent", text });
const did = (what, subject = "", failed = false) => ({ what, subject, failed });

function phone({ online = true } = {}) {
  const asked = [];
  const net = { online };
  const chat = new PhoneChat({ send: (message) => net.online && Boolean(asked.push(message)) });
  chat.open("s1");
  const answer = (revision, items, extra = {}) => chat.onChat({ session_id: "s1", revision, items, ...extra });
  return { chat, asked, net, answer };
}

test("the conversation comes first, and the terminal when the computer does not know it", () => {
  const { chat, answer } = phone();
  assert.equal(chat.view(), "chat");
  assert.equal(chat.onChat({ session_id: "other", revision: "a", items: [] }), false);
  assert.equal(answer(undefined), true);
  assert.equal(chat.view(), "terminal");
  assert.equal(answer(undefined), false);
  // The first message of a new agent: now there is something to show.
  assert.equal(answer("a", [user("oi")]), true);
  assert.equal(chat.view(), "chat");
  // `/clear`: the view does not jump back to the terminal.
  assert.equal(answer(undefined), true);
  assert.deepEqual([chat.view(), chat.items], ["chat", []]);
});

test("a computer that does not answer leaves the terminal, and each tab keeps the view picked", () => {
  const { chat, answer } = phone();
  assert.equal(chat.giveUp(), true);
  assert.equal(chat.view(), "terminal");
  answer("a", [user("oi")]);
  assert.equal(chat.giveUp(), false);
  chat.pick("terminal");
  chat.open("s2");
  assert.equal(chat.view(), "chat");
  chat.open("s1");
  answer("a", [user("oi")]);
  assert.equal(chat.view(), "terminal");
});

test("one question at a time, with the revision it has", () => {
  const { chat, asked, net, answer } = phone();
  assert.equal(chat.ask(1000), true);
  assert.equal(chat.ask(2000), false);
  assert.equal(chat.again, true);
  answer("r1", [user("oi")]);
  assert.equal(chat.ask(3000), true);
  assert.deepEqual(asked, [{ type: "read_chat", session_id: "s1" }, { type: "read_chat", session_id: "s1", revision: "r1" }]);
  assert.equal(answer("r1"), false);
  assert.deepEqual(chat.items, [user("oi")]);
  // An answer lost with the connection does not stop the next question.
  chat.ask(4000);
  assert.equal(chat.ask(20000), true);
  chat.reconnected();
  assert.equal(chat.ask(20001), true);
  chat.reconnected();
  net.online = false;
  assert.equal(chat.ask(20002), false);
  net.online = true;
  assert.equal(chat.ask(20003), true);
});

test("a sent message shows once, before and after the history has it", () => {
  const { chat, answer } = phone();
  answer("a", [user("ok"), agent("feito")]);
  chat.sent("ok", 0);
  chat.sent("ok", 0);
  chat.sent("  ", 0);
  assert.equal(chat.pending.length, 2);
  // The old "ok" is not the new one.
  answer("b", [user("ok"), agent("feito"), { kind: "actions", actions: [did("run", "ls")] }]);
  assert.equal(chat.pending.length, 2);
  answer("c", [user("ok"), agent("feito"), user("ok")]);
  assert.equal(chat.pending.length, 1);
  answer("d", [agent("feito"), user("ok"), agent("de novo"), user("ok")]);
  assert.equal(chat.pending.length, 0);
  // Files put their paths in the message.
  chat.sent("veja\na foto", 0);
  answer("e", [user("ok"), user("veja a foto /tmp/foto.jpg")]);
  assert.equal(chat.pending.length, 0);
  // `/clear` did not come, but what was sent after it did.
  chat.sent("/clear", 0);
  chat.sent("outra conversa", 0);
  answer("f", [user("outra conversa")]);
  assert.equal(chat.pending.length, 0);
  // `/model` is never in the history; a message in the agent's queue is, later.
  chat.sent("/model", 0);
  assert.equal(chat.dropStale(true, 60000), false);
  assert.equal(chat.dropStale(false, 1000), false);
  assert.equal(chat.dropStale(false, 60000), true);
});

test("actions fit in one line", () => {
  assert.equal(actionText(did("run", "cargo test", true)), "rodou cargo test (falhou)");
  assert.equal(actionText(did("novo", "x")), "usou x");
  assert.equal(actionsLine([did("read", "parser.rs"), did("run", "cargo test", true)]), "Leu parser.rs · rodou cargo test (falhou)");
  // The second try worked.
  assert.equal(actionsLine([did("run", "cargo test", true), did("edit", "a.rs"), did("run", "cargo test")]), "Rodou cargo test · editou a.rs");
  assert.equal(actionsLine([did("run", "a"), did("run", "b", true), did("read", "x")], 3), "Rodou 2 comandos (1 com falha) · leu x · mais 3");
});

test("messages are escaped and a group opens in its steps", () => {
  const { chat, answer } = phone();
  assert.match(renderChat(chat, { running: false }, helpers), /Lendo a conversa/);
  answer("a", [user("<img onerror=x>"), { kind: "actions", actions: [did("run", "<b>"), did("read", "a.rs")] }, agent("**Pronto** <script>"), { kind: "novo" }], { earlier: true });
  const html = renderChat(chat, { running: true }, helpers);
  assert.doesNotMatch(html, /<img|<script|<b>/);
  assert.match(html, /<strong>Pronto<\/strong>/);
  assert.match(html, /mais antigas/);
  assert.match(html, /Trabalhando/);
  assert.doesNotMatch(html, /chat-steps/);
  chat.toggle(`0${JSON.stringify(did("run", "<b>"))}`);
  assert.match(renderChat(chat, { running: false }, helpers), /chat-steps/);
});

test("parseTerminalChat converts agy output into user, actions, and drops bottom chrome", () => {
  const screen = [
    "> /compact",
    "─────────── Conversation compacted ───────────",
    "──────────────────────────────────────────────",
    "> Revise o orbit relay, o design do terminal",
    "  ainda não está legal",
    "  No orca fica perfeito",
    "○ Thought for 2m 43s (Initial scope requires maintaining...)",
    "● Ran (git status -sb; Get-ChildItem -Path crates/orbit-relay)",
    "● Explored 8 files (Cargo.toml, index.html, task-338.log)",
    "... 35 more actions (27 reads, 1 search, 3 edits, 3",
    "  commands...)",
    "⋮ 1/6 steps · Running command... 5s",
    "  └ ✓ Upgrade mobile terminal ANSI colors",
    "▸ O flow que aparece no Clau... (alt+m to send immediately)",
    "──────────────────────────────────────────────",
    ">",
    "──────────────────────────────────────────────",
    "  Press up to edit queued messages   auto · Orchestrator",
    "executando",
  ].join("\n");
  const items = parseTerminalChat(screen);
  assert.equal(items[0].kind, "user");
  assert.equal(items[0].text, "/compact");
  assert.equal(items[1].kind, "user");
  assert.match(items[1].text, /Revise o orbit relay.*No orca fica perfeito/);
  assert.equal(items[2].kind, "actions");
  assert.ok(items[2].actions.some((a) => a.what === "run"));
  assert.ok(items[2].actions.some((a) => a.what === "read"));
  assert.equal(items[2].more, 35);
  assert.equal(items.some((item) => /Press up to edit|Orchestrator/.test(item.text || "")), false);
});

test("parseTerminalChat handles custom agents, markdown, and skips numbered approval menus", () => {
  const screen = [
    "You: Resuma as mudanças",
    "Aqui está o resumo",
    "com duas linhas unidas.",
    "",
    "```js",
    "const x = 1;",
    "```",
    "- Item um",
    "- Item dois",
    "❯ 1. Yes",
    "  2. No",
  ].join("\n");
  const items = parseTerminalChat(screen);
  assert.equal(items[0].kind, "user");
  assert.equal(items[0].text, "Resuma as mudanças");
  assert.equal(items[1].kind, "agent");
  assert.match(items[1].text, /Aqui está o resumo com duas linhas unidas\./);
  assert.match(items[1].text, /```js\nconst x = 1;\n```/);
  assert.match(items[1].text, /- Item um\n- Item dois/);
  assert.equal(items.filter((i) => i.kind === "user").length, 1);
});

test("PhoneChat falls back to terminal output for providers without native transcripts and upgrades to host", () => {
  const { chat, answer } = phone();
  // While waiting for the host's first answer, do not jump to terminal-derived chat.
  assert.equal(chat.onTerminal("> oi\n● Tudo certo"), false);
  assert.equal(chat.known, null);
  // Host says no native transcript: empty terminal stays on terminal view.
  assert.equal(answer(undefined), true);
  assert.equal(chat.view(), "terminal");
  assert.equal(chat.onTerminal(""), false);
  assert.equal(chat.view(), "terminal");
  // Terminal output appears: chat fallback activates!
  assert.equal(chat.onTerminal("> oi\n● Tudo certo"), true);
  assert.equal(chat.source, "terminal");
  assert.equal(chat.view(), "chat");
  assert.equal(chat.items.length, 2);
  // Duplicate output does not re-render.
  assert.equal(chat.onTerminal("> oi\n● Tudo certo"), false);
  // Host returning no transcript again keeps terminal-derived chat alive.
  assert.equal(answer(undefined), false);
  assert.equal(chat.view(), "chat");
  // Native transcript arriving later upgrades cleanly to host.
  assert.equal(answer("r1", [user("oi"), agent("nativo")]), true);
  assert.equal(chat.source, "host");
  assert.deepEqual(chat.items, [user("oi"), agent("nativo")]);
});
