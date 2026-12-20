import {
  authProof,
  createIdentity,
  createSession,
  decodeBase64,
  encodeBase64,
  identityId,
  pairingProof,
  publicKey,
  randomKey,
  safetyNumber,
  toWebSocketUrl,
} from "./crypto.js";
import {
  base64UrlToBytes,
  pushSupported,
  registerFrame,
  relayHttpBase,
  sameKey,
} from "./push.js";
import { TerminalScreen } from "./term.js";
import {
  GRAPH,
  KEY_SEQUENCES,
  connectionLabel,
  extractPairingUrl,
  flattenSessions,
  groupByProject,
  projectSummary,
  sessionViewMode,
  layoutGraph,
  parseBlocks,
  pickAutoDesktop,
  reconnectDelay,
  relativeTime,
  runProgress,
  runStatusInfo,
  safetyLine,
  cleanDesktopName,
  statusInfo,
  subtaskStateInfo,
  tierLabel,
} from "./ui.js";

const $ = (selector, root = document) => root.querySelector(selector);
const app = $("#app");
const dbName = "orbit-remote";
const state = {
  identity: null,
  desktops: [],
  desktop: null,
  socket: null,
  session: null,
  workspaces: [],
  activeSession: null,
  outputBuffer: new Map(),
  lastAck: 0,
  receiveWindow: 32,
  term: new TerminalScreen(),
  decoder: new TextDecoder("utf-8", { fatal: true }),
  renderQueued: false,
  approvals: new Map(),
  statuses: new Map(),
  screen: "pairing",
  error: "",
  busy: false,
  pushEnabled: false,
  pushRegistered: false,
  pushHint: "",
  activity: new Map(),
  pasteOpen: false,
  pasteValue: "",
  scanning: false,
  scanHint: "",
  menuOpen: false,
  orchestratorRuns: [],
  orchestratorLoaded: false,
  runsExpanded: false,
  graphRunId: null,
  graphNode: null,
  reconnectAttempt: 0,
  reconnectTimer: null,
  reconnecting: false,
  revoked: false,
  forgetPending: null,
  safetyOpen: null,
  renamePending: null,
  sessionView: loadSessionView(),
  projectId: null,
  returnScreen: "home",
  agentWorkspace: null,
  starting: null,
};

const START_TIMEOUT_MS = 15000;

const SESSION_VIEW_KEY = "orbit-remote:session-view";

function loadSessionView() {
  try {
    return sessionViewMode(localStorage.getItem(SESSION_VIEW_KEY));
  } catch {
    return "projects";
  }
}

function saveSessionView(mode) {
  state.sessionView = sessionViewMode(mode);
  try {
    localStorage.setItem(SESSION_VIEW_KEY, state.sessionView);
  } catch {
    // Private mode or storage off: the choice lasts until the app closes.
  }
}

const ORCHESTRATOR_POLL_MS = 5000;
const ORCHESTRATOR_LIMIT = 20;
const HOME_RUNS = 5;

const icons = {
  orbit: '<circle cx="12" cy="12" r="8.5" stroke-dasharray="40 14"/><circle cx="12" cy="12" r="3" fill="currentColor" stroke="none"/><circle cx="18.2" cy="6.2" r="1.8" fill="currentColor" stroke="none"/>',
  home: '<path d="m3 9 9-7 9 7v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/><path d="M9 22V12h6v10"/>',
  terminal: '<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  check: '<path d="m20 6-11 11-5-5"/>',
  x: '<path d="m18 6-12 12M6 6l12 12"/>',
  send: '<path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/>',
  link: '<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>',
  back: '<path d="m15 18-6-6 6-6"/>',
  bell: '<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/>',
  scan: '<path d="M3 7V5a2 2 0 0 1 2-2h2"/><path d="M17 3h2a2 2 0 0 1 2 2v2"/><path d="M21 17v2a2 2 0 0 1-2 2h-2"/><path d="M7 21H5a2 2 0 0 1-2-2v-2"/><path d="M7 12h10"/>',
  lock: '<rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>',
  sliders: '<path d="M21 4h-7M10 4H3M21 12h-9M8 12H3M21 20h-5M12 20H3M14 2v4M8 10v4M16 18v4"/>',
  bot: '<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2M20 14h2M15 13v2M9 13v2"/>',
  ellipsis: '<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>',
  refresh: '<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>',
  "arrow-up": '<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>',
  "arrow-down": '<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>',
  graph: '<circle cx="5" cy="6" r="2"/><circle cx="5" cy="18" r="2"/><circle cx="19" cy="12" r="2"/><path d="M7 6h4a3 3 0 0 1 3 3v0a3 3 0 0 0 3 3M7 18h4a3 3 0 0 0 3-3v0a3 3 0 0 1 3-3"/>',
  monitor: '<rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8m-4-4v4"/>',
};

function icon(name, cls = "") {
  return `<svg class="icon ${cls}" viewBox="0 0 24 24" aria-hidden="true">${icons[name]}</svg>`;
}

function escapeHtml(value = "") {
  return String(value).replace(/[&<>"']/g, (char) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  })[char]);
}

function openDb() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(dbName, 1);
    request.onupgradeneeded = () => {
      request.result.createObjectStore("records", { keyPath: "key" });
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function dbAction(mode, action) {
  const db = await openDb();
  return new Promise((resolve, reject) => {
    const tx = db.transaction("records", mode);
    const store = tx.objectStore("records");
    const request = action(store);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
    tx.oncomplete = () => db.close();
    tx.onerror = () => reject(tx.error);
  });
}

const dbGet = (key) => dbAction("readonly", (store) => store.get(key));
const dbPut = (record) => dbAction("readwrite", (store) => store.put(record));
const dbDelete = (key) => dbAction("readwrite", (store) => store.delete(key));
const dbAll = () => dbAction("readonly", (store) => store.getAll());

function setError(message) {
  state.error = message;
  render();
}

function setScreen(screen) {
  if (screen !== "pairing") stopScan();
  state.screen = screen;
  state.menuOpen = false;
  state.error = "";
  render();
}

function setBusy(busy) {
  state.busy = busy;
  render();
}

function socketMessage(socket, message) {
  if (socket.readyState !== WebSocket.OPEN) throw new Error("Conexão com o relay fechada.");
  socket.send(JSON.stringify(message));
}

function sendApp(message) {
  if (!state.session || !state.desktop || !state.socket) {
    setError("Conecte um Orbit desktop antes de enviar comandos.");
    return;
  }
  const ciphertext = state.session.encryptMessage(message);
  socketMessage(state.socket, {
    type: "envelope",
    from: state.identity.id,
    to: state.desktop.id,
    ciphertext,
  });
}

function parsePairingUrl(raw) {
  const url = new URL(raw.trim());
  const params = new URLSearchParams(url.hash.slice(1));
  if (params.get("v") && params.get("v") !== "1") {
    throw new Error("Versão de pareamento não suportada.");
  }
  const code = params.get("code");
  const desktopPublic = params.get("dpk");
  const pairingSecret = params.get("ps");
  if (!code || !desktopPublic) {
    throw new Error("A URL precisa conter code e dpk no fragmento de pareamento.");
  }
  if (decodeBase64(desktopPublic).length !== 32) throw new Error("Chave pública do desktop inválida.");
  if (pairingSecret && decodeBase64(pairingSecret).length !== 32) throw new Error("Segredo de pareamento inválido.");
  const relayUrl = `${url.protocol}//${url.host}`;
  return {
    relayUrl,
    code,
    desktopPublic,
    pairingSecret,
    // Link de compartilhamento: o desktop só deixa ler uma aba.
    readOnly: params.get("ro") === "1",
    desktopId: identityId(decodeBase64(desktopPublic)),
  };
}

function waitForFrame(socket, timeoutMs = 15000) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      socket.removeEventListener("message", onMessage);
      reject(new Error("Tempo esgotado durante o handshake."));
    }, timeoutMs);
    const onMessage = (event) => {
      clearTimeout(timer);
      socket.removeEventListener("message", onMessage);
      try {
        resolve(JSON.parse(event.data));
      } catch {
        reject(new Error("O relay enviou uma mensagem inválida."));
      }
    };
    socket.addEventListener("message", onMessage);
    socket.addEventListener("error", () => {
      clearTimeout(timer);
      reject(new Error("Falha ao conectar ao Orbit Relay."));
    }, { once: true });
  });
}

async function answerChallenge(socket, identity) {
  const challenge = await waitForFrame(socket);
  if (challenge.type === "error") throw new Error(`${challenge.code}: ${challenge.message}`);
  if (challenge.type !== "challenge") throw new Error("Resposta inesperada: esperava Challenge do relay.");
  const proof = authProof(
    decodeBase64(identity.secret),
    decodeBase64(identity.publicKey),
    decodeBase64(challenge.relay_ephemeral_key),
    decodeBase64(challenge.nonce),
  );
  socketMessage(socket, { type: "auth_proof", proof: encodeBase64(proof, true) });
}

