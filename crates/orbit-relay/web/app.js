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
  createPushKey,
  openTargetOf,
  pushSupported,
  pushTarget,
  registerFrame,
  relayHttpBase,
  sameKey,
} from "./push.js";
import {
  answersFrom,
  answersInOneTap,
  approvalsSettled,
  questionsOf,
  renderApproval,
  togglePick,
  waitingLabel,
} from "./approvals.js";
import { AgentChoices, renderAgentChoices, startFailure } from "./agent-options.js";
import { PhoneChat, renderChat, renderViewTabs } from "./chat.js";
import {
  FlowController,
  HOME_VIEW_KEY,
  formatCacheCountdown,
  renderFlowView,
  resolveInitialHome,
} from "./flow.js";
import { FlowControl, MAX_TASK_BYTES, taskBytes } from "./flow-control.js";
import { ActivityController, renderActivityView } from "./activity.js";
import { announcedSize, gridFor, nextFit, sameSize } from "./fit.js";
import { TerminalScreen, outputDecoder } from "./term.js";
import {
  GRAPH,
  KEY_SEQUENCES,
  agentMark,
  ORBIT_ACCENTS,
  addSnippet,
  clampRemoteSize,
  clampTermFontSize,
  cleanDesktopName,
  cleanVersion,
  computeTerminalSize,
  connectionLabel,
  offlineNotice,
  desktopOnlyAreas,
  extractPairingUrl,
  fitsRelayFrame,
  flattenSessions,
  formatBytes,
  formatCompactCount,
  formatUsdCents,
  gitGraphRowSvg,
  gitStatusTone,
  groupByProject,
  hasCapability,
  hiddenLast,
  highlightCodeLine,
  inputChunks,
  isNewerVersion,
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
  sessionBusy,
  sessionViewMode,
  splitHidden,
  statusInfo,
  statusOf,
  subtaskStateInfo,
  summarizeVersions,
  terminalViewMode,
  themeMode,
  tierLabel,
  timeUntil,
} from "./ui.js";

import { language, languageMode, saveLanguageMode, savedLanguageMode, t } from "./i18n.js";
import { PhoneQueue, queueReason, renderQueue } from "./queue.js";
import { PhoneWorktrees, fixRequest, renderWorktrees } from "./worktrees.js";
import { PhoneLibrary, renderDeleteSheet, renderLibrary, renderLibraryGroups } from "./library.js";
import { PhoneConversations, renderConversationResults, renderConversations } from "./conversations.js";
import { DiffReview, renderCommentSheet, renderDiffLines, renderReviewBar, renderSendSheet } from "./review.js";
import { SelfUpdateController, renderSelfUpdatePanel } from "./self-update.js";
import { MAX_FILES, Uploads, preparePhoto, renderUploads } from "./uploads.js";

const $ = (selector, root = document) => root.querySelector(selector);
const app = $("#app");
const dbName = "orbit-remote";
/** Age after which Settings reads the relay version again. */
const RELEASE_INFO_MAX_AGE_MS = 30 * 60 * 1000;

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
  lastHeard: 0,
  offlineAt: Date.now(),
  receiveWindow: 32,
  term: new TerminalScreen(),
  decoder: outputDecoder(),
  renderQueued: false,
  approvals: new Map(),
  /** Escolhas marcadas em cada pergunta ainda não respondida. */
  approvalPicks: new Map(),
  /** "Depois": os pedidos continuam, recolhidos num aviso pequeno. */
  approvalsLater: false,
  /** Quando um pedido entrou ou saiu da folha. */
  approvalsChangedAt: 0,
  statuses: new Map(),
  screen: "pairing",
  error: "",
  busy: false,
  pushEnabled: false,
  pushRegistered: false,
  pushHint: "",
  /** Sessão de um aviso tocado, à espera da lista de abas do computador. */
  pendingOpen: null,
  /** O computador desta conexão já se apresentou (os antigos não respondem ao hello). */
  hostGreeted: false,
  /** Last answer of `/api/version`, the relay it came from and when it was read. */
  releaseInfo: null,
  releaseBase: null,
  releaseReadAt: 0,
  releaseRequest: 0,
  releaseChecking: false,
  selfUpdate: new SelfUpdateController({
    send: (message) => {
      if (!connected() || !hasRemoteUpdate()) return false;
      sendApp(message);
      return true;
    },
    onChange: () => render(),
  }),
  queue: new PhoneQueue({
    send: (message) => {
      if (!connected()) return false;
      sendApp(message);
      return true;
    },
    refused: (_, reason) => setError(reason),
  }),
  review: new DiffReview(),
  worktrees: new PhoneWorktrees(),
  library: new PhoneLibrary({
    send: (message) => {
      if (!connected()) return false;
      sendApp(message);
      return true;
    },
    fits: fitsRelayFrame,
  }),
  conversations: new PhoneConversations({
    send: (message) => {
      if (!connected()) return false;
      sendApp(message);
      return true;
    },
  }),
  chat: new PhoneChat({
    send: (message) => {
      if (!connected()) return false;
      sendApp(message);
      return true;
    },
  }),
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
  activityMetrics: new ActivityController(),
  hostCapabilities: [],
  /** Tabs opened in this connection, and whether a new screen of the current one is to come. */
  subscribed: new Set(),
  awaitingScreen: false,
  /** Terminal size that fits this phone, and the tab the computer has at this screen's size. */
  phoneFit: null,
  sizedSession: null,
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
  flow: new FlowController(),
  flowControl: new FlowControl({ onChange: () => render() }),
  defaultHome: "home",
  userNavigatedHome: false,
  userSelectedWidePanel: false,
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
  hiddenOpen: false,
  projectId: null,
  returnScreen: "home",
  agentWorkspace: null,
  agentProvider: "",
  agentChoices: new AgentChoices(),
  starting: null,
};

const START_TIMEOUT_MS = 15000;
/** Git copies the whole project to the new folder. */
const WORKTREE_TIMEOUT_MS = 90000;
/** After the last letter, before the computer reads the text of the conversations. */
const SEARCH_PAUSE_MS = 350;

const SESSION_VIEW_KEY = "orbit-remote:session-view";
const TERM_FONT_KEY = "orbit-remote:term-font";
const TERM_VIEW_KEY = "orbit-remote:term-view";
const THEME_KEY = "orbit-remote:theme";
const ACCENT_KEY = "orbit-remote:accent";
const SNIPPETS_KEY = "orbit-remote:snippets";

function loadSavedHome() {
  try {
    return localStorage.getItem(HOME_VIEW_KEY);
  } catch {
    return null;
  }
}

function saveHomePreference(view) {
  if (view !== "flow" && view !== "home") return;
  try {
    localStorage.setItem(HOME_VIEW_KEY, view);
  } catch {
    // Ignore storage errors in private mode.
  }
}

function hasLegacyLocalPrefs() {
  try {
    return [SESSION_VIEW_KEY, TERM_FONT_KEY, TERM_VIEW_KEY, THEME_KEY, ACCENT_KEY, SNIPPETS_KEY]
      .some((key) => localStorage.getItem(key) !== null);
  } catch {
    return false;
  }
}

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
  if (xtermCtrl.term) {
    xtermCtrl.term.options.fontSize = state.termFontSize;
    scheduleXtermFit();
  }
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
    return "screen";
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
  if (xtermCtrl.term) {
    xtermCtrl.term.options.theme = orbitXtermTheme(state.accent, isLightUi());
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
  if (xtermCtrl.term) {
    xtermCtrl.term.options.theme = orbitXtermTheme(next, isLightUi());
  }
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
  flow: '<rect x="3" y="3" width="7" height="7" rx="2"/><rect x="14" y="14" width="7" height="7" rx="2"/><path d="M10 6.5h4a3 3 0 0 1 3 3V14"/>',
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
  history: '<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>',
  bot: '<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2M20 14h2M15 13v2M9 13v2"/>',
  ellipsis: '<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>',
  refresh: '<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>',
  "arrow-up": '<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>',
  "arrow-left": '<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>',
  "arrow-right": '<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>',
  "arrow-down": '<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>',
  graph: '<circle cx="5" cy="6" r="2"/><circle cx="5" cy="18" r="2"/><circle cx="19" cy="12" r="2"/><path d="M7 6h4a3 3 0 0 1 3 3v0a3 3 0 0 0 3 3M7 18h4a3 3 0 0 0 3-3v0a3 3 0 0 1 3-3"/>',
  monitor: '<rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8m-4-4v4"/>',
  "chev-down": '<polyline points="6 9 12 15 18 9"/>',
  copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>',
  expand: '<polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" y1="3" x2="14" y2="10"/><line x1="3" y1="21" x2="10" y2="14"/>',
  zap: '<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>',
  trash: '<polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/>',
  clip: '<path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"/>',
  file: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><polyline points="14 2 14 8 20 8"/>',
  branch: '<line x1="6" y1="3" x2="6" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>',
  upload: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/>',
  download: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/>',
  chart: '<line x1="18" y1="20" x2="18" y2="10"/><line x1="12" y1="20" x2="12" y2="4"/><line x1="6" y1="20" x2="6" y2="14"/>',
  activity: '<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>',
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
  if (screen !== "terminal") releaseSize();
  state.screen = screen;
  state.menuOpen = false;
  state.sheet = null;
  state.scrolledAway = false;
  state.error = "";
  if (screen === "new-agent") state.agentChoices.refresh();
  render();
}

/** The wide layout (sidebar, tabs and panels) is on the screen. */
function wideShell() {
  return Boolean(state.wideMode && !readOnly() && state.desktop
    && (state.screen === "home" || state.screen === "flow" || state.screen === "project" || state.screen === "terminal"));
}

/** The files, git, skills, graph or notes of the current project are on the screen. */
function showingTab(tab) {
  return wideShell() ? state.widePanel === tab : state.screen === "project" && state.projectTab === tab;
}

/** Moves to another project and forgets everything loaded from the previous one. */
function selectProject(id) {
  if (String(state.projectId) === String(id)) return;
  state.worktrees.clear();
  state.library.clear();
  // A field still on the screen would bring its text back on the next render.
  clearField("#git-commit-msg");
  clearField("#note-search");
  clearField("#library-search");
  Object.assign(state, {
    projectId: id == null ? null : String(id),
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
    noteCreating: false,
    noteSaving: false,
    agentWorkspace: null,
  });
  state.agentChoices.clear();
}

/** Asks for what `tab` shows and is not loaded yet, then draws it. */
function loadProjectTab(tab) {
  if (tab === "files" && !state.dirLoaded) requestDir(state.dirPath);
  else if (tab === "git") {
    if (!state.gitStatus) requestGitStatus();
    if (!state.gitLogLoaded) requestGitLog();
  } else if (tab === "graph") requestOrchestratorState();
  else if (tab === "notes" && !state.notesLoaded) requestNotes();
  else if (tab === "library") state.library.load(state.projectId);
  render();
}

/** Empties a field whose text was sent; `render` keeps what is typed in the ones on the screen. */
function clearField(selector) {
  const field = $(selector);
  if (field) field.value = "";
}

function setBusy(busy) {
  state.busy = busy;
  render();
}

function socketMessage(socket, message) {
  if (socket.readyState !== WebSocket.OPEN) throw new Error(t("Conexão com o relay fechada."));
  socket.send(JSON.stringify(message));
}

function sendApp(message) {
  if (!state.session || !state.desktop || !state.socket) {
    setError(t("Conecte um Orbit desktop antes de enviar comandos."));
    return;
  }
  if (!fitsRelayFrame(message)) {
    // The relay closes the connection of whoever sends a frame over its limit.
    state.noteSaving = false;
    setError(t("Texto grande demais para enviar pelo celular."));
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
    throw new Error(t("Versão de pareamento não suportada."));
  }
  const code = params.get("code");
  const desktopPublic = params.get("dpk");
  const pairingSecret = params.get("ps");
  if (!code || !desktopPublic) {
    throw new Error(t("A URL precisa conter code e dpk no fragmento de pareamento."));
  }
  if (decodeBase64(desktopPublic).length !== 32) throw new Error(t("Chave pública do desktop inválida."));
  if (pairingSecret && decodeBase64(pairingSecret).length !== 32) throw new Error(t("Segredo de pareamento inválido."));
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
      reject(new Error(t("Tempo esgotado durante o handshake.")));
    }, timeoutMs);
    const onMessage = (event) => {
      clearTimeout(timer);
      socket.removeEventListener("message", onMessage);
      try {
        resolve(JSON.parse(event.data));
      } catch {
        reject(new Error(t("O relay enviou uma mensagem inválida.")));
      }
    };
    socket.addEventListener("message", onMessage);
    socket.addEventListener("error", () => {
      clearTimeout(timer);
      reject(new Error(t("Falha ao conectar ao Orbit Relay.")));
    }, { once: true });
  });
}

async function answerChallenge(socket, identity) {
  const challenge = await waitForFrame(socket);
  if (challenge.type === "error") throw new Error(`${challenge.code}: ${challenge.message}`);
  if (challenge.type !== "challenge") throw new Error(t("Resposta inesperada: esperava Challenge do relay."));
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
    if (frame.type === "revoked") throw new Error(t("Dispositivo revogado: {0}", frame.reason));
    if (frame.type !== type) throw new Error(t("Resposta inesperada do relay: {0}.", frame.type));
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
      ws.addEventListener("error", () => reject(new Error(t("Não foi possível abrir o WebSocket do relay."))), { once: true });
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
      throw new Error(t("O relay retornou uma identidade diferente da esperada."));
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
    state.queue.clear();
    state.review.clear();
    state.worktrees.clear();
    state.library.clear();
    state.conversations.clear();
    activateSocket(ws);
    state.hostCapabilities = [];
    state.hostVersion = 1;
    state.subscribed.clear();
    state.sizedSession = null;
    setScreen("home");
    sendApp(HELLO);
    sendApp({ type: "list_workspaces" });
  } catch (error) {
    setError(error.message || t("Falha ao parear com o desktop."));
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
    if (!identity) throw new Error(t("A identidade local não foi encontrada."));
    const ephemeral = randomKey();
    const ephemeralPublic = publicKey(ephemeral);
    const ws = new WebSocket(toWebSocketUrl(desktop.relayUrl));
    await new Promise((resolve, reject) => {
      ws.addEventListener("open", resolve, { once: true });
      ws.addEventListener("error", () => reject(new Error(t("Não foi possível abrir o WebSocket do relay."))), { once: true });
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
      throw new Error(t("O relay retornou uma identidade diferente da esperada."));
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
    state.subscribed.clear();
    state.sizedSession = null;
    dbPut({ key: "last-desktop", value: desktop.id }).catch(() => {});
    if (state.screen === "pairing" || (state.screen === "settings" && !background)) setScreen("home");
    sendApp(HELLO);
    sendApp({ type: "list_workspaces" });
    // Back on the terminal after a drop: subscribe again to the same session.
    if (state.screen === "terminal" && state.activeSession) subscribe(state.activeSession);
  } catch (error) {
    if (background) {
      scheduleReconnect();
    } else {
      setError(error.message || t("Falha ao reconectar."));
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

const PROBE_TIMEOUT_MS = 6000;

/**
 * App back in front or network back: the socket may have died while the phone slept and still
 * read as open. Ask for a sign of life and reconnect when none comes.
 */
function probeConnection() {
  const socket = state.socket;
  if (!connected()) {
    // Already closing: do not wait for its "close" event.
    if (socket) dropSocket(socket);
    reconnectSoon();
    return;
  }
  const asked = Date.now();
  sendApp({ type: "ping", nonce: asked });
  setTimeout(() => {
    if (state.socket !== socket || state.lastHeard >= asked) return;
    dropSocket(socket);
    socket.close();
    // Skip the first backoff step: the person is looking at the screen.
    if (!state.revoked) reconnectSoon();
  }, PROBE_TIMEOUT_MS);
}

/** The connection is gone; `true` when `socket` was the current one. */
function dropSocket(socket) {
  if (state.socket !== socket) return false;
  state.pushRegistered = false;
  state.socket = null;
  state.session = null;
  state.offlineAt = Date.now();
  state.selfUpdate?.onDisconnect();
  state.flowControl.disconnected();
  return true;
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
  state.offlineAt = Date.now();
  state.lastHeard = 0;
  state.reconnecting = false;
  state.pushRegistered = false;
  state.flow.watching = false;
  state.flowControl.disconnected();
  syncFlowCacheTimer();
  socket?.close();
}

async function switchDesktop(desktop) {
  if (state.desktop?.id === desktop.id && connected()) return;
  disconnect();
  uploads.clear();
  state.queue.clear();
  state.review.clear();
  state.worktrees.clear();
  state.library.clear();
  state.conversations.clear();
  state.chat.clear();
  state.flow.clear();
  state.flowControl.clear();
  state.activityMetrics.reset();
  state.selfUpdate?.clear(false);
  state.workspaces = [];
  selectProject(null);
  clearStarting();
  state.statuses.clear();
  clearApprovals();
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
    state.queue.clear();
    state.review.clear();
    state.worktrees.clear();
    state.library.clear();
    state.conversations.clear();
    state.flow.clear();
    state.flowControl.clear();
    state.selfUpdate?.clear(false);
    state.desktop = null;
    state.workspaces = [];
    selectProject(null);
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

/** This phone's push key pair, created the first time and kept in the browser. */
async function pushKey() {
  const saved = (await dbGet("push-key"))?.value;
  if (saved) return saved;
  const value = await createPushKey();
  await dbPut({ key: "push-key", value });
  return value;
}

/** Subscription of this browser for `key`, replacing one made for another key. */
async function pushSubscription(key) {
  const registration = await navigator.serviceWorker.ready;
  let subscription = await registration.pushManager.getSubscription();
  if (subscription && !sameKey(subscription.options?.applicationServerKey, key)) {
    await subscription.unsubscribe();
    subscription = null;
  }
  return subscription ?? registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
}

// Tells the computer where to send this phone's notices, on every connection. The computer keeps
// it, so a relay restart loses nothing. An older computer still goes through the relay, which
// keeps subscriptions in memory only.
async function syncPush() {
  if (!state.pushEnabled || !pushSupported(window) || pushPermission() !== "granted") return;
  const socket = state.socket;
  if (!socket || socket.readyState !== WebSocket.OPEN || !state.desktop || readOnly()) return;
  try {
    if (hasCapability(state.hostCapabilities, "push")) {
      const { secret, publicKey: key } = await pushKey();
      const message = pushTarget(await pushSubscription(key), secret);
      if (state.socket === socket) sendApp(message);
    } else {
      const base = relayHttpBase(state.desktop.relayUrl);
      const response = await fetch(`${base}/push/public-key`, { cache: "no-store" });
      if (!response.ok) throw new Error("public key unavailable");
      const key = base64UrlToBytes((await response.json()).public_key);
      socketMessage(socket, registerFrame(await pushSubscription(key)));
    }
    state.pushHint = "";
  } catch (error) {
    console.warn("Web Push subscription failed", error);
    state.pushHint = t("Não foi possível ativar as notificações agora.");
    render();
  }
}

/** Opens the session of a tapped notification as soon as its computer lists it. */
async function openFromNotice(target) {
  state.pendingOpen = target;
  if (state.locked) return;
  if (state.desktop?.id !== target.host) {
    const desktop = state.desktops.find((item) => item.id === target.host);
    if (desktop) await switchDesktop(desktop);
    else state.pendingOpen = null;
    return;
  }
  if (connected()) openPending();
}

/** True when a tapped notification took over the screen. */
function openPending() {
  const target = state.pendingOpen;
  if (!target || state.locked || state.desktop?.id !== target.host || !state.workspaces.length) return false;
  state.pendingOpen = null;
  if (!sessionProject(state.workspaces, target.session)) return false;
  state.sheet = null;
  if (state.screen !== "terminal" || state.activeSession !== target.session) subscribe(target.session);
  return true;
}

/** The person is looking at the session: its notice has done its job. */
async function dismissNotices(sessionId) {
  try {
    const registration = await navigator.serviceWorker?.getRegistration();
    const shown = await registration?.getNotifications({ tag: `orbit-${sessionId}` });
    shown?.forEach((notification) => notification.close());
  } catch {
    // Not every browser lists its notifications.
  }
}

async function enablePush() {
  if (!pushSupported(window)) return;
  // requestPermission must run inside the click gesture, before other awaits.
  const permission = pushPermission() === "default"
    ? await Notification.requestPermission()
    : pushPermission();
  if (permission !== "granted") {
    state.pushHint = t("Notificações bloqueadas. Libere nas configurações do navegador.");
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
    if (state.socket?.readyState === WebSocket.OPEN) {
      if (hasCapability(state.hostCapabilities, "push")) sendApp({ type: "set_push", target: null });
      socketMessage(state.socket, { type: "unregister_push" });
    }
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
    state.lastHeard = Date.now();
    try {
      const frame = JSON.parse(event.data);
      if (frame.type === "envelope") {
        if (frame.from !== state.desktop.id) throw new Error(t("Identidade do desktop não confere."));
        handleRemoteMessage(state.session.decryptMessage(frame.ciphertext));
      } else if (frame.type === "revoked") {
        state.revoked = true;
        throw new Error(t("Dispositivo revogado: {0}", frame.reason));
      } else if (frame.type === "push_registered") {
        state.pushRegistered = true;
      } else if (frame.type === "desktop_disconnected") {
        state.error = t("O Orbit desktop foi desconectado do relay.");
        render();
      } else if (frame.type === "error") {
        state.error = `${frame.code}: ${frame.message}`;
        render();
      }
    } catch (error) {
      state.error = error.message || t("Não foi possível processar a mensagem do relay.");
      render();
    }
  });
  state.hostGreeted = false;
  socket.addEventListener("close", () => {
    if (dropSocket(socket)) {
      // Unexpected drop (sleep, network change, relay restart): retry with backoff.
      if (state.desktop && !state.revoked) {
        scheduleReconnect();
      } else {
        render();
      }
    }
  });
}

/** Connected to an Orbit Server and not to a computer. */
function onServer() {
  return hasCapability(state.hostCapabilities, "server");
}

function hasQueue() {
  return !readOnly() && hasCapability(state.hostCapabilities, "queue");
}

/** The request for a fix goes through the queue, so one needs the other. */
function hasWorktrees() {
  return hasQueue() && hasCapability(state.hostCapabilities, "worktrees");
}

/** Skills and agents of the project and of the user. */
function hasLibrary() {
  return !readOnly() && hasCapability(state.hostCapabilities, "library");
}

/** Past conversations of the agents. */
function hasConversations() {
  return !readOnly() && hasCapability(state.hostCapabilities, "conversations");
}

/** The conversation of the agent in a tab, as messages. */
function hasChat() {
  return !readOnly() && hasCapability(state.hostCapabilities, "chat");
}

/** Which models an agent takes and whether it can have a worktree. */
function hasAgentOptions() {
  return !readOnly() && hasCapability(state.hostCapabilities, "agent_options");
}

/** Unified Flow view over protocol v2 (`flow` capability). */
function hasFlow() {
  return !readOnly() && hasCapability(state.hostCapabilities, "flow");
}

/** Starting and steering Flow runs (`flow_control`); owner sessions only, never a share link. */
function hasFlowControl() {
  return hasFlow() && hasCapability(state.hostCapabilities, "flow_control");
}

/** Activity Insights (`activity_metrics`); owner sessions only, gated on its own capability. */
function hasActivity() {
  return !readOnly() && hasCapability(state.hostCapabilities, "activity_metrics");
}

function requestActivity() {
  return state.activityMetrics.request({
    connected: connected(),
    capable: hasActivity(),
    send: sendApp,
  });
}

/** What the Flow view needs to show its controls, or nothing for a read-only host. */
function flowControlView() {
  return hasFlowControl() ? { control: state.flowControl, online: connected() } : {};
}

function sendFlow(message) {
  if (!connected()) return;
  try {
    sendApp(message);
  } catch {
    // The connection closed under us: the request times out and can be retried.
  }
}

function closeFlowSheet() {
  if (state.sheet !== "flow-start" && state.sheet !== "flow-node") return;
  state.flowControl.closeNode();
  state.sheet = null;
}

function openFlowStart(prefill = {}) {
  state.flowControl.openStart(state.workspaces, prefill);
  state.flowControl.closeNode();
  state.sheet = "flow-start";
  state.menuOpen = false;
  render();
}

/** Per-session context, prompt cache, and cost metrics (`session_metrics` capability). */
function hasSessionMetrics() {
  return !readOnly() && hasCapability(state.hostCapabilities, "session_metrics");
}

/** Host remote self-update support (`remote_update` capability, owner sessions only). */
function hasRemoteUpdate() {
  return !readOnly() && hasCapability(state.hostCapabilities, "remote_update");
}

/** Whether the Flow view is currently visible on screen. */
function flowVisible() {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return false;
  if (!hasFlow() || state.locked || state.screen === "pairing") return false;
  return wideShell() ? state.widePanel === "flow" : state.screen === "flow";
}

function syncFlowWatch() {
  state.flow.syncWatch({
    connected: connected(),
    capable: hasFlow(),
    visible: flowVisible(),
    send: (msg) => {
      try {
        sendApp(msg);
      } catch {
        // Connection closed while syncing subscription.
      }
    },
  });
}

const flowCacheTimer = { id: null };

function tickFlowCacheTimers() {
  if (!flowVisible()) return;
  const now = Date.now();
  let anyWarm = false;
  app.querySelectorAll("[data-flow-cache-exp]").forEach((el) => {
    const exp = Number(el.dataset.flowCacheExp);
    const ttl = Number(el.dataset.flowCacheTtl) || 300;
    const info = formatCacheCountdown(exp, ttl, now);
    if (info.warm) anyWarm = true;
    el.textContent = info.label;
  });
  app.querySelectorAll("[data-flow-cache-state]").forEach((el) => {
    const exp = Number(el.dataset.flowCacheState);
    const info = formatCacheCountdown(exp, 300, now);
    el.textContent = info.warm ? (info.cooling ? t("Esfriando") : t("Quente")) : t("Frio");
  });
  app.querySelectorAll("[data-flow-cache-bar]").forEach((el) => {
    const exp = Number(el.dataset.flowCacheBar);
    const ttl = Number(el.dataset.flowCacheTtl) || 300;
    const info = formatCacheCountdown(exp, ttl, now);
    el.style.width = `${info.pct}%`;
  });
  if (!anyWarm) syncFlowCacheTimer();
}

function syncFlowCacheTimer() {
  const want = flowVisible() && state.flow.hasLiveCacheTimer();
  if (want && !flowCacheTimer.id) {
    flowCacheTimer.id = setInterval(tickFlowCacheTimers, 1000);
  } else if (!want && flowCacheTimer.id) {
    clearInterval(flowCacheTimer.id);
    flowCacheTimer.id = null;
  }
}

/** With the agent form on the screen, the computer is asked once what the project offers. */
function askAgentOptions() {
  if (state.screen !== "new-agent" || !hasAgentOptions() || !connected() || !state.session) return;
  const project = state.agentWorkspace ?? state.projectId;
  const question = state.workspaces.some((workspace) => String(workspace.id) === String(project)) && state.agentChoices.ask(project);
  if (question) sendApp(question);
}

const conversationTools = () => ({
  escapeHtml,
  online: connected(),
  starting: Boolean(state.starting),
  server: onServer(),
  permissions: hasCapability(state.hostCapabilities, "agent_permissions"),
});

const libraryTools = () => ({ escapeHtml, icon, online: connected() });

function reviewMessage() {
  return state.review.message(state.projectId, state.gitStatus?.root);
}

function renderProjectQueue(workspaceId) {
  const session = (id) => state.workspaces.flatMap((workspace) => workspace.sessions ?? []).find((item) => item.id === id);
  return renderQueue(state.queue, workspaceId, {
    escapeHtml,
    icon,
    titleOf: (id) => session(id)?.title,
    since: (seconds) => relativeTime(seconds * 1000),
    server: onServer(),
  });
}

/** Once per connection, when it is known what the computer can do. */
function greetHost() {
  if (state.hostGreeted) return;
  state.hostGreeted = true;
  syncPush();
  if (hasQueue()) state.queue.resume();
  if (hasLibrary()) state.library.resume();
  if (hasConversations() && state.sheet === "conversations") state.conversations.reconnected();
  state.chat.reconnected();
  state.agentChoices.refresh();
  // The answer to a save of the previous connection will not come.
  state.noteSaving = false;
}

/** Advertise client protocol v2 capabilities (`approvals` and incremental `session_metrics`). */
const HELLO = { type: "hello", version: 2, device_name: "Orbit Web", capabilities: ["approvals", "session_metrics"] };

function handleRemoteMessage(message) {
  switch (message.type) {
    case "hello":
      // New connection: the host resends any open requests.
      clearApprovals();
      state.hostVersion = Number(message.version) || 1;
      state.hostCapabilities = Array.isArray(message.capabilities) ? message.capabilities : [];
      if (!desktopOnlyAreas(state.hostCapabilities)) {
        // Vindo de um computador com uma dessas telas aberta.
        if (state.projectTab === "graph") state.projectTab = "sessions";
        if (state.widePanel === "graph") state.widePanel = "terminal";
        if (state.screen === "usage" || state.screen === "graph") state.screen = "home";
      }
      if (!hasLibrary()) {
        if (state.projectTab === "library") state.projectTab = "sessions";
        if (state.widePanel === "library") state.widePanel = "terminal";
      }
      if (!hasConversations() && state.sheet === "conversations") state.sheet = null;
      if (!hasAgentOptions()) state.agentChoices.clear();
      if (!hasChat()) state.chat.clear();
      if (!hasFlowControl()) {
        closeFlowSheet();
        state.flowControl.clear();
      }
      if (!hasActivity()) {
        state.activityMetrics.reset();
      } else if (state.screen === "activity") {
        requestActivity();
      }
      if (!hasFlow()) {
        state.flow.clear();
        if (state.screen === "flow") state.screen = "home";
        if (state.widePanel === "flow") state.widePanel = "terminal";
      } else {
        // Default to Flow on new installs; existing installs stay on Home with Flow 1 click away.
        if (state.defaultHome === "flow") {
          if (state.screen === "home" && !state.userNavigatedHome) state.screen = "flow";
          if (state.widePanel === "terminal" && !state.userSelectedWidePanel && !state.activeSession) {
            state.widePanel = "flow";
          }
        }
      }
      if (state.desktop) {
        let desktopChanged = false;
        if (message.device_name && state.desktop.name === hostName(state.desktop.relayUrl)) {
          state.desktop.name = message.device_name;
          desktopChanged = true;
        }
        const reportedVersion = typeof message.app_version === "string" ? message.app_version.trim() : "";
        // A host that stops reporting its version must not keep the old one.
        if ((state.desktop.appVersion ?? "") !== reportedVersion) {
          state.desktop.appVersion = reportedVersion;
          desktopChanged = true;
        }
        const reportedKind = message.host_kind === "desktop" || message.host_kind === "server"
          ? message.host_kind
          : (desktopOnlyAreas(state.hostCapabilities) ? "desktop" : "server");
        if (state.desktop.hostKind !== reportedKind) {
          state.desktop.hostKind = reportedKind;
          desktopChanged = true;
        }
        if (desktopChanged) {
          state.desktops = state.desktops.map((item) => (item.id === state.desktop.id ? { ...item, ...state.desktop } : item));
          saveDesktop().catch(() => {});
        }
        if (!readOnly()) {
          state.selfUpdate?.onHello({ appVersion: reportedVersion, capable: hasRemoteUpdate() });
        }
      }
      refreshVersionInfo();
      if (canUpload()) {
        uploads.resume();
        submitWhenReady();
      }
      greetHost();
      render();
      break;
    case "queue_state":
      state.queue.onState(message);
      render();
      break;
    case "worktrees_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.worktrees.onResult(message);
        if (showingTab("git")) render();
      }
      break;
    case "library":
    case "library_text":
    case "library_done":
      if (String(message.workspace_id) === state.library.workspace) handleLibrary(message);
      break;
    case "conversations": {
      const { everywhere } = state.conversations;
      state.conversations.onList(message);
      if (state.conversations.everywhere === everywhere) refreshConversations();
      else render();
      break;
    }
    case "chat": {
      const view = shownView();
      let changed = state.chat.onChat(message);
      if (state.chat.onTerminal(state.term.text())) changed = true;
      if (changed) chatChanged(view);
      if (state.chat.again) scheduleChat();
      break;
    }
    case "agent_options":
      if (state.agentChoices.onOptions(message) && state.screen === "new-agent") render();
      break;
    case "conversation_refused":
      if (state.starting?.kind === "resume") clearStarting();
      state.conversations.onRefused(message);
      render();
      break;
    case "queue_added":
      state.queue.onAdded(message);
      render();
      break;
    case "push_set":
      state.pushRegistered = message.active;
      if (state.pushEnabled && !message.active) {
        state.pushHint = t("O computador não aceitou os avisos deste navegador.");
        render();
      }
      break;
    case "self_update":
      if (!readOnly()) state.selfUpdate?.onStatus(message);
      break;
    case "workspaces": {
      state.workspaces = hiddenLast(message.workspaces ?? []);
      greetHost();
      if (openPending()) break;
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
      state.statuses.set(message.session_id, statusOf(message));
      if (message.title) renameSession(message.session_id, message.title);
      state.activity.set(message.session_id, Date.now());
      if (message.session_id === state.activeSession) scheduleChat();
      render();
      break;
    case "terminal_output":
      consumeOutput(message);
      break;
    case "approval_request":
      if (!state.approvals.has(message.id)) {
        state.approvalsLater = false;
        state.approvalsChangedAt = Date.now();
      }
      state.approvals.set(message.id, message);
      render();
      break;
    case "approval_resolved":
      forgetApproval(message.id);
      render();
      break;
    case "session_started":
    case "session_opened":
      if (state.starting) openStartedSession(message.session_id);
      break;
    case "upload_progress":
      uploads.onProgress(message);
      break;
    case "upload_failed":
      uploads.onFailed(message);
      break;
    case "access_log_result":
      state.accessLog = Array.isArray(message.entries) ? message.entries : [];
      state.accessLogLoading = false;
      if (state.sheet === "access-log") render();
      break;
    case "error":
      if (message.code === "approval_not_found") {
        showToast(t("Esse pedido já foi respondido"));
        break;
      }
      if (message.code === "remote_update_disabled") {
        if (!readOnly()) state.selfUpdate?.onDisabled();
        break;
      }
      state.error = message.code === "note_changed"
        ? t("A nota mudou no computador depois que você a abriu. Nada foi gravado. Copie o seu texto antes de sair e abra a nota de novo.")
        : startFailure(message) || `${message.code}: ${message.message}`;
      if (message.code === "model_unavailable") state.agentChoices.refresh();
      clearStarting();
      if (state.sheet === "conversations") state.conversations.fail(state.error);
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
      state.activityMetrics.onError(message);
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
        if (showingTab("files")) render();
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
        if (showingTab("files")) render();
      }
      break;
    case "git_status_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitStatus = message;
        state.gitLoading = false;
        if (showingTab("git")) render();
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
        if (showingTab("git")) render();
      }
      break;
    case "git_log_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitLog = Array.isArray(message.commits) ? message.commits : [];
        state.gitMaxLanes = Math.max(1, Number(message.max_lanes) || 1);
        state.gitLogLoaded = true;
        if (showingTab("git")) render();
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
        if (showingTab("git")) render();
      }
      break;
    case "git_refs_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitRefs = message;
        state.gitRefsLoading = false;
        if (state.sheet === "git-refs" || showingTab("git")) render();
      }
      break;
    case "git_op_result":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.gitBusyOp = "";
        if (message.ok) {
          state.gitSecretWarning = "";
          if (message.op === "commit") {
            state.gitCommitDraft = "";
            clearField("#git-commit-msg");
          }
          if (message.op === "checkout") state.sheet = null;
          showToast(message.message || t("Concluído"));
        } else if (message.secret_warning) {
          state.gitSecretWarning = message.message || t("Possível segredo detectado nas alterações preparadas.");
        } else {
          state.error = message.message || t("Operação Git falhou.");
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
        if (showingTab("notes")) render();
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
          revision: message.revision,
          loading: false,
        };
        state.noteEditing = false;
        state.noteCreating = false;
        state.noteSaving = false;
        if (showingTab("notes")) render();
      }
      break;
    case "note_saved":
      if (String(message.workspace_id) === String(state.projectId)) {
        state.noteSaving = false;
        state.noteEditing = false;
        state.noteCreating = false;
        state.noteNewTitle = "";
        state.noteNewBody = "";
        showToast(t("Nota salva"));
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
        clearField("#orch-task-input");
        showToast(message.queued?.length ? t("Mensagem adicionada à fila") : t("Orquestrador iniciado"));
      }
      if (showingTab("graph")) render();
      break;
    case "agent_usage_result":
      state.usageData = message;
      state.usageLoading = false;
      if (state.screen === "usage") render();
      break;
    case "activity_metrics_result":
      if (state.activityMetrics.onResult(message) && state.screen === "activity") render();
      break;
    case "orchestrator_runs": {
      const runs = Array.isArray(message.runs) ? message.runs : [];
      const changed = !state.orchestratorLoaded || JSON.stringify(runs) !== JSON.stringify(state.orchestratorRuns);
      state.orchestratorRuns = runs;
      state.orchestratorLoaded = true;
      if (changed && (state.screen === "home" || state.screen === "graph" || showingTab("graph"))) render();
      break;
    }
    case "flow_started": {
      const result = state.flowControl.onStarted(message);
      if (!result) break;
      if (result.ok) {
        closeFlowSheet();
        showToast(t("Execução criada. O plano vai esperar a sua aprovação."));
        state.screen = "flow";
        state.widePanel = "flow";
        state.userSelectedWidePanel = true;
      }
      render();
      break;
    }
    case "flow_control_ack":
      if (state.flowControl.onControlAck(message)) render();
      break;
    case "flow_node_details":
      if (state.flowControl.onNodeDetails(message)) render();
      break;
    case "flow_diff":
      if (state.flowControl.onDiff(message)) render();
      break;
    case "flow_state":
      state.flow.onFlowState(message);
      if (state.flow.view.runs.some((run) => run.id === state.flowControl.expectedRunId)) {
        state.flow.selectRun(state.flowControl.expectedRunId);
        state.flowControl.expectedRunId = "";
      }
      state.flowControl.onView(state.flow.view, { send: sendFlow, nodeOpen: state.sheet === "flow-node" });
      if (hasFlow()) render();
      syncFlowCacheTimer();
      break;
    case "session_metrics":
      if (state.flow.onSessionMetrics(message) && flowVisible()) render();
      syncFlowCacheTimer();
      break;
    case "pong":
      break;
    default:
      break;
  }
}

