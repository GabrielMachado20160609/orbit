import assert from "node:assert/strict";
import test from "node:test";

import {
  DEFAULT_SNIPPETS,
  KEY_SEQUENCES,
  agentMark,
  ORBIT_ACCENTS,
  RECONNECT_MAX_MS,
  TERM_FONT_DEFAULT,
  TERM_FONT_MAX,
  TERM_FONT_MIN,
  WIDE_BREAKPOINT,
  addSnippet,
  clampRemoteSize,
  computeTerminalSize,
  hasCapability,
  isNewerVersion,
  isWideViewport,
  orbitXtermTheme,
  clampTermFontSize,
  cleanDesktopName,
  connectionLabel,
  desktopOnlyAreas,
  extractPairingUrl,
  fitsRelayFrame,
  flattenSessions,
  folderName,
  formatBytes,
  formatCompactCount,
  formatUsdCents,
  gitGraphRowSvg,
  gitLaneColor,
  gitStatusTone,
  groupByProject,
  hiddenLast,
  splitHidden,
  highlightCodeLine,
  inputChunks,
  layoutGraph,
  normalizeAccent,
  normalizeSnippets,
  parseBlocks,
  pathCrumbs,
  pickAutoDesktop,
  projectSummary,
  reconnectDelay,
  relativeTime,
  timeUntil,
  removeSnippet,
  renderNoteMarkdown,
  runProgress,
  runStatusInfo,
  safetyLine,
  sessionProject,
  sessionViewMode,
  statusInfo,
  statusOf,
  offlineNotice,
  subtaskStateInfo,
  summarizeVersions,
  terminalViewMode,
  themeMode,
  tierLabel,
  truncate,
} from "../ui.js";

test("statusInfo maps agent states and falls back to idle", () => {
  assert.equal(statusInfo("awaiting_input").attention, true);
  assert.equal(statusInfo("running").tone, "accent");
  assert.equal(statusInfo("error").tone, "err");
  assert.equal(statusInfo("???").label, "Ocioso");
});

test("folderName returns the last path segment", () => {
  assert.equal(folderName("/home/x/orbit/"), "orbit");
  assert.equal(folderName("C:\\dev\\app"), "app");
  assert.equal(folderName(""), "");
});

test("relativeTime is compact and pt-BR", () => {
  const now = 10_000_000_000;
  assert.equal(relativeTime(now - 5_000, now), "agora");
  assert.equal(relativeTime(now - 120_000, now), "2 min");
  assert.equal(relativeTime(now - 3 * 3_600_000, now), "3 h");
  assert.equal(relativeTime(now - 26 * 3_600_000, now), "ontem");
  assert.equal(relativeTime(null, now), "");
});

test("the time until a quota reset points ahead", () => {
  const now = Date.parse("2026-12-22T12:00:00Z");
  assert.equal(timeUntil(now + 25 * 60_000, now), "em 25 min");
  assert.equal(timeUntil(now + 3 * 3_600_000, now), "em 3 h");
  assert.equal(timeUntil(now + 5 * 86_400_000, now), "em 5 dias");
  assert.equal(timeUntil(now - 60_000, now), "agora");
  assert.equal(timeUntil(Number.NaN, now), "");
});

test("flattenSessions puts attention first and keeps order otherwise", () => {
  const workspaces = [{ name: "a", path: "/w/a", sessions: [
    { id: "1", title: "one", kind: "shell", status: "idle" },
    { id: "2", title: "two", kind: "agent", status: "running" },
  ] }, { name: "b", path: "/w/b", sessions: [
    { id: "3", title: "three", kind: "agent", status: "idle" },
  ] }];
  const rows = flattenSessions(workspaces, new Map([["3", "awaiting_input"]]), new Map([["2", 5]]));
  assert.deepEqual(rows.map((row) => row.id), ["3", "1", "2"]);
  assert.equal(rows[0].folder, "b");
  assert.equal(rows[2].at, 5);
});

test("an agent that finished is told apart from one that needs you", () => {
  assert.equal(statusOf({ status: "awaiting_input", finished: true }), "finished");
  assert.equal(statusOf({ status: "awaiting_input" }), "awaiting_input");
  assert.equal(statusOf(undefined), undefined);
  assert.equal(statusInfo("finished").attention, false);
  const workspaces = [{ id: "w", name: "loja", path: "/w/loja", sessions: [
    { id: "1", title: "one", kind: "agent", status: "running" },
    { id: "2", title: "two", kind: "agent", status: "awaiting_input", finished: true },
    { id: "3", title: "three", kind: "agent", status: "awaiting_input" },
  ] }];
  assert.deepEqual(flattenSessions(workspaces).map((row) => row.id), ["3", "2", "1"]);
  const [project] = groupByProject(workspaces);
  assert.equal(project.attention, 1);
  assert.equal(project.finished, 1);
  assert.equal(projectSummary({ rows: [{}], attention: 0, running: 0, finished: 1 }), "1 terminal · 1 terminou");
});