function waitForReady(socket, type) {
  return waitForFrame(socket).then((frame) => {
    if (frame.type === "error") throw new Error(`${frame.code}: ${frame.message}`);
    if (frame.type === "revoked") throw new Error(`Dispositivo revogado: ${frame.reason}`);
    if (frame.type !== type) throw new Error(`Resposta inesperada do relay: ${frame.type}.`);
    return frame;
  });
}

async function connectPairing(pairing) {
  if (state.busy) return;
  setBusy(true);
  try {
    const identity = state.identity ?? createIdentity();
    await dbPut({ key: "identity", value: identity });
    state.identity = identity;
    const deviceEphemeral = randomKey();
    const deviceEphemeralPublic = publicKey(deviceEphemeral);
    const ws = new WebSocket(toWebSocketUrl(pairing.relayUrl));
    await new Promise((resolve, reject) => {
      ws.addEventListener("open", resolve, { once: true });
      ws.addEventListener("error", () => reject(new Error("Não foi possível abrir o WebSocket do relay.")), { once: true });
    });

    const proof = pairing.pairingSecret
      ? pairingProof(
        decodeBase64(pairing.pairingSecret),
        decodeBase64(pairing.desktopPublic),
        decodeBase64(identity.publicKey),
        deviceEphemeralPublic,
        pairing.code,
      )
      : new Uint8Array();
    socketMessage(ws, {
      type: "pair",
      code: pairing.code,
      device_public_key: identity.publicKey,
      device_ephemeral_key: encodeBase64(deviceEphemeralPublic, true),
      device_name: "Orbit Web",
      pairing_proof: proof.length ? encodeBase64(proof, true) : "",
    });
    await answerChallenge(ws, identity);
    const paired = await waitForReady(ws, "paired");
    if (paired.desktop_id !== pairing.desktopId || paired.device_id !== identity.id) {
      throw new Error("O relay retornou uma identidade diferente da esperada.");
    }
    state.desktop = {
      id: paired.desktop_id,
      publicKey: pairing.desktopPublic,
      relayUrl: pairing.relayUrl,
      name: hostName(pairing.relayUrl),
      readOnly: Boolean(pairing.readOnly),
    };
    state.session = createSession({
      role: "device",
      localStaticSecret: decodeBase64(identity.secret),
      localEphemeralSecret: deviceEphemeral,
      peerStaticPublic: decodeBase64(pairing.desktopPublic),
      peerEphemeralPublic: decodeBase64(paired.desktop_ephemeral_key),
    });
    await saveDesktop();
    activateSocket(ws);
    setScreen("home");
    sendApp({ type: "hello", version: 1, device_name: "Orbit Web" });
    sendApp({ type: "list_workspaces" });
  } catch (error) {
    setError(error.message || "Falha ao parear com o desktop.");
  } finally {
    setBusy(false);
  }
}

async function reconnectDesktop(desktop, { background = false } = {}) {
  if (state.busy) {
    // Something else holds the connection flow: try again on the next tick.
    if (background) scheduleReconnect();
    return;
  }
  clearReconnect();
  setBusy(true);
  try {
    const identity = state.identity;
    if (!identity) throw new Error("A identidade local não foi encontrada.");
    const ephemeral = randomKey();
    const ephemeralPublic = publicKey(ephemeral);
    const ws = new WebSocket(toWebSocketUrl(desktop.relayUrl));
    await new Promise((resolve, reject) => {
      ws.addEventListener("open", resolve, { once: true });
      ws.addEventListener("error", () => reject(new Error("Não foi possível abrir o WebSocket do relay.")), { once: true });
    });
    socketMessage(ws, {
      type: "reconnect",
      desktop_id: desktop.id,
      device_public_key: identity.publicKey,
      device_ephemeral_key: encodeBase64(ephemeralPublic, true),
    });
    await answerChallenge(ws, identity);
    const ready = await waitForReady(ws, "ready");
    if (ready.desktop_id !== desktop.id || ready.device_id !== identity.id) {
      throw new Error("O relay retornou uma identidade diferente da esperada.");
    }
    state.desktop = desktop;
    state.session = createSession({
      role: "device",
      localStaticSecret: decodeBase64(identity.secret),
      localEphemeralSecret: ephemeral,
      peerStaticPublic: decodeBase64(desktop.publicKey),
      peerEphemeralPublic: decodeBase64(ready.desktop_ephemeral_key),
    });
    activateSocket(ws);
    state.reconnectAttempt = 0;
    state.reconnecting = false;
    state.revoked = false;
    dbPut({ key: "last-desktop", value: desktop.id }).catch(() => {});
    if (state.screen === "pairing" || (state.screen === "settings" && !background)) setScreen("home");
    sendApp({ type: "hello", version: 1, device_name: "Orbit Web" });
    sendApp({ type: "list_workspaces" });
    // Back on the terminal after a drop: subscribe again to the same session.
    if (state.screen === "terminal" && state.activeSession) subscribe(state.activeSession);
  } catch (error) {
    if (background) {
      scheduleReconnect();
    } else {
      setError(error.message || "Falha ao reconectar.");
    }
  } finally {
    setBusy(false);
  }
}

function clearReconnect() {
  if (state.reconnectTimer) clearTimeout(state.reconnectTimer);
  state.reconnectTimer = null;
}

/** Try the current computer again after the next backoff delay. */
function scheduleReconnect() {
  const desktop = state.desktop;
  if (!desktop || state.revoked || state.socket) return;
  clearReconnect();
  state.reconnecting = true;
  const delay = reconnectDelay(state.reconnectAttempt);
  state.reconnectAttempt += 1;
  state.reconnectTimer = setTimeout(() => {
    state.reconnectTimer = null;
    if (state.desktop?.id === desktop.id && !state.socket) reconnectDesktop(desktop, { background: true });
  }, delay);
  render();
}

/** Reconnect now (app back in front, network back). */
function reconnectSoon() {
  if (!state.desktop || state.socket || state.revoked || state.busy) return;
  state.reconnectAttempt = 0;
  reconnectDesktop(state.desktop, { background: true });
}

/** Close the current connection on purpose (switch or forget): no retry. */
function disconnect() {
  clearReconnect();
  const socket = state.socket;
  state.socket = null;
  state.session = null;
  state.reconnecting = false;
  state.pushRegistered = false;
  socket?.close();
}

async function switchDesktop(desktop) {
  if (state.desktop?.id === desktop.id && connected()) return;
  disconnect();
  state.workspaces = [];
  state.projectId = null;
  clearStarting();
  state.statuses.clear();
  state.approvals.clear();
  state.orchestratorRuns = [];
  state.orchestratorLoaded = false;
  state.activeSession = null;
  state.desktop = desktop;
  state.revoked = false;
  await reconnectDesktop(desktop);
}

async function forgetDesktop(id) {
  state.forgetPending = null;
  await dbDelete(`desktop:${id}`);
  const last = (await dbGet("last-desktop"))?.value;
  if (last === id) await dbDelete("last-desktop");
  await refreshDesktops();
  if (state.desktop?.id === id) {
    disconnect();
    state.desktop = null;
    state.workspaces = [];
    state.projectId = null;
    state.activeSession = null;
    setScreen("pairing");
  } else {
    render();
  }
}

function hostName(relayUrl) {
  try { return new URL(relayUrl).host; } catch { return "Orbit desktop"; }
}

async function saveDesktop() {
  if (!state.desktop) return;
  await dbPut({ key: `desktop:${state.desktop.id}`, value: state.desktop });
  await dbPut({ key: "last-desktop", value: state.desktop.id });
  await refreshDesktops();
}

function desktopSafetyNumber(desktop) {
  if (!desktop?.publicKey || !state.identity?.publicKey) return "";
  try {
    return safetyNumber(desktop.publicKey, state.identity.publicKey);
  } catch {
    return "";
  }
}

async function renameDesktop(id, value) {
  state.renamePending = null;
  const name = cleanDesktopName(value);
  const record = (await dbGet(`desktop:${id}`))?.value;
  if (!record || !name || name === record.name) return;
  await dbPut({ key: `desktop:${id}`, value: { ...record, name } });
  if (state.desktop?.id === id) state.desktop = { ...state.desktop, name };
  await refreshDesktops();
}

async function markSafetyChecked(id) {
  const record = (await dbGet(`desktop:${id}`))?.value;
  state.safetyOpen = null;
  if (!record) return;
  const number = desktopSafetyNumber(record);
  if (!number) return;
  await dbPut({ key: `desktop:${id}`, value: { ...record, verifiedSafety: number } });
  if (state.desktop?.id === id) state.desktop = { ...state.desktop, verifiedSafety: number };
  await refreshDesktops();
}

