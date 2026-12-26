// Skills, agents, commands and instructions of the project and of the user, on the phone. The phone
// never names a path: it sends back the id the computer gave, and the computer checks it again.

import { t } from "./i18n.js";

export const KINDS = ["skill", "agent", "command", "instructions", "mcp", "hook"];
const KIND_LABELS = {
  skill: "Skills",
  agent: t("Agentes"),
  command: t("Comandos"),
  instructions: t("Instruções"),
  mcp: "MCP",
  hook: "Hooks",
};
const KIND_HELP = {
  skill: t("Passo a passo que o agente carrega sozinho quando a tarefa pede."),
  agent: t("Ajudantes com um papel próprio, que o agente principal chama."),
  command: t("Pedidos prontos, que você chama com / no agente."),
  instructions: t("O que os agentes leem no começo de cada conversa."),
  mcp: t("Ferramentas externas dos agentes. Aqui só dá para ver; as senhas ficam escondidas."),
  hook: t("Programas que o agente roda sozinho em certos momentos. Aqui só dá para ver; as senhas ficam escondidas."),
};
const NEW_LABELS = {
  skill: t("Nova skill"),
  agent: t("Novo agente"),
  command: t("Novo comando"),
  instructions: t("Novas instruções"),
};
const AGENT_NAMES = { claude: "Claude Code", codex: "Codex", agy: "Antigravity", copilot: "GitHub Copilot", opencode: "OpenCode", qwen: "Qwen Code" };
const PROBLEMS = {
  broken_link: t("O atalho aponta para algo que não existe mais."),
  network_link: t("É um atalho para outro computador, e o Orbit não abre por segurança."),
  unreadable: t("Não deu para ler este arquivo."),
  invalid: t("O agente não entende este arquivo: há um erro no TOML."),
  no_name: t("Falta o nome (name) no começo do arquivo, então o agente o ignora."),
  no_description: t("Falta a descrição, e é por ela que o agente sabe quando usar."),
};
const ERRORS = {
  gone: t("Este item não está mais lá. A lista foi atualizada."),
  changed: t("O arquivo mudou no computador depois que você o abriu. Nada foi gravado."),
  exists: t("Já existe um item com este nome aqui."),
  name: t("Este nome não serve. Use letras ou números; alguns nomes são reservados."),
  description: t("Escreva uma descrição: é por ela que o agente sabe quando usar."),
  outside: t("Este item é um atalho para fora daqui. Abra no computador."),
  unsaved: t("Este arquivo está aberto no computador com alterações não salvas. Salve ou feche lá antes."),
  size: t("Arquivo grande demais para mudar pelo celular. Abra no computador."),
  binary: t("Este arquivo não é um texto que dê para mudar pelo celular."),
  trash: t("O computador não conseguiu mandar para a lixeira."),
  disk: t("O computador não conseguiu ler ou gravar o arquivo."),
  offline: t("Sem conexão. Tente de novo quando ela voltar."),
  dropped: t("A conexão caiu no meio. Confira a lista antes de tentar de novo."),
};
const MAX_DESCRIPTION = 160;

export function kindLabel(kind) {
  return KIND_LABELS[kind] ?? kind;
}

export function agentNames(ids) {
  return (ids ?? []).map((id) => AGENT_NAMES[id] ?? id).join(", ");
}

/** What the person reads for an error code; what the system said goes along. */
export function errorText({ code, detail }) {
  const text = Object.hasOwn(ERRORS, code) ? ERRORS[code] : t("O computador não conseguiu fazer isso.");
  return detail ? `${text} (${detail})` : text;
}

const shorten = (text, limit = MAX_DESCRIPTION) => {
  const letters = Array.from(String(text ?? ""));
  return letters.length <= limit ? letters.join("") : `${letters.slice(0, limit).join("").trimEnd()}…`;
};

/**
 * What the screen shows and what waits for the computer. `send` returns whether the message went out.
 */
export class PhoneLibrary {
  constructor({ send, fits = () => true }) {
    this.send = send;
    this.fits = fits;
    this.kind = "skill";
    this.clear();
  }