test("the offline strip says what was lost and from when the screen is", () => {
  const now = new Date(2026, 11, 23, 14, 32, 10).getTime();
  assert.equal(offlineNotice({ connected: true, name: "PC" }), null);
  assert.equal(offlineNotice({ connected: false }), null);
  const dropped = offlineNotice({ name: "PC", lastHeard: now - 5000, offlineAt: now - 500, now });
  assert.equal(dropped.title, "Sem conexão com PC");
  assert.match(dropped.detail, /^A tela mostra o que havia às .*32/);
  assert.equal(dropped.retry, true);
  assert.equal(dropped.delay, 1000);
  assert.equal(offlineNotice({ name: "PC", offlineAt: now - 60_000, now }).delay, 0);
  assert.equal(offlineNotice({ name: "PC" , now }).detail, "");
  assert.equal(offlineNotice({ name: "PC", revoked: true, now }).retry, false);
});

test("groupByProject puts the ones that need you first and empty projects last", () => {
  const workspaces = [
    { id: "w1", name: "api", path: "/w/api", sessions: [
      { id: "1", title: "one", kind: "shell", status: "idle" },
      { id: "2", title: "two", kind: "agent", status: "running" },
    ] },
    { id: "w2", name: "", path: "/w/empty", sessions: [] },
    { id: "w3", name: "", path: "/w/web", sessions: [
      { id: "3", title: "three", kind: "agent", status: "idle" },
      { id: "4", title: "four", kind: "shell", status: "idle" },
    ] },
  ];
  const projects = groupByProject(workspaces, new Map([["4", "awaiting_input"]]), new Map([["1", 7], ["2", 9]]));
  assert.deepEqual(projects.map((project) => project.id), ["w3", "w1", "w2"]);
  assert.equal(projects[2].name, "empty");
  assert.deepEqual(projects[2].rows, []);
  assert.equal(projects[0].name, "web");
  assert.equal(projects[0].attention, 1);
  assert.equal(projects[0].tone, "warn");
  assert.deepEqual(projects[0].rows.map((row) => row.id), ["4", "3"]);
  assert.equal(projects[1].running, 1);
  assert.equal(projects[1].tone, "accent");
  assert.equal(projects[1].at, 9);
  assert.equal(projects[0].at, null);
  assert.equal("index" in projects[0], false);
});

test("hidden projects go last and only the busy ones show while the group is closed", () => {
  const workspaces = hiddenLast([
    { id: "h1", name: "parado", path: "/w/parado", hidden: true, sessions: [{ id: "1", title: "sh", kind: "shell", status: "idle" }] },
    { id: "w1", name: "api", path: "/w/api", sessions: [] },
    { id: "h2", name: "rodando", path: "/w/rodando", hidden: true, sessions: [{ id: "2", title: "claude", kind: "agent", status: "running" }] },
  ]);
  assert.deepEqual(workspaces.map((workspace) => workspace.id), ["w1", "h1", "h2"]);
  assert.deepEqual(hiddenLast(undefined), []);
  const ids = (projects) => projects.map((project) => project.id);
  const closed = splitHidden(groupByProject(workspaces));
  assert.deepEqual(ids(closed.shown), ["w1"]);
  assert.deepEqual(ids(closed.hidden), ["h1", "h2"]);
  assert.deepEqual(ids(closed.listed), ["h2"]);
  assert.deepEqual(ids(splitHidden(groupByProject(workspaces), true).listed), ["h1", "h2"]);
  // One that waits for you, or that just finished, shows too.
  const asking = groupByProject(workspaces, new Map([["1", "awaiting_approval"]]));
  assert.deepEqual(ids(splitHidden(asking).listed), ["h1", "h2"]);
  // A computer that does not know the feature sends no "hidden".
  assert.equal(groupByProject([{ id: "w", sessions: [] }])[0].hidden, false);
});

test("projectSummary counts terminals and what needs you", () => {
  assert.equal(projectSummary({ rows: [], attention: 0, running: 0 }), "Nenhum terminal aberto");
  assert.equal(projectSummary({ rows: [{}], attention: 0, running: 0 }), "1 terminal");
  assert.equal(projectSummary({ rows: [{}, {}, {}], attention: 2, running: 1 }), "3 terminais · 2 precisam de você");
  assert.equal(projectSummary({ rows: [{}, {}], attention: 1, running: 0 }), "2 terminais · 1 precisa de você");
  assert.equal(projectSummary({ rows: [{}, {}], attention: 0, running: 2 }), "2 terminais · 2 rodando");
});

test("sessionViewMode defaults to projects", () => {
  assert.equal(sessionViewMode("all"), "all");
  assert.equal(sessionViewMode("projects"), "projects");
  assert.equal(sessionViewMode(null), "projects");
  assert.equal(sessionViewMode("x"), "projects");
});

test("extractPairingUrl accepts only complete pairing links", () => {
  const ok = "https://relay.test/pair#v=1&code=AB12&dpk=xyz&ps=abc";
  assert.equal(extractPairingUrl(`  ${ok}\n`), ok);
  assert.equal(extractPairingUrl("https://relay.test/pair#code=AB12"), null);
  assert.equal(extractPairingUrl("hello"), null);
});