async function refreshDesktops() {
  const records = await dbAll();
  state.desktops = records
    .filter((record) => record.key.startsWith("desktop:"))
    .map((record) => record.value);
}

function pushPermission() {
  return typeof Notification === "undefined" ? "denied" : Notification.permission;
}

// Registers (or refreshes) this phone's push subscription with the relay. The
// relay keeps subscriptions in memory only, so this runs on every connection.
async function syncPush() {
  if (!state.pushEnabled || !pushSupported(window) || pushPermission() !== "granted") return;
  const socket = state.socket;
  if (!socket || socket.readyState !== WebSocket.OPEN || !state.desktop) return;
  try {
    const base = relayHttpBase(state.desktop.relayUrl);
    const response = await fetch(`${base}/push/public-key`, { cache: "no-store" });
    if (!response.ok) throw new Error("public key unavailable");
    const key = base64UrlToBytes((await response.json()).public_key);
    const registration = await navigator.serviceWorker.ready;
    let subscription = await registration.pushManager.getSubscription();
    if (subscription && !sameKey(subscription.options?.applicationServerKey, key)) {
      await subscription.unsubscribe();
      subscription = null;
    }
    subscription ??= await registration.pushManager.subscribe({
      userVisibleOnly: true,
      applicationServerKey: key,
    });
    socketMessage(socket, registerFrame(subscription));
    state.pushHint = "";
  } catch (error) {
    console.warn("Web Push subscription failed", error);
    state.pushHint = "Não foi possível ativar as notificações agora.";
    render();
  }
}

async function enablePush() {
  if (!pushSupported(window)) return;
  // requestPermission must run inside the click gesture, before other awaits.
  const permission = pushPermission() === "default"
    ? await Notification.requestPermission()
    : pushPermission();
  if (permission !== "granted") {
    state.pushHint = "Notificações bloqueadas. Libere nas configurações do navegador.";
    render();
    return;
  }
  state.pushEnabled = true;
  state.pushHint = "";
  await dbPut({ key: "push", value: { enabled: true } });
  render();
  await syncPush();
}

async function disablePush() {
  state.pushEnabled = false;
  state.pushRegistered = false;
  state.pushHint = "";
  await dbPut({ key: "push", value: { enabled: false } });
  try {
    if (state.socket?.readyState === WebSocket.OPEN) socketMessage(state.socket, { type: "unregister_push" });
    const registration = await navigator.serviceWorker.ready;
    await (await registration.pushManager.getSubscription())?.unsubscribe();
  } catch (error) {
    console.warn("Web Push unsubscribe failed", error);
  }
  render();
}

function activateSocket(socket) {
  if (state.socket && state.socket !== socket) state.socket.close();
  state.socket = socket;
  socket.addEventListener("message", (event) => {
    try {
      const frame = JSON.parse(event.data);
      if (frame.type === "envelope") {
        if (frame.from !== state.desktop.id) throw new Error("Identidade do desktop não confere.");
        handleRemoteMessage(state.session.decryptMessage(frame.ciphertext));
      } else if (frame.type === "revoked") {
        state.revoked = true;
        throw new Error(`Dispositivo revogado: ${frame.reason}`);
      } else if (frame.type === "push_registered") {
        state.pushRegistered = true;
      } else if (frame.type === "desktop_disconnected") {
        state.error = "O Orbit desktop foi desconectado do relay.";
        render();
      } else if (frame.type === "error") {
        state.error = `${frame.code}: ${frame.message}`;
        render();
      }
    } catch (error) {
      state.error = error.message || "Não foi possível processar a mensagem do relay.";
      render();
    }
  });
  syncPush();
  socket.addEventListener("close", () => {
    if (state.socket === socket) {
      state.pushRegistered = false;
      state.socket = null;
      state.session = null;
      // Unexpected drop (sleep, network change, relay restart): retry with backoff.
      if (state.desktop && !state.revoked) {
        scheduleReconnect();
      } else {
        render();
      }
    }
  });
}

function handleRemoteMessage(message) {
  switch (message.type) {
    case "workspaces": {
      state.workspaces = message.workspaces ?? [];
      // Link de compartilhamento: abre direto a única aba que o desktop mostra.
      const shared = readOnly() ? state.workspaces.flatMap((workspace) => workspace.sessions ?? []) : [];
      if (shared.length === 1 && state.screen === "home") {
        subscribe(shared[0].id);
      } else {
        render();
      }
      break;
    }
    case "agent_status":
      state.statuses.set(message.session_id, message.status);
      state.activity.set(message.session_id, Date.now());
      render();
      break;
    case "terminal_output":
      consumeOutput(message);
      break;
    case "approval_request":
      state.approvals.set(message.id, message);
      render();
      break;
    case "session_started":
      if (state.starting) openStartedSession(message.session_id);
      break;
    case "error":
      state.error = `${message.code}: ${message.message}`;
      clearStarting();
      render();
      break;
    case "orchestrator_runs": {
      const runs = Array.isArray(message.runs) ? message.runs : [];
      const changed = !state.orchestratorLoaded || JSON.stringify(runs) !== JSON.stringify(state.orchestratorRuns);
      state.orchestratorRuns = runs;
      state.orchestratorLoaded = true;
      if (changed && (state.screen === "home" || state.screen === "graph")) render();
      break;
    }
    case "pong":
      break;
    default:
      break;
  }
}

function consumeOutput(message) {
  if (message.session_id !== state.activeSession) return;
  if (!Number.isSafeInteger(message.seq) || message.seq <= state.lastAck) return;
  if (message.seq > state.lastAck + state.receiveWindow) {
    state.error = "O desktop enviou saída fora da janela de crédito.";
    render();
    return;
  }
  let data;
  try {
    data = message.is_base64 ? decodeBase64(message.data) : message.data;
  } catch {
    state.error = "A saída do terminal chegou corrompida.";
    render();
    return;
  }
  state.activity.set(message.session_id, Date.now());
  state.outputBuffer.set(message.seq, data);
  let consumed = false;
  while (state.outputBuffer.has(state.lastAck + 1)) {
    const next = state.lastAck + 1;
    if (!appendTerminal(state.outputBuffer.get(next))) return;
    state.outputBuffer.delete(next);
    state.lastAck = next;
    consumed = true;
  }
  if (consumed) sendApp({ type: "ack", session_id: state.activeSession, seq: state.lastAck });
}

// Output goes through a terminal emulator at the desktop's size, so redraws, cursor
// moves and spacing come out as the desktop shows them. Chunks are decoded in order
// with a streaming decoder, because a character can be split between two chunks.
function appendTerminal(data) {
  let text = data;
  if (typeof data !== "string") {
    try {
      text = state.decoder.decode(data, { stream: true });
    } catch {
      state.error = "A saída do terminal não está em UTF-8 válido.";
      render();
      return false;
    }
  }
  state.term.feed(text);
  queueTerminalRender();
  return true;
}

function queueTerminalRender() {
  if (state.renderQueued) return;
  state.renderQueued = true;
  requestAnimationFrame(() => {
    state.renderQueued = false;
    const output = $("#terminal-output");
    if (!output) return;
    const stick = output.scrollHeight - output.scrollTop - output.clientHeight < 80;
    output.innerHTML = renderBlocks(state.term.text(), sessionIsRunning());
    if (stick) output.scrollTop = output.scrollHeight;
  });
}

function resetTerminal() {
  state.term = new TerminalScreen();
  state.decoder = new TextDecoder("utf-8", { fatal: true });
}

function subscribe(sessionId) {
  state.returnScreen = state.screen === "project" ? "project" : "home";
  state.activeSession = sessionId;
  state.lastAck = 0;
  resetTerminal();
  state.outputBuffer.clear();
  state.activity.set(sessionId, Date.now());
  setScreen("terminal");
  sendApp({ type: "subscribe", session_id: sessionId, window: 32 });
}

function renderBrand() {
  return `<div class="brand-mark" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" stroke-dasharray="46 10"/><circle cx="12" cy="12" r="2.5" fill="currentColor" stroke="none"/></svg></div>`;
}