function handleLibrary(message) {
  const { library } = state;
  if (message.type === "library") library.onList(message);
  else if (message.type === "library_text") library.onText(message);
  else {
    const name = library.item(message.id)?.name ?? "";
    const link = library.item(message.id)?.link;
    const done = library.onDone(message);
    if (done === "saved") showToast(t("Alterações salvas"));
    else if (done === "created") showToast(t("Criado no computador"));
    else if (done === "deleted") showToast(link ? t("Atalho {0} apagado", name) : t("{0} foi para a lixeira", name));
  }
  if (state.sheet === "library-delete" && !library.deleting) state.sheet = null;
  if (showingTab("library")) render();
}

/** Only the list, when it is what is on the screen: a word being typed stays as it is. */
function refreshConversations() {
  if (state.sheet !== "conversations") return;
  const list = $("#conversation-list");
  if (!list) {
    if (!state.conversations.picked) render();
    return;
  }
  list.innerHTML = renderConversationResults(state.conversations, conversationTools());
  bindConversationActs(list);
}

function consumeOutput(message) {
  if (message.session_id !== state.activeSession) return;
  if (state.awaitingScreen) {
    // Subscribed again in the same connection: what was on its way belongs to the old screen.
    if (message.seq !== 1) return;
    state.awaitingScreen = false;
  }
  if (!Number.isSafeInteger(message.seq) || message.seq <= state.lastAck) return;
  if (message.seq > state.lastAck + state.receiveWindow) {
    state.error = t("O desktop enviou saída fora da janela de crédito.");
    render();
    return;
  }
  let data;
  try {
    data = message.is_base64 ? decodeBase64(message.data) : message.data;
  } catch {
    state.error = t("A saída do terminal chegou corrompida.");
    render();
    return;
  }
  state.activity.set(message.session_id, Date.now());
  state.outputBuffer.set(message.seq, data);
  let consumed = false;
  while (state.outputBuffer.has(state.lastAck + 1)) {
    const next = state.lastAck + 1;
    appendTerminal(state.outputBuffer.get(next), next === 1);
    state.outputBuffer.delete(next);
    state.lastAck = next;
    consumed = true;
  }
  if (consumed) sendApp({ type: "ack", session_id: state.activeSession, seq: state.lastAck });
}

// Output goes through a terminal emulator at the desktop's size, so redraws, cursor
// moves and spacing come out as the desktop shows them. Chunks are decoded in order
// with a streaming decoder, because a character can be split between two chunks.
function appendTerminal(data, first) {
  const text = typeof data === "string" ? data : state.decoder.decode(data, { stream: true });
  state.term.feed(text);
  const announced = first ? null : announcedSize(text);
  if (announced) followHostSize(announced);
  writeXterm(state.activeSession, text);
  if (fitsPhone() && announced && state.phoneFit && !sameSize(announced, state.phoneFit) && state.sizedSession !== state.activeSession) {
    schedulePhoneFit();
  }
  if (chatSession() && state.chat.session === state.activeSession) {
    const before = shownView();
    if (state.chat.onTerminal(state.term.text())) chatChanged(before);
  }
  if (shownView() === "terminal") queueTerminalRender();
  scheduleChat();
}

// The phone shows an agent tab as a conversation or as the terminal. The computer reads the
// conversation, and is asked again when the tab prints something.

const CHAT_PAUSE_MS = 1200;
/** Agents write some of the history without printing. */
const CHAT_EVERY_MS = 5000;
const CHAT_WAIT_MS = 6000;

let chatTimer = null;

/** The agent tab on the screen, if its conversation can be asked for. */
function chatSession() {
  if (state.screen !== "terminal" || !state.activeSession || wideShell() || !hasChat()) return null;
  return activeSession()?.kind === "agent" ? state.activeSession : null;
}

function activeSession() {
  return state.workspaces.flatMap((workspace) => workspace.sessions ?? []).find((item) => item.id === state.activeSession);
}

function shownView() {
  return chatSession() && state.chat.session === state.activeSession ? state.chat.view() : "terminal";
}

/** Before each render: the tab on the screen is the one asked about. */
function followChat() {
  const session = chatSession();
  if (!session) return;
  if (state.chat.session !== session) state.chat.open(session);
  if (state.chat.known !== null || state.chat.askedAt || !state.chat.ask()) return;
  setTimeout(() => {
    const view = shownView();
    if (state.chat.session === session) {
      let changed = state.chat.giveUp();
      if (state.chat.onTerminal(state.term.text())) changed = true;
      if (changed) chatChanged(view);
    }
  }, CHAT_WAIT_MS);
}

function scheduleChat() {
  if (chatTimer || !chatSession()) return;
  chatTimer = setTimeout(() => {
    chatTimer = null;
    // Behind the terminal it can wait until the person comes back to it.
    if (state.chat.known && shownView() === "terminal") return;
    if (chatSession() && state.chat.session === state.activeSession && document.visibilityState !== "hidden") state.chat.ask();
  }, CHAT_PAUSE_MS);
}

setInterval(() => {
  if (state.chat.dropStale(sessionIsRunning())) queueTerminalRender();
  scheduleChat();
}, CHAT_EVERY_MS);

/** `before`: the view that was on the screen. */
function chatChanged(before) {
  if (!chatSession()) return;
  const view = shownView();
  // The tabs appear with the first answer.
  if (view !== before || !$(".view-tabs")) {
    state.scrolledAway = false;
    render();
    // Only the terminal needs the tab at the size of this screen.
    if (view === "terminal") fitPhone();
    else releaseSize();
  } else if (view === "chat") {
    queueTerminalRender();
  }
}

function pickView(view) {
  const before = shownView();
  if (view === before) return;
  state.chat.pick(view);
  if (view === "chat") {
    if (state.chat.source === "terminal") state.chat.onTerminal(state.term.text());
    state.chat.ask();
  }
  chatChanged(before);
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

// The terminal has one size, on the computer. This screen asks for its own when it opens a tab or
// is used, and gives it back when it leaves; the last one to use the tab decides.

function canResize() {
  return connected() && !readOnly() && hasCapability(state.hostCapabilities, "resize");
}

/** Space the blocks view leaves at the left of the text (`.block` in index.html). */
const BLOCK_INSET = 14;

/** Whether the phone layout is showing a terminal it can fit to the screen. */
function fitsPhone() {
  return state.screen === "terminal" && state.activeSession && !wideShell() && canResize() && shownView() === "terminal";
}

function measurePhone() {
  const output = $("#terminal-output");
  if (!output) return null;
  const probe = document.createElement("span");
  probe.style.cssText = "position:absolute;visibility:hidden;white-space:pre";
  probe.textContent = "0".repeat(50);
  output.append(probe);
  const w0 = probe.getBoundingClientRect().width;
  probe.textContent = "─".repeat(50);
  const wDash = probe.getBoundingClientRect().width;
  const style = getComputedStyle(output);
  const cellHeight = parseFloat(style.lineHeight);
  probe.remove();
  const inset = state.termView === "screen" ? 0 : BLOCK_INSET;
  return gridFor({
    width: output.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) - inset - 4,
    height: output.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom),
    cellWidth: Math.max(w0, wDash) / 50,
    cellHeight,
  });
}

function sendSize(size) {
  state.sizedSession = state.activeSession;
  sendApp({ type: "resize", session_id: state.activeSession, cols: size.cols, rows: size.rows });
}

/** Asks for a new screen of the tab: the computer rewraps the old lines, this app does not. */
function refreshScreen() {
  state.awaitingScreen = true;
  state.lastAck = 0;
  state.outputBuffer.clear();
  resetTerminal();
  sendApp({ type: "subscribe", session_id: state.activeSession, window: 32 });
}

/** Fits the terminal to the phone, if it is not already. */
function fitPhone() {
  if (!fitsPhone()) return;
  const fit = nextFit(state.phoneFit, measurePhone());
  if (!fit) return;
  state.phoneFit = fit;
  if (state.sizedSession === state.activeSession && sameSize(fit, state.term)) return;
  sendSize(fit);
  refreshScreen();
}

let phoneFitTimer = null;

function schedulePhoneFit() {
  clearTimeout(phoneFitTimer);
  phoneFitTimer = setTimeout(fitPhone, 200);
}

function updateXtermDims(cols, rows) {
  const el = $("#ds-term-dims");
  if (el && cols > 0 && rows > 0) el.textContent = `${cols}×${rows}`;
}

/** Someone else changed the size of the tab. It stays so until this screen is used again. */
function followHostSize(size) {
  if (!size || !xtermCtrl.term || sameSize(size, xtermCtrl.term)) return;
  xtermCtrl.lastSize = null;
  xtermCtrl.term.resize(size.cols, size.rows);
  updateXtermDims(xtermCtrl.term.cols, xtermCtrl.term.rows);
}

/** This screen is being used: it takes the size of the tab back. */
function claimSize() {
  if (!canResize()) return;
  if (fitsPhone()) fitPhone();
  else if (xtermCtrl.term && !xtermCtrl.lastSize) fitXterm();
}

/** This screen no longer shows the tab. */
function releaseSize() {
  const session = state.sizedSession;
  state.sizedSession = null;
  xtermCtrl.lastSize = null;
  if (session && connected() && hasCapability(state.hostCapabilities, "release_size")) {
    sendApp({ type: "release_size", session_id: session });
  }
}

function sendXtermResize(cols, rows) {
  if (!state.activeSession || !canResize()) return;
  const clamped = clampRemoteSize(cols, rows);
  if (xtermCtrl.lastSize && xtermCtrl.lastSize.cols === clamped.cols && xtermCtrl.lastSize.rows === clamped.rows) {
    return;
  }
  xtermCtrl.lastSize = clamped;
  sendSize(clamped);
}

function fitXterm() {
  if (!xtermCtrl.term || !xtermCtrl.fit || !xtermCtrl.el?.isConnected) return;
  try {
    xtermCtrl.fit.fit();
    updateXtermDims(xtermCtrl.term.cols, xtermCtrl.term.rows);
    sendXtermResize(xtermCtrl.term.cols, xtermCtrl.term.rows);
  } catch {
    // Ignore layout races when hidden.
  }
}