  /** Another project or computer. */
  clear() {
    this.workspace = null;
    /** `null` until the computer answers. */
    this.items = null;
    this.places = [];
    this.unreadable = [];
    this.truncated = false;
    this.loading = false;
    this.query = "";
    /** Item on the screen: `{ id, file, content, revision, loading, error }`. */
    this.open = null;
    /** Text being edited: `{ text, saving, error, leaving }`. */
    this.draft = null;
    /** New item: `{ scope, place, name, description, busy, error }`. */
    this.form = null;
    /** Item about to be deleted: `{ id, busy, error }`. */
    this.deleting = null;
  }

  load(workspace) {
    const id = String(workspace);
    if (this.workspace !== id) {
      this.clear();
      this.workspace = id;
    }
    this.loading = this.send({ type: "list_library", workspace_id: id });
    return this.loading;
  }

  /** A new connection: what was waiting for an answer will not get one. */
  resume() {
    if (this.workspace === null) return;
    if (this.form?.busy) Object.assign(this.form, { busy: false, error: { code: "dropped" } });
    if (this.deleting?.busy) Object.assign(this.deleting, { busy: false, error: { code: "dropped" } });
    // Saving twice is safe: the computer sees that the text is already there.
    if (this.draft?.saving) this.save(this.draft.text);
    else if (this.open?.loading) this.read(this.open.id, this.open.file);
    if (this.loading || this.items) this.load(this.workspace);
  }

  item(id) {
    return (this.items ?? []).find((item) => item.id === id) ?? null;
  }

  count(kind) {
    return (this.items ?? []).filter((item) => item.kind === kind).length;
  }

  /** Items of the chosen kind in `scope`, after the search. */
  shown(scope) {
    const words = this.query.toLowerCase().split(/\s+/).filter(Boolean);
    return (this.items ?? []).filter((item) => {
      if (item.kind !== this.kind || item.scope !== scope) return false;
      const text = `${item.name} ${item.description} ${agentNames(item.agents)}`.toLowerCase();
      return words.every((word) => text.includes(word));
    });
  }

  /** Where a new item of the chosen kind can go. */
  placesOf(scope) {
    return this.places.filter((place) => place.kind === this.kind && (!scope || place.scope === scope));
  }

  read(id, file = null) {
    this.open = { id, file, content: "", revision: "", loading: true, error: null };
    this.draft = null;
    const item = this.item(id);
    if (item && !item.opens) {
      this.open.loading = false;
      return;
    }
    if (!this.send({ type: "read_library_item", workspace_id: this.workspace, id, ...(file ? { file } : {}) })) {
      Object.assign(this.open, { loading: false, error: { code: "offline" } });
    }
  }

  close() {
    this.open = null;
    this.draft = null;
  }

  canEdit() {
    return Boolean(this.open && !this.open.loading && !this.open.error && this.open.revision);
  }

  edit() {
    if (this.canEdit()) this.draft = { text: this.open.content, saving: false, error: null, leaving: false };
  }

  /** Leaves the editor; with changes, it asks first. Returns whether it left. */
  leaveEdit(text, { sure = false } = {}) {
    if (!this.draft || this.draft.saving) return false;
    this.draft.text = text;
    if (!sure && text !== this.open.content) {
      this.draft.leaving = true;
      return false;
    }
    this.draft = null;
    return true;
  }

  save(text) {
    const { open, draft } = this;
    if (!open || !draft) return;
    Object.assign(draft, { text, saving: false, error: null, leaving: false });
    const message = {
      type: "save_library_item",
      workspace_id: this.workspace,
      id: open.id,
      ...(open.file ? { file: open.file } : {}),
      content: text,
      revision: open.revision,
    };
    if (!this.fits(message)) draft.error = { code: "size" };
    else if (this.send(message)) draft.saving = true;
    else draft.error = { code: "offline" };
  }

  startCreate() {
    const place = this.placesOf("project")[0] ?? this.placesOf()[0];
    if (place) this.form = { scope: place.scope, place: place.id, name: "", description: "", busy: false, error: null };
  }