function renderPairing() {
  const saved = state.desktops.map((desktop) => `
    <button class="saved-device" data-reconnect="${escapeHtml(desktop.id)}">
      ${icon("monitor")}
      <span class="session-copy"><strong>${escapeHtml(desktop.name)}</strong><small>${escapeHtml(desktop.relayUrl)}</small></span>
      <span class="saved-chevron">${icon("back")}</span>
    </button>`).join("");
  const paste = state.pasteOpen ? `
    <div class="paste-panel">
      <textarea id="pairing-url" class="field mono" rows="3" placeholder="Cole aqui o link de pareamento…" aria-label="Link de pareamento">${escapeHtml(state.pasteValue)}</textarea>
      <button class="button primary wide" id="pair-url" ${state.busy ? "disabled" : ""}>${state.busy ? "Conectando…" : "Conectar"}</button>
      <details class="manual-pair">
        <summary>Inserir dados manualmente</summary>
        <div class="fields">
          <label>Endereço do relay<input id="relay-url" class="field" placeholder="https://relay.exemplo.com" inputmode="url"></label>
          <label>Código<input id="pair-code" class="field mono" placeholder="AB12-CD34"></label>
          <label>Chave pública do desktop (dpk)<input id="desktop-key" class="field mono" placeholder="Base64 URL-safe"></label>
          <label>Segredo do QR (ps)<input id="pair-secret" class="field mono" placeholder="Base64 URL-safe"></label>
          <button class="button wide" id="pair-manual" ${state.busy ? "disabled" : ""}>Parear dispositivo</button>
        </div>
      </details>
    </div>` : "";
  return `
    <section class="pairing-screen">
      ${renderBrand()}
      <h1>Orbit Remoto</h1>
      <p class="lede">${state.scanning ? "Aponte a câmera para o código do Orbit no desktop." : "Escaneie o código mostrado no Orbit do seu desktop."}</p>
      <div class="viewfinder" aria-label="Visor da câmera">
        ${state.scanning ? '<video id="scan-video" playsinline muted></video>' : ""}
        <span class="corner tl"></span><span class="corner tr"></span><span class="corner bl"></span><span class="corner br"></span>
        <span class="scan-line"></span>
      </div>
      ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
      ${state.scanHint ? `<p class="push-hint" role="status">${escapeHtml(state.scanHint)}</p>` : ""}
      <div class="pairing-actions">
        <button class="button primary large wide" id="scan-start" ${state.busy ? "disabled" : ""}>${icon("scan")} ${state.scanning ? "Parar câmera" : "Escanear código"}</button>
        <button class="button large wide" id="photo-scan" ${state.busy ? "disabled" : ""}>${icon("scan")} Tirar foto do QR</button>
        <input id="photo-input" type="file" accept="image/*" capture="environment" hidden>
        ${state.pasteOpen ? "" : '<button class="text-button" id="paste-toggle">Colar link de pareamento</button>'}
      </div>
      ${paste}
      ${saved ? `<div class="saved-list"><p class="label">Dispositivos pareados</p>${saved}</div>` : ""}
      <p class="crypto-note">${icon("lock", "icon-sm")} Criptografado de ponta a ponta</p>
    </section>`;
}

function connected() {
  return Boolean(state.socket?.readyState === WebSocket.OPEN);
}

function attentionItems(rows) {
  const items = rows.filter((row) => row.info.attention).map((row) => ({ id: row.id, title: row.title }));
  for (const approval of state.approvals.values()) {
    if (!items.some((item) => item.id === approval.session_id)) {
      items.push({ id: approval.session_id, title: approval.summary });
    }
  }
  return items;
}

function renderSessionRow(row, { showFolder = true } = {}) {
  const tone = row.info.tone === "muted" ? "" : row.info.tone;
  const when = row.at ? relativeTime(row.at) : "";
  const status = row.info.label.toLowerCase();
  const detail = showFolder && row.folder ? `${row.folder} · ${status}` : status;
  return `<button class="session-row" data-session="${escapeHtml(row.id)}">
    <span class="dot ${tone} ${row.status === "running" ? "pulse" : ""}"></span>
    <span class="session-copy"><strong>${escapeHtml(row.title)}</strong><small>${escapeHtml(detail)}</small></span>
    ${when ? `<time>${escapeHtml(when)}</time>` : ""}
  </button>`;
}

function renderProjectRow(project) {
  const when = project.at ? relativeTime(project.at) : "";
  const summary = projectSummary(project);
  return `<button class="session-row project-row" data-project="${escapeHtml(project.id)}" aria-label="${escapeHtml(`${project.name} · ${summary}`)}">
    <span class="dot ${project.tone} ${project.running && !project.attention ? "pulse" : ""}"></span>
    <span class="session-copy"><strong>${escapeHtml(project.name)}</strong><small>${escapeHtml(summary)}</small></span>
    ${when ? `<time>${escapeHtml(when)}</time>` : ""}
    <span class="saved-chevron">${icon("back", "icon-sm")}</span>
  </button>`;
}

function renderViewToggle() {
  const option = (mode, label) => `<button class="seg-option${state.sessionView === mode ? " active" : ""}" data-view="${mode}" aria-pressed="${state.sessionView === mode}">${label}</button>`;
  return `<div class="seg" role="group" aria-label="Mostrar terminais">${option("projects", "Por projeto")}${option("all", "Todos")}</div>`;
}

// Início: terminals grouped by project (default) or one flat list.
function renderSessionsSection(rows) {
  if (readOnly()) {
    const body = rows.length
      ? rows.map((row) => renderSessionRow(row)).join("")
      : '<p class="empty-note">O compartilhamento terminou ou a aba foi fechada no computador.</p>';
    return `<section class="section"><p class="label">Sessões</p>${body}</section>`;
  }
  const projects = groupByProject(state.workspaces, state.statuses, state.activity);
  if (!projects.length) {
    return '<section class="section"><p class="label">Projetos</p><p class="empty-note">Nenhum projeto aberto no computador.</p></section>';
  }
  if (state.sessionView === "all") {
    const body = rows.length
      ? rows.map((row) => renderSessionRow(row)).join("")
      : '<p class="empty-note">Nenhum terminal aberto. Abra um projeto para iniciar um.</p>';
    return `<section class="section" id="sessions-section">
      <div class="section-head"><p class="label">Terminais</p>${renderViewToggle()}</div>
      ${body}
    </section>`;
  }
  return `<section class="section" id="sessions-section">
    <div class="section-head"><p class="label">Projetos</p>${renderViewToggle()}</div>
    ${projects.map(renderProjectRow).join("")}
  </section>`;
}

function renderStartActions(workspaceId) {
  const busy = Boolean(state.starting) || !connected();
  const label = state.starting?.kind === "terminal" ? "Abrindo…" : "Novo terminal";
  return `<div class="start-actions">
    <button class="button" data-start-terminal="${escapeHtml(workspaceId)}" ${busy ? "disabled" : ""}>${icon("terminal")} ${label}</button>
    <button class="button" data-start-agent="${escapeHtml(workspaceId)}" ${busy ? "disabled" : ""}>${icon("bot")} Novo agente</button>
  </div>`;
}

// Pede ao computador uma aba nova e abre ela quando chegar o session_started.
function startSession(kind, payload) {
  clearStarting();
  state.error = "";
  const timer = setTimeout(() => {
    // Computador sem session_started (versão antiga): só atualiza a lista.
    clearStarting();
    sendApp({ type: "list_workspaces" });
    render();
  }, START_TIMEOUT_MS);
  state.starting = { kind, workspaceId: payload.workspace_id, timer };
  sendApp(payload);
  render();
}

function clearStarting() {
  if (state.starting?.timer) clearTimeout(state.starting.timer);
  state.starting = null;
}

function openStartedSession(sessionId) {
  const workspaceId = state.starting?.workspaceId ?? null;
  clearStarting();
  const known = state.workspaces.some((workspace) => (workspace.sessions ?? []).some((item) => item.id === sessionId));
  if (!known) sendApp({ type: "list_workspaces" });
  if (workspaceId) {
    state.projectId = workspaceId;
    state.screen = "project";
  }
  subscribe(sessionId);
}

function renderProject() {
  const project = groupByProject(state.workspaces, state.statuses, state.activity)
    .find((item) => item.id === state.projectId);
  const workspace = state.workspaces.find((item) => String(item.id) === state.projectId);
  const name = project?.name ?? workspace?.name ?? "Projeto";
  const path = project?.path ?? workspace?.path ?? "";
  const body = project?.rows.length
    ? project.rows.map((row) => renderSessionRow(row, { showFolder: false })).join("")
    : `<p class="empty-note">${workspace ? "Nenhum terminal aberto neste projeto." : "Este projeto foi fechado no computador."}</p>`;
  return `<main class="page project-page">
    <header class="project-head">
      <button class="icon-button" data-screen="home" aria-label="Voltar">${icon("back")}</button>
      <div class="term-title"><strong class="project-title">${escapeHtml(name)}</strong>${path ? `<small class="mono">${escapeHtml(path)}</small>` : ""}</div>
    </header>
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    ${workspace ? renderStartActions(state.projectId) : ""}
    <section class="section">
      <p class="label">${project?.rows.length ? `${project.rows.length} ${project.rows.length === 1 ? "terminal" : "terminais"}` : "Terminais"}</p>
      ${body}
    </section>
  </main>
  ${renderNav("home")}`;
}