function scheduleXtermFit() {
  if (xtermCtrl.resizeTimer) clearTimeout(xtermCtrl.resizeTimer);
  xtermCtrl.resizeTimer = setTimeout(() => {
    xtermCtrl.resizeTimer = null;
    fitXterm();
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
  bindTerminalFiles(host);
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
  // Not in `onData`: xterm.js also answers questions of the program there, with nobody typing.
  for (const use of ["keydown", "pointerdown", "wheel"]) {
    container.addEventListener(use, claimSize, { capture: true, passive: true });
  }
  host.appendChild(container);
  xtermCtrl.el = container;
  loadXtermModules().then(({ Terminal, FitAddon }) => {
    if (xtermCtrl.sessionId !== targetSession || !container.isConnected) return;
    const term = new Terminal({
      fontFamily: '"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace',
      fontSize: state.termFontSize,
      fontWeight: "400",
      fontWeightBold: "600",
      lineHeight: 1.32,
      cursorBlink: true,
      cursorStyle: "bar",
      cursorInactiveStyle: "outline",
      macOptionIsMeta: true,
      smoothScrollDuration: 80,
      scrollback: 5000,
      theme: orbitXtermTheme(state.accent, isLightUi()),
      disableStdin: readOnly(),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(container);
    xtermCtrl.term = term;
    xtermCtrl.fit = fit;
    term.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown") return true;
      if (event.ctrlKey && event.shiftKey && !event.altKey && !event.metaKey) {
        const k = event.key.toLowerCase();
        if (k === "c" && term.hasSelection()) {
          navigator.clipboard?.writeText(term.getSelection()).catch(() => {});
          return false;
        }
        if (k === "v" && !readOnly()) {
          navigator.clipboard?.readText().then((txt) => {
            if (txt && connected() && state.activeSession === targetSession) sendInput(targetSession, txt);
          }).catch(() => {});
          return false;
        }
      }
      if (event.ctrlKey && !event.shiftKey && !event.altKey && !event.metaKey) {
        if (event.key === "=" || event.key === "+") {
          event.preventDefault();
          saveTermFontSize(state.termFontSize + 1);
          render();
          return false;
        }
        if (event.key === "-") {
          event.preventDefault();
          saveTermFontSize(state.termFontSize - 1);
          render();
          return false;
        }
        if (event.key === "0") {
          event.preventDefault();
          saveTermFontSize(13);
          render();
          return false;
        }
      }
      return true;
    });
    term.onData((data) => {
      if (readOnly() || !connected() || state.activeSession !== targetSession) return;
      sendInput(targetSession, data);
    });
    if (xtermCtrl.pending) term.write(xtermCtrl.pending);
    try {
      fit.fit();
      updateXtermDims(term.cols, term.rows);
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
  if (shownView() === "chat") return renderChat(state.chat, { running: sessionIsRunning() }, { escapeHtml, icon });
  if (state.termView === "screen") {
    return `<pre class="terminal-raw${canResize() ? " fitted" : ""}">${state.term.html()}</pre>`;
  }
  return renderBlocks(state.term.text(), sessionIsRunning());
}

function updateJumpButton(output) {
  const away = output.scrollHeight - output.scrollTop - output.clientHeight > 80;
  state.scrolledAway = away;
  const btn = $("#jump-bottom");
  if (btn) btn.hidden = !away;
}

// Enquanto a pessoa seleciona o texto do terminal, a tela não é refeita: refazer apagaria a
// seleção. O que chegou nesse meio-tempo aparece quando ela copia ou desiste.
const picking = { text: "", render: false, output: false, timer: null };

function pickingOutput() {
  const output = $("#terminal-output");
  const selection = window.getSelection();
  if (!output || state.screen !== "terminal" || output.dataset.session !== String(state.activeSession)) return false;
  if (!selection?.rangeCount || selection.isCollapsed) return false;
  return output.contains(selection.anchorNode) || output.contains(selection.focusNode);
}

function followPicking() {
  const bar = $("#pick-bar");
  if (pickingOutput()) {
    clearTimeout(picking.timer);
    picking.timer = null;
    picking.text = String(window.getSelection());
    if (bar) bar.hidden = false;
    return;
  }
  if (picking.timer || !(picking.render || picking.output || (bar && !bar.hidden))) return;
  // No iPhone o toque em Copiar desfaz a seleção antes do clique: o botão espera por ele.
  picking.timer = setTimeout(stopPicking, 350);
}

function stopPicking() {
  clearTimeout(picking.timer);
  const { render: all, output } = picking;
  Object.assign(picking, { text: "", render: false, output: false, timer: null });
  if (pickingOutput()) window.getSelection().removeAllRanges();
  const bar = $("#pick-bar");
  if (bar) bar.hidden = true;
  if (all) render();
  else if (output) queueTerminalRender();
}

document.addEventListener("selectionchange", followPicking);
// Um toque em outra parte da tela vale mais que a seleção.
document.addEventListener("click", (event) => {
  if (pickingOutput() && !event.target.closest?.("#terminal-output, #pick-bar")) stopPicking();
}, true);

function queueTerminalRender() {
  if (state.renderQueued) return;
  state.renderQueued = true;
  requestAnimationFrame(() => {
    state.renderQueued = false;
    const output = $("#terminal-output");
    if (!output) return;
    for (const key of document.querySelectorAll("[data-page-key]")) key.hidden = !state.term.altActive;
    if ((output.dataset.view === "chat") !== (shownView() === "chat")) return;
    if (pickingOutput() || picking.timer) {
      picking.output = true;
      return;
    }
    const stick = !state.scrolledAway && (output.scrollHeight - output.scrollTop - output.clientHeight < 80);
    output.innerHTML = renderTerminalBody();
    if (stick) {
      output.scrollTop = output.scrollHeight;
      state.scrolledAway = false;
    }
    updateJumpButton(output);
  });
}

// The desktop refuses more than 64 KiB in one message, so a long paste goes in parts.
function sendInput(sessionId, text) {
  for (const data of inputChunks(text)) sendApp({ type: "input", session_id: sessionId, data });
}

function sendTerminalText(text) {
  const sessionId = state.activeSession;
  if (!sessionId || !text) return;
  claimSize();
  // Text and Enter go as separate writes: TUIs in raw mode (e.g. Claude Code)
  // treat a single chunk ending in "\n" as a paste and never submit it, and
  // Enter is "\r" there, not "\n".
  sendInput(sessionId, text);
  setTimeout(() => sendApp({ type: "input", session_id: sessionId, data: "\r" }), 60);
  chatSent(text);
}

function chatSent(text) {
  if (state.chat.session !== state.activeSession) return;
  state.chat.sent(text);
  state.scrolledAway = false;
  if (shownView() === "chat") queueTerminalRender();
}

const UPLOAD_TICK_MS = 3000;
/** An agent needs a moment to open a pasted image before the Enter that submits it. */
const FILES_ENTER_MS = 500;

const uploads = new Uploads({
  send: (message) => {
    if (!connected()) return false;
    sendApp(message);
    return true;
  },
  changed: () => {
    renderAttachments();
    if (uploads.active && !uploadTimer) {
      uploadTimer = setInterval(() => uploads.tick(), UPLOAD_TICK_MS);
    } else if (!uploads.active && uploadTimer) {
      clearInterval(uploadTimer);
      uploadTimer = null;
    }
    submitWhenReady();
    insertWhenReady();
  },
});
let uploadTimer = null;
/** `{ sessionId, text }` of the message that goes out as soon as its files arrive. */
let submitPending = null;
let filePicker = null;

function canUpload() {
  return !readOnly() && hasCapability(state.hostCapabilities, "uploads");
}

// Outside `app`, because a new render replaces everything in it while the camera is open.
function pickFiles() {
  if (!filePicker) {
    filePicker = document.createElement("input");
    Object.assign(filePicker, { type: "file", multiple: true, hidden: true, id: "attach-input" });
    filePicker.addEventListener("change", () => {
      const files = Array.from(filePicker.files ?? []);
      filePicker.value = "";
      attachFiles(files);
    });
    document.body.append(filePicker);
  }
  filePicker.click();
}

function attachFiles(files) {
  const sessionId = state.activeSession;
  if (!sessionId) return;
  const room = Math.max(0, MAX_FILES - uploads.of(sessionId).length);
  if (files.length > room) showToast(t("Até {0} arquivos por mensagem", MAX_FILES));
  if (state.wideMode) insertInto = sessionId;
  for (const file of files.slice(0, room)) {
    uploads.add(sessionId, file.name || "foto.jpg", () => preparePhoto(file));
  }
}

/** Session of the wide screen whose files go to its prompt when they are all in the computer. */
let insertInto = null;

// On the wide screen the person types straight into the terminal, so there is no message to wait
// for: the files are pasted in the prompt, without Enter.
function insertWhenReady() {
  const sessionId = insertInto;
  if (!sessionId) return;
  if (!uploads.of(sessionId).length) {
    insertInto = null;
    return;
  }
  if (uploads.sending(sessionId) || uploads.failed(sessionId) || !connected()) return;
  insertInto = null;
  sendApp({ type: "input_with_files", session_id: sessionId, text: "", uploads: uploads.take(sessionId) });
  sendApp({ type: "input", session_id: sessionId, data: " " });
  if (sessionId === state.activeSession) xtermCtrl.term?.focus();
}

/** Files dropped on the terminal, or an image pasted in it. */
function bindTerminalFiles(host) {
  if (!canUpload()) return;
  const carriesFiles = (data) => Array.from(data?.types ?? []).includes("Files");
  const take = (event, data) => {
    if (!carriesFiles(data)) return;
    // Capture phase: xterm.js would paste the text that comes with the file.
    event.preventDefault();
    event.stopPropagation();
    host.classList.remove("dropping");
    attachFiles(Array.from(data.files));
  };
  host.addEventListener("paste", (event) => take(event, event.clipboardData), true);
  host.addEventListener("drop", (event) => take(event, event.dataTransfer), true);
  host.addEventListener("dragover", (event) => {
    if (!carriesFiles(event.dataTransfer)) return;
    event.preventDefault();
    host.classList.add("dropping");
  });
  host.addEventListener("dragleave", () => host.classList.remove("dropping"));
}

function renderAttachments() {
  const strip = $("#attach-strip");
  if (!strip) return;
  const items = uploads.of(state.activeSession);
  strip.innerHTML = renderUploads(items, { escapeHtml, icon });
  const shown = !strip.hidden;
  strip.hidden = !items.length;
  if (shown === strip.hidden) {
    // The terminal got shorter or taller: keep its end in view.
    scheduleXtermFit();
    const output = $("#terminal-output");
    if (output && !state.scrolledAway) output.scrollTop = output.scrollHeight;
  }
  $(".send-button")?.classList.toggle("waiting", submitPending?.sessionId === state.activeSession);
}

/** Sends `text` with the files of the message box. False when there are none, or they are not all
 *  there yet: then the message goes by itself when the last one arrives. `held` keeps the text
 *  meanwhile, for a screen that closes; otherwise it stays in the message box. */
function submitWithFiles(text, { held = false } = {}) {
  const sessionId = state.activeSession;
  if (!uploads.of(sessionId).length) return false;
  if (uploads.failed(sessionId)) {
    showToast(t("Tire o arquivo que falhou ou toque nele para tentar de novo"));
    return false;
  }
  if (uploads.sending(sessionId) || !connected()) {
    submitPending = { sessionId, text: held ? text : null };
    renderAttachments();
    showToast(t("A mensagem sai quando o envio terminar"));
    return false;
  }
  submitPending = null;
  claimSize();
  const session = state.workspaces.flatMap((workspace) => workspace.sessions ?? []).find((item) => item.id === sessionId);
  const long = text.length > 15000;
  if (long) sendApp({ type: "input", session_id: sessionId, data: text });
  sendApp({ type: "input_with_files", session_id: sessionId, text: long ? "" : text, uploads: uploads.take(sessionId) });
  // In a shell, a file alone is only typed: there is no command to run yet.
  if (session?.kind === "agent" || text.trim()) {
    setTimeout(() => sendApp({ type: "input", session_id: sessionId, data: "\r" }), FILES_ENTER_MS);
    chatSent(text);
  }
  return true;
}

function submitWhenReady() {
  if (!submitPending) return;
  const { sessionId, text } = submitPending;
  if (sessionId !== state.activeSession || uploads.failed(sessionId) || !uploads.of(sessionId).length) {
    // Not sent after all: a held text goes back to its screen.
    if (text !== null) state.longPromptDraft = text;
    submitPending = null;
    renderAttachments();
    return;
  }
  const input = $("#terminal-input");
  if (!input || uploads.sending(sessionId) || !connected()) return;
  if (submitWithFiles(text ?? input.value) && text === null) emptyMessage(input);
}

function resetTerminal() {
  state.term = new TerminalScreen();
  state.decoder = outputDecoder();
}

function subscribe(sessionId) {
  state.returnScreen = state.screen === "project" ? "project" : (state.screen === "flow" ? "flow" : "home");
  const owner = sessionProject(state.workspaces, sessionId);
  if (owner) selectProject(owner.id);
  // The same tab again in this connection: output of the previous subscription may still come.
  state.awaitingScreen = state.subscribed.has(sessionId);
  state.subscribed.add(sessionId);
  if (state.activeSession !== sessionId) {
    releaseSize();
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
  dismissNotices(sessionId);
  setScreen("terminal");
  // First the size, so that the screen already comes with lines of the right width.
  if (fitsPhone()) {
    state.phoneFit = nextFit(state.phoneFit, measurePhone());
    if (state.phoneFit) sendSize(state.phoneFit);
  }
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
  if (typeof window !== "undefined" && !window.confirm(onServer() ? t("Encerrar esta sessão no servidor?") : t("Fechar este terminal no computador? O que estiver rodando nele para."))) return;
  sendApp({ type: "close_session", session_id: sessionId });
  if (state.activeSession === sessionId) {
    disposeXterm();
    state.activeSession = null;
    if (!state.wideMode) setScreen("project");
  }
  render();
}

function renderBrand() {
  return `<div class="brand-mark" aria-hidden="true"><svg class="icon" viewBox="0 0 100 100"><path fill="currentColor" stroke="none" fill-rule="nonzero" d="M 85.35 2.17 C 80.14 2.83 74.96 4.57 68.34 7.93 L 64.92 9.67 L 63.46 9.18 C 50.35 4.67 35.06 7.29 23.79 15.96 C 10.18 26.46 4.32 43.40 8.34 60.55 L 8.85 62.71 L 7.32 65.23 C -0.62 78.40 -2.09 89.06 3.28 94.43 C 12.03 103.20 34.86 94.71 59.59 73.52 L 62.32 71.15 L 63.32 71.39 C 68.48 72.64 72.93 68.24 72.03 62.79 L 71.88 61.91 L 74.24 59.38 C 96.25 35.74 105.43 13.48 96.58 5.21 C 94.06 2.85 89.59 1.64 85.35 2.17 Z M 90.86 8.30 C 100.08 11.76 89.69 35.10 69.51 56.21 L 67.87 57.93 L 66.89 57.60 C 61.99 56.04 56.99 60.74 58.09 65.88 L 58.34 67.13 L 56.66 68.59 C 36.29 86.43 13.73 96.46 7.36 90.55 C 4.90 88.28 5.21 82.81 8.16 75.84 C 9.16 73.48 11.27 69.43 11.48 69.43 C 11.56 69.43 12.17 70.39 12.85 71.56 C 15.74 76.58 21.04 82.38 25.27 85.16 C 25.94 85.59 29.08 84.10 35.29 80.41 C 37.81 78.91 37.75 78.98 36.68 78.50 C 34.36 77.46 30.47 74.38 28.40 71.93 C 15.57 56.93 18.93 32.11 35.10 22.42 C 51.19 12.79 71.66 20.61 77.64 38.67 C 77.91 39.53 78.18 40.35 78.24 40.51 C 78.44 41.11 83.30 33.89 86.02 28.96 L 86.74 27.66 L 85.55 25.90 C 82.42 21.21 77.64 16.58 72.91 13.65 C 71.17 12.56 71.11 12.68 74.20 11.31 C 81.52 8.09 87.46 7.01 90.86 8.30 Z M 32.23 34.38 L 29.79 36.84 L 36.39 43.34 C 40.00 46.91 42.97 49.92 42.97 50.02 C 42.97 50.12 40.02 53.14 36.43 56.74 L 29.88 63.28 L 32.29 65.68 L 34.67 68.07 L 43.71 59.02 L 52.73 50.00 L 43.69 40.96 L 34.67 31.93 L 32.23 34.38 Z M 91.31 43.32 C 88.77 47.27 82.32 55.41 79.08 58.79 C 78.36 59.57 78.05 60.10 77.64 61.33 C 74.41 71.09 66.68 78.42 57.01 80.84 C 55.21 81.29 55.10 81.35 52.25 83.50 C 49.20 85.78 43.34 89.73 41.25 90.92 C 39.79 91.76 39.79 91.80 41.07 92.09 C 45.31 93.01 51.89 93.22 55.96 92.60 C 75.10 89.63 89.55 75.29 92.52 56.33 C 93.11 52.58 92.89 42.62 92.21 42.21 C 92.13 42.15 91.74 42.66 91.31 43.32 Z"/></svg></div>`;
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
      <textarea id="pairing-url" class="field mono" rows="3" placeholder="${t("Cole aqui o link de pareamento…")}" aria-label="${t("Link de pareamento")}">${escapeHtml(state.pasteValue)}</textarea>
      <button class="button primary wide" id="pair-url" ${state.busy ? "disabled" : ""}>${state.busy ? t("Conectando…") : t("Conectar")}</button>
      <details class="manual-pair">
        <summary>${t("Inserir dados manualmente")}</summary>
        <div class="fields">
          <label>${t("Endereço do relay")}<input id="relay-url" class="field" placeholder="${t("https://relay.exemplo.com")}" inputmode="url"></label>
          <label>${t("Código")}<input id="pair-code" class="field mono" placeholder="AB12-CD34"></label>
          <label>${t("Chave pública do desktop (dpk)")}<input id="desktop-key" class="field mono" placeholder="Base64 URL-safe"></label>
          <label>${t("Segredo do QR (ps)")}<input id="pair-secret" class="field mono" placeholder="Base64 URL-safe"></label>
          <button class="button wide" id="pair-manual" ${state.busy ? "disabled" : ""}>${t("Parear dispositivo")}</button>
        </div>
      </details>
    </div>` : "";
  return `
    <section class="pairing-screen">
      ${renderBrand()}
      <h1>${t("Orbit Remoto")}</h1>
      <p class="lede">${state.scanning ? t("Aponte a câmera para o código do Orbit no desktop.") : t("Escaneie o código mostrado no Orbit do seu desktop.")}</p>
      <div class="viewfinder" aria-label="${t("Visor da câmera")}">
        ${state.scanning ? '<video id="scan-video" playsinline muted></video>' : ""}
        <span class="corner tl"></span><span class="corner tr"></span><span class="corner bl"></span><span class="corner br"></span>
        <span class="scan-line"></span>
      </div>
      ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
      ${state.scanHint ? `<p class="push-hint" role="status">${escapeHtml(state.scanHint)}</p>` : ""}
      <div class="pairing-actions">
        <button class="button primary large wide" id="scan-start" ${state.busy ? "disabled" : ""}>${icon("scan")} ${state.scanning ? t("Parar câmera") : t("Escanear código")}</button>
        <button class="button large wide" id="photo-scan" ${state.busy ? "disabled" : ""}>${icon("scan")} ${t("Tirar foto do QR")}</button>
        <input id="photo-input" type="file" accept="image/*" capture="environment" hidden>
        ${state.pasteOpen ? "" : `<button class="text-button" id="paste-toggle">${t("Colar link de pareamento")}</button>`}
      </div>
      ${paste}
      ${saved ? `<div class="saved-list"><p class="label">${t("Dispositivos pareados")}</p><div class="list-group">${saved}</div></div>` : ""}
      <p class="crypto-note">${icon("lock", "icon-sm")} ${t("Criptografado de ponta a ponta")}</p>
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

function renderHiddenToggle(count) {
  return `<button class="session-row hidden-toggle" data-action="hidden-toggle" aria-expanded="${state.hiddenOpen}">
    <span class="session-copy"><strong>${t("Ocultos ({0})", count)}</strong><small>${t("Ocultados no computador")}</small></span>
    <span class="hidden-chevron${state.hiddenOpen ? " open" : ""}">${icon("chev-down", "icon-sm")}</span>
  </button>`;
}

function renderViewToggle() {
  const option = (mode, label) => `<button class="seg-option${state.sessionView === mode ? " active" : ""}" data-view="${mode}" aria-pressed="${state.sessionView === mode}">${label}</button>`;
  return `<div class="seg" role="group" aria-label="${t("Mostrar terminais")}">${option("projects", t("Por projeto"))}${option("all", t("Todos"))}</div>`;
}

// Início: terminals grouped by project (default) or one flat list.
function renderSessionsSection(rows) {
  if (readOnly()) {
    const body = rows.length
      ? rows.map((row) => renderSessionRow(row)).join("")
      : `<p class="empty-note">${t("O compartilhamento terminou ou a aba foi fechada no computador.")}</p>`;
    return `<section class="section"><p class="label">${t("Sessões")}</p><div class="list-group">${body}</div></section>`;
  }
  const projects = groupByProject(state.workspaces, state.statuses, state.activity);
  if (!projects.length) {
    return `<section class="section"><p class="label">${t("Projetos")}</p><div class="list-group"><p class="empty-note">${t("Nenhum projeto aberto no computador.")}</p></div></section>`;
  }
  if (state.sessionView === "all") {
    const listed = rows.filter((row) => !row.hidden || sessionBusy(row));
    const body = listed.length
      ? listed.map((row) => renderSessionRow(row)).join("")
      : `<p class="empty-note">${t("Nenhum terminal aberto. Abra um projeto para iniciar um.")}</p>`;
    return `<section class="section" id="sessions-section">
      <div class="section-head"><p class="label">${t("Terminais")}</p>${renderViewToggle()}</div>
      <div class="list-group">${body}</div>
    </section>`;
  }
  const { shown, hidden, listed } = splitHidden(projects, state.hiddenOpen);
  return `<section class="section" id="sessions-section">
    <div class="section-head"><p class="label">${t("Projetos")}</p>${renderViewToggle()}</div>
    <div class="list-group">${shown.map(renderProjectRow).join("")}</div>
    ${hidden.length ? `<div class="list-group hidden-group">${renderHiddenToggle(hidden.length)}${listed.map(renderProjectRow).join("")}</div>` : ""}
  </section>`;
}

function renderStartActions(workspaceId) {
  const busy = Boolean(state.starting) || !connected();
  const label = state.starting?.kind === "terminal" ? t("Abrindo…") : "Terminal";
  return `<div class="start-actions">
    <button class="button primary" data-start-terminal="${escapeHtml(workspaceId)}" ${busy ? "disabled" : ""}>${icon("terminal", "icon-sm")} ${label}</button>
    <button class="button subtle" data-start-agent="${escapeHtml(workspaceId)}" ${busy ? "disabled" : ""}>${icon("bot", "icon-sm")} ${t("Agente")}</button>
    ${renderPastButton(workspaceId)}
  </div>`;
}

function renderPastButton(workspaceId) {
  if (!hasConversations()) return "";
  return `<button type="button" class="button subtle past-button" data-past="${escapeHtml(workspaceId)}" ${state.starting ? "disabled" : ""}>${icon("history", "icon-sm")} ${t("Continuar conversa antiga")}</button>`;
}

// Pede ao computador uma aba nova e abre ela quando chegar o session_started.
function startSession(kind, payload) {
  clearStarting();
  state.error = "";
  const timer = setTimeout(() => {
    // Computador sem session_started (versão antiga): só atualiza a lista.
    clearStarting();
    if (kind === "resume") state.conversations.onRefused({ code: "timeout" });
    sendApp({ type: "list_workspaces" });
    render();
  }, payload.isolate ? WORKTREE_TIMEOUT_MS : START_TIMEOUT_MS);
  state.starting = { kind, workspaceId: payload.workspace_id, isolate: Boolean(payload.isolate), timer };
  sendApp(payload);
  render();
}

function clearStarting() {
  if (state.starting?.timer) clearTimeout(state.starting.timer);
  state.starting = null;
}

// O nome de uma aba de agente acompanha a conversa.
function renameSession(sessionId, title) {
  for (const workspace of state.workspaces) {
    const session = (workspace.sessions ?? []).find((item) => item.id === sessionId);
    if (session) session.title = title;
  }
}

function openStartedSession(sessionId) {
  const workspaceId = state.starting?.workspaceId ?? null;
  clearStarting();
  const known = state.workspaces.some((workspace) => (workspace.sessions ?? []).some((item) => item.id === sessionId));
  if (!known) sendApp({ type: "list_workspaces" });
  if (workspaceId) {
    selectProject(workspaceId);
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
    idle: t("Pronto"),
    planning: t("Planejando…"),
    review: t("Aguardando revisão"),
    running: t("Executando…"),
    finished: t("Concluído"),
    stopped: t("Parado"),
    error: t("Erro"),
  };
  const phaseLabel = phaseMap[live?.phase] ?? t("Pronto");
  const queued = live?.queued ?? [];
  const queueHtml = queued.length
    ? `<div class="orch-queue-list">
        <p class="label" style="font-size:11.5px">${t("Na fila ({0})", queued.length)}</p>
        ${queued.map((q, i) => `<div class="orch-queue-item"><span class="orch-queue-num">#${i + 1}</span><span>${escapeHtml(q)}</span></div>`).join("")}
      </div>`
    : "";
  const liveBox = `<div class="orch-live-box">
    <div class="orch-live-head">
      <span style="display:inline-flex;align-items:center;gap:8px">${renderLeadDot(active ? "accent" : "", active)}<span>${escapeHtml(phaseLabel)}</span></span>
      <button type="button" class="icon-button" style="width:32px;height:32px" data-action="orch-refresh" aria-label="${t("Atualizar orquestrador")}">${icon("refresh", "icon-xs")}</button>
    </div>
    ${active && live?.task ? `<p class="note-p" style="margin:0;font-size:13px">${escapeHtml(live.task)}</p>` : ""}
    <form class="git-commit-row" id="orch-task-form">
      <input id="orch-task-input" class="field" placeholder="${active && !hasFlowControl() ? t("Enfileirar próxima mensagem…") : t("Nova tarefa para o Orquestrador…")}" value="${escapeHtml(state.orchTaskDraft)}" autocomplete="off">
      <button type="submit" class="button primary" ${state.orchSending || !connected() ? "disabled" : ""}>${active && !hasFlowControl() ? t("Fila") : t("Rodar")}</button>
    </form>
    ${queueHtml}
  </div>`;
  const runs = state.orchestratorRuns;
  const list = runs.length
    ? runs.slice(0, 10).map(renderRunRow).join("")
    : `<p class="empty-note">${t("Nenhuma execução do Orquestrador ainda.")}</p>`;
  return `${liveBox}<section class="section"><p class="label">${t("Execuções recentes")}</p><div class="list-group">${list}</div></section>`;
}

function renderProjectNotes() {
  if (state.noteCreating) {
    return `<section class="section">
      <div class="diff-head">
        <button class="crumb-btn" data-action="note-close" style="color:var(--accent)">${t("← Notas")}</button>
        <span class="crumb-btn cur">${t("Nova nota")}</span>
      </div>
      <form class="sheet-stack" id="note-create-form">
        <input id="note-new-title" class="field" placeholder="${t("Nome da nota (ex.: Arquitetura)")}" value="${escapeHtml(state.noteNewTitle)}" required>
        <textarea id="note-new-body" class="field prompt-field mono" rows="10" placeholder="${t("# Título&#10;&#10;Escreva em Markdown…")}">${escapeHtml(state.noteNewBody)}</textarea>
        <button type="submit" class="button primary wide" ${state.noteSaving || !connected() ? "disabled" : ""}>${state.noteSaving ? t("Salvando…") : t("Criar nota")}</button>
      </form>
    </section>`;
  }
  if (state.noteOpen) {
    const note = state.noteOpen;
    if (note.loading) {
      return `<section class="section"><div class="list-group"><p class="empty-note">${t("Carregando nota…")}</p></div></section>`;
    }
    if (state.noteEditing) {
      return `<section class="section">
        <div class="diff-head">
          <button class="crumb-btn" data-action="note-edit-cancel" style="color:var(--accent)">${t("Cancelar")}</button>
          <span class="crumb-btn cur" style="overflow:hidden;text-overflow:ellipsis">${escapeHtml(note.title)}</span>
        </div>
        <form class="sheet-stack" id="note-edit-form">
          <textarea id="note-edit-text" class="field prompt-field mono" rows="14">${escapeHtml(state.noteEditDraft)}</textarea>
          <button type="submit" class="button primary wide" ${state.noteSaving || !connected() ? "disabled" : ""}>${state.noteSaving ? t("Salvando…") : t("Salvar alterações")}</button>
        </form>
      </section>`;
    }
    return `<section class="section">
      <div class="diff-head">
        <button class="crumb-btn" data-action="note-close" style="color:var(--accent)">${t("← Notas")}</button>
        <span class="crumb-btn cur" style="overflow:hidden;text-overflow:ellipsis">${escapeHtml(note.title)}</span>
        ${note.truncated ? "" : `<button class="text-button accent" style="margin-left:auto;min-height:32px;padding:0 8px" data-action="note-edit-start">${t("Editar")}</button>`}
      </div>
      ${note.truncated ? `<p class="push-hint" style="margin:0 2px 8px">${t("Nota grande: só o começo aparece aqui. Para editar, abra no Orbit do computador.")}</p>` : ""}
      <article class="note-card">${renderNoteMarkdown(note.content)}</article>
    </section>`;
  }
  const hasVault = Boolean(state.notesVaultName);
  return `<section class="section">
    <div class="git-commit-row" style="margin-bottom:12px">
      <input id="note-search" class="field" placeholder="${hasVault ? t("Buscar em {0}…", state.notesVaultName) : t("Buscar notas…")}" value="${escapeHtml(state.notesSearch)}" autocomplete="off">
      ${hasVault ? `<button class="button primary" data-action="note-new-open" ${!connected() ? "disabled" : ""}>${t("+ Nota")}</button>` : ""}
      <button class="icon-button" style="width:40px;height:40px" data-action="notes-refresh" aria-label="${t("Atualizar notas")}">${icon("refresh", "icon-xs")}</button>
    </div>
    <div class="list-group" id="note-results">${renderNoteList()}</div>
  </section>`;
}

function bindNoteList() {
  app.querySelectorAll("[data-open-note]").forEach((button) => {
    button.addEventListener("click", () => requestOpenNote(button.dataset.openNote, Number(button.dataset.noteVault) || 0));
  });
}

function renderNoteList() {
  const hasVault = Boolean(state.notesVaultName);
  const query = state.notesSearch.trim().toLowerCase();
  const filtered = query
    ? state.notesList.filter((n) => n.title.toLowerCase().includes(query) || n.path.toLowerCase().includes(query) || (n.tags ?? []).some((t) => t.toLowerCase().includes(query)))
    : state.notesList;
  let body;
  if (state.notesLoading && !state.notesLoaded) {
    body = `<p class="empty-note">${t("Carregando notas do vault…")}</p>`;
  } else if (!hasVault && !state.notesList.length) {
    body = `<p class="empty-note">${t("Nenhum vault de notas configurado no desktop para este projeto.")}</p>`;
  } else if (!filtered.length) {
    body = `<p class="empty-note">${t("Nenhuma nota encontrada.")}</p>`;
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
  return body;
}

function renderUsage() {
  const data = state.usageData;
  const meter = (label, pct, resetIso) => {
    if (pct == null) return "";
    const cls = pct >= 90 ? "err" : pct >= 80 ? "warn" : "";
    const reset = resetIso ? timeUntil(Date.parse(resetIso)) : "";
    return `<div class="quota-meter">
      <div class="quota-meter-row"><span>${escapeHtml(label)}${reset ? ` · ${t("reinicia {0}", escapeHtml(reset))}` : ""}</span><strong>${pct}%</strong></div>
      <div class="quota-track"><div class="quota-fill ${cls}" style="width:${Math.min(100, Math.max(0, pct))}%"></div></div>
    </div>`;
  };
  let content;
  if (state.usageLoading && !data) {
    content = `<div class="list-group"><p class="empty-note">${t("Carregando cotas e uso…")}</p></div>`;
  } else if (!data) {
    content = `<div class="list-group"><p class="empty-note">${t("Sem dados de uso ou desktop ainda sem suporte a cotas remotas.")}</p></div>`;
  } else {
    const kpis = `<div class="kpi-grid">
      <div class="kpi-tile"><small>${t("Hoje")}</small><strong>${escapeHtml(formatUsdCents(data.today_cents))}</strong></div>
      <div class="kpi-tile"><small>${t("7 dias")}</small><strong>${escapeHtml(formatUsdCents(data.week_cents))}</strong></div>
      <div class="kpi-tile"><small>${t("30 dias")}</small><strong>${escapeHtml(formatUsdCents(data.month_cents))}</strong></div>
    </div>`;
    const cards = (data.providers ?? []).map((p) => {
      const meters = meter(t("Janela de 5h"), p.five_hour_pct, p.five_hour_reset)
        + meter(t("Semana (7d)"), p.seven_day_pct, p.seven_day_reset);
      const obs = p.observed_at ? t("Atualizado {0}", relativeTime(Date.parse(p.observed_at))) : t("Sem leitura de cota ainda");
      return `<div class="quota-card">
        <div class="quota-head"><strong class="with-mark">${agentMark(p.name)}${escapeHtml(p.name)}</strong><small>${escapeHtml(obs)}</small></div>
        ${meters || `<p class="empty-note" style="padding:4px 0">${t("Abra uma sessão deste agente no desktop para capturar a cota.")}</p>`}
        <div class="quota-meter-row" style="padding-top:6px;border-top:1px solid var(--line)">
          <span>${p.sessions === 1 ? t("1 sessão (7d) · {0} tokens", escapeHtml(formatCompactCount(p.tokens))) : t("{0} sessões (7d) · {1} tokens", p.sessions, escapeHtml(formatCompactCount(p.tokens)))}</span>
          <strong>${escapeHtml(formatUsdCents(p.week_cents))}</strong>
        </div>
      </div>`;
    }).join("");
    const recent = (data.recent ?? []).length
      ? `<section class="section"><p class="label">${t("Sessões recentes")}</p><div class="list-group">${data.recent.map((r) => {
        const when = r.updated_at ? relativeTime(Date.parse(r.updated_at)) : "";
        return `<div class="setting-row">
          ${agentMark(r.agent)}
          <span class="session-copy"><strong>${escapeHtml(r.project || r.agent)}</strong><small>${escapeHtml(r.agent)}${r.model ? ` · ${escapeHtml(r.model)}` : ""} · ${escapeHtml(formatCompactCount(r.tokens))} tok${when ? ` · ${escapeHtml(when)}` : ""}</small></span>
          <strong class="mono" style="font-size:13px">${escapeHtml(formatUsdCents(r.cost_cents))}</strong>
        </div>`;
      }).join("")}</div></section>`
      : "";
    content = `${kpis}<section class="section"><p class="label">${t("Cotas dos agentes")}</p><div class="sheet-stack">${cards}</div></section>${recent}`;
  }
  return `<main class="page">
    <header class="page-head">
      <h1>${t("Uso e cotas")}</h1>
      <div class="head-actions">
        <button class="circle-btn" data-action="usage-refresh" aria-label="${t("Atualizar uso")}">${icon("refresh", "icon-sm")}</button>
      </div>
    </header>
    ${renderOffline()}
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    ${content}
  </main>
  ${renderNav("usage")}`;
}

function renderActivity() {
  const body = renderActivityView(state.activityMetrics, {
    capable: hasActivity(),
    readOnly: readOnly(),
    connected: connected(),
    escapeHtml,
    icon,
  });
  return `<main class="page activity-page">
    ${renderOffline()}
    ${body}
  </main>
  ${renderNav("activity")}`;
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
    body = `<p class="empty-note">${t("Carregando diff…")}</p>`;
  } else if (diff.binary) {
    body = `<p class="empty-note">${t("Arquivo binário — diff indisponível.")}</p>`;
  } else if (!diff.lines.length) {
    body = `<p class="empty-note">${t("Nenhuma diferença encontrada.")}</p>`;
  } else {
    const comments = hasQueue() ? state.review.onDiff(state.projectId, diff) : null;
    body = `${comments ? `<p class="push-hint" style="margin:0 2px 8px">${t("Toque numa linha para comentar.")}</p>` : ""}<div class="code-viewer"><div class="code-scroll" id="diff-scroll" style="--term-size:${state.termFontSize}px">${renderDiffLines(diff.lines, comments, { escapeHtml })}</div></div>`;
  }
  return `<section class="section">
    <div class="diff-head">
      <button class="crumb-btn" data-action="git-close-diff" style="color:var(--accent)">${t("← Voltar")}</button>
      <span class="crumb-btn cur" style="overflow:hidden;text-overflow:ellipsis">${escapeHtml(fileName)}</span>
      <span class="diff-stats"><span class="add">+${diff.additions}</span><span class="del">-${diff.deletions}</span></span>
    </div>
    ${diff.truncated ? `<p class="push-hint" style="margin:0 2px 8px">${t("Diff truncado nas primeiras 800 linhas.")}</p>` : ""}
    ${body}
  </section>`;
}

function renderGitChangeGroup(title, items, side, { stageAction = null, bulkAction = null } = {}) {
  if (!items.length) return "";
  const bulk = bulkAction
    ? `<button class="text-button accent" style="min-height:28px;padding:0 6px;font-size:12.5px" data-git-stage-all="${bulkAction === "stage" ? "1" : "0"}">${bulkAction === "stage" ? t("Preparar tudo") : t("Tirar tudo")}</button>`
    : "";
  const rows = items.map((item) => {
    const { name, dir } = splitPathParts(item.path);
    const tone = gitStatusTone(item.status);
    const btn = stageAction
      ? `<button class="git-stage-btn" data-git-stage="${escapeHtml(item.path)}" data-stage-flag="${stageAction === "stage" ? "1" : "0"}" aria-label="${stageAction === "stage" ? t("Preparar") : t("Tirar do stage")} ${escapeHtml(item.path)}">${stageAction === "stage" ? "+" : "−"}</button>`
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
    body = `<p class="empty-note">${t("Carregando commit…")}</p>`;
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
      : `<p class="empty-note">${t("Nenhum arquivo alterado neste commit.")}</p>`;
    const when = detail.time ? relativeTime(detail.time * 1000) : "";
    body = `
      <div class="git-commit-detail-body">
        <strong style="display:block;color:var(--fg);font-size:14.5px;margin-bottom:4px">${escapeHtml(detail.subject)}</strong>
        <small style="color:var(--fg-3)">${escapeHtml(detail.oid.slice(0, 7))} · ${escapeHtml(detail.author)}${when ? ` · ${escapeHtml(when)}` : ""}</small>
        ${detail.body ? `<div style="margin-top:8px">${escapeHtml(detail.body)}</div>` : ""}
      </div>
      <p class="label" style="margin:0 4px 8px">${t("Arquivos ({0})", detail.files.length)}</p>
      <div class="list-group">${rows}</div>`;
  }
  return `<section class="section">
    <div class="diff-head">
      <button class="crumb-btn" data-action="git-close-commit" style="color:var(--accent)">${t("← Histórico")}</button>
      <span class="crumb-btn cur mono">${escapeHtml(detail.oid.slice(0, 7))}</span>
    </div>
    ${body}
  </section>`;
}

function renderProjectGit() {
  return `${renderGitArea()}${hasQueue() ? renderReviewBar(state.review, state.projectId) : ""}`;
}

function renderGitArea() {
  if (state.gitDiff) return renderGitDiffView(state.gitDiff);
  if (state.gitCommitDetail) return renderGitCommitDetail(state.gitCommitDetail);
  if (state.gitLoading && !state.gitStatus) {
    return `<section class="section"><div class="list-group"><p class="empty-note">${t("Carregando status do Git…")}</p></div></section>`;
  }
  if (!state.gitStatus) {
    return `<section class="section"><div class="list-group"><p class="empty-note">${t("Sem dados do Git ou desktop ainda sem suporte a Git remoto.")}</p></div></section>`;
  }
  if (!state.gitStatus.is_repo) {
    return `<section class="section"><div class="list-group"><p class="empty-note">${t("Esta pasta não é um repositório Git.")}</p></div></section>`;
  }
  const st = state.gitStatus;
  const ab = [st.ahead ? `↑${st.ahead}` : "", st.behind ? `↓${st.behind}` : ""].filter(Boolean).join(" ");
  const busy = Boolean(state.gitBusyOp) || !connected();
  const bar = `<div class="git-bar">
    <button class="git-branch-pill" data-action="git-refs" aria-label="${t("Branches e refs")}">
      ${icon("branch", "icon-xs")}
      <span>${escapeHtml(st.branch || "HEAD")}</span>
      ${ab ? `<span class="git-ab">${escapeHtml(ab)}</span>` : ""}
    </button>
    <button class="git-act" data-git-sync="fetch" ${busy ? "disabled" : ""}>${state.gitBusyOp === "fetch" ? t("Buscando…") : "Fetch"}</button>
    <button class="git-act" data-git-sync="pull" ${busy ? "disabled" : ""}>${icon("download", "icon-xs")} ${state.gitBusyOp === "pull" ? t("Puxando…") : "Pull"}</button>
    <button class="git-act" data-git-sync="push" ${busy ? "disabled" : ""}>${icon("upload", "icon-xs")} ${state.gitBusyOp === "push" ? t("Enviando…") : "Push"}</button>
    <button class="git-act" data-action="git-refresh" aria-label="${t("Atualizar Git")}">${icon("refresh", "icon-xs")}</button>
  </div>`;
  const subBtn = (id, label) => `<button class="seg-option${state.gitSubtab === id ? " active" : ""}" data-git-subtab="${id}" aria-pressed="${state.gitSubtab === id}">${label}</button>`;
  const totalChanges = st.staged.length + st.unstaged.length + st.untracked.length + st.conflicted.length;
  const subtabs = `<div class="seg full" style="margin-bottom:14px" role="group" aria-label="${t("Visão Git")}">${subBtn("changes", totalChanges ? t("Alterações ({0})", totalChanges) : t("Alterações"))}${subBtn("history", t("Histórico"))}${hasWorktrees() ? subBtn("worktrees", "Worktrees") : ""}</div>`;

  if (state.gitSubtab === "worktrees" && hasWorktrees()) {
    return `${bar}${subtabs}${renderWorktrees(state.worktrees, { escapeHtml })}`;
  }

  if (state.gitSubtab === "history") {
    const commits = state.gitLog;
    let body;
    if (!state.gitLogLoaded) {
      body = `<p class="empty-note">${t("Carregando histórico e grafo…")}</p>`;
    } else if (!commits.length) {
      body = `<p class="empty-note">${t("Nenhum commit neste repositório.")}</p>`;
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
        <button type="button" class="button compact subtle" data-action="git-secret-dismiss">${t("Cancelar")}</button>
        <button type="button" class="button compact danger-soft" data-action="git-commit-force">${t("Comitar mesmo assim")}</button>
      </div>
    </div>` : "";
  const commitBox = `<form class="git-commit-box" id="git-commit-form">
    <div class="git-commit-row">
      <input id="git-commit-msg" class="field" placeholder="${st.staged.length ? (st.staged.length === 1 ? t("Mensagem do commit (1 preparado)…") : t("Mensagem do commit ({0} preparados)…", st.staged.length)) : t("Prepare alterações (+) para comitar…")}" value="${escapeHtml(state.gitCommitDraft)}" autocomplete="off">
      <button type="submit" class="button primary" ${busy || !st.staged.length ? "disabled" : ""} ${state.gitBusyOp === "commit" ? `aria-label="${t("Comitando…")}"` : ""}>${state.gitBusyOp === "commit" ? "…" : "Commit"}</button>
    </div>
    ${secretWarn}
  </form>`;
  const lists = totalChanges
    ? [
      renderGitChangeGroup(t("Conflitos"), st.conflicted, "unstaged"),
      renderGitChangeGroup(t("Preparadas"), st.staged, "staged", { stageAction: "unstage", bulkAction: "unstage" }),
      renderGitChangeGroup(t("Alteradas"), st.unstaged, "unstaged", { stageAction: "stage", bulkAction: "stage" }),
      renderGitChangeGroup(t("Não rastreadas"), st.untracked, "untracked", { stageAction: "stage" }),
    ].join("")
    : `<div class="list-group"><p class="empty-note">${t("Árvore de trabalho limpa. Nenhuma alteração pendente.")}</p></div>`;
  return `${bar}${subtabs}${commitBox}${lists}`;
}

function renderProjectFiles(projectName) {
  if (state.fileOpen) {
    const f = state.fileOpen;
    const fileName = f.path.split("/").pop() || f.path;
    let body;
    if (f.loading) {
      body = `<p class="empty-note">${t("Carregando arquivo…")}</p>`;
    } else if (f.binary) {
      body = `<p class="empty-note">${t("Arquivo binário ({0}). Visualização disponível apenas para texto.", escapeHtml(formatBytes(f.size)))}</p>`;
    } else {
      const lines = f.content.replace(/\r\n?/g, "\n").split("\n");
      body = `<div class="code-viewer"><div class="code-scroll" style="--term-size:${state.termFontSize}px">${lines.map((line, idx) => `<div class="code-line"><span class="code-ln">${idx + 1}</span><span class="code-txt">${highlightCodeLine(line, f.path)}</span></div>`).join("")}</div></div>`;
    }
    return `<section class="section">
      <div class="crumb-bar">
        <button class="crumb-btn" data-action="close-file" style="color:var(--accent)">${t("← Arquivos")}</button>
        <span>/</span>
        <span class="crumb-btn cur">${escapeHtml(fileName)}</span>
        ${!f.loading && !f.binary ? `<button class="icon-button" style="margin-left:auto;width:34px;height:34px" data-action="copy-file" aria-label="${t("Copiar código")}">${icon("copy", "icon-xs")}</button>` : ""}
      </div>
      ${f.truncated ? `<p class="push-hint" style="margin:0 2px 10px">${t("Exibindo os primeiros 256 KB de {0}.", escapeHtml(formatBytes(f.size)))}</p>` : ""}
      ${body}
    </section>`;
  }
  const crumbs = pathCrumbs(state.dirPath);
  const entries = state.dirEntries;
  let body;
  if (state.dirLoading && !state.dirLoaded) {
    body = `<p class="empty-note">${t("Carregando arquivos…")}</p>`;
  } else if (!entries.length) {
    body = `<p class="empty-note">${t("Pasta vazia ou desktop ainda sem suporte a arquivos remotos.")}</p>`;
  } else {
    body = entries.map((entry) => `<button class="tree-row" ${entry.is_dir ? `data-open-dir="${escapeHtml(entry.path)}"` : `data-open-file="${escapeHtml(entry.path)}"`}>
      ${icon(entry.is_dir ? "folder" : "file", "icon-sm")}
      <span class="tree-name">${escapeHtml(entry.name)}</span>
      ${entry.git_status ? `<span class="dot warn" aria-label="${t("Modificado")}"></span>` : ""}
      ${entry.is_dir ? "" : `<span class="tree-size">${escapeHtml(formatBytes(entry.size))}</span>`}
    </button>`).join("");
  }
  return `<section class="section">
    <div class="crumb-bar">
      ${crumbs.map((c, idx) => `${idx > 0 ? "<span>/</span>" : ""}<button class="crumb-btn${idx === crumbs.length - 1 ? " cur" : ""}" data-open-dir="${escapeHtml(c.path)}">${escapeHtml(idx === 0 ? projectName : c.label)}</button>`).join("")}
      <button class="icon-button" style="margin-left:auto;width:34px;height:34px" data-open-dir="${escapeHtml(state.dirPath)}" aria-label="${t("Atualizar pasta")}">${icon("refresh", "icon-xs")}</button>
    </div>
    ${state.dirTruncated ? `<p class="push-hint" style="margin:0 2px 8px">${t("Mostrando os primeiros 300 itens.")}</p>` : ""}
    <div class="list-group">${body}</div>
  </section>`;
}

function renderProject() {
  const project = groupByProject(state.workspaces, state.statuses, state.activity)
    .find((item) => item.id === state.projectId);
  const workspace = state.workspaces.find((item) => String(item.id) === state.projectId);
  const name = project?.name ?? workspace?.name ?? t("Projeto");
  const path = project?.path ?? workspace?.path ?? "";
  const body = project?.rows.length
    ? project.rows.map((row) => renderSessionRow(row, { showFolder: false })).join("")
    : `<p class="empty-note">${workspace ? t("Nenhum terminal aberto neste projeto.") : t("Este projeto foi fechado no computador.")}</p>`;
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
  } else if (state.projectTab === "library" && hasLibrary()) {
    content = renderLibrary(state.library, libraryTools());
  } else {
    content = `${workspace ? renderStartActions(state.projectId) : ""}
    <section class="section">
      <p class="label">${project?.rows.length ? t("Abertos ({0})", project.rows.length) : t("Terminais")}</p>
      <div class="list-group">${body}</div>
    </section>
    ${workspace && hasQueue() ? renderProjectQueue(state.projectId) : ""}`;
  }
  return `<main class="page project-page">
    <header class="project-head">
      <button class="back-link" data-screen="home" aria-label="${t("Voltar para Projetos")}">${icon("back", "icon-sm")} ${t("Projetos")}</button>
      <div class="term-title"><strong class="project-title">${escapeHtml(name)}</strong>${path ? `<small class="mono">${escapeHtml(path)}</small>` : ""}</div>
      <span></span>
    </header>
    ${renderOffline()}
    ${!readOnly() && workspace ? `<div class="activity-bar" role="group" aria-label="${t("Área do projeto")}">${tabBtn("sessions", t("Sessões"))}${tabBtn("files", t("Arquivos"))}${tabBtn("git", "Git")}${hasLibrary() ? tabBtn("library", "Skills") : ""}${desktopOnlyAreas(state.hostCapabilities) ? tabBtn("graph", t("Grafo")) : ""}${tabBtn("notes", t("Notas"))}</div>` : ""}
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    ${content}
  </main>
  ${renderNav("home")}`;
}

function renderHostPill() {
  const label = state.desktop?.name ?? t("Desconectado");
  const title = connected() ? label : `${label} · ${connectionStatus().toLowerCase()}`;
  return `<button class="host-pill" data-open-sheet="hosts" aria-label="${t("Trocar computador: {0}", escapeHtml(title))}">
    <span class="dot ${connected() ? "ok" : ""} ${state.reconnecting ? "pulse" : ""}"></span>
    <span>${escapeHtml(label)}</span>
    ${icon("chev-down", "icon-xs")}
  </button>`;
}

// Sem conexão, a tela continua com os últimos dados: diz isso e de quando eles são.
function renderOffline() {
  const notice = offlineNotice({
    connected: connected(),
    revoked: state.revoked,
    name: state.desktop?.name,
    lastHeard: state.lastHeard,
    offlineAt: state.offlineAt,
  });
  if (!notice) return "";
  // Já à vista: cada nova tentativa redesenha a tela, sem repetir a entrada.
  const entry = notice.delay ? `style="animation-delay:${notice.delay}ms"` : 'style="animation:none"';
  return `<div class="offline-strip" role="status" ${entry}>
    <span class="copy"><strong>${escapeHtml(notice.title)}</strong>${notice.detail ? `<small>${escapeHtml(notice.detail)}</small>` : ""}</span>
    ${notice.retry ? `<button class="button compact subtle" data-action="reconnect-now" ${state.busy ? "disabled" : ""}>${state.busy ? t("Tentando…") : t("Tentar agora")}</button>` : ""}
  </div>`;
}

function renderFlow() {
  const isServer = hasCapability(state.hostCapabilities, "server");
  const canCreateWs = hasCapability(state.hostCapabilities, "create_workspace");
  return `<main class="page">
    <header class="page-head">
      <h1>Flow</h1>
      <div class="head-actions">
        ${renderHostPill()}
        ${canCreateWs && !readOnly() ? `<button class="circle-btn" data-open-sheet="create-workspace" aria-label="${t("Novo projeto no servidor")}">${icon("folder", "icon-sm")}</button>` : ""}
        ${readOnly() || !state.workspaces.length ? "" : `<button class="circle-btn" data-open-sheet="quick-new" aria-label="${t("Abrir novo terminal ou agente")}">${icon("plus", "icon-sm")}</button>`}
        <button class="circle-btn" data-action="flow-refresh" aria-label="${t("Atualizar Flow")}">${icon("refresh", "icon-sm")}</button>
      </div>
    </header>
    ${renderOffline()}
    ${isServer ? `<p class="push-hint" style="margin:-12px 2px 14px">${t("Conectado ao Orbit Server")}</p>` : ""}
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    ${renderFlowView(state.flow, {
      escapeHtml,
      icon,
      agentMark,
      workspaces: state.workspaces,
      approvals: state.approvals,
      hasMetrics: hasSessionMetrics(),
      onServer: isServer,
      wide: false,
      ...flowControlView(),
    })}
  </main>
  ${renderNav("flow")}`;
}

function renderHome() {
  const rows = flattenSessions(state.workspaces, state.statuses, state.activity);
  const items = attentionItems(rows);
  const attention = items.length ? `
    <section class="attention" aria-label="${t("Precisa de você")}">
      <div class="attention-top">
        <span>${t("Precisa de você")}</span>
        ${items.length > 1 ? `<span>${t("{0} itens", items.length)}</span>` : ""}
      </div>
      <div class="attention-inline-row">
        <div class="copy"><strong>${escapeHtml(items[0].title)}</strong><small>${t("Toque para revisar no terminal")}</small></div>
        <button class="button compact approve" data-review="${escapeHtml(items[0].id)}">${t("Revisar")}</button>
      </div>
    </section>` : "";
  const isServer = hasCapability(state.hostCapabilities, "server");
  const canCreateWs = hasCapability(state.hostCapabilities, "create_workspace");
  return `<main class="page">
    <header class="page-head">
      <h1>Orbit</h1>
      <div class="head-actions">
        ${renderHostPill()}
        ${canCreateWs && !readOnly() ? `<button class="circle-btn" data-open-sheet="create-workspace" aria-label="${t("Novo projeto no servidor")}">${icon("folder", "icon-sm")}</button>` : ""}
        ${readOnly() || !state.workspaces.length ? "" : `<button class="circle-btn" data-open-sheet="quick-new" aria-label="${t("Abrir novo terminal ou agente")}">${icon("plus", "icon-sm")}</button>`}
        <button class="circle-btn" data-action="refresh" aria-label="${t("Atualizar lista")}">${icon("refresh", "icon-sm")}</button>
      </div>
    </header>
    ${renderOffline()}
    ${isServer ? `<p class="push-hint" style="margin:-12px 2px 14px">${t("Conectado ao Orbit Server")}</p>` : ""}
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    ${attention}
    ${renderSessionsSection(rows)}
    ${readOnly() || !desktopOnlyAreas(state.hostCapabilities) ? "" : renderOrchestratorSection()}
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
    <span class="session-copy"><strong>${escapeHtml(run.task || run.id)}</strong><small>${t("{0} · {1} de {2}", escapeHtml(run.provider), done, total)}</small></span>
    ${when ? `<time>${escapeHtml(when)}</time>` : ""}
    <span class="saved-chevron">${icon("back", "icon-sm")}</span>
  </button>`;
}

function renderOrchestratorSection() {
  const runs = state.orchestratorRuns;
  const visible = state.runsExpanded ? runs : runs.slice(0, HOME_RUNS);
  const more = runs.length > HOME_RUNS
    ? `<button class="text-button more-button" data-action="runs-more">${state.runsExpanded ? t("Mostrar menos") : t("Ver todas ({0})", runs.length)}</button>`
    : "";
  return `<section class="section" id="orchestrator-section">
    <p class="label">${t("Orquestrador")}</p>
    <div class="list-group">${visible.length ? visible.map(renderRunRow).join("") + more : `<p class="empty-note">${t("Nenhuma execução do Orquestrador ainda.")}</p>`}</div>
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
  const deps = node.dependsOn.length ? node.dependsOn.map((id) => titles.get(id) ?? id).join(", ") : t("Nenhuma");
  return `<section class="node-detail" id="node-detail" aria-label="${t("Detalhe da subtarefa")}">
    <div class="node-detail-head"><p class="label">${t("Subtarefa")}</p><button class="icon-button" data-action="node-close" aria-label="${t("Fechar detalhe")}">${icon("x", "icon-sm")}</button></div>
    <strong class="node-detail-title">${escapeHtml(node.fullTitle)}</strong>
    <dl class="node-facts">
      <div><dt>${t("Estado")}</dt><dd><span class="dot ${info.tone === "muted" ? "" : info.tone}"></span>${escapeHtml(info.label)}</dd></div>
      <div><dt>${t("Nível")}</dt><dd>${escapeHtml(tierLabel(node.tier) || "—")}</dd></div>
      <div><dt>${t("Depende de")}</dt><dd>${escapeHtml(deps)}</dd></div>
    </dl>
  </section>`;
}

function renderGraph() {
  const run = state.orchestratorRuns.find((item) => item.id === state.graphRunId);
  const head = (title, meta) => `<header class="term-head graph-head">
      <button class="icon-button" data-screen="home" aria-label="${t("Voltar")}">${icon("back")}</button>
      <div class="term-title"><strong class="graph-task">${escapeHtml(title)}</strong>${meta}</div>
    </header>`;
  if (!run) {
    return `<div class="graph-screen">${head(t("Orquestrador"), "")}<p class="empty-note graph-empty">${state.orchestratorLoaded ? t("Execução não encontrada.") : t("Carregando…")}</p></div>`;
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
  const meta = `<small><span class="dot ${info.tone === "muted" ? "" : info.tone}"></span>${t("{0} · {1} de {2} · {3}", escapeHtml(run.provider), done, total, escapeHtml(info.label.toLowerCase()))}</small>`;
  return `<div class="graph-screen">
    ${head(run.task || run.id, meta)}
    ${state.error ? `<p class="notice" style="margin:0 20px 8px">${escapeHtml(state.error)}</p>` : ""}
    <p class="label graph-label">${t("Subtarefas")}</p>
    ${graph.nodes.length ? `<div class="graph-scroll" id="graph-scroll"><div class="graph-pad"><div class="graph-canvas" id="graph-canvas" style="width:${graph.width}px;height:${graph.height}px">
      <svg class="graph-edges" width="${graph.width}" height="${graph.height}" viewBox="0 0 ${graph.width} ${graph.height}" aria-hidden="true">${edges}</svg>
      ${nodes}
    </div></div></div>` : `<p class="empty-note graph-empty">${t("Esta execução não tem subtarefas.")}</p>`}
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
    && desktopOnlyAreas(state.hostCapabilities)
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

const WORKTREES_POLL_MS = 30000;
const worktreesPoll = { timer: null, workspace: null };

/** While they are on the screen the worktrees are read again now and then, as on the computer. */
function syncWorktreesPolling() {
  const wanted = showingTab("git") && state.gitSubtab === "worktrees" && !state.gitDiff && !state.gitCommitDetail
    && hasWorktrees() && connected() && document.visibilityState !== "hidden" ? String(state.projectId) : null;
  if (wanted === worktreesPoll.workspace) return;
  clearInterval(worktreesPoll.timer);
  worktreesPoll.workspace = wanted;
  if (!wanted) return;
  setTimeout(requestWorktrees, 0);
  worktreesPoll.timer = setInterval(requestWorktrees, WORKTREES_POLL_MS);
}

function requestWorktrees() {
  if (connected() && worktreesPoll.workspace) sendApp({ type: "list_worktrees", workspace_id: worktreesPoll.workspace });
}

function connectionStatus() {
  return connectionLabel({ connected: connected(), reconnecting: state.reconnecting, revoked: state.revoked });
}

function versionSummary() {
  return summarizeVersions({
    relayInfo: state.releaseInfo,
    desktops: state.desktops,
    activeDesktopId: state.desktop?.id ?? null,
    activeCapabilities: state.hostCapabilities,
    activeConnected: connected(),
  });
}

function relayBase() {
  return state.desktop?.relayUrl ? relayHttpBase(state.desktop.relayUrl) : location.origin;
}

/** Reads the relay version again when it is missing, old, or from another relay. */
function refreshVersionInfo() {
  const fresh = state.releaseInfo
    && state.releaseBase === relayBase()
    && Date.now() - state.releaseReadAt < RELEASE_INFO_MAX_AGE_MS;
  if (!fresh) fetchVersionInfo();
}

async function readVersionInfo(base, refresh) {
  try {
    const response = await fetch(`${base}/api/version${refresh ? "?refresh=1" : ""}`, { cache: "no-store" });
    if (response.ok) {
      const data = await response.json();
      if (data && typeof data === "object") return data;
    }
    // Relays older than /api/version still report their own version here.
    const health = await fetch(`${base}/healthz`, { cache: "no-store" });
    const version = health.ok ? (await health.json())?.version : null;
    return typeof version === "string" ? { relay_version: version } : null;
  } catch {
    return null;
  }
}

async function fetchVersionInfo({ refresh = false } = {}) {
  const base = relayBase();
  if (!base) return;
  const request = ++state.releaseRequest;
  if (state.releaseBase !== base) state.releaseInfo = null;
  state.releaseBase = base;
  state.releaseChecking = true;
  if (refresh) render();
  const info = await readVersionInfo(base, refresh);
  if (request !== state.releaseRequest) return;
  state.releaseChecking = false;
  if (info) {
    state.releaseInfo = info;
    state.releaseReadAt = Date.now();
  }
  // The pairing screen shows no versions and may have a field in use.
  if (state.screen !== "pairing") render();
}

function renderDesktopRow(desktop) {
  const current = state.desktop?.id === desktop.id;
  const status = current ? connectionStatus() : hostName(desktop.relayUrl);
  const rawVersion = cleanVersion(desktop.appVersion);
  const subtitle = rawVersion ? `${status} · v${rawVersion}` : status;
  const latestVersion = cleanVersion(state.releaseInfo?.latest_version);
  const outdated = isNewerVersion(rawVersion, latestVersion);
  const versionHint = outdated ? ` · <span class="ver-hint">${t("Atualizar v{0}", escapeHtml(latestVersion))}</span>` : "";
  let action;
  if (state.forgetPending === desktop.id) {
    action = `<button class="text-button" data-forget-cancel="${escapeHtml(desktop.id)}">${t("Cancelar")}</button><button class="text-button danger" data-forget-confirm="${escapeHtml(desktop.id)}">${t("Esquecer")}</button>`;
  } else if (current && (connected() || state.reconnecting)) {
    action = `<button class="text-button" data-forget="${escapeHtml(desktop.id)}">${t("Esquecer")}</button>`;
  } else {
    action = `<button class="text-button accent" data-switch="${escapeHtml(desktop.id)}" ${state.busy ? "disabled" : ""}>${t("Conectar")}</button><button class="text-button" data-forget="${escapeHtml(desktop.id)}">${t("Esquecer")}</button>`;
  }
  const safety = safetyLine(desktopSafetyNumber(desktop), desktop.verifiedSafety);
  const safetyButton = safety.text
    ? `<button class="safety-line mono${safety.verified ? " ok" : ""}" data-safety="${escapeHtml(desktop.id)}" aria-expanded="${state.safetyOpen === desktop.id}">${escapeHtml(safety.text)}</button>`
    : "";
  const nameButton = `<button class="name-button" data-rename="${escapeHtml(desktop.id)}" aria-label="${t("Renomear {0}", escapeHtml(desktop.name))}">${escapeHtml(desktop.name)}</button>`;
  const row = `<div class="setting-row">${icon("monitor")}<span class="session-copy">${nameButton}<small>${escapeHtml(subtitle)}${versionHint}</small>${safetyButton}</span>${current ? `<span class="dot ${connected() ? "ok" : ""} ${state.reconnecting ? "pulse" : ""}"></span>` : ""}${action}</div>`;
  if (state.renamePending === desktop.id) {
    return `${row}<form class="rename-form" data-rename-form="${escapeHtml(desktop.id)}"><input class="field" name="name" maxlength="40" autocomplete="off" enterkeyhint="done" aria-label="${t("Nome do computador")}" value="${escapeHtml(desktop.name)}"><div class="safety-actions"><button type="button" class="text-button" data-rename-cancel>${t("Cancelar")}</button><button class="text-button accent">${t("Salvar")}</button></div></form>`;
  }
  if (state.safetyOpen !== desktop.id || !safety.text) return row;
  return `${row}<div class="safety-check"><p>${t("Abra Configurações &gt; Remoto no computador. O número de segurança deste celular precisa ser igual a este.")}</p><div class="safety-actions"><button class="text-button" data-safety-mismatch="${escapeHtml(desktop.id)}">${t("Não confere")}</button><button class="text-button accent" data-safety-ok="${escapeHtml(desktop.id)}">${t("Confere")}</button></div></div>`;
}

function renderPushControl() {
  if (!pushSupported(window)) return "";
  const hint = state.pushHint ? `<small class="push-hint">${escapeHtml(state.pushHint)}</small>` : "";
  const control = state.pushEnabled
    ? `<button class="text-button accent" data-action="push-disable" aria-pressed="true">${t("Notificações ativas")}</button>`
    : `<button class="text-button accent" data-action="push-enable" aria-pressed="false">${t("Ativar notificações")}</button>`;
  return `<div class="setting-row">${icon("bell")}<span class="session-copy"><strong>${t("Notificações")}</strong><small>${t("Avisa quando um agente precisar de você.")}</small>${hint}</span>${control}</div>`;
}

function renderThemeControl() {
  const opt = (mode, label) => `<button class="seg-option${state.theme === mode ? " active" : ""}" data-theme-set="${mode}" aria-pressed="${state.theme === mode}">${label}</button>`;
  return `<div class="setting-row"><span class="session-copy"><strong>${t("Aparência")}</strong><small>${t("Tema do app no celular")}</small></span><div class="seg" role="group" aria-label="${t("Aparência")}">${opt("system", "Auto")}${opt("dark", t("Escuro"))}${opt("light", t("Claro"))}</div></div>`;
}

function renderLanguageControl() {
  const saved = savedLanguageMode();
  const opt = (mode, label) => `<button class="seg-option${saved === mode ? " active" : ""}" data-language-set="${mode}" aria-pressed="${saved === mode}">${label}</button>`;
  return `<div class="setting-row"><span class="session-copy"><strong>${t("Idioma")}</strong><small>${t("Idioma do app no celular")}</small></span><div class="seg" role="group" aria-label="${t("Idioma")}">${opt("system", "Auto")}${opt("pt", "Português")}${opt("en", "English")}</div></div>`;
}

function renderAccentControl() {
  return `<div class="setting-row"><span class="session-copy"><strong>${t("Cor de destaque")}</strong><small>${t("Mesma paleta do Orbit desktop")}</small></span><div class="swatches" role="group" aria-label="${t("Cor de destaque")}">${ORBIT_ACCENTS.map((hex) => `<button class="swatch${state.accent === hex ? " active" : ""}" data-accent-set="${hex}" style="background:${hex}" aria-label="${t("Cor {0}", hex)}" aria-pressed="${state.accent === hex}"></button>`).join("")}</div></div>`;
}

function renderVersionsSection() {
  const rows = versionSummary();
  const meta = {
    desktop: { label: "Orbit Desktop", iconName: "monitor" },
    server: { label: "Orbit Server", iconName: "terminal" },
    relay: { label: "Orbit Relay", iconName: "orbit" },
  };
  const activeKind = state.desktop
    ? (state.desktop.hostKind === "server" || !desktopOnlyAreas(state.hostCapabilities) ? "server" : "desktop")
    : null;
  const su = state.selfUpdate;
  const guest = readOnly();
  const remoteCapable = connected() && hasRemoteUpdate();

  const items = rows.map((row) => {
    const { label, iconName } = meta[row.kind];
    const isActiveHost = Boolean(!guest && state.desktop && row.kind === activeKind);
    const isRestarting = Boolean(isActiveHost && su?.isRestarting());
    const effectiveVersion = isActiveHost && su?.updatedVersion ? su.updatedVersion : row.version;

    let detail;
    if (effectiveVersion) detail = `v${effectiveVersion}`;
    else if (row.kind === "relay") detail = t("Indisponível");
    else if (!row.paired) detail = t("Não pareado");
    else detail = row.live ? t("Versão não informada") : t("Não conectado");
    if (row.hostName) detail += ` · ${row.hostName}`;
    if (effectiveVersion && (!row.live || isRestarting)) detail += ` · ${t("última conhecida")}`;

    let right = "";
    let extra = "";
    let panelHtml = "";

    const renderPassivePill = () => {
      if (row.status === "update") {
        const pillText = t("Atualizar v{0}", escapeHtml(row.latestVersion));
        return row.latestUrl
          ? `<a class="ver-pill update" href="${escapeHtml(row.latestUrl)}" target="_blank" rel="noopener noreferrer">${pillText}</a>`
          : `<span class="ver-pill update">${pillText}</span>`;
      }
      if (row.status === "current") return `<span class="ver-pill ok">${t("Atualizado")}</span>`;
      if (row.paired) return `<span class="ver-pill unknown">${effectiveVersion ? t("Não verificado") : t("Desconhecida")}</span>`;
      return "";
    };

    if (isActiveHost && su && (isRestarting || remoteCapable || su.disabled || su.updatedVersion)) {
      panelHtml = renderSelfUpdatePanel({
        controller: su,
        hostName: row.hostName,
        hostKind: row.kind,
        latestUrl: row.latestUrl,
        fallbackVersion: row.latestVersion,
      });
      const target = su.targetVersion || row.latestVersion;
      const hasUpdate = row.status === "update" || su.phase.kind === "available" || su.phase.kind === "blocked";
      if (su.updatedVersion) {
        right = `<span class="ver-pill ok">${t("Atualizado")}</span>`;
      } else if (isRestarting || su.isBusy() || su.confirmOpen || su.phase.kind === "unsupported" || su.disabled) {
        right = "";
      } else if (su.phase.kind === "up_to_date") {
        right = `<span class="ver-pill ok">${t("Atualizado")}</span>`;
      } else if (hasUpdate || su.phase.kind === "checking" || su.phase.kind === "failed") {
        const checking = su.phase.kind === "checking";
        right = `<button class="text-button accent upd-go" data-action="self-update-ask"${checking ? " disabled" : ""}>${checking ? t("Verificando…") : t("Atualizar agora")}</button>`;
        if (target) extra = `<span class="upd-avail ver-hint">${t("v{0} disponível", escapeHtml(target))}</span>`;
      } else {
        right = renderPassivePill();
      }
    } else {
      right = renderPassivePill();
      if (isActiveHost && row.live && state.hostGreeted && !remoteCapable) {
        extra = `<span class="upd-avail upd-sub" data-upd-unavailable>${row.kind === "server" ? t("Atualizações remotas indisponíveis neste servidor.") : t("Atualizações remotas indisponíveis neste computador.")}</span>`;
      }
    }

    return `<div class="setting-row" data-version-row="${row.kind}">${icon(iconName)}<span class="session-copy"><strong>${label}</strong><small class="mono">${escapeHtml(detail)}</small>${extra}</span>${right}</div>${panelHtml}`;
  }).join("");
  return `<section class="section" data-section="versions">
      <div class="section-head">
        <p class="label">${t("Versões")}</p>
        <button class="text-button accent ver-check-btn" data-action="check-versions" ${state.releaseChecking ? "disabled" : ""}>${state.releaseChecking ? t("Verificando…") : t("Verificar")}</button>
      </div>
      <div class="list-group">${items}</div>
    </section>`;
}

function renderSettings() {
  return `<main class="page">
    <header class="page-head"><h1>${t("Ajustes")}</h1></header>
    ${state.error ? `<p class="notice" role="alert">${escapeHtml(state.error)}</p>` : ""}
    <section class="section">
      <p class="label">${t("Computadores")}</p>
      <div class="list-group">
        ${state.desktops.map(renderDesktopRow).join("")}
        <div class="setting-row">${icon("link")}<span class="session-copy"><strong>${t("Parear outro computador")}</strong></span><button class="text-button accent" data-action="pair">${t("Abrir")}</button></div>
      </div>
    </section>
    <section class="section">
      <p class="label">${t("Preferências")}</p>
      <div class="list-group">
        ${renderLanguageControl()}
        ${renderThemeControl()}
        ${renderAccentControl()}
        ${renderPushControl()}
        <div class="setting-row">${icon("zap")}<span class="session-copy"><strong>${t("Snippets rápidos")}</strong><small>${t("{0} comandos salvos para o terminal", state.snippets.length)}</small></span><button class="text-button accent" data-open-sheet="snippets">${t("Gerenciar")}</button></div>
        <div class="setting-row">${icon("lock")}<span class="session-copy"><strong>${t("Trava local do navegador")}</strong><small>${state.lockConfig ? t("Ativa ({0})", state.lockConfig.mode === "webauthn" ? t("Passkey / biometria") : t("Senha local")) : t("Desligada · protege este navegador")}</small></span>${state.lockConfig ? `<button class="text-button" data-action="lock-now">${t("Bloquear")}</button><button class="text-button danger" data-action="lock-clear">${t("Remover")}</button>` : `<button class="text-button accent" data-open-sheet="lock-setup">${t("Configurar")}</button>`}</div>
        ${hasCapability(state.hostCapabilities, "access_log") ? `<div class="setting-row">${icon("note")}<span class="session-copy"><strong>${t("Log de acessos do servidor")}</strong><small>${t("Pareamentos, conexões e sessões")}</small></span><button class="text-button accent" data-action="open-access-log">${t("Ver")}</button></div>` : ""}
        <div class="setting-row">${icon("refresh")}<span class="session-copy"><strong>${t("Atualizar aplicativo")}</strong><small>${t("Recarrega a versão mais recente do relay")}</small></span><button class="text-button accent" data-action="force-reload">${t("Atualizar")}</button></div>
      </div>
    </section>
    ${renderVersionsSection()}
  </main>
  ${renderNav("settings")}`;
}

function renderBlocks(text, live) {
  const blocks = parseBlocks(text);
  return blocks.map((block, index) => {
    const last = index === blocks.length - 1;
    const running = live && last && !block.failed;
    const meta = block.failed ? `exit ${block.exit}` : running ? t("executando") : "";
    const output = block.output.join("\n");
    return `<div class="block${block.failed ? " failed" : ""}${running ? " live" : ""}">${block.command ? `<div class="block-cmd">${escapeHtml(block.command)}</div>` : ""}${output ? `<div class="block-out">${escapeHtml(output)}</div>` : ""}${meta ? `<div class="block-meta">${escapeHtml(meta)}</div>` : ""}</div>`;
  }).join("");
}

function sessionIsRunning() {
  return (state.statuses.get(state.activeSession)
    ?? state.workspaces.flatMap((workspace) => workspace.sessions ?? []).find((item) => item.id === state.activeSession)?.status) === "running";
}

function renderTerminal() {
  const current = activeSession();
  const owner = sessionProject(state.workspaces, state.activeSession);
  const chatting = shownView() === "chat";
  const status = statusInfo(state.statuses.get(state.activeSession) ?? statusOf(current));
  const running = sessionIsRunning();
  // The ones that answer an agent fill the row; the others come by swiping it.
  const mainKeys = [
    ["Esc", "Esc"],
    ["Tab", "Tab"],
    ["←", "arrow-left"],
    ["↑", "arrow-up"],
    ["↓", "arrow-down"],
    ["→", "arrow-right"],
    ["Enter", "↵"],
  ];
  const moreKeys = [
    ["Ctrl C", "^C", "danger-key"],
    ["Shift Tab", "⇧Tab", ""],
    ["Ctrl L", "^L", ""],
    ["Ctrl D", "^D", ""],
    ["Sim", "y↵", ""],
    ["Não", "n↵", ""],
  ];
  const keyLabel = { "↑": t("Seta para cima"), "↓": t("Seta para baixo"), "←": t("Seta para a esquerda"), "→": t("Seta para a direita"), "Shift Tab": t("Shift Tab (muda o modo do agente)"), "Ctrl C": t("Interromper (Ctrl C)"), "Ctrl L": t("Limpar tela (Ctrl L)"), "Ctrl D": t("Fim de entrada (Ctrl D)"), Enter: "Enter", Sim: t("Responder sim (y)"), "Não": t("Responder não (n)") };
  const keyButton = ([key, glyph, extra = ""], kind = "") => `<button class="key-button ${kind}${extra ? ` ${extra}` : ""}" data-key="${key}" aria-label="${t("Enviar {0}", keyLabel[key] ?? key)}">${glyph.startsWith("arrow") ? icon(glyph, "icon-sm") : glyph}</button>`;
  const subtitle = owner && owner.sessions.length > 1
    ? t("{0} · {1} abas", owner.name, owner.sessions.length)
    : status.label;
  const mark = agentMark(current?.title);
  const titleBlock = `<button class="term-switcher" data-open-sheet="tabs" aria-label="${t("Trocar aba do projeto: {0} ({1})", escapeHtml(current?.title ?? "Terminal"), escapeHtml(subtitle))}">
    ${mark || renderLeadDot(status.tone === "muted" ? "" : status.tone, running)}
    <span class="term-title"><strong>${escapeHtml(current?.title ?? "Terminal")}</strong><small>${mark ? `<span class="dot ${status.tone === "muted" ? "" : status.tone}${running ? " pulse" : ""}" style="width:6px;height:6px"></span>` : ""}${escapeHtml(subtitle)}</small></span>
    ${owner && !readOnly() ? icon("chev-down", "icon-xs") : ""}
  </button>`;
  const jump = `<button class="jump-bottom" id="jump-bottom" data-action="jump-bottom" aria-label="${t("Ir para o final")}" ${state.scrolledAway ? "" : "hidden"}>${icon("arrow-down", "icon-sm")}</button>`;
  return `<div class="term">
    <header class="term-head">
      <button class="icon-button" data-screen="${state.returnScreen}" aria-label="${t("Voltar")}">${icon("back")}</button>
      ${titleBlock}
      <button class="icon-button" data-action="menu" aria-label="${t("Mais opções")}" aria-expanded="${state.menuOpen}">${icon("ellipsis")}</button>
    </header>
    ${chatSession() && state.chat.known ? renderViewTabs(shownView()) : ""}
    ${renderOffline()}
    <div class="terminal-output${chatting ? " chat" : ""}" id="terminal-output" data-session="${escapeHtml(state.activeSession)}" data-view="${chatting ? "chat" : "terminal"}" role="log" aria-label="${chatting ? t("Conversa") : t("Saída do terminal")}" style="--term-size:${state.termFontSize}px">${renderTerminalBody()}</div>
    <div class="pick-bar" id="pick-bar" hidden>
      <span>${t("Tela parada enquanto você seleciona")}</span>
      <button class="button compact subtle" data-action="pick-stop">${t("Cancelar")}</button>
      <button class="button compact primary" data-action="pick-copy">${t("Copiar")}</button>
    </div>
    ${state.error ? `<p class="notice" style="margin:0 16px 8px">${escapeHtml(state.error)}</p>` : ""}
    ${readOnly() ? `<div class="term-dock">${jump}<p class="empty-note" style="margin:0;padding:4px">${t("Só leitura: esta aba foi compartilhada com você.")}</p></div>` : `<div class="term-dock">
      ${jump}
      ${chatting ? renderChatAsk(status) : ""}
      <div class="key-strip">
        ${mainKeys.map((key) => keyButton(key, key[0] === "Enter" ? "main primary-key" : "main")).join("")}
        ${moreKeys.map((key) => keyButton(key)).join("")}
        <button class="key-button tinted" data-open-sheet="snippets" aria-label="${t("Comandos rápidos")}">Snippets</button>
        ${[["PgUp", t("Página acima")], ["PgDn", t("Página abaixo")]].map(([key, label]) => `<button class="key-button" data-page-key data-key="${key}" aria-label="${label}" ${state.term.altActive ? "" : "hidden"}>${key}</button>`).join("")}
      </div>
      <div class="attach-strip" id="attach-strip" hidden></div>
      ${current?.kind === "agent" ? `<form class="composer message" id="terminal-form">
        ${canUpload() ? `<button type="button" class="composer-tool" data-action="attach" aria-label="${t("Anexar foto ou arquivo")}">${icon("clip", "icon-sm")}</button>` : ""}
        <textarea id="terminal-input" rows="1" placeholder="${t("Mensagem")}" aria-label="${t("Mensagem para o agente")}"></textarea>
        <button class="send-button" aria-label="${t("Enviar")}">${icon("send", "icon-sm")}</button>
      </form>` : `<form class="composer" id="terminal-form">
        ${canUpload() ? `<button type="button" class="composer-tool" data-action="attach" aria-label="${t("Anexar foto ou arquivo")}">${icon("clip", "icon-sm")}</button>` : `<span class="prompt-mark" aria-hidden="true">$</span>`}
        <input id="terminal-input" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" enterkeyhint="send" placeholder="${t("Comando ou mensagem…")}" aria-label="${t("Comando do terminal")}">
        <button type="button" class="composer-tool" data-open-sheet="long-prompt" aria-label="${t("Mensagem longa")}">${icon("expand", "icon-xs")}</button>
        <button class="send-button" aria-label="${t("Enviar")}">${icon("send", "icon-sm")}</button>
      </form>`}
    </div>`}
  </div>`;
}

/** The requests of the tab on the screen, which the conversation shows in place. */
function chatAsks() {
  return shownView() === "chat" ? Array.from(state.approvals.values()).filter((ask) => ask.session_id === state.activeSession) : [];
}

function renderChatAsk(status) {
  const asks = chatAsks();
  if (asks.length) {
    return `<div class="chat-ask" id="chat-ask">${asks.map((ask) => renderApproval(ask, state.approvalPicks.get(ask.id), { escapeHtml, icon, here: true })).join("")}</div>`;
  }
  // Agents that do not tell the computer what they want.
  if (status !== statusInfo("awaiting_approval")) return "";
  return `<div class="chat-ask"><p>${t("O agente pede uma permissão no terminal.")}</p><button class="button wide" data-chat-view="terminal">${t("Ver no terminal")}</button></div>`;
}

/** An agent's message box grows with the text, up to the height in the style. */
function growMessage(input = $("#terminal-input")) {
  if (input?.tagName !== "TEXTAREA") return;
  input.style.height = "auto";
  input.style.height = `${input.scrollHeight}px`;
}

function emptyMessage(input) {
  input.value = "";
  growMessage(input);
}

function renderNewAgent() {
  const selected = state.agentWorkspace ?? state.projectId;
  const optionsFor = (list) => list.map((workspace) =>
    `<option value="${escapeHtml(workspace.id)}" ${String(workspace.id) === selected ? "selected" : ""}>${escapeHtml(workspace.name)}</option>`).join("");
  const hidden = state.workspaces.filter((workspace) => workspace.hidden);
  const workspaceOptions = optionsFor(state.workspaces.filter((workspace) => !workspace.hidden))
    + (hidden.length ? `<optgroup label="${t("Ocultos")}">${optionsFor(hidden)}</optgroup>` : "");
  const provider = state.agentChoices.agent(state.agentProvider);
  const providerOptions = state.agentChoices.names().map(([id, label]) =>
    `<option value="${escapeHtml(id)}" ${id === provider ? "selected" : ""}>${escapeHtml(label)}</option>`).join("");
  const starting = state.starting?.kind === "agent";
  const canPerms = hasCapability(state.hostCapabilities, "agent_permissions") || hasCapability(state.hostCapabilities, "server");
  const permOpt = (skip, label) => `<button type="button" class="seg-option${state.agentSkipPermissions === skip ? " active" : ""}" data-agent-skip="${skip ? "1" : "0"}" aria-pressed="${state.agentSkipPermissions === skip}">${label}</button>`;
  return `<main class="page">
    <header class="page-head">
      <h1>${t("Agentes")}</h1>
      ${renderHostPill()}
    </header>
    ${renderOffline()}
    <form class="agent-form" id="agent-form">
      ${state.error ? `<p class="notice">${escapeHtml(state.error)}</p>` : ""}
      <label>${t("Projeto")}<select class="field" id="agent-workspace" required>${workspaceOptions}</select></label>
      <label>${t("Provedor")}<span class="field-mark"><span id="agent-provider-mark">${agentMark(provider)}</span><select class="field" id="agent-provider">${providerOptions}</select></span></label>
      ${renderAgentChoices(state.agentChoices, state.agentProvider, { escapeHtml })}
      ${canPerms ? `<label>${t("Permissões no servidor")}<div class="seg full" role="group" aria-label="${t("Modo de permissões")}">${permOpt(false, t("Pedir permissão"))}${permOpt(true, t("Pular permissões"))}</div></label>` : ""}
      <label>${t("O que você quer fazer? (opcional)")}<textarea class="field prompt-field" id="agent-prompt" placeholder="${t("Descreva a tarefa, ou deixe em branco para só abrir o agente…")}"></textarea></label>
      <button class="button primary large wide" type="submit" ${starting || !connected() ? "disabled" : ""}>${icon("plus", "icon-sm")} ${starting ? (state.starting.isolate ? t("Criando a worktree…") : t("Iniciando…")) : t("Iniciar agente")}</button>
      ${selected ? renderPastButton(selected) : ""}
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
  const groups = splitHidden(groupByProject(state.workspaces, state.statuses, state.activity), state.hiddenOpen);
  const hiddenListed = new Set(groups.listed.map((project) => project.id));
  if (activeWs?.hidden) hiddenListed.add(String(activeWs.id));
  const wideWorkspace = (ws) => {
    const wsId = String(ws.id);
    const isCurWs = activeWs && String(activeWs.id) === wsId;
    const sessions = (ws.sessions ?? []).map((s) => {
      const st = statusInfo(state.statuses.get(s.id) ?? statusOf(s));
      const cur = s.id === state.activeSession;
      return `<div class="ds-sess-row${cur ? " active" : ""}">
        <button style="flex:1;min-width:0;display:flex;align-items:center;gap:7px;text-align:left" data-session="${escapeHtml(s.id)}" aria-label="${escapeHtml(`${s.title} · ${st.label}`)}">
          ${agentMark(s.title) || renderLeadDot(st.tone === "muted" ? "" : st.tone, (state.statuses.get(s.id) ?? statusOf(s)) === "running")}
          <span class="ds-sess-label">${escapeHtml(s.title)}</span>
        </button>
        ${canClose ? `<button class="ds-tab-close" data-close-session="${escapeHtml(s.id)}" aria-label="${t("Fechar {0}", escapeHtml(s.title))}">${icon("x", "icon-xs")}</button>` : ""}
      </div>`;
    }).join("");
    return `<div class="ds-ws-block">
      <div class="ds-ws-row${isCurWs ? " active" : ""}">
        <button class="ds-ws-name" data-wide-ws="${escapeHtml(wsId)}">${escapeHtml(ws.name)}</button>
        <button class="ds-ws-act" data-start-terminal="${escapeHtml(wsId)}" title="${t("Novo terminal (Alt+T)")}" aria-label="${t("Novo terminal em {0}", escapeHtml(ws.name))}">${icon("plus", "icon-xs")}</button>
        <button class="ds-ws-act" data-start-agent="${escapeHtml(wsId)}" title="${t("Novo agente")}" aria-label="${t("Novo agente em {0}", escapeHtml(ws.name))}">${icon("bot", "icon-xs")}</button>
        ${hasConversations() ? `<button class="ds-ws-act" data-past="${escapeHtml(wsId)}" title="${t("Conversas antigas")}" aria-label="${t("Conversas antigas de {0}", escapeHtml(ws.name))}">${icon("history", "icon-xs")}</button>` : ""}
      </div>
      ${sessions}
    </div>`;
  };
  const sidebarWorkspaces = state.workspaces.length
    ? state.workspaces.filter((ws) => !ws.hidden).map(wideWorkspace).join("")
      + (groups.hidden.length ? `<button class="ds-ws-row ds-hidden" data-action="hidden-toggle" aria-expanded="${state.hiddenOpen}"><span class="ds-ws-name">${t("Ocultos ({0})", groups.hidden.length)}</span><span class="hidden-chevron${state.hiddenOpen ? " open" : ""}">${icon("chev-down", "icon-xs")}</span></button>` : "")
      + state.workspaces.filter((ws) => hiddenListed.has(String(ws.id))).map(wideWorkspace).join("")
    : `<p class="empty-note">${t("Nenhum projeto aberto.")}</p>`;

  const tabs = wsSessions.map((s) => {
    const cur = s.id === state.activeSession && state.widePanel === "terminal";
    const st = statusInfo(state.statuses.get(s.id) ?? statusOf(s));
    return `<div class="ds-tab${cur ? " active" : ""}">
      <button style="display:inline-flex;align-items:center;gap:7px;min-width:0;flex:1" data-session="${escapeHtml(s.id)}" aria-label="${escapeHtml(`${s.title} · ${st.label}`)}">
        ${agentMark(s.title) || `<span class="dot ${st.tone === "muted" ? "" : st.tone}"></span>`}
        <span class="ds-tab-title">${escapeHtml(s.title)}</span>
      </button>
      ${canClose ? `<button class="ds-tab-close" data-close-session="${escapeHtml(s.id)}" aria-label="${t("Fechar {0}", escapeHtml(s.title))}">${icon("x", "icon-xs")}</button>` : ""}
    </div>`;
  }).join("");

  const panelBtn = (id, label) => `<button class="seg-option${state.widePanel === id ? " active" : ""}" data-wide-panel="${id}" aria-pressed="${state.widePanel === id}">${label}</button>`;
  let mainBody;
  if (state.widePanel === "flow" && hasFlow()) {
    mainBody = `<div class="ds-panel-scroll flow-wide-scroll">${renderFlowView(state.flow, {
      escapeHtml,
      icon,
      agentMark,
      workspaces: state.workspaces,
      approvals: state.approvals,
      hasMetrics: hasSessionMetrics(),
      onServer: isServer,
      wide: true,
      ...flowControlView(),
    })}</div>`;
  } else if (state.widePanel === "files" && activeWs) {
    mainBody = `<div class="ds-panel-scroll">${renderProjectFiles(activeWs.name)}</div>`;
  } else if (state.widePanel === "git" && activeWs) {
    mainBody = `<div class="ds-panel-scroll">${renderProjectGit()}</div>`;
  } else if (state.widePanel === "graph" && activeWs) {
    mainBody = `<div class="ds-panel-scroll">${renderProjectGraph()}</div>`;
  } else if (state.widePanel === "queue" && activeWs && hasQueue()) {
    mainBody = `<div class="ds-panel-scroll">${renderProjectQueue(String(activeWs.id))}</div>`;
  } else if (state.widePanel === "library" && activeWs && hasLibrary()) {
    mainBody = `<div class="ds-panel-scroll">${renderLibrary(state.library, libraryTools())}</div>`;
  } else if (state.widePanel === "notes" && activeWs) {
    mainBody = `<div class="ds-panel-scroll">${renderProjectNotes()}</div>`;
  } else if (state.activeSession) {
    const curSession = activeSession();
    const curStatus = statusInfo(state.statuses.get(state.activeSession) ?? statusOf(curSession));
    const curDims = xtermCtrl.term ? `${xtermCtrl.term.cols}×${xtermCtrl.term.rows}` : "";
    mainBody = `<div class="ds-xterm-wrap" id="xterm-host" aria-label="${t("Terminal interativo")}"></div>
      <div class="attach-strip" id="attach-strip" hidden></div>
      <footer class="ds-term-bar" aria-label="${t("Barra de status do terminal")}">
        <div class="ds-term-bar-group">
          <span class="ds-term-bar-status"><span class="dot ${curStatus.tone === "muted" ? "" : curStatus.tone}"></span>${escapeHtml(curStatus.label)}</span>
          <span class="ds-term-bar-dims" id="ds-term-dims">${escapeHtml(curDims)}</span>
        </div>
        <div class="ds-term-bar-group">
          <button class="ds-term-btn mono" data-font-delta="-1" aria-label="${t("Diminuir fonte")}">A-</button>
          <span class="mono" style="min-width:30px;text-align:center">${state.termFontSize}px</span>
          <button class="ds-term-btn mono" data-font-delta="1" aria-label="${t("Aumentar fonte")}">A+</button>
          <button class="ds-term-btn" data-open-sheet="snippets">${t("Snippets")}</button>
          <button class="ds-term-btn" data-action="clear-xterm">${t("Limpar")}</button>
          ${readOnly() ? "" : `<button class="ds-term-btn danger mono" data-action="send-interrupt" title="${t("Interromper processo (Ctrl+C)")}" aria-label="${t("Interromper processo (Ctrl+C)")}">^C</button>`}
        </div>
      </footer>`;
  } else {
    mainBody = `<div class="ds-empty">
      <p>${activeWs ? t("Selecione um terminal ou abra um novo em {0}.", escapeHtml(activeWs.name)) : t("Conecte um servidor ou desktop Orbit.")}</p>
      ${activeWs ? `<div style="display:flex;gap:8px"><button class="button primary" data-start-terminal="${escapeHtml(String(activeWs.id))}">${icon("terminal", "icon-sm")} ${t("Novo terminal")}</button><button class="button subtle" data-start-agent="${escapeHtml(String(activeWs.id))}">${icon("bot", "icon-sm")} ${t("Novo agente")}</button></div>` : ""}
      <p class="push-hint">${t("Atalhos: Alt+T nova aba · Alt+W fechar · Alt+[ / Alt+] trocar · Alt+K paleta")}</p>
    </div>`;
  }

  return `<div class="desktop-shell" data-layout="wide">
    <aside class="ds-sidebar" aria-label="${t("Projetos e sessões")}">
      <div class="ds-head">
        <h1>Orbit ${isServer ? '<span class="ds-badge">Server</span>' : ""}</h1>
        ${renderHostPill()}
      </div>
      <div class="ds-scroll">
        <div>
          <div class="ds-group-head">
            <span>${t("Projetos")}</span>
            ${canCreateWs ? `<button class="ds-ws-act" data-open-sheet="create-workspace" title="${t("Novo projeto")}" aria-label="${t("Novo projeto")}">${icon("plus", "icon-xs")}</button>` : ""}
          </div>
          ${sidebarWorkspaces}
        </div>
      </div>
      <div class="ds-foot">
        <button data-screen="new-agent" title="${t("Agentes")}">${icon("bot", "icon-xs")} ${t("Agentes")}</button>
        ${hasActivity() ? `<button data-screen="activity" title="${t("Atividade")}">${icon("activity", "icon-xs")} ${t("Atividade")}</button>` : ""}
        ${desktopOnlyAreas(state.hostCapabilities) ? `<button data-screen="usage" title="${t("Uso e cotas")}">${icon("chart", "icon-xs")} ${t("Uso")}</button>` : ""}
        <button data-screen="settings" title="${t("Ajustes")}">${icon("sliders", "icon-xs")} ${t("Ajustes")}</button>
      </div>
    </aside>
    <section class="ds-main">
      <header class="ds-topbar">
        <div class="ds-tabs" role="tablist">
          ${tabs}
          ${activeWs ? `<button class="ds-ws-act" data-start-terminal="${escapeHtml(String(activeWs.id))}" title="${t("Novo terminal (Alt+T)")}" aria-label="${t("Novo terminal")}">${icon("plus", "icon-xs")}</button>` : ""}
        </div>
        ${activeWs || hasFlow() ? `<div class="seg" role="group" aria-label="${t("Painel")}">${hasFlow() ? panelBtn("flow", "Flow") : ""}${activeWs ? `${panelBtn("terminal", "Terminal")}${hasQueue() ? panelBtn("queue", t("Fila")) : ""}${panelBtn("files", t("Arquivos"))}${panelBtn("git", "Git")}${hasLibrary() ? panelBtn("library", "Skills") : ""}${desktopOnlyAreas(state.hostCapabilities) ? panelBtn("graph", t("Grafo")) : ""}${panelBtn("notes", t("Notas"))}` : ""}</div>` : ""}
        ${canUpload() && state.activeSession && state.widePanel === "terminal" ? `<button class="ds-ws-act" data-action="attach" title="${t("Anexar foto ou arquivo")}" aria-label="${t("Anexar foto ou arquivo")}">${icon("clip", "icon-xs")}</button>` : ""}
        <button class="ds-ws-act" data-open-sheet="palette" title="${t("Paleta (Alt+K)")}" aria-label="${t("Paleta rápida")}">${icon("zap", "icon-xs")}</button>
        <button class="ds-ws-act" data-action="refresh" title="${t("Atualizar")}" aria-label="${t("Atualizar")}">${icon("refresh", "icon-xs")}</button>
      </header>
    ${renderOffline()}
      ${state.error ? `<p class="notice" style="margin:10px 14px 0" role="alert">${escapeHtml(state.error)}</p>` : ""}
      <div class="ds-body">${mainBody}</div>
    </section>
  </div>`;
}

function renderLockScreen() {
  const mode = state.lockConfig?.mode ?? "password";
  return `<section class="lock-screen" id="lock-screen">
    ${renderBrand()}
    <h1>${t("Orbit bloqueado")}</h1>
    <p>${t("Confirme sua identidade local antes de abrir o servidor.")}</p>
    ${state.lockError ? `<p class="notice" role="alert">${escapeHtml(state.lockError)}</p>` : ""}
    ${mode === "webauthn"
      ? `<button class="button primary large wide" id="lock-webauthn-btn">${icon("lock", "icon-sm")} ${t("Desbloquear com Passkey")}</button>`
      : `<form class="lock-form" id="lock-unlock-form">
          <input id="lock-pass-input" class="field" type="password" autocomplete="current-password" placeholder="${t("Senha local")}" required>
          <button type="submit" class="button primary large wide">${t("Desbloquear")}</button>
        </form>`}
  </section>`;
}

function renderNav(active) {
  const hasAttention = state.approvals.size > 0 || flattenSessions(state.workspaces, state.statuses, state.activity).some((r) => r.info.attention);
  const flowAttention = (flowVisible() && state.flow.watching && state.flow.view.attention.length > 0) || hasAttention;
  const hasUpdate = versionSummary().some((row) => row.status === "update");
  const item = (screen, name, label, dot = false, dotLabel = "") => `<button class="tab-item ${active === screen ? "active" : ""}" data-screen="${screen}" ${active === screen ? 'aria-current="page"' : ""} ${dot ? `aria-label="${dotLabel || t("{0}: precisa de você", label)}"` : ""}>${icon(name)}<span>${label}</span>${dot ? '<span class="tab-badge-dot" aria-hidden="true"></span>' : ""}</button>`;
  return `<nav class="tab-bar" aria-label="${t("Navegação principal")}"><div>
    ${hasFlow() ? item("flow", "flow", "Flow", flowAttention) : ""}${item("home", "home", t("Início"), hasFlow() ? false : hasAttention)}${readOnly() ? "" : item("new-agent", "bot", t("Agentes"))}${hasActivity() ? item("activity", "activity", t("Atividade")) : ""}${readOnly() || !desktopOnlyAreas(state.hostCapabilities) ? "" : item("usage", "chart", t("Uso"))}${item("settings", "sliders", t("Ajustes"), hasUpdate, t("{0}: atualização disponível", t("Ajustes")))}
  </div></nav>`;
}

function renderSheet() {
  if (state.menuOpen) {
    const chatting = shownView() === "chat";
    const modeOpt = (mode, label) => `<button class="seg-option${state.termView === mode ? " active" : ""}" data-term-view="${mode}" aria-pressed="${state.termView === mode}">${label}</button>`;
    return `<div class="approval-overlay" data-action="menu-close"><div class="approval-sheet" role="menu">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${chatting ? t("Opções da conversa") : t("Opções do terminal")}</h3></div>
      <div class="sheet-stack">
        ${chatting ? "" : `<div class="seg full" role="group" aria-label="${t("Modo de exibição")}">${modeOpt("screen", "Terminal")}${modeOpt("blocks", t("Blocos"))}</div>`}
        <div class="list-group">
          ${chatting ? "" : `<div class="sheet-row">
            <div><strong>${t("Tamanho da fonte")}</strong><small class="mono">${state.termFontSize} px</small></div>
            <div style="display:flex;gap:6px">
              <button class="button compact subtle" data-font-delta="-1" aria-label="${t("Diminuir fonte")}">A-</button>
              <button class="button compact subtle" data-font-delta="1" aria-label="${t("Aumentar fonte")}">A+</button>
            </div>
          </div>
          <button class="sheet-row" role="menuitem" data-action="copy-output"><strong>${t("Copiar saída visível")}</strong>${icon("copy", "icon-sm")}</button>
          <button class="sheet-row" role="menuitem" data-action="clear"><strong>${t("Limpar tela")}</strong>${icon("refresh", "icon-sm")}</button>`}
          <button class="sheet-row" role="menuitem" data-screen="home"><strong>${t("Voltar ao início")}</strong>${icon("home", "icon-sm")}</button>
        </div>
        ${readOnly() ? "" : `<button class="button danger-soft wide" role="menuitem" data-action="send-interrupt">${t("Interromper processo (Ctrl+C)")}</button>`}
        ${!readOnly() && hasCapability(state.hostCapabilities, "close_session") && state.activeSession ? `<button class="button danger-soft wide" role="menuitem" data-close-session="${escapeHtml(state.activeSession)}">${onServer() ? t("Fechar terminal no servidor") : t("Fechar terminal no computador")}</button>` : ""}
      </div>
    </div></div>`;
  }
  if (!state.sheet) return "";
  if (state.sheet === "flow-start") {
    if (!hasFlowControl()) return "";
    return state.flowControl.renderStartSheet({
      escapeHtml,
      icon,
      workspaces: state.workspaces,
      busy: state.flow.view.runs.some((run) => ["planning", "review", "running"].includes(run.status)),
      online: connected(),
    });
  }
  if (state.sheet === "flow-node") {
    const open = state.flowControl.node;
    if (!hasFlowControl() || !open) return "";
    const run = state.flow.view.runs.find((item) => item.id === open.runId);
    return state.flowControl.renderNodeSheet({
      escapeHtml,
      icon,
      run,
      // The host only moves the run it has open, which is the first of the view.
      isCurrent: state.flow.view.runs[0]?.id === open.runId,
      online: connected(),
    });
  }
  if (state.sheet === "hosts") {
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Trocar computador")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Computadores")}</h3><button class="text-button accent" data-action="pair" style="min-height:36px">${t("Parear novo")}</button></div>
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
  if (state.sheet === "conversations") {
    return `<div class="approval-overlay" id="conversations" data-action="sheet-close"><div class="approval-sheet conv-sheet" role="dialog" aria-label="${t("Conversas antigas")}">${renderConversations(state.conversations, conversationTools())}</div></div>`;
  }
  if (state.sheet === "quick-new") {
    const projects = groupByProject(state.workspaces, state.statuses, state.activity);
    const target = projects.find((p) => p.id === state.projectId) ?? projects.find((p) => !p.hidden) ?? projects[0];
    const others = projects.filter((p) => !p.hidden);
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Abrir novo")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Novo em {0}", escapeHtml(target?.name ?? t("projeto")))}</h3></div>
      ${target ? renderStartActions(target.id) : `<p class="empty-note">${t("Nenhum projeto aberto.")}</p>`}
      ${others.some((p) => p.id !== target?.id) ? `<p class="label" style="margin:0 4px 8px">${t("Ou escolha outro projeto")}</p><div class="list-group">${others.map((p) => `<button class="sheet-row" data-project="${escapeHtml(p.id)}"><strong>${escapeHtml(p.name)}</strong><small>${escapeHtml(projectSummary(p))}</small></button>`).join("")}</div>` : ""}
    </div></div>`;
  }
  if (state.sheet === "tabs") {
    const owner = sessionProject(state.workspaces, state.activeSession);
    if (!owner) return "";
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Abas do projeto")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${escapeHtml(owner.name)}</h3>${readOnly() ? "" : `<button class="text-button accent" data-start-terminal="${escapeHtml(owner.id)}" style="min-height:36px">${t("+ Nova aba")}</button>`}</div>
      <div class="list-group">
        ${owner.sessions.map((s) => {
          const st = statusInfo(state.statuses.get(s.id) ?? statusOf(s));
          const cur = s.id === state.activeSession;
          return `<button class="sheet-row" data-session="${escapeHtml(s.id)}">
            <span style="display:flex;align-items:center;gap:12px;min-width:0;flex:1">
              ${renderLeadDot(st.tone === "muted" ? "" : st.tone, (state.statuses.get(s.id) ?? statusOf(s)) === "running")}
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
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Snippets rápidos")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Snippets rápidos")}</h3></div>
      <div class="sheet-stack">
        <div class="list-group">
          ${state.snippets.length ? state.snippets.map((item, idx) => `<div class="sheet-row">
            <button style="flex:1;min-width:0;text-align:left;padding:0" ${inTerminal ? `data-run-snippet="${idx}"` : ""}>
              <strong>${escapeHtml(item.label)}</strong>
              <small class="mono">${escapeHtml(item.command)}</small>
            </button>
            ${inTerminal ? `<button class="text-button accent" style="min-height:36px;padding:0 8px" data-run-snippet="${idx}">${t("Enviar")}</button>` : ""}
            <button class="icon-button" style="width:36px;height:36px" data-del-snippet="${idx}" aria-label="${t("Remover snippet {0}", escapeHtml(item.label))}">${icon("trash", "icon-xs")}</button>
          </div>`).join("") : `<p class="empty-note">${t("Nenhum snippet salvo ainda.")}</p>`}
        </div>
        <form class="sheet-stack" id="snippet-form">
          <input class="field" id="snippet-label" maxlength="40" placeholder="${t("Nome curto (ex.: Testes)")}">
          <input class="field mono" id="snippet-cmd" maxlength="500" placeholder="${t("Comando (ex.: cargo test)")}" required>
          <button class="button primary wide" type="submit">${icon("plus", "icon-sm")} ${t("Adicionar snippet")}</button>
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
      ? `<div class="list-group"><p class="empty-note">${t("Carregando branches e stashes…")}</p></div>`
      : !refs
        ? `<div class="list-group"><p class="empty-note">${t("Nenhuma referência carregada.")}</p></div>`
        : `<div class="sheet-stack">
          ${refs.locals?.length ? `<div><p class="label" style="margin:0 4px 6px">${t("Branches locais ({0})", refs.locals.length)}</p><div class="list-group">${refs.locals.map((b) => renderBranch(b, false)).join("")}</div></div>` : ""}
          ${refs.remotes?.length ? `<div><p class="label" style="margin:0 4px 6px">${t("Remotas ({0})", refs.remotes.length)}</p><div class="list-group">${refs.remotes.slice(0, 25).map((b) => renderBranch(b, true)).join("")}</div></div>` : ""}
          ${refs.stashes?.length ? `<div><p class="label" style="margin:0 4px 6px">Stashes (${refs.stashes.length})</p><div class="list-group">${refs.stashes.map((s) => `<div class="sheet-row"><span style="min-width:0;flex:1"><strong class="mono">${escapeHtml(s.selector)}</strong><small>${escapeHtml(s.title)}</small></span></div>`).join("")}</div></div>` : ""}
          ${refs.tags?.length ? `<div><p class="label" style="margin:0 4px 6px">Tags (${refs.tags.length})</p><div class="list-group">${refs.tags.slice(0, 20).map((t) => `<div class="sheet-row"><strong class="mono">${escapeHtml(t)}</strong></div>`).join("")}</div></div>` : ""}
        </div>`;
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Branches e refs")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Branches e refs")}</h3></div>
      ${body}
    </div></div>`;
  }
  if (state.sheet === "create-workspace") {
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Novo projeto no servidor")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Novo projeto no servidor")}</h3></div>
      <form class="sheet-stack" id="create-ws-form">
        <input class="field" id="create-ws-name" maxlength="80" placeholder="${t("Nome do projeto (ex.: api)")}" required>
        <input class="field mono" id="create-ws-path" placeholder="${t("Caminho dentro de allowed_roots (ex.: /home/orbit/projects/api)")}" required>
        <div class="decision-actions">
          <button type="button" class="button subtle" data-action="sheet-close">${t("Cancelar")}</button>
          <button type="submit" class="button primary">${t("Criar")}</button>
        </div>
      </form>
    </div></div>`;
  }
  if (state.sheet === "access-log") {
    const body = state.accessLogLoading && !state.accessLog.length
      ? `<p class="empty-note">${t("Carregando log de acessos…")}</p>`
      : state.accessLog.length
        ? `<pre class="note-pre" style="max-height:55dvh;margin:0">${escapeHtml(state.accessLog.join("\n"))}</pre>`
        : `<p class="empty-note">${t("Nenhum registro ainda.")}</p>`;
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Log de acessos")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Log de acessos")}</h3><button class="text-button accent" data-action="open-access-log" style="min-height:32px">${t("Atualizar")}</button></div>
      ${body}
    </div></div>`;
  }
  if (state.sheet === "palette") {
    const rows = flattenSessions(state.workspaces, state.statuses, state.activity);
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Paleta rápida")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Ir para sessão")}</h3></div>
      <div class="list-group">
        ${rows.length ? rows.map((r) => `<button class="sheet-row" data-session="${escapeHtml(r.id)}"><strong class="mono">${escapeHtml(r.title)}</strong><small>${escapeHtml(r.folder || r.info.label)}</small></button>`).join("") : `<p class="empty-note">${t("Nenhuma sessão aberta.")}</p>`}
      </div>
    </div></div>`;
  }
  if (state.sheet === "lock-setup") {
    const hasPasskey = typeof window !== "undefined" && Boolean(window.PublicKeyCredential && navigator.credentials?.create);
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Configurar trava local")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Trava local do navegador")}</h3></div>
      <div class="sheet-stack">
        ${hasPasskey ? `<button class="button subtle wide" data-action="lock-register-webauthn">${icon("lock", "icon-sm")} ${t("Usar Passkey / Biometria")}</button>` : ""}
        <form class="sheet-stack" id="lock-setup-form">
          <input class="field" id="lock-setup-pass" type="password" minlength="4" placeholder="${t("Definir senha local (mín. 4 caracteres)")}" required>
          <button type="submit" class="button primary wide">${t("Ativar trava com senha")}</button>
        </form>
      </div>
    </div></div>`;
  }
  if (state.sheet === "review-comment" && state.review.draft) {
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Comentar a linha")}">${renderCommentSheet(state.review, { escapeHtml })}</div></div>`;
  }
  if (state.sheet === "review-send" && state.review.of(state.projectId).length) {
    const mine = state.queue.of(state.projectId);
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Enviar ao agente")}">${renderSendSheet({
      message: reviewMessage(),
      agents: mine.agents,
      target: state.queue.targetOf(state.projectId),
      reason: queueReason({ ...mine, waiting: [true] }, state.queue.pause, onServer()),
    }, { escapeHtml })}</div></div>`;
  }
  const fixing = state.sheet === "work-fix" && state.worktrees.find(state.worktrees.fixing);
  if (fixing) {
    const mine = state.queue.of(fixing.agent.workspace_id);
    const agents = mine.agents.filter((agent) => agent.session_id === fixing.agent.session_id);
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Enviar ao agente")}">${renderSendSheet({
      message: fixRequest(fixing.pr),
      to: fixing.agent.title,
      reason: agents.length ? queueReason({ agents, waiting: [true] }, state.queue.pause) : "",
    }, { escapeHtml })}</div></div>`;
  }
  if (state.sheet === "library-delete" && state.library.deleting) {
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Confirmar antes de apagar")}">${renderDeleteSheet(state.library, libraryTools())}</div></div>`;
  }
  if (state.sheet === "long-prompt") {
    return `<div class="approval-overlay" data-action="sheet-close"><div class="approval-sheet" role="dialog" aria-label="${t("Mensagem longa")}">
      <div class="sheet-grabber"></div>
      <div class="sheet-head"><h3>${t("Mensagem longa")}</h3></div>
      <form class="sheet-stack" id="long-prompt-form">
        <textarea class="field prompt-field" id="long-prompt-text" placeholder="${t("Escreva ou cole instruções detalhadas para o terminal ou agente…")}">${escapeHtml(state.longPromptDraft)}</textarea>
        <div class="decision-actions">
          <button type="button" class="button subtle" data-action="sheet-close">${t("Cancelar")}</button>
          <button type="submit" class="button primary">${t("Enviar")}</button>
        </div>
      </form>
    </div></div>`;
  }
  return "";
}

function renderApprovals(asks) {
  return `<div class="approval-sheet"><div class="sheet-grabber"></div>
    <div class="sheet-head"><p class="label">${t("Precisa de você")}</p><button class="text-button" data-action="approvals-later">${t("Depois")}</button></div>
    ${asks.map((approval) => renderApproval(approval, state.approvalPicks.get(approval.id), { escapeHtml, icon })).join("")}</div>`;
}

// The keyboard is in the middle of a word (Android) or of a character (Japanese, accents):
// drawing the screen again would replace the field and scramble what is being typed.
const composing = { field: null, render: false };

function stopComposing() {
  composing.field = null;
  if (!composing.render) return;
  composing.render = false;
  render();
}

document.addEventListener("compositionstart", (event) => {
  if (!event.target.closest?.("#xterm-host")) composing.field = event.target;
});
document.addEventListener("compositionend", () => setTimeout(stopComposing));
document.addEventListener("pointerdown", (event) => {
  if (composing.field && event.target !== composing.field) composing.field = null;
}, true);

// Fields with no copy in `state`: a status update must not empty them half-way.
const PLAIN_FIELDS = ["#fc-workspace", "#fc-task", "#fc-agent", "#fc-cost", "#fc-tokens", "#fc-nodes", "#review-text", "#snippet-label", "#snippet-cmd", "#create-ws-name", "#create-ws-path", "#library-search", "#library-name", "#library-description", "#conversation-search"];

function render() {
  if (state.locked && state.lockConfig) {
    app.innerHTML = renderLockScreen();
    bindLockEvents();
    return;
  }
  if (pickingOutput() || picking.timer) {
    picking.render = true;
    return;
  }
  if (composing.field?.isConnected) {
    composing.render = true;
    return;
  }
  followChat();
  const useWide = wideShell();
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
  } else if (state.screen === "activity") {
    content = renderActivity();
  } else if (state.screen === "settings") {
    content = renderSettings();
  } else if (state.screen === "graph") {
    content = renderGraph();
  } else if (state.screen === "flow" && hasFlow()) {
    content = renderFlow();
  } else if (state.screen === "project") {
    content = renderProject();
  } else {
    content = renderHome();
  }
  const sheetOverlay = state.screen !== "pairing" ? renderSheet() : "";
  // Já estava aberta: sem repetir a animação nem perder a rolagem a cada novidade.
  const openAsks = $("#approvals .approval-sheet");
  const asksScroll = openAsks?.scrollTop ?? 0;
  let approvalOverlay = "";
  const here = new Set(chatAsks());
  const asks = Array.from(state.approvals.values()).filter((ask) => !here.has(ask));
  if (state.screen !== "pairing" && asks.length) {
    approvalOverlay = state.approvalsLater
      ? `<button class="approval-pill" data-action="approvals-open">${escapeHtml(waitingLabel(asks.length))}</button>`
      : `<div id="approvals" class="approval-overlay${openAsks ? " still" : ""}" role="dialog" aria-modal="true" aria-label="${t("Pedidos dos agentes")}">${renderApprovals(asks)}</div>`;
  }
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
      scroll: el.scrollTop,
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
  const libraryDraft = captureInput("#library-text");
  const noteNewTitleDraft = captureInput("#note-new-title");
  const noteNewBodyDraft = captureInput("#note-new-body");
  const queueDraft = captureInput("#queue-text");
  const queueOf = $("#queue-form")?.dataset.workspace;
  const plainDrafts = PLAIN_FIELDS.map((selector) => [selector, captureInput(selector)]);
  if (longDraft) state.longPromptDraft = longDraft.value;
  if (gitCommitDraft) state.gitCommitDraft = gitCommitDraft.value;
  if (orchDraft) state.orchTaskDraft = orchDraft.value;
  if (noteEditDraft) state.noteEditDraft = noteEditDraft.value;
  if (libraryDraft && state.library.draft) state.library.draft.text = libraryDraft.value;
  if (noteNewTitleDraft) state.noteNewTitle = noteNewTitleDraft.value;
  if (noteNewBodyDraft) state.noteNewBody = noteNewBodyDraft.value;

  const diffScroll = { left: $("#diff-scroll")?.scrollLeft, top: $(".ds-panel-scroll")?.scrollTop, path: state.gitDiff?.path };
  const flowWideScroll = $(".flow-wide-scroll")?.scrollTop;
  const flowOutEl = $(".flow-out");
  const flowOutScroll = flowOutEl ? { top: flowOutEl.scrollTop, node: flowOutEl.dataset.flowOutNode } : null;
  const pastOpen = Boolean($("#conversations"));
  const flowSheet = $("#flow-sheet .fc-sheet");
  // Which patch, step or form is on screen, to keep its scroll only for the same one.
  const flowSheetKey = flowSheet ? $("#flow-sheet").dataset.key : "";
  const flowSheetScroll = flowSheet && {
    sheet: flowSheet.scrollTop,
    diffTop: $("#flow-sheet .fc-diff")?.scrollTop ?? 0,
    diffLeft: $("#flow-sheet .fc-diff")?.scrollLeft ?? 0,
    out: $("#flow-sheet pre.fc-out")?.scrollTop ?? 0,
  };
  const prevHeatWrap = $("#activity-heatwrap");
  const prevHeatScroll = prevHeatWrap ? prevHeatWrap.scrollLeft : null;
  if ($("#conversation-list")) state.conversations.scroll = $("#conversation-list").scrollTop;
  app.innerHTML = content + sheetOverlay + approvalOverlay;
  const nextHeatWrap = $("#activity-heatwrap");
  if (nextHeatWrap) {
    nextHeatWrap.scrollLeft = prevHeatScroll === null ? nextHeatWrap.scrollWidth : prevHeatScroll;
  }
  if (pastOpen) $("#conversations")?.classList.add("still");
  const nextFlowSheet = $("#flow-sheet");
  if (nextFlowSheet) {
    const open = state.flowControl.node;
    nextFlowSheet.dataset.key = state.sheet === "flow-node" ? `${open.runId}/${open.nodeId}/${open.tab}` : "start";
    if (flowSheet) {
      nextFlowSheet.classList.add("still");
      if (nextFlowSheet.dataset.key === flowSheetKey) {
        nextFlowSheet.querySelector(".fc-sheet").scrollTop = flowSheetScroll.sheet;
        nextFlowSheet.querySelector(".fc-diff")?.scrollTo(flowSheetScroll.diffLeft, flowSheetScroll.diffTop);
        const out = nextFlowSheet.querySelector("pre.fc-out");
        if (out) out.scrollTop = flowSheetScroll.out;
      }
    }
  }
  $("#conversation-list")?.scrollTo(0, state.conversations.scroll);
  if (asksScroll && !state.approvalsLater) $("#approvals .approval-sheet")?.scrollTo(0, asksScroll);
  bindEvents();
  renderAttachments();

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
    if (draft.scroll) el.scrollTop = draft.scroll;
  };
  const restored = $(".rename-form input");
  if (restored && renameDraft && restored.form.dataset.renameForm === renameDraft.id) {
    restored.value = renameDraft.value;
    if (renameDraft.focused) restored.focus();
  }
  restoreInput("#terminal-input", termDraft);
  growMessage();
  restoreInput("#agent-prompt", agentDraft);
  restoreInput("#long-prompt-text", longDraft);
  restoreInput("#git-commit-msg", gitCommitDraft);
  restoreInput("#orch-task-input", orchDraft);
  restoreInput("#note-search", noteSearchDraft);
  restoreInput("#note-edit-text", noteEditDraft);
  restoreInput("#library-text", libraryDraft);
  restoreInput("#note-new-title", noteNewTitleDraft);
  restoreInput("#note-new-body", noteNewBodyDraft);
  if ($("#queue-form")?.dataset.workspace === queueOf && queueDraft) {
    // The text itself comes from the queue's draft: it is emptied when it goes out.
    restoreInput("#queue-text", { ...queueDraft, value: $("#queue-text").value });
  }
  for (const [selector, draft] of plainDrafts) restoreInput(selector, draft);

  if ($("#diff-scroll") && diffScroll.path && diffScroll.left !== undefined) {
    $("#diff-scroll").scrollLeft = diffScroll.left;
    if ($(".ds-panel-scroll")) $(".ds-panel-scroll").scrollTop = diffScroll.top;
  }
  if ($(".flow-wide-scroll") && flowWideScroll !== undefined) {
    $(".flow-wide-scroll").scrollTop = flowWideScroll;
  }
  const nextFlowOut = $(".flow-out");
  if (nextFlowOut && flowOutScroll && nextFlowOut.dataset.flowOutNode === flowOutScroll.node) {
    nextFlowOut.scrollTop = flowOutScroll.top;
  }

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
  // Tabs that do not fit the screen: the open one stays in sight.
  for (const bar of app.querySelectorAll(".activity-bar")) {
    const tab = bar.querySelector(".active");
    if (tab) bar.scrollLeft = tab.offsetLeft - bar.offsetLeft - (bar.clientWidth - tab.offsetWidth) / 2;
  }
  askAgentOptions();
  syncOrchestratorPolling();
  syncFlowWatch();
  syncFlowCacheTimer();
  syncWorktreesPolling();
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
  if (!pairing.pairingSecret) throw new Error(t("A URL do QR precisa incluir o segredo ps."));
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
    state.scanHint = t("Este navegador não tem acesso à câmera. Tire uma foto do QR ou cole o link.");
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
    state.scanHint = t("Não foi possível usar a câmera. Cole o link de pareamento.");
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
      setError(t("Não encontrei um QR Code nessa foto. Tente de mais perto e com boa luz."));
    } else if (!(await handleQrText(text))) {
      setError(t("Esse QR não é de pareamento do Orbit."));
    }
  } catch (error) {
    setError(error.message || t("Não consegui ler essa foto."));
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
      if (!pairing.pairingSecret) throw new Error(t("A URL do QR precisa incluir o segredo ps."));
      await connectPairing(pairing);
    } catch (error) { setError(error.message); }
  });
  $("#pair-manual")?.addEventListener("click", async () => {
    try {
      const relayUrl = $("#relay-url").value.trim();
      const desktopPublic = $("#desktop-key").value.trim();
      const code = $("#pair-code").value.trim();
      if (!relayUrl || !desktopPublic || !code) throw new Error(t("Informe endereço do relay, código e chave pública."));
      const desktopKey = decodeBase64(desktopPublic);
      if (desktopKey.length !== 32) throw new Error(t("A chave pública precisa ter 32 bytes."));
      const pairingSecret = $("#pair-secret").value.trim();
      if (!pairingSecret) throw new Error(t("Informe também o segredo ps incluído no QR Code."));
      if (decodeBase64(pairingSecret).length !== 32) throw new Error(t("O segredo precisa ter 32 bytes."));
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
      setError(t("Os números não conferem. Esqueça este computador e pareie de novo pelo QR do Orbit."));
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
      state.sheetOpenedAt = Date.now();
      render();
      if (target === "long-prompt") $("#long-prompt-text")?.focus();
    });
  });
  app.querySelectorAll('[data-action="sheet-close"]').forEach((el) => {
    el.addEventListener("click", (event) => {
      const outside = el.classList.contains("approval-overlay");
      if (outside && event.target !== el) return;
      if (state.sheet === "review-comment") {
        // A tap outside keeps what was written; Cancel drops it.
        if (outside) state.review.save();
        else state.review.draft = null;
      }
      if (state.sheet === "library-delete" && !state.library.deleting?.busy) state.library.deleting = null;
      state.flowControl.closeNode();
      state.sheet = null;
      render();
    });
  });
  bindFlowControl();
  app.querySelectorAll('[data-action="clear"]').forEach((button) => {
    button.addEventListener("click", () => {
      state.term.clearHistory();
      state.menuOpen = false;
      state.scrolledAway = false;
      render();
      showToast(t("Tela limpa"));
    });
  });
  app.querySelectorAll('[data-action="clear-xterm"]').forEach((button) => {
    button.addEventListener("click", () => {
      xtermCtrl.term?.clear();
      if (connected() && state.activeSession && !readOnly()) {
        sendApp({ type: "input", session_id: state.activeSession, data: KEY_SEQUENCES["Ctrl L"] });
      }
      xtermCtrl.term?.focus();
    });
  });
  app.querySelectorAll('[data-action="copy-output"]').forEach((button) => {
    button.addEventListener("click", async () => {
      const text = state.term.text();
      state.menuOpen = false;
      render();
      try {
        await navigator.clipboard.writeText(text);
        showToast(t("Saída copiada"));
      } catch {
        setError(t("Não foi possível copiar para a área de transferência."));
      }
    });
  });
  app.querySelectorAll('[data-action="send-interrupt"]').forEach((button) => {
    button.addEventListener("click", () => {
      state.menuOpen = false;
      sendApp({ type: "input", session_id: state.activeSession, data: KEY_SEQUENCES["Ctrl C"] });
      render();
      showToast(t("Ctrl+C enviado"));
    });
  });
  app.querySelectorAll("[data-term-view]").forEach((button) => {
    button.addEventListener("click", () => {
      saveTermView(button.dataset.termView);
      state.phoneFit = null;
      render();
      schedulePhoneFit();
    });
  });
  app.querySelectorAll("[data-font-delta]").forEach((button) => {
    button.addEventListener("click", () => {
      saveTermFontSize(state.termFontSize + Number(button.dataset.fontDelta));
      state.phoneFit = null;
      render();
      schedulePhoneFit();
    });
  });
  app.querySelectorAll("[data-language-set]").forEach((button) => {
    button.addEventListener("click", () => {
      const mode = languageMode(button.dataset.languageSet);
      if (mode === savedLanguageMode()) return;
      saveLanguageMode(mode);
      window.location.reload();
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
  $('[data-action="pick-stop"]')?.addEventListener("click", stopPicking);
  $('[data-action="pick-copy"]')?.addEventListener("click", async () => {
    const { text } = picking;
    stopPicking();
    try {
      await navigator.clipboard.writeText(text);
      showToast(t("Texto copiado"));
    } catch {
      setError(t("Não foi possível copiar para a área de transferência."));
    }
  });
  $("#terminal-output")?.addEventListener("click", (event) => {
    const more = event.target.closest("[data-chat-more]");
    if (!more) return;
    state.chat.toggle(more.dataset.chatMore);
    const top = event.currentTarget.scrollTop;
    event.currentTarget.innerHTML = renderTerminalBody();
    event.currentTarget.scrollTop = top;
    updateJumpButton(event.currentTarget);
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
      showToast(t("Enviado: {0}", item.label));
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
    clearField("#snippet-label");
    clearField("#snippet-cmd");
    render();
    showToast(t("Snippet salvo"));
  });
  $("#long-prompt-text")?.addEventListener("input", (event) => {
    state.longPromptDraft = event.target.value;
  });
  $("#long-prompt-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const text = ($("#long-prompt-text")?.value ?? "").trim();
    if (!text) return;
    state.longPromptDraft = "";
    clearField("#long-prompt-text");
    state.sheet = null;
    if (uploads.of(state.activeSession).length) {
      const sent = submitWithFiles(text, { held: true });
      if (!sent && !submitPending) state.longPromptDraft = text;
      render();
      if (sent) showToast(t("Mensagem enviada"));
      return;
    }
    sendTerminalText(text);
    render();
    showToast(t("Mensagem enviada"));
  });
  app.querySelectorAll('[data-action="check-versions"]').forEach((button) => {
    button.addEventListener("click", () => {
      if (!state.releaseChecking) fetchVersionInfo({ refresh: true });
      if (connected() && hasRemoteUpdate() && !state.selfUpdate?.isBusy()) {
        state.selfUpdate.check({ openConfirm: false });
      }
    });
  });
  app.querySelectorAll('[data-action="self-update-ask"]').forEach((button) => {
    button.addEventListener("click", () => {
      if (connected() && hasRemoteUpdate()) state.selfUpdate?.check({ openConfirm: true });
    });
  });
  app.querySelectorAll('[data-action="self-update-cancel"]').forEach((button) => {
    button.addEventListener("click", () => state.selfUpdate?.cancelConfirm());
  });
  app.querySelectorAll('[data-action="self-update-interrupt"]').forEach((input) => {
    input.addEventListener("change", (event) => {
      state.selfUpdate?.setInterruptChecked(Boolean(event.target.checked));
    });
  });
  app.querySelectorAll('[data-action="self-update-start"]').forEach((button) => {
    button.addEventListener("click", () => {
      if (connected() && hasRemoteUpdate()) state.selfUpdate?.start();
    });
  });
  app.querySelectorAll('[data-action="self-update-copy"]').forEach((button) => {
    button.addEventListener("click", () => {
      const cmd = state.selfUpdate?.phase?.command;
      if (!cmd) return;
      // Report "Copied" only when the clipboard really took the command.
      navigator.clipboard?.writeText(cmd).then(() => state.selfUpdate?.markCopied()).catch(() => {});
    });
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
      selectProject(button.dataset.project);
      setScreen("project");
      window.scrollTo(0, 0);
    });
  });
  bindQueue();
  bindReview();
  bindWorktrees();
  bindConversations();
  bindLibrary();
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
      loadProjectTab(tab);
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
    // With `flow_control` every launch from a device waits for plan approval (`flow_start`).
    // `send_orchestrator_task` follows the computer's setting, so it is only for older hosts.
    if (hasFlowControl()) {
      state.orchTaskDraft = "";
      $("#orch-task-input").value = "";
      openFlowStart({ workspaceId: state.projectId, task: message });
      return;
    }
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
    // Only the list: the field stays as the keyboard left it.
    $("#note-results").innerHTML = renderNoteList();
    bindNoteList();
  });
  bindNoteList();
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
      if (!state.noteOpen || state.noteOpen.truncated) return;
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
      ...(state.noteOpen.revision ? { revision: state.noteOpen.revision } : {}),
    });
    render();
  });
  app.querySelectorAll('[data-action="usage-refresh"]').forEach((button) => {
    button.addEventListener("click", () => requestUsage());
  });
  app.querySelectorAll('[data-action="activity-refresh"]').forEach((button) => {
    button.addEventListener("click", () => {
      requestActivity();
      render();
    });
  });
  app.querySelectorAll('[data-action="activity-project-toggle"]').forEach((button) => {
    button.addEventListener("click", (event) => {
      event.stopPropagation();
      state.activityMetrics.menuOpen = !state.activityMetrics.menuOpen;
      render();
    });
  });
  app.querySelectorAll("[data-act-project]").forEach((button) => {
    button.addEventListener("click", () => {
      state.activityMetrics.setProject(button.dataset.actProject || null, {
        connected: connected(),
        capable: hasActivity(),
        send: sendApp,
      });
      render();
    });
  });
  app.querySelectorAll("[data-act-metric]").forEach((button) => {
    button.addEventListener("click", () => {
      state.activityMetrics.setMetric(button.dataset.actMetric, {
        connected: connected(),
        capable: hasActivity(),
        send: sendApp,
      });
      render();
    });
  });
  app.querySelectorAll("[data-act-days]").forEach((button) => {
    button.addEventListener("click", () => {
      state.activityMetrics.setDays(Number(button.dataset.actDays), {
        connected: connected(),
        capable: hasActivity(),
        send: sendApp,
      });
      render();
    });
  });
  app.querySelectorAll("[data-act-day]").forEach((button) => {
    button.addEventListener("click", () => {
      state.activityMetrics.selectedDay = Number(button.dataset.actDay);
      state.activityMetrics.menuOpen = false;
      render();
    });
  });
  app.querySelectorAll("[data-act-daily]").forEach((button) => {
    button.addEventListener("click", () => {
      const idx = Number(button.dataset.actDaily);
      state.activityMetrics.selectedDaily = state.activityMetrics.selectedDaily === idx ? null : idx;
      state.activityMetrics.menuOpen = false;
      render();
    });
  });
  app.querySelectorAll("[data-act-month]").forEach((button) => {
    button.addEventListener("click", () => {
      const idx = Number(button.dataset.actMonth);
      state.activityMetrics.selectedMonth = state.activityMetrics.selectedMonth === idx ? null : idx;
      state.activityMetrics.menuOpen = false;
      render();
    });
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
      requestWorktrees();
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
        showToast(t("Código copiado"));
      } catch {
        setError(t("Não foi possível copiar o arquivo."));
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
      selectProject(button.dataset.wideWs);
      // The open panel stays, now with this project's data.
      state.projectTab = state.widePanel === "terminal" ? "sessions" : state.widePanel;
      loadProjectTab(state.widePanel);
    });
  });
  app.querySelectorAll("[data-wide-panel]").forEach((button) => {
    button.addEventListener("click", () => {
      const panel = button.dataset.widePanel;
      state.userSelectedWidePanel = true;
      state.widePanel = panel;
      if (panel === "flow") {
        saveHomePreference("flow");
        render();
        return;
      }
      if (panel === "terminal") saveHomePreference("home");
      state.projectTab = panel === "terminal" ? "sessions" : panel;
      loadProjectTab(panel);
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
    showToast(t("Criando workspace…"));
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
      showToast(t("Trava local removida"));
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
  app.querySelectorAll('[data-action="hidden-toggle"]').forEach((button) => {
    button.addEventListener("click", () => {
      state.hiddenOpen = !state.hiddenOpen;
      render();
    });
  });
  app.querySelectorAll("[data-view]").forEach((button) => {
    button.addEventListener("click", () => {
      saveSessionView(button.dataset.view);
      render();
    });
  });
  app.querySelectorAll("[data-session]:not(#terminal-output)").forEach((button) => {
    button.addEventListener("click", () => subscribe(button.dataset.session));
  });
  app.querySelectorAll("[data-screen]").forEach((button) => {
    button.addEventListener("click", () => {
      const target = button.dataset.screen;
      if (target === "flow" || target === "home") {
        state.userNavigatedHome = true;
        saveHomePreference(target);
      }
      setScreen(target);
      if (target === "usage") requestUsage();
      if (target === "activity") {
        requestActivity();
        render();
      }
      if (target === "settings") refreshVersionInfo();
    });
  });
  app.querySelectorAll("[data-flow-approval]").forEach((button) => {
    button.addEventListener("click", () => {
      state.approvalsLater = false;
      render();
    });
  });
  app.querySelectorAll("[data-flow-run-select]").forEach((button) => {
    button.addEventListener("click", () => {
      state.flow.selectRun(button.dataset.flowRunSelect);
      render();
    });
  });
  app.querySelectorAll("[data-flow-node]").forEach((button) => {
    button.addEventListener("click", () => {
      const runId = button.dataset.flowRun;
      const nodeId = button.dataset.flowNode;
      if (hasFlowControl()) {
        state.flow.selectRun(runId);
        state.flowControl.openNode(runId, nodeId, sendFlow);
        state.sheet = "flow-node";
        render();
        return;
      }
      if (state.flow.selectedNodeId === nodeId && state.flow.selectedRunId === runId) {
        state.flow.closeNode();
      } else {
        state.flow.selectNode(runId, nodeId);
      }
      render();
      if (state.flow.selectedNodeId) {
        $("#flow-node-detail")?.scrollIntoView({ block: "nearest", behavior: "smooth" });
      }
    });
  });
  app.querySelectorAll('[data-action="flow-node-close"]').forEach((button) => {
    button.addEventListener("click", () => {
      state.flow.closeNode();
      render();
    });
  });
  app.querySelectorAll('[data-action="flow-refresh"]').forEach((button) => {
    button.addEventListener("click", () => {
      if (!connected()) return;
      sendApp({ type: "list_workspaces" });
      if (hasFlow()) {
        if (state.flow.watching) sendApp({ type: "unwatch_flow" });
        state.flow.watching = false;
        syncFlowWatch();
      }
      if (hasSessionMetrics()) sendApp({ type: "request_session_metrics" });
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
  const laterOrOpen = (later) => () => {
    state.approvalsLater = later;
    render();
  };
  $('[data-action="approvals-later"]')?.addEventListener("click", laterOrOpen(true));
  $('[data-action="reconnect-now"]')?.addEventListener("click", reconnectSoon);
  $('[data-action="approvals-open"]')?.addEventListener("click", laterOrOpen(false));
  // Ver a aba de um pedido recolhe a folha, que cobriria o terminal.
  app.querySelectorAll("#approvals [data-session]").forEach((button) => {
    button.addEventListener("click", laterOrOpen(true));
  });
  app.querySelectorAll("[data-ask-pick]").forEach((button) => {
    button.addEventListener("click", () => {
      const { askPick: id, question, option } = button.dataset;
      const questions = questionsOf(state.approvals.get(id));
      const label = questions[question]?.options?.[option]?.label;
      if (!label) return;
      state.approvalPicks.set(id, togglePick(questions, state.approvalPicks.get(id), Number(question), label));
      if (answersInOneTap(questions)) answerApproval(id);
      else render();
    });
  });
  app.querySelectorAll("[data-ask-answer]").forEach((button) => {
    button.addEventListener("click", () => answerApproval(button.dataset.askAnswer));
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
    if (submitWithFiles(input.value)) {
      emptyMessage(input);
      return;
    }
    if (!input.value.trim() || uploads.of(state.activeSession).length) return;
    sendTerminalText(input.value);
    emptyMessage(input);
  });
  if ($("#terminal-input")?.tagName === "TEXTAREA") {
    $("#terminal-input").addEventListener("input", (event) => growMessage(event.currentTarget));
    $("#terminal-input").addEventListener("keydown", (event) => {
      // On the on-screen keyboard Enter is a new line, as in any message box there.
      if (event.key !== "Enter" || event.shiftKey || event.isComposing || matchMedia("(pointer: coarse)").matches) return;
      event.preventDefault();
      $("#terminal-form").requestSubmit();
    });
  }
  app.querySelectorAll("[data-chat-view]").forEach((button) => {
    button.addEventListener("click", () => pickView(button.dataset.chatView));
  });
  app.querySelectorAll('[data-action="attach"]').forEach((button) => {
    button.addEventListener("click", pickFiles);
  });
  $("#attach-strip")?.addEventListener("click", (event) => {
    const retry = event.target.closest("[data-upload-retry]");
    const remove = event.target.closest("[data-upload-remove]");
    if (retry) uploads.retry(retry.dataset.uploadRetry);
    if (remove) uploads.remove(remove.dataset.uploadRemove);
  });
  app.querySelectorAll("[data-key]").forEach((button) => {
    button.addEventListener("click", () => {
      claimSize();
      sendApp({ type: "input", session_id: state.activeSession, data: KEY_SEQUENCES[button.dataset.key] });
    });
  });
  $("#agent-workspace")?.addEventListener("change", (event) => {
    state.agentWorkspace = event.target.value;
    render();
  });
  $("#agent-provider")?.addEventListener("change", (event) => {
    state.agentProvider = event.target.value;
    render();
  });
  $("#agent-model")?.addEventListener("change", (event) => {
    state.agentChoices.model = event.target.value;
  });
  app.querySelectorAll("[data-agent-isolate]").forEach((button) => {
    button.addEventListener("click", () => {
      state.agentChoices.isolate = Boolean(button.dataset.agentIsolate);
      render();
    });
  });
  $("#agent-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    const workspaceId = $("#agent-workspace").value;
    const prompt = $("#agent-prompt").value.trim();
    if (!workspaceId) return;
    state.agentProvider = $("#agent-provider").value;
    state.agentWorkspace = workspaceId;
    startSession("agent", {
      type: "start_agent",
      workspace_id: workspaceId,
      prompt,
      ...state.agentChoices.request(state.agentProvider),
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
    showToast(t("Trava local ativada"));
  } catch (err) {
    setError(t("Falha ao configurar trava: {0}", err.message));
  }
}

async function registerWebAuthnLock() {
  try {
    const challenge = crypto.getRandomValues(new Uint8Array(32));
    const userId = crypto.getRandomValues(new Uint8Array(16));
    const cred = await navigator.credentials.create({
      publicKey: {
        challenge,
        rp: { name: t("Orbit Remoto") },
        user: { id: userId, name: "orbit-local", displayName: "Orbit Local" },
        pubKeyCredParams: [{ type: "public-key", alg: -7 }, { type: "public-key", alg: -257 }],
        authenticatorSelection: { userVerification: "required" },
        timeout: 60000,
      },
    });
    if (!cred?.rawId) throw new Error(t("Credencial cancelada."));
    state.lockConfig = { mode: "webauthn", credId: encodeBase64(new Uint8Array(cred.rawId), true) };
    await dbPut({ key: "lock", value: state.lockConfig });
    state.sheet = null;
    render();
    showToast(t("Trava Passkey ativada"));
  } catch (err) {
    setError(t("Falha ao registrar Passkey: {0}", err.message));
  }
}

function bindLockEvents() {
  $("#lock-unlock-form")?.addEventListener("submit", async (event) => {
    event.preventDefault();
    const pass = $("#lock-pass-input")?.value ?? "";
    try {
      const hash = await deriveLockHash(pass, decodeBase64(state.lockConfig.salt));
      if (hash !== state.lockConfig.hash) {
        state.lockError = t("Senha incorreta.");
        render();
        return;
      }
      state.locked = false;
      state.lockError = "";
      await resumeAfterUnlock();
    } catch {
      state.lockError = t("Falha ao verificar senha.");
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
      state.lockError = t("Verificação Passkey cancelada ou falhou.");
      render();
    }
  });
}

async function resumeAfterUnlock() {
  render();
  if (!state.socket && state.identity) {
    const auto = pickAutoDesktop(state.desktops, state.pendingOpen?.host ?? (await dbGet("last-desktop"))?.value);
    if (auto) {
      state.desktop = auto;
      await reconnectDesktop(auto);
    }
  } else if (state.pendingOpen) {
    await openFromNotice(state.pendingOpen);
  }
}

function bindReview() {
  const { review } = state;
  const workspace = state.projectId;
  const openComment = () => {
    state.sheet = "review-comment";
    render();
    $("#review-text")?.focus();
  };
  $("#diff-scroll")?.addEventListener("click", (event) => {
    const note = event.target.closest("[data-review-edit]");
    if (note) {
      if (review.edit(workspace, Number(note.dataset.reviewEdit))) openComment();
      return;
    }
    const line = event.target.closest("[data-review-line]");
    // Selecting text to copy it is not a tap.
    if (!line || String(window.getSelection()).length) return;
    if (review.open(workspace, state.gitDiff, Number(line.dataset.reviewLine))) openComment();
  });
  $("#review-text")?.addEventListener("input", (event) => { review.draft.text = event.target.value; });
  $("#review-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    review.save();
    state.sheet = null;
    render();
  });
  $("[data-review-remove]")?.addEventListener("click", (event) => {
    review.remove(workspace, Number(event.currentTarget.dataset.reviewRemove));
    review.draft = null;
    state.sheet = null;
    render();
  });
  $("#review-target")?.addEventListener("change", (event) => state.queue.targets.set(String(workspace), event.target.value));
  $("[data-review-send]")?.addEventListener("click", () => {
    if (!sheetSettled()) return;
    const text = reviewMessage();
    if (!text) return;
    if (!fitsQueue(text)) {
      setError(t("São comentários demais para uma mensagem só. Apague alguns e envie em partes."));
      return;
    }
    const comments = review.take(workspace);
    state.queue.put(workspace, text, { giveBack: () => review.giveBack(workspace, comments) });
    state.sheet = null;
    showToast(connected() ? t("Comentários na fila do agente") : t("Os comentários vão quando a conexão voltar"));
    render();
  });
}

/** The second tap of a double one can land on Send, which was not there for the first. */
function sheetSettled() {
  return approvalsSettled(state.sheetOpenedAt ?? 0, Date.now());
}

function bindLibrary() {
  const { library } = state;
  if (!showingTab("library")) return;
  // Leaving a screen for another starts at its top.
  const go = () => {
    render();
    (wideShell() ? $(".ds-panel-scroll") : window)?.scrollTo(0, 0);
  };
  const fields = () => ({ name: $("#library-name")?.value.trim() ?? "", description: $("#library-description")?.value.trim() ?? "" });
  const acts = {
    kind: ({ kind }) => { library.kind = kind; render(); },
    refresh: () => { if (!library.load(state.projectId)) showToast(t("Sem conexão")); render(); },
    open: ({ id }) => { library.read(id); go(); },
    file: ({ id, file }) => { library.read(id, file); go(); },
    item: () => { library.read(library.open.id); go(); },
    close: () => { library.close(); go(); },
    edit: () => { library.edit(); go(); },
    "edit-cancel": () => { library.leaveEdit($("#library-text").value) ? go() : render(); },
    "edit-drop": () => { library.leaveEdit($("#library-text").value, { sure: true }); go(); },
    "edit-keep": () => { library.draft.leaving = false; render(); },
    reload: () => { library.read(library.open.id, library.open.file); go(); },
    copy: async () => {
      try {
        await navigator.clipboard.writeText($("#library-text").value);
        showToast(t("Texto copiado"));
      } catch {
        setError(t("Não foi possível copiar para a área de transferência."));
      }
    },
    new: () => { library.startCreate(); go(); },
    place: ({ scope, place }) => { library.pickPlace({ scope, place }); render(); },
    "form-close": () => { library.form = null; go(); },
    delete: ({ id }) => {
      library.askDelete(id);
      state.sheet = "library-delete";
      state.sheetOpenedAt = Date.now();
      render();
    },
    "delete-now": () => { if (sheetSettled()) { library.remove(); render(); } },
  };
  const bindActs = (root) => root.querySelectorAll("[data-lib]").forEach((button) => {
    button.addEventListener("click", () => acts[button.dataset.lib](button.dataset));
  });
  bindActs(app);
  $("#library-search")?.addEventListener("input", (event) => {
    library.query = event.target.value;
    const groups = $("#library-groups");
    groups.innerHTML = renderLibraryGroups(library, libraryTools());
    bindActs(groups);
  });
  $("#library-edit-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    library.save($("#library-text").value);
    render();
  });
  $("#library-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    library.create(fields());
    render();
  });
}

function bindConversations() {
  app.querySelectorAll("[data-past]").forEach((button) => {
    button.addEventListener("click", () => {
      state.menuOpen = false;
      state.sheet = "conversations";
      state.sheetOpenedAt = Date.now();
      // On the agents' screen, the project is the one picked there.
      const chosen = button.closest("#agent-form") ? $("#agent-workspace")?.value : null;
      state.conversations.open(chosen || button.dataset.past);
      render();
    });
  });
  const root = $("#conversations");
  if (!root) return;
  bindConversationActs(root);
  const { conversations } = state;
  $("#conversation-search")?.addEventListener("input", (event) => {
    clearTimeout(state.searchTimer);
    if (conversations.search(event.target.value)) {
      state.searchTimer = setTimeout(() => {
        if (state.sheet !== "conversations") return;
        conversations.load();
        refreshConversations();
      }, SEARCH_PAUSE_MS);
    }
    refreshConversations();
    $("#conversation-list")?.scrollTo(0, 0);
  });
}

function bindConversationActs(root) {
  const { conversations } = state;
  const look = (everywhere) => {
    conversations.look(everywhere);
    $("#conversation-list")?.scrollTo(0, 0);
    render();
  };
  const acts = {
    project: () => look(false),
    everywhere: () => look(true),
    pick: ({ id }) => {
      conversations.pick(id);
      state.sheetOpenedAt = Date.now();
      render();
      $("#conversations .conv-sheet")?.scrollTo(0, 0);
    },
    back: () => { conversations.back(); render(); },
    permissions: ({ skip }) => { conversations.skipPermissions = Boolean(skip); render(); },
    resume: () => {
      if (!sheetSettled() || state.starting) return;
      const message = conversations.request({ permissions: conversationTools().permissions });
      if (message && connected()) startSession("resume", message);
    },
  };
  root.querySelectorAll("[data-conv]").forEach((button) => {
    button.addEventListener("click", () => acts[button.dataset.conv](button.dataset));
  });
}

function bindWorktrees() {
  app.querySelectorAll("[data-work-fix]").forEach((button) => {
    button.addEventListener("click", () => {
      state.worktrees.fixing = button.dataset.workFix;
      state.sheet = "work-fix";
      state.sheetOpenedAt = Date.now();
      render();
    });
  });
  $("[data-work-send]")?.addEventListener("click", () => {
    if (!sheetSettled()) return;
    const fix = state.worktrees.takeFix();
    state.sheet = null;
    if (fix) {
      state.queue.put(fix.agent.workspace_id, fix.text, { target: fix.agent.session_id, giveBack: fix.giveBack });
      showToast(connected() ? t("Pedido na fila do agente") : t("O pedido vai quando a conexão voltar"));
    }
    render();
  });
}

/** Room for the ids that go with the text. */
function fitsQueue(text) {
  return fitsRelayFrame({ text: text.padEnd(text.length + 400) });
}

function bindQueue() {
  const form = $("#queue-form");
  if (!form) return;
  const { queue } = state;
  const workspace = form.dataset.workspace;
  const text = $("#queue-text");
  text.addEventListener("input", () => {
    queue.drafts.set(workspace, text.value);
    form.querySelector("[type=submit]").disabled = !text.value.trim();
  });
  $("#queue-target").addEventListener("change", (event) => queue.targets.set(workspace, event.target.value));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (!fitsQueue(text.value)) {
      setError(t("Texto grande demais para enviar pelo celular."));
      return;
    }
    if (queue.add(workspace)) render();
  });
  const each = (selector, act) => app.querySelectorAll(selector).forEach((button) => {
    button.addEventListener("click", () => {
      act(button);
      render();
    });
  });
  const online = (act) => (button) => (connected() ? act(button) : showToast(t("Sem conexão")));
  each("[data-queue-pause]", online((button) => queue.setPaused(button.dataset.queuePause === "1")));
  each("[data-queue-remove]", (button) => { queue.removing = Number(button.dataset.queueRemove); });
  each("[data-queue-reuse]", (button) => queue.reuse(Number(button.dataset.queueReuse)));
  each("[data-queue-keep]", () => { queue.removing = null; });
  each("[data-queue-drop]", online((button) => queue.remove(Number(button.dataset.queueDrop))));
  app.querySelector(".queue-done")?.addEventListener("toggle", (event) => { queue.showDone = event.target.open; });
}

function decideApproval(id, approve, answers) {
  if (!approvalsSettled(state.approvalsChangedAt, Date.now())) return;
  sendApp({ type: "approval_decision", id, approve, ...(answers ? { answers } : {}) });
  forgetApproval(id);
  render();
}

function answerApproval(id) {
  const questions = questionsOf(state.approvals.get(id));
  decideApproval(id, true, answersFrom(questions, state.approvalPicks.get(id)));
}

function forgetApproval(id) {
  if (state.approvals.delete(id)) state.approvalsChangedAt = Date.now();
  state.approvalPicks.delete(id);
}

function clearApprovals() {
  state.approvals.clear();
  state.approvalPicks.clear();
  state.approvalsLater = false;
}

async function start() {
  document.documentElement.lang = language === "en" ? "en" : "pt-BR";
  document.title = t("Orbit Remoto");
  // Capture existing localStorage state before applyTheme/applyAccent write defaults.
  const hadLegacyPrefs = hasLegacyLocalPrefs();
  const savedHome = loadSavedHome();
  applyTheme(state.theme);
  applyAccent(state.accent);
  document.fonts?.load?.('400 12px "JetBrains Mono"').catch(() => {});
  try {
    const savedIdentity = await dbGet("identity");
    // O service worker escreve os avisos neste idioma.
    dbPut({ key: "language", value: language }).catch(() => {});
    state.identity = savedIdentity?.value ?? null;
    const savedLock = await dbGet("lock");
    if (savedLock?.value) {
      state.lockConfig = savedLock.value;
      state.locked = true;
    }
    await refreshDesktops();
    const hasExistingData = Boolean(state.desktops.length || hadLegacyPrefs);
    state.defaultHome = resolveInitialHome({ savedHome, hasExistingData });
    if (!savedHome) saveHomePreference(state.defaultHome);
    state.pushEnabled = Boolean((await dbGet("push"))?.value?.enabled) && pushPermission() === "granted";
    state.pendingOpen = openTargetOf(location.hash);
    if (state.pendingOpen) history.replaceState(null, "", location.pathname + location.search);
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
    fetchVersionInfo();
    if (state.locked) return;
    // Open straight on the computer used last (not when a pairing link was opened).
    const auto = initialPairUrl ? null : pickAutoDesktop(state.desktops, state.pendingOpen?.host ?? (await dbGet("last-desktop"))?.value);
    if (auto && state.identity) {
      state.desktop = auto;
      await reconnectDesktop(auto);
    }
  } catch (error) {
    state.error = t("Não foi possível abrir o armazenamento local: {0}", error.message);
    render();
  }
}

function bindFlowControl() {
  const control = state.flowControl;
  const on = (selector, event, handler) => {
    app.querySelectorAll(selector).forEach((el) => el.addEventListener(event, () => handler(el)));
  };
  on("[data-fc-new]", "click", () => openFlowStart());
  on("[data-fc-confirm]", "click", (el) => {
    control.confirmStop = `${el.dataset.fcConfirm}\n${el.dataset.fcRun}`;
    render();
  });
  on("[data-fc-keep]", "click", () => {
    control.confirmStop = "";
    render();
  });
  on("[data-fc-action]", "click", (el) => {
    if (!connected() || !hasFlowControl()) return;
    control.sendControl(el.dataset.fcRun, el.dataset.fcAction, el.dataset.fcNode, sendFlow);
    render();
  });
  on("[data-fc-tab]", "click", (el) => {
    control.setTab(el.dataset.fcTab, sendFlow);
    render();
  });
  on("[data-fc-retry]", "click", () => {
    if (!control.node) return;
    control.read(control.node.tab, sendFlow);
    render();
  });
  on("[data-fc-mode]", "click", (el) => {
    control.draft.mode = el.dataset.fcMode;
    render();
  });
  on("[data-fc-budget]", "click", (el) => {
    control.draft.cost = control.draft.cost === el.dataset.fcBudget ? "" : el.dataset.fcBudget;
    const input = $("#fc-cost");
    if (input) input.value = control.draft.cost;
    render();
  });
  // `toggle` fires late, after a re-render may have replaced the element: follow the click.
  on("#fc-budget > summary", "click", (el) => {
    control.draft.budgetOpen = !el.parentElement.open;
  });
  for (const [id, field] of [["workspace", "workspaceId"], ["task", "task"], ["agent", "agent"], ["cost", "cost"], ["tokens", "tokens"], ["nodes", "nodes"]]) {
    on(`#fc-${id}`, id === "workspace" || id === "agent" ? "change" : "input", (el) => {
      control.draft[field] = el.value;
      control.start.error = "";
      if (field === "task") {
        const bytes = taskBytes(el.value);
        const count = $("#fc-task-count");
        count.textContent = t("{0} de {1} bytes", bytes, MAX_TASK_BYTES);
        count.classList.toggle("over", bytes > MAX_TASK_BYTES);
      }
    });
  }
  $("#flow-start-form")?.addEventListener("submit", (event) => {
    event.preventDefault();
    if (!connected() || !hasFlowControl()) return;
    control.submitStart(sendFlow);
    render();
  });
}

let swRegistration = null;

function checkSwUpdate() {
  swRegistration?.update().catch(() => {});
}

document.addEventListener("visibilitychange", () => {
  syncOrchestratorPolling();
  syncFlowWatch();
  syncFlowCacheTimer();
  syncWorktreesPolling();
  if (document.visibilityState === "visible") {
    probeConnection();
    checkSwUpdate();
    if (state.screen === "terminal" || wideShell()) claimSize();
  } else {
    releaseSize();
  }
});
window.addEventListener("online", () => {
  probeConnection();
  checkSwUpdate();
});
let lastPhoneWidth = typeof window !== "undefined" ? window.innerWidth : 0;
window.addEventListener("resize", () => {
  const nextWide = isWideViewport(window.innerWidth);
  if (nextWide !== state.wideMode) {
    state.wideMode = nextWide;
    state.phoneFit = null;
    if (nextWide && state.screen === "flow" && hasFlow()) state.widePanel = "flow";
    if (!nextWide) {
      if (state.widePanel === "flow" && hasFlow()) state.screen = "flow";
      disposeXterm();
    }
    render();
  } else if (nextWide) {
    scheduleXtermFit();
  } else {
    if (window.innerWidth !== lastPhoneWidth) state.phoneFit = null;
    schedulePhoneFit();
  }
  lastPhoneWidth = window.innerWidth;
});
// Measured with the fallback font, if the terminal opened before its own font arrived.
document.fonts?.addEventListener?.("loadingdone", () => {
  state.phoneFit = null;
  schedulePhoneFit();
  if (xtermCtrl.term) {
    scheduleXtermFit();
    try {
      xtermCtrl.term.refresh(0, xtermCtrl.term.rows - 1);
    } catch {
      // Ignore refresh errors during teardown.
    }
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
  navigator.serviceWorker.addEventListener("message", ({ data }) => {
    if (data?.type === "open-session") openFromNotice({ host: data.host, session: data.session });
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
