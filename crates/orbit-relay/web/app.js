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
  ORBIT_ACCENTS,
  addSnippet,
  clampRemoteSize,
  clampTermFontSize,
  cleanDesktopName,
  computeTerminalSize,
  connectionLabel,
  extractPairingUrl,
  flattenSessions,
  formatBytes,
  formatCompactCount,
  formatUsdCents,
  gitGraphRowSvg,
  gitStatusTone,
  groupByProject,
  hasCapability,
  highlightCodeLine,
  isWideViewport,
  layoutGraph,
  normalizeAccent,
  normalizeSnippets,
  orbitXtermTheme,
  parseBlocks,
  pathCrumbs,
  pickAutoDesktop,
  projectSummary,
  reconnectDelay,
  relativeTime,
  removeSnippet,
  renderNoteMarkdown,
  runProgress,
  runStatusInfo,
  safetyLine,
  sessionProject,
  sessionViewMode,
  statusInfo,
  subtaskStateInfo,
  terminalViewMode,
  themeMode,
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
  sheet: null,
  scrolledAway: false,
  toast: "",
  toastTimer: null,
  termFontSize: loadTermFontSize(),
  termView: loadTermView(),
  theme: loadTheme(),
  accent: loadAccent(),
  snippets: loadSnippets(),
  longPromptDraft: "",
  projectTab: "sessions",
  dirPath: "",
  dirEntries: [],
  dirTruncated: false,
  dirLoading: false,
  dirLoaded: false,
  fileOpen: null,
  gitSubtab: "changes",
  gitStatus: null,
  gitLoading: false,
  gitLog: [],
  gitMaxLanes: 1,
  gitLogLoaded: false,
  gitDiff: null,
  gitCommitDetail: null,
  gitRefs: null,
  gitRefsLoading: false,
  gitCommitDraft: "",
  gitSecretWarning: "",
  gitBusyOp: "",
  notesList: [],
  notesVaultName: "",
  notesLoading: false,
  notesLoaded: false,
  notesSearch: "",
  noteOpen: null,
  noteEditing: false,
  noteEditDraft: "",
  noteCreating: false,
  noteNewTitle: "",
  noteNewBody: "",
  noteSaving: false,
  orchLive: null,
  orchTaskDraft: "",
  orchSending: false,
  usageData: null,
  usageLoading: false,
  hostCapabilities: [],
  hostVersion: 1,
  wideMode: typeof window !== "undefined" ? isWideViewport(window.innerWidth) : false,
  widePanel: "terminal",
  accessLog: [],
  accessLogLoading: false,
  agentSkipPermissions: false,
  lockConfig: null,
  locked: false,
  lockError: "",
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
const TERM_FONT_KEY = "orbit-remote:term-font";
const TERM_VIEW_KEY = "orbit-remote:term-view";
const THEME_KEY = "orbit-remote:theme";
const ACCENT_KEY = "orbit-remote:accent";
const SNIPPETS_KEY = "orbit-remote:snippets";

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

function loadTermFontSize() {
  try {
    return clampTermFontSize(localStorage.getItem(TERM_FONT_KEY));
  } catch {
    return clampTermFontSize(null);
  }
}

function saveTermFontSize(size) {
  state.termFontSize = clampTermFontSize(size);
  try {
    localStorage.setItem(TERM_FONT_KEY, String(state.termFontSize));
  } catch {
    // Ignore storage errors.
  }
}

function loadTermView() {
  try {
    return terminalViewMode(localStorage.getItem(TERM_VIEW_KEY));
  } catch {
    return "blocks";
  }
}

function saveTermView(mode) {
  state.termView = terminalViewMode(mode);
  try {
    localStorage.setItem(TERM_VIEW_KEY, state.termView);
  } catch {
    // Ignore storage errors.
  }
}

function loadTheme() {
  try {
    return themeMode(localStorage.getItem(THEME_KEY));
  } catch {
    return "system";
  }
}

function applyTheme(mode) {
  const next = themeMode(mode);
  state.theme = next;
  if (next === "system") {
    delete document.documentElement.dataset.theme;
  } else {
    document.documentElement.dataset.theme = next;
  }
  try {
    localStorage.setItem(THEME_KEY, next);
  } catch {
    // Ignore storage errors.
  }
}

function loadAccent() {
  try {
    return normalizeAccent(localStorage.getItem(ACCENT_KEY));
  } catch {
    return ORBIT_ACCENTS[0];
  }
}

function applyAccent(hex) {
  const next = normalizeAccent(hex);
  state.accent = next;
  document.documentElement.style.setProperty("--accent", next);
  document.documentElement.style.setProperty("--accent-soft", `${next}24`);
  try {
    localStorage.setItem(ACCENT_KEY, next);
  } catch {
    // Ignore storage errors.
  }
}

function loadSnippets() {
  try {
    const raw = localStorage.getItem(SNIPPETS_KEY);
    return normalizeSnippets(raw ? JSON.parse(raw) : null);
  } catch {
    return normalizeSnippets(null);
  }
}

function saveSnippets(list) {
  state.snippets = normalizeSnippets(list);
  try {
    localStorage.setItem(SNIPPETS_KEY, JSON.stringify(state.snippets));
  } catch {
    // Ignore storage errors.
  }
}

function showToast(message) {
  state.toast = message;
  clearTimeout(state.toastTimer);
  const existing = document.querySelector(".toast");
  if (existing) existing.remove();
  const el = document.createElement("div");
  el.className = "toast";
  el.setAttribute("role", "status");
  el.innerHTML = `${icon("check", "icon-sm")}<span>${escapeHtml(message)}</span>`;
  document.body.appendChild(el);
  state.toastTimer = setTimeout(() => {
    state.toast = "";
    el.remove();
  }, 2100);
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
  "chev-down": '<polyline points="6 9 12 15 18 9"/>',
  copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>',
  expand: '<polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" y1="3" x2="14" y2="10"/><line x1="3" y1="21" x2="10" y2="14"/>',
  zap: '<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>',
  trash: '<polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/>',
  file: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><polyline points="14 2 14 8 20 8"/>',
  branch: '<line x1="6" y1="3" x2="6" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>',
  upload: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/>',
  download: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/>',
  chart: '<line x1="18" y1="20" x2="18" y2="10"/><line x1="12" y1="20" x2="12" y2="4"/><line x1="6" y1="20" x2="6" y2="14"/>',
  note: '<path d="M4 4h16v16H4z"/><line x1="8" y1="9" x2="16" y2="9"/><line x1="8" y1="13" x2="16" y2="13"/><line x1="8" y1="17" x2="12" y2="17"/>',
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
  state.sheet = null;
  state.scrolledAway = false;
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
    state.hostCapabilities = [];
    state.hostVersion = 1;
    setScreen("home");
    sendApp({ type: "hello", version: 2, device_name: "Orbit Web" });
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
    state.hostCapabilities = [];
    state.hostVersion = 1;
    dbPut({ key: "last-desktop", value: desktop.id }).catch(() => {});
    if (state.screen === "pairing" || (state.screen === "settings" && !background)) setScreen("home");
    sendApp({ type: "hello", version: 2, device_name: "Orbit Web" });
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
    case "hello":
      state.hostVersion = Number(message.version) || 1;
      state.hostCapabilities = Array.isArray(message.capabilities) ? message.capabilities : [];
      if (state.desktop && message.device_name && state.desktop.name === hostName(state.desktop.relayUrl)) {
        state.desktop.name = message.device_name;
      }
      render();
      break;
    case "workspaces": {
      state.workspaces = message.workspaces ?? [];
      if (!state.projectId && state.workspaces.length) {
        state.projectId = String(state.workspaces[0].id);
      }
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
    case "session_opened":
      if (state.starting) openStartedSession(message.session_id);
      break;
    case "access_log_result":
      state.accessLog = Array.isArray(message.entries) ? message.entries : [];
      state.accessLogLoading = false;
      if (state.sheet === "access-log") render();
      break;
    case "error":
      state.error = `${message.code}: ${message.message}`;
      clearStarting();
      state.dirLoading = false;
      if (state.fileOpen?.loading) state.fileOpen = null;
      state.gitLoading = false;
      state.gitRefsLoading = false;
      state.gitBusyOp = "";
      if (state.gitDiff?.loading) state.gitDiff = null;
      if (state.gitCommitDetail?.loading) state.gitCommitDetail = null;
      state.notesLoading = false;
      state.noteSaving = false;
      state.orchSending = false;
      state.usageLoading = false;
      if (state.noteOpen?.loading) state.noteOpen = null;
      render();
      break;
    case "dir_listing":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.dirPath = message.path ?? "";
        state.dirEntries = Array.isArray(message.entries) ? message.entries : [];
        state.dirTruncated = Boolean(message.truncated);
        state.dirLoading = false;
        state.dirLoaded = true;
        if (state.screen === "project" && state.projectTab === "files") render();
      }
      break;
    case "file_content":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.fileOpen = {
          path: message.path ?? "",
          content: message.content ?? "",
          size: message.size ?? 0,
          truncated: Boolean(message.truncated),
          binary: Boolean(message.binary),
          loading: false,
        };
        if (state.screen === "project" && state.projectTab === "files") render();
      }
      break;
    case "git_status_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitStatus = message;
        state.gitLoading = false;
        if (state.screen === "project" && state.projectTab === "git") render();
      }
      break;
    case "git_diff_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitDiff = {
          path: message.path ?? "",
          side: message.side ?? "unstaged",
          commitOid: message.commit_oid ?? null,
          lines: Array.isArray(message.lines) ? message.lines : [],
          additions: message.additions ?? 0,
          deletions: message.deletions ?? 0,
          truncated: Boolean(message.truncated),
          binary: Boolean(message.binary),
          loading: false,
        };
        if (state.screen === "project" && state.projectTab === "git") render();
      }
      break;
    case "git_log_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitLog = Array.isArray(message.commits) ? message.commits : [];
        state.gitMaxLanes = Math.max(1, Number(message.max_lanes) || 1);
        state.gitLogLoaded = true;
        if (state.screen === "project" && state.projectTab === "git") render();
      }
      break;
    case "git_commit_files_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitCommitDetail = {
          oid: message.oid ?? "",
          subject: message.subject ?? "",
          body: message.body ?? "",
          author: message.author ?? "",
          time: message.time ?? 0,
          files: Array.isArray(message.files) ? message.files : [],
          loading: false,
        };
        if (state.screen === "project" && state.projectTab === "git") render();
      }
      break;
    case "git_refs_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitRefs = message;
        state.gitRefsLoading = false;
        if (state.sheet === "git-refs" || (state.screen === "project" && state.projectTab === "git")) render();
      }
      break;
    case "git_op_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitBusyOp = "";
        if (message.ok) {
          state.gitSecretWarning = "";
          if (message.op === "commit") state.gitCommitDraft = "";
          if (message.op === "checkout") state.sheet = null;
          showToast(message.message || "Concluído");
        } else if (message.secret_warning) {
          state.gitSecretWarning = message.message || "Possível segredo detectado nas alterações preparadas.";
        } else {
          state.error = message.message || "Operação Git falhou.";
        }
        render();
      }
      break;
    case "notes_list":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.notesVaultName = message.vault_name ?? "";
        state.notesList = Array.isArray(message.notes) ? message.notes : [];
        state.notesLoading = false;
        state.notesLoaded = true;
        if (state.screen === "project" && state.projectTab === "notes") render();
      }
      break;
    case "note_content":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.noteOpen = {
          path: message.path ?? "",
          vaultIndex: message.vault_index ?? 0,
          title: message.title ?? "",
          content: message.content ?? "",
          tags: Array.isArray(message.tags) ? message.tags : [],
          truncated: Boolean(message.truncated),
          loading: false,
        };
        state.noteEditing = false;
        state.noteCreating = false;
        state.noteSaving = false;
        if (state.screen === "project" && state.projectTab === "notes") render();
      }
      break;
    case "note_saved":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.noteSaving = false;
        state.noteEditing = false;
        state.noteCreating = false;
        state.noteNewTitle = "";
        state.noteNewBody = "";
        showToast("Nota salva");
        render();
      }
      break;
    case "orchestrator_state_update":
      state.orchLive = {
        active: Boolean(message.active),
        phase: message.phase ?? "idle",
        task: message.task ?? "",
        queued: Array.isArray(message.queued) ? message.queued : [],
      };
      if (state.orchSending) {
        state.orchSending = false;
        state.orchTaskDraft = "";
        showToast(message.queued?.length ? "Mensagem adicionada à fila" : "Orquestrador iniciado");
      }
      if (state.screen === "project" && state.projectTab === "graph") render();
      break;
    case "agent_usage_result":
      state.usageData = message;
      state.usageLoading = false;
      if (state.screen === "usage") render();
      break;
    case "orchestrator_runs": {
      const runs = Array.isArray(message.runs) ? message.runs : [];
      const changed = !state.orchestratorLoaded || JSON.stringify(runs) !== JSON.stringify(state.orchestratorRuns);
      state.orchestratorRuns = runs;
      state.orchestratorLoaded = true;
      if (changed && (state.screen === "home" || state.screen === "graph" || (state.screen === "project" && state.projectTab === "graph"))) render();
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
  writeXterm(state.activeSession, text);
  queueTerminalRender();
  return true;
}

const xtermCtrl = {
  modPromise: null,
  term: null,
  fit: null,
  el: null,
  sessionId: null,
  pending: "",
  observer: null,
  resizeTimer: null,
  lastSize: null,
};

function loadXtermModules() {
  xtermCtrl.modPromise ??= Promise.all([
    import("./vendor/xterm.mjs"),
    import("./vendor/addon-fit.mjs"),
  ]).then(([x, f]) => ({ Terminal: x.Terminal, FitAddon: f.FitAddon }));
  return xtermCtrl.modPromise;
}

function disposeXterm() {
  if (xtermCtrl.resizeTimer) clearTimeout(xtermCtrl.resizeTimer);
  xtermCtrl.resizeTimer = null;
  xtermCtrl.observer?.disconnect();
  xtermCtrl.observer = null;
  xtermCtrl.term?.dispose();
  xtermCtrl.term = null;
  xtermCtrl.fit = null;
  xtermCtrl.el = null;
  xtermCtrl.sessionId = null;
  xtermCtrl.pending = "";
  xtermCtrl.lastSize = null;
}