function renderHome() {
  const rows = flattenSessions(state.workspaces, state.statuses, state.activity);
  const items = attentionItems(rows);
  const attention = items.length ? `
    <section class="attention" aria-label="Precisa de você">
      <div class="copy"><strong>Precisa de você</strong><small>${items.length > 1 ? `${items.length} itens · ` : ""}${escapeHtml(items[0].title)}</small></div>
      <button class="button primary" data-review="${escapeHtml(items[0].id)}">Revisar</button>
    </section>` : "";
  return `<main class="page">
    <header class="page-head">
      <div><h1>Orbit</h1><p class="device-line"><span class="dot ${connected() ? "ok" : ""} ${state.reconnecting ? "pulse" : ""}"></span>${escapeHtml(state.desktop?.name ?? "Desconectado")}${connected() ? "" : ` · ${escapeHtml(connectionStatus().toLowerCase())}`}</p></div>
      <button class="icon-button" data-action="refresh" aria-label="Atualizar lista">${icon("refresh")}</button>
    </header>
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    ${attention}
    ${renderSessionsSection(rows)}
    ${readOnly() ? "" : renderOrchestratorSection()}
  </main>
  ${renderNav("home")}`;
}

function renderRunRow(run) {
  const info = runStatusInfo(run);
  const { done, total } = runProgress(run);
  const tone = info.tone === "muted" ? "" : info.tone;
  const when = relativeTime(Date.parse(run.started_at));
  return `<button class="session-row run-row" data-run="${escapeHtml(run.id)}" aria-label="${escapeHtml(`${run.task} · ${info.label}`)}">
    <span class="dot ${tone} ${info.running ? "pulse" : ""}"></span>
    <span class="session-copy"><strong>${escapeHtml(run.task || run.id)}</strong><small>${escapeHtml(run.provider)} · ${done} de ${total}</small></span>
    ${when ? `<time>${escapeHtml(when)}</time>` : ""}
  </button>`;
}

function renderOrchestratorSection() {
  const runs = state.orchestratorRuns;
  const visible = state.runsExpanded ? runs : runs.slice(0, HOME_RUNS);
  const more = runs.length > HOME_RUNS
    ? `<button class="text-button more-button" data-action="runs-more">${state.runsExpanded ? "Mostrar menos" : `Ver todas (${runs.length})`}</button>`
    : "";
  return `<section class="section" id="orchestrator-section">
    <p class="label">Orquestrador</p>
    ${visible.length ? visible.map(renderRunRow).join("") + more : '<p class="empty-note">Nenhuma execução do Orquestrador ainda.</p>'}
  </section>`;
}

function edgePath(from, to) {
  const half = GRAPH.nodeHeight / 2;
  const x1 = from.x + GRAPH.nodeWidth;
  const y1 = from.y + half;
  const x2 = to.x;
  const y2 = to.y + half;
  const bend = Math.max(12, (x2 - x1) / 2);
  return `M${x1} ${y1} C${x1 + bend} ${y1} ${x2 - bend} ${y2} ${x2} ${y2}`;
}

function renderGraphDetail(graph) {
  const node = graph.nodes.find((item) => item.id === state.graphNode);
  if (!node) return "";
  const info = subtaskStateInfo(node.state);
  const titles = new Map(graph.nodes.map((item) => [item.id, item.fullTitle]));
  const deps = node.dependsOn.length ? node.dependsOn.map((id) => titles.get(id) ?? id).join(", ") : "Nenhuma";
  return `<section class="node-detail" id="node-detail" aria-label="Detalhe da subtarefa">
    <div class="node-detail-head"><p class="label">Subtarefa</p><button class="icon-button" data-action="node-close" aria-label="Fechar detalhe">${icon("x", "icon-sm")}</button></div>
    <strong class="node-detail-title">${escapeHtml(node.fullTitle)}</strong>
    <dl class="node-facts">
      <div><dt>Estado</dt><dd><span class="dot ${info.tone === "muted" ? "" : info.tone}"></span>${escapeHtml(info.label)}</dd></div>
      <div><dt>Nível</dt><dd>${escapeHtml(tierLabel(node.tier) || "—")}</dd></div>
      <div><dt>Depende de</dt><dd>${escapeHtml(deps)}</dd></div>
    </dl>
  </section>`;
}

function renderGraph() {
  const run = state.orchestratorRuns.find((item) => item.id === state.graphRunId);
  const head = (title, meta) => `<header class="term-head graph-head">
      <button class="icon-button" data-screen="home" aria-label="Voltar">${icon("back")}</button>
      <div class="term-title"><strong class="graph-task">${escapeHtml(title)}</strong>${meta}</div>
    </header>`;
  if (!run) {
    return `<div class="graph-screen">${head("Orquestrador", "")}<p class="empty-note graph-empty">${state.orchestratorLoaded ? "Execução não encontrada." : "Carregando…"}</p></div>`;
  }
  const info = runStatusInfo(run);
  const { done, total } = runProgress(run);
  const graph = layoutGraph(run.subtasks);
  const byId = new Map(graph.nodes.map((node) => [node.id, node]));
  const selected = state.graphNode;
  const edges = graph.edges.map((edge) => {
    const active = selected && (edge.from === selected || edge.to === selected);
    return `<path class="graph-edge${active ? " active" : ""}" data-edge="${escapeHtml(`${edge.from}>${edge.to}`)}" d="${edgePath(byId.get(edge.from), byId.get(edge.to))}"/>`;
  }).join("");
  const nodes = graph.nodes.map((node) => {
    const tone = subtaskStateInfo(node.state).tone;
    return `<button class="graph-node${node.id === selected ? " selected" : ""}${node.state === "skipped" ? " skipped" : ""}" data-node="${escapeHtml(node.id)}" style="left:${node.x}px;top:${node.y}px;width:${GRAPH.nodeWidth}px;height:${GRAPH.nodeHeight}px" aria-pressed="${node.id === selected}" aria-label="${escapeHtml(`${node.fullTitle} · ${subtaskStateInfo(node.state).label}`)}">
      <span class="dot ${tone === "muted" ? "" : tone} ${node.state === "running" ? "pulse" : ""}"></span><span class="graph-node-title">${escapeHtml(node.title)}</span>
    </button>`;
  }).join("");
  const meta = `<small><span class="dot ${info.tone === "muted" ? "" : info.tone}"></span>${escapeHtml(run.provider)} · ${done} de ${total} · ${escapeHtml(info.label.toLowerCase())}</small>`;
  return `<div class="graph-screen">
    ${head(run.task || run.id, meta)}
    ${state.error ? `<p class="notice" style="margin:0 20px 8px">${escapeHtml(state.error)}</p>` : ""}
    <p class="label graph-label">Subtarefas</p>
    ${graph.nodes.length ? `<div class="graph-scroll" id="graph-scroll"><div class="graph-pad"><div class="graph-canvas" id="graph-canvas" style="width:${graph.width}px;height:${graph.height}px">
      <svg class="graph-edges" width="${graph.width}" height="${graph.height}" viewBox="0 0 ${graph.width} ${graph.height}" aria-hidden="true">${edges}</svg>
      ${nodes}
    </div></div></div>` : '<p class="empty-note graph-empty">Esta execução não tem subtarefas.</p>'}
    ${renderGraphDetail(graph)}
  </div>`;
}

const orchestratorPoll = { timer: null };

function requestOrchestratorRuns() {
  if (!connected() || !state.session || !state.desktop) return;
  try {
    sendApp({ type: "list_orchestrator_runs", limit: ORCHESTRATOR_LIMIT });
  } catch (error) {
    console.warn("list_orchestrator_runs failed", error);
  }
}

// Polls the run list only while Início or the graph is on screen.
function readOnly() {
  return Boolean(state.desktop?.readOnly);
}

function syncOrchestratorPolling() {
  const wanted = (state.screen === "home" || state.screen === "graph")
    && !readOnly()
    && connected()
    && document.visibilityState !== "hidden";
  if (wanted && !orchestratorPoll.timer) {
    // Deferred so hello/list_workspaces from the connect path go first.
    setTimeout(requestOrchestratorRuns, 0);
    orchestratorPoll.timer = setInterval(requestOrchestratorRuns, ORCHESTRATOR_POLL_MS);
  } else if (!wanted && orchestratorPoll.timer) {
    clearInterval(orchestratorPoll.timer);
    orchestratorPoll.timer = null;
  }
}

function connectionStatus() {
  return connectionLabel({ connected: connected(), reconnecting: state.reconnecting, revoked: state.revoked });
}