test("parseBlocks splits by prompt and flags non-zero exit", () => {
  const blocks = parseBlocks("user@h:~$ ls\na\nb\nuser@h:~$ false\nexit 101\n");
  assert.equal(blocks.length, 2);
  assert.equal(blocks[0].command, "user@h:~$ ls");
  assert.deepEqual(blocks[0].output, ["a", "b"]);
  assert.equal(blocks[0].failed, false);
  assert.equal(blocks[1].failed, true);
  assert.equal(blocks[1].exit, 101);
});

test("parseBlocks keeps output without a prompt and respects the limit", () => {
  assert.equal(parseBlocks("just text").length, 1);
  assert.equal(parseBlocks("remote$ ready\n")[0].command, "remote$ ready");
  const many = Array.from({ length: 10 }, (_, i) => `$ c${i}`).join("\n");
  assert.equal(parseBlocks(many, 3).length, 3);
});

test("layoutGraph places a linear chain in successive columns", () => {
  const graph = layoutGraph([
    { id: "a", title: "Ler código", state: "done", tier: "light" },
    { id: "b", title: "Editar", state: "running", tier: "heavy", depends_on: ["a"] },
    { id: "c", title: "Testar", state: "pending", tier: "standard", depends_on: ["b"] },
  ]);
  assert.deepEqual(graph.nodes.map((node) => [node.id, node.depth, node.x, node.y]), [
    ["a", 0, 0, 0], ["b", 1, 168, 0], ["c", 2, 336, 0],
  ]);
  assert.deepEqual(graph.edges, [{ from: "a", to: "b" }, { from: "b", to: "c" }]);
  assert.equal(graph.width, 336 + 152);
  assert.equal(graph.height, 44);
  assert.equal(graph.nodes[1].state, "running");
  assert.equal(graph.nodes[1].tier, "heavy");
});

test("layoutGraph uses the deepest dependency and stacks rows with a 16px gap", () => {
  const graph = layoutGraph([
    { id: "a", title: "A" },
    { id: "b", title: "B" },
    { id: "c", title: "C", depends_on: ["a"] },
    { id: "d", title: "D", depends_on: ["b", "c", "missing"] },
  ]);
  const byId = Object.fromEntries(graph.nodes.map((node) => [node.id, node]));
  assert.equal(byId.a.depth, 0);
  assert.equal(byId.b.depth, 0);
  assert.equal(byId.b.y, 60);
  assert.equal(byId.c.depth, 1);
  assert.equal(byId.d.depth, 2);
  assert.deepEqual(graph.edges.filter((edge) => edge.to === "d"), [{ from: "b", to: "d" }, { from: "c", to: "d" }]);
  assert.equal(graph.height, 44 * 2 + 16);
});

test("layoutGraph survives cycles and self references", () => {
  const graph = layoutGraph([
    { id: "a", title: "A", depends_on: ["b"] },
    { id: "b", title: "B", depends_on: ["a"] },
    { id: "c", title: "C", depends_on: ["c"] },
  ]);
  assert.equal(graph.nodes.length, 3);
  assert.ok(graph.nodes.every((node) => Number.isFinite(node.depth) && node.depth <= 2));
  assert.equal(graph.nodes.find((node) => node.id === "c").depth, 0);
  assert.deepEqual(layoutGraph([]), { nodes: [], edges: [], width: 0, height: 0 });
  assert.deepEqual(layoutGraph(null).nodes, []);
});

test("layoutGraph falls back to the id and truncates long titles", () => {
  const graph = layoutGraph([
    { id: "sem-titulo", title: "  " },
    { id: "longo", title: "Um título muito longo para caber no nó do grafo" },
  ]);
  assert.equal(graph.nodes[0].title, "sem-titulo");
  assert.equal(graph.nodes[0].state, "pending");
  assert.equal(Array.from(graph.nodes[1].title).length, 18);
  assert.ok(graph.nodes[1].title.endsWith("…"));
  assert.equal(graph.nodes[1].fullTitle, "Um título muito longo para caber no nó do grafo");
  assert.equal(truncate("abc", 24), "abc");
});

test("run helpers report progress and a live status", () => {
  const live = { status: "failed", subtasks: [{ state: "done" }, { state: "running" }, { state: "pending" }] };
  assert.deepEqual(runProgress(live), { done: 1, total: 3 });
  assert.equal(runStatusInfo(live).tone, "accent");
  assert.equal(runStatusInfo({ ...live, finished_at: "2026-12-11T10:00:00Z" }).tone, "err");
  assert.equal(runStatusInfo({ status: "ok", finished_at: "x", subtasks: [] }).tone, "ok");
  assert.equal(runStatusInfo({ status: "stopped", stopped: true, subtasks: [{ state: "pending" }] }).tone, "muted");
  assert.equal(subtaskStateInfo("skipped").label, "Pulada");
  assert.equal(subtaskStateInfo("???").label, "Pendente");
  assert.equal(tierLabel("heavy"), "Pesado");
});