// Raw stream of the active session (escape sequences included), so a freshly
// mounted xterm replays colors and cursor moves instead of plain text.
function writeXterm(sessionId, text) {
  if (!sessionId || sessionId !== state.activeSession) return;
  xtermCtrl.pending += text;
  if (xtermCtrl.pending.length > 512 * 1024) {
    xtermCtrl.pending = xtermCtrl.pending.slice(-256 * 1024);
  }
  if (xtermCtrl.term && xtermCtrl.sessionId === sessionId) xtermCtrl.term.write(text);
}

function sendXtermResize(cols, rows) {
  if (!state.activeSession || !connected() || readOnly()) return;
  if (!hasCapability(state.hostCapabilities, "resize")) return;
  const clamped = clampRemoteSize(cols, rows);
  if (xtermCtrl.lastSize && xtermCtrl.lastSize.cols === clamped.cols && xtermCtrl.lastSize.rows === clamped.rows) {
    return;
  }
  xtermCtrl.lastSize = clamped;
  sendApp({ type: "resize", session_id: state.activeSession, cols: clamped.cols, rows: clamped.rows });
}

function scheduleXtermFit() {
  if (xtermCtrl.resizeTimer) clearTimeout(xtermCtrl.resizeTimer);
  xtermCtrl.resizeTimer = setTimeout(() => {
    xtermCtrl.resizeTimer = null;
    if (!xtermCtrl.term || !xtermCtrl.fit || !xtermCtrl.el?.isConnected) return;
    try {
      xtermCtrl.fit.fit();
      sendXtermResize(xtermCtrl.term.cols, xtermCtrl.term.rows);
    } catch {
      // Ignore layout races when hidden.
    }
  }, 100);
}

function isLightUi() {
  if (state.theme === "light") return true;
  if (state.theme === "dark") return false;
  return typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: light)").matches;
}