function renderDesktopRow(desktop) {
  const current = state.desktop?.id === desktop.id;
  const status = current ? connectionStatus() : hostName(desktop.relayUrl);
  let action;
  if (state.forgetPending === desktop.id) {
    action = `<button class="text-button" data-forget-cancel="${escapeHtml(desktop.id)}">Cancelar</button><button class="text-button danger" data-forget-confirm="${escapeHtml(desktop.id)}">Esquecer</button>`;
  } else if (current && (connected() || state.reconnecting)) {
    action = `<button class="text-button" data-forget="${escapeHtml(desktop.id)}">Esquecer</button>`;
  } else {
    action = `<button class="text-button accent" data-switch="${escapeHtml(desktop.id)}" ${state.busy ? "disabled" : ""}>Conectar</button><button class="text-button" data-forget="${escapeHtml(desktop.id)}">Esquecer</button>`;
  }
  const safety = safetyLine(desktopSafetyNumber(desktop), desktop.verifiedSafety);
  const safetyButton = safety.text
    ? `<button class="safety-line mono${safety.verified ? " ok" : ""}" data-safety="${escapeHtml(desktop.id)}" aria-expanded="${state.safetyOpen === desktop.id}">${escapeHtml(safety.text)}</button>`
    : "";
  const nameButton = `<button class="name-button" data-rename="${escapeHtml(desktop.id)}" aria-label="Renomear ${escapeHtml(desktop.name)}">${escapeHtml(desktop.name)}</button>`;
  const row = `<div class="setting-row">${icon("monitor")}<span class="session-copy">${nameButton}<small>${escapeHtml(status)}</small>${safetyButton}</span>${current ? `<span class="dot ${connected() ? "ok" : ""} ${state.reconnecting ? "pulse" : ""}"></span>` : ""}${action}</div>`;
  if (state.renamePending === desktop.id) {
    return `${row}<form class="rename-form" data-rename-form="${escapeHtml(desktop.id)}"><input class="field" name="name" maxlength="40" autocomplete="off" enterkeyhint="done" aria-label="Nome do computador" value="${escapeHtml(desktop.name)}"><div class="safety-actions"><button type="button" class="text-button" data-rename-cancel>Cancelar</button><button class="text-button accent">Salvar</button></div></form>`;
  }
  if (state.safetyOpen !== desktop.id || !safety.text) return row;
  return `${row}<div class="safety-check"><p>Abra Configurações &gt; Remoto no computador. O número de segurança deste celular precisa ser igual a este.</p><div class="safety-actions"><button class="text-button" data-safety-mismatch="${escapeHtml(desktop.id)}">Não confere</button><button class="text-button accent" data-safety-ok="${escapeHtml(desktop.id)}">Confere</button></div></div>`;
}

function renderPushControl() {
  if (!pushSupported(window)) return "";
  const hint = state.pushHint ? `<small class="push-hint">${escapeHtml(state.pushHint)}</small>` : "";
  const control = state.pushEnabled
    ? `<button class="text-button accent" data-action="push-disable" aria-pressed="true">Notificações ativas</button>`
    : `<button class="text-button accent" data-action="push-enable" aria-pressed="false">Ativar notificações</button>`;
  return `<div class="setting-row">${icon("bell")}<span class="session-copy"><strong>Notificações</strong><small>Avisa quando um agente precisar de você.</small>${hint}</span>${control}</div>`;
}

function renderSettings() {
  return `<main class="page">
    <header class="page-head"><div><h1>Ajustes</h1></div></header>
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    <section class="section">
      <p class="label">Computadores</p>
      ${state.desktops.map(renderDesktopRow).join("")}
      <div class="setting-row">${icon("link")}<span class="session-copy"><strong>Parear outro computador</strong></span><button class="text-button accent" data-action="pair">Abrir</button></div>
    </section>
    <section class="section"><p class="label">Preferências</p>${renderPushControl()}</section>
  </main>
  ${renderNav("settings")}`;
}

function renderBlocks(text, live) {
  const blocks = parseBlocks(text);
  return blocks.map((block, index) => {
    const last = index === blocks.length - 1;
    const running = live && last && !block.failed;
    const meta = block.failed ? `exit ${block.exit}` : running ? "executando" : "";
    const output = block.output.join("\n");
    return `<div class="block${block.failed ? " failed" : ""}${running ? " live" : ""}">${block.command ? `<div class="block-cmd">${escapeHtml(block.command)}</div>` : ""}${output ? `<div class="block-out">${escapeHtml(output)}</div>` : ""}${meta ? `<div class="block-meta">${escapeHtml(meta)}</div>` : ""}</div>`;
  }).join("");
}

function sessionIsRunning() {
  return (state.statuses.get(state.activeSession)
    ?? state.workspaces.flatMap((workspace) => workspace.sessions ?? []).find((item) => item.id === state.activeSession)?.status) === "running";
}

function renderTerminal() {
  const current = state.workspaces.flatMap((workspace) => workspace.sessions ?? []).find((item) => item.id === state.activeSession);
  const status = statusInfo(state.statuses.get(state.activeSession) ?? current?.status);
  const keys = [["Esc", "Esc"], ["Tab", "Tab"], ["Ctrl C", "Ctrl C"], ["↑", "arrow-up"], ["↓", "arrow-down"]];
  const keyLabel = { "↑": "Seta para cima", "↓": "Seta para baixo" };
  return `<div class="term">
    <header class="term-head">
      <button class="icon-button" data-screen="${state.returnScreen}" aria-label="Voltar">${icon("back")}</button>
      <div class="term-title"><strong>${escapeHtml(current?.title ?? "Terminal")}</strong><small><span class="dot ${status.tone === "muted" ? "" : status.tone}"></span>${escapeHtml(connected() ? status.label : "Offline")}</small></div>
      <button class="icon-button" data-action="menu" aria-label="Mais opções" aria-expanded="${state.menuOpen}">${icon("ellipsis")}</button>
    </header>
    ${state.menuOpen ? `<div class="approval-overlay" data-action="menu-close"><div class="approval-sheet" role="menu"><button class="text-button wide" role="menuitem" data-action="clear">Limpar tela</button><button class="text-button wide" role="menuitem" data-screen="home">Voltar ao início</button></div></div>` : ""}
    <div class="terminal-output" id="terminal-output" role="log" aria-label="Saída do terminal">${renderBlocks(state.term.text(), sessionIsRunning())}</div>
    ${state.error ? `<p class="notice" style="margin:0 20px 8px">${escapeHtml(state.error)}</p>` : ""}
    ${readOnly() ? `<div class="term-dock"><p class="empty-note" style="margin:0">Só leitura: esta aba foi compartilhada com você.</p></div>` : `<div class="term-dock">
      <div class="key-strip">
        ${keys.map(([key, glyph]) => `<button class="key-button" data-key="${key}" aria-label="Enviar ${keyLabel[key] ?? key}">${glyph.startsWith("arrow") ? icon(glyph) : key}</button>`).join("")}
      </div>
      <form class="composer" id="terminal-form"><span class="prompt-mark" aria-hidden="true">$</span><input id="terminal-input" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" enterkeyhint="send" placeholder="Enviar comando…" aria-label="Comando do terminal"><button class="send-button" aria-label="Enviar">${icon("send")}</button></form>
    </div>`}
  </div>`;
}

function renderNewAgent() {
  const selected = state.agentWorkspace ?? state.projectId;
  const workspaceOptions = state.workspaces.map((workspace) =>
    `<option value="${escapeHtml(workspace.id)}" ${String(workspace.id) === selected ? "selected" : ""}>${escapeHtml(workspace.name)}</option>`).join("");
  const starting = state.starting?.kind === "agent";
  return `<main class="page">
    <header class="page-head"><div><h1>Agentes</h1><p class="device-line"><span class="dot ${connected() ? "ok" : ""}"></span>${escapeHtml(state.desktop?.name ?? "Desconectado")}</p></div></header>
    <form class="agent-form" id="agent-form">
      ${state.error ? `<p class="notice">${escapeHtml(state.error)}</p>` : ""}
      <label>Projeto<select class="field" id="agent-workspace" required>${workspaceOptions}</select></label>
      <label>O que você quer fazer? (opcional)<textarea class="field prompt-field" id="agent-prompt" placeholder="Descreva a tarefa, ou deixe em branco para só abrir o agente…"></textarea></label>
      <label>Provedor<select class="field" id="agent-provider"><option value="">Automático</option><option value="claude">Claude</option><option value="codex">Codex</option><option value="gemini">Gemini</option><option value="agy">Antigravity</option></select></label>
      <button class="button primary large wide" type="submit" ${starting || !connected() ? "disabled" : ""}>${icon("plus")} ${starting ? "Iniciando…" : "Iniciar agente"}</button>
    </form>
  </main>
  ${renderNav("new-agent")}`;
}