test("reconnectDelay doubles from 1s and stops at 30s", () => {
  assert.deepEqual([0, 1, 2, 3, 4].map(reconnectDelay), [1000, 2000, 4000, 8000, 16000]);
  assert.equal(reconnectDelay(5), RECONNECT_MAX_MS);
  assert.equal(reconnectDelay(500), RECONNECT_MAX_MS);
  assert.equal(reconnectDelay(-3), 1000);
  assert.equal(reconnectDelay(undefined), 1000);
});

test("pickAutoDesktop prefers the last computer, else the only one", () => {
  const a = { id: "a" };
  const b = { id: "b" };
  assert.equal(pickAutoDesktop([], "a"), null);
  assert.equal(pickAutoDesktop([a], null), a);
  assert.equal(pickAutoDesktop([a, b], "b"), b);
  assert.equal(pickAutoDesktop([a, b], null), null);
  assert.equal(pickAutoDesktop([a, b], "gone"), null);
  assert.equal(pickAutoDesktop([a], "gone"), a);
});

test("connectionLabel covers connected, reconnecting, revoked and offline", () => {
  assert.equal(connectionLabel({ connected: true, reconnecting: true }), "Conectado");
  assert.equal(connectionLabel({ reconnecting: true }), "Reconectando…");
  assert.equal(connectionLabel({ revoked: true, reconnecting: true }), "Acesso revogado no desktop");
  assert.equal(connectionLabel(), "Sem conexão");
});

test("safetyLine marks only the number that was compared", () => {
  assert.deepEqual(safetyLine("", "1111-2222-3333-4444"), { text: "", verified: false });
  assert.deepEqual(safetyLine("1111-2222-3333-4444", undefined), {
    text: "1111-2222-3333-4444",
    verified: false,
  });
  assert.deepEqual(safetyLine("1111-2222-3333-4444", "1111-2222-3333-4444"), {
    text: "1111-2222-3333-4444 · conferido",
    verified: true,
  });
  assert.equal(safetyLine("1111-2222-3333-4444", "9999-2222-3333-4444").verified, false);
});

test("cleanDesktopName trims, collapses spaces and caps the length", () => {
  assert.equal(cleanDesktopName("  Mesa   do   escritório "), "Mesa do escritório");
  assert.equal(cleanDesktopName("   "), null);
  assert.equal(cleanDesktopName(undefined), null);
  assert.equal(cleanDesktopName("x".repeat(60)).length, 40);
});

test("PWA service worker and registration force fresh updates on iOS", async () => {
  const { readFile } = await import("node:fs/promises");
  const sw = await readFile(new URL("../sw.js", import.meta.url), "utf8");
  const app = await readFile(new URL("../app.js", import.meta.url), "utf8");

  assert.match(sw, /cache:\s*"reload"/, "install should bypass HTTP cache");
  assert.match(sw, /skipWaiting\(\)/, "install should activate immediately");
  assert.match(sw, /clients\.claim\(\)/, "activate should claim open clients");
  assert.match(sw, /isAppShellAsset/, "fetch should distinguish mutable app shell assets");
  assert.match(sw, /url\.pathname === "\/sw\.js"/, "sw.js should never be served from SW cache");

  assert.match(app, /updateViaCache:\s*"none"/, "register should bypass HTTP cache for sw.js");
  assert.match(app, /addEventListener\("controllerchange"/, "app should reload when new SW takes control");
  assert.match(app, /checkSwUpdate\(\)/, "app should check for SW updates on foreground/online");
});

test("terminal font size, theme and view mode normalize safely", () => {
  assert.equal(clampTermFontSize(undefined), TERM_FONT_DEFAULT);
  assert.equal(clampTermFontSize(4), TERM_FONT_MIN);
  assert.equal(clampTermFontSize(99), TERM_FONT_MAX);
  assert.equal(clampTermFontSize("15"), 15);
  assert.equal(themeMode("dark"), "dark");
  assert.equal(themeMode("light"), "light");
  assert.equal(themeMode("auto"), "system");
  assert.equal(terminalViewMode("blocks"), "blocks");
  assert.equal(terminalViewMode("screen"), "screen");
  assert.equal(terminalViewMode("other"), "screen");
});

test("snippets normalize defaults, add and remove cleanly", () => {
  const defaults = normalizeSnippets(null);
  assert.equal(defaults.length, DEFAULT_SNIPPETS.length);
  const added = addSnippet(defaults, "  Testes  ", "cargo test");
  assert.equal(added[0].label, "Testes");
  assert.equal(added[0].command, "cargo test");
  assert.equal(added.length, defaults.length + 1);
  const removed = removeSnippet(added, 0);
  assert.deepEqual(removed, defaults);
  assert.equal(addSnippet(defaults, "Vazio", "   ").length, defaults.length);
});

test("sessionProject locates owning workspace and extended key sequences exist", () => {
  const workspaces = [
    { id: "w1", name: "orbit", path: "/repo/orbit", sessions: [{ id: "s1", title: "claude" }, { id: "s2", title: "Shell 1" }] },
  ];
  const owner = sessionProject(workspaces, "s2");
  assert.equal(owner.id, "w1");
  assert.equal(owner.sessions.length, 2);
  assert.equal(sessionProject(workspaces, "missing"), null);
  assert.equal(KEY_SEQUENCES.Enter, "\r");
  assert.equal(KEY_SEQUENCES.Sim, "y\r");
  assert.equal(KEY_SEQUENCES.PgUp, "\x1b[5~");
  assert.equal(KEY_SEQUENCES["Shift Tab"], "\x1b[Z");
  assert.equal(KEY_SEQUENCES["Não"], "n\r");
});

test("accent palette, byte formatting, path crumbs and code highlight work safely", () => {
  assert.equal(ORBIT_ACCENTS.length, 6);
  assert.equal(normalizeAccent("#5eb1a6"), "#5EB1A6");
  assert.equal(normalizeAccent("invalid"), ORBIT_ACCENTS[0]);
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(1536), "1.5 KB");
  assert.equal(formatBytes(2 * 1024 * 1024), "2.0 MB");
  assert.deepEqual(pathCrumbs("crates/orbit-relay/web"), [
    { label: "", path: "" },
    { label: "crates", path: "crates" },
    { label: "orbit-relay", path: "crates/orbit-relay" },
    { label: "web", path: "crates/orbit-relay/web" },
  ]);
  const highlighted = highlightCodeLine('fn main() { let x = "<a>"; // hi', "main.rs");
  assert.match(highlighted, /class="syn-kw">fn</);
  assert.match(highlighted, /class="syn-str">&quot;&lt;a&gt;&quot;</);
  assert.match(highlighted, /class="syn-com">\/\/ hi</);
});