  /** The other level, or another agent. */
  pickPlace({ scope, place }) {
    if (!this.form || this.form.busy) return;
    if (scope && scope !== this.form.scope) {
      this.form.scope = scope;
      this.form.place = this.placesOf(scope)[0]?.id ?? null;
    }
    if (place) this.form.place = place;
    this.form.error = null;
  }

  create({ name, description }) {
    const { form } = this;
    if (!form || form.busy) return;
    Object.assign(form, { name, description, error: null });
    if (!form.place) form.error = { code: "gone" };
    else if (this.send({ type: "create_library_item", workspace_id: this.workspace, place: form.place, name, description })) form.busy = true;
    else form.error = { code: "offline" };
  }

  askDelete(id) {
    if (this.item(id)?.deletes) this.deleting = { id, busy: false, error: null };
  }

  /** Once: a second tap does nothing. */
  remove() {
    const { deleting } = this;
    if (!deleting || deleting.busy) return;
    deleting.error = null;
    if (this.send({ type: "delete_library_item", workspace_id: this.workspace, id: deleting.id })) deleting.busy = true;
    else deleting.error = { code: "offline" };
  }

  onList(message) {
    this.items = Array.isArray(message.items) ? message.items : [];
    this.places = Array.isArray(message.places) ? message.places : [];
    this.unreadable = Array.isArray(message.unreadable) ? message.unreadable : [];
    this.truncated = Boolean(message.truncated);
    this.loading = false;
    if (this.form && !this.form.busy && !this.placesOf(this.form.scope).some((place) => place.id === this.form.place)) {
      this.form.place = this.placesOf(this.form.scope)[0]?.id ?? null;
    }
    // Someone deleted it on the computer. A text being edited stays, to be copied.
    if (this.open && !this.open.loading && !this.draft && !this.item(this.open.id)) this.close();
    if (this.deleting && !this.deleting.busy && !this.item(this.deleting.id)) this.deleting = null;
  }

  onText(message) {
    const { open, draft } = this;
    if (!open || open.id !== message.id || (open.file ?? null) !== (message.file ?? null)) return;
    // An older answer: the one of the save is on its way.
    if (draft && open.revision) return;
    Object.assign(open, {
      content: String(message.content ?? ""),
      revision: String(message.revision ?? ""),
      loading: false,
      settling: false,
      error: null,
    });
  }

  /** What the computer did. Returns what to tell the person: `saved`, `created`, `deleted` or null. */
  onDone({ op, id, error: code, detail }) {
    const error = code ? { code, detail } : null;
    if (op === "read") {
      if (this.open?.id === id && this.open.loading) Object.assign(this.open, { loading: false, error });
      return null;
    }
    if (op === "save") {
      if (!this.draft?.saving || this.open?.id !== id) return null;
      if (error) {
        Object.assign(this.draft, { saving: false, error });
        return null;
      }
      // The new revision comes next, with the text as it was saved.
      Object.assign(this.open, { content: this.draft.text, revision: "", settling: true });
      this.draft = null;
      return "saved";
    }
    if (op === "create") {
      if (!this.form?.busy) return null;
      if (error) {
        Object.assign(this.form, { busy: false, error });
        return null;
      }
      this.form = null;
      if (id) this.read(id);
      return "created";
    }
    if (op === "delete") {
      if (!this.deleting?.busy || this.deleting.id !== id) return null;
      if (error) {
        Object.assign(this.deleting, { busy: false, error });
        return null;
      }
      this.deleting = null;
      if (this.open?.id === id) this.close();
      return "deleted";
    }
    return null;
  }
}

function warningsOf(item) {
  const warnings = [];
  if (item.problem) warnings.push(PROBLEMS[item.problem] ?? PROBLEMS.unreadable);
  if (item.shadowed) {
    warnings.push(item.scope === "project"
      ? t("O Claude Code usa a do usuário, que tem o mesmo nome.")
      : t("Neste projeto, o Claude Code usa o do projeto, que tem o mesmo nome."));
  }
  return warnings;
}