function renderNav(active) {
  const item = (screen, name, label) => `<button class="tab-item ${active === screen ? "active" : ""}" data-screen="${screen}" ${active === screen ? 'aria-current="page"' : ""}>${icon(name)}<span>${label}</span></button>`;
  return `<nav class="tab-bar" aria-label="Navegação principal"><div>
    ${item("home", "home", "Início")}${readOnly() ? "" : item("new-agent", "bot", "Agentes")}${item("settings", "sliders", "Ajustes")}
  </div></nav>`;
}

function renderApprovals() {
  return `<div class="approval-sheet"><p class="label">Precisa de você</p>${Array.from(state.approvals.values()).map((approval) => `
    <article class="approval-item" data-approval="${escapeHtml(approval.id)}">
      <p>${escapeHtml(approval.summary)}</p>
      <div class="decision-actions">
        <button class="button primary" data-approve="${escapeHtml(approval.id)}">${icon("check")} Aprovar</button>
        <button class="button" data-reject="${escapeHtml(approval.id)}">${icon("x")} Rejeitar</button>
      </div>
    </article>`).join("")}</div>`;
}

function render() {
  let content;
  if (state.screen === "pairing") {
    content = renderPairing();
  } else if (state.screen === "terminal") {
    content = renderTerminal();
  } else if (state.screen === "new-agent") {
    content = renderNewAgent();
  } else if (state.screen === "settings") {
    content = renderSettings();
  } else if (state.screen === "graph") {
    content = renderGraph();
  } else if (state.screen === "project") {
    content = renderProject();
  } else {
    content = renderHome();
  }
  const approvalOverlay = state.screen !== "pairing" && state.approvals.size
    ? `<div class="approval-overlay" role="dialog" aria-modal="true" aria-label="Aprovação pendente">${renderApprovals()}</div>`
    : "";
  const graphScroll = $("#graph-scroll")?.scrollLeft ?? 0;
  // Status updates re-render the whole screen: keep a half-typed name.
  const renameInput = $(".rename-form input");
  const renameDraft = renameInput
    ? { id: renameInput.form.dataset.renameForm, value: renameInput.value, focused: document.activeElement === renameInput }
    : null;
  app.innerHTML = content + approvalOverlay;
  bindEvents();
  const restored = $(".rename-form input");
  if (restored && renameDraft && restored.form.dataset.renameForm === renameDraft.id) {
    restored.value = renameDraft.value;
    if (renameDraft.focused) restored.focus();
  }
  attachScan();
  const output = $("#terminal-output");
  if (output) output.scrollTop = output.scrollHeight;
  const scroller = $("#graph-scroll");
  if (scroller) scroller.scrollLeft = graphScroll;
  syncOrchestratorPolling();
}

const scanner = { stream: null, timer: null, canvas: null, busy: false };

function cameraSupported() {
  return Boolean(navigator.mediaDevices?.getUserMedia);
}

/** Decodes a QR code from pixels with jsQR (works on every browser, including iOS Safari). */
function decodeQrPixels(source, width, height, maxSide = 800) {
  if (!width || !height || !window.jsQR) return null;
  const scale = Math.min(1, maxSide / Math.max(width, height));
  const w = Math.round(width * scale);
  const h = Math.round(height * scale);
  const canvas = scanner.canvas ?? (scanner.canvas = document.createElement("canvas"));
  canvas.width = w;
  canvas.height = h;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  context.drawImage(source, 0, 0, w, h);
  const { data } = context.getImageData(0, 0, w, h);
  return window.jsQR(data, w, h)?.data ?? null;
}

/** Turns a decoded QR text into a pairing attempt. Returns false when the text is not an Orbit code. */
async function handleQrText(text) {
  const url = extractPairingUrl(text);
  if (!url) return false;
  stopScan();
  const pairing = parsePairingUrl(url);
  if (!pairing.pairingSecret) throw new Error("A URL do QR precisa incluir o segredo ps.");
  state.pasteValue = url;
  await connectPairing(pairing);
  return true;
}

function stopScan(rerender = false) {
  clearInterval(scanner.timer);
  scanner.timer = null;
  scanner.stream?.getTracks().forEach((track) => track.stop());
  scanner.stream = null;
  const was = state.scanning;
  state.scanning = false;
  if (rerender && was) render();
}

async function startScan() {
  state.error = "";
  state.scanHint = "";
  if (!cameraSupported()) {
    state.pasteOpen = true;
    state.scanHint = "Este navegador não tem acesso à câmera. Tire uma foto do QR ou cole o link.";
    render();
    return;
  }
  try {
    scanner.stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: "environment" }, audio: false });
    state.scanning = true;
    render();
    scanner.timer = setInterval(scanTick, 300);
  } catch {
    stopScan();
    state.pasteOpen = true;
    state.scanHint = "Não foi possível usar a câmera. Cole o link de pareamento.";
    render();
  }
}

/** Reads the QR from a photo taken with the phone camera (or picked from the gallery). */
async function scanPhoto(file) {
  state.error = "";
  state.scanHint = "";
  const url = URL.createObjectURL(file);
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    const text = decodeQrPixels(image, image.naturalWidth, image.naturalHeight, 1280);
    if (!text) {
      setError("Não encontrei um QR Code nessa foto. Tente de mais perto e com boa luz.");
    } else if (!(await handleQrText(text))) {
      setError("Esse QR não é de pareamento do Orbit.");
    }
  } catch (error) {
    setError(error.message || "Não consegui ler essa foto.");
  } finally {
    URL.revokeObjectURL(url);
  }
}

function attachScan() {
  const video = $("#scan-video");
  if (!video || !scanner.stream) return;
  video.srcObject = scanner.stream;
  video.play().catch(() => {});
}

async function scanTick() {
  const video = $("#scan-video");
  if (scanner.busy || !video || video.readyState < 2) return;
  scanner.busy = true;
  try {
    const text = decodeQrPixels(video, video.videoWidth, video.videoHeight);
    if (text) await handleQrText(text);
  } catch (error) {
    stopScan();
    setError(error.message);
  } finally {
    scanner.busy = false;
  }
}

