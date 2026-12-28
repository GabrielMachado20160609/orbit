// Remote self-update state machine and Settings > Versions panel renderer.
// Wire protocol: `check_self_update`, `start_self_update { interrupt_sessions }`,
// and host replies `self_update { status }` (protocol v2, capability `remote_update`).

import { t } from "./i18n.js";
import { cleanVersion, isNewerVersion } from "./ui.js";

export const RELEASE_PAGE_URL = "https://github.com/cpracideli/orbit/releases/latest";
export const SERVER_UPDATE_DOCS_URL = "https://github.com/cpracideli/orbit/blob/main/docs/SERVER.md";
export const RESTART_TIMEOUT_MS = 3 * 60 * 1000;

const KNOWN_PHASES = new Set([
  "idle",
  "checking",
  "available",
  "downloading",
  "verifying",
  "restarting",
  "up_to_date",
  "blocked",
  "unsupported",
  "failed",
  "unknown",
]);

function escapeHtml(value = "") {
  return String(value).replace(/[&<>"']/g, (char) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  }[char]));
}

function nonNegativeInt(value) {
  const num = Number(value);
  return Number.isFinite(num) && num > 0 ? Math.floor(num) : 0;
}

function clampPercent(value) {
  const num = Number(value);
  if (!Number.isFinite(num)) return 0;
  return Math.max(0, Math.min(100, Math.round(num)));
}

function safeHttpsUrl(value) {
  if (typeof value !== "string") return "";
  try {
    const parsed = new URL(value);
    return parsed.protocol === "https:" ? parsed.href : "";
  } catch {
    return "";
  }
}

export function normalizeSelfUpdatePhase(raw) {
  if (!raw || typeof raw !== "object") return { kind: "unknown" };
  const kind = typeof raw.kind === "string" ? raw.kind : "";
  if (!KNOWN_PHASES.has(kind)) return { kind: "unknown" };
  if (kind === "downloading") {
    return { kind: "downloading", percent: clampPercent(raw.percent) };
  }
  if (kind === "unsupported") {
    return {
      kind: "unsupported",
      reason: typeof raw.reason === "string" ? raw.reason : "",
      command: typeof raw.command === "string" && raw.command.trim() ? raw.command.trim() : "",
    };
  }
  if (kind === "failed") {
    return {
      kind: "failed",
      code: typeof raw.code === "string" ? raw.code : "",
    };
  }
  return { kind };
}

export class SelfUpdateController {
  constructor({ send, onChange, restartTimeoutMs = RESTART_TIMEOUT_MS } = {}) {
    this._send = send ?? (() => false);
    this._onChange = onChange ?? (() => {});
    this._restartTimeoutMs = restartTimeoutMs;
    this._timer = null;
    this._copyTimer = null;
    this.clear(false);
  }

  clear(notify = true) {
    this._clearTimers();
    this.phase = { kind: "idle" };
    this.currentVersion = "";
    this.targetVersion = "";
    this.activeAgents = 0;
    this.activeCommands = 0;
    this.unsavedFiles = 0;
    this.awaitingConfirm = false;
    this.confirmOpen = false;
    this.interruptChecked = false;
    this.starting = false;
    this.disabled = false;
    this.copied = false;
    this.updatedVersion = "";
    this.timedOut = false;
    this.restartingFrom = "";
    this.restartingTarget = "";
    if (notify) this._onChange();
  }

  _clearTimers() {
    if (this._timer) {
      clearTimeout(this._timer);
      this._timer = null;
    }
    if (this._copyTimer) {
      clearTimeout(this._copyTimer);
      this._copyTimer = null;
    }
  }

  _startRestartTimer() {
    if (this._timer) clearTimeout(this._timer);
    this._timer = setTimeout(() => {
      this._timer = null;
      if (this.phase.kind === "restarting") {
        this.timedOut = true;
        this._onChange();
      }
    }, this._restartTimeoutMs);
  }

  isBusy() {
    return this.phase.kind === "downloading"
      || this.phase.kind === "verifying"
      || this.phase.kind === "restarting";
  }

  isRestarting() {
    return this.phase.kind === "restarting" || this.timedOut;
  }

  hasActiveWork() {
    return this.activeAgents > 0 || this.activeCommands > 0;
  }

  canStart() {
    if (this.isBusy() || this.starting) return false;
    if (this.unsavedFiles > 0) return false;
    if (this.hasActiveWork() && !this.interruptChecked) return false;
    return this.confirmOpen || this.phase.kind === "available" || this.phase.kind === "blocked";
  }

  check({ openConfirm = false } = {}) {
    if (this.isBusy()) return false;
    this.disabled = false;
    this.updatedVersion = "";
    this.timedOut = false;
    this.copied = false;
    this.interruptChecked = false;
    this.starting = false;
    this.awaitingConfirm = Boolean(openConfirm);
    if (openConfirm) this.confirmOpen = false;
    const prevPhase = this.phase;
    this.phase = { kind: "checking" };
    if (!this._send({ type: "check_self_update" })) {
      this.phase = prevPhase;
      this.awaitingConfirm = false;
      return false;
    }
    this._onChange();
    return true;
  }

  cancelConfirm() {
    this.confirmOpen = false;
    this.awaitingConfirm = false;
    this.interruptChecked = false;
    this.starting = false;
    if (this.phase.kind === "blocked") {
      this.phase = this.targetVersion ? { kind: "available" } : { kind: "idle" };
    }
    this._onChange();
  }

  setInterruptChecked(checked) {
    this.interruptChecked = Boolean(checked);
    this._onChange();
  }

  start() {
    if (!this.canStart()) return false;
    const interrupt = this.hasActiveWork();
    // Never send URLs or versions from the client; the host decides what to install.
    if (!this._send({ type: "start_self_update", interrupt_sessions: interrupt })) {
      return false;
    }
    this.starting = true;
    this.disabled = false;
    this.updatedVersion = "";
    this.timedOut = false;
    this._onChange();
    return true;
  }

  onStatus(message) {
    const status = message?.status;
    if (!status || typeof status !== "object") return;
    const phase = normalizeSelfUpdatePhase(status.phase);
    const current = cleanVersion(status.current_version);
    const target = cleanVersion(status.target_version);

    this.currentVersion = current || this.currentVersion;
    this.targetVersion = target || (phase.kind === "up_to_date" ? "" : this.targetVersion);
    this.activeAgents = nonNegativeInt(status.active_agents);
    this.activeCommands = nonNegativeInt(status.active_commands);
    this.unsavedFiles = nonNegativeInt(status.unsaved_files);
    this.phase = phase;
    this.starting = false;
    this.disabled = false;
    this.copied = false;

    if (phase.kind === "available") {
      this.updatedVersion = "";
      this.timedOut = false;
      if (this._timer) {
        clearTimeout(this._timer);
        this._timer = null;
      }
      // A refreshed status keeps an open confirmation; the interrupt opt-in is asked again.
      this.confirmOpen = this.confirmOpen || this.awaitingConfirm;
      this.awaitingConfirm = false;
      this.interruptChecked = false;
    } else if (phase.kind === "blocked") {
      this.confirmOpen = true;
      this.awaitingConfirm = false;
      this.interruptChecked = false;
      this.updatedVersion = "";
      this.timedOut = false;
    } else if (phase.kind === "downloading" || phase.kind === "verifying") {
      this.confirmOpen = false;
      this.awaitingConfirm = false;
      this.interruptChecked = false;
      this.updatedVersion = "";
      this.timedOut = false;
      if (this.currentVersion) this.restartingFrom = this.currentVersion;
      if (this.targetVersion) this.restartingTarget = this.targetVersion;
    } else if (phase.kind === "restarting") {
      this.confirmOpen = false;
      this.awaitingConfirm = false;
      this.interruptChecked = false;
      this.updatedVersion = "";
      this.timedOut = false;
      if (this.currentVersion) this.restartingFrom = this.currentVersion;
      if (this.targetVersion) this.restartingTarget = this.targetVersion;
      this._startRestartTimer();
    } else {
      // idle, checking, up_to_date, unsupported, failed, unknown
      if (phase.kind !== "checking") {
        this.confirmOpen = false;
        this.awaitingConfirm = false;
        this.interruptChecked = false;
      }
      if (phase.kind === "up_to_date") {
        this.targetVersion = "";
      }
      this.timedOut = false;
      if (this._timer) {
        clearTimeout(this._timer);
        this._timer = null;
      }
    }
    this._onChange();
  }

  onDisabled() {
    this._clearTimers();
    this.starting = false;
    this.confirmOpen = false;
    this.awaitingConfirm = false;
    this.interruptChecked = false;
    this.updatedVersion = "";
    this.timedOut = false;
    this.disabled = true;
    this.phase = { kind: "idle" };
    this._onChange();
  }

  onDisconnect() {
    this.starting = false;
    if (this.phase.kind === "checking") {
      this.phase = this.targetVersion ? { kind: "available" } : { kind: "idle" };
      this.awaitingConfirm = false;
      this._onChange();
    }
  }

  onHello({ appVersion, capable = true } = {}) {
    if (!this.isBusy() && !this.timedOut) {
      if (!capable && this.disabled) {
        this.disabled = false;
        this._onChange();
      }
      return;
    }
    if (this._timer) {
      clearTimeout(this._timer);
      this._timer = null;
    }
    const wasRestarting = this.phase.kind === "restarting" || this.timedOut;
    this.timedOut = false;
    this.starting = false;
    const reported = cleanVersion(appVersion);
    const target = this.restartingTarget || this.targetVersion;
    const from = this.restartingFrom || this.currentVersion;
    if (reported && ((target && reported === target) || (from && isNewerVersion(from, reported)))) {
      this.updatedVersion = reported;
      this.currentVersion = reported;
      this.targetVersion = "";
      this.phase = { kind: "idle" };
    } else if (wasRestarting) {
      this.currentVersion = reported || from;
      this.phase = { kind: "failed", code: "install" };
    } else {
      this.phase = { kind: "idle" };
    }
    this.restartingFrom = "";
    this.restartingTarget = "";
    this._onChange();
  }

  markCopied() {
    this.copied = true;
    if (this._copyTimer) clearTimeout(this._copyTimer);
    this._copyTimer = setTimeout(() => {
      this._copyTimer = null;
      this.copied = false;
      this._onChange();
    }, 2200);
    this._onChange();
  }
}

function activeWorkText(agents, commands) {
  if (agents > 0 && commands > 0) {
    const a = agents === 1 ? t("1 agente") : t("{0} agentes", agents);
    const c = commands === 1 ? t("1 comando") : t("{0} comandos", commands);
    return t("{0} e {1} serão interrompidos.", a, c);
  }
  if (agents > 0) {
    return agents === 1
      ? t("1 agente será interrompido.")
      : t("{0} agentes serão interrompidos.", agents);
  }
  return commands === 1
    ? t("1 comando será interrompido.")
    : t("{0} comandos serão interrompidos.", commands);
}

function failedCopy(code, currentVersion) {
  const cur = currentVersion ? `v${currentVersion}` : "";
  switch (code) {
    case "offline":
      return {
        title: t("Não foi possível acessar o servidor de atualizações. Verifique a internet do host."),
        sub: "",
      };
    case "no_asset":
      return {
        title: t("Nenhum pacote de atualização foi encontrado para esta plataforma."),
        sub: "",
      };
    case "signature":
      return {
        title: t("O download falhou na verificação de assinatura. Nada foi instalado."),
        sub: "",
      };
    case "checksum":
      return {
        title: t("O download falhou na verificação de integridade. Nada foi instalado."),
        sub: "",
      };
    case "version_mismatch":
      return {
        title: t("O pacote baixado não corresponde à versão esperada. Nada foi instalado."),
        sub: "",
      };
    case "disk":
      return {
        title: t("Espaço em disco insuficiente no host para instalar a atualização."),
        sub: "",
      };
    case "rolled_back":
      return {
        title: cur
          ? t("A atualização não foi concluída. Continua na {0}.", cur)
          : t("A atualização não foi concluída."),
        sub: t("A nova versão não iniciou, então a anterior foi restaurada."),
      };
    case "install":
    default:
      return {
        title: cur
          ? t("A atualização não foi concluída. Continua na {0}.", cur)
          : t("A atualização não foi concluída."),
        sub: "",
      };
  }
}

function renderProgressBar(label, percent) {
  if (percent === undefined) {
    return `<div class="upd-bar busy" role="progressbar" aria-label="${escapeHtml(label)}" aria-valuemin="0" aria-valuemax="100"><span></span></div>`;
  }
  return `<div class="upd-bar" role="progressbar" aria-label="${escapeHtml(label)}" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${percent}"><span style="width:${percent}%"></span></div>`;
}

function renderCommandBox(command, copied) {
  if (!command) return "";
  return `<div class="upd-cmd"><code class="mono">${escapeHtml(command)}</code><button class="text-button accent" data-action="self-update-copy">${copied ? t("Copiado") : t("Copiar")}</button></div>`;
}

function renderExternalLink(href, label) {
  const safe = safeHttpsUrl(href);
  if (!safe) return "";
  return `<a class="text-button accent upd-link" href="${escapeHtml(safe)}" target="_blank" rel="noopener noreferrer">${escapeHtml(label)}</a>`;
}

/**
 * Renders the inline self-update status / confirmation panel beneath the connected host row.
 * Returns an empty string when no panel should be shown.
 */
export function renderSelfUpdatePanel({
  controller,
  hostName = "",
  hostKind = "desktop",
  latestUrl = "",
  fallbackVersion = "",
} = {}) {
  if (!controller) return "";
  const isServer = hostKind === "server";
  const host = hostName || (isServer ? "Orbit Server" : "Orbit Desktop");
  const target = controller.targetVersion || cleanVersion(fallbackVersion);
  const current = controller.currentVersion;
  const releaseHref = safeHttpsUrl(latestUrl) || RELEASE_PAGE_URL;
  const wrap = (kind, body) => `<div class="safety-check upd-panel" data-upd-panel="${kind}">${body}</div>`;

  if (controller.disabled) {
    return wrap(
      "disabled",
      `<p>${isServer ? t("Atualizações remotas estão desativadas neste servidor.") : t("Atualizações remotas estão desativadas neste computador.")}</p>`,
    );
  }

  if (controller.updatedVersion) {
    return wrap(
      "updated",
      `<p class="upd-status ok" role="status" aria-live="polite">${t("Atualizado para v{0}", escapeHtml(controller.updatedVersion))}</p>`,
    );
  }

  if (controller.timedOut) {
    return wrap(
      "timeout",
      `<p class="upd-status warn" role="status" aria-live="polite">${isServer ? t("O Orbit ainda não voltou. Verifique o servidor.") : t("O Orbit ainda não voltou. Verifique o computador.")}</p>`
      + `<p class="upd-sub">${t("Continuando a tentar reconectar…")}</p>`,
    );
  }

  const { phase } = controller;

  if (phase.kind === "downloading") {
    const label = target
      ? t("Baixando v{0}…", escapeHtml(target))
      : t("Baixando atualização…");
    return wrap(
      "downloading",
      `<p class="upd-status" role="status" aria-live="polite">${label} <span class="mono" data-upd-pct>${phase.percent}%</span></p>`
      + renderProgressBar(t("Baixando atualização"), phase.percent),
    );
  }

  if (phase.kind === "verifying") {
    const label = target
      ? t("Verificando v{0}…", escapeHtml(target))
      : t("Verificando atualização…");
    return wrap(
      "verifying",
      `<p class="upd-status" role="status" aria-live="polite">${label}</p>`
      + renderProgressBar(t("Verificando atualização")),
    );
  }

  if (phase.kind === "restarting") {
    return wrap(
      "restarting",
      `<p class="upd-status" role="status" aria-live="polite">${t("Reiniciando…")}</p>`
      + renderProgressBar(t("Reiniciando o Orbit"))
      + `<p class="upd-sub">${t("Reconectando automaticamente.")}</p>`,
    );
  }

  if (controller.confirmOpen || phase.kind === "blocked") {
    if (controller.unsavedFiles > 0) {
      const msg = controller.unsavedFiles === 1
        ? t("Salve 1 arquivo no computador primeiro.")
        : t("Salve {0} arquivos no computador primeiro.", controller.unsavedFiles);
      return wrap(
        "unsaved",
        `<p class="upd-warn" role="alert">${msg}</p>`
        + `<div class="safety-actions"><button class="text-button" data-action="self-update-cancel">${t("Fechar")}</button></div>`,
      );
    }
    const ask = target
      ? t("Atualizar {0} para v{1}? O Orbit vai reiniciar.", escapeHtml(host), escapeHtml(target))
      : t("Atualizar {0}? O Orbit vai reiniciar.", escapeHtml(host));
    if (controller.hasActiveWork()) {
      const warn = activeWorkText(controller.activeAgents, controller.activeCommands);
      const disabledAttr = !controller.interruptChecked || controller.starting ? " disabled" : "";
      return wrap(
        "confirm-active",
        `<p class="upd-ask">${ask}</p>`
        + `<p class="upd-warn" role="alert">${warn}</p>`
        + `<label class="upd-optin"><input type="checkbox" data-action="self-update-interrupt"${controller.interruptChecked ? " checked" : ""}><span>${t("Interromper sessões ativas e reiniciar")}</span></label>`
        + `<div class="safety-actions"><button class="text-button" data-action="self-update-cancel">${t("Cancelar")}</button><button class="text-button danger" data-action="self-update-start"${disabledAttr}>${t("Interromper e atualizar")}</button></div>`,
      );
    }
    const disabledAttr = controller.starting ? " disabled" : "";
    return wrap(
      "confirm",
      `<p class="upd-ask">${ask}</p>`
      + `<div class="safety-actions"><button class="text-button" data-action="self-update-cancel">${t("Cancelar")}</button><button class="text-button accent" data-action="self-update-start"${disabledAttr}>${t("Atualizar Orbit")}</button></div>`,
    );
  }

  if (phase.kind === "unsupported") {
    const cmdBox = renderCommandBox(phase.command, controller.copied);
    let intro = "";
    let extraLink = "";
    switch (phase.reason) {
      case "winget":
        intro = phase.command
          ? t("Atualize o Orbit executando este comando no computador:")
          : t("Esta instalação é gerenciada pelo winget. Atualize pelo terminal no computador.");
        if (!phase.command) extraLink = renderExternalLink(releaseHref, t("Abrir página de releases"));
        break;
      case "system_package":
        intro = phase.command
          ? (isServer
            ? t("Atualize o Orbit executando este comando no servidor:")
            : t("Atualize o Orbit executando este comando no computador:"))
          : t("Esta instalação é gerenciada pelos pacotes do sistema. Baixe o novo pacote na página de releases.");
        if (!phase.command) extraLink = renderExternalLink(releaseHref, t("Abrir página de releases"));
        break;
      case "container":
        intro = t("Este servidor roda em um contêiner. Faça o redeploy da imagem para atualizar.");
        break;
      case "read_only":
        intro = isServer
          ? t("O servidor não tem permissão para gravar na pasta do programa.")
          : t("O Orbit não tem permissão para gravar na pasta do programa.");
        if (isServer) extraLink = renderExternalLink(SERVER_UPDATE_DOCS_URL, t("Documentação de atualização do servidor"));
        break;
      case "platform":
        intro = target
          ? t("A atualização remota não está disponível nesta plataforma. Baixe a v{0} no computador.", escapeHtml(target))
          : t("A atualização remota não está disponível nesta plataforma. Baixe a nova versão no computador.");
        extraLink = renderExternalLink(releaseHref, t("Abrir página de releases"));
        break;
      default:
        intro = phase.command
          ? t("Atualize o Orbit executando este comando no host:")
          : t("Esta instalação não suporta atualização remota automática.");
        if (!phase.command) extraLink = renderExternalLink(releaseHref, t("Abrir página de releases"));
        break;
    }
    return wrap("unsupported", `<p>${intro}</p>${cmdBox}${extraLink}`);
  }

  if (phase.kind === "failed") {
    const { title, sub } = failedCopy(phase.code, current);
    return wrap(
      "failed",
      `<p class="upd-status err" role="alert">${title}</p>${sub ? `<p class="upd-sub">${sub}</p>` : ""}`,
    );
  }

  if (phase.kind === "unknown") {
    return wrap(
      "unknown",
      `<p class="upd-status warn" role="status" aria-live="polite">${t("O host informou um estado de atualização ainda não suportado por este app.")}</p>`
      + `<p class="upd-sub">${t("Recarregue o aplicativo ou verifique no computador.")}</p>`,
    );
  }

  return "";
}