function renderRow(item, { escapeHtml, icon }) {
  const warnings = warningsOf(item);
  const about = [agentNames(item.agents), item.off ? t("desligado") : "", item.link ? t("atalho") : ""].filter(Boolean).join(" · ");
  return `<button class="lib-row" data-lib="open" data-id="${escapeHtml(item.id)}">
    <span class="lib-main">
      <strong>${escapeHtml(item.name)}</strong>
      ${item.description ? `<span class="lib-desc">${escapeHtml(shorten(item.description))}</span>` : ""}
      <small>${escapeHtml(about)}</small>
      ${warnings.map((text) => `<small class="lib-warn">${escapeHtml(text)}</small>`).join("")}
    </span>
    <span class="saved-chevron">${icon("back", "icon-sm")}</span>
  </button>`;
}

/** The items by level: what the search changes on the screen. */
export function renderLibraryGroups(library, tools) {
  const empty = library.query.trim() ? t("Nada com essa busca.") : t("Nada aqui ainda.");
  return [["project", t("Neste projeto")], ["user", t("Em todos os seus projetos")]].map(([scope, title]) => {
    const items = library.shown(scope);
    return `<p class="label">${title}</p>
      <div class="list-group lib-group">${items.length ? items.map((item) => renderRow(item, tools)).join("") : `<p class="empty-note">${empty}</p>`}</div>`;
  }).join("");
}

function renderList(library, tools) {
  const { escapeHtml, icon, online } = tools;
  if (!library.items) {
    return `<section class="section"><div class="list-group"><p class="empty-note">${library.loading || online ? t("Lendo as pastas…") : t("Sem conexão")}</p></div></section>`;
  }
  const chips = KINDS.map((kind) => {
    const count = library.count(kind);
    const active = library.kind === kind;
    return `<button class="seg-option${active ? " active" : ""}" data-lib="kind" data-kind="${kind}" aria-pressed="${active}">${kindLabel(kind)}${count ? ` <small>${count}</small>` : ""}</button>`;
  }).join("");
  const canCreate = library.placesOf().length > 0;
  return `<section class="section">
    <div class="activity-bar lib-kinds" role="group" aria-label="${t("Tipo")}">${chips}</div>
    <p class="push-hint lib-help">${KIND_HELP[library.kind]}</p>
    <div class="git-commit-row lib-tools">
      <input id="library-search" class="field" type="search" enterkeyhint="search" placeholder="${t("Buscar…")}" aria-label="${t("Buscar por nome, descrição ou agente")}" value="${escapeHtml(library.query)}" autocomplete="off">
      ${canCreate ? `<button class="button primary" data-lib="new" aria-label="${NEW_LABELS[library.kind]}" ${online ? "" : "disabled"}>${t("+ Criar")}</button>` : ""}
      <button class="icon-button" data-lib="refresh" aria-label="${t("Atualizar")}">${icon("refresh", "icon-xs")}</button>
    </div>
    ${library.unreadable.map((path) => `<p class="lib-warn lib-help">${escapeHtml(t("Não deu para ler {0}: há um erro no arquivo.", path))}</p>`).join("")}
    <div id="library-groups">${renderLibraryGroups(library, tools)}</div>
    ${library.truncated ? `<p class="push-hint lib-help">${t("São itens demais para o celular: o resto aparece no computador.")}</p>` : ""}
  </section>`;
}

const head = (back, title, action = "", { escapeHtml }) => `<div class="diff-head">
    ${back}
    <span class="crumb-btn cur lib-title">${escapeHtml(title)}</span>
    ${action}
  </div>`;
const backTo = (action, label) => `<button class="crumb-btn lib-back" data-lib="${action}">${label}</button>`;
const alertOf = (error, { escapeHtml }) => (error ? `<p class="notice" role="alert">${escapeHtml(errorText(error))}</p>` : "");