function bindEvents() {
  $("#scan-start")?.addEventListener("click", () => (state.scanning ? stopScan(true) : startScan()));
  $("#photo-scan")?.addEventListener("click", () => $("#photo-input")?.click());
  $("#photo-input")?.addEventListener("change", (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (file) scanPhoto(file);
  });
  $("#paste-toggle")?.addEventListener("click", () => { state.pasteOpen = true; state.scanHint = ""; render(); $("#pairing-url")?.focus(); });
  $("#pairing-url")?.addEventListener("input", (event) => { state.pasteValue = event.target.value; });
  $("#pair-url")?.addEventListener("click", async () => {
    try {
      const pairing = parsePairingUrl($("#pairing-url").value);
      if (!pairing.pairingSecret) throw new Error("A URL do QR precisa incluir o segredo ps.");
      await connectPairing(pairing);
    } catch (error) { setError(error.message); }
  });
  $("#pair-manual")?.addEventListener("click", async () => {
    try {
      const relayUrl = $("#relay-url").value.trim();
      const desktopPublic = $("#desktop-key").value.trim();
      const code = $("#pair-code").value.trim();
      if (!relayUrl || !desktopPublic || !code) throw new Error("Informe endereço do relay, código e chave pública.");
      const desktopKey = decodeBase64(desktopPublic);
      if (desktopKey.length !== 32) throw new Error("A chave pública precisa ter 32 bytes.");
      const pairingSecret = $("#pair-secret").value.trim();
      if (!pairingSecret) throw new Error("Informe também o segredo ps incluído no QR Code.");
      if (decodeBase64(pairingSecret).length !== 32) throw new Error("O segredo precisa ter 32 bytes.");
      await connectPairing({
        relayUrl,
        code,
        desktopPublic,
        pairingSecret,
        desktopId: identityId(desktopKey),
      });
    } catch (error) { setError(error.message); }
  });
  app.querySelectorAll("[data-reconnect]").forEach((button) => {
    button.addEventListener("click", () => {
      const desktop = state.desktops.find((item) => item.id === button.dataset.reconnect);
      if (desktop) reconnectDesktop(desktop);
    });
  });
  app.querySelectorAll("[data-switch]").forEach((button) => {
    button.addEventListener("click", () => {
      const desktop = state.desktops.find((item) => item.id === button.dataset.switch);
      if (desktop) switchDesktop(desktop);
    });
  });
  app.querySelectorAll("[data-forget]").forEach((button) => {
    button.addEventListener("click", () => { state.forgetPending = button.dataset.forget; render(); });
  });
  app.querySelectorAll("[data-rename]").forEach((button) => {
    button.addEventListener("click", () => {
      state.renamePending = button.dataset.rename;
      state.safetyOpen = null;
      render();
      const input = app.querySelector(".rename-form input");
      input?.focus();
      input?.select();
    });
  });
  app.querySelectorAll("[data-rename-cancel]").forEach((button) => {
    button.addEventListener("click", () => { state.renamePending = null; render(); });
  });
  app.querySelectorAll("[data-rename-form]").forEach((form) => {
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      const value = new FormData(form).get("name");
      renameDesktop(form.dataset.renameForm, value).then(render, (error) => setError(error.message));
    });
  });
  app.querySelectorAll("[data-safety]").forEach((button) => {
    button.addEventListener("click", () => {
      state.safetyOpen = state.safetyOpen === button.dataset.safety ? null : button.dataset.safety;
      render();
    });
  });
  app.querySelectorAll("[data-safety-ok]").forEach((button) => {
    button.addEventListener("click", () => {
      markSafetyChecked(button.dataset.safetyOk).then(render, (error) => setError(error.message));
    });
  });
  app.querySelectorAll("[data-safety-mismatch]").forEach((button) => {
    button.addEventListener("click", () => {
      state.safetyOpen = null;
      setError("Os números não conferem. Esqueça este computador e pareie de novo pelo QR do Orbit.");
    });
  });
  app.querySelectorAll("[data-forget-cancel]").forEach((button) => {
    button.addEventListener("click", () => { state.forgetPending = null; render(); });
  });
  app.querySelectorAll("[data-forget-confirm]").forEach((button) => {
    button.addEventListener("click", () => {
      forgetDesktop(button.dataset.forgetConfirm).catch((error) => setError(error.message));
    });
  });
  app.querySelectorAll("[data-review]").forEach((button) => {
    button.addEventListener("click", () => subscribe(button.dataset.review));
  });
  app.querySelectorAll('[data-action="menu"]').forEach((button) => {
    button.addEventListener("click", () => { state.menuOpen = true; render(); });
  });
  app.querySelectorAll('[data-action="menu-close"]').forEach((overlay) => {
    overlay.addEventListener("click", (event) => {
      if (event.target !== overlay) return;
      state.menuOpen = false;
      render();
    });
  });
  app.querySelectorAll('[data-action="clear"]').forEach((button) => {
    button.addEventListener("click", () => { state.term.clearHistory(); state.menuOpen = false; render(); });
  });
  app.querySelectorAll("[data-project]").forEach((button) => {
    button.addEventListener("click", () => {
      state.projectId = button.dataset.project;
      setScreen("project");
      window.scrollTo(0, 0);
    });
  });
  app.querySelectorAll("[data-start-terminal]").forEach((button) => {
    button.addEventListener("click", () => startSession("terminal", { type: "start_terminal", workspace_id: button.dataset.startTerminal }));
  });
  app.querySelectorAll("[data-start-agent]").forEach((button) => {
    button.addEventListener("click", () => {
      state.agentWorkspace = button.dataset.startAgent;
      setScreen("new-agent");
      window.scrollTo(0, 0);
    });
  });
  app.querySelectorAll("[data-view]").forEach((button) => {
    button.addEventListener("click", () => {
      saveSessionView(button.dataset.view);
      render();
    });
  });
  app.querySelectorAll("[data-session]").forEach((button) => {
    button.addEventListener("click", () => subscribe(button.dataset.session));
  });
  app.querySelectorAll("[data-screen]").forEach((button) => {
    button.addEventListener("click", () => setScreen(button.dataset.screen));
  });
  app.querySelectorAll("[data-run]").forEach((button) => {
    button.addEventListener("click", () => {
      state.graphRunId = button.dataset.run;
      state.graphNode = null;
      setScreen("graph");
      window.scrollTo(0, 0);
    });
  });
  app.querySelectorAll("[data-node]").forEach((button) => {
    button.addEventListener("click", () => {
      state.graphNode = state.graphNode === button.dataset.node ? null : button.dataset.node;
      render();
      if (state.graphNode) $("#node-detail")?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    });
  });
  app.querySelectorAll('[data-action="node-close"]').forEach((button) => {
    button.addEventListener("click", () => { state.graphNode = null; render(); });
  });
  app.querySelectorAll('[data-action="runs-more"]').forEach((button) => {
    button.addEventListener("click", () => { state.runsExpanded = !state.runsExpanded; render(); });
  });
  app.querySelectorAll('[data-action="pair"]').forEach((button) => {
    button.addEventListener("click", () => setScreen("pairing"));
  });
  app.querySelectorAll('[data-action="push-enable"]').forEach((button) => {
    button.addEventListener("click", () => enablePush());
  });
  app.querySelectorAll('[data-action="push-disable"]').forEach((button) => {
    button.addEventListener("click", () => disablePush());
  });
  app.querySelectorAll('[data-action="refresh"]').forEach((button) => {
    button.addEventListener("click", () => sendApp({ type: "list_workspaces" }));
  });
  app.querySelectorAll("[data-approve]").forEach((button) => {
    button.addEventListener("click", () => decideApproval(button.dataset.approve, true));
  });
  app.querySelectorAll("[data-reject]").forEach((button) => {
    button.addEventListener("click", () => decideApproval(button.dataset.reject, false));
  });
  $("#terminal-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const input = $("#terminal-input");
    if (!input.value) return;
    // Text and Enter go as separate writes: TUIs in raw mode (e.g. Claude Code)
    // treat a single chunk ending in "\n" as a paste and never submit it, and
    // Enter is "\r" there, not "\n".
    const sessionId = state.activeSession;
    sendApp({ type: "input", session_id: sessionId, data: input.value });
    setTimeout(() => sendApp({ type: "input", session_id: sessionId, data: "\r" }), 60);
    input.value = "";
  });
  app.querySelectorAll("[data-key]").forEach((button) => {
    button.addEventListener("click", () => {
      sendApp({ type: "input", session_id: state.activeSession, data: KEY_SEQUENCES[button.dataset.key] });
    });
  });
  $("#agent-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const workspaceId = $("#agent-workspace").value;
    const prompt = $("#agent-prompt").value.trim();
    if (!workspaceId) return;
    const provider = $("#agent-provider").value || null;
    state.agentWorkspace = workspaceId;
    startSession("agent", { type: "start_agent", workspace_id: workspaceId, prompt, ...(provider ? { provider } : {}) });
  });
}

function decideApproval(id, approve) {
  sendApp({ type: "approval_decision", id, approve });
  state.approvals.delete(id);
  render();
}

async function start() {
  document.fonts?.load?.('400 12px "JetBrains Mono"').catch(() => {});
  try {
    const savedIdentity = await dbGet("identity");
    state.identity = savedIdentity?.value ?? null;
    await refreshDesktops();
    state.pushEnabled = Boolean((await dbGet("push"))?.value?.enabled) && pushPermission() === "granted";
    let initialPairUrl = "";
    if (location.pathname.endsWith("/pair") && location.hash.includes("code=")) {
      initialPairUrl = location.href;
      history.replaceState(null, "", location.pathname + location.search);
    } else {
      initialPairUrl = new URLSearchParams(location.hash.slice(1)).get("pair") ?? "";
      if (initialPairUrl) {
        history.replaceState(null, "", location.pathname + location.search);
      }
    }
    if (initialPairUrl) {
      state.pasteOpen = true;
      state.pasteValue = initialPairUrl;
    }
    render();
    // Open straight on the computer used last (not when a pairing link was opened).
    const auto = initialPairUrl ? null : pickAutoDesktop(state.desktops, (await dbGet("last-desktop"))?.value);
    if (auto && state.identity) {
      state.desktop = auto;
      await reconnectDesktop(auto);
    }
  } catch (error) {
    state.error = `Não foi possível abrir o armazenamento local: ${error.message}`;
    render();
  }
}

let swRegistration = null;

function checkSwUpdate() {
  swRegistration?.update().catch(() => {});
}

document.addEventListener("visibilitychange", () => {
  syncOrchestratorPolling();
  if (document.visibilityState === "visible") {
    reconnectSoon();
    checkSwUpdate();
  }
});
window.addEventListener("online", () => {
  reconnectSoon();
  checkSwUpdate();
});

if ("serviceWorker" in navigator && location.protocol !== "file:") {
  const hadController = Boolean(navigator.serviceWorker.controller);
  let reloadingForSw = false;
  navigator.serviceWorker.addEventListener("controllerchange", () => {
    if (!hadController || reloadingForSw) return;
    reloadingForSw = true;
    window.location.reload();
  });
  navigator.serviceWorker.register("./sw.js", { updateViaCache: "none" })
    .then((registration) => {
      swRegistration = registration;
      registration.update().catch(() => {});
    })
    .catch((error) => {
      console.error("Service worker registration failed", error);
    });
}

start();
