import assert from "node:assert/strict";
import { createECDH, createHash } from "node:crypto";
import { createRequire } from "node:module";
import { createServer } from "node:http";
import { readFile, stat } from "node:fs/promises";
import { extname, join, normalize, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import {
  authProof,
  createSession,
  decodeBase64,
  encodeBase64,
  identityId,
  pairingProof,
  publicKey,
} from "../../crypto.js";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const webRoot = resolve(fileURLToPath(new URL("../..", import.meta.url)));
const b64url = (bytes) => encodeBase64(bytes, true);
const fixed = (value) => new Uint8Array(32).fill(value);
const desktopSecret = fixed(1);
const deviceSecret = fixed(2);
const desktopEphemeralSecret = fixed(3);
const relaySecret = fixed(5);
const relayNonce = fixed(6);
const pairingSecret = fixed(7);
const desktopPublic = publicKey(desktopSecret);
const devicePublic = publicKey(deviceSecret);
const desktopId = identityId(desktopPublic);
const deviceId = identityId(devicePublic);
const code = "AB12-CD34";
// Any 65-byte uncompressed-point-shaped value works: the browser API is mocked.
const vapidPublic = new Uint8Array(65).fill(4);

class MockPeer {
  constructor(socket, onText) {
    this.socket = socket;
    this.onText = onText;
    this.buffer = Buffer.alloc(0);
    this.parts = [];
    socket.on("data", (chunk) => this.consume(chunk));
    socket.on("close", () => {});
    socket.on("error", () => {});
  }

  send(value) {
    const data = Buffer.from(JSON.stringify(value));
    let header;
    if (data.length < 126) {
      header = Buffer.from([0x81, data.length]);
    } else if (data.length <= 0xffff) {
      header = Buffer.from([0x81, 126, data.length >> 8, data.length & 0xff]);
    } else {
      header = Buffer.alloc(10);
      header[0] = 0x81;
      header[1] = 127;
      header.writeBigUInt64BE(BigInt(data.length), 2);
    }
    this.socket.write(Buffer.concat([header, data]));
  }

  close() {
    this.socket.end(Buffer.from([0x88, 0x00]));
  }

  consume(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    while (this.buffer.length >= 2) {
      const first = this.buffer[0];
      const second = this.buffer[1];
      const opcode = first & 0x0f;
      const masked = (second & 0x80) !== 0;
      let length = second & 0x7f;
      let offset = 2;
      if (length === 126) {
        if (this.buffer.length < 4) return;
        length = this.buffer.readUInt16BE(2);
        offset = 4;
      } else if (length === 127) {
        if (this.buffer.length < 10) return;
        const longLength = this.buffer.readBigUInt64BE(2);
        if (longLength > 1_000_000n) return this.close();
        length = Number(longLength);
        offset = 10;
      }
      const maskOffset = offset;
      if (masked) offset += 4;
      if (this.buffer.length < offset + length) return;
      let payload = this.buffer.subarray(offset, offset + length);
      if (masked) {
        const key = this.buffer.subarray(maskOffset, maskOffset + 4);
        payload = Buffer.from(payload);
        for (let index = 0; index < payload.length; index += 1) {
          payload[index] ^= key[index % 4];
        }
      }
      this.buffer = this.buffer.subarray(offset + length);
      if (opcode === 0x8) return this.close();
      if (opcode === 0x9) {
        this.socket.write(Buffer.concat([Buffer.from([0x8a, payload.length]), payload]));
        continue;
      }
      // Chromium splits large messages: opcode 0 continues the previous frame.
      if (opcode === 0x1 || opcode === 0x0) {
        this.parts.push(payload);
        if (first & 0x80) this.onText(Buffer.concat(this.parts.splice(0)).toString("utf8"));
      }
    }
  }
}

class MockRelay {
  constructor() {
    this.received = [];
    this.pushFrames = [];
    this.orchestratorRuns = null;
    this.capabilities = null;
    this.helloMeta = null;
    this.versionInfo = null;
    this.versionRequests = [];
    /** `{ revision, items }` per tab; a tab without one has no known conversation. */
    this.chats = {};
    this.sessions = null;
    this.agentOptions = null;
    this.files = new Map();
    this.queue = null;
    this.flowView = null;
    this.git = null;
    this.holdUploads = false;
    this.heldUploads = [];
    this.peer = null;
    this.session = null;
    this.deviceEphPublic = null;
    this.server = createServer((request, response) => this.serve(request, response));
    this.server.on("upgrade", (request, socket) => this.upgrade(request, socket));
  }

  async listen() {
    await new Promise((resolveListen) => this.server.listen(0, "127.0.0.1", resolveListen));
    return `http://127.0.0.1:${this.server.address().port}`;
  }

  async close() {
    this.peer?.close();
    await new Promise((resolveClose) => this.server.close(resolveClose));
  }

  async serve(request, response) {
    const parsedUrl = new URL(request.url, "http://localhost");
    const urlPath = parsedUrl.pathname;
    if (urlPath === "/api/version") {
      this.versionRequests.push(parsedUrl.search);
      if (this.versionInfo) {
        response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
        response.end(JSON.stringify(this.versionInfo));
      } else {
        response.writeHead(404).end("Not found");
      }
      return;
    }
    if (urlPath === "/push/public-key") {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify({ public_key: b64url(vapidPublic) }));
      return;
    }
    const relative = urlPath === "/" || urlPath === "/pair" ? "index.html" : urlPath.slice(1);
    const file = resolve(webRoot, normalize(relative));
    if (file !== webRoot && !file.startsWith(`${webRoot}${sep}`)) {
      response.writeHead(403).end();
      return;
    }
    try {
      const info = await stat(file);
      if (!info.isFile()) throw new Error("not a file");
      const contentTypes = {
        ".html": "text/html; charset=utf-8",
        ".js": "text/javascript; charset=utf-8",
        ".mjs": "text/javascript; charset=utf-8",
        ".css": "text/css; charset=utf-8",
        ".svg": "image/svg+xml",
        ".png": "image/png",
        ".woff2": "font/woff2",
        ".webmanifest": "application/manifest+json",
      };
      response.writeHead(200, {
        "content-type": contentTypes[extname(file)] ?? "application/octet-stream",
        "cache-control": "no-store",
      });
      response.end(await readFile(file));
    } catch {
      response.writeHead(404).end("Not found");
    }
  }

  upgrade(request, socket) {
    if (request.url !== "/ws/device") return socket.destroy();
    const accept = createHash("sha1")
      .update(`${request.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest("base64");
    socket.write([
      "HTTP/1.1 101 Switching Protocols",
      "Upgrade: websocket",
      "Connection: Upgrade",
      `Sec-WebSocket-Accept: ${accept}`,
      "",
      "",
    ].join("\r\n"));
    this.peer = new MockPeer(socket, (text) => this.onWireMessage(JSON.parse(text)));
  }

  onWireMessage(message) {
    if (message.type === "pair" || message.type === "reconnect") {
      this.handshake = message;
      this.deviceEphPublic = decodeBase64(message.device_ephemeral_key);
      if (message.type === "pair") {
        const expectedProof = pairingProof(
          pairingSecret,
          desktopPublic,
          decodeBase64(message.device_public_key),
          this.deviceEphPublic,
          code,
        );
        assert.equal(message.code, code);
        assert.equal(message.pairing_proof, b64url(expectedProof));
      }
      this.peer.send({
        type: "challenge",
        relay_ephemeral_key: b64url(publicKey(relaySecret)),
        nonce: b64url(relayNonce),
      });
      return;
    }
    if (message.type === "auth_proof") {
      const expectedProof = authProof(
        deviceSecret,
        devicePublic,
        publicKey(relaySecret),
        relayNonce,
      );
      assert.equal(message.proof, b64url(expectedProof));
      this.session = createSession({
        role: "desktop",
        localStaticSecret: desktopSecret,
        localEphemeralSecret: desktopEphemeralSecret,
        peerStaticPublic: devicePublic,
        peerEphemeralPublic: this.deviceEphPublic,
      });
      this.peer.send({
        type: this.handshake.type === "pair" ? "paired" : "ready",
        desktop_id: desktopId,
        device_id: deviceId,
        desktop_ephemeral_key: b64url(publicKey(desktopEphemeralSecret)),
      });
      return;
    }
    if (message.type === "register_push") {
      this.pushFrames.push(message);
      this.peer.send({ type: "push_registered" });
      return;
    }
    if (message.type === "envelope") {
      assert.equal(message.from, deviceId);
      assert.equal(message.to, desktopId);
      const remote = this.session.decryptMessage(message.ciphertext);
      this.received.push(remote);
      if (remote.type === "hello" && (this.capabilities || this.helloMeta)) {
        const meta = this.helloMeta ?? {};
        this.sendRemote({
          type: "hello",
          version: 2,
          device_name: meta.device_name ?? "orbit-server",
          capabilities: this.capabilities ?? [],
          ...(meta.app_version ? { app_version: meta.app_version } : {}),
          ...(meta.host_kind ? { host_kind: meta.host_kind } : {}),
        });
      }
      if (remote.type === "read_chat") {
        const chat = this.chats[remote.session_id] ?? {};
        const same = chat.revision && chat.revision === remote.revision;
        this.sendRemote({ type: "chat", session_id: remote.session_id, ...chat, ...(same ? { items: undefined } : {}) });
      }
      if (remote.type === "open_shell") {
        this.sendRemote({
          type: "workspaces",
          workspaces: [{
            id: remote.workspace_id,
            name: "orbit",
            path: "/workspace/orbit",
            sessions: [
              { id: "session-1", title: "Terminal · bash", kind: "shell", status: "idle" },
              { id: "session-3", title: "Shell 3", kind: "shell", status: "idle" },
            ],
          }],
        });
        this.sendRemote({ type: "session_opened", session_id: "session-3" });
      }
      if (remote.type === "upload_chunk") {
        if (this.holdUploads) this.heldUploads.push(remote);
        else this.saveChunk(remote);
      }
      if (this.queue) this.serveQueue(remote);
      if (remote.type === "watch_flow" && this.flowView) {
        this.sendRemote({ type: "flow_state", view: this.flowView, truncated: false });
      }
      if (/^(flow_start|flow_control|read_flow_node|read_flow_diff|send_orchestrator_task)$/.test(remote.type) && this.onFlowControl) {
        this.onFlowControl(remote);
      }
      if ((remote.type === "check_self_update" || remote.type === "start_self_update") && this.onSelfUpdate) {
        this.onSelfUpdate(remote);
      }
      if (remote.type === "request_session_metrics" && this.flowView) {
        const sessions = (this.flowView.agents ?? []).map((a) => a.metrics).filter(Boolean);
        this.sendRemote({ type: "session_metrics", sessions, truncated: false });
      }
      if (this.git && remote.type === "git_status") {
        this.sendRemote({ type: "git_status_result", workspace_id: remote.workspace_id, is_repo: true, branch: "main", staged: [], unstaged: [], untracked: [], conflicted: [], ...this.git.status });
      }
      if (this.library) this.serveLibrary(remote);
      if (this.conversations) this.serveConversations(remote);
      if (this.git && remote.type === "list_worktrees") {
        this.sendRemote({ type: "worktrees_result", workspace_id: remote.workspace_id, base: "main", worktrees: this.git.worktrees });
      }
      if (this.git && remote.type === "git_diff") {
        this.sendRemote({ type: "git_diff_result", workspace_id: remote.workspace_id, path: remote.path, side: remote.side, additions: 1, deletions: 1, lines: this.git.lines });
      }
      if (remote.type === "list_workspaces") {
        this.sendRemote({
          type: "workspaces",
          workspaces: [{
            id: "workspace-1",
            name: "orbit",
            path: "/workspace/orbit",
            sessions: this.sessions ?? [{
              id: "session-1",
              title: "Terminal · bash",
              kind: "shell",
              status: "idle",
            }],
          }],
        });
      }
      if (remote.type === "list_agent_options") {
        this.sendRemote({ type: "agent_options", workspace_id: remote.workspace_id, ...this.agentOptions });
      }
      if (remote.type === "start_terminal") {
        this.sendRemote({
          type: "workspaces",
          workspaces: [{
            id: remote.workspace_id,
            name: "orbit",
            path: "/workspace/orbit",
            sessions: [
              { id: "session-1", title: "Terminal · bash", kind: "shell", status: "idle" },
              { id: "session-2", title: "Shell 2", kind: "shell", status: "idle" },
            ],
          }],
        });
        this.sendRemote({ type: "session_started", session_id: "session-2" });
      }
      if (remote.type === "list_orchestrator_runs" && this.orchestratorRuns) {
        this.sendRemote({ type: "orchestrator_runs", runs: this.orchestratorRuns });
      }
    }
  }

  /** Like the desktop: the text is searched there, and a conversation opens a new tab. */
  serveConversations(remote) {
    const reply = (type, fields) => this.sendRemote({ type, workspace_id: remote.workspace_id, ...fields });
    if (remote.type === "list_conversations") {
      const word = (remote.query ?? "").toLowerCase();
      const items = this.conversations
        .filter((item) => (remote.everywhere || item.path === "/workspace/orbit") && `${item.title} ${item.text}`.toLowerCase().includes(word))
        .map(({ text, ...item }) => (word && !item.title.toLowerCase().includes(word) ? { ...item, snippet: text } : item));
      reply("conversations", { query: remote.query, everywhere: remote.everywhere, items });
    }
    if (remote.type === "resume_conversation") {
      const item = this.conversations.find(({ id }) => id === remote.id);
      if (item.refuse) return reply("conversation_refused", { id: remote.id, code: item.refuse });
      this.sendRemote({
        type: "workspaces",
        workspaces: [{
          id: "workspace-1",
          name: "orbit",
          path: "/workspace/orbit",
          sessions: [{ id: "session-4", title: item.title, kind: "agent", status: "idle" }],
        }],
      });
      this.sendRemote({ type: "session_started", session_id: "session-4" });
    }
  }

  /** Like the desktop: a revision that is not the last one is refused. */
  serveLibrary(remote) {
    const { library } = this;
    const reply = (type, fields) => this.sendRemote({ type, workspace_id: remote.workspace_id, ...fields });
    const list = () => reply("library", { items: library.items, places: library.places });
    const text = () => reply("library_text", { id: remote.id, content: library.text, revision: `r${library.revision}` });
    const done = (op, error) => reply("library_done", { op, id: remote.id, error });
    if (remote.type === "list_library") list();
    if (remote.type === "read_library_item") text();
    if (remote.type === "save_library_item") {
      if (remote.revision !== `r${library.revision}`) return done("save", "changed");
      library.text = remote.content;
      library.revision += 1;
      done("save");
      text();
      list();
    }
    if (remote.type === "delete_library_item") {
      library.items = library.items.filter((item) => item.id !== remote.id);
      done("delete");
      list();
    }
  }

  /** Same rule as the desktop: a request id counts once. */
  serveQueue(remote) {
    const { queue } = this;
    if (remote.type === "queue_add") {
      if (!queue.seen.has(remote.request_id)) {
        queue.seen.add(remote.request_id);
        queue.tasks.push({ id: queue.tasks.length + 1, workspace_id: remote.workspace_id, text: remote.text, target: remote.target, state: "waiting" });
      }
      this.sendRemote({ type: "queue_added", request_id: remote.request_id });
    } else if (remote.type === "queue_remove") {
      queue.tasks = queue.tasks.filter((task) => task.id !== remote.id);
    } else if (remote.type === "queue_pause") {
      queue.pause = remote.paused ? "asked" : undefined;
    } else if (remote.type !== "watch_queue") {
      return;
    }
    this.sendRemote({ type: "queue_state", tasks: queue.tasks, agents: queue.agents, pause: queue.pause });
  }

  /** Same rule as the desktop: only the next piece counts, and the answer says how much it has. */
  saveChunk({ upload_id: id, name, size, offset, data }) {
    const file = this.files.get(id) ?? { name, bytes: Buffer.alloc(0) };
    if (offset === file.bytes.length) {
      file.bytes = Buffer.concat([file.bytes, Buffer.from(data, "base64")]);
      this.files.set(id, file);
    }
    this.sendRemote({ type: "upload_progress", upload_id: id, received: file.bytes.length, done: file.bytes.length === size });
  }

  releaseUploads() {
    this.holdUploads = false;
    this.heldUploads.splice(0).forEach((chunk) => this.saveChunk(chunk));
  }

  sendRemote(message) {
    this.peer.send({
      type: "envelope",
      from: desktopId,
      to: deviceId,
      ciphertext: this.session.encryptMessage(message),
    });
  }

  async waitForMessage(type, predicate = () => true) {
    const find = () => this.received.find((message) => message.type === type && predicate(message));
    const initial = find();
    if (initial) return initial;
    await new Promise((resolveWait, reject) => {
      const poll = setInterval(() => {
        if (find()) {
          clearInterval(poll);
          clearTimeout(timeout);
          resolveWait();
        }
      }, 20);
      const timeout = setTimeout(() => {
        clearInterval(poll);
        reject(new Error(`Timed out waiting for ${type}`));
      }, 12000);
    });
    return find();
  }
}

async function seedDeviceIdentity(page, baseUrl) {
  await page.goto(baseUrl);
  await page.evaluate(async (savedIdentity) => {
    const database = await new Promise((resolveDb, rejectDb) => {
      const request = indexedDB.open("orbit-remote", 1);
      request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
      request.onsuccess = () => resolveDb(request.result);
      request.onerror = () => rejectDb(request.error);
    });
    await new Promise((resolveTx, rejectTx) => {
      const tx = database.transaction("records", "readwrite");
      tx.objectStore("records").put({ key: "identity", value: savedIdentity });
      tx.oncomplete = resolveTx;
      tx.onerror = () => rejectTx(tx.error);
    });
    database.close();
  }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });
}

test("paired phone UI operates the encrypted remote protocol", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({
      locale: "pt-BR",
      viewport: { width: 390, height: 844 },
      deviceScaleFactor: 1,
      isMobile: true,
      hasTouch: true,
    });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const identity = {
      secret: b64url(deviceSecret),
      publicKey: b64url(devicePublic),
      id: deviceId,
    };
    await page.goto(baseUrl);
    await page.evaluate(async () => {
      await navigator.serviceWorker.ready;
      const manifest = await fetch("./manifest.webmanifest").then((response) => response.json());
      const appShell = await caches.match(new URL("./app.js", location.href));
      await document.fonts.ready;
      return {
        manifest,
        appShell: Boolean(appShell),
        inter: document.fonts.check("400 14px Inter"),
        mono: document.fonts.check('400 12px "JetBrains Mono"'),
      };
    }).then(({ manifest, appShell, inter, mono }) => {
      assert.equal(manifest.display, "standalone");
      assert.ok(manifest.icons.some((entry) => entry.sizes === "192x192"));
      assert.ok(manifest.icons.some((entry) => entry.sizes === "512x512"));
      assert.ok(appShell);
      assert.ok(inter);
      assert.ok(mono);
    });
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, identity);

    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Conectar", exact: true }).click();
    await page.getByRole("heading", { name: "Orbit", exact: true }).waitFor();
    await page.locator('[data-project="workspace-1"]').waitFor();
    assert.match(await page.locator('[data-project="workspace-1"]').textContent(), /1 terminal/);
    assert.equal(await page.locator("#pairing-url").count(), 0);
    // A desktop without Orchestrator history keeps the empty state.
    await page.getByText("Nenhuma execução do Orquestrador ainda.").waitFor();

    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-session="session-1"]').click();
    await page.locator("#terminal-output").waitFor();
    relay.sendRemote({
      type: "terminal_output",
      session_id: "session-1",
      seq: 1,
      data: "remote$ ready\n",
    });
    await page.getByText("remote$ ready").waitFor();
    const ack = await relay.waitForMessage("ack");
    assert.equal(ack.seq, 1);

    await page.locator("#terminal-input").fill("echo remote");
    await page.locator("#terminal-input").press("Enter");
    const input = await relay.waitForMessage("input");
    assert.equal(input.data, "echo remote");
    const enter = await relay.waitForMessage("input", (message) => message.data === "\r");
    assert.equal(enter.data, "\r");

    relay.sendRemote({
      type: "approval_request",
      id: "approval-1",
      session_id: "session-1",
      summary: "Executar uma ação de teste?",
    });
    await page.getByText("Executar uma ação de teste?").waitFor();
    assert.match(await page.locator("#terminal-output").textContent(), /remote\$ ready/);
    // Um toque logo que o pedido aparece não conta: o dedo podia estar indo para outra coisa.
    await page.locator('[data-approve="approval-1"]').click();
    assert.ok(!relay.received.some((message) => message.type === "approval_decision"));
    await page.waitForTimeout(700);
    await page.locator('[data-approve="approval-1"]').click();
    const decision = await relay.waitForMessage("approval_decision");
    assert.equal(decision.id, "approval-1");
    assert.equal(decision.approve, true);

    // Uma pergunta: adiar recolhe a folha, e tocar numa opção já responde.
    relay.sendRemote({
      type: "approval_request",
      id: "approval-2",
      session_id: "session-1",
      summary: "remote fez uma pergunta: Qual banco?",
      ask: {
        kind: "question",
        tab: "remote",
        wants: "fez uma pergunta",
        subject: "Qual banco?",
        questions: [{ question: "Qual banco?", options: [{ label: "SQLite" }, { label: "Postgres" }] }],
      },
    });
    await page.getByText("Qual banco?").waitFor();
    await page.locator('[data-action="approvals-later"]').click();
    await page.getByText("1 pedido esperando você").click();
    await page.waitForTimeout(700);
    await page.getByRole("button", { name: "Postgres" }).click();
    const answer = await relay.waitForMessage("approval_decision", (message) => message.id === "approval-2");
    assert.deepEqual(answer.answers, ["Postgres"]);

    // Respondido no computador: some daqui também.
    relay.sendRemote({ type: "approval_request", id: "approval-3", session_id: "session-1", summary: "Outro pedido" });
    await page.getByText("Outro pedido").waitFor();
    relay.sendRemote({ type: "approval_resolved", id: "approval-3" });
    await page.getByText("Outro pedido").waitFor({ state: "detached" });

    // O computador só manda pedidos a quem avisa que os mostra por inteiro.
    assert.ok(relay.received.some((message) => message.type === "hello" && message.capabilities?.includes("approvals")));
    assert.ok(relay.received.some((message) => message.type === "list_workspaces"));
    assert.ok(relay.received.some((message) => message.type === "subscribe"));

    // Voltar leva ao projeto, que abre um terminal novo no computador.
    await page.locator('.term-head .icon-button[aria-label="Voltar"]').click();
    await page.locator('[data-start-terminal="workspace-1"]').click();
    const start = await relay.waitForMessage("start_terminal");
    assert.equal(start.workspace_id, "workspace-1");
    await relay.waitForMessage("subscribe", (message) => message.session_id === "session-2");
    await page.locator("#terminal-output").waitFor();
    assert.match(await page.locator(".term-title strong").textContent(), /Shell 2/);
    await page.locator('.term-head .icon-button[aria-label="Voltar"]').click();
    await page.locator('[data-session="session-2"]').waitFor();
    await page.locator('.tab-item[data-screen="settings"]').click();
    await page.locator('[data-action="pair"]').click();
    await page.locator(`[data-reconnect="${desktopId}"]`).waitFor();
    await page.locator(`[data-reconnect="${desktopId}"]`).click();
    await page.getByRole("heading", { name: "Orbit", exact: true }).waitFor();
    assert.ok(relay.received.filter((message) => message.type === "hello").length >= 2);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("PWA shell opens from cache when the network is offline", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 } });
    const page = await context.newPage();
    await page.goto(baseUrl);
    await page.evaluate(() => navigator.serviceWorker.ready);
    await page.reload();
    assert.ok(await page.evaluate(() => Boolean(navigator.serviceWorker.controller)));
    await context.setOffline(true);
    await page.goto(`${baseUrl}/pair`);
    await page.getByRole("heading", { name: "Orbit Remoto" }).waitFor();
    await context.setOffline(false);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("PWA offers notifications, subscribes with the relay VAPID key and registers it", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({
      locale: "pt-BR",
      viewport: { width: 390, height: 844 },
      isMobile: true,
      hasTouch: true,
    });
    await context.addInitScript(() => {
      // Mock the browser push stack: no real push service in headless tests.
      window.__push = { subscribeCalls: [], unsubscribed: 0 };
      let permission = "default";
      Object.defineProperty(Notification, "permission", { get: () => permission, configurable: true });
      Notification.requestPermission = async () => { permission = "granted"; return permission; };
      let current = null;
      PushManager.prototype.getSubscription = async () => current;
      PushManager.prototype.subscribe = async function subscribe(options) {
        window.__push.subscribeCalls.push({
          userVisibleOnly: options.userVisibleOnly,
          key: Array.from(new Uint8Array(options.applicationServerKey)),
        });
        current = {
          endpoint: "https://push.example.test/send/abc",
          options: { applicationServerKey: options.applicationServerKey },
          toJSON: () => ({
            endpoint: "https://push.example.test/send/abc",
            keys: { p256dh: "B".repeat(87), auth: "a".repeat(22) },
          }),
          unsubscribe: async () => { window.__push.unsubscribed += 1; current = null; return true; },
        };
        return current;
      };
    });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    await page.goto(baseUrl);
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });

    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Conectar", exact: true }).click();
    await page.getByRole("heading", { name: "Orbit", exact: true }).waitFor();

    await page.locator('.tab-item[data-screen="settings"]').click();
    // Button only shows because PushManager exists; nothing is sent before the click.
    const enable = page.getByRole("button", { name: "Ativar notificações" });
    await enable.waitFor();
    assert.equal(relay.pushFrames.length, 0);
    await enable.click();

    await page.getByRole("button", { name: "Notificações ativas" }).waitFor();
    for (let attempt = 0; attempt < 100 && !relay.pushFrames.length; attempt += 1) {
      await new Promise((resolveWait) => setTimeout(resolveWait, 50));
    }
    assert.equal(relay.pushFrames.length, 1);
    assert.deepEqual(relay.pushFrames[0], {
      type: "register_push",
      subscription: {
        endpoint: "https://push.example.test/send/abc",
        p256dh: "B".repeat(87),
        auth: "a".repeat(22),
      },
    });
    const calls = await page.evaluate(() => window.__push.subscribeCalls);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].userVisibleOnly, true);
    assert.deepEqual(calls[0].key, Array.from(vapidPublic));

  } finally {
    await browser.close();
    await relay.close();
  }
});

test("service worker shows a generic notification on push", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 } });
    const page = await context.newPage();
    await page.goto(baseUrl);
    await page.evaluate(() => navigator.serviceWorker.ready);
    const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
    const shown = await worker.evaluate(async () => {
      const calls = [];
      const original = self.registration.showNotification.bind(self.registration);
      self.registration.showNotification = async (title, options) => { calls.push({ title, options }); };
      let done;
      self.dispatchEvent(Object.assign(new Event("push"), { waitUntil: (promise) => { done = promise; }, data: null }));
      await done;
      self.registration.showNotification = original;
      return calls;
    });
    assert.equal(shown.length, 1);
    assert.equal(shown[0].title, "Orbit Remoto");
    assert.equal(shown[0].options.body, "Uma sessão do seu desktop precisa de você");
    assert.equal(shown[0].options.tag, "orbit-remote");
    assert.equal(shown[0].options.icon, "./icon-192.png");
    assert.equal(shown[0].options.data.url, "/index.html");
    const caches = await page.evaluate(() => caches.keys());
    assert.ok(caches.some((name) => name.startsWith("orbit-remote-shell-")));
  } finally {
    await browser.close();
    await relay.close();
  }
});

/** Saves the phone's identity and pairs it with the mock computer. */
async function pairPhone(page, baseUrl, connect = "Conectar", ready = '[data-project="workspace-1"]') {
  await page.goto(baseUrl);
  await page.evaluate(async (savedIdentity) => {
    const database = await new Promise((resolveDb, rejectDb) => {
      const request = indexedDB.open("orbit-remote", 1);
      request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
      request.onsuccess = () => resolveDb(request.result);
      request.onerror = () => rejectDb(request.error);
    });
    await new Promise((resolveTx, rejectTx) => {
      const tx = database.transaction("records", "readwrite");
      tx.objectStore("records").put({ key: "identity", value: savedIdentity });
      tx.oncomplete = resolveTx;
      tx.onerror = () => rejectTx(tx.error);
    });
    database.close();
  }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });
  await page.goto(`${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`);
  await page.getByRole("button", { name: connect, exact: true }).click();
  await page.locator(ready).waitFor();
}

test("phone gives the computer its own push subscription and a tapped notice opens the session", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["push"];
  relay.sessions = [
    { id: "session-1", title: "Terminal", kind: "shell", status: "idle" },
    { id: "session-2", title: "Claude", kind: "agent", status: "awaiting_approval" },
  ];
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ channel: "chromium", headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR;
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    await context.grantPermissions(["notifications"], { origin: baseUrl });
    await context.addInitScript(() => {
      let current = null;
      PushManager.prototype.getSubscription = async () => current;
      PushManager.prototype.subscribe = async (options) => {
        const key = new Uint8Array(options.applicationServerKey);
        current = {
          options: { applicationServerKey: key.buffer },
          toJSON: () => ({ endpoint: "https://push.example.test/send/abc", keys: { p256dh: btoa(String.fromCharCode(...key)), auth: "a".repeat(22) } }),
          unsubscribe: async () => { current = null; return true; },
        };
        return current;
      };
    });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await pairPhone(page, baseUrl);
    await page.locator('.tab-item[data-screen="settings"]').click();
    await page.getByRole("button", { name: "Ativar notificações" }).click();
    const { target } = await relay.waitForMessage("set_push");
    assert.equal(target.endpoint, "https://push.example.test/send/abc");
    // The subscription is for the public half of the key that the computer got.
    const pair = createECDH("prime256v1");
    pair.setPrivateKey(Buffer.from(target.vapid_key, "base64url"));
    assert.equal(Buffer.from(target.p256dh, "base64").toString("hex"), pair.getPublicKey("hex"));
    assert.equal(relay.pushFrames.length, 0);
    relay.sendRemote({ type: "push_set", active: true });

    // A notice with its reason, shown by the real service worker.
    const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
    const shown = await worker.evaluate(async (data) => {
      self.dispatchEvent(new PushEvent("push", { data: JSON.stringify(data) }));
      for (let attempt = 0; attempt < 50; attempt += 1) {
        const [notification] = await self.registration.getNotifications();
        if (notification) return { title: notification.title, body: notification.body, tag: notification.tag, url: notification.data.url };
        await new Promise((resolveWait) => setTimeout(resolveWait, 50));
      }
      return null;
    }, { kind: "permission", host: desktopId, session: "session-2", tab: "Claude", project: "orbit", detail: "npm test" });
    assert.deepEqual(shown, {
      title: "Claude pede sua permissão",
      body: "orbit\nnpm test",
      tag: "orbit-session-2",
      url: `/index.html#abrir=${desktopId}.session-2`,
    });

    // Tapped with the app open: it goes to the session, and the notice leaves the shade.
    await worker.evaluate(async (message) => {
      const [client] = await self.clients.matchAll({ type: "window" });
      client.postMessage(message);
    }, { type: "open-session", host: desktopId, session: "session-2" });
    await relay.waitForMessage("subscribe", (message) => message.session_id === "session-2");
    await page.locator("#terminal-output").waitFor();
    await page.waitForFunction(async () => {
      const registration = await navigator.serviceWorker.ready;
      return (await registration.getNotifications()).length === 0;
    });

    // Tapped with the app closed: the address says what to open.
    relay.received = [];
    const cold = await context.newPage();
    await page.close();
    await cold.goto(`${baseUrl}${shown.url}`);
    await relay.waitForMessage("subscribe", (message) => message.session_id === "session-2");
    await cold.locator("#terminal-output").waitFor();
    assert.equal(new URL(cold.url()).hash, "");
    // Every connection gives the subscription again, in case the computer lost it.
    await relay.waitForMessage("set_push", (message) => message.target.vapid_key === target.vapid_key);
    if (shots) await cold.screenshot({ path: join(shots, "aviso-aberto.png") });
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("app follows the browser's language and can be switched in the settings", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["push", "uploads", "access_log", "agent_permissions"];
  relay.sessions = [{ id: "session-1", title: "Claude", kind: "agent", status: "awaiting_input" }];
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR;
  try {
    const context = await browser.newContext({ locale: "en-US", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    /** What a person can read or hear on this screen that still looks Portuguese. */
    const leftovers = [];
    const checkEnglish = async (name) => {
      const left = await page.evaluate(() => {
        const texts = [document.title, ...document.body.innerText.split("\n")];
        document.querySelectorAll("[aria-label], [placeholder], [title]").forEach((element) => {
          texts.push(element.ariaLabel, element.getAttribute("placeholder"), element.title);
        });
        return texts.filter((text) => /[áéíóúâêôãõç]|\b(de|da|para|em|um|uma|novo|nova|abrir|voltar|enviar|nenhum)\b/i.test((text ?? "").replace("Português", "")));
      });
      leftovers.push(...left.map((text) => `${name}: ${text}`));
      if (shots) await page.screenshot({ path: join(shots, `en-${name}.png`) });
    };
    await page.goto(baseUrl);
    await page.getByRole("heading", { name: "Orbit Remote" }).waitFor();
    await checkEnglish("pairing");
    await pairPhone(page, baseUrl, "Connect");
    assert.equal(await page.evaluate(() => document.documentElement.lang), "en");
    await checkEnglish("home");
    await page.locator('.tab-item[data-screen="usage"]').click();
    await checkEnglish("usage");
    await page.locator('.tab-item[data-screen="new-agent"]').click();
    await checkEnglish("agent");
    await page.locator('.tab-item[data-screen="home"]').click();
    await page.locator('[data-project="workspace-1"]').click();
    for (const tab of ["files", "git", "graph", "notes", "sessions"]) {
      await page.locator(`[data-project-tab="${tab}"]`).click();
      await checkEnglish(`project-${tab}`);
    }
    await page.locator('[data-session="session-1"]').first().click();
    await page.locator("#terminal-output").waitFor();
    await checkEnglish("terminal");
    await page.locator('[data-open-sheet="snippets"]').first().click();
    await checkEnglish("snippets");

    // The choice survives the reload and beats the browser's language.
    await page.goto(baseUrl);
    await page.locator('.tab-item[data-screen="settings"]').click();
    await checkEnglish("settings");
    assert.deepEqual(leftovers, []);
    await page.getByRole("button", { name: "Português" }).click();
    await page.locator('.tab-item[data-screen="settings"]', { hasText: "Ajustes" }).click();
    await page.getByRole("heading", { name: "Ajustes" }).waitFor();
    assert.equal(await page.evaluate(() => document.documentElement.lang), "pt-BR");
    if (shots) await page.screenshot({ path: join(shots, "pt-settings.png") });
    // The service worker writes notices in the same language.
    const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
    assert.equal(await worker.evaluate(() => self.orbitNotices.language()), "pt");
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("phone sends a photo to an agent and the message waits for it", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["uploads"];
  relay.sessions = [{ id: "session-1", title: "Claude", kind: "agent", status: "idle" }];
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR;
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.goto(baseUrl);
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });
    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Conectar", exact: true }).click();
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-session="session-1"]').click();
    await page.locator("#terminal-output").waitFor();
    relay.sendRemote({ type: "terminal_output", session_id: "session-1", seq: 1, data: "> \r\n" });

    // A photo larger than agents use is redrawn smaller, as JPEG.
    const photo = Buffer.from(await page.evaluate(async () => {
      const canvas = document.createElement("canvas");
      Object.assign(canvas, { width: 3000, height: 1500 });
      const context = canvas.getContext("2d");
      context.fillStyle = "#c33";
      context.fillRect(0, 0, 3000, 1500);
      context.fillStyle = "#fff";
      context.font = "200px sans-serif";
      context.fillText("TypeError", 300, 800);
      const blob = await new Promise((done) => canvas.toBlob(done, "image/png"));
      return Array.from(new Uint8Array(await blob.arrayBuffer()));
    }));
    relay.holdUploads = true;
    const chooser = page.waitForEvent("filechooser");
    await page.locator('[data-action="attach"]').click();
    const log = Buffer.from("erro 1\n".repeat(20000));
    await (await chooser).setFiles([
      { name: "Erro na tela.png", mimeType: "image/png", buffer: photo },
      { name: "servidor.log", mimeType: "text/plain", buffer: log },
    ]);
    await page.locator(".attach").nth(1).waitFor();
    await page.locator("#terminal-input").fill("corrija este erro");
    await page.locator(".attach img").waitFor();
    await relay.waitForMessage("upload_chunk", (message) => message.name === "servidor.log");
    // A status update redraws the screen and renames the tab: files and text stay.
    relay.sendRemote({ type: "agent_status", session_id: "session-1", status: "awaiting_input", title: "Corrigir o login" });
    await page.locator(".term-title strong").getByText("Corrigir o login").waitFor();
    // On the phone's keyboard Enter is a new line; the button sends.
    await page.locator(".send-button").click();
    await page.getByText("A mensagem sai quando o envio terminar").waitFor();
    assert.equal(relay.received.filter((message) => message.type === "input_with_files").length, 0);
    assert.equal(await page.locator("#terminal-input").inputValue(), "corrija este erro");
    // The strip never covers the end of the terminal nor brings the "go to the end" button.
    assert.equal(await page.locator("#jump-bottom").isVisible(), false);
    if (shots) await page.screenshot({ path: join(shots, "enviar-1-a-caminho.png") });

    relay.releaseUploads();
    const sent = await relay.waitForMessage("input_with_files");
    assert.equal(sent.text, "corrija este erro");
    assert.equal(sent.uploads.length, 2);
    const [image, text] = sent.uploads.map((id) => relay.files.get(id));
    assert.equal(image.name, "Erro na tela.jpg");
    assert.deepEqual([...image.bytes.subarray(0, 3)], [0xff, 0xd8, 0xff]);
    assert.ok(text.bytes.equals(log));
    await relay.waitForMessage("input", (message) => message.data === "\r");
    assert.equal(await page.locator(".attach").count(), 0);
    assert.equal(await page.locator("#terminal-input").inputValue(), "");

    // The next one is dropped before going.
    const again = page.waitForEvent("filechooser");
    await page.locator('[data-action="attach"]').click();
    await (await again).setFiles([{ name: "outro.txt", mimeType: "text/plain", buffer: Buffer.from("x") }]);
    await page.locator(".attach.done").waitFor();
    if (shots) await page.screenshot({ path: join(shots, "enviar-2-pronto.png") });
    await page.locator("[data-upload-remove]").click();
    await relay.waitForMessage("upload_cancel");
    assert.equal(await page.locator(".attach").count(), 0);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("phone sees the queue, adds to it once and pauses it", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["queue"];
  relay.sessions = [{ id: "session-1", title: "Claude", kind: "agent", status: "running" }];
  relay.queue = {
    seen: new Set(),
    agents: [{ session_id: "session-1", workspace_id: "workspace-1", title: "Claude", hold: "working" }],
    tasks: [
      { id: 1, workspace_id: "workspace-1", text: "Troque o ícone do botão de sair", state: "running", session_id: "session-1", started_at: Math.floor(Date.now() / 1000) - 180 },
      { id: 2, workspace_id: "workspace-1", text: "Escreva os testes da tela de login\ne rode todos", state: "waiting" },
    ],
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR;
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.getByText("Fila de pedidos (1)").waitFor();
    await page.getByText("Claude está fazendo · 3 min").waitFor();

    const field = page.getByRole("textbox", { name: "Pedido" });
    const add = page.getByRole("button", { name: "Pôr na fila" });
    assert.equal(await add.isDisabled(), true);
    await field.fill("Atualize o README");
    await page.getByLabel("Para", { exact: true }).selectOption("session-1");
    // Something else changes on the computer meanwhile: the text and the cursor stay.
    relay.sendRemote({ type: "agent_status", session_id: "session-1", status: "awaiting_input" });
    await page.waitForTimeout(100);
    assert.equal(await field.inputValue(), "Atualize o README");
    if (shots) await page.screenshot({ path: join(shots, "fila.png"), fullPage: true });
    // Two taps in the same instant.
    await add.evaluate((button) => { button.click(); button.click(); document.querySelector("#queue-form").requestSubmit(); });
    await page.getByText("Fila de pedidos (2)").waitFor();
    const added = relay.received.filter((message) => message.type === "queue_add");
    assert.equal(added.length, 1);
    assert.equal(added[0].text, "Atualize o README");
    assert.equal(added[0].target, "session-1");
    assert.equal(await field.inputValue(), "");

    await page.getByRole("button", { name: "Pausar" }).click();
    await page.getByText("Fila pausada.").waitFor();
    await page.getByRole("button", { name: "Tirar da fila" }).first().click();
    assert.equal(relay.received.some((message) => message.type === "queue_remove"), false);
    if (shots) await page.screenshot({ path: join(shots, "fila-pausada.png"), fullPage: true });
    await page.locator("[data-queue-drop]").click();
    await page.getByText("Fila de pedidos (1)").waitFor();
    assert.deepEqual(relay.queue.tasks.map((task) => task.text), ["Troque o ícone do botão de sair", "Atualize o README"]);
    await page.getByRole("button", { name: "Retomar" }).click();
    await page.getByRole("button", { name: "Pausar" }).waitFor();
    assert.deepEqual(relay.received.filter((message) => message.type === "queue_pause").map((message) => message.paused), [true, false]);

    // The same queue in the wide screen.
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.locator('[data-wide-panel="queue"]').click();
    await page.getByText("Fila de pedidos (1)").waitFor();
    if (shots) await page.screenshot({ path: join(shots, "fila-larga.png") });
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("a request that stopped halfway on a server waits for the person", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["queue", "server"];
  relay.sessions = [{ id: "session-1", title: "Claude", kind: "agent", status: "awaiting_input" }];
  relay.queue = {
    seen: new Set(),
    pause: "interrupted",
    agents: [{ session_id: "session-1", workspace_id: "workspace-1", title: "Claude" }],
    tasks: [
      { id: 1, workspace_id: "workspace-1", text: "Troque a biblioteca de datas", state: "stopped", session_id: "session-1", started_at: 1 },
      { id: 2, workspace_id: "workspace-1", text: "Escreva os testes da tela de login", state: "waiting" },
    ],
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR;
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.getByText("Fila de pedidos (1)").waitFor();
    await page.getByText("Parou no meio em Claude e não sai de novo sozinho.").waitFor();
    if (shots) await page.screenshot({ path: join(shots, "fila-parado.png"), fullPage: true });
    await page.getByRole("button", { name: "Copiar para o campo" }).click();
    assert.equal(await page.getByRole("textbox", { name: "Pedido" }).inputValue(), "Troque a biblioteca de datas");
    assert.equal(relay.received.some((message) => message.type === "queue_add"), false);
    await page.getByRole("button", { name: "Tirar da fila" }).first().click();
    await page.locator('[data-queue-drop="1"]').click();
    await page.getByText("Parou no meio em Claude").waitFor({ state: "detached" });
    assert.deepEqual(relay.queue.tasks.map((task) => task.id), [2]);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("phone comments on the diff and sends it to the agent once", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["queue"];
  relay.sessions = [{ id: "session-1", title: "Claude", kind: "agent", status: "running" }];
  relay.queue = { seen: new Set(), agents: [{ session_id: "session-1", workspace_id: "workspace-1", title: "Claude" }], tasks: [] };
  relay.git = {
    status: { root: "/workspace/orbit", unstaged: [{ path: "src/login.rs", status: "M" }] },
    lines: [
      { kind: "hunk", text: "@@ -10,4 +10,4 @@ fn login" },
      { kind: "context", old_no: 10, new_no: 10, text: "fn login(user: &str) -> Result<Session> {" },
      { kind: "removed", old_no: 11, text: "    let token = read_token()?;" },
      { kind: "added", new_no: 11, text: "    let token = read_token().unwrap_or_else(|_| panic!(\"sem token para {user}: entre de novo pelo navegador\"));" },
      { kind: "context", old_no: 12, new_no: 12, text: "    Session::open(user, token)" },
      { kind: "context", old_no: 13, new_no: 13, text: "}" },
    ],
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR;
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-project-tab="git"]').click();
    await page.locator('[data-git-diff="src/login.rs"]').click();
    await page.getByText("Toque numa linha para comentar.").waitFor();
    assert.equal(await page.locator("[data-review-line]").count(), 5);

    // Away from the start of the line, and it stays there after the comment.
    await page.locator("#diff-scroll").evaluate((el) => { el.scrollLeft = 120; });
    await page.getByRole("button", { name: "Comentar a linha 11" }).last().evaluate((el) => el.closest(".diff-line").querySelector(".diff-txt").click());
    await page.locator("#review-text").fill("Não derrube o app: devolva o erro.");
    // Something else changes on the computer meanwhile: the text stays.
    relay.sendRemote({ type: "agent_status", session_id: "session-1", status: "awaiting_input" });
    await page.waitForTimeout(100);
    assert.equal(await page.locator("#review-text").inputValue(), "Não derrube o app: devolva o erro.");
    if (shots) await page.screenshot({ path: join(shots, "diff-1-comentar.png") });
    await page.getByRole("button", { name: "Guardar" }).click();
    await page.locator(".diff-note").waitFor();
    assert.equal(await page.locator("#diff-scroll").evaluate((el) => el.scrollLeft), 120);

    // A tap outside the sheet keeps the comment.
    await page.getByRole("button", { name: "Comentar a linha 12" }).evaluate((el) => el.click());
    await page.locator("#review-text").fill("abra só depois de validar");
    await page.locator(".approval-overlay").click({ position: { x: 20, y: 20 } });
    await page.getByText("2 comentários").waitFor();
    if (shots) await page.screenshot({ path: join(shots, "diff-2-comentarios.png") });

    await page.getByRole("button", { name: "Ver e enviar" }).click();
    await page.getByRole("dialog").getByText("src/login.rs:11").waitFor();
    if (shots) {
      // The sheet slides in.
      await page.waitForTimeout(400);
      await page.screenshot({ path: join(shots, "diff-3-enviar.png") });
    }
    // The second tap of a double one on the bar does not send what was not read yet.
    await page.getByRole("button", { name: "Voltar", exact: true }).last().click();
    await page.getByRole("button", { name: "Ver e enviar" }).click();
    await page.locator("[data-review-send]").evaluate((button) => button.click());
    await page.waitForTimeout(700);
    assert.equal(relay.received.some((message) => message.type === "queue_add"), false);
    await page.locator("[data-review-send]").evaluate((button) => { button.click(); button.click(); });
    await relay.waitForMessage("queue_add");
    await page.waitForTimeout(100);
    const added = relay.received.filter((message) => message.type === "queue_add");
    assert.equal(added.length, 1);
    assert.match(added[0].text, /Os caminhos partem de \/workspace\/orbit\.\n\n1\. src\/login\.rs:11\n> let token[^\n]*\nNão derrube o app: devolva o erro\.\n\n2\. src\/login\.rs:12\n> Session::open\(user, token\)\nabra só depois de validar$/);
    assert.equal(await page.locator(".diff-note, .review-bar").count(), 0);

    // Wide screen: the same comments, without losing the place.
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.locator('[data-wide-panel="git"]').click();
    await page.locator('[data-git-diff="src/login.rs"], [data-review-line]').first().waitFor();
    if (await page.locator('[data-git-diff="src/login.rs"]').count()) await page.locator('[data-git-diff="src/login.rs"]').click();
    await page.getByRole("button", { name: "Comentar a linha 13" }).click();
    await page.locator("#review-text").fill("ok");
    await page.getByRole("button", { name: "Guardar" }).click();
    await page.getByText("1 comentário").waitFor();
    if (shots) await page.screenshot({ path: join(shots, "diff-4-larga.png") });
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("phone shows the tests of each worktree and asks for a fix once", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["queue", "worktrees"];
  relay.sessions = [{ id: "session-1", title: "Claude", kind: "agent", status: "running" }];
  relay.queue = { seen: new Set(), agents: [{ session_id: "session-1", workspace_id: "workspace-2", title: "Claude", hold: "working" }], tasks: [] };
  const pr = (number, title, more) => ({ number, title, url: `https://github.com/loja/site/pull/${number}`, state: "open", head: "abc", passed: 6, running: 0, failed: 0, ...more });
  relay.git = {
    status: { root: "/workspace/orbit" },
    worktrees: [
      { path: "/w/busca", branch: "feat/busca", ahead: 4, dirty: 0, pr: pr(41, "Busca por nome do produto") },
      { path: "/w/frete", branch: "feat/frete", ahead: 1, dirty: 3, pr: pr(43, "Calcula o frete pelo CEP", { passed: 2, running: 4, draft: true }) },
      { path: "/w/cupom", branch: "feat/cupom", ahead: 2, dirty: 1, pr: pr(42, "Cupom de desconto no carrinho", { passed: 4, failed: 2, failed_names: ["lint", "Testes no Windows"] }), agent: { session_id: "session-1", workspace_id: "workspace-2", title: "Claude" } },
      { path: "/w/ideia", branch: "ideia", ahead: 0, dirty: 2 },
    ],
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR;
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-project-tab="git"]').click();
    assert.equal(relay.received.some((message) => message.type === "list_worktrees"), false);
    await page.locator('[data-git-subtab="worktrees"]').click();
    await page.getByText("2 testes falharam").waitFor();
    assert.deepEqual(await page.locator(".work-item strong").allTextContents(), ["feat/cupom", "feat/frete", "feat/busca", "ideia"]);
    if (shots) await page.screenshot({ path: join(shots, "worktrees-1.png"), fullPage: true });

    await page.getByRole("button", { name: "Pedir correção" }).click();
    await page.getByRole("dialog").getByText("gh pr checks 42").waitFor();
    await page.getByText("Para Claude").waitFor();
    if (shots) {
      await page.waitForTimeout(400);
      await page.screenshot({ path: join(shots, "worktrees-2-pedir.png") });
    }
    await page.waitForTimeout(700);
    await page.locator("[data-work-send]").evaluate((button) => { button.click(); button.click(); });
    await relay.waitForMessage("queue_add");
    await page.getByText("Correção pedida ao agente.").waitFor();
    const added = relay.received.filter((message) => message.type === "queue_add");
    assert.equal(added.length, 1);
    assert.deepEqual([added[0].workspace_id, added[0].target], ["workspace-2", "session-1"]);
    assert.match(added[0].text, /^Os testes do PR #42 falharam: "lint", "Testes no Windows"\./);

    // Reading them again after a refresh: the tests are running now.
    relay.git.worktrees[2].pr = pr(42, "Cupom de desconto no carrinho", { head: "def", passed: 0, running: 6 });
    await page.locator('[data-action="git-refresh"]').click();
    await page.getByText("Testes rodando (0 de 6)").waitFor();
    assert.equal(await page.getByText("Correção pedida ao agente.").count(), 0);

    await page.setViewportSize({ width: 1280, height: 800 });
    await page.locator('[data-wide-panel="git"]').click();
    await page.locator(".ds-panel-scroll .work-item").first().waitFor();
    if (shots) await page.screenshot({ path: join(shots, "worktrees-3-larga.png") });
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("phone edits a skill without writing over the computer and deletes it once", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["library"];
  relay.library = {
    items: [
      { id: "s1", kind: "skill", scope: "project", agents: ["claude"], name: "revisar-pr", description: "Revisa um PR", path: ".claude/skills/revisar-pr", files: ["guia.md"], opens: true, deletes: true },
      { id: "s2", kind: "skill", scope: "user", agents: ["codex"], name: "traduzir", path: "~/.agents/skills/traduzir", opens: true, deletes: true },
    ],
    places: [{ id: "p1", kind: "skill", scope: "project", agents: ["claude"], path: ".claude/skills" }],
    text: "\num\n",
    revision: 1,
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-project-tab="library"]').click();
    await page.getByText("traduzir").waitFor();

    // Every letter filters the list, and the field stays the same one under the keyboard.
    const search = await page.locator("#library-search").elementHandle();
    await search.type("codex");
    assert.deepEqual(await page.locator(".lib-row strong").allTextContents(), ["traduzir"]);
    assert.equal(await search.evaluate((field) => field.isConnected && field === document.activeElement), true);
    await search.fill("");

    const cdp = await context.newCDPSession(page);
    const area = page.locator("#library-text");
    const save = page.locator("#library-edit-form [type=submit]");
    await page.getByText("revisar-pr").click();
    await page.locator('[data-lib="edit"]').click();
    assert.equal(await area.inputValue(), "\num\n");
    await area.click();
    await page.keyboard.press("Control+End");
    await cdp.send("Input.imeSetComposition", { text: "doi", selectionStart: 3, selectionEnd: 3 });
    const typing = await area.elementHandle();
    relay.sendRemote({ type: "library", workspace_id: "workspace-1", items: relay.library.items, places: relay.library.places });
    await page.waitForTimeout(300);
    assert.equal(await typing.evaluate((field) => field.isConnected), true, "a word being typed is not interrupted");
    await cdp.send("Input.insertText", { text: "dois" });
    await save.click();
    await page.getByText("Alterações salvas").waitFor();
    assert.equal(relay.library.text, "\num\ndois");

    await page.locator('[data-lib="edit"]').click();
    relay.library.revision += 1;
    relay.library.text = "do computador";
    await area.fill("do celular");
    await save.click();
    await page.getByText("O arquivo mudou no computador").waitFor();
    assert.equal(relay.library.text, "do computador");
    assert.equal(await area.inputValue(), "do celular");
    await page.locator('[data-lib="reload"]').click();
    await page.getByText("do computador", { exact: true }).waitFor();

    await page.locator('[data-lib="delete"]').click();
    await page.getByText("A pasta inteira vai para a lixeira").waitFor();
    assert.equal(relay.received.some((message) => message.type === "delete_library_item"), false);
    await page.waitForTimeout(700);
    await page.locator('[data-lib="delete-now"]').evaluate((button) => { button.click(); button.click(); });
    await page.getByText("revisar-pr foi para a lixeira").waitFor();
    assert.equal(relay.received.filter((message) => message.type === "delete_library_item").length, 1);
    assert.deepEqual(await page.locator(".lib-row strong").allTextContents(), ["traduzir"]);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("phone finds a past conversation by its text and continues it once", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["conversations"];
  const updated = Math.floor(Date.now() / 1000) - 7200;
  relay.conversations = [
    { id: "c1", agent: "claude", title: "Arrume o checkout", last_prompt: "Rode os testes", text: "o fuso do Pix estava errado", path: "/workspace/orbit", branch: "main", updated },
    { id: "c2", agent: "codex", title: "Suba o deploy", text: "", path: "/workspace/orbit", updated, refuse: "agent" },
    { id: "c3", agent: "claude", title: "Troque a cor", text: "", path: "/workspace/site", updated },
  ];
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator("[data-past]").click();
    const titles = () => page.locator(".conv-row strong").allTextContents();
    await page.getByText("Suba o deploy").waitFor();
    assert.deepEqual(await titles(), ["Arrume o checkout", "Suba o deploy"]);
    await page.locator('[data-conv="everywhere"]').click();
    await page.getByText("Troque a cor").waitFor();
    await page.locator('[data-conv="project"]').click();

    // The field stays the same one under the keyboard, and one pause asks the computer once.
    const search = await page.locator("#conversation-search").elementHandle();
    await search.type("fuso");
    await page.getByText("o fuso do Pix estava errado").waitFor();
    assert.deepEqual(await titles(), ["Arrume o checkout"]);
    assert.equal(await search.evaluate((field) => field.isConnected && field === document.activeElement), true);
    assert.deepEqual(relay.received.filter(({ query }) => query).map(({ query }) => query), ["fuso"]);

    await search.fill("deploy");
    await page.locator(".conv-row", { hasText: "Suba o deploy" }).click();
    await page.waitForTimeout(700);
    await page.locator('[data-conv="resume"]').click();
    await page.getByText("não está instalado").waitFor();
    await page.locator('[data-conv="back"]').click();
    assert.equal(await page.locator("#conversation-search").inputValue(), "deploy");
    await page.locator("#conversation-search").fill("");

    await page.locator(".conv-row", { hasText: "Arrume o checkout" }).click();
    await page.getByText("Rode os testes").waitFor();
    assert.equal(relay.received.filter(({ type, id }) => type === "resume_conversation" && id === "c1").length, 0);
    await page.waitForTimeout(700);
    await page.locator('[data-conv="resume"]').evaluate((button) => { button.click(); button.click(); });
    await page.locator('#terminal-output[data-session="session-4"]').waitFor();
    assert.deepEqual(
      relay.received.filter(({ type, id }) => type === "resume_conversation" && id === "c1"),
      [{ type: "resume_conversation", workspace_id: "workspace-1", id: "c1" }],
    );
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("phone opens an agent with a model in its own worktree", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["agent_options"];
  relay.agentOptions = {
    agents: [{ agent: "claude", models: ["sonnet", "opus"], default_model: "sonnet" }, { agent: "codex", models: ["gpt-5"] }],
    worktree: true,
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await pairPhone(page, baseUrl);
    await page.locator('.tab-item[data-screen="new-agent"]').click();
    await page.locator("#agent-model").waitFor();
    assert.deepEqual(await page.locator("#agent-provider option").allTextContents(), ["Claude", "Codex"]);
    await page.locator("#agent-prompt").fill("Arrume o frete");
    await page.locator("#agent-model").selectOption("opus");
    // The other agent has its own models; coming back finds the choice and the text.
    await page.locator("#agent-provider").selectOption("codex");
    assert.deepEqual(await page.locator("#agent-model option").allTextContents(), ["Padrão do agente", "gpt-5"]);
    await page.locator("#agent-provider").selectOption("claude");
    assert.equal(await page.locator("#agent-model").inputValue(), "opus");
    await page.locator('[data-agent-isolate="1"]').click();
    assert.equal(await page.locator("#agent-prompt").inputValue(), "Arrume o frete");
    await page.locator('#agent-form [type="submit"]').click();
    assert.deepEqual(await relay.waitForMessage("start_agent"), {
      type: "start_agent", workspace_id: "workspace-1", prompt: "Arrume o frete", provider: "claude", model: "opus", isolate: true,
    });
    await page.getByText("Criando a worktree…").waitFor();
    relay.sendRemote({ type: "error", code: "worktree_failed", message: "sem commits" });
    await page.getByText("o agente não abriu: sem commits").waitFor();
    assert.equal(await page.locator("#agent-prompt").inputValue(), "Arrume o frete");
    assert.equal(relay.received.filter(({ type }) => type === "list_agent_options").length, 1);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("a computer without the library shows no skills tab", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const page = await (await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 } })).newPage();
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-project-tab="notes"]').waitFor();
    assert.equal(await page.locator('[data-project-tab="library"]').count(), 0);
    assert.equal(await page.locator("[data-past]").count(), 0);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("without a connection the screens say so and go live again when it is back", { timeout: 60000 }, async () => {
  const shots = process.env.ORBIT_SHOTS_DIR;
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    const page = await context.newPage();
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').waitFor();
    const strip = page.locator(".offline-strip");
    assert.equal(await strip.count(), 0);

    await context.setOffline(true);
    relay.peer.close();
    await strip.getByText(/^Sem conexão com /).waitFor();
    await strip.getByText(/^A tela mostra o que havia às /).waitFor();
    assert.equal(await strip.locator("button").count(), 1);
    // The last data stays, and the terminal says it too.
    await page.locator('[data-project="workspace-1"]').click();
    await strip.waitFor();
    if (shots) await page.screenshot({ path: join(shots, "sem-conexao.png") });
    await page.locator('[data-session="session-1"]').click();
    await page.locator(".term .offline-strip").waitFor();
    if (shots) await page.screenshot({ path: join(shots, "sem-conexao-terminal.png") });

    await context.setOffline(false);
    await strip.waitFor({ state: "detached" });
    assert.ok(relay.received.filter((message) => message.type === "hello").length >= 2);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("new output waits while the person selects text in the terminal", { timeout: 60000 }, async () => {
  const shots = process.env.ORBIT_SHOTS_DIR;
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, permissions: ["clipboard-read", "clipboard-write"] });
    const page = await context.newPage();
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-session="session-1"]').click();
    const output = page.locator("#terminal-output");
    await output.waitFor();
    let seq = 0;
    const print = (data) => relay.sendRemote({ type: "terminal_output", session_id: "session-1", seq: ++seq, data });
    const lines = Array.from({ length: 120 }, (_, i) => `linha ${i + 1} fim`);
    print(lines.join("\r\n") + "\r\n");
    await output.getByText("linha 120 fim").waitFor();
    assert.equal(await page.locator('[data-key="PgUp"]').isVisible(), false);

    // Quase tudo, muito mais do que cabe na tela.
    const select = () => page.evaluate(() => {
      const node = document.querySelector("#terminal-output .block-out, #terminal-output pre").firstChild;
      const range = document.createRange();
      range.setStart(node, node.data.indexOf("linha 5 "));
      range.setEnd(node, node.data.indexOf("linha 110 ") + "linha 110 fim".length);
      window.getSelection().removeAllRanges();
      window.getSelection().addRange(range);
    });
    await select();
    const bar = page.locator("#pick-bar");
    await bar.waitFor();
    print("chegou depois\r\n");
    relay.sendRemote({ type: "agent_status", session_id: "session-1", status: "running" });
    await page.waitForTimeout(600);
    assert.doesNotMatch(await output.textContent(), /chegou depois/);
    assert.match(await page.evaluate(() => String(window.getSelection())), /^linha 5 fim[\s\S]*linha 110 fim$/);
    if (shots) await page.screenshot({ path: join(shots, "selecao-no-terminal.png") });
    await bar.getByRole("button", { name: "Copiar" }).click();
    await output.getByText("chegou depois").waitFor();
    const copied = await page.evaluate(() => navigator.clipboard.readText());
    assert.deepEqual(copied.split("\n"), lines.slice(4, 110));
    assert.equal(await bar.isVisible(), false);

    // Um toque fora desiste da seleção e faz o que o botão diz.
    await select();
    await bar.waitFor();
    await page.locator('[data-action="menu"]').click();
    await page.getByRole("menuitem", { name: "Copiar saída visível" }).waitFor();
    await page.keyboard.press("Escape");

    // Agente em tela cheia: ele rola a própria conversa com PgUp e PgDn.
    print("\u001b[?1049h\u001b[Hagente em tela cheia");
    await page.locator('[data-key="PgUp"]').waitFor({ state: "attached" });
    await page.waitForFunction(() => !document.querySelector('[data-key="PgUp"]').hidden);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("the phone fits the terminal to its screen and gives the size back", { timeout: 60000 }, async () => {
  const shots = process.env.ORBIT_SHOTS_DIR;
  const relay = new MockRelay();
  relay.capabilities = ["resize", "release_size"];
  relay.sessions = [
    { id: "session-1", title: "Claude Code", kind: "agent", status: "awaiting_input" },
    { id: "session-2", title: "Shell 2", kind: "shell", status: "idle" },
  ];
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    const sent = (from) => relay.received.slice(from).filter((m) => ["resize", "subscribe", "release_size", "input"].includes(m.type)).map((m) => m.type);
    const settle = () => page.waitForTimeout(500);

    // O tamanho vai antes, para a tela já chegar na largura do celular.
    let mark = relay.received.length;
    await page.locator('[data-session="session-1"]').click();
    await relay.waitForMessage("subscribe", (m) => m.session_id === "session-1");
    assert.deepEqual(sent(mark), ["resize", "subscribe"]);
    const size = relay.received.find((m) => m.type === "resize");
    assert.equal(size.session_id, "session-1");
    assert.ok(size.cols >= 35 && size.cols <= 60, `${size.cols} colunas`);
    assert.ok(size.rows >= 20 && size.rows <= 60, `${size.rows} linhas`);

    let seq = 0;
    const print = (data) => relay.sendRemote({ type: "terminal_output", session_id: "session-1", seq: ++seq, data });
    const report = ({ cols, rows }) => `\u001b[8;${rows};${cols}t`;
    const ruler = "0123456789".repeat(10).slice(0, size.cols);
    const screen = [
      ruler, "", "> Corrige o teste que falha no parser", "", "● Read(parser.rs)", "● Bash(cargo test)", "  1 falha: trailing_space", "",
      "● O teste esperava a linha sem espaço", "  no fim. Ajustei o parser.rs para", "  aparar o texto antes de comparar.", "",
      "Bash: git push origin fix/parser", "Do you want to proceed?", "❯ 1. Yes", "  2. Yes, and don't ask again", "  3. No",
    ];
    print(report(size) + screen.join("\r\n"));
    const output = page.locator("#terminal-output");
    await output.getByText("Do you want to proceed?").waitFor();
    // Uma linha com todas as colunas cabe numa linha só, e nada passa da tela.
    const layout = await page.evaluate((text) => {
      const node = document.querySelector("#terminal-output .block-out, #terminal-output .block-cmd, #terminal-output pre").firstChild;
      const range = document.createRange();
      range.setStart(node, node.data.indexOf(text));
      range.setEnd(node, node.data.indexOf(text) + text.length);
      return { lines: range.getClientRects().length, wide: document.documentElement.scrollWidth, view: window.innerWidth };
    }, ruler);
    assert.equal(layout.lines, 1);
    assert.ok(layout.wide <= layout.view);

    // As teclas que respondem a um agente aparecem todas, sem rolar.
    for (const key of ["Esc", "Tab", "←", "↑", "↓", "→", "Enter"]) {
      const box = await page.locator(`[data-key="${key}"]`).boundingBox();
      assert.ok(box.x >= 0 && box.x + box.width <= 390, key);
      assert.ok(box.width >= 40 && box.height >= 40, key);
    }
    if (shots) await page.screenshot({ path: join(shots, "pr1-terminal-ajustado-390x844.png") });

    // O teclado do celular tira linhas por um momento: nada muda.
    mark = relay.received.length;
    await page.setViewportSize({ width: 390, height: 500 });
    await settle();
    await page.setViewportSize({ width: 390, height: 844 });
    await settle();
    assert.deepEqual(sent(mark), []);

    // Alguém usou a aba no computador; ela volta ao tamanho do celular quando ele é usado.
    print(report({ cols: 115, rows: 36 }));
    await settle();
    assert.deepEqual(sent(mark), []);
    await page.locator('[data-key="Enter"]').click();
    await relay.waitForMessage("input", (m) => m.data === "\r");
    assert.deepEqual(sent(mark), ["resize", "subscribe", "input"]);
    // O que ainda vinha da tela antiga não se mistura com a nova.
    print("sobra da tela antiga");
    seq = 0;
    print(`${report(size)}tela nova`);
    await output.getByText("tela nova").waitFor();
    assert.doesNotMatch(await output.textContent(), /sobra|proceed/);

    // De lado: outra largura.
    mark = relay.received.length;
    await page.setViewportSize({ width: 844, height: 390 });
    await settle();
    assert.deepEqual(sent(mark), ["resize", "subscribe"]);
    assert.ok(relay.received.findLast((m) => m.type === "resize").cols > size.cols * 1.8);
    await page.setViewportSize({ width: 390, height: 844 });
    await settle();

    // Sair do terminal devolve o tamanho, uma vez só.
    mark = relay.received.length;
    await page.locator(".term-head [data-screen]").click();
    await relay.waitForMessage("release_size", (m) => m.session_id === "session-1");
    await page.locator('[data-session="session-2"]').click();
    await settle();
    assert.deepEqual(sent(mark), ["release_size", "resize", "subscribe"]);

    // Guardar o celular também; quando ele volta, a tela dele também volta.
    mark = relay.received.length;
    const visibility = (value) => page.evaluate((to) => {
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => to });
      document.dispatchEvent(new Event("visibilitychange"));
    }, value);
    await visibility("hidden");
    await visibility("visible");
    await settle();
    assert.deepEqual(sent(mark), ["release_size", "resize", "subscribe"]);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("an agent tab opens as a conversation, answers a permission in place and keeps the terminal", { timeout: 60000 }, async () => {
  const shots = process.env.ORBIT_SHOTS_DIR;
  const relay = new MockRelay();
  relay.capabilities = ["resize", "release_size", "chat", "uploads"];
  relay.sessions = [
    { id: "session-1", title: "Claude Code", kind: "agent", status: "awaiting_input", finished: true },
    { id: "session-2", title: "Codex", kind: "agent", status: "idle" },
    { id: "session-3", title: "Shell", kind: "shell", status: "idle" },
  ];
  const talk = [
    { kind: "user", text: "Corrige o teste que está falhando no parser" },
    { kind: "actions", actions: [{ what: "read", subject: "parser.rs" }, { what: "run", subject: "cargo test", failed: true }] },
    { kind: "agent", text: "O teste esperava a linha sem espaço no fim. Ajustei o **parser.rs** para aparar o texto antes de comparar." },
    { kind: "actions", actions: [{ what: "edit", subject: "parser.rs" }, { what: "run", subject: "cargo test" }] },
    { kind: "agent", text: "Pronto. Todos os testes passam." },
  ];
  relay.chats["session-1"] = { revision: "r1", items: talk };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    const shot = (name) => shots && page.screenshot({ path: join(shots, `${name}-390x844.png`) });
    const count = (type, session) => relay.received.filter((m) => m.type === type && m.session_id === session).length;
    const fits = () => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth);
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-session="session-1"]').click();

    // A conversa vem primeiro, e a aba fica no tamanho do computador.
    const chat = page.locator("#terminal-output.chat");
    await chat.getByText("Pronto. Todos os testes passam.").waitFor();
    assert.deepEqual(await page.locator(".view-tabs button").allTextContents(), ["Conversa", "Terminal"]);
    assert.deepEqual(await page.locator(".chat-did").allInnerTexts(), ["Leu parser.rs · rodou cargo test (falhou)", "Editou parser.rs · rodou cargo test"]);
    assert.equal(count("resize", "session-1"), 0);
    assert.ok(await fits());
    for (const key of ["Esc", "Tab", "←", "↑", "↓", "→", "Enter"]) assert.ok(await page.locator(`[data-key="${key}"]`).isVisible(), key);
    await shot("pr2-conversa");
    await page.locator(".chat-did").first().click();
    assert.deepEqual(await page.locator(".chat-steps li").allTextContents(), ["Leu parser.rs", "Rodou cargo test (falhou)"]);

    // O campo cresce com o texto; o balão aparece na hora e não se repete quando o histórico chega.
    const input = page.locator("#terminal-input");
    const height = async () => (await input.boundingBox()).height;
    const short = await height();
    await input.fill("Agora manda\no branch\npara revisão");
    assert.ok(await height() > short + 20);
    relay.sendRemote({ type: "agent_status", session_id: "session-1", status: "running" });
    await page.locator(".chat-working").waitFor();
    assert.equal(await input.inputValue(), "Agora manda\no branch\npara revisão");
    await page.locator(".send-button").click();
    await relay.waitForMessage("input", (m) => m.session_id === "session-1" && m.data === "\r");
    await page.locator(".chat-me.pending").waitFor();
    assert.equal(await input.inputValue(), "");
    assert.equal(await height(), short);
    relay.chats["session-1"] = { revision: "r2", items: [...talk, { kind: "user", text: "Agora manda\no branch\npara revisão" }] };
    relay.sendRemote({ type: "terminal_output", session_id: "session-1", seq: 1, data: "\u001b[8;36;115tsaída do terminal" });
    await page.locator(".chat-me.pending").waitFor({ state: "detached" });
    assert.equal(await page.locator(".chat-me").count(), 2);
    // O que não mudou não vem de novo.
    assert.equal(relay.received.findLast((m) => m.type === "read_chat").revision, "r1");

    // O pedido desta aba aparece na conversa, sem folha por cima, só com o que dá para responder.
    const ask = (id, session, summary) => relay.sendRemote({
      type: "approval_request", id, session_id: session, summary,
      ask: { kind: "tool", tab: "Claude Code", wants: "quer rodar um comando", subject: summary, detail: summary },
    });
    ask("a1", "session-1", "git push origin fix/parser");
    relay.sendRemote({ type: "agent_status", session_id: "session-1", status: "awaiting_approval" });
    const card = page.locator("#chat-ask");
    await card.getByText("git push origin fix/parser").waitFor();
    assert.equal(await page.locator("#approvals").count(), 0);
    assert.deepEqual((await card.locator("button").allInnerTexts()).map((text) => text.trim()), ["Negar", "Permitir"]);
    assert.ok(await fits());
    await page.waitForTimeout(700);
    await shot("pr2-permissao");
    await card.locator("[data-approve]").click();
    assert.deepEqual(await relay.waitForMessage("approval_decision"), { type: "approval_decision", id: "a1", approve: true });
    await card.waitFor({ state: "detached" });
    // Agente que pede só no terminal: o caminho até ele.
    relay.sendRemote({ type: "agent_status", session_id: "session-1", status: "awaiting_approval" });
    await page.getByText("O agente pede uma permissão no terminal.").waitFor();
    // O de outra aba continua na folha.
    ask("a2", "session-2", "npm install");
    await page.locator("#approvals").getByText("npm install").waitFor();
    relay.sendRemote({ type: "approval_resolved", id: "a2" });
    await page.locator("#approvals").waitFor({ state: "detached" });

    // Terminal: do tamanho da tela. De volta à conversa, o tamanho é devolvido.
    await page.locator('.view-tabs [data-chat-view="terminal"]').click();
    await relay.waitForMessage("resize", (m) => m.session_id === "session-1");
    assert.equal(await page.locator("#terminal-output.chat").count(), 0);
    await page.waitForTimeout(100);
    relay.sendRemote({ type: "terminal_output", session_id: "session-1", seq: 1, data: "\u001b[8;40;44tsaída do terminal" });
    await page.locator("#terminal-output").getByText("saída do terminal").waitFor();
    await shot("pr2-terminal");
    assert.equal(count("release_size", "session-1"), 0);
    await page.locator('.view-tabs [data-chat-view="chat"]').click();
    await relay.waitForMessage("release_size", (m) => m.session_id === "session-1");
    await chat.getByText("Pronto. Todos os testes passam.").waitFor();

    // Sem conversa conhecida: o terminal, sem escolha a fazer, até haver uma.
    await page.locator(".term-head [data-screen]").click();
    await page.locator('[data-session="session-2"]').click();
    await relay.waitForMessage("resize", (m) => m.session_id === "session-2");
    assert.equal(await page.locator(".view-tabs, #terminal-output.chat").count(), 0);
    relay.chats["session-2"] = { revision: "c1", items: [{ kind: "user", text: "Primeiro pedido" }] };
    relay.sendRemote({ type: "agent_status", session_id: "session-2", status: "running" });
    await chat.getByText("Primeiro pedido").waitFor();

    // Um shell não tem conversa.
    await page.locator(".term-head [data-screen]").click();
    await page.locator('[data-session="session-3"]').click();
    await relay.waitForMessage("resize", (m) => m.session_id === "session-3");
    assert.equal(count("read_chat", "session-3"), 0);
    assert.equal(await page.locator("input#terminal-input").count(), 1);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("agent chat renders ordered lists, scrollable tables, safe links, and clears pending after /clear", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["resize", "release_size", "chat", "uploads"];
  relay.sessions = [
    { id: "session-1", title: "Claude Code", kind: "agent", status: "awaiting_input", finished: true },
  ];
  const richReply = [
    "Resumo das mudanças:",
    "1. Ajustei [chat.js](https://github.com/cpracideli/orbit/pull/283) e https://example.com/docs.",
    "2. Link bloqueado: [nao-abre](javascript:alert(1))",
    "",
    "| Arquivo | Descricao detalhada da mudanca | Testes | Status |",
    "| --- | --- | :---: | ---: |",
    "| `crates/orbit-relay/web/ui.js` | Renderizacao segura de listas numeradas, links e tabelas | 155 | **OK** |",
    "| `crates/orbit-relay/web/chat.js` | Descarta pendentes anteriores apos `/clear` | 6 | **OK** |",
  ].join("\n");
  relay.chats["session-1"] = {
    revision: "r1",
    items: [
      { kind: "user", text: "Resuma as mudanças em tabela" },
      { kind: "agent", text: richReply },
    ],
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    const fits = () => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth);

    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-session="session-1"]').click();

    const chat = page.locator("#terminal-output.chat");
    await chat.locator("ol.note-list").waitFor();
    assert.equal(await chat.locator("ol.note-list li").count(), 2);
    const links = chat.locator("a.note-link");
    assert.equal(await links.count(), 2);
    assert.equal(await links.nth(0).getAttribute("href"), "https://github.com/cpracideli/orbit/pull/283");
    assert.match(await links.nth(0).getAttribute("rel"), /noopener/);
    assert.equal(await chat.locator('a[href^="javascript:"]').count(), 0);
    assert.equal(await chat.locator(".note-table-wrap table.note-table tbody tr").count(), 2);
    assert.ok(await fits(), "390x844 must not overflow horizontally");

    // Em 320x568 a tabela larga rola no próprio container sem estourar a tela.
    await page.setViewportSize({ width: 320, height: 568 });
    assert.ok(await fits(), "320x568 must not overflow horizontally");
    const tableScrolls = await chat.locator(".note-table-wrap").evaluate((el) => el.scrollWidth > el.clientWidth);
    assert.ok(tableScrolls, "wide table should scroll inside .note-table-wrap at 320px");

    // Depois de `/clear` seguido de outra mensagem, nenhum balão fica pendente.
    const input = page.locator("#terminal-input");
    await input.fill("/clear");
    await page.locator(".send-button").click();
    await relay.waitForMessage("input", (m) => m.session_id === "session-1" && m.data === "\r");
    await page.locator(".chat-me.pending").waitFor();

    await input.fill("Nova conversa limpa");
    await page.locator(".send-button").click();
    await relay.waitForMessage("input", (m) => m.session_id === "session-1" && m.data === "Nova conversa limpa");
    await page.waitForFunction(() => document.querySelectorAll(".chat-me.pending").length === 2);

    relay.chats["session-1"] = { revision: "r2", items: [{ kind: "user", text: "Nova conversa limpa" }] };
    relay.sendRemote({ type: "terminal_output", session_id: "session-1", seq: 1, data: "\r\n" });
    await page.waitForFunction(() => document.querySelectorAll(".chat-me.pending").length === 0);
    assert.equal(await page.locator(".chat-me").count(), 1);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("an older computer, without resize, keeps its size", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["queue"];
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    const page = await context.newPage();
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.locator('[data-session="session-1"]').click();
    await relay.waitForMessage("subscribe", (m) => m.session_id === "session-1");
    await page.locator('[data-key="Enter"]').click();
    await page.locator(".term-head [data-screen]").click();
    await page.waitForTimeout(400);
    assert.ok(!relay.received.some((m) => ["resize", "release_size", "read_chat"].includes(m.type)));
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("a computer without the queue shows no queue", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["uploads"];
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 390, height: 844 } });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    await pairPhone(page, baseUrl);
    await page.locator('[data-project="workspace-1"]').click();
    await page.getByText("Abertos (1)").waitFor();
    assert.equal(await page.locator("#queue-form").count(), 0);
    assert.equal(relay.received.some((message) => message.type.includes("queue")), false);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("phone lists Orchestrator runs and draws the subtask graph", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const minutesAgo = (minutes) => new Date(Date.now() - minutes * 60_000).toISOString();
  relay.orchestratorRuns = [
    {
      id: "run-1",
      task: "Refatorar o parser de tarefas do projeto",
      provider: "claude",
      started_at: minutesAgo(3),
      finished_at: null,
      stopped: false,
      status: "failed",
      subtasks: [
        { id: "a", title: "Mapear o parser atual", tier: "light", state: "done", depends_on: [] },
        { id: "b", title: "Reescrever a tokenização", tier: "heavy", state: "done", depends_on: ["a"] },
        { id: "c", title: "Adicionar testes de regressão", tier: "standard", state: "running", depends_on: ["a"] },
        { id: "d", title: "Revisar e integrar", tier: "standard", state: "pending", depends_on: ["b", "c"] },
      ],
    },
    {
      id: "run-2",
      task: "Atualizar dependências",
      provider: "codex",
      started_at: minutesAgo(130),
      finished_at: minutesAgo(120),
      stopped: false,
      status: "ok",
      subtasks: [
        { id: "x", title: "Atualizar Cargo.lock", tier: "light", state: "done", depends_on: [] },
        { id: "y", title: "Rodar testes", tier: "standard", state: "done", depends_on: ["x"] },
      ],
    },
  ];
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR ?? "/home/node/orbit-night/shots";
  try {
    const context = await browser.newContext({
      locale: "pt-BR",
      viewport: { width: 390, height: 844 },
      deviceScaleFactor: 2,
      isMobile: true,
      hasTouch: true,
      colorScheme: "dark",
    });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    await page.goto(baseUrl);
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });

    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Conectar", exact: true }).click();
    await page.getByRole("heading", { name: "Orbit", exact: true }).waitFor();

    const request = await relay.waitForMessage("list_orchestrator_runs");
    assert.equal(request.limit, 20);
    const firstApp = relay.received.findIndex((message) => message.type === "list_orchestrator_runs");
    assert.ok(firstApp > relay.received.findIndex((message) => message.type === "hello"));

    const section = page.locator("#orchestrator-section");
    await section.getByText("Orquestrador", { exact: true }).waitFor();
    const row = page.locator('[data-run="run-1"]');
    await row.waitFor();
    assert.match(await row.textContent(), /claude · 2 de 4/);
    assert.match(await row.textContent(), /3 min/);
    assert.ok(await row.locator(".dot.accent.pulse").count());
    assert.match(await page.locator('[data-run="run-2"]').textContent(), /codex · 2 de 2/);
    assert.ok(await page.locator('[data-run="run-2"] .dot.ok').count());
    const box = await row.boundingBox();
    assert.ok(box.height >= 44);
    await page.locator('[data-project="workspace-1"]').waitFor();
    await page.screenshot({ path: join(shots, "f24-mobile-inicio.png") });

    await row.click();
    await page.locator(".graph-screen").waitFor();
    await page.getByText("Refatorar o parser de tarefas do projeto").waitFor();
    assert.match(await page.locator(".graph-head small").textContent(), /claude · 2 de 4 · rodando/);
    assert.equal(await page.locator(".graph-node").count(), 4);
    assert.deepEqual(
      (await page.locator(".graph-edge").evaluateAll((paths) => paths.map((path) => path.dataset.edge))).sort(),
      ["a>b", "a>c", "b>d", "c>d"],
    );
    const nodeBox = async (id) => page.locator(`[data-node="${id}"]`).boundingBox();
    const [a, b, c, d] = [await nodeBox("a"), await nodeBox("b"), await nodeBox("c"), await nodeBox("d")];
    assert.ok(b.x > a.x && Math.abs(b.x - c.x) < 1 && d.x > b.x);
    assert.ok(a.height >= 44);
    assert.ok(await page.locator('[data-node="c"] .dot.accent').count());
    assert.ok(await page.locator('[data-node="a"] .dot.ok').count());
    await page.screenshot({ path: join(shots, "f24-mobile-grafo.png") });

    await page.locator('[data-node="d"]').click();
    const detail = page.locator("#node-detail");
    await detail.waitFor();
    const detailText = await detail.textContent();
    assert.match(detailText, /Revisar e integrar/);
    assert.match(detailText, /Pendente/);
    assert.match(detailText, /Padrão/);
    assert.match(detailText, /Reescrever a tokenização, Adicionar testes de regressão/);
    assert.equal(await page.locator(".graph-edge.active").count(), 2);
    // Right padding is part of the scroll area, so the last column never touches the edge.
    const scrollWidth = await page.locator("#graph-scroll").evaluate((element) => {
      element.scrollLeft = element.scrollWidth;
      return element.scrollWidth;
    });
    assert.equal(scrollWidth, 168 * 2 + 152 + 40);
    await page.screenshot({ path: join(shots, "f24-mobile-detalhe.png") });

    // Polls every 5 s while the graph is visible and stops after leaving it.
    const count = () => relay.received.filter((message) => message.type === "list_orchestrator_runs").length;
    const before = count();
    await new Promise((resolveWait) => setTimeout(resolveWait, 5600));
    assert.ok(count() > before, "expected a refresh while the graph is open");
    await page.locator('[data-action="node-close"]').click();
    assert.equal(await page.locator("#node-detail").count(), 0);
    await page.locator('.graph-head [data-screen="home"]').click();
    await page.locator('.tab-item[data-screen="settings"]').click();
    await new Promise((resolveWait) => setTimeout(resolveWait, 300));
    const idle = count();
    await new Promise((resolveWait) => setTimeout(resolveWait, 5600));
    assert.equal(count(), idle, "polling must stop outside Início/graph");
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("wide screen PWA shows sidebar, tabs and an interactive xterm for a server host", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["server", "resize", "open_shell", "close_session", "create_workspace", "agent_permissions", "access_log"];
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR ?? "/home/node/orbit-night/shots";
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 1440, height: 900 }, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.goto(baseUrl);
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });

    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Conectar", exact: true }).click();
    await page.locator('[data-layout="wide"]').waitFor();
    const hello = await relay.waitForMessage("hello");
    assert.equal(hello.version, 2);
    await page.locator(".ds-badge").waitFor();
    await page.locator('.ds-ws-row [data-wide-ws="workspace-1"]').waitFor();
    // Server capabilities show the close and create-project buttons.
    assert.ok(await page.locator('[data-open-sheet="create-workspace"]').count());

    await page.locator('.ds-sess-row [data-session="session-1"]').click();
    await relay.waitForMessage("subscribe", (message) => message.session_id === "session-1");
    await page.locator("#xterm-host .xterm").waitFor();
    relay.sendRemote({ type: "terminal_output", session_id: "session-1", seq: 1, data: "\u001b[32mserver$\u001b[0m ready\r\n" });
    await page.locator("#xterm-host .xterm-rows").getByText("server$ ready").waitFor();
    const resize = await relay.waitForMessage("resize", (message) => message.session_id === "session-1");
    assert.ok(resize.cols >= 20 && resize.cols <= 500);
    assert.ok(resize.rows >= 5 && resize.rows <= 200);

    await page.locator("#xterm-host .xterm").click();
    await page.keyboard.type("ls");
    const typed = await relay.waitForMessage("input", (message) => message.data === "s");
    assert.equal(typed.session_id, "session-1");
    await page.screenshot({ path: join(shots, "f1c-wide-terminal.png") });

    // Alt+T opens a new shell with the current xterm size.
    await page.keyboard.press("Alt+t");
    const open = await relay.waitForMessage("open_shell");
    assert.equal(open.workspace_id, "workspace-1");
    assert.ok(open.cols >= 20 && open.rows >= 5);
    await relay.waitForMessage("subscribe", (message) => message.session_id === "session-3");
    await page.locator('.ds-tab.active [data-session="session-3"]').waitFor();

    page.once("dialog", (dialog) => dialog.accept());
    await page.locator('.ds-tab [data-close-session="session-3"]').click();
    const close = await relay.waitForMessage("close_session");
    assert.equal(close.session_id, "session-3");
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("wide screen puts picked, dropped and pasted files in the terminal's prompt", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["server", "resize", "uploads"];
  relay.sessions = [{ id: "session-1", title: "Claude", kind: "agent", status: "idle" }];
  relay.holdUploads = true;
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const shots = process.env.ORBIT_SHOTS_DIR;
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 1440, height: 900 }, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.goto(baseUrl);
    await pairPhone(page, baseUrl, "Conectar", '[data-layout="wide"]');
    await page.locator('.ds-sess-row [data-session="session-1"]').click();
    await page.locator("#xterm-host .xterm").waitFor();
    relay.sendRemote({ type: "terminal_output", session_id: "session-1", seq: 1, data: "\u001b[1mClaude Code\u001b[0m\r\n\r\n> " });

    const chooser = page.waitForEvent("filechooser");
    await page.getByRole("button", { name: "Anexar foto ou arquivo" }).click();
    await (await chooser).setFiles([{ name: "log.txt", mimeType: "text/plain", buffer: Buffer.from("erro 42") }]);
    // The strip shows the file while it goes; nothing is typed yet.
    await page.locator("#attach-strip .attach").getByText("log.txt").waitFor();
    await relay.waitForMessage("upload_chunk");
    assert.equal(relay.received.some((message) => message.type === "input_with_files"), false);
    if (shots) await page.screenshot({ path: join(shots, "larga-anexo.png") });
    relay.releaseUploads();
    const picked = await relay.waitForMessage("input_with_files");
    assert.equal(picked.text, "");
    assert.equal(relay.files.get(picked.uploads[0]).bytes.toString(), "erro 42");
    await page.locator("#attach-strip").waitFor({ state: "hidden" });

    for (const kind of ["drop", "paste"]) {
      relay.received = [];
      await page.evaluate((name) => {
        const data = new DataTransfer();
        data.items.add(new File([name], `${name}.txt`, { type: "text/plain" }));
        const options = { bubbles: true, cancelable: true };
        document.querySelector("#xterm-host textarea").dispatchEvent(name === "drop"
          ? new DragEvent("drop", { ...options, dataTransfer: data })
          : new ClipboardEvent("paste", { ...options, clipboardData: data }));
      }, kind);
      const sent = await relay.waitForMessage("input_with_files");
      assert.equal(relay.files.get(sent.uploads[0]).bytes.toString(), kind);
    }
    // The person sends it: no Enter goes with the files.
    assert.equal(relay.received.some((message) => message.type === "input" && message.data.includes("\r")), false);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("wide screen without server capabilities hides v2-only controls", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "pt-BR", viewport: { width: 1440, height: 900 } });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    await page.goto(baseUrl);
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });
    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Conectar", exact: true }).click();
    await page.locator('[data-layout="wide"]').waitFor();
    await page.locator('.ds-ws-row [data-wide-ws="workspace-1"]').waitFor();
    assert.equal(await page.locator(".ds-badge").count(), 0);
    assert.equal(await page.locator("[data-close-session]").count(), 0);
    assert.equal(await page.locator('[data-open-sheet="create-workspace"]').count(), 0);
    // Desktop hosts (v1) still get a new tab through start_terminal.
    await page.locator('.ds-ws-row [data-start-terminal="workspace-1"]').click();
    await relay.waitForMessage("start_terminal");
    assert.equal(relay.received.filter((message) => message.type === "resize").length, 0);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("settings versions section shows desktop, server, and relay versions and update state", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["files", "git"];
  relay.helloMeta = {
    device_name: "MacBook Pro",
    app_version: "0.103.0",
    host_kind: "desktop",
  };
  relay.versionInfo = {
    relay_version: "0.104.0",
    protocol_version: 2,
    latest_version: "0.104.0",
    latest_url: "https://github.com/cpracideli/orbit/releases/tag/v0.104.0",
    relay_update_available: false,
    checked_at: "2026-12-28T03:00:00Z",
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "en-US", viewport: { width: 390, height: 844 } });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.goto(baseUrl);
    await page.evaluate(async ({ savedIdentity, savedServer }) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.objectStore("records").put({ key: `desktop:${savedServer.id}`, value: savedServer });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, {
      savedIdentity: { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId },
      savedServer: {
        id: "server-vps-1",
        name: "prod-vps",
        relayUrl: baseUrl,
        publicKey: b64url(fixed(9)),
        appVersion: "0.102.0",
        hostKind: "server",
      },
    });
    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator(".tab-bar").waitFor();

    // Settings tab shows an indicator dot while updates are available.
    const settingsTab = page.locator('.tab-bar button[data-screen="settings"]');
    await settingsTab.locator(".tab-badge-dot").waitFor();
    await settingsTab.click();
    await page.locator('[data-section="versions"]').waitFor();

    // Paired desktop row shows its version and update hint.
    await page.locator(".setting-row:not([data-version-row])").filter({ hasText: "MacBook Pro" }).getByText(/v0\.103\.0/).waitFor();

    // Desktop and Server show amber update links; Relay shows green up-to-date pill.
    const desktopRow = page.locator('[data-version-row="desktop"]');
    const serverRow = page.locator('[data-version-row="server"]');
    const relayRow = page.locator('[data-version-row="relay"]');
    await desktopRow.getByText("v0.103.0 · MacBook Pro").waitFor();
    const desktopLink = desktopRow.locator("a.ver-pill.update");
    assert.equal(await desktopLink.textContent(), "Update v0.104.0");
    assert.equal(await desktopLink.getAttribute("href"), "https://github.com/cpracideli/orbit/releases/tag/v0.104.0");
    assert.equal(await desktopLink.getAttribute("target"), "_blank");
    assert.equal(await desktopLink.getAttribute("rel"), "noopener noreferrer");

    await serverRow.getByText("v0.102.0 · prod-vps · last known").waitFor();
    assert.equal(await serverRow.locator("a.ver-pill.update").textContent(), "Update v0.104.0");

    await relayRow.getByText("v0.104.0").waitFor();
    assert.equal(await relayRow.locator(".ver-pill.ok").textContent(), "Up to date");

    // Verify zero horizontal overflow on 390px and 375px viewports.
    for (const width of [390, 375]) {
      await page.setViewportSize({ width, height: 844 });
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      assert.ok(overflow <= 0, `expected zero horizontal overflow at ${width}px, got ${overflow}px`);
    }

    // Clicking Check triggers ?refresh=1 and transitions to all up-to-date when latest matches.
    relay.versionInfo = {
      ...relay.versionInfo,
      latest_version: "0.102.0",
    };
    await page.locator('[data-action="check-versions"]').click();
    await desktopRow.locator(".ver-pill.ok").waitFor();
    assert.ok(relay.versionRequests.includes("?refresh=1"));
    assert.equal(await serverRow.locator(".ver-pill.ok").textContent(), "Up to date");
    assert.equal(await relayRow.locator(".ver-pill.ok").textContent(), "Up to date");
    assert.equal(await settingsTab.locator(".tab-badge-dot").count(), 0);

    // A host that does not report a version drops the stored one and shows as unknown.
    relay.sendRemote({ type: "hello", version: 2, device_name: "MacBook Pro", capabilities: ["files", "git"] });
    await desktopRow.getByText("Version not reported · MacBook Pro").waitFor();
    assert.equal(await desktopRow.locator(".ver-pill").textContent(), "Unknown");

    // Without a release to compare with, no version is called up to date.
    relay.versionInfo = { ...relay.versionInfo, latest_version: null, latest_url: null };
    await page.locator('[data-action="check-versions"]').click();
    await relayRow.getByText("Not checked").waitFor();
    assert.equal(await page.locator(".ver-pill.ok").count(), 0);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("flow view defaults on new installs, updates via session_metrics, and stays read-only", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const now = Date.now();
  relay.capabilities = ["flow", "session_metrics", "chat"];
  relay.helloMeta = { device_name: "Office PC", app_version: "0.105.0", host_kind: "desktop" };
  relay.versionInfo = {
    relay_version: "0.105.0",
    protocol_version: 2,
    latest_version: "0.105.0",
    latest_url: "https://github.com/cpracideli/orbit/releases/tag/v0.105.0",
    relay_update_available: false,
    checked_at: "2026-12-28T04:00:00Z",
  };
  relay.flowView = {
    attention: [
      {
        id: "node:run-1:docs",
        kind: "blocked_node",
        title: "Docs step needs review",
        detail: "gh api repos/acme/api-payments/releases",
        run_id: "run-1",
        node_id: "docs",
        since_ms: now - 45_000,
      },
    ],
    runs: [
      {
        id: "run-1",
        task: "Implement idempotent Pix webhook handler",
        provider: "claude",
        status: "running",
        started_at_ms: now - 180_000,
        nodes_done: 1,
        nodes_total: 4,
        cost_micros: 680_000,
        nodes: [
          {
            id: "plan",
            title: "Webhook architecture plan",
            state: "done",
            depends_on: [],
            provider: "claude",
            model: "Opus",
            changes_code: false,
            duration_ms: 62_000,
            summary: "Defined idempotency table and signature check.",
            files_changed: 0,
            additions: 0,
            deletions: 0,
            cost_micros: 310_000,
          },
          {
            id: "code",
            title: "Idempotent handler",
            state: "running",
            depends_on: ["plan"],
            provider: "codex",
            model: "gpt-5.4",
            changes_code: true,
            duration_ms: 160_000,
            summary: "Added event_id claim before crediting.",
            files_changed: 2,
            additions: 84,
            deletions: 12,
            tests_passed: true,
            commit: "a1b2c3d4e5f6",
            cost_micros: 280_000,
          },
          {
            id: "docs",
            title: "Contract and changelog",
            state: "attention",
            depends_on: ["plan"],
            provider: "opencode",
            model: "default",
            changes_code: true,
            duration_ms: 31_000,
            summary: "Waiting for release notes confirmation.",
            files_changed: 1,
            additions: 20,
            deletions: 2,
            cost_micros: 30_000,
          },
          {
            id: "crit",
            title: "Cross-provider diff review",
            state: "pending",
            depends_on: ["code", "docs"],
            provider: "claude",
            model: "Sonnet",
            changes_code: false,
            cost_micros: 60_000,
          },
        ],
      },
    ],
    agents: [
      {
        session_id: "session-1",
        workspace_id: "ws-1",
        title: "Claude Code",
        agent_kind: "claude",
        status: "running",
        finished: false,
        metrics: {
          session_id: "session-1",
          workspace_id: "ws-1",
          agent_kind: "claude",
          context_percent: 58,
          context_tokens: 116_000,
          context_limit: 200_000,
          cache_ttl_secs: 300,
          cache_warm: true,
          cache_expires_at_ms: now + 240_000,
          cached_tokens: 92_000,
          cost_micros: 420_000,
          context_alert: "advisory",
        },
      },
    ],
    queue: [
      { id: 7, workspace_id: "ws-1", text: "Run cargo clippy after webhook merges", state: "waiting", truncated: false },
    ],
  };

  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const seedIdentity = async (page) => {
    await page.goto(baseUrl);
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });
  };
  try {
    // 1. New install: fresh browser defaults directly to Flow when host announces `flow`.
    const context = await browser.newContext({ viewport: { width: 390, height: 844 }, locale: "en-US" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await seedIdentity(page);
    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Connect", exact: true }).click();

    await page.locator("[data-flow-root]").waitFor();
    await page.getByText("Implement idempotent Pix webhook handler").waitFor();
    await page.getByText("In parallel").waitFor();
    await page.getByText("58%").waitFor();
    await page.getByText("$0.42").first().waitFor();

    // Client advertised `session_metrics` in Hello and sent `watch_flow`.
    assert.ok(relay.received.some((m) => m.type === "hello" && m.capabilities?.includes("session_metrics")));
    assert.ok(relay.received.some((m) => m.type === "watch_flow"));

    // Read-only step detail opens on tap without E7 start/approve/diff controls.
    await page.locator('[data-flow-node="code"]').click();
    await page.locator("#flow-node-detail").waitFor();
    await page.getByText("Added event_id claim before crediting.").waitFor();
    await page.getByText("a1b2c3d4e5f6").waitFor();

    // Incremental `session_metrics` updates context and cost in place.
    relay.sendRemote({
      type: "session_metrics",
      sessions: [{
        session_id: "session-1",
        workspace_id: "ws-1",
        agent_kind: "claude",
        context_percent: 65,
        context_tokens: 130_000,
        context_limit: 200_000,
        cache_ttl_secs: 300,
        cache_warm: true,
        cache_expires_at_ms: now + 280_000,
        cost_micros: 510_000,
        context_alert: "advisory",
      }],
      truncated: false,
    });
    await page.getByText("65%").waitFor();
    await page.getByText("$0.51").first().waitFor();

    // Switching to Home sends `unwatch_flow`.
    await page.locator('.tab-bar button[data-screen="home"]').click();
    await page.waitForFunction(() => !document.querySelector("[data-flow-root]"));
    assert.ok(relay.received.some((m) => m.type === "unwatch_flow"));

    // Wide desktop shows 2-column Flow layout via the top segmented bar.
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.locator('[data-wide-panel="flow"]').click();
    await page.locator(".flow-layout.wide").waitFor();
    const wideOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    assert.ok(wideOverflow <= 0, `expected zero horizontal overflow on desktop, got ${wideOverflow}px`);
    assert.deepEqual(errors, []);
    await context.close();

    // 2. Existing install: stays on Home and reaches Flow in 1 click.
    const existingCtx = await browser.newContext({ viewport: { width: 390, height: 844 }, locale: "en-US" });
    const existingPage = await existingCtx.newPage();
    existingPage.setDefaultTimeout(5000);
    const existingErrors = [];
    existingPage.on("pageerror", (error) => existingErrors.push(error.message));
    existingPage.on("console", (msg) => {
      if (msg.type() === "error") existingErrors.push(msg.text());
    });
    await seedIdentity(existingPage);
    await existingPage.evaluate(() => {
      localStorage.removeItem("orbit-remote:home-view");
      localStorage.setItem("orbit-remote:session-view", "projects");
    });
    await existingPage.goto(pairingUrl);
    await existingPage.getByRole("button", { name: "Connect", exact: true }).click();
    await existingPage.locator(".tab-bar").waitFor();
    // Existing install lands on Home, with Flow 1 click away in the bottom nav.
    assert.equal(await existingPage.locator("[data-flow-root]").count(), 0);
    const flowTab = existingPage.locator('.tab-bar button[data-screen="flow"]');
    await flowTab.waitFor();
    await flowTab.click();
    await existingPage.locator("[data-flow-root]").waitFor();
    assert.deepEqual(existingErrors, []);
    await existingCtx.close();

    // 3. Host without `flow` capability keeps the current UI (no Flow tab).
    relay.capabilities = ["chat"];
    const legacyCtx = await browser.newContext({ viewport: { width: 390, height: 844 }, locale: "en-US" });
    const legacyPage = await legacyCtx.newPage();
    legacyPage.setDefaultTimeout(5000);
    await seedIdentity(legacyPage);
    await legacyPage.goto(pairingUrl);
    await legacyPage.getByRole("button", { name: "Connect", exact: true }).click();
    await legacyPage.locator(".tab-bar").waitFor();
    assert.equal(await legacyPage.locator('.tab-bar button[data-screen="flow"]').count(), 0);
    assert.equal(await legacyPage.locator("[data-flow-root]").count(), 0);
    await legacyCtx.close();
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("flow preserves scroll on rerenders, clears stale attention dot off-tab, and unwatches when hidden", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const now = Date.now();
  relay.capabilities = ["flow", "session_metrics", "chat"];
  relay.helloMeta = { device_name: "Office PC", app_version: "0.106.0", host_kind: "desktop" };
  relay.versionInfo = {
    relay_version: "0.106.0",
    protocol_version: 2,
    latest_version: "0.106.0",
    latest_url: "https://github.com/cpracideli/orbit/releases/tag/v0.106.0",
    relay_update_available: false,
    checked_at: "2026-12-28T05:00:00Z",
  };
  relay.sessions = [
    { id: "session-1", title: "Claude Code", kind: "agent", status: "running" },
    { id: "session-2", title: "Codex", kind: "agent", status: "running" },
  ];
  const longSummary = "Added event_id claim before crediting the balance in webhook handler.\n".repeat(20);
  const longSummaryB = "Reviewed contract diff and updated changelog entries.\n".repeat(20);
  relay.flowView = {
    attention: [
      {
        id: "node:run-1:docs",
        kind: "blocked_node",
        title: "Contract and changelog",
        detail: "Waiting for release notes confirmation.",
        run_id: "run-1",
        node_id: "docs",
        since_ms: now - 45_000,
      },
    ],
    runs: [
      {
        id: "run-1",
        task: "Implement idempotent Pix webhook handler with replay protection",
        provider: "claude",
        status: "running",
        started_at_ms: now - 190_000,
        nodes_done: 1,
        nodes_total: 5,
        cost_micros: 680_000,
        nodes: [
          { id: "plan", title: "Architecture plan", state: "done", depends_on: [], provider: "claude", model: "Opus", duration_ms: 62_000, summary: "Done." },
          { id: "code", title: "Idempotent handler with event_id claim", state: "running", depends_on: ["plan"], provider: "codex", model: "gpt-5.4", duration_ms: 160_000, files_changed: 12, additions: 284, deletions: 32, tests_passed: true, summary: longSummary },
          { id: "docs", title: "Contract and changelog", state: "attention", depends_on: ["plan"], provider: "opencode", model: "default", duration_ms: 31_000, summary: longSummaryB },
          { id: "crit", title: "Cross-provider diff review", state: "pending", depends_on: ["code", "docs"], provider: "qwen" },
          { id: "ship", title: "Release checklist", state: "pending", depends_on: ["crit"], provider: "antigravity" },
        ],
      },
      { id: "run-2", task: "Fix flaky reconnect test on Linux ARM", provider: "codex", status: "completed", nodes_done: 3, nodes_total: 3, cost_micros: 240_000, nodes: [] },
      { id: "run-3", task: "Refactor billing reconciliation job", provider: "claude", status: "review", nodes_done: 0, nodes_total: 4, cost_micros: 0, nodes: [] },
      { id: "run-4", task: "Upgrade workspace dependencies", provider: "opencode", status: "failed", nodes_done: 0, nodes_total: 0, cost_micros: 4000, nodes: [] },
    ],
    agents: [
      {
        session_id: "session-1",
        workspace_id: "workspace-1",
        title: "Claude Code",
        agent_kind: "claude",
        status: "running",
        finished: false,
        metrics: { session_id: "session-1", workspace_id: "workspace-1", context_percent: 58, context_tokens: 116_000, context_limit: 200_000, cache_ttl_secs: 300, cache_expires_at_ms: now + 240_000, cost_micros: 420_000, context_alert: "advisory" },
      },
      {
        session_id: "session-2",
        workspace_id: "workspace-1",
        title: "Codex",
        agent_kind: "codex",
        status: "running",
        finished: false,
        metrics: { session_id: "session-2", workspace_id: "workspace-1", context_percent: 42, context_tokens: 84_000, context_limit: 200_000, cache_ttl_secs: 300, cache_expires_at_ms: now + 180_000, cost_micros: 210_000, context_alert: null },
      },
    ],
    queue: [
      { id: 1, workspace_id: "workspace-1", text: "Run cargo clippy after webhook merges", state: "waiting" },
      { id: 2, workspace_id: "workspace-1", text: "Summarize today's changes", state: "running" },
    ],
  };

  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const seedIdentity = async (page) => {
    await page.goto(baseUrl);
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });
  };
  const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;

  try {
    // 1. Desktop scroll preservation for `.flow-wide-scroll` and `.flow-out`.
    const deskCtx = await browser.newContext({ viewport: { width: 1280, height: 680 }, locale: "en-US" });
    const deskPage = await deskCtx.newPage();
    deskPage.setDefaultTimeout(5000);
    const deskErrors = [];
    deskPage.on("pageerror", (error) => deskErrors.push(error.message));
    deskPage.on("console", (msg) => {
      if (msg.type() === "error") deskErrors.push(msg.text());
    });
    await seedIdentity(deskPage);
    await deskPage.goto(pairingUrl);
    await deskPage.getByRole("button", { name: "Connect", exact: true }).click();
    await deskPage.locator(".flow-wide-scroll").waitFor();

    await deskPage.locator('[data-flow-node="code"]').click();
    await deskPage.locator(".flow-out").waitFor();

    await deskPage.evaluate(() => {
      document.querySelector(".flow-wide-scroll").scrollTop = 260;
      document.querySelector(".flow-out").scrollTop = 80;
    });
    const before = await deskPage.evaluate(() => ({
      main: document.querySelector(".flow-wide-scroll").scrollTop,
      out: document.querySelector(".flow-out").scrollTop,
    }));
    assert.ok(before.main > 100, `expected .flow-wide-scroll to scroll, got ${before.main}`);
    assert.ok(before.out > 40, `expected .flow-out to scroll, got ${before.out}`);

    // Rerenders from agent_status, session_metrics, and flow_state preserve both scroll positions.
    relay.sendRemote({ type: "agent_status", session_id: "session-2", status: "running" });
    relay.sendRemote({
      type: "session_metrics",
      sessions: [{ session_id: "session-1", workspace_id: "workspace-1", context_percent: 62, cost_micros: 450_000 }],
      truncated: true,
    });
    relay.sendRemote({ type: "flow_state", view: relay.flowView, truncated: false });
    await deskPage.waitForTimeout(450);

    const afterUpdates = await deskPage.evaluate(() => ({
      main: document.querySelector(".flow-wide-scroll").scrollTop,
      out: document.querySelector(".flow-out").scrollTop,
    }));
    assert.equal(afterUpdates.main, before.main);
    assert.equal(afterUpdates.out, before.out);

    // Switching to another step does not jump to top and resets the new step's `.flow-out` to 0.
    await deskPage.locator('.flow-step[data-flow-node="docs"]').click();
    await deskPage.waitForTimeout(200);
    const afterSwitch = await deskPage.evaluate(() => ({
      main: document.querySelector(".flow-wide-scroll").scrollTop,
      out: document.querySelector(".flow-out").scrollTop,
    }));
    assert.ok(afterSwitch.main >= before.main, `expected .flow-wide-scroll not to jump to top on switch, got ${afterSwitch.main}`);
    assert.equal(afterSwitch.out, 0);

    // Closing the step detail keeps `.flow-wide-scroll` preserved (never reset to 0).
    await deskPage.locator('[data-action="flow-node-close"]').scrollIntoViewIfNeeded();
    const beforeClose = await deskPage.evaluate(() => document.querySelector(".flow-wide-scroll").scrollTop);
    await deskPage.locator('[data-action="flow-node-close"]').click();
    await deskPage.waitForTimeout(200);
    const afterClose = await deskPage.evaluate(() => {
      const el = document.querySelector(".flow-wide-scroll");
      return { top: el.scrollTop, max: Math.max(0, el.scrollHeight - el.clientHeight) };
    });
    assert.ok(beforeClose > 0, `expected scrolled pane before close, got ${beforeClose}`);
    assert.equal(afterClose.top, Math.min(beforeClose, afterClose.max));
    assert.deepEqual(deskErrors, []);
    await deskCtx.close();

    // 2. Mobile: Flow tab badge clears when leaving Flow (no stale attention dot),
    //    keeps hasAttention fallback, and visibilitychange unwatches/rewatches Flow.
    const mobCtx = await browser.newContext({ viewport: { width: 390, height: 844 }, locale: "en-US" });
    const mobPage = await mobCtx.newPage();
    mobPage.setDefaultTimeout(5000);
    const mobErrors = [];
    mobPage.on("pageerror", (error) => mobErrors.push(error.message));
    mobPage.on("console", (msg) => {
      if (msg.type() === "error") mobErrors.push(msg.text());
    });
    await seedIdentity(mobPage);
    await mobPage.goto(pairingUrl);
    await mobPage.getByRole("button", { name: "Connect", exact: true }).click();
    await mobPage.locator("[data-flow-root]").waitFor();

    // While watching Flow with attention items, the Flow tab dot is shown.
    assert.equal(await mobPage.locator('.tab-bar [data-screen="flow"] .tab-badge-dot').count(), 1);

    // Visibility hidden sends unwatch_flow; visible re-sends watch_flow.
    const markVis = relay.received.length;
    await mobPage.evaluate(() => {
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await mobPage.waitForTimeout(150);
    assert.ok(relay.received.slice(markVis).some((m) => m.type === "unwatch_flow"));

    const markShow = relay.received.length;
    await mobPage.evaluate(() => {
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await mobPage.waitForTimeout(150);
    assert.ok(relay.received.slice(markShow).some((m) => m.type === "watch_flow"));

    // Leaving Flow clears the stale Flow-only attention dot on Home and Settings.
    await mobPage.locator('.tab-bar [data-screen="home"]').click();
    await mobPage.waitForFunction(() => !document.querySelector("[data-flow-root]"));
    assert.equal(await mobPage.locator('.tab-bar [data-screen="flow"] .tab-badge-dot').count(), 0);

    await mobPage.locator('.tab-bar [data-screen="settings"]').click();
    await mobPage.waitForTimeout(200);
    assert.equal(await mobPage.locator('.tab-bar [data-screen="flow"] .tab-badge-dot').count(), 0);

    // Live agent attention still lights the Flow tab dot via hasAttention fallback.
    relay.sendRemote({ type: "agent_status", session_id: "session-1", status: "awaiting_approval" });
    await mobPage.locator('.tab-bar [data-screen="flow"] .tab-badge-dot').waitFor();
    relay.sendRemote({ type: "agent_status", session_id: "session-1", status: "running" });
    await mobPage.waitForFunction(() => document.querySelectorAll('.tab-bar [data-screen="flow"] .tab-badge-dot').length === 0);

    assert.deepEqual(mobErrors, []);
    await mobCtx.close();
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("remote self-update confirms, enforces unsaved block and active-session opt-in, and completes on reconnect", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["files", "git", "remote_update"];
  relay.helloMeta = {
    device_name: "Mac Studio",
    app_version: "0.106.0",
    host_kind: "desktop",
  };
  relay.versionInfo = {
    relay_version: "0.107.0",
    protocol_version: 2,
    latest_version: "0.107.0",
    latest_url: "https://github.com/cpracideli/orbit/releases/tag/v0.107.0",
    relay_update_available: false,
    checked_at: "2026-12-28T08:00:00Z",
  };
  let nextCheckStatus = null;
  relay.onSelfUpdate = (remote) => {
    if (remote.type === "check_self_update" && nextCheckStatus) {
      relay.sendRemote({ type: "self_update", status: nextCheckStatus });
    }
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "en-US", viewport: { width: 390, height: 844 } });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });
    await page.goto(baseUrl);
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });

    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator(".tab-bar").waitFor();
    await page.locator('.tab-bar button[data-screen="settings"]').click();
    await page.locator('[data-section="versions"]').waitFor();

    const desktopRow = page.locator('[data-version-row="desktop"]');
    await desktopRow.getByText("v0.107.0 available").waitFor();
    const updateNowBtn = desktopRow.locator('[data-action="self-update-ask"]');
    assert.equal(await updateNowBtn.textContent(), "Update now");

    // 1. Unsaved files hard-block starting the update.
    nextCheckStatus = {
      current_version: "0.106.0",
      target_version: "0.107.0",
      active_agents: 1,
      active_commands: 1,
      unsaved_files: 3,
      phase: { kind: "available" },
    };
    await updateNowBtn.click();
    await page.locator('[data-upd-panel="unsaved"]').waitFor();
    await page.locator('[data-upd-panel="unsaved"]').getByText("Save 3 files on the computer first.").waitFor();
    assert.equal(await page.locator('[data-action="self-update-start"]').count(), 0);
    await page.locator('[data-action="self-update-cancel"]').click();
    await page.waitForFunction(() => !document.querySelector("[data-upd-panel]"));

    // 2. Active sessions require explicit opt-in checkbox before sending interrupt_sessions: true.
    nextCheckStatus = {
      current_version: "0.106.0",
      target_version: "0.107.0",
      active_agents: 2,
      active_commands: 1,
      unsaved_files: 0,
      phase: { kind: "available" },
    };
    await desktopRow.locator('[data-action="self-update-ask"]').click();
    const activePanel = page.locator('[data-upd-panel="confirm-active"]');
    await activePanel.waitFor();
    await activePanel.getByText("2 agents and 1 command will be interrupted.").waitFor();
    const startBtn = activePanel.locator('[data-action="self-update-start"]');
    assert.equal(await startBtn.isDisabled(), true);
    await activePanel.locator('[data-action="self-update-interrupt"]').check();
    assert.equal(await startBtn.isDisabled(), false);

    const markActive = relay.received.length;
    await startBtn.click();
    await page.waitForTimeout(80);
    const activeStartMsg = relay.received.slice(markActive).find((m) => m.type === "start_self_update");
    assert.deepEqual(activeStartMsg, { type: "start_self_update", interrupt_sessions: true });

    // 3. Clean confirm sends interrupt_sessions: false, then live progress -> reconnect completion.
    relay.sendRemote({
      type: "self_update",
      status: {
        current_version: "0.106.0",
        target_version: "0.107.0",
        active_agents: 0,
        active_commands: 0,
        unsaved_files: 0,
        phase: { kind: "available" },
      },
    });
    // The refreshed status keeps the confirmation open, now without the active-work warning.
    const confirmPanel = page.locator('[data-upd-panel="confirm"]');
    await confirmPanel.waitFor();
    await confirmPanel.getByText("Update Mac Studio to v0.107.0? Orbit will restart.").waitFor();
    const markClean = relay.received.length;
    await confirmPanel.locator('[data-action="self-update-start"]').click();
    await page.waitForTimeout(80);
    const cleanStartMsg = relay.received.slice(markClean).find((m) => m.type === "start_self_update");
    assert.deepEqual(cleanStartMsg, { type: "start_self_update", interrupt_sessions: false });

    // Downloading -> Verifying -> Restarting -> Reconnect on updated Hello.
    relay.sendRemote({
      type: "self_update",
      status: {
        current_version: "0.106.0",
        target_version: "0.107.0",
        phase: { kind: "downloading", percent: 42 },
      },
    });
    const dlPanel = page.locator('[data-upd-panel="downloading"]');
    await dlPanel.waitFor();
    await dlPanel.getByText("Downloading v0.107.0…").waitFor();
    assert.equal(await dlPanel.locator("[data-upd-pct]").textContent(), "42%");
    assert.equal(await dlPanel.locator('[role="progressbar"]').getAttribute("aria-valuenow"), "42");

    relay.sendRemote({
      type: "self_update",
      status: {
        current_version: "0.106.0",
        target_version: "0.107.0",
        phase: { kind: "verifying" },
      },
    });
    await page.locator('[data-upd-panel="verifying"]').getByText("Verifying v0.107.0…").waitFor();

    relay.sendRemote({
      type: "self_update",
      status: {
        current_version: "0.106.0",
        target_version: "0.107.0",
        phase: { kind: "restarting" },
      },
    });
    await page.locator('[data-upd-panel="restarting"]').getByText("Restarting…").waitFor();

    // Simulate host restart: update Hello version and drop the socket.
    relay.helloMeta = { ...relay.helloMeta, app_version: "0.107.0" };
    relay.peer.socket.destroy();

    // Client reconnects automatically and detects completion from the new Hello.
    await page.locator('[data-upd-panel="updated"]').getByText("Updated to v0.107.0").waitFor({ timeout: 10000 });
    await desktopRow.locator(".ver-pill.ok").getByText("Up to date").waitFor();
    await desktopRow.getByText("v0.107.0 · Mac Studio").waitFor();

    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("remote self-update handles unsupported commands, failed codes, unknown, disabled, missing capability, and guest isolation", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["files", "git", "remote_update"];
  relay.helloMeta = {
    device_name: "Mac Studio",
    app_version: "0.106.0",
    host_kind: "desktop",
  };
  relay.versionInfo = {
    relay_version: "0.107.0",
    protocol_version: 2,
    latest_version: "0.107.0",
    latest_url: "https://github.com/cpracideli/orbit/releases/tag/v0.107.0",
    relay_update_available: false,
    checked_at: "2026-12-28T08:00:00Z",
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ locale: "en-US", viewport: { width: 390, height: 844 } });
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });
    await page.goto(baseUrl);
    await page.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });

    const pairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`;
    await page.goto(pairingUrl);
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator(".tab-bar").waitFor();
    await page.locator('.tab-bar button[data-screen="settings"]').click();
    await page.locator('[data-section="versions"]').waitFor();

    // Unsupported with copyable command.
    relay.sendRemote({
      type: "self_update",
      status: {
        current_version: "0.106.0",
        target_version: "0.107.0",
        phase: { kind: "unsupported", reason: "winget", command: "winget upgrade --id cpracideli.Orbit --exact" },
      },
    });
    const unsupPanel = page.locator('[data-upd-panel="unsupported"]');
    await unsupPanel.waitFor();
    assert.equal(await unsupPanel.locator("code").textContent(), "winget upgrade --id cpracideli.Orbit --exact");
    await unsupPanel.locator('[data-action="self-update-copy"]').click();
    await unsupPanel.locator('[data-action="self-update-copy"]').getByText("Copied").waitFor();
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "winget upgrade --id cpracideli.Orbit --exact");

    // Failed codes (including rolled_back and signature).
    for (const [codeName, expectedText] of [
      ["offline", "Could not reach the update server"],
      ["no_asset", "No update package was found"],
      ["signature", "failed signature verification"],
      ["checksum", "failed checksum verification"],
      ["version_mismatch", "did not match the expected version"],
      ["disk", "Not enough disk space"],
      ["install", "The update did not complete. Still on v0.106.0."],
      ["rolled_back", "The new version did not start, so the previous one was restored."],
    ]) {
      relay.sendRemote({
        type: "self_update",
        status: {
          current_version: "0.106.0",
          target_version: "0.107.0",
          phase: { kind: "failed", code: codeName },
        },
      });
      await page.locator('[data-upd-panel="failed"]').getByText(expectedText).waitFor();
    }

    // Forward-compatible unknown phase.
    relay.sendRemote({
      type: "self_update",
      status: {
        current_version: "0.106.0",
        phase: { kind: "some_future_phase" },
      },
    });
    await page.locator('[data-upd-panel="unknown"]').waitFor();

    // remote_update_disabled error renders inline disabled panel without raw error banner.
    relay.sendRemote({ type: "error", code: "remote_update_disabled", message: "disabled by owner" });
    await page.locator('[data-upd-panel="disabled"]').getByText("Remote updates are turned off on this computer.").waitFor();
    assert.equal(await page.locator(".notice").count(), 0);

    // Host without remote_update capability shows clear unavailable note.
    relay.capabilities = ["files", "git"];
    relay.sendRemote({
      type: "hello",
      version: 2,
      device_name: "Mac Studio",
      capabilities: ["files", "git"],
      app_version: "0.106.0",
      host_kind: "desktop",
    });
    await page.locator("[data-upd-unavailable]").getByText("Remote updates are not available on this computer.").waitFor();
    assert.equal(await page.locator('[data-action="self-update-ask"]').count(), 0);

    // Guest (ro=1) session completely hides/blocks remote update controls and ignores self_update.
    const guestCtx = await browser.newContext({ locale: "en-US", viewport: { width: 390, height: 844 } });
    const guestPage = await guestCtx.newPage();
    guestPage.setDefaultTimeout(5000);
    guestPage.on("pageerror", (error) => errors.push(error.message));
    await guestPage.goto(baseUrl);
    await guestPage.evaluate(async (savedIdentity) => {
      const database = await new Promise((resolveDb, rejectDb) => {
        const request = indexedDB.open("orbit-remote", 1);
        request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
        request.onsuccess = () => resolveDb(request.result);
        request.onerror = () => rejectDb(request.error);
      });
      await new Promise((resolveTx, rejectTx) => {
        const tx = database.transaction("records", "readwrite");
        tx.objectStore("records").put({ key: "identity", value: savedIdentity });
        tx.oncomplete = resolveTx;
        tx.onerror = () => rejectTx(tx.error);
      });
      database.close();
    }, { secret: b64url(deviceSecret), publicKey: b64url(devicePublic), id: deviceId });

    relay.capabilities = ["files", "git", "remote_update"];
    relay.sessions = [
      { id: "session-1", title: "Shell 1", kind: "shell", status: "idle" },
      { id: "session-2", title: "Shell 2", kind: "shell", status: "idle" },
    ];
    const guestPairingUrl = `${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}&ro=1`;
    await guestPage.goto(guestPairingUrl);
    await guestPage.getByRole("button", { name: "Connect", exact: true }).click();
    await guestPage.locator(".tab-bar").waitFor();
    await guestPage.locator('.tab-bar button[data-screen="settings"]').click();
    await guestPage.locator('[data-section="versions"]').waitFor();

    relay.sendRemote({
      type: "self_update",
      status: {
        current_version: "0.106.0",
        target_version: "0.107.0",
        phase: { kind: "available" },
      },
    });
    const markGuest = relay.received.length;
    await guestPage.locator('[data-action="check-versions"]').click();
    await guestPage.waitForTimeout(150);
    assert.equal(await guestPage.locator('[data-action="self-update-ask"]').count(), 0);
    assert.equal(await guestPage.locator("[data-upd-panel]").count(), 0);
    assert.equal(await guestPage.locator("[data-upd-unavailable]").count(), 0);
    assert.equal(relay.received.slice(markGuest).some((m) => m.type === "check_self_update"), false);

    assert.deepEqual(errors, []);
    await guestCtx.close();
  } finally {
    await browser.close();
    await relay.close();
  }
});

test("phone starts, approves, stops and reruns a Flow run and reads a step diff", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  relay.capabilities = ["flow", "flow_control"];
  relay.helloMeta = { device_name: "Office PC", host_kind: "desktop" };
  relay.versionInfo = { relay_version: "0.108.0", protocol_version: 2, latest_version: "0.108.0", relay_update_available: false };
  const node = (id, state, depends_on = []) => ({ id, title: `Step ${id}`, state, depends_on });
  const run = {
    id: "run-1",
    task: "Implement idempotent webhook",
    provider: "claude",
    status: "review",
    nodes_done: 0,
    nodes_total: 2,
    nodes: [node("plan", "pending"), node("code", "pending", ["plan"])],
  };
  const publish = () => relay.sendRemote({
    type: "flow_state",
    view: {
      attention: run.status === "review" ? [{ id: "run:run-1", kind: "run_plan", title: run.task, run_id: run.id }] : [],
      runs: [run],
    },
    truncated: false,
  });
  relay.flowView = { attention: [{ id: "run:run-1", kind: "run_plan", title: run.task, run_id: run.id }], runs: [run] };
  relay.onFlowControl = (remote) => {
    const reply = { request_id: remote.request_id, run_id: remote.run_id, node_id: remote.node_id };
    if (remote.type === "flow_control") {
      relay.sendRemote({ type: "flow_control_ack", ...reply, ok: true });
      if (remote.action === "approve_plan") Object.assign(run, { status: "running", nodes: [node("plan", "done"), node("code", "running", ["plan"])] });
      if (remote.action === "stop") run.status = "stopped";
      publish();
    } else if (remote.type === "read_flow_node") {
      relay.sendRemote({
        type: "flow_node_details", ...reply, title: `Step ${remote.node_id}`, status: "done", role: "coder", agent: "codex",
        summary: "Claims the event id before crediting.", files: [{ path: "src/pix.rs", additions: 12, deletions: 3 }],
        tests: "passed: 14 tests", output: "test result: ok", truncated: true,
      });
    } else if (remote.type === "read_flow_diff") {
      relay.sendRemote({
        type: "flow_diff", ...reply, commit: "a1b2c3d4e5f60718",
        diff: `diff --git a/src/pix.rs b/src/pix.rs\n@@ -1,2 +1,2 @@\n-credit(&event).await?;\n+if !events.claim(event.id).await? { return Ok(Ack::Duplicate); } // ${"long ".repeat(40)}\n`,
      });
    } else if (remote.type === "flow_start") {
      relay.sendRemote({ type: "flow_started", request_id: remote.request_id, ok: false, error: "ORCHESTRATOR_BUSY" });
    }
  };
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ viewport: { width: 390, height: 844 }, locale: "en-US" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });
    await seedDeviceIdentity(page, baseUrl);
    await page.goto(`${baseUrl}/pair#v=1&code=${encodeURIComponent(code)}&dpk=${encodeURIComponent(b64url(desktopPublic))}&ps=${encodeURIComponent(b64url(pairingSecret))}`);
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator("[data-flow-root]").waitFor();
    const overflow = () => page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    const sentOf = (type) => relay.received.filter((m) => m.type === type);
    const card = page.locator(".flow-card").first();

    // A refused start keeps what was typed; the plan notice is on the form.
    await page.getByRole("button", { name: "New run" }).click();
    await page.getByText("The plan always waits for your approval").waitFor();
    assert.equal(await page.locator("#fc-workspace").inputValue(), "workspace-1");
    await page.locator("#fc-task").fill("Add retries to the webhook");
    await page.getByRole("button", { name: "Squad", exact: true }).click();
    await page.locator("#fc-budget > summary").click();
    await page.getByRole("button", { name: "US$ 2", exact: true }).click();
    await page.locator("#fc-tokens").fill("500000");
    await page.getByRole("button", { name: "Plan run" }).click();
    await page.getByRole("alert").getByText("Another run is active. Finish or stop it first.").waitFor();
    assert.equal(await page.locator("#fc-task").inputValue(), "Add retries to the webhook");
    const [start] = sentOf("flow_start");
    assert.deepEqual({ ...start, request_id: "" }, {
      type: "flow_start", request_id: "", workspace_id: "workspace-1", task: "Add retries to the webhook",
      mode: "squad", max_cost_micros: 2000000, max_tokens: 500000,
    });
    assert.ok(start.request_id);
    assert.ok(await overflow() <= 0);
    await page.locator('#flow-sheet .sheet-head [data-action="sheet-close"]').click();

    // Approve the plan with one tap.
    await card.getByRole("button", { name: "Approve plan" }).click();
    await card.getByText("Plan approved.").waitFor();
    await card.getByRole("button", { name: "Approve plan" }).waitFor({ state: "detached" });

    // Step details, then its diff; the long line scrolls inside the sheet only.
    await page.locator('[data-flow-node="plan"]').click();
    await page.getByText("Claims the event id before crediting.").waitFor();
    await page.getByText("Part of the content was cut").waitFor();
    await page.getByRole("tab", { name: "Diff" }).click();
    await page.locator(".fc-line.add").waitFor();
    await page.getByText("a1b2c3d4e5f6").waitFor();
    assert.ok(await overflow() <= 0);
    assert.ok(await page.locator(".fc-diff").evaluate((el) => el.scrollWidth > el.clientWidth));
    await page.locator(".fc-diff").evaluate((el) => { el.scrollLeft = 120; });
    publish();
    await page.waitForTimeout(100);
    assert.equal(await page.locator(".fc-diff").evaluate((el) => el.scrollLeft), 120, "a new view keeps the scroll");
    await page.getByRole("button", { name: "Rerun step" }).click();
    await page.locator("#flow-sheet").getByText("Step queued to run again.").waitFor();
    assert.equal(sentOf("flow_control").at(-1).node_id, "plan");
    await page.locator('#flow-sheet .sheet-head [data-action="sheet-close"]').click();

    // Stopping takes two taps.
    await card.getByRole("button", { name: "Stop", exact: true }).click();
    assert.equal(sentOf("flow_control").filter((m) => m.action === "stop").length, 0);
    await card.getByRole("button", { name: "Keep running" }).click();
    await card.getByRole("button", { name: "Stop", exact: true }).click();
    await card.getByRole("button", { name: "Stop run" }).click();
    await card.getByText("Run stopped.").waitFor();
    assert.equal(sentOf("flow_control").filter((m) => m.action === "stop").length, 1);

    assert.ok(relay.received.every((m) => !("skip_permissions" in m)));
    assert.equal(sentOf("send_orchestrator_task").length, 0);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await relay.close();
  }
});
