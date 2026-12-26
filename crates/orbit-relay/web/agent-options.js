// What an agent starts with when the phone opens it: its model and a worktree of its own. The
// computer says what it offers, and refuses anything else.

import { t } from "./i18n.js";

/** The ones every computer knows, even one too old to say what it has. */
const OLD_AGENTS = { claude: "Claude", codex: "Codex", agy: "Antigravity" };
const AGENTS = { ...OLD_AGENTS, copilot: "Copilot", opencode: "OpenCode", qwen: "Qwen Code" };

/** Before the computer says which agents it has, or when it is an older one. */
const ANY_AGENT = [["", t("Automático")], ...Object.entries(OLD_AGENTS)];

const FAILURES = {
  model_unavailable: () => t("O computador não oferece mais esse modelo. Escolha outro."),
  worktree_failed: (detail) => t("Não deu para criar a worktree, então o agente não abriu: {0}", detail),
};

/** What the person reads when the agent did not open, or "" for the other errors. */
export function startFailure({ code, message }) {
  return Object.hasOwn(FAILURES, code) ? FAILURES[code](String(message ?? "")) : "";
}

export class AgentChoices {
  constructor() {
    this.model = "";
    this.isolate = false;
    this.clear();
  }

  /** Another project or computer: what the last one offers does not count here. */
  clear() {
    this.workspace = null;
    this.asked = false;
    this.agents = null;
    this.worktree = null;
  }

  /** The computer is asked again; what it said stays on the screen until then. */
  refresh() {
    this.asked = false;
  }

  /** The question for `workspace`, or null when it was already asked. */
  ask(workspace) {
    const id = String(workspace ?? "");
    if (!id || (this.asked && this.workspace === id)) return null;
    if (this.workspace !== id) this.clear();
    this.workspace = id;
    this.asked = true;
    return { type: "list_agent_options", workspace_id: id };
  }

  /** Returns whether it was about the project on the screen. */
  onOptions({ workspace_id: workspace, agents, worktree }) {
    if (String(workspace) !== this.workspace) return false;
    this.agents = Array.isArray(agents) ? agents : [];
    this.worktree = typeof worktree === "boolean" ? worktree : null;
    return true;
  }

  /** `[id, name]` of the agents to choose from. Without a choice, the computer uses the first. */
  names() {
    if (!this.agents?.length) return ANY_AGENT;
    return this.agents.map(({ agent }) => [agent, AGENTS[agent] ?? agent]);
  }

  /** The agent on the screen: the chosen one, if the computer still has it. */
  agent(chosen) {
    const names = this.names();
    return names.some(([id]) => id === chosen) ? chosen : names[0][0];
  }

  offer(chosen) {
    return this.agents?.find(({ agent }) => agent === this.agent(chosen)) ?? null;
  }

  /** What goes in the request, never more than what is on the screen. */
  request(chosen) {
    const agent = this.agent(chosen);
    const model = this.offer(chosen)?.models?.includes(this.model) ? this.model : "";
    return {
      ...(agent ? { provider: agent } : {}),
      ...(model ? { model } : {}),
      ...(this.isolate && this.worktree ? { isolate: true } : {}),
    };
  }
}

/** Fields between the agent and the request. */
export function renderAgentChoices(choices, chosen, { escapeHtml }) {
  const offer = choices.offer(chosen);
  const { model } = choices.request(chosen);
  const option = (value, label) => `<option value="${escapeHtml(value)}" ${value === (model ?? "") ? "selected" : ""}>${escapeHtml(label)}</option>`;
  const standard = offer?.default_model ? t("Padrão ({0})", offer.default_model) : t("Padrão do agente");
  const models = offer?.models?.length
    ? `<label>${t("Modelo")}<select class="field" id="agent-model">${option("", standard)}${offer.models.map((name) => option(name, name)).join("")}</select></label>` : "";
  const place = (own, label) => `<button type="button" class="seg-option${choices.isolate === own ? " active" : ""}" data-agent-isolate="${own ? "1" : ""}" aria-pressed="${choices.isolate === own}">${label}</button>`;
  let folder = "";
  if (choices.worktree) {
    folder = `<div class="agent-place"><span>${t("Onde ele trabalha")}</span>
      <div class="seg full" role="group" aria-label="${t("Onde ele trabalha")}">${place(false, t("Pasta do projeto"))}${place(true, t("Worktree própria"))}</div>
      <p class="push-hint">${choices.isolate ? t("Cria uma branch e uma pasta novas a partir do último commit. O que ainda não tem commit fica fora.") : t("Ele mexe nos mesmos arquivos que estão abertos no computador.")}</p></div>`;
  }
  return `${models}${folder}`;
}