function renderEditor(library, tools) {
  const { escapeHtml, online } = tools;
  const { open, draft } = library;
  const item = library.item(open.id);
  const changed = draft.error?.code === "changed" || draft.error?.code === "gone";
  return `<section class="section">
    ${head(backTo("edit-cancel", t("Cancelar")), open.file ?? item?.name ?? "", "", tools)}
    ${item?.scope === "user" ? `<p class="lib-warn lib-help">${t("Vale em todos os seus projetos.")}</p>` : ""}
    <form class="sheet-stack" id="library-edit-form">
      ${alertOf(draft.error, tools)}
      ${changed ? `<div class="decision-actions">
        <button type="button" class="button subtle" data-lib="copy">${t("Copiar o meu texto")}</button>
        <button type="button" class="button subtle" data-lib="reload" ${online && item ? "" : "disabled"}>${t("Abrir o atual")}</button>
      </div>` : ""}
      ${draft.leaving ? `<p class="lib-ask" role="alert">${t("Descartar o que você mudou?")}</p><div class="decision-actions">
        <button type="button" class="button danger-soft" data-lib="edit-drop">${t("Descartar")}</button>
        <button type="button" class="button subtle" data-lib="edit-keep">${t("Continuar editando")}</button>
      </div>` : ""}
      <textarea id="library-text" class="field prompt-field mono" rows="16" spellcheck="false" autocapitalize="off" autocorrect="off" aria-label="${t("Texto do arquivo")}" ${draft.saving ? "readonly" : ""}>
${escapeHtml(draft.text)}</textarea>
      <button type="submit" class="button primary wide" ${draft.saving || !online || changed ? "disabled" : ""}>${draft.saving ? t("Salvando…") : t("Salvar alterações")}</button>
    </form>
  </section>`;
}

function renderItem(library, tools) {
  const { escapeHtml, icon, online } = tools;
  const { open } = library;
  const item = library.item(open.id);
  const edit = library.canEdit()
    ? `<button class="text-button accent lib-action" data-lib="edit" ${online ? "" : "disabled"}>${t("Editar")}</button>` : "";
  const facts = item ? [
    [t("Quem usa"), agentNames(item.agents)],
    [t("Onde vale"), item.scope === "user" ? t("Em todos os seus projetos") : t("Neste projeto")],
    [t("Arquivo"), item.path],
    ...(item.link ? [[t("Atalho para"), item.link]] : []),
  ] : [];
  let text = "";
  if (open.loading) text = `<div class="list-group"><p class="empty-note">${t("Abrindo…")}</p></div>`;
  else if (open.error) text = alertOf(open.error, tools);
  else if (item?.outside) text = `<p class="push-hint lib-help">${ERRORS.outside}</p>`;
  else if (item?.opens) {
    text = `${open.revision || open.settling ? "" : `<p class="push-hint lib-help">${t("Arquivo grande: só o começo aparece aqui. Para mudar, abra no computador.")}</p>`}
      <pre class="note-card mono lib-text" tabindex="0">${escapeHtml(open.content) || t("(arquivo vazio)")}</pre>`;
  }
  const files = item && !open.file && item.files?.length ? `<p class="label">${t("Outros arquivos")}</p>
    <div class="list-group">${item.files.map((file) => `<button class="tree-row" data-lib="file" data-id="${escapeHtml(item.id)}" data-file="${escapeHtml(file)}">${icon("note", "icon-sm")}<span class="git-path-wrap"><span class="git-path-name">${escapeHtml(file)}</span></span><span class="saved-chevron">${icon("back", "icon-sm")}</span></button>`).join("")}</div>` : "";
  const back = open.file ? backTo("item", `← ${escapeHtml(item?.name ?? t("Voltar"))}`) : backTo("close", `← ${kindLabel(library.kind)}`);
  return `<section class="section">
    ${head(back, open.file ?? item?.name ?? "", edit, tools)}
    ${!open.file && item ? `${item.description ? `<p class="lib-about">${escapeHtml(item.description)}</p>` : ""}
      ${warningsOf(item).map((warning) => `<p class="lib-warn lib-help">${escapeHtml(warning)}</p>`).join("")}` : ""}
    ${text}
    ${files}
    ${!open.file && item ? `<dl class="lib-facts">${facts.map(([name, value]) => `<dt>${name}</dt><dd>${escapeHtml(value)}</dd>`).join("")}</dl>
      ${item.deletes ? `<button class="text-button danger" data-lib="delete" data-id="${escapeHtml(item.id)}" ${online ? "" : "disabled"}>${item.link ? t("Apagar o atalho") : t("Apagar")}</button>` : ""}` : ""}
  </section>`;
}