test("git helpers map lane colors, status tones, and branch graph SVGs", () => {
  assert.equal(gitLaneColor(0), ORBIT_ACCENTS[0]);
  assert.equal(gitLaneColor(ORBIT_ACCENTS.length + 1), ORBIT_ACCENTS[1]);
  assert.equal(gitStatusTone("A"), "ok");
  assert.equal(gitStatusTone("?"), "ok");
  assert.equal(gitStatusTone("D"), "err");
  assert.equal(gitStatusTone("U"), "err");
  assert.equal(gitStatusTone("M"), "warn");

  const regularSvg = gitGraphRowSvg({
    lane: 0,
    color: 0,
    width: 2,
    parents: ["abc1234"],
    edges: [
      { half: "top", from: 0, to: 0, color: 0 },
      { half: "bottom", from: 0, to: 1, color: 1 },
    ],
  }, { maxLanes: 2 });
  assert.match(regularSvg, /<svg /);
  assert.match(regularSvg, /r="3\.6"/);
  assert.match(regularSvg, /C9 /);

  const mergeSvg = gitGraphRowSvg({
    lane: 0,
    color: 0,
    width: 2,
    parents: ["p1", "p2"],
    edges: [],
  }, { maxLanes: 2 });
  assert.match(mergeSvg, /r="4\.2"/);
});