function mountXtermIntoHost() {
  const host = $("#xterm-host");
  if (!host || !state.activeSession) return;
  if (xtermCtrl.term && xtermCtrl.sessionId === state.activeSession && xtermCtrl.el) {
    host.appendChild(xtermCtrl.el);
    xtermCtrl.term.options.theme = orbitXtermTheme(state.accent, isLightUi());
    xtermCtrl.term.options.fontSize = state.termFontSize;
    scheduleXtermFit();
    return;
  }
  const targetSession = state.activeSession;
  const initialBuffer = xtermCtrl.sessionId === targetSession ? xtermCtrl.pending : "";
  disposeXterm();
  xtermCtrl.sessionId = targetSession;
  xtermCtrl.pending = initialBuffer;
  const container = document.createElement("div");
  container.style.width = "100%";
  container.style.height = "100%";
  host.appendChild(container);
  xtermCtrl.el = container;
  loadXtermModules().then(({ Terminal, FitAddon }) => {
    if (xtermCtrl.sessionId !== targetSession || !container.isConnected) return;
    const term = new Terminal({
      fontFamily: '"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace',
      fontSize: state.termFontSize,
      lineHeight: 1.35,
      cursorBlink: true,
      scrollback: 5000,
      theme: orbitXtermTheme(state.accent, isLightUi()),
      disableStdin: readOnly(),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(container);
    xtermCtrl.term = term;
    xtermCtrl.fit = fit;
    term.onData((data) => {
      if (readOnly() || !connected() || state.activeSession !== targetSession) return;
      sendApp({ type: "input", session_id: targetSession, data });
    });
    if (xtermCtrl.pending) term.write(xtermCtrl.pending);
    try {
      fit.fit();
      sendXtermResize(term.cols, term.rows);
    } catch {
      // Ignore initial measure errors.
    }
    if (typeof ResizeObserver !== "undefined") {
      xtermCtrl.observer = new ResizeObserver(() => scheduleXtermFit());
      xtermCtrl.observer.observe(host);
    }
    term.focus();
  }).catch((err) => {
    console.warn("xterm load failed", err);
  });
}

function renderTerminalBody() {
  const text = state.term.text();
  if (state.termView === "screen") {
    return `<pre class="terminal-raw">${escapeHtml(text)}</pre>`;
  }
  return renderBlocks(text, sessionIsRunning());
}

function updateJumpButton(output) {
  const away = output.scrollHeight - output.scrollTop - output.clientHeight > 80;
  state.scrolledAway = away;
  const btn = $("#jump-bottom");
  if (btn) btn.hidden = !away;
}

function queueTerminalRender() {
  if (state.renderQueued) return;
  state.renderQueued = true;
  requestAnimationFrame(() => {
    state.renderQueued = false;
    const output = $("#terminal-output");
    if (!output) return;
    const stick = !state.scrolledAway && (output.scrollHeight - output.scrollTop - output.clientHeight < 80);
    output.innerHTML = renderTerminalBody();
    if (stick) {
      output.scrollTop = output.scrollHeight;
      state.scrolledAway = false;
    }
    updateJumpButton(output);
  });
}

function sendTerminalText(text) {
  const sessionId = state.activeSession;
  if (!sessionId || !text) return;
  // Text and Enter go as separate writes: TUIs in raw mode (e.g. Claude Code)
  // treat a single chunk ending in "\n" as a paste and never submit it, and
  // Enter is "\r" there, not "\n".
  sendApp({ type: "input", session_id: sessionId, data: text });
  setTimeout(() => sendApp({ type: "input", session_id: sessionId, data: "\r" }), 60);
}

function resetTerminal() {
  state.term = new TerminalScreen();
  state.decoder = new TextDecoder("utf-8", { fatal: true });
}

function subscribe(sessionId) {
  state.returnScreen = state.screen === "project" ? "project" : "home";
  const owner = sessionProject(state.workspaces, sessionId);
  if (owner) state.projectId = owner.id;
  if (state.activeSession !== sessionId) {
    disposeXterm();
    xtermCtrl.sessionId = sessionId;
  } else {
    // Resubscribe (reconnect): the host replays a fresh snapshot.
    xtermCtrl.term?.reset();
  }
  xtermCtrl.pending = "";
  state.activeSession = sessionId;
  state.widePanel = "terminal";
  state.lastAck = 0;
  resetTerminal();
  state.outputBuffer.clear();
  state.activity.set(sessionId, Date.now());
  setScreen("terminal");
  sendApp({ type: "subscribe", session_id: sessionId, window: 32 });
}

function openNewShell(workspaceId) {
  if (!workspaceId || !connected()) return;
  if (hasCapability(state.hostCapabilities, "open_shell")) {
    const size = xtermCtrl.term
      ? clampRemoteSize(xtermCtrl.term.cols, xtermCtrl.term.rows)
      : computeTerminalSize(Math.max(640, (typeof window !== "undefined" ? window.innerWidth : 900) - 300), Math.max(400, (typeof window !== "undefined" ? window.innerHeight : 700) - 100));
    startSession("terminal", { type: "open_shell", workspace_id: workspaceId, cols: size.cols, rows: size.rows });
  } else {
    startSession("terminal", { type: "start_terminal", workspace_id: workspaceId });
  }
}

function closeRemoteSession(sessionId) {
  if (!sessionId || !connected() || !hasCapability(state.hostCapabilities, "close_session")) return;
  if (typeof window !== "undefined" && !window.confirm("Encerrar esta sessão no servidor?")) return;
  sendApp({ type: "close_session", session_id: sessionId });
  if (state.activeSession === sessionId) {
    disposeXterm();
    state.activeSession = null;
    if (!state.wideMode) setScreen("project");
  }
  render();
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
      ${saved ? `<div class="saved-list"><p class="label">Dispositivos pareados</p><div class="list-group">${saved}</div></div>` : ""}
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

function renderLeadDot(tone, pulsing) {
  if (pulsing && tone === "accent") {
    return `<span class="lead-cell"><span class="orbit-ring"><span class="dot accent pulse"></span></span></span>`;
  }
  return `<span class="lead-cell"><span class="dot ${tone} ${pulsing ? "pulse" : ""}"></span></span>`;
}

function renderSessionRow(row, { showFolder = true } = {}) {
  const tone = row.info.tone === "muted" ? "" : row.info.tone;
  const when = row.at ? relativeTime(row.at) : "";
  const status = row.info.label.toLowerCase();
  const detail = showFolder && row.folder ? `${row.folder} · ${status}` : status;
  return `<button class="session-row" data-session="${escapeHtml(row.id)}">
    ${renderLeadDot(tone, row.status === "running")}
    <span class="session-copy"><strong>${escapeHtml(row.title)}</strong><small class="${row.info.attention ? "warn-txt" : ""}">${escapeHtml(detail)}</small></span>
    ${when ? `<time>${escapeHtml(when)}</time>` : ""}
    <span class="saved-chevron">${icon("back", "icon-sm")}</span>
  </button>`;
}

function renderProjectRow(project) {
  const when = project.at ? relativeTime(project.at) : "";
  const summary = projectSummary(project);
  return `<button class="session-row project-row" data-project="${escapeHtml(project.id)}" aria-label="${escapeHtml(`${project.name} · ${summary}`)}">
    ${renderLeadDot(project.tone, project.running && !project.attention)}
    <span class="session-copy"><strong>${escapeHtml(project.name)}</strong><small class="${project.attention ? "warn-txt" : ""}">${escapeHtml(summary)}</small></span>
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
    return `<section class="section"><p class="label">Sessões</p><div class="list-group">${body}</div></section>`;
  }
  const projects = groupByProject(state.workspaces, state.statuses, state.activity);
  if (!projects.length) {
    return '<section class="section"><p class="label">Projetos</p><div class="list-group"><p class="empty-note">Nenhum projeto aberto no computador.</p></div></section>';
  }
  if (state.sessionView === "all") {
    const body = rows.length
      ? rows.map((row) => renderSessionRow(row)).join("")
      : '<p class="empty-note">Nenhum terminal aberto. Abra um projeto para iniciar um.</p>';
    return `<section class="section" id="sessions-section">
      <div class="section-head"><p class="label">Terminais</p>${renderViewToggle()}</div>
      <div class="list-group">${body}</div>
    </section>`;
  }
  return `<section class="section" id="sessions-section">
    <div class="section-head"><p class="label">Projetos</p>${renderViewToggle()}</div>
    <div class="list-group">${projects.map(renderProjectRow).join("")}</div>
  </section>`;
}

function renderStartActions(workspaceId) {
  const busy = Boolean(state.starting) || !connected();
  const label = state.starting?.kind === "terminal" ? "Abrindo…" : "Terminal";
  return `<div class="start-actions">
    <button class="button primary" data-start-terminal="${escapeHtml(workspaceId)}" ${busy ? "disabled" : ""}>${icon("terminal", "icon-sm")} ${label}</button>
    <button class="button subtle" data-start-agent="${escapeHtml(workspaceId)}" ${busy ? "disabled" : ""}>${icon("bot", "icon-sm")} Agente</button>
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

function requestDir(path = "") {
  if (!state.projectId || !connected()) return;
  state.error = "";
  state.dirPath = path;
  state.dirLoading = true;
  state.fileOpen = null;
  sendApp({ type: "list_dir", workspace_id: state.projectId, path });
  render();
}

function requestFile(path) {
  if (!state.projectId || !connected() || !path) return;
  state.error = "";
  state.fileOpen = { path, content: "", size: 0, truncated: false, binary: false, loading: true };
  sendApp({ type: "read_file", workspace_id: state.projectId, path });
  render();
}

function requestGitStatus() {
  if (!state.projectId || !connected()) return;
  state.error = "";
  state.gitLoading = true;
  sendApp({ type: "git_status", workspace_id: state.projectId });
  render();
}

function requestGitLog() {
  if (!state.projectId || !connected()) return;
  state.error = "";
  sendApp({ type: "git_log", workspace_id: state.projectId, limit: 40 });
}

function requestGitDiff({ path, side = "unstaged", origPath = null, commitOid = null }) {
  if (!state.projectId || !connected() || !path) return;
  state.error = "";
  state.gitDiff = { path, side, commitOid, lines: [], additions: 0, deletions: 0, truncated: false, binary: false, loading: true };
  sendApp({
    type: "git_diff",
    workspace_id: state.projectId,
    path,
    side,
    ...(origPath ? { orig_path: origPath } : {}),
    ...(commitOid ? { commit_oid: commitOid } : {}),
  });
  render();
}

function requestGitCommitFiles(oid) {
  if (!state.projectId || !connected() || !oid) return;
  state.error = "";
  state.gitCommitDetail = { oid, subject: "", body: "", author: "", time: 0, files: [], loading: true };
  sendApp({ type: "git_commit_files", workspace_id: state.projectId, oid });
  render();
}

function requestGitRefs() {
  if (!state.projectId || !connected()) return;
  state.error = "";
  state.gitRefsLoading = true;
  state.sheet = "git-refs";
  sendApp({ type: "git_refs", workspace_id: state.projectId });
  render();
}

function requestNotes() {
  if (!state.projectId || !connected()) return;
  state.error = "";
  state.notesLoading = true;
  sendApp({ type: "list_notes", workspace_id: state.projectId });
  render();
}

function requestOpenNote(path, vaultIndex = 0) {
  if (!state.projectId || !connected() || !path) return;
  state.error = "";
  state.noteCreating = false;
  state.noteEditing = false;
  state.noteOpen = { path, vaultIndex, title: path, content: "", tags: [], truncated: false, loading: true };
  sendApp({ type: "read_note", workspace_id: state.projectId, path, vault_index: vaultIndex });
  render();
}

function requestOrchestratorState() {
  if (!connected()) return;
  sendApp({ type: "get_orchestrator_state" });
  sendApp({ type: "list_orchestrator_runs", limit: 20 });
}

function requestUsage() {
  if (!connected()) return;
  state.error = "";
  state.usageLoading = true;
  sendApp({ type: "get_agent_usage" });
  render();
}

function renderProjectGraph() {
  const live = state.orchLive;
  const active = Boolean(live?.active);
  const phaseMap = {
    idle: "Pronto",
    planning: "Planejando…",
    review: "Aguardando revisão",
    running: "Executando…",
    finished: "Concluído",
    stopped: "Parado",
    error: "Erro",
  };
  const phaseLabel = phaseMap[live?.phase] ?? "Pronto";
  const queued = live?.queued ?? [];
  const queueHtml = queued.length
    ? `<div class="orch-queue-list">
        <p class="label" style="font-size:11.5px">Na fila (${queued.length})</p>
        ${queued.map((q, i) => `<div class="orch-queue-item"><span class="orch-queue-num">#${i + 1}</span><span>${escapeHtml(q)}</span></div>`).join("")}
      </div>`
    : "";
  const liveBox = `<div class="orch-live-box">
    <div class="orch-live-head">
      <span style="display:inline-flex;align-items:center;gap:8px">${renderLeadDot(active ? "accent" : "", active)}<span>${escapeHtml(phaseLabel)}</span></span>
      <button type="button" class="icon-button" style="width:32px;height:32px" data-action="orch-refresh" aria-label="Atualizar orquestrador">${icon("refresh", "icon-xs")}</button>
    </div>
    ${active && live?.task ? `<p class="note-p" style="margin:0;font-size:13px">${escapeHtml(live.task)}</p>` : ""}
    <form class="git-commit-row" id="orch-task-form">
      <input id="orch-task-input" class="field" placeholder="${active ? "Enfileirar próxima mensagem…" : "Nova tarefa para o Orquestrador…"}" value="${escapeHtml(state.orchTaskDraft)}" autocomplete="off">
      <button type="submit" class="button primary" ${state.orchSending || !connected() ? "disabled" : ""}>${active ? "Fila" : "Rodar"}</button>
    </form>
    ${queueHtml}
  </div>`;
  const runs = state.orchestratorRuns;
  const list = runs.length
    ? runs.slice(0, 10).map(renderRunRow).join("")
    : '<p class="empty-note">Nenhuma execução do Orquestrador ainda.</p>';
  return `${liveBox}<section class="section"><p class="label">Execuções recentes</p><div class="list-group">${list}</div></section>`;
}

function renderProjectNotes() {
  if (state.noteCreating) {
    return `<section class="section">
      <div class="diff-head">
        <button class="crumb-btn" data-action="note-close" style="color:var(--accent)">← Notas</button>
        <span class="crumb-btn cur">Nova nota</span>
      </div>
      <form class="sheet-stack" id="note-create-form">
        <input id="note-new-title" class="field" placeholder="Nome da nota (ex.: Arquitetura)" value="${escapeHtml(state.noteNewTitle)}" required>
        <textarea id="note-new-body" class="field prompt-field mono" rows="10" placeholder="# Título&#10;&#10;Escreva em Markdown…">${escapeHtml(state.noteNewBody)}</textarea>
        <button type="submit" class="button primary wide" ${state.noteSaving || !connected() ? "disabled" : ""}>${state.noteSaving ? "Salvando…" : "Criar nota"}</button>
      </form>
    </section>`;
  }
  if (state.noteOpen) {
    const note = state.noteOpen;
    if (note.loading) {
      return '<section class="section"><div class="list-group"><p class="empty-note">Carregando nota…</p></div></section>';
    }
    if (state.noteEditing) {
      return `<section class="section">
        <div class="diff-head">
          <button class="crumb-btn" data-action="note-edit-cancel" style="color:var(--accent)">Cancelar</button>
          <span class="crumb-btn cur" style="overflow:hidden;text-overflow:ellipsis">${escapeHtml(note.title)}</span>
        </div>
        <form class="sheet-stack" id="note-edit-form">
          <textarea id="note-edit-text" class="field prompt-field mono" rows="14">${escapeHtml(state.noteEditDraft)}</textarea>
          <button type="submit" class="button primary wide" ${state.noteSaving || !connected() ? "disabled" : ""}>${state.noteSaving ? "Salvando…" : "Salvar alterações"}</button>
        </form>
      </section>`;
    }
    return `<section class="section">
      <div class="diff-head">
        <button class="crumb-btn" data-action="note-close" style="color:var(--accent)">← Notas</button>
        <span class="crumb-btn cur" style="overflow:hidden;text-overflow:ellipsis">${escapeHtml(note.title)}</span>
        <button class="text-button accent" style="margin-left:auto;min-height:32px;padding:0 8px" data-action="note-edit-start">Editar</button>
      </div>
      ${note.truncated ? '<p class="push-hint" style="margin:0 2px 8px">Nota truncada em 256 KB.</p>' : ""}
      <article class="note-card">${renderNoteMarkdown(note.content)}</article>
    </section>`;
  }
  const hasVault = Boolean(state.notesVaultName);
  const query = state.notesSearch.trim().toLowerCase();
  const filtered = query
    ? state.notesList.filter((n) => n.title.toLowerCase().includes(query) || n.path.toLowerCase().includes(query) || (n.tags ?? []).some((t) => t.toLowerCase().includes(query)))
    : state.notesList;
  let body;
  if (state.notesLoading && !state.notesLoaded) {
    body = '<p class="empty-note">Carregando notas do vault…</p>';
  } else if (!hasVault && !state.notesList.length) {
    body = '<p class="empty-note">Nenhum vault de notas configurado no desktop para este projeto.</p>';
  } else if (!filtered.length) {
    body = '<p class="empty-note">Nenhuma nota encontrada.</p>';
  } else {
    body = filtered.map((n) => `<button class="tree-row" data-open-note="${escapeHtml(n.path)}" data-note-vault="${n.vault_index ?? 0}">
      ${icon("note", "icon-sm")}
      <span class="git-path-wrap">
        <span class="git-path-name" style="font-family:var(--font-ui)">${escapeHtml(n.title)}</span>
        <span class="git-path-dir">${escapeHtml(n.path)}</span>
        ${n.tags?.length ? `<span class="note-tags">${n.tags.slice(0, 3).map((t) => `<span class="note-tag">#${escapeHtml(t)}</span>`).join("")}</span>` : ""}
      </span>
      <span class="saved-chevron">${icon("back", "icon-sm")}</span>
    </button>`).join("");
  }
  return `<section class="section">
    <div class="git-commit-row" style="margin-bottom:12px">
      <input id="note-search" class="field" placeholder="${hasVault ? `Buscar em ${state.notesVaultName}…` : "Buscar notas…"}" value="${escapeHtml(state.notesSearch)}" autocomplete="off">
      ${hasVault ? `<button class="button primary" data-action="note-new-open" ${!connected() ? "disabled" : ""}>+ Nota</button>` : ""}
      <button class="icon-button" style="width:40px;height:40px" data-action="notes-refresh" aria-label="Atualizar notas">${icon("refresh", "icon-xs")}</button>
    </div>
    <div class="list-group">${body}</div>
  </section>`;
}

function renderUsage() {
  const data = state.usageData;
  const meter = (label, pct, resetIso) => {
    if (pct == null) return "";
    const cls = pct >= 90 ? "err" : pct >= 80 ? "warn" : "";
    const reset = resetIso ? relativeTime(Date.parse(resetIso)) : "";
    return `<div class="quota-meter">
      <div class="quota-meter-row"><span>${escapeHtml(label)}${reset ? ` · reinicia ${escapeHtml(reset)}` : ""}</span><strong>${pct}%</strong></div>
      <div class="quota-track"><div class="quota-fill ${cls}" style="width:${Math.min(100, Math.max(0, pct))}%"></div></div>
    </div>`;
  };
  let content;
  if (state.usageLoading && !data) {
    content = '<div class="list-group"><p class="empty-note">Carregando cotas e uso…</p></div>';
  } else if (!data) {
    content = '<div class="list-group"><p class="empty-note">Sem dados de uso ou desktop ainda sem suporte a cotas remotas.</p></div>';
  } else {
    const kpis = `<div class="kpi-grid">
      <div class="kpi-tile"><small>Hoje</small><strong>${escapeHtml(formatUsdCents(data.today_cents))}</strong></div>
      <div class="kpi-tile"><small>7 dias</small><strong>${escapeHtml(formatUsdCents(data.week_cents))}</strong></div>
      <div class="kpi-tile"><small>30 dias</small><strong>${escapeHtml(formatUsdCents(data.month_cents))}</strong></div>
    </div>`;
    const cards = (data.providers ?? []).map((p) => {
      const meters = meter("Janela de 5h", p.five_hour_pct, p.five_hour_reset)
        + meter("Semana (7d)", p.seven_day_pct, p.seven_day_reset);
      const obs = p.observed_at ? `Atualizado ${relativeTime(Date.parse(p.observed_at))}` : "Sem leitura de cota ainda";
      return `<div class="quota-card">
        <div class="quota-head"><strong>${escapeHtml(p.name)}</strong><small>${escapeHtml(obs)}</small></div>
        ${meters || '<p class="empty-note" style="padding:4px 0">Abra uma sessão deste agente no desktop para capturar a cota.</p>'}
        <div class="quota-meter-row" style="padding-top:6px;border-top:1px solid var(--line)">
          <span>${p.sessions} sess${p.sessions === 1 ? "ão" : "ões"} (7d) · ${escapeHtml(formatCompactCount(p.tokens))} tokens</span>
          <strong>${escapeHtml(formatUsdCents(p.week_cents))}</strong>
        </div>
      </div>`;
    }).join("");
    const recent = (data.recent ?? []).length
      ? `<section class="section"><p class="label">Sessões recentes</p><div class="list-group">${data.recent.map((r) => {
        const when = r.updated_at ? relativeTime(Date.parse(r.updated_at)) : "";
        return `<div class="setting-row">
          <span class="session-copy"><strong>${escapeHtml(r.project || r.agent)}</strong><small>${escapeHtml(r.agent)}${r.model ? ` · ${escapeHtml(r.model)}` : ""} · ${escapeHtml(formatCompactCount(r.tokens))} tok${when ? ` · ${escapeHtml(when)}` : ""}</small></span>
          <strong class="mono" style="font-size:13px">${escapeHtml(formatUsdCents(r.cost_cents))}</strong>
        </div>`;
      }).join("")}</div></section>`
      : "";
    content = `${kpis}<section class="section"><p class="label">Cotas dos agentes</p><div class="sheet-stack">${cards}</div></section>${recent}`;
  }
  return `<main class="page">
    <header class="page-head">
      <h1>Uso e cotas</h1>
      <div class="head-actions">
        <button class="circle-btn" data-action="usage-refresh" aria-label="Atualizar uso">${icon("refresh", "icon-sm")}</button>
      </div>
    </header>
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    ${content}
  </main>
  ${renderNav("usage")}`;
}

function splitPathParts(rel) {
  const idx = rel.lastIndexOf("/");
  if (idx < 0) return { name: rel, dir: "" };
  return { name: rel.slice(idx + 1), dir: rel.slice(0, idx) };
}

function renderGitDiffView(diff) {
  const fileName = diff.path.split("/").pop() || diff.path;
  let body;
  if (diff.loading) {
    body = '<p class="empty-note">Carregando diff…</p>';
  } else if (diff.binary) {
    body = '<p class="empty-note">Arquivo binário — diff indisponível.</p>';
  } else if (!diff.lines.length) {
    body = '<p class="empty-note">Nenhuma diferença encontrada.</p>';
  } else {
    body = `<div class="code-viewer"><div class="code-scroll" style="--term-size:${state.termFontSize}px">${diff.lines.map((l) => {
      const sign = l.kind === "added" ? "+" : l.kind === "removed" ? "-" : l.kind === "context" ? " " : "";
      const ln = l.kind === "added" ? (l.new_no ?? "") : l.kind === "removed" ? (l.old_no ?? "") : (l.new_no ?? l.old_no ?? "");
      return `<div class="diff-line ${escapeHtml(l.kind)}"><span class="diff-ln">${ln}</span><span class="diff-sign">${sign}</span><span class="diff-txt">${escapeHtml(l.text)}</span></div>`;
    }).join("")}</div></div>`;
  }
  return `<section class="section">
    <div class="diff-head">
      <button class="crumb-btn" data-action="git-close-diff" style="color:var(--accent)">← Voltar</button>
      <span class="crumb-btn cur" style="overflow:hidden;text-overflow:ellipsis">${escapeHtml(fileName)}</span>
      <span class="diff-stats"><span class="add">+${diff.additions}</span><span class="del">-${diff.deletions}</span></span>
    </div>
    ${diff.truncated ? '<p class="push-hint" style="margin:0 2px 8px">Diff truncado nas primeiras 800 linhas.</p>' : ""}
    ${body}
  </section>`;
}

function renderGitChangeGroup(title, items, side, { stageAction = null, bulkAction = null } = {}) {
  if (!items.length) return "";
  const bulk = bulkAction
    ? `<button class="text-button accent" style="min-height:28px;padding:0 6px;font-size:12.5px" data-git-stage-all="${bulkAction === "stage" ? "1" : "0"}">${bulkAction === "stage" ? "Preparar tudo" : "Tirar tudo"}</button>`
    : "";
  const rows = items.map((item) => {
    const { name, dir } = splitPathParts(item.path);
    const tone = gitStatusTone(item.status);
    const btn = stageAction
      ? `<button class="git-stage-btn" data-git-stage="${escapeHtml(item.path)}" data-stage-flag="${stageAction === "stage" ? "1" : "0"}" aria-label="${stageAction === "stage" ? "Preparar" : "Tirar do stage"} ${escapeHtml(item.path)}">${stageAction === "stage" ? "+" : "−"}</button>`
      : "";
    return `<div class="git-file-row">
      <button class="git-file-btn" data-git-diff="${escapeHtml(item.path)}" data-diff-side="${escapeHtml(side)}" ${item.orig_path ? `data-diff-orig="${escapeHtml(item.orig_path)}"` : ""}>
        <span class="git-code ${tone}">${escapeHtml(item.status)}</span>
        <span class="git-path-wrap"><span class="git-path-name">${escapeHtml(name)}</span>${dir ? `<span class="git-path-dir">${escapeHtml(dir)}</span>` : ""}</span>
      </button>
      ${btn}
    </div>`;
  }).join("");
  return `<section class="section">
    <div class="section-head"><p class="label">${escapeHtml(title)} (${items.length})</p>${bulk}</div>
    <div class="list-group">${rows}</div>
  </section>`;
}

function renderGitCommitDetail(detail) {
  let body;
  if (detail.loading) {
    body = '<p class="empty-note">Carregando commit…</p>';
  } else {
    const rows = detail.files.length
      ? detail.files.map((item) => {
        const { name, dir } = splitPathParts(item.path);
        const tone = gitStatusTone(item.status);
        return `<div class="git-file-row">
          <button class="git-file-btn" data-git-diff="${escapeHtml(item.path)}" data-diff-side="commit" data-diff-oid="${escapeHtml(detail.oid)}" ${item.orig_path ? `data-diff-orig="${escapeHtml(item.orig_path)}"` : ""}>
            <span class="git-code ${tone}">${escapeHtml(item.status)}</span>
            <span class="git-path-wrap"><span class="git-path-name">${escapeHtml(name)}</span>${dir ? `<span class="git-path-dir">${escapeHtml(dir)}</span>` : ""}</span>
          </button>
        </div>`;
      }).join("")
      : '<p class="empty-note">Nenhum arquivo alterado neste commit.</p>';
    const when = detail.time ? relativeTime(detail.time * 1000) : "";
    body = `
      <div class="git-commit-detail-body">
        <strong style="display:block;color:var(--fg);font-size:14.5px;margin-bottom:4px">${escapeHtml(detail.subject)}</strong>
        <small style="color:var(--fg-3)">${escapeHtml(detail.oid.slice(0, 7))} · ${escapeHtml(detail.author)}${when ? ` · ${escapeHtml(when)}` : ""}</small>
        ${detail.body ? `<div style="margin-top:8px">${escapeHtml(detail.body)}</div>` : ""}
      </div>
      <p class="label" style="margin:0 4px 8px">Arquivos (${detail.files.length})</p>
      <div class="list-group">${rows}</div>`;
  }
  return `<section class="section">
    <div class="diff-head">
      <button class="crumb-btn" data-action="git-close-commit" style="color:var(--accent)">← Histórico</button>
      <span class="crumb-btn cur mono">${escapeHtml(detail.oid.slice(0, 7))}</span>
    </div>
    ${body}
  </section>`;
}

function renderProjectGit() {
  if (state.gitDiff) return renderGitDiffView(state.gitDiff);
  if (state.gitCommitDetail) return renderGitCommitDetail(state.gitCommitDetail);
  if (state.gitLoading && !state.gitStatus) {
    return '<section class="section"><div class="list-group"><p class="empty-note">Carregando status do Git…</p></div></section>';
  }
  if (!state.gitStatus) {
    return '<section class="section"><div class="list-group"><p class="empty-note">Sem dados do Git ou desktop ainda sem suporte a Git remoto.</p></div></section>';
  }
  if (!state.gitStatus.is_repo) {
    return '<section class="section"><div class="list-group"><p class="empty-note">Esta pasta não é um repositório Git.</p></div></section>';
  }
  const st = state.gitStatus;
  const ab = [st.ahead ? `↑${st.ahead}` : "", st.behind ? `↓${st.behind}` : ""].filter(Boolean).join(" ");
  const busy = Boolean(state.gitBusyOp) || !connected();
  const bar = `<div class="git-bar">
    <button class="git-branch-pill" data-action="git-refs" aria-label="Branches e refs">
      ${icon("branch", "icon-xs")}
      <span>${escapeHtml(st.branch || "HEAD")}</span>
      ${ab ? `<span class="git-ab">${escapeHtml(ab)}</span>` : ""}
    </button>
    <button class="git-act" data-git-sync="fetch" ${busy ? "disabled" : ""}>${state.gitBusyOp === "fetch" ? "Buscando…" : "Fetch"}</button>
    <button class="git-act" data-git-sync="pull" ${busy ? "disabled" : ""}>${icon("download", "icon-xs")} ${state.gitBusyOp === "pull" ? "Puxando…" : "Pull"}</button>
    <button class="git-act" data-git-sync="push" ${busy ? "disabled" : ""}>${icon("upload", "icon-xs")} ${state.gitBusyOp === "push" ? "Enviando…" : "Push"}</button>
    <button class="git-act" data-action="git-refresh" aria-label="Atualizar Git">${icon("refresh", "icon-xs")}</button>
  </div>`;
  const subBtn = (id, label) => `<button class="seg-option${state.gitSubtab === id ? " active" : ""}" data-git-subtab="${id}" aria-pressed="${state.gitSubtab === id}">${label}</button>`;
  const totalChanges = st.staged.length + st.unstaged.length + st.untracked.length + st.conflicted.length;
  const subtabs = `<div class="seg full" style="margin-bottom:14px" role="group" aria-label="Visão Git">${subBtn("changes", totalChanges ? `Alterações (${totalChanges})` : "Alterações")}${subBtn("history", "Histórico")}</div>`;

  if (state.gitSubtab === "history") {
    const commits = state.gitLog;
    let body;
    if (!state.gitLogLoaded) {
      body = '<p class="empty-note">Carregando histórico e grafo…</p>';
    } else if (!commits.length) {
      body = '<p class="empty-note">Nenhum commit neste repositório.</p>';
    } else {
      body = commits.map((c) => {
        const svg = gitGraphRowSvg(c, { maxLanes: Math.min(state.gitMaxLanes, 6) });
        const refs = (c.refs ?? []).slice(0, 2).map((r) => `<span class="git-ref ${r.is_head ? "head" : r.kind === "tag" ? "tag" : ""}">${escapeHtml(r.name)}</span>`).join("");
        const when = c.time ? relativeTime(c.time * 1000) : "";
        return `<button class="git-commit-item" data-git-commit-open="${escapeHtml(c.oid)}">
          ${svg}
          <span class="git-commit-body">
            <span class="git-commit-top">${refs}<span class="git-commit-subj">${escapeHtml(c.subject)}</span></span>
            <span class="git-commit-meta"><span class="mono">${escapeHtml(c.short)}</span><span>·</span><span>${escapeHtml(c.author)}</span>${when ? `<span>·</span><span>${escapeHtml(when)}</span>` : ""}</span>
          </span>
        </button>`;
      }).join("");
    }
    return `${bar}${subtabs}<div class="list-group">${body}</div>`;
  }

  const secretWarn = state.gitSecretWarning ? `
    <div class="git-secret-warn" role="alert">
      <span>${escapeHtml(state.gitSecretWarning)}</span>
      <div style="display:flex;gap:8px">
        <button type="button" class="button compact subtle" data-action="git-secret-dismiss">Cancelar</button>
        <button type="button" class="button compact danger-soft" data-action="git-commit-force">Comitar mesmo assim</button>
      </div>
    </div>` : "";
  const commitBox = `<form class="git-commit-box" id="git-commit-form">
    <div class="git-commit-row">
      <input id="git-commit-msg" class="field" placeholder="${st.staged.length ? `Mensagem do commit (${st.staged.length} preparado${st.staged.length === 1 ? "" : "s"})…` : "Prepare alterações (+) para comitar…"}" value="${escapeHtml(state.gitCommitDraft)}" autocomplete="off">
      <button type="submit" class="button primary" ${busy || !st.staged.length ? "disabled" : ""}>${state.gitBusyOp === "commit" ? "…" : "Commit"}</button>
    </div>
    ${secretWarn}
  </form>`;
  const lists = totalChanges
    ? [
      renderGitChangeGroup("Conflitos", st.conflicted, "unstaged"),
      renderGitChangeGroup("Preparadas", st.staged, "staged", { stageAction: "unstage", bulkAction: "unstage" }),
      renderGitChangeGroup("Alteradas", st.unstaged, "unstaged", { stageAction: "stage", bulkAction: "stage" }),
      renderGitChangeGroup("Não rastreadas", st.untracked, "untracked", { stageAction: "stage" }),
    ].join("")
    : '<div class="list-group"><p class="empty-note">Árvore de trabalho limpa. Nenhuma alteração pendente.</p></div>';
  return `${bar}${subtabs}${commitBox}${lists}`;
}

function renderProjectFiles(projectName) {
  if (state.fileOpen) {
    const f = state.fileOpen;
    const fileName = f.path.split("/").pop() || f.path;
    let body;
    if (f.loading) {
      body = '<p class="empty-note">Carregando arquivo…</p>';
    } else if (f.binary) {
      body = `<p class="empty-note">Arquivo binário (${escapeHtml(formatBytes(f.size))}). Visualização disponível apenas para texto.</p>`;
    } else {
      const lines = f.content.replace(/\r\n?/g, "\n").split("\n");
      body = `<div class="code-viewer"><div class="code-scroll" style="--term-size:${state.termFontSize}px">${lines.map((line, idx) => `<div class="code-line"><span class="code-ln">${idx + 1}</span><span class="code-txt">${highlightCodeLine(line, f.path)}</span></div>`).join("")}</div></div>`;
    }
    return `<section class="section">
      <div class="crumb-bar">
        <button class="crumb-btn" data-action="close-file" style="color:var(--accent)">← Arquivos</button>
        <span>/</span>
        <span class="crumb-btn cur">${escapeHtml(fileName)}</span>
        ${!f.loading && !f.binary ? `<button class="icon-button" style="margin-left:auto;width:34px;height:34px" data-action="copy-file" aria-label="Copiar código">${icon("copy", "icon-xs")}</button>` : ""}
      </div>
      ${f.truncated ? `<p class="push-hint" style="margin:0 2px 10px">Exibindo os primeiros 256 KB de ${escapeHtml(formatBytes(f.size))}.</p>` : ""}
      ${body}
    </section>`;
  }
  const crumbs = pathCrumbs(state.dirPath);
  const entries = state.dirEntries;
  let body;
  if (state.dirLoading && !state.dirLoaded) {
    body = '<p class="empty-note">Carregando arquivos…</p>';
  } else if (!entries.length) {
    body = '<p class="empty-note">Pasta vazia ou desktop ainda sem suporte a arquivos remotos.</p>';
  } else {
    body = entries.map((entry) => `<button class="tree-row" ${entry.is_dir ? `data-open-dir="${escapeHtml(entry.path)}"` : `data-open-file="${escapeHtml(entry.path)}"`}>
      ${icon(entry.is_dir ? "folder" : "file", "icon-sm")}
      <span class="tree-name">${escapeHtml(entry.name)}</span>
      ${entry.git_status ? '<span class="dot warn" aria-label="Modificado"></span>' : ""}
      ${entry.is_dir ? "" : `<span class="tree-size">${escapeHtml(formatBytes(entry.size))}</span>`}
    </button>`).join("");
  }
  return `<section class="section">
    <div class="crumb-bar">
      ${crumbs.map((c, idx) => `${idx > 0 ? "<span>/</span>" : ""}<button class="crumb-btn${idx === crumbs.length - 1 ? " cur" : ""}" data-open-dir="${escapeHtml(c.path)}">${escapeHtml(idx === 0 ? projectName : c.label)}</button>`).join("")}
      <button class="icon-button" style="margin-left:auto;width:34px;height:34px" data-open-dir="${escapeHtml(state.dirPath)}" aria-label="Atualizar pasta">${icon("refresh", "icon-xs")}</button>
    </div>
    ${state.dirTruncated ? '<p class="push-hint" style="margin:0 2px 8px">Mostrando os primeiros 300 itens.</p>' : ""}
    <div class="list-group">${body}</div>
  </section>`;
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
  const tabBtn = (id, label) => `<button class="seg-option${state.projectTab === id ? " active" : ""}" data-project-tab="${id}" aria-pressed="${state.projectTab === id}">${label}</button>`;
  let content;
  if (state.projectTab === "files" && !readOnly()) {
    content = renderProjectFiles(name);
  } else if (state.projectTab === "git" && !readOnly()) {
    content = renderProjectGit();
  } else if (state.projectTab === "graph" && !readOnly()) {
    content = renderProjectGraph();
  } else if (state.projectTab === "notes" && !readOnly()) {
    content = renderProjectNotes();
  } else {
    content = `${workspace ? renderStartActions(state.projectId) : ""}
    <section class="section">
      <p class="label">${project?.rows.length ? `Abertos (${project.rows.length})` : "Terminais"}</p>
      <div class="list-group">${body}</div>
    </section>`;
  }
  return `<main class="page project-page">
    <header class="project-head">
      <button class="back-link" data-screen="home" aria-label="Voltar">${icon("back", "icon-sm")} Projetos</button>
      <div class="term-title"><strong class="project-title">${escapeHtml(name)}</strong>${path ? `<small class="mono">${escapeHtml(path)}</small>` : ""}</div>
      <span></span>
    </header>
    ${!readOnly() && workspace ? `<div class="activity-bar" role="group" aria-label="Área do projeto">${tabBtn("sessions", "Sessões")}${tabBtn("files", "Arquivos")}${tabBtn("git", "Git")}${tabBtn("graph", "Grafo")}${tabBtn("notes", "Notas")}</div>` : ""}
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    ${content}
  </main>
  ${renderNav("home")}`;
}

function renderHostPill() {
  const label = state.desktop?.name ?? "Desconectado";
  const title = connected() ? label : `${label} · ${connectionStatus().toLowerCase()}`;
  return `<button class="host-pill" data-open-sheet="hosts" aria-label="Trocar computador: ${escapeHtml(title)}">
    <span class="dot ${connected() ? "ok" : ""} ${state.reconnecting ? "pulse" : ""}"></span>
    <span>${escapeHtml(label)}</span>
    ${icon("chev-down", "icon-xs")}
  </button>`;
}

function renderHome() {
  const rows = flattenSessions(state.workspaces, state.statuses, state.activity);
  const items = attentionItems(rows);
  const attention = items.length ? `
    <section class="attention" aria-label="Precisa de você">
      <div class="attention-top">
        <span>Precisa de você</span>
        ${items.length > 1 ? `<span>${items.length} itens</span>` : ""}
      </div>
      <div class="attention-inline-row">
        <div class="copy"><strong>${escapeHtml(items[0].title)}</strong><small>Toque para revisar no terminal</small></div>
        <button class="button compact approve" data-review="${escapeHtml(items[0].id)}">Revisar</button>
      </div>
    </section>` : "";
  const isServer = hasCapability(state.hostCapabilities, "server");
  const canCreateWs = hasCapability(state.hostCapabilities, "create_workspace");
  return `<main class="page">
    <header class="page-head">
      <h1>Orbit</h1>
      <div class="head-actions">
        ${renderHostPill()}
        ${canCreateWs && !readOnly() ? `<button class="circle-btn" data-open-sheet="create-workspace" aria-label="Novo projeto no servidor">${icon("folder", "icon-sm")}</button>` : ""}
        ${readOnly() || !state.workspaces.length ? "" : `<button class="circle-btn" data-open-sheet="quick-new" aria-label="Abrir novo terminal ou agente">${icon("plus", "icon-sm")}</button>`}
        <button class="circle-btn" data-action="refresh" aria-label="Atualizar lista">${icon("refresh", "icon-sm")}</button>
      </div>
    </header>
    ${isServer ? '<p class="push-hint" style="margin:-12px 2px 14px">Conectado ao Orbit Server</p>' : ""}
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
    ${renderLeadDot(tone, info.running)}
    <span class="session-copy"><strong>${escapeHtml(run.task || run.id)}</strong><small>${escapeHtml(run.provider)} · ${done} de ${total}</small></span>
    ${when ? `<time>${escapeHtml(when)}</time>` : ""}
    <span class="saved-chevron">${icon("back", "icon-sm")}</span>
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
    <div class="list-group">${visible.length ? visible.map(renderRunRow).join("") + more : '<p class="empty-note">Nenhuma execução do Orquestrador ainda.</p>'}</div>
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

function renderThemeControl() {
  const opt = (mode, label) => `<button class="seg-option${state.theme === mode ? " active" : ""}" data-theme-set="${mode}" aria-pressed="${state.theme === mode}">${label}</button>`;
  return `<div class="setting-row"><span class="session-copy"><strong>Aparência</strong><small>Tema do app no celular</small></span><div class="seg" role="group" aria-label="Aparência">${opt("system", "Auto")}${opt("dark", "Escuro")}${opt("light", "Claro")}</div></div>`;
}

function renderAccentControl() {
  return `<div class="setting-row"><span class="session-copy"><strong>Cor de destaque</strong><small>Mesma paleta do Orbit desktop</small></span><div class="swatches" role="group" aria-label="Cor de destaque">${ORBIT_ACCENTS.map((hex) => `<button class="swatch${state.accent === hex ? " active" : ""}" data-accent-set="${hex}" style="background:${hex}" aria-label="Cor ${hex}" aria-pressed="${state.accent === hex}"></button>`).join("")}</div></div>`;
}

function renderSettings() {
  return `<main class="page">
    <header class="page-head"><h1>Ajustes</h1></header>
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    <section class="section">
      <p class="label">Computadores</p>
      <div class="list-group">
        ${state.desktops.map(renderDesktopRow).join("")}
        <div class="setting-row">${icon("link")}<span class="session-copy"><strong>Parear outro computador</strong></span><button class="text-button accent" data-action="pair">Abrir</button></div>
      </div>
    </section>
    <section class="section">
      <p class="label">Preferências</p>
      <div class="list-group">
        ${renderThemeControl()}
        ${renderAccentControl()}
        ${renderPushControl()}
        <div class="setting-row">${icon("zap")}<span class="session-copy"><strong>Snippets rápidos</strong><small>${state.snippets.length} comandos salvos para o terminal</small></span><button class="text-button accent" data-open-sheet="snippets">Gerenciar</button></div>
        <div class="setting-row">${icon("lock")}<span class="session-copy"><strong>Trava local do navegador</strong><small>${state.lockConfig ? `Ativa (${state.lockConfig.mode === "webauthn" ? "Passkey / biometria" : "Senha local"})` : "Desligada · protege este navegador"}</small></span>${state.lockConfig ? `<button class="text-button" data-action="lock-now">Bloquear</button><button class="text-button danger" data-action="lock-clear">Remover</button>` : `<button class="text-button accent" data-open-sheet="lock-setup">Configurar</button>`}</div>
        ${hasCapability(state.hostCapabilities, "access_log") ? `<div class="setting-row">${icon("note")}<span class="session-copy"><strong>Log de acessos do servidor</strong><small>Pareamentos, conexões e sessões</small></span><button class="text-button accent" data-action="open-access-log">Ver</button></div>` : ""}
        <div class="setting-row">${icon("refresh")}<span class="session-copy"><strong>Atualizar aplicativo</strong><small>Recarrega a versão mais recente do relay</small></span><button class="text-button accent" data-action="force-reload">Atualizar</button></div>
      </div>
    </section>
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
  const owner = sessionProject(state.workspaces, state.activeSession);
  const status = statusInfo(state.statuses.get(state.activeSession) ?? current?.status);
  const running = sessionIsRunning();
  const keys = [
    ["Ctrl C", "^C"],
    ["Tab", "Tab"],
    ["Esc", "Esc"],
    ["↑", "arrow-up"],
    ["↓", "arrow-down"],
    ["Enter", "↵"],
    ["Sim", "y↵"],
    ["Não", "n↵"],
  ];
  const keyLabel = { "↑": "Seta para cima", "↓": "Seta para baixo", "Ctrl C": "Interromper (Ctrl C)", Enter: "Enter", Sim: "Responder sim (y)", "Não": "Responder não (n)" };
  const subtitle = owner && owner.sessions.length > 1
    ? `${owner.name} · ${owner.sessions.length} abas`
    : (connected() ? status.label : "Offline");
  const titleBlock = `<button class="term-switcher" data-open-sheet="tabs" aria-label="Trocar aba do projeto">
    ${renderLeadDot(status.tone === "muted" ? "" : status.tone, running)}
    <span class="term-title"><strong>${escapeHtml(current?.title ?? "Terminal")}</strong><small>${escapeHtml(subtitle)}</small></span>
    ${owner && !readOnly() ? icon("chev-down", "icon-xs") : ""}
  </button>`;
  return `<div class="term">
    <header class="term-head">
      <button class="icon-button" data-screen="${state.returnScreen}" aria-label="Voltar">${icon("back")}</button>
      ${titleBlock}
      <button class="icon-button" data-action="menu" aria-label="Mais opções" aria-expanded="${state.menuOpen}">${icon("ellipsis")}</button>
    </header>
    <div class="terminal-output" id="terminal-output" role="log" aria-label="Saída do terminal" style="--term-size:${state.termFontSize}px">${renderTerminalBody()}</div>
    <button class="jump-bottom" id="jump-bottom" data-action="jump-bottom" aria-label="Ir para o final" ${state.scrolledAway ? "" : "hidden"}>${icon("arrow-down", "icon-sm")}</button>
    ${state.error ? `<p class="notice" style="margin:0 16px 8px">${escapeHtml(state.error)}</p>` : ""}
    ${readOnly() ? `<div class="term-dock"><p class="empty-note" style="margin:0;padding:4px">Só leitura: esta aba foi compartilhada com você.</p></div>` : `<div class="term-dock">
      <div class="key-strip">
        <button class="key-button tinted" data-open-sheet="snippets" aria-label="Comandos rápidos">Snippets</button>
        ${keys.map(([key, glyph]) => `<button class="key-button" data-key="${key}" aria-label="Enviar ${keyLabel[key] ?? key}">${glyph.startsWith("arrow") ? icon(glyph, "icon-sm") : glyph}</button>`).join("")}
      </div>
      <form class="composer" id="terminal-form">
        <span class="prompt-mark" aria-hidden="true">$</span>
        <input id="terminal-input" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" enterkeyhint="send" placeholder="Comando ou mensagem…" aria-label="Comando do terminal">
        <button type="button" class="composer-tool" data-open-sheet="long-prompt" aria-label="Mensagem longa">${icon("expand", "icon-xs")}</button>
        <button class="send-button" aria-label="Enviar">${icon("send", "icon-sm")}</button>
      </form>
    </div>`}
  </div>`;
}

function renderNewAgent() {
  const selected = state.agentWorkspace ?? state.projectId;
  const workspaceOptions = state.workspaces.map((workspace) =>
    `<option value="${escapeHtml(workspace.id)}" ${String(workspace.id) === selected ? "selected" : ""}>${escapeHtml(workspace.name)}</option>`).join("");
  const starting = state.starting?.kind === "agent";
  const canPerms = hasCapability(state.hostCapabilities, "agent_permissions") || hasCapability(state.hostCapabilities, "server");
  const permOpt = (skip, label) => `<button type="button" class="seg-option${state.agentSkipPermissions === skip ? " active" : ""}" data-agent-skip="${skip ? "1" : "0"}" aria-pressed="${state.agentSkipPermissions === skip}">${label}</button>`;
  return `<main class="page">
    <header class="page-head">
      <h1>Agentes</h1>
      ${renderHostPill()}
    </header>
    <form class="agent-form" id="agent-form">
      ${state.error ? `<p class="notice">${escapeHtml(state.error)}</p>` : ""}
      <label>Projeto<select class="field" id="agent-workspace" required>${workspaceOptions}</select></label>
      <label>Provedor<select class="field" id="agent-provider"><option value="">Automático</option><option value="claude">Claude</option><option value="codex">Codex</option><option value="gemini">Gemini</option><option value="agy">Antigravity</option></select></label>
      ${canPerms ? `<label>Permissões no servidor<div class="seg full" role="group" aria-label="Modo de permissões">${permOpt(false, "Pedir permissão")}${permOpt(true, "Pular permissões")}</div></label>` : ""}
      <label>O que você quer fazer? (opcional)<textarea class="field prompt-field" id="agent-prompt" placeholder="Descreva a tarefa, ou deixe em branco para só abrir o agente…"></textarea></label>
      <button class="button primary large wide" type="submit" ${starting || !connected() ? "disabled" : ""}>${icon("plus", "icon-sm")} ${starting ? "Iniciando…" : "Iniciar agente"}</button>
    </form>
  </main>
  ${renderNav("new-agent")}`;
}

function renderWideShell() {
  const isServer = hasCapability(state.hostCapabilities, "server");
  const canClose = hasCapability(state.hostCapabilities, "close_session");
  const canCreateWs = hasCapability(state.hostCapabilities, "create_workspace");
  const activeWs = state.workspaces.find((w) => String(w.id) === String(state.projectId)) ?? state.workspaces[0] ?? null;
  if (activeWs && !state.projectId) state.projectId = String(activeWs.id);
  const wsSessions = activeWs?.sessions ?? [];
  const sidebarWorkspaces = state.workspaces.length
    ? state.workspaces.map((ws) => {
      const wsId = String(ws.id);
      const isCurWs = activeWs && String(activeWs.id) === wsId;
      const sessions = (ws.sessions ?? []).map((s) => {
        const st = statusInfo(state.statuses.get(s.id) ?? s.status);
        const cur = s.id === state.activeSession;
        return `<div class="ds-sess-row${cur ? " active" : ""}">
          <button style="flex:1;min-width:0;display:flex;align-items:center;gap:7px;text-align:left" data-session="${escapeHtml(s.id)}">
            ${renderLeadDot(st.tone === "muted" ? "" : st.tone, (state.statuses.get(s.id) ?? s.status) === "running")}
            <span class="ds-sess-label">${escapeHtml(s.title)}</span>
          </button>
          ${canClose ? `<button class="ds-tab-close" data-close-session="${escapeHtml(s.id)}" aria-label="Fechar ${escapeHtml(s.title)}">${icon("x", "icon-xs")}</button>` : ""}
        </div>`;
      }).join("");
      return `<div class="ds-ws-block">
        <div class="ds-ws-row${isCurWs ? " active" : ""}">
          <button class="ds-ws-name" data-wide-ws="${escapeHtml(wsId)}" data-project="${escapeHtml(wsId)}">${escapeHtml(ws.name)}</button>
          <button class="ds-ws-act" data-start-terminal="${escapeHtml(wsId)}" title="Novo terminal (Alt+T)" aria-label="Novo terminal em ${escapeHtml(ws.name)}">${icon("plus", "icon-xs")}</button>
          <button class="ds-ws-act" data-start-agent="${escapeHtml(wsId)}" title="Novo agente" aria-label="Novo agente em ${escapeHtml(ws.name)}">${icon("bot", "icon-xs")}</button>
        </div>
        ${sessions}
      </div>`;
    }).join("")
    : '<p class="empty-note">Nenhum projeto aberto.</p>';

  const tabs = wsSessions.map((s) => {
    const cur = s.id === state.activeSession && state.widePanel === "terminal";
    const st = statusInfo(state.statuses.get(s.id) ?? s.status);
    return `<div class="ds-tab${cur ? " active" : ""}">
      <button style="display:inline-flex;align-items:center;gap:7px;min-width:0;flex:1" data-session="${escapeHtml(s.id)}">
        <span class="dot ${st.tone === "muted" ? "" : st.tone}"></span>
        <span class="ds-tab-title">${escapeHtml(s.title)}</span>
      </button>
      ${canClose ? `<button class="ds-tab-close" data-close-session="${escapeHtml(s.id)}" aria-label="Fechar aba">${icon("x", "icon-xs")}</button>` : ""}
    </div>`;
  }).join("");

  const panelBtn = (id, label) => `<button class="seg-option${state.widePanel === id ? " active" : ""}" data-wide-panel="${id}" aria-pressed="${state.widePanel === id}">${label}</button>`;
  let mainBody;
  if (state.widePanel === "files" && activeWs) {
    mainBody = `<div class="ds-panel-scroll">${renderProjectFiles(activeWs.name)}</div>`;
  } else if (state.widePanel === "git" && activeWs) {
    mainBody = `<div class="ds-panel-scroll">${renderProjectGit()}</div>`;
  } else if (state.widePanel === "graph" && activeWs) {
    mainBody = `<div class="ds-panel-scroll">${renderProjectGraph()}</div>`;
  } else if (state.widePanel === "notes" && activeWs) {
    mainBody = `<div class="ds-panel-scroll">${renderProjectNotes()}</div>`;
  } else if (state.activeSession) {
    mainBody = `<div class="ds-xterm-wrap" id="xterm-host" aria-label="Terminal interativo"></div>`;
  } else {
    mainBody = `<div class="ds-empty">
      <p>${activeWs ? `Selecione um terminal ou abra um novo em ${escapeHtml(activeWs.name)}.` : "Conecte um servidor ou desktop Orbit."}</p>
      ${activeWs ? `<div style="display:flex;gap:8px"><button class="button primary" data-start-terminal="${escapeHtml(String(activeWs.id))}">${icon("terminal", "icon-sm")} Novo terminal</button><button class="button subtle" data-start-agent="${escapeHtml(String(activeWs.id))}">${icon("bot", "icon-sm")} Novo agente</button></div>` : ""}
      <p class="push-hint">Atalhos: Alt+T nova aba · Alt+W fechar · Alt+[ / Alt+] trocar · Alt+K paleta</p>
    </div>`;
  }

  return `<div class="desktop-shell" data-layout="wide">
    <aside class="ds-sidebar" aria-label="Projetos e sessões">
      <div class="ds-head">
        <h1>Orbit ${isServer ? '<span class="ds-badge">Server</span>' : ""}</h1>
        ${renderHostPill()}
      </div>
      <div class="ds-scroll">
        <div>
          <div class="ds-group-head">
            <span>Projetos</span>
            ${canCreateWs ? `<button class="ds-ws-act" data-open-sheet="create-workspace" title="Novo projeto" aria-label="Novo projeto">${icon("plus", "icon-xs")}</button>` : ""}
          </div>
          ${sidebarWorkspaces}
        </div>
      </div>
      <div class="ds-foot">
        <button data-screen="new-agent" title="Agentes">${icon("bot", "icon-xs")} Agentes</button>
        <button data-screen="usage" title="Uso e cotas">${icon("chart", "icon-xs")} Uso</button>
        <button data-screen="settings" title="Ajustes">${icon("sliders", "icon-xs")} Ajustes</button>
      </div>
    </aside>
    <section class="ds-main">
      <header class="ds-topbar">
        <div class="ds-tabs" role="tablist">
          ${tabs}
          ${activeWs ? `<button class="ds-ws-act" data-start-terminal="${escapeHtml(String(activeWs.id))}" title="Novo terminal (Alt+T)" aria-label="Novo terminal">${icon("plus", "icon-xs")}</button>` : ""}
        </div>
        ${activeWs ? `<div class="seg" role="group" aria-label="Painel">${panelBtn("terminal", "Terminal")}${panelBtn("files", "Arquivos")}${panelBtn("git", "Git")}${panelBtn("graph", "Grafo")}${panelBtn("notes", "Notas")}</div>` : ""}
        <button class="ds-ws-act" data-open-sheet="palette" title="Paleta (Alt+K)" aria-label="Paleta rápida">${icon("zap", "icon-xs")}</button>
        <button class="ds-ws-act" data-action="refresh" title="Atualizar" aria-label="Atualizar">${icon("refresh", "icon-xs")}</button>
      </header>
      ${state.error ? `<p class="notice" style="margin:10px 14px 0" role="alert">${escapeHtml(state.error)}</p>` : ""}
      <div class="ds-body">${mainBody}</div>
    </section>
  </div>`;
}

function renderLockScreen() {
  const mode = state.lockConfig?.mode ?? "password";
  return `<section class="lock-screen" id="lock-screen">
    ${renderBrand()}
    <h1>Orbit bloqueado</h1>
    <p>Confirme sua identidade local antes de abrir o servidor.</p>
    ${state.lockError ? `<p class="notice" role="alert">${escapeHtml(state.lockError)}</p>` : ""}
    ${mode === "webauthn"
      ? `<button class="button primary large wide" id="lock-webauthn-btn">${icon("lock", "icon-sm")} Desbloquear com Passkey</button>`
      : `<form class="lock-form" id="lock-unlock-form">
          <input id="lock-pass-input" class="field" type="password" autocomplete="current-password" placeholder="Senha local" required>
          <button type="submit" class="button primary large wide">Desbloquear</button>
        </form>`}
  </section>`;
}

function renderNav(active) {
  const hasAttention = state.approvals.size > 0 || flattenSessions(state.workspaces, state.statuses, state.activity).some((r) => r.info.attention);
  const item = (screen, name, label, dot = false) => `<button class="tab-item ${active === screen ? "active" : ""}" data-screen="${screen}" ${active === screen ? 'aria-current="page"' : ""}>${icon(name)}<span>${label}</span>${dot ? '<span class="tab-badge-dot"></span>' : ""}</button>`;
  return `<nav class="tab-bar" aria-label="Navegação principal"><div>
    ${item("home", "home", "Início", hasAttention)}${readOnly() ? "" : item("new-agent", "bot", "Agentes")}${readOnly() ? "" : item("usage", "chart", "Uso")}${item("settings", "sliders", "Ajustes")}
  </div></nav>`;
}

function renderSheet() {
  if (state.menuOpen) {
    const modeOpt = (mode, label) => `<button class="seg-option${state.termView === mode ? " active" : ""}" data-term-view="${mode}" aria-pressed="${state.termView === mode}">${label}</button>`;
    return `<div class="approval-overlay" data-action="menu-close"><div class="approval-sheet" role="menu">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Opções do terminal</h3></div>
      <div class="sheet-stack">
        <div class="seg full" role="group" aria-label="Modo de exibição">${modeOpt("blocks", "Blocos")}${modeOpt("screen", "Tela inteira")}</div>
        <div class="list-group">
          <div class="sheet-row">
            <div><strong>Tamanho da fonte</strong><small class="mono">${state.termFontSize} px</small></div>
            <div style="display:flex;gap:6px">
              <button class="button compact subtle" data-font-delta="-1" aria-label="Diminuir fonte">A-</button>
              <button class="button compact subtle" data-font-delta="1" aria-label="Aumentar fonte">A+</button>
            </div>
          </div>
          <button class="sheet-row" role="menuitem" data-action="copy-output"><strong>Copiar saída visível</strong>${icon("copy", "icon-sm")}</button>
          <button class="sheet-row" role="menuitem" data-action="clear"><strong>Limpar tela</strong>${icon("refresh", "icon-sm")}</button>
          <button class="sheet-row" role="menuitem" data-screen="home"><strong>Voltar ao início</strong>${icon("home", "icon-sm")}</button>
        </div>
        ${readOnly() ? "" : `<button class="button danger-soft wide" role="menuitem" data-action="send-interrupt">Interromper processo (Ctrl+C)</button>`}
        ${!readOnly() && hasCapability(state.hostCapabilities, "close_session") && state.activeSession ? `<button class="button danger-soft wide" role="menuitem" data-close-session="${escapeHtml(state.activeSession)}">Fechar terminal no servidor</button>` : ""}
      </div>
    </div></div>`;
  }
  if (!state.sheet) return "";
  if (state.sheet === "hosts") {
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Trocar computador">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Computadores</h3><button class="text-button accent" data-action="pair" style="min-height:36px">Parear novo</button></div>
      <div class="list-group">
        ${state.desktops.map((d) => {
          const cur = state.desktop?.id === d.id;
          return `<button class="sheet-row" data-switch="${escapeHtml(d.id)}">
            <span style="display:flex;align-items:center;gap:12px;min-width:0;flex:1">
              <span class="dot ${cur && connected() ? "ok" : ""}"></span>
              <span class="session-copy"><strong>${escapeHtml(d.name)}</strong><small>${escapeHtml(cur ? connectionStatus() : hostName(d.relayUrl))}</small></span>
            </span>
            ${cur ? `<span style="color:var(--accent)">${icon("check", "icon-sm")}</span>` : ""}
          </button>`;
        }).join("")}
      </div>
    </div></div>`;
  }
  if (state.sheet === "quick-new") {
    const projects = groupByProject(state.workspaces, state.statuses, state.activity);
    const target = projects.find((p) => p.id === state.projectId) ?? projects[0];
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Abrir novo">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Novo em ${escapeHtml(target?.name ?? "projeto")}</h3></div>
      ${target ? renderStartActions(target.id) : '<p class="empty-note">Nenhum projeto aberto.</p>'}
      ${projects.length > 1 ? `<p class="label" style="margin:0 4px 8px">Ou escolha outro projeto</p><div class="list-group">${projects.map((p) => `<button class="sheet-row" data-project="${escapeHtml(p.id)}"><strong>${escapeHtml(p.name)}</strong><small>${escapeHtml(projectSummary(p))}</small></button>`).join("")}</div>` : ""}
    </div></div>`;
  }
  if (state.sheet === "tabs") {
    const owner = sessionProject(state.workspaces, state.activeSession);
    if (!owner) return "";
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Abas do projeto">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${escapeHtml(owner.name)}</h3>${readOnly() ? "" : `<button class="text-button accent" data-start-terminal="${escapeHtml(owner.id)}" style="min-height:36px">+ Nova aba</button>`}</div>
      <div class="list-group">
        ${owner.sessions.map((s) => {
          const st = statusInfo(state.statuses.get(s.id) ?? s.status);
          const cur = s.id === state.activeSession;
          return `<button class="sheet-row" data-session="${escapeHtml(s.id)}">
            <span style="display:flex;align-items:center;gap:12px;min-width:0;flex:1">
              ${renderLeadDot(st.tone === "muted" ? "" : st.tone, (state.statuses.get(s.id) ?? s.status) === "running")}
              <span class="session-copy"><strong class="mono">${escapeHtml(s.title)}</strong><small>${escapeHtml(st.label)}</small></span>
            </span>
            ${cur ? `<span style="color:var(--accent)">${icon("check", "icon-sm")}</span>` : ""}
          </button>`;
        }).join("")}
      </div>
    </div></div>`;
  }
  if (state.sheet === "snippets") {
    const inTerminal = state.screen === "terminal" && !readOnly();
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Snippets rápidos">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Snippets rápidos</h3></div>
      <div class="sheet-stack">
        <div class="list-group">
          ${state.snippets.length ? state.snippets.map((item, idx) => `<div class="sheet-row">
            <button style="flex:1;min-width:0;text-align:left;padding:0" ${inTerminal ? `data-run-snippet="${idx}"` : ""}>
              <strong>${escapeHtml(item.label)}</strong>
              <small class="mono">${escapeHtml(item.command)}</small>
            </button>
            ${inTerminal ? `<button class="text-button accent" style="min-height:36px;padding:0 8px" data-run-snippet="${idx}">Enviar</button>` : ""}
            <button class="icon-button" style="width:36px;height:36px" data-del-snippet="${idx}" aria-label="Remover snippet">${icon("trash", "icon-xs")}</button>
          </div>`).join("") : '<p class="empty-note">Nenhum snippet salvo ainda.</p>'}
        </div>
        <form class="sheet-stack" id="snippet-form">
          <input class="field" id="snippet-label" maxlength="40" placeholder="Nome curto (ex.: Testes)">
          <input class="field mono" id="snippet-cmd" maxlength="500" placeholder="Comando (ex.: cargo test)" required>
          <button class="button primary wide" type="submit">${icon("plus", "icon-sm")} Adicionar snippet</button>
        </form>
      </div>
    </div></div>`;
  }
  if (state.sheet === "git-refs") {
    const refs = state.gitRefs;
    const renderBranch = (b, isRemote) => {
      const ab = [b.ahead ? `↑${b.ahead}` : "", b.behind ? `↓${b.behind}` : ""].filter(Boolean).join(" ");
      return `<button class="sheet-row" data-git-checkout="${escapeHtml(b.name)}" data-git-remote="${isRemote ? "1" : "0"}">
        <span style="min-width:0;flex:1"><strong class="mono">${escapeHtml(b.name)}</strong>${ab ? `<small>${escapeHtml(ab)}</small>` : ""}</span>
        ${b.is_head ? `<span style="color:var(--accent)">${icon("check", "icon-sm")}</span>` : ""}
      </button>`;
    };
    const body = state.gitRefsLoading && !refs
      ? '<div class="list-group"><p class="empty-note">Carregando branches e stashes…</p></div>'
      : !refs
        ? '<div class="list-group"><p class="empty-note">Nenhuma referência carregada.</p></div>'
        : `<div class="sheet-stack">
          ${refs.locals?.length ? `<div><p class="label" style="margin:0 4px 6px">Branches locais (${refs.locals.length})</p><div class="list-group">${refs.locals.map((b) => renderBranch(b, false)).join("")}</div></div>` : ""}
          ${refs.remotes?.length ? `<div><p class="label" style="margin:0 4px 6px">Remotas (${refs.remotes.length})</p><div class="list-group">${refs.remotes.slice(0, 25).map((b) => renderBranch(b, true)).join("")}</div></div>` : ""}
          ${refs.stashes?.length ? `<div><p class="label" style="margin:0 4px 6px">Stashes (${refs.stashes.length})</p><div class="list-group">${refs.stashes.map((s) => `<div class="sheet-row"><span style="min-width:0;flex:1"><strong class="mono">${escapeHtml(s.selector)}</strong><small>${escapeHtml(s.title)}</small></span></div>`).join("")}</div></div>` : ""}
          ${refs.tags?.length ? `<div><p class="label" style="margin:0 4px 6px">Tags (${refs.tags.length})</p><div class="list-group">${refs.tags.slice(0, 20).map((t) => `<div class="sheet-row"><strong class="mono">${escapeHtml(t)}</strong></div>`).join("")}</div></div>` : ""}
        </div>`;
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Branches e refs">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Branches e refs</h3></div>
      ${body}
    </div></div>`;
  }
  if (state.sheet === "create-workspace") {
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Novo projeto no servidor">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Novo projeto no servidor</h3></div>
      <form class="sheet-stack" id="create-ws-form">
        <input class="field" id="create-ws-name" maxlength="80" placeholder="Nome do projeto (ex.: api)" required>
        <input class="field mono" id="create-ws-path" placeholder="Caminho dentro de allowed_roots (ex.: /home/orbit/projects/api)" required>
        <div class="decision-actions">
          <button type="button" class="button subtle" data-action="sheet-close">Cancelar</button>
          <button type="submit" class="button primary">Criar</button>
        </div>
      </form>
    </div></div>`;
  }
  if (state.sheet === "access-log") {
    const body = state.accessLogLoading && !state.accessLog.length
      ? '<p class="empty-note">Carregando log de acessos…</p>'
      : state.accessLog.length
        ? `<pre class="note-pre" style="max-height:55dvh;margin:0">${escapeHtml(state.accessLog.join("\n"))}</pre>`
        : '<p class="empty-note">Nenhum registro ainda.</p>';
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Log de acessos">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Log de acessos</h3><button class="text-button accent" data-action="open-access-log" style="min-height:32px">Atualizar</button></div>
      ${body}
    </div></div>`;
  }
  if (state.sheet === "palette") {
    const rows = flattenSessions(state.workspaces, state.statuses, state.activity);
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Paleta rápida">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Ir para sessão</h3></div>
      <div class="list-group">
        ${rows.length ? rows.map((r) => `<button class="sheet-row" data-session="${escapeHtml(r.id)}"><strong class="mono">${escapeHtml(r.title)}</strong><small>${escapeHtml(r.folder || r.info.label)}</small></button>`).join("") : '<p class="empty-note">Nenhuma sessão aberta.</p>'}
      </div>
    </div></div>`;
  }
  if (state.sheet === "lock-setup") {
    const hasPasskey = typeof window !== "undefined" && Boolean(window.PublicKeyCredential && navigator.credentials?.create);
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Configurar trava local">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Trava local do navegador</h3></div>
      <div class="sheet-stack">
        ${hasPasskey ? `<button class="button subtle wide" data-action="lock-register-webauthn">${icon("lock", "icon-sm")} Usar Passkey / Biometria</button>` : ""}
        <form class="sheet-stack" id="lock-setup-form">
          <input class="field" id="lock-setup-pass" type="password" minlength="4" placeholder="Definir senha local (mín. 4 caracteres)" required>
          <button type="submit" class="button primary wide">Ativar trava com senha</button>
        </form>
      </div>
    </div></div>`;
  }
  if (state.sheet === "long-prompt") {
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="Mensagem longa">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>Mensagem longa</h3></div>
      <form class="sheet-stack" id="long-prompt-form">
        <textarea class="field prompt-field" id="long-prompt-text" placeholder="Escreva ou cole instruções detalhadas para o terminal ou agente…">${escapeHtml(state.longPromptDraft)}</textarea>
        <div class="decision-actions">
          <button type="button" class="button subtle" data-action="sheet-close">Cancelar</button>
          <button type="submit" class="button primary">Enviar</button>
        </div>
      </form>
    </div></div>`;
  }
  return "";
}

function renderApprovals() {
  return `<div class="approval-sheet"><div class="sheet-grabber"></div><p class="label">Precisa de você</p>${Array.from(state.approvals.values()).map((approval) => `
    <article class="approval-item" data-approval="${escapeHtml(approval.id)}">
      <p>${escapeHtml(approval.summary)}</p>
      <div class="decision-actions">
        <button class="button approve" data-approve="${escapeHtml(approval.id)}">${icon("check", "icon-sm")} Aprovar</button>
        <button class="button subtle" data-reject="${escapeHtml(approval.id)}">${icon("x", "icon-sm")} Rejeitar</button>
      </div>
    </article>`).join("")}</div>`;
}

function render() {
  if (state.locked && state.lockConfig) {
    app.innerHTML = renderLockScreen();
    bindLockEvents();
    return;
  }
  const useWide = state.wideMode && !readOnly() && state.desktop && (state.screen === "home" || state.screen === "project" || state.screen === "terminal");
  let content;
  if (state.screen === "pairing") {
    content = renderPairing();
  } else if (useWide) {
    content = renderWideShell();
  } else if (state.screen === "terminal") {
    content = renderTerminal();
  } else if (state.screen === "new-agent") {
    content = renderNewAgent();
  } else if (state.screen === "usage") {
    content = renderUsage();
  } else if (state.screen === "settings") {
    content = renderSettings();
  } else if (state.screen === "graph") {
    content = renderGraph();
  } else if (state.screen === "project") {
    content = renderProject();
  } else {
    content = renderHome();
  }
  const sheetOverlay = state.screen !== "pairing" ? renderSheet() : "";
  const approvalOverlay = state.screen !== "pairing" && state.approvals.size
    ? `<div class="approval-overlay" role="dialog" aria-modal="true" aria-label="Aprovação pendente">${renderApprovals()}</div>`
    : "";
  const graphScroll = $("#graph-scroll")?.scrollLeft ?? 0;
  const prevTermOut = $("#terminal-output");
  const prevTermScroll = prevTermOut ? { top: prevTermOut.scrollTop, away: state.scrolledAway } : null;
  // Status updates re-render the whole screen: preserve half-typed drafts and focus.
  const activeEl = document.activeElement;
  const captureInput = (selector) => {
    const el = $(selector);
    if (!el) return null;
    return {
      value: el.value,
      focused: activeEl === el,
      start: el.selectionStart,
      end: el.selectionEnd,
    };
  };
  const renameInput = $(".rename-form input");
  const renameDraft = renameInput
    ? { id: renameInput.form.dataset.renameForm, value: renameInput.value, focused: activeEl === renameInput }
    : null;
  const termDraft = captureInput("#terminal-input");
  const agentDraft = captureInput("#agent-prompt");
  const longDraft = captureInput("#long-prompt-text");
  const gitCommitDraft = captureInput("#git-commit-msg");
  const orchDraft = captureInput("#orch-task-input");
  const noteSearchDraft = captureInput("#note-search");
  const noteEditDraft = captureInput("#note-edit-text");
  const noteNewTitleDraft = captureInput("#note-new-title");
  const noteNewBodyDraft = captureInput("#note-new-body");
  if (longDraft) state.longPromptDraft = longDraft.value;
  if (gitCommitDraft) state.gitCommitDraft = gitCommitDraft.value;
  if (orchDraft) state.orchTaskDraft = orchDraft.value;
  if (noteEditDraft) state.noteEditDraft = noteEditDraft.value;
  if (noteNewTitleDraft) state.noteNewTitle = noteNewTitleDraft.value;
  if (noteNewBodyDraft) state.noteNewBody = noteNewBodyDraft.value;

  app.innerHTML = content + sheetOverlay + approvalOverlay;
  bindEvents();

  const restoreInput = (selector, draft) => {
    const el = $(selector);
    if (!el || !draft) return;
    el.value = draft.value;
    if (draft.focused) {
      el.focus();
      try {
        if (typeof draft.start === "number" && typeof draft.end === "number") {
          el.setSelectionRange(draft.start, draft.end);
        }
      } catch {
        // Ignore selection errors on unsupported inputs.
      }
    }
  };
  const restored = $(".rename-form input");
  if (restored && renameDraft && restored.form.dataset.renameForm === renameDraft.id) {
    restored.value = renameDraft.value;
    if (renameDraft.focused) restored.focus();
  }
  restoreInput("#terminal-input", termDraft);
  restoreInput("#agent-prompt", agentDraft);
  restoreInput("#long-prompt-text", longDraft);
  restoreInput("#git-commit-msg", gitCommitDraft);
  restoreInput("#orch-task-input", orchDraft);
  restoreInput("#note-search", noteSearchDraft);
  restoreInput("#note-edit-text", noteEditDraft);
  restoreInput("#note-new-title", noteNewTitleDraft);
  restoreInput("#note-new-body", noteNewBodyDraft);

  attachScan();
  mountXtermIntoHost();
  const output = $("#terminal-output");
  if (output) {
    if (prevTermScroll?.away) {
      output.scrollTop = prevTermScroll.top;
    } else {
      output.scrollTop = output.scrollHeight;
    }
    updateJumpButton(output);
  }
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
      state.sheet = null;
      if (desktop && desktop.id !== state.desktop?.id) {
        switchDesktop(desktop);
      } else {
        render();
      }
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
    button.addEventListener("click", () => { state.menuOpen = true; state.sheet = null; render(); });
  });
  app.querySelectorAll('[data-action="menu-close"]').forEach((overlay) => {
    overlay.addEventListener("click", (event) => {
      if (event.target !== overlay) return;
      state.menuOpen = false;
      render();
    });
  });
  app.querySelectorAll("[data-open-sheet]").forEach((button) => {
    button.addEventListener("click", () => {
      const target = button.dataset.openSheet;
      if (target === "tabs" && !sessionProject(state.workspaces, state.activeSession)) return;
      state.menuOpen = false;
      state.sheet = target;
      render();
      if (target === "long-prompt") $("#long-prompt-text")?.focus();
    });
  });
  app.querySelectorAll('[data-action="sheet-close"]').forEach((el) => {
    el.addEventListener("click", (event) => {
      if (el.classList.contains("approval-overlay") && event.target !== el) return;
      state.sheet = null;
      render();
    });
  });
  app.querySelectorAll('[data-action="clear"]').forEach((button) => {
    button.addEventListener("click", () => {
      state.term.clearHistory();
      state.menuOpen = false;
      state.scrolledAway = false;
      render();
      showToast("Tela limpa");
    });
  });
  app.querySelectorAll('[data-action="copy-output"]').forEach((button) => {
    button.addEventListener("click", async () => {
      const text = state.term.text();
      state.menuOpen = false;
      render();
      try {
        await navigator.clipboard.writeText(text);
        showToast("Saída copiada");
      } catch {
        setError("Não foi possível copiar para a área de transferência.");
      }
    });
  });
  app.querySelectorAll('[data-action="send-interrupt"]').forEach((button) => {
    button.addEventListener("click", () => {
      state.menuOpen = false;
      sendApp({ type: "input", session_id: state.activeSession, data: KEY_SEQUENCES["Ctrl C"] });
      render();
      showToast("Ctrl+C enviado");
    });
  });
  app.querySelectorAll("[data-term-view]").forEach((button) => {
    button.addEventListener("click", () => {
      saveTermView(button.dataset.termView);
      render();
    });
  });
  app.querySelectorAll("[data-font-delta]").forEach((button) => {
    button.addEventListener("click", () => {
      saveTermFontSize(state.termFontSize + Number(button.dataset.fontDelta));
      render();
    });
  });
  app.querySelectorAll("[data-theme-set]").forEach((button) => {
    button.addEventListener("click", () => {
      applyTheme(button.dataset.themeSet);
      render();
    });
  });
  app.querySelectorAll('[data-action="jump-bottom"]').forEach((button) => {
    button.addEventListener("click", () => {
      const output = $("#terminal-output");
      if (!output) return;
      state.scrolledAway = false;
      output.scrollTop = output.scrollHeight;
      updateJumpButton(output);
    });
  });
  $("#terminal-output")?.addEventListener("scroll", (event) => {
    updateJumpButton(event.currentTarget);
  }, { passive: true });
  app.querySelectorAll("[data-run-snippet]").forEach((button) => {
    button.addEventListener("click", () => {
      const item = state.snippets[Number(button.dataset.runSnippet)];
      if (!item) return;
      state.sheet = null;
      sendTerminalText(item.command);
      render();
      showToast(`Enviado: ${item.label}`);
    });
  });
  app.querySelectorAll("[data-del-snippet]").forEach((button) => {
    button.addEventListener("click", () => {
      saveSnippets(removeSnippet(state.snippets, Number(button.dataset.delSnippet)));
      render();
    });
  });
  $("#snippet-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const label = $("#snippet-label")?.value ?? "";
    const command = $("#snippet-cmd")?.value ?? "";
    if (!command.trim()) return;
    saveSnippets(addSnippet(state.snippets, label, command));
    render();
    showToast("Snippet salvo");
  });
  $("#long-prompt-text")?.addEventListener("input", (event) => {
    state.longPromptDraft = event.target.value;
  });
  $("#long-prompt-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const text = ($("#long-prompt-text")?.value ?? "").trim();
    if (!text) return;
    state.longPromptDraft = "";
    state.sheet = null;
    sendTerminalText(text);
    render();
    showToast("Mensagem enviada");
  });
  app.querySelectorAll('[data-action="force-reload"]').forEach((button) => {
    button.addEventListener("click", async () => {
      try {
        if ("serviceWorker" in navigator) {
          const regs = await navigator.serviceWorker.getRegistrations();
          await Promise.all(regs.map((r) => r.update().catch(() => {})));
        }
        if ("caches" in window) {
          const keys = await caches.keys();
          await Promise.all(keys.map((k) => caches.delete(k)));
        }
      } finally {
        window.location.reload();
      }
    });
  });
  app.querySelectorAll("[data-project]").forEach((button) => {
    button.addEventListener("click", () => {
      const nextId = button.dataset.project;
      if (state.projectId !== nextId) {
        state.projectId = nextId;
        state.projectTab = "sessions";
        state.dirPath = "";
        state.dirEntries = [];
        state.dirLoaded = false;
        state.dirLoading = false;
        state.fileOpen = null;
        state.gitSubtab = "changes";
        state.gitStatus = null;
        state.gitLoading = false;
        state.gitLog = [];
        state.gitMaxLanes = 1;
        state.gitLogLoaded = false;
        state.gitDiff = null;
        state.gitCommitDetail = null;
        state.gitRefs = null;
        state.gitCommitDraft = "";
        state.gitSecretWarning = "";
        state.gitBusyOp = "";
        state.notesList = [];
        state.notesVaultName = "";
        state.notesLoading = false;
        state.notesLoaded = false;
        state.notesSearch = "";
        state.noteOpen = null;
        state.noteEditing = false;
        state.noteCreating = false;
      }
      setScreen("project");
      window.scrollTo(0, 0);
    });
  });
  app.querySelectorAll("[data-project-tab]").forEach((button) => {
    button.addEventListener("click", () => {
      const tab = button.dataset.projectTab;
      state.projectTab = tab;
      state.fileOpen = null;
      state.gitDiff = null;
      state.gitCommitDetail = null;
      state.noteOpen = null;
      state.noteEditing = false;
      state.noteCreating = false;
      if (tab === "files" && !state.dirLoaded) {
        requestDir(state.dirPath);
      } else if (tab === "git") {
        if (!state.gitStatus) requestGitStatus();
        else render();
        if (!state.gitLogLoaded) requestGitLog();
      } else if (tab === "graph") {
        requestOrchestratorState();
        render();
      } else if (tab === "notes") {
        if (!state.notesLoaded) requestNotes();
        else render();
      } else {
        render();
      }
    });
  });
  app.querySelectorAll('[data-action="orch-refresh"]').forEach((button) => {
    button.addEventListener("click", () => requestOrchestratorState());
  });
  $("#orch-task-input")?.addEventListener("input", (event) => {
    state.orchTaskDraft = event.target.value;
  });
  $("#orch-task-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const message = ($("#orch-task-input")?.value ?? "").trim();
    if (!message || !state.projectId || !connected()) return;
    state.error = "";
    state.orchSending = true;
    sendApp({ type: "send_orchestrator_task", workspace_id: state.projectId, message });
    render();
  });
  app.querySelectorAll('[data-action="notes-refresh"]').forEach((button) => {
    button.addEventListener("click", () => requestNotes());
  });
  $("#note-search")?.addEventListener("input", (event) => {
    state.notesSearch = event.target.value;
    render();
  });
  app.querySelectorAll("[data-open-note]").forEach((button) => {
    button.addEventListener("click", () => requestOpenNote(button.dataset.openNote, Number(button.dataset.noteVault) || 0));
  });
  app.querySelectorAll('[data-action="note-close"]').forEach((button) => {
    button.addEventListener("click", () => {
      state.noteOpen = null;
      state.noteEditing = false;
      state.noteCreating = false;
      render();
    });
  });
  app.querySelectorAll('[data-action="note-new-open"]').forEach((button) => {
    button.addEventListener("click", () => {
      state.noteCreating = true;
      state.noteOpen = null;
      state.noteNewTitle = "";
      state.noteNewBody = "";
      render();
    });
  });
  app.querySelectorAll('[data-action="note-edit-start"]').forEach((button) => {
    button.addEventListener("click", () => {
      if (!state.noteOpen) return;
      state.noteEditDraft = state.noteOpen.content;
      state.noteEditing = true;
      render();
    });
  });
  app.querySelectorAll('[data-action="note-edit-cancel"]').forEach((button) => {
    button.addEventListener("click", () => {
      state.noteEditing = false;
      render();
    });
  });
  $("#note-create-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const path = ($("#note-new-title")?.value ?? "").trim();
    const content = $("#note-new-body")?.value ?? "";
    if (!path || !state.projectId || !connected()) return;
    state.error = "";
    state.noteSaving = true;
    sendApp({ type: "save_note", workspace_id: state.projectId, path, content, vault_index: 0, create: true });
    render();
  });
  $("#note-edit-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    if (!state.noteOpen || !state.projectId || !connected()) return;
    const content = $("#note-edit-text")?.value ?? "";
    state.error = "";
    state.noteSaving = true;
    sendApp({
      type: "save_note",
      workspace_id: state.projectId,
      path: state.noteOpen.path,
      content,
      vault_index: state.noteOpen.vaultIndex ?? 0,
      create: false,
    });
    render();
  });
  app.querySelectorAll('[data-action="usage-refresh"]').forEach((button) => {
    button.addEventListener("click", () => requestUsage());
  });
  app.querySelectorAll("[data-git-subtab]").forEach((button) => {
    button.addEventListener("click", () => {
      state.gitSubtab = button.dataset.gitSubtab;
      state.gitDiff = null;
      state.gitCommitDetail = null;
      if (state.gitSubtab === "history" && !state.gitLogLoaded) requestGitLog();
      render();
    });
  });
  app.querySelectorAll('[data-action="git-refresh"]').forEach((button) => {
    button.addEventListener("click", () => {
      requestGitStatus();
      requestGitLog();
    });
  });
  app.querySelectorAll('[data-action="git-refs"]').forEach((button) => {
    button.addEventListener("click", () => requestGitRefs());
  });
  app.querySelectorAll('[data-action="git-close-diff"]').forEach((button) => {
    button.addEventListener("click", () => { state.gitDiff = null; render(); });
  });
  app.querySelectorAll('[data-action="git-close-commit"]').forEach((button) => {
    button.addEventListener("click", () => { state.gitCommitDetail = null; render(); });
  });
  app.querySelectorAll("[data-git-diff]").forEach((button) => {
    button.addEventListener("click", () => requestGitDiff({
      path: button.dataset.gitDiff,
      side: button.dataset.diffSide || "unstaged",
      origPath: button.dataset.diffOrig || null,
      commitOid: button.dataset.diffOid || null,
    }));
  });
  app.querySelectorAll("[data-git-commit-open]").forEach((button) => {
    button.addEventListener("click", () => requestGitCommitFiles(button.dataset.gitCommitOpen));
  });
  app.querySelectorAll("[data-git-stage]").forEach((button) => {
    button.addEventListener("click", () => {
      if (!state.projectId || !connected()) return;
      state.gitSecretWarning = "";
      sendApp({
        type: "git_stage",
        workspace_id: state.projectId,
        path: button.dataset.gitStage,
        stage: button.dataset.stageFlag === "1",
      });
    });
  });
  app.querySelectorAll("[data-git-stage-all]").forEach((button) => {
    button.addEventListener("click", () => {
      if (!state.projectId || !connected()) return;
      state.gitSecretWarning = "";
      sendApp({
        type: "git_stage",
        workspace_id: state.projectId,
        stage: button.dataset.gitStageAll === "1",
      });
    });
  });
  app.querySelectorAll("[data-git-sync]").forEach((button) => {
    button.addEventListener("click", () => {
      if (!state.projectId || !connected()) return;
      const op = button.dataset.gitSync;
      state.error = "";
      state.gitBusyOp = op;
      sendApp({ type: "git_sync", workspace_id: state.projectId, op });
      render();
    });
  });
  app.querySelectorAll("[data-git-checkout]").forEach((button) => {
    button.addEventListener("click", () => {
      if (!state.projectId || !connected()) return;
      state.error = "";
      state.gitBusyOp = "checkout";
      sendApp({
        type: "git_checkout",
        workspace_id: state.projectId,
        branch: button.dataset.gitCheckout,
        is_remote: button.dataset.gitRemote === "1",
      });
      render();
    });
  });
  $("#git-commit-msg")?.addEventListener("input", (event) => {
    state.gitCommitDraft = event.target.value;
  });
  $("#git-commit-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const message = ($("#git-commit-msg")?.value ?? "").trim();
    if (!message || !state.projectId || !connected()) return;
    state.error = "";
    state.gitSecretWarning = "";
    state.gitBusyOp = "commit";
    sendApp({ type: "git_commit", workspace_id: state.projectId, message });
    render();
  });
  app.querySelectorAll('[data-action="git-secret-dismiss"]').forEach((button) => {
    button.addEventListener("click", () => { state.gitSecretWarning = ""; render(); });
  });
  app.querySelectorAll('[data-action="git-commit-force"]').forEach((button) => {
    button.addEventListener("click", () => {
      const message = (state.gitCommitDraft || "").trim();
      if (!message || !state.projectId || !connected()) return;
      state.error = "";
      state.gitSecretWarning = "";
      state.gitBusyOp = "commit";
      sendApp({ type: "git_commit", workspace_id: state.projectId, message, force_with_secrets: true });
      render();
    });
  });
  app.querySelectorAll("[data-open-dir]").forEach((button) => {
    button.addEventListener("click", () => requestDir(button.dataset.openDir));
  });
  app.querySelectorAll("[data-open-file]").forEach((button) => {
    button.addEventListener("click", () => requestFile(button.dataset.openFile));
  });
  app.querySelectorAll('[data-action="close-file"]').forEach((button) => {
    button.addEventListener("click", () => { state.fileOpen = null; render(); });
  });
  app.querySelectorAll('[data-action="copy-file"]').forEach((button) => {
    button.addEventListener("click", async () => {
      if (!state.fileOpen?.content) return;
      try {
        await navigator.clipboard.writeText(state.fileOpen.content);
        showToast("Código copiado");
      } catch {
        setError("Não foi possível copiar o arquivo.");
      }
    });
  });
  app.querySelectorAll("[data-accent-set]").forEach((button) => {
    button.addEventListener("click", () => {
      applyAccent(button.dataset.accentSet);
      render();
    });
  });
  app.querySelectorAll("[data-start-terminal]").forEach((button) => {
    button.addEventListener("click", () => openNewShell(button.dataset.startTerminal));
  });
  app.querySelectorAll("[data-close-session]").forEach((button) => {
    button.addEventListener("click", (event) => {
      event.stopPropagation();
      closeRemoteSession(button.dataset.closeSession);
    });
  });
  app.querySelectorAll("[data-wide-ws]").forEach((button) => {
    button.addEventListener("click", () => {
      const nextId = button.dataset.wideWs;
      if (state.projectId !== nextId) {
        state.projectId = nextId;
        state.dirLoaded = false;
        state.gitStatus = null;
        state.gitLogLoaded = false;
        state.notesLoaded = false;
      }
      render();
    });
  });
  app.querySelectorAll("[data-wide-panel]").forEach((button) => {
    button.addEventListener("click", () => {
      const panel = button.dataset.widePanel;
      state.widePanel = panel;
      state.projectTab = panel === "terminal" ? "sessions" : panel;
      if (panel === "files" && !state.dirLoaded) requestDir(state.dirPath);
      else if (panel === "git") {
        if (!state.gitStatus) requestGitStatus();
        if (!state.gitLogLoaded) requestGitLog();
        render();
      } else if (panel === "graph") {
        requestOrchestratorState();
        render();
      } else if (panel === "notes" && !state.notesLoaded) requestNotes();
      else render();
    });
  });
  app.querySelectorAll("[data-agent-skip]").forEach((button) => {
    button.addEventListener("click", () => {
      state.agentSkipPermissions = button.dataset.agentSkip === "1";
      render();
    });
  });
  $("#create-ws-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const name = ($("#create-ws-name")?.value ?? "").trim();
    const path = ($("#create-ws-path")?.value ?? "").trim();
    if (!name || !path || !connected()) return;
    state.sheet = null;
    sendApp({ type: "create_workspace", name, path });
    render();
    showToast("Criando workspace…");
  });
  app.querySelectorAll('[data-action="open-access-log"]').forEach((button) => {
    button.addEventListener("click", () => {
      if (!connected()) return;
      state.accessLogLoading = true;
      state.sheet = "access-log";
      sendApp({ type: "access_log", limit: 100 });
      render();
    });
  });
  app.querySelectorAll('[data-action="lock-now"]').forEach((button) => {
    button.addEventListener("click", () => {
      if (!state.lockConfig) return;
      state.locked = true;
      state.lockError = "";
      render();
    });
  });
  app.querySelectorAll('[data-action="lock-clear"]').forEach((button) => {
    button.addEventListener("click", async () => {
      await dbDelete("lock");
      state.lockConfig = null;
      state.locked = false;
      render();
      showToast("Trava local removida");
    });
  });
  app.querySelectorAll('[data-action="lock-register-webauthn"]').forEach((button) => {
    button.addEventListener("click", () => registerWebAuthnLock());
  });
  $("#lock-setup-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const pass = $("#lock-setup-pass")?.value ?? "";
    if (pass.length < 4) return;
    setupPasswordLock(pass);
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
    button.addEventListener("click", () => {
      const target = button.dataset.screen;
      setScreen(target);
      if (target === "usage") requestUsage();
    });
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
    sendTerminalText(input.value);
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
    startSession("agent", {
      type: "start_agent",
      workspace_id: workspaceId,
      prompt,
      ...(provider ? { provider } : {}),
      ...(state.agentSkipPermissions ? { skip_permissions: true } : {}),
    });
  });
}

async function deriveLockHash(password, saltBytes) {
  const keyMat = await crypto.subtle.importKey("raw", new TextEncoder().encode(password), "PBKDF2", false, ["deriveBits"]);
  const bits = await crypto.subtle.deriveBits({ name: "PBKDF2", salt: saltBytes, iterations: 150000, hash: "SHA-256" }, keyMat, 256);
  return encodeBase64(new Uint8Array(bits), true);
}

async function setupPasswordLock(password) {
  try {
    const salt = crypto.getRandomValues(new Uint8Array(16));
    const hash = await deriveLockHash(password, salt);
    state.lockConfig = { mode: "password", salt: encodeBase64(salt, true), hash };
    await dbPut({ key: "lock", value: state.lockConfig });
    state.sheet = null;
    render();
    showToast("Trava local ativada");
  } catch (err) {
    setError(`Falha ao configurar trava: ${err.message}`);
  }
}

async function registerWebAuthnLock() {
  try {
    const challenge = crypto.getRandomValues(new Uint8Array(32));
    const userId = crypto.getRandomValues(new Uint8Array(16));
    const cred = await navigator.credentials.create({
      publicKey: {
        challenge,
        rp: { name: "Orbit Remoto" },
        user: { id: userId, name: "orbit-local", displayName: "Orbit Local" },
        pubKeyCredParams: [{ type: "public-key", alg: -7 }, { type: "public-key", alg: -257 }],
        authenticatorSelection: { userVerification: "required" },
        timeout: 60000,
      },
    });
    if (!cred?.rawId) throw new Error("Credencial cancelada.");
    state.lockConfig = { mode: "webauthn", credId: encodeBase64(new Uint8Array(cred.rawId), true) };
    await dbPut({ key: "lock", value: state.lockConfig });
    state.sheet = null;
    render();
    showToast("Trava Passkey ativada");
  } catch (err) {
    setError(`Falha ao registrar Passkey: ${err.message}`);
  }
}

function bindLockEvents() {
  $("#lock-unlock-form")?.addEventListener("submit", async (event) => {
    event.preventDefault();
    const pass = $("#lock-pass-input")?.value ?? "";
    try {
      const hash = await deriveLockHash(pass, decodeBase64(state.lockConfig.salt));
      if (hash !== state.lockConfig.hash) {
        state.lockError = "Senha incorreta.";
        render();
        return;
      }
      state.locked = false;
      state.lockError = "";
      await resumeAfterUnlock();
    } catch {
      state.lockError = "Falha ao verificar senha.";
      render();
    }
  });
  $("#lock-webauthn-btn")?.addEventListener("click", async () => {
    try {
      await navigator.credentials.get({
        publicKey: {
          challenge: crypto.getRandomValues(new Uint8Array(32)),
          allowCredentials: [{ type: "public-key", id: decodeBase64(state.lockConfig.credId) }],
          userVerification: "required",
          timeout: 60000,
        },
      });
      state.locked = false;
      state.lockError = "";
      await resumeAfterUnlock();
    } catch {
      state.lockError = "Verificação Passkey cancelada ou falhou.";
      render();
    }
  });
}

async function resumeAfterUnlock() {
  render();
  if (!state.socket && state.identity) {
    const auto = pickAutoDesktop(state.desktops, (await dbGet("last-desktop"))?.value);
    if (auto) {
      state.desktop = auto;
      await reconnectDesktop(auto);
    }
  }
}

function decideApproval(id, approve) {
  sendApp({ type: "approval_decision", id, approve });
  state.approvals.delete(id);
  render();
}

async function start() {
  applyTheme(state.theme);
  applyAccent(state.accent);
  document.fonts?.load?.('400 12px "JetBrains Mono"').catch(() => {});
  try {
    const savedIdentity = await dbGet("identity");
    state.identity = savedIdentity?.value ?? null;
    const savedLock = await dbGet("lock");
    if (savedLock?.value) {
      state.lockConfig = savedLock.value;
      state.locked = true;
    }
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
    if (state.locked) return;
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
window.addEventListener("resize", () => {
  const nextWide = isWideViewport(window.innerWidth);
  if (nextWide !== state.wideMode) {
    state.wideMode = nextWide;
    if (!nextWide) disposeXterm();
    render();
  } else if (nextWide) {
    scheduleXtermFit();
  }
});
// Non-conflicting browser shortcuts for wide-screen mode (Alt+T / Alt+W / Alt+[ / Alt+] / Alt+K).
// Capture phase: xterm.js stops propagation of keys it handles.
window.addEventListener("keydown", (event) => {
  if (!state.wideMode || !event.altKey || event.ctrlKey || event.metaKey || state.locked || readOnly()) return;
  // event.code, because Option+letter on macOS changes event.key (e.g. "†").
  const key = ({ KeyT: "t", KeyW: "w", KeyK: "k", BracketLeft: "[", BracketRight: "]" })[event.code] ?? event.key.toLowerCase();
  if (key === "t" && state.projectId) {
    event.preventDefault();
    event.stopPropagation();
    openNewShell(state.projectId);
  } else if (key === "w" && state.activeSession && hasCapability(state.hostCapabilities, "close_session")) {
    event.preventDefault();
    event.stopPropagation();
    closeRemoteSession(state.activeSession);
  } else if (key === "k") {
    event.preventDefault();
    event.stopPropagation();
    state.sheet = state.sheet === "palette" ? null : "palette";
    render();
  } else if (key === "]" || key === "[") {
    const ws = state.workspaces.find((w) => String(w.id) === String(state.projectId));
    const sessions = ws?.sessions ?? [];
    if (sessions.length > 1) {
      event.preventDefault();
      event.stopPropagation();
      const idx = sessions.findIndex((s) => s.id === state.activeSession);
      const next = (idx + (key === "]" ? 1 : -1) + sessions.length) % sessions.length;
      subscribe(sessions[next].id);
    }
  }
}, true);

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
