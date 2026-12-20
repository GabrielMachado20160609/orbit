import assert from "node:assert/strict";
import { createHash } from "node:crypto";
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
      if (opcode === 0x1) this.onText(payload.toString("utf8"));
    }
  }
}

class MockRelay {
  constructor() {
    this.received = [];
    this.pushFrames = [];
    this.orchestratorRuns = null;
    this.capabilities = null;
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
    const urlPath = new URL(request.url, "http://localhost").pathname;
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
      if (remote.type === "hello" && this.capabilities) {
        this.sendRemote({ type: "hello", version: 2, device_name: "orbit-server", capabilities: this.capabilities });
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
      if (remote.type === "list_workspaces") {
        this.sendRemote({
          type: "workspaces",
          workspaces: [{
            id: "workspace-1",
            name: "orbit",
            path: "/workspace/orbit",
            sessions: [{
              id: "session-1",
              title: "Terminal · bash",
              kind: "shell",
              status: "idle",
            }],
          }],
        });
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

test("paired phone UI operates the encrypted remote protocol", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({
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
    await page.locator('[data-approve="approval-1"]').click();
    const decision = await relay.waitForMessage("approval_decision");
    assert.equal(decision.id, "approval-1");
    assert.equal(decision.approve, true);

    assert.ok(relay.received.some((message) => message.type === "hello"));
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
    const context = await browser.newContext({ viewport: { width: 390, height: 844 } });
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
    const context = await browser.newContext({ viewport: { width: 390, height: 844 } });
    const page = await context.newPage();
    await page.goto(baseUrl);
    await page.evaluate(() => navigator.serviceWorker.ready);
    const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
    const shown = await worker.evaluate(async () => {
      const calls = [];
      const original = self.registration.showNotification.bind(self.registration);
      self.registration.showNotification = async (title, options) => { calls.push({ title, options }); };
      self.dispatchEvent(Object.assign(new Event("push"), { waitUntil: (promise) => promise, data: null }));
      await new Promise((resolveWait) => setTimeout(resolveWait, 50));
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
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: "dark" });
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

test("wide screen without server capabilities hides v2-only controls", { timeout: 60000 }, async () => {
  const relay = new MockRelay();
  const baseUrl = await relay.listen();
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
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