test("usage formatters and note markdown renderer escape HTML and render wikilinks", () => {
  assert.equal(formatUsdCents(0), "$0,00");
  assert.equal(formatUsdCents(1245), "$12,45");
  assert.equal(formatCompactCount(850), "850");
  assert.equal(formatCompactCount(4500), "4,5k");
  assert.equal(formatCompactCount(2_500_000), "2,5M");

  const html = renderNoteMarkdown("# Título\n\n- [x] Feito\n- Ver [[Orbit|App]] e `<script>`\n```rs\nlet a = 1;\n```");
  assert.match(html, /<h2 class="note-h1">Título<\/h2>/);
  assert.match(html, /class="note-task done"/);
  assert.match(html, /<span class="note-wiki">App<\/span>/);
  assert.match(html, /&lt;script&gt;/);
  assert.doesNotMatch(html, /<script>/);
  assert.match(html, /<pre class="note-pre">let a = 1;<\/pre>/);

  const rich = renderNoteMarkdown([
    "1. Primeiro passo com [Orbit](https://github.com/cpracideli/orbit?tab=1&x=2)",
    "2. Segundo com https://example.com/docs. e <https://example.com/a?x=1&y=2>",
    "3. Perigoso [xss](javascript:alert(1)) e [data](data:text/html,hi) e `[code](https://example.com)`",
    "",
    "| Arquivo | Status | Linhas |",
    "| --- | :---: | ---: |",
    "| `chat.js` | **OK** | 12 |",
    "| <img onerror=x> | [PR](https://example.com/pr/1) | 4 |",
  ].join("\n"));
  assert.match(rich, /<ol class="note-list"><li>Primeiro passo com <a class="note-link" href="https:\/\/github\.com\/cpracideli\/orbit\?tab=1&amp;x=2" target="_blank" rel="noopener noreferrer">Orbit<\/a><\/li>/);
  assert.match(rich, /<li>Segundo com <a class="note-link" href="https:\/\/example\.com\/docs" target="_blank" rel="noopener noreferrer">https:\/\/example\.com\/docs<\/a>\. e &lt;<a class="note-link" href="https:\/\/example\.com\/a\?x=1&amp;y=2" target="_blank" rel="noopener noreferrer">https:\/\/example\.com\/a\?x=1&amp;y=2<\/a>&gt;<\/li>/);
  assert.doesNotMatch(rich, /href="javascript:|href="data:|<img/);
  assert.match(rich, /Perigoso \[xss\]\(javascript:alert\(1\)\) e \[data\]\(data:text\/html,hi\)/);
  assert.match(rich, /<code class="note-code">\[code\]\(https:\/\/example\.com\)<\/code>/);
  assert.match(rich, /<div class="note-table-wrap"><table class="note-table"><thead><tr><th>Arquivo<\/th><th class="align-center">Status<\/th><th class="align-right">Linhas<\/th><\/tr><\/thead>/);
  assert.match(rich, /<td class="align-center"><strong>OK<\/strong><\/td><td class="align-right">12<\/td>/);
  assert.match(rich, /&lt;img onerror=x&gt;/);

  // `$` replacement patterns in inline code and URLs must stay literal and never corrupt HTML.
  assert.equal(renderNoteMarkdown("`echo $$`"), '<p class="note-p"><code class="note-code">echo $$</code></p>');
  assert.equal(renderNoteMarkdown("`grep 'foo$'`"), '<p class="note-p"><code class="note-code">grep &#39;foo$&#39;</code></p>');
  const dollarsCode = renderNoteMarkdown("`a $$ b $& c $' d $\" e`");
  assert.equal(dollarsCode, '<p class="note-p"><code class="note-code">a $$ b $&amp; c $&#39; d $&quot; e</code></p>');
  assert.doesNotMatch(dollarsCode, /\u0000/);

  const trickyLink = renderNoteMarkdown("**x** [[n]] https://a.com/?q=$`z");
  assert.equal(
    trickyLink,
    '<p class="note-p"><strong>x</strong> <span class="note-wiki">n</span> <a class="note-link" href="https://a.com/?q=$`z" target="_blank" rel="noopener noreferrer">https://a.com/?q=$`z</a></p>',
  );
  const mdLinkDollars = renderNoteMarkdown("**x** [ir](https://a.com/?a=$$&b=$&&e=$`z)");
  assert.equal(
    mdLinkDollars,
    '<p class="note-p"><strong>x</strong> <a class="note-link" href="https://a.com/?a=$$&amp;b=$&amp;&amp;e=$`z" target="_blank" rel="noopener noreferrer">ir</a></p>',
  );
  const quotedDollarLinks = renderNoteMarkdown("antes https://a.com/?c=$' e https://a.com/?d=$\" e [ok](https://a.com/?c=$')");
  assert.doesNotMatch(quotedDollarLinks, /\u0000|href="[^"]*(?:<strong>|&quot;|&#39;)/);
  assert.match(quotedDollarLinks, /href="https:\/\/a\.com\/\?c=\$"/);
  assert.match(quotedDollarLinks, /href="https:\/\/a\.com\/\?d=\$"/);
  const autoLinkDollars = renderNoteMarkdown("antes https://a.com/?a=$$&b=$& depois");
  assert.equal(
    autoLinkDollars,
    '<p class="note-p">antes <a class="note-link" href="https://a.com/?a=$$&amp;b=$&amp;" target="_blank" rel="noopener noreferrer">https://a.com/?a=$$&amp;b=$&amp;</a> depois</p>',
  );

  // Oversized label/URL are not turned into markdown links and pathological unclosed inputs stay fast (linear).
  assert.doesNotMatch(renderNoteMarkdown(`[${"a".repeat(600)}](https://example.com)`), /<a [^>]*>a{10}/);
  assert.doesNotMatch(renderNoteMarkdown(`[ok](https://example.com/${"a".repeat(2100)})`), /<a /);
  assert.doesNotMatch(renderNoteMarkdown(`https://example.com/${"a".repeat(2100)}`), /<a /);
  const startMs = Date.now();
  for (const bad of [
    `[a](${"a".repeat(20000)}`,
    `${"[a](".repeat(5000)})`,
    `${"[".repeat(20000)}`,
    `${"[[a|".repeat(5000)}`,
    `https://example.com/${"a".repeat(20000)}`,
    `\`${"a".repeat(20000)}`,
    `**${"a".repeat(20000)}`,
  ]) {
    renderNoteMarkdown(bad);
  }
  assert.ok(Date.now() - startMs < 250, "pathological inputs should render in linear time");
});

test("wide layout starts at 900px and capabilities gate v2 controls", () => {
  assert.equal(WIDE_BREAKPOINT, 900);
  assert.equal(isWideViewport(899), false);
  assert.equal(isWideViewport(900), true);
  assert.equal(isWideViewport(1440), true);
  assert.equal(isWideViewport(undefined), false);
  assert.equal(hasCapability(["server", "resize"], "resize"), true);
  assert.equal(hasCapability(["server"], "close_session"), false);
  assert.equal(hasCapability(undefined, "server"), false);
  assert.equal(hasCapability("server", "server"), false);
});

test("the server hides the areas only the desktop app has", () => {
  assert.equal(desktopOnlyAreas([]), true, "computador com o app do Orbit");
  assert.equal(desktopOnlyAreas(["server", "files", "git", "notes"]), false);
});

test("remote terminal sizes stay inside the protocol limits", () => {
  assert.deepEqual(clampRemoteSize(120, 40), { cols: 120, rows: 40 });
  assert.deepEqual(clampRemoteSize(2, 1), { cols: 20, rows: 5 });
  assert.deepEqual(clampRemoteSize(9999, 9999), { cols: 500, rows: 200 });
  assert.deepEqual(clampRemoteSize("x", null), { cols: 80, rows: 24 });
  assert.deepEqual(computeTerminalSize(850, 195), { cols: 101, rows: 10 });
  // Unmeasured (hidden) host falls back to the classic 80x24.
  assert.deepEqual(computeTerminalSize(0, 0), { cols: 80, rows: 24 });
});

test("xterm theme follows the accent and the light/dark mode", () => {
  const dark = orbitXtermTheme("#5EB1A6", false);
  assert.equal(dark.background, "#111214");
  assert.equal(dark.cursor, "#5EB1A6");
  const light = orbitXtermTheme("#4560E6", true);
  assert.notEqual(light.background, dark.background);
  assert.equal(light.cursor, "#4560E6");
  for (const theme of [dark, light]) {
    for (const key of ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"]) {
      assert.match(theme[key], /^#[0-9A-F]{6}$/i);
    }
  }
});

test("a long paste goes in parts and keeps every character", () => {
  assert.deepEqual(inputChunks(""), []);
  assert.deepEqual(inputChunks("abc"), ["abc"]);
  assert.deepEqual(inputChunks("ab🙂cd", 3), ["ab", "🙂c", "d"]);
  const long = "linha com acentuação 🙂\n".repeat(9000);
  const parts = inputChunks(long);
  assert.equal(parts.join(""), long);
  for (const part of parts) assert.ok(new TextEncoder().encode(part).length <= 64 * 1024);
});

test("a message over the relay frame is caught before it is sent", () => {
  assert.ok(fitsRelayFrame({ type: "save_note", content: "x".repeat(100_000) }));
  assert.ok(!fitsRelayFrame({ type: "save_note", content: "x".repeat(200_000) }));
  assert.ok(!fitsRelayFrame({ type: "save_note", content: "é".repeat(100_000) }));
});

test("each agent has its mark, by id or by the name the computer sends", () => {
  assert.equal(agentMark("codex"), agentMark("Codex CLI"));
  assert.match(agentMark("Codex"), /official/);
  assert.equal(agentMark("claude"), agentMark("Claude Code"));
  assert.match(agentMark("Claude"), /#D97757/);
  assert.equal(agentMark("agy"), agentMark("Antigravity (agy)"));
  assert.match(agentMark("Antigravity"), /data:image\/png;base64,/);
  assert.equal(agentMark("copilot"), agentMark("GitHub Copilot CLI"));
  assert.match(agentMark("Copilot"), /agent-mark mono/);
  assert.equal(agentMark("opencode"), agentMark("OpenCode"));
  assert.match(agentMark("OpenCode"), /var\(--mark-muted\)/);
  assert.equal(agentMark("qwen"), agentMark("Qwen Code"));
  assert.match(agentMark("Qwen"), /data:image\/png;base64,/);
  assert.equal(agentMark(""), "");
  assert.equal(agentMark("Meu agente"), "");
});

test("icon-only buttons in app.js and index.html carry an aria-label", async () => {
  const { readFile } = await import("node:fs/promises");
  const missing = [];
  for (const name of ["app.js", "index.html"]) {
    const source = await readFile(new URL(`../${name}`, import.meta.url), "utf8");
    for (const match of source.matchAll(/<button\b/g)) {
      const start = match.index;
      const end = source.indexOf("</button>", start);
      if (end === -1) continue;
      const segment = source.slice(start, end);
      // The opening tag ends at the first ">" outside a ${...} expression.
      let depth = 0;
      let gt = -1;
      for (let i = 0; i < segment.length; i += 1) {
        if (segment.startsWith("${", i)) { depth += 1; i += 1; continue; }
        if (segment[i] === "}" && depth) depth -= 1;
        else if (segment[i] === ">" && !depth) { gt = i; break; }
      }
      const opening = segment.slice(0, gt + 1);
      const inner = segment.slice(gt + 1);
      if (opening.includes("aria-label")) continue;
      // Visible text names the button: a translated phrase or dynamic text.
      if (/\bt\("/.test(inner) || /\$\{\s*(escapeHtml\(|label\b)/.test(inner)) continue;
      let plain = inner.replace(/<[^>]*>/g, " ");
      for (let i = 0; i < 5; i += 1) {
        const stripped = plain.replace(/\$\{(?:[^{}]|\{[^{}]*\})*\}/g, " ");
        if (stripped === plain) break;
        plain = stripped;
      }
      plain = plain.replace(/\s+/g, " ").trim();
      // Only an icon, a glyph (such as "…") or nothing: it needs a label.
      if (plain.length <= 3) {
        missing.push(`${name}:${source.slice(0, start).split("\n").length}`);
      }
    }
  }
  assert.deepEqual(missing, []);
});

test("isNewerVersion matches Rust semver comparison and rejects malformed inputs", () => {
  assert.equal(isNewerVersion("0.103.0", "0.104.0"), true);
  assert.equal(isNewerVersion("0.9.9", "0.10.0"), true);
  assert.equal(isNewerVersion("v1.2.3", "V1.2.4"), true);
  assert.equal(isNewerVersion("1.9.9", "2.0.0"), true);
  assert.equal(isNewerVersion("1.2.3+build", "1.2.4-rc.1"), true);
  assert.equal(isNewerVersion("1.2.3", "1.2.3"), false);
  assert.equal(isNewerVersion("1.2.4", "1.2.3"), false);
  assert.equal(isNewerVersion("1.2.3", "1.2.3-rc.1"), false);
  for (const invalid of ["", "v", "1.2", "1.2.3.4", "a.b.c", "1..3", "1.+2.3", "latest", null, undefined, 123]) {
    assert.equal(isNewerVersion("1.0.0", invalid), false);
    assert.equal(isNewerVersion(invalid, "9.0.0"), false);
  }
});

test("summarizeVersions builds desktop, server, and relay rows safely", () => {
  const rows = summarizeVersions({
    relayInfo: {
      relay_version: "0.104.0",
      latest_version: "0.104.0",
      latest_url: "https://github.com/cpracideli/orbit/releases/tag/v0.104.0",
    },
    desktops: [
      { id: "d1", name: "MacBook", appVersion: "0.103.0", hostKind: "desktop" },
      { id: "s1", name: "VPS", appVersion: "v0.102.0", hostKind: "server" },
    ],
    activeDesktopId: "d1",
    activeCapabilities: ["files"],
    activeConnected: true,
  });
  assert.deepEqual(rows, [
    {
      kind: "desktop",
      version: "0.103.0",
      latestVersion: "0.104.0",
      latestUrl: "https://github.com/cpracideli/orbit/releases/tag/v0.104.0",
      status: "update",
      live: true,
      hostName: "MacBook",
      paired: true,
    },
    {
      kind: "server",
      version: "0.102.0",
      latestVersion: "0.104.0",
      latestUrl: "https://github.com/cpracideli/orbit/releases/tag/v0.104.0",
      status: "update",
      live: false,
      hostName: "VPS",
      paired: true,
    },
    {
      kind: "relay",
      version: "0.104.0",
      latestVersion: "0.104.0",
      latestUrl: "https://github.com/cpracideli/orbit/releases/tag/v0.104.0",
      status: "current",
      live: true,
      hostName: null,
      paired: true,
    },
  ]);

  // Infers host kind from activeCapabilities when hostKind is missing and rejects non-https URLs.
  const inferred = summarizeVersions({
    relayInfo: {
      relay_version: "0.100.0",
      latest_version: "0.104.0",
      latest_url: "javascript:alert(1)",
    },
    desktops: [{ id: "s2", name: "Linux Box", appVersion: "0.104.0" }],
    activeDesktopId: "s2",
    activeCapabilities: ["server"],
  });
  assert.equal(inferred[0].paired, false);
  assert.equal(inferred[0].version, null);
  assert.equal(inferred[1].paired, true);
  assert.equal(inferred[1].version, "0.104.0");
  assert.equal(inferred[1].status, "current");
  assert.equal(inferred[1].latestUrl, null);
  assert.equal(inferred[2].status, "update");
  assert.equal(inferred[2].latestUrl, null);
});

test("summarizeVersions never claims a state for missing or malformed versions", () => {
  const desktops = [
    { id: "d1", name: "Old host", hostKind: "desktop" },
    { id: "s1", name: "Odd host", hostKind: "server", appVersion: "nightly" },
  ];
  const [desktop, server, relay] = summarizeVersions({
    relayInfo: { relay_version: "0.104.0", latest_version: null },
    desktops,
    activeDesktopId: "d1",
    activeConnected: true,
  });
  assert.deepEqual([desktop.version, desktop.status, desktop.live, desktop.paired], [null, "unknown", true, true]);
  assert.deepEqual([server.version, server.status, server.live], [null, "unknown", false]);
  assert.deepEqual([relay.version, relay.status], ["0.104.0", "unknown"]);

  const offline = summarizeVersions();
  assert.ok(offline.every((row) => row.version === null && row.status === "unknown" && !row.live));
  const odd = summarizeVersions({ relayInfo: { relay_version: "0.104.0", latest_version: "latest" } });
  assert.deepEqual([odd[2].latestVersion, odd[2].status], [null, "unknown"]);
});