function renderForm(library, tools) {
  const { escapeHtml, online } = tools;
  const { form, kind } = library;
  const scopes = ["project", "user"].filter((scope) => library.placesOf(scope).length);
  const places = library.placesOf(form.scope);
  const place = places.find((item) => item.id === form.place);
  const described = kind === "skill" || kind === "agent";
  const option = (active, data, label) => `<button type="button" class="seg-option${active ? " active" : ""}" data-lib="place" ${data} aria-pressed="${active}">${label}</button>`;
  return `<section class="section">
    ${head(backTo("form-close", t("Cancelar")), NEW_LABELS[kind], "", tools)}
    <form class="sheet-stack" id="library-form">
      ${alertOf(form.error, tools)}
      <div><p class="label">${t("Onde vale")}</p>
        <div class="seg full" role="group" aria-label="${t("Onde vale")}">${scopes.map((scope) => option(scope === form.scope, `data-scope="${scope}"`, scope === "user" ? t("Todos os projetos") : t("Este projeto"))).join("")}</div></div>
      <div><p class="label">${t("Para quem")}</p>
        <div class="lib-places">${places.map((item) => option(item.id === form.place, `data-place="${escapeHtml(item.id)}"`, `<strong>${escapeHtml(agentNames(item.agents))}</strong><small class="mono">${escapeHtml(item.path)}</small>`)).join("")}</div></div>
      ${place?.single ? "" : `<label class="lib-field"><span class="label">${t("Nome")}</span>
        <input id="library-name" class="field" maxlength="80" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" placeholder="${t("Ex.: revisar PR")}" value="${escapeHtml(form.name)}" required></label>
      <label class="lib-field"><span class="label">${t("Descrição")}</span>
        <textarea id="library-description" class="field lib-short" rows="3" maxlength="1000" placeholder="${described ? t("O que faz e quando o agente deve usar") : t("O que este comando faz")}" ${described ? "required" : ""}>
${escapeHtml(form.description)}</textarea></label>`}
      <button type="submit" class="button primary wide" ${form.busy || !online || !place ? "disabled" : ""}>${form.busy ? t("Criando…") : t("Criar e abrir")}</button>
    </form>
  </section>`;
}

/** The whole tab. `tools`: `escapeHtml`, `icon` and whether the computer is connected. */
export function renderLibrary(library, tools) {
  if (library.form) return renderForm(library, tools);
  if (library.draft) return renderEditor(library, tools);
  if (library.open) return renderItem(library, tools);
  return renderList(library, tools);
}

/** What goes, from where and for whom, before anything is deleted. */
export function renderDeleteSheet(library, { escapeHtml, online }) {
  const { deleting } = library;
  const item = library.item(deleting.id);
  if (!item) return "";
  const lines = [
    item.link ? t("Sai só o atalho. O original fica onde está.")
      : item.files?.length ? t("A pasta inteira vai para a lixeira do computador, com os outros arquivos dela.")
        : t("Vai para a lixeira do computador."),
    item.scope === "user" ? t("Vale em todos os seus projetos, então sai de todos.") : "",
    t("Quem usa: {0}.", agentNames(item.agents)),
  ].filter(Boolean);
  return `<div class="sheet-grabber"></div>
    <div class="sheet-head"><h3>${escapeHtml(t("Apagar {0}?", item.name))}</h3></div>
    <div class="sheet-stack">
      ${alertOf(deleting.error, { escapeHtml })}
      ${lines.map((line) => `<p class="lib-line">${escapeHtml(line)}</p>`).join("")}
      <p class="push-hint mono lib-path">${escapeHtml(item.path)}</p>
      <div class="decision-actions">
        <button class="button subtle" data-action="sheet-close">${t("Cancelar")}</button>
        <button class="button danger-soft" data-lib="delete-now" ${deleting.busy || !online ? "disabled" : ""}>${deleting.busy ? t("Apagando…") : t("Apagar")}</button>
      </div>
    </div>`;
}
