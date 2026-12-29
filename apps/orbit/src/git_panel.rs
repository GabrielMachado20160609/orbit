//! Painel Git: status do repositorio da sessao ativa, diff do arquivo selecionado,
//! preparar/tirar do indice, commit, branches e worktrees.
//!
//! Todas as chamadas ao `git` do sistema rodam numa thread propria por pedido; a UI so recebe
//! o resultado por mensagem. Cada leitura carrega uma geracao, e respostas atrasadas de uma
//! geracao antiga sao descartadas, entao atualizar rapido nunca mostra dados velhos.

use std::path::{Path, PathBuf};

use iced::keyboard::key::Named;
use iced::keyboard::Key;
use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, pick_list, row, scrollable, text,
    text_editor, text_input, tooltip, vertical_rule, Column,
};
use iced::{alignment, Alignment, Background, Border, Color, Element, Font, Length, Task, Theme};
use orbit_core::git::{
    self, ChangeKind, DiffLineKind, DiffSide, FileDiff, GitError, LocalBranch, PathClass,
    RepoStatus, ScopeFiles, StatusEntry, Worktree,
};
use orbit_core::secrets::{StagedSecret, MAX_STAGED_SECRETS};

use crate::diff_comments::{self, DiffComments, OnDiff};
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Intervalo da atualizacao automatica enquanto o painel esta aberto.
pub const REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(4);
/// Linhas de diff desenhadas; o resto fica para um editor ou terminal.
pub const MAX_RENDERED_DIFF_LINES: usize = 3_000;

/// Arquivo selecionado e qual versao dele comparar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub path: String,
    pub orig_path: Option<String>,
    pub side: DiffSide,
}

impl Selection {
    fn for_entry(entry: &StatusEntry, side: DiffSide) -> Self {
        Self {
            path: entry.path.clone(),
            // A origem so ajuda o `git diff --cached` a casar a renomeacao preparada.
            orig_path: if side == DiffSide::Staged {
                entry.orig_path.clone()
            } else {
                None
            },
            side,
        }
    }
}

/// Grupo de arquivos na lista, na ordem em que aparecem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Conflicts,
    Staged,
    Unstaged,
    Untracked,
}

impl Group {
    pub const ALL: [Group; 4] = [
        Group::Conflicts,
        Group::Staged,
        Group::Unstaged,
        Group::Untracked,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Conflicts => "Conflitos",
            Group::Staged => "Preparadas",
            Group::Unstaged => "Alterações",
            Group::Untracked => "Não rastreados",
        }
    }

    /// Lado do diff mostrado ao clicar num arquivo do grupo.
    pub fn side(self) -> DiffSide {
        match self {
            Group::Staged => DiffSide::Staged,
            Group::Untracked => DiffSide::Untracked,
            Group::Conflicts | Group::Unstaged => DiffSide::Unstaged,
        }
    }

    /// Tipo de mudanca exibido na letra do arquivo dentro do grupo.
    pub fn kind(self, entry: &StatusEntry) -> Option<ChangeKind> {
        match self {
            Group::Conflicts => Some(ChangeKind::Unmerged),
            Group::Staged => entry.index,
            Group::Unstaged | Group::Untracked => entry.worktree,
        }
    }

    pub fn entries(self, status: &RepoStatus) -> Vec<&StatusEntry> {
        match self {
            Group::Conflicts => status.conflicted().collect(),
            Group::Staged => status.staged().collect(),
            Group::Unstaged => status.unstaged().collect(),
            Group::Untracked => status.untracked().collect(),
        }
    }
}

/// Primeira selecao disponivel, na ordem dos grupos.
pub fn first_selection(status: &RepoStatus) -> Option<Selection> {
    Group::ALL.iter().find_map(|group| {
        group
            .entries(status)
            .first()
            .map(|e| Selection::for_entry(e, group.side()))
    })
}

/// Mantem a selecao quando o arquivo continua no mesmo lado; senao cai na primeira.
pub fn reconcile_selection(status: &RepoStatus, current: Option<&Selection>) -> Option<Selection> {
    if let Some(sel) = current {
        let still_there = Group::ALL.iter().any(|group| {
            group.side() == sel.side && group.entries(status).iter().any(|e| e.path == sel.path)
        });
        if still_there {
            return Some(sel.clone());
        }
    }
    first_selection(status)
}

/// Divide `a/b/c.rs` em (`c.rs`, `a/b`) para a lista.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (name, dir),
        None => (path, ""),
    }
}

/// O que a lista e o diff comparam. `Changes` e a visao por grupos de sempre.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    Changes,
    /// So o que esta preparado (`git diff --cached`).
    Staged,
    /// Tudo o que ainda nao foi commitado (`git diff HEAD`), mais os nao rastreados.
    Uncommitted,
    /// A branch atual inteira contra a base (`git diff <base>...HEAD`).
    AgainstBase(String),
}

impl Scope {
    /// Escopos cuja lista vem de `git diff --name-status`, e nao do status.
    pub fn lists_from_diff(&self) -> bool {
        matches!(self, Scope::Uncommitted | Scope::AgainstBase(_))
    }

    /// Lado do diff dos arquivos listados por `git diff --name-status`.
    fn diff_side(&self) -> Option<DiffSide> {
        match self {
            Scope::Uncommitted => Some(DiffSide::Uncommitted),
            Scope::AgainstBase(base) => Some(DiffSide::AgainstBase(base.clone())),
            Scope::Changes | Scope::Staged => None,
        }
    }

    /// Titulo da secao da lista nos escopos que nao usam os grupos.
    pub fn title(&self) -> String {
        match self {
            Scope::Changes => tr("Alterações").to_string(),
            Scope::Staged => tr("Preparadas").to_string(),
            Scope::Uncommitted => tr("Não commitadas").to_string(),
            Scope::AgainstBase(base) => trf("Contra {base}", &[("base", &base)]),
        }
    }

    /// Texto quando o escopo nao tem arquivos.
    pub fn empty_text(&self) -> String {
        match self {
            Scope::Changes | Scope::Uncommitted => tr("Nada para commitar").to_string(),
            Scope::Staged => tr("Nada preparado").to_string(),
            Scope::AgainstBase(base) => trf("Sem diferenças contra {base}", &[("base", &base)]),
        }
    }
}

/// Linha da lista nos escopos sem grupos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeRow {
    pub sel: Selection,
    pub kind: Option<ChangeKind>,
}

/// Arquivos listados num escopo sem grupos. `files` e a leitura de `git diff --name-status`
/// para `Uncommitted` e `AgainstBase`; os nao rastreados entram em "Nao commitadas" porque
/// `git diff HEAD` nao os mostra.
pub fn scope_rows(scope: &Scope, status: &RepoStatus, files: Option<&ScopeFiles>) -> Vec<ScopeRow> {
    match scope {
        Scope::Changes => Vec::new(),
        Scope::Staged => status
            .staged()
            .map(|entry| ScopeRow {
                sel: Selection::for_entry(entry, DiffSide::Staged),
                kind: entry.index,
            })
            .collect(),
        Scope::Uncommitted | Scope::AgainstBase(_) => {
            let side = scope.diff_side().unwrap_or(DiffSide::Uncommitted);
            let mut rows: Vec<ScopeRow> = files
                .map(|f| f.files.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|file| ScopeRow {
                    sel: Selection {
                        path: file.path.clone(),
                        orig_path: file.orig_path.clone(),
                        side: side.clone(),
                    },
                    kind: Some(file.kind),
                })
                .collect();
            if *scope == Scope::Uncommitted && files.is_some() {
                rows.extend(status.untracked().map(|entry| ScopeRow {
                    sel: Selection::for_entry(entry, DiffSide::Untracked),
                    kind: Some(ChangeKind::Untracked),
                }));
            }
            rows
        }
    }
}

/// Mantem a selecao se ela continua na lista do escopo; senao cai no primeiro arquivo.
pub fn reconcile_rows(rows: &[ScopeRow], current: Option<&Selection>) -> Option<Selection> {
    if let Some(sel) = current {
        if rows.iter().any(|row| &row.sel == sel) {
            return Some(sel.clone());
        }
    }
    rows.first().map(|row| row.sel.clone())
}

/// Arquivos de um grupo depois do filtro: codigo no topo e testes/gerados a parte.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GroupListing<'a> {
    pub main: Vec<&'a StatusEntry>,
    /// Testes e gerados, mostrados sob a linha "Testes e gerados (N)".
    pub folded: Vec<&'a StatusEntry>,
}

impl GroupListing<'_> {
    pub fn len(&self) -> usize {
        self.main.len() + self.folded.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// O caminho (ou a origem de uma renomeacao) contem o filtro, sem diferenciar maiusculas.
pub fn matches_filter(entry: &StatusEntry, filter: &str) -> bool {
    let needle = filter.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    std::iter::once(&entry.path)
        .chain(entry.orig_path.as_ref())
        .any(|path| path.to_lowercase().contains(&needle))
}

/// Separa os arquivos de um grupo. Com `collapse` desligado tudo fica em `main`. O filtro vale
/// para os dois lados, entao tambem encontra arquivos recolhidos.
pub fn list_group<'a>(
    entries: Vec<&'a StatusEntry>,
    collapse: bool,
    filter: &str,
) -> GroupListing<'a> {
    let mut listing = GroupListing::default();
    for entry in entries {
        if !matches_filter(entry, filter) {
            continue;
        }
        if collapse && git::classify_path(&entry.path) != PathClass::Code {
            listing.folded.push(entry);
        } else {
            listing.main.push(entry);
        }
    }
    listing
}

/// Operacao que altera o repositorio; roda uma por vez.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Stage(Vec<String>),
    /// `git add -u`: alteracoes de arquivos rastreados.
    StageTracked,
    Unstage(Vec<String>),
    UnstageAll,
    /// Confere as linhas preparadas atrás de segredos e, se nada aparecer, faz o commit.
    Commit(String),
    /// Commit depois do aviso de segredo, sem conferir de novo.
    CommitAnyway(String),
    /// Troca para uma branch local existente.
    Switch(String),
    /// Cria uma branch a partir do HEAD e troca para ela.
    CreateBranch(String),
    /// Cria uma worktree nova, com branch nova, na pasta indicada.
    AddWorktree {
        branch: String,
        path: PathBuf,
    },
    RemoveWorktree(PathBuf),
    /// Joga fora as alteracoes de um arquivo: volta um rastreado para a versao do indice ou
    /// apaga um nao rastreado.
    Discard {
        path: String,
        untracked: bool,
    },
}

/// Resultado de uma [`Op`] bem-sucedida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpOutcome {
    Changed,
    Committed(String),
    /// O commit não foi feito: estas linhas preparadas parecem ter segredos.
    SecretsFound(Vec<StagedSecret>),
    Switched(String),
    WorktreeAdded(PathBuf),
    WorktreeRemoved,
    Discarded(String),
}

impl OpOutcome {
    /// Texto do aviso verde mostrado depois da operacao, quando ha algo a dizer.
    pub fn notice(&self) -> Option<String> {
        match self {
            OpOutcome::Changed | OpOutcome::SecretsFound(_) => None,
            OpOutcome::Committed(oid) => Some(trf("Commit {oid} criado", &[("oid", &oid)])),
            OpOutcome::Switched(name) => Some(trf("Agora em {name}", &[("name", &name)])),
            OpOutcome::WorktreeAdded(path) => Some(trf(
                "Worktree criada em {path}",
                &[("path", &path.display())],
            )),
            OpOutcome::WorktreeRemoved => Some(tr("Worktree removida").to_string()),
            OpOutcome::Discarded(path) => Some(trf(
                "Alterações descartadas em {dir}",
                &[("dir", &split_path(path).0)],
            )),
        }
    }
}

/// O que o corpo do painel mostra.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Changes,
    Branches,
}

/// Branches locais e worktrees, lidas juntas.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BranchData {
    pub branches: Vec<LocalBranch>,
    pub worktrees: Vec<Worktree>,
    /// Indice em `worktrees` da arvore aberta no painel.
    pub here: Option<usize>,
}

/// Aviso curto mostrado sob o cabecalho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub is_error: bool,
}

/// Caminhos a tirar do indice para uma entrada preparada (a origem de uma renomeacao junto).
pub fn unstage_paths(entry: &StatusEntry) -> Vec<String> {
    let mut paths = vec![entry.path.clone()];
    if let Some(orig) = &entry.orig_path {
        paths.push(orig.clone());
    }
    paths
}

/// O botao de commit so aparece ativo com algo preparado, mensagem e nada em andamento.
pub fn can_commit(status: &RepoStatus, message: &str, busy: bool) -> bool {
    !busy && status.staged().next().is_some() && git::normalize_commit_message(message).is_some()
}

#[derive(Debug, Clone)]
pub enum Msg {
    Close,
    Noop,
    Refresh,
    Tick,
    StatusLoaded(u64, Result<(PathBuf, RepoStatus), GitError>),
    Select(Selection),
    DiffLoaded(u64, Selection, Result<FileDiff, GitError>),
    Run(Op),
    OpDone(Result<OpOutcome, GitError>),
    MessageAction(text_editor::Action),
    Commit,
    /// "Commitar mesmo assim" no aviso de segredo.
    CommitAnyway,
    /// "Revisar" no aviso de segredo: abre o diff preparado do arquivo e fecha o aviso.
    ReviewSecrets,
    ShowView(View),
    BranchesLoaded(u64, Result<BranchData, GitError>),
    NewBranchInput(String),
    /// Cria a branch digitada e troca para ela.
    CreateBranch,
    /// Cria uma worktree com a branch digitada, ao lado do repositorio.
    CreateWorktree,
    /// Primeiro clique em "Remover": pede confirmacao.
    ArmRemove(PathBuf),
    /// Abre uma aba de terminal na pasta; tratado pelo app.
    OpenTerminal(PathBuf),
    /// Abre a tela com o PR e os testes de cada worktree.
    Worktrees,
    /// Comentarios nas linhas do diff; tratado pelo app, que conhece os agentes.
    Comment(diff_comments::Msg),
    /// Aprova o arquivo em revisao (prepara) e passa para o proximo.
    Approve(Selection),
    /// Primeiro clique em "Descartar": pede confirmacao.
    ArmDiscard(Selection),
    /// Segundo clique: descarta e passa para o proximo.
    Discard(Selection),
    /// Tira do indice o arquivo em revisao e passa para o proximo.
    Unapprove(Selection),
    /// Troca o escopo da comparacao (seletor no topo do diff).
    SetScope(Scope),
    /// Bases oferecidas em "Contra <branch>".
    BasesLoaded(u64, Vec<String>),
    /// Arquivos de um escopo lido por `git diff --name-status`.
    ScopeFilesLoaded(u64, Scope, Result<ScopeFiles, GitError>),
    /// Texto do filtro rapido de caminhos.
    FilterInput(String),
    /// Liga ou desliga o agrupamento de testes e gerados; o app salva em `config.toml`.
    ToggleCollapseGenerated,
    /// Abre ou fecha a linha "Testes e gerados" de um grupo.
    ToggleFold(Group),
    /// Envia as mudanças do escopo atual para revisão pelo agente; tratado pelo app.
    ReviewChangesWithAgent,
    /// Pede ao agente para gerar testes cobrindo o diff do escopo atual; tratado pelo app.
    GenerateTestsForDiff,
}

/// Commits what is staged and reports it to the activity recorder.
fn commit_and_record(
    root: &std::path::Path,
    message: &str,
    activity: &orbit_host::activity::ActivityHandle,
) -> Result<OpOutcome, GitError> {
    let oid = git::commit(root, message)?;
    activity.record_commit(Some((root.to_path_buf(), oid.clone())));
    Ok(OpOutcome::Committed(oid))
}

#[derive(Debug, Default)]
pub struct GitPanel {
    /// Where commits made here are reported.
    pub activity: orbit_host::activity::ActivityHandle,
    open: bool,
    /// Pasta de partida (cwd da sessao ativa ou raiz do workspace).
    cwd: Option<PathBuf>,
    root: Option<PathBuf>,
    status: Option<Result<RepoStatus, GitError>>,
    status_loading: bool,
    status_generation: u64,
    selected: Option<Selection>,
    /// File (absolute path) to select once the status arrives, from "Abrir diff".
    pending_focus: Option<PathBuf>,
    diff: Option<Result<FileDiff, GitError>>,
    diff_loading: bool,
    diff_generation: u64,
    /// Mensagem de commit; sobrevive a fechar e reabrir o painel.
    message: text_editor::Content,
    /// Uma operacao de escrita (stage, unstage, commit) esta em andamento.
    busy: bool,
    notice: Option<Notice>,
    view: View,
    branches: Option<Result<BranchData, GitError>>,
    branches_loading: bool,
    branches_generation: u64,
    /// Nome digitado para a nova branch ou worktree.
    new_branch: String,
    /// Worktree aguardando o segundo clique em "Remover".
    confirm_remove: Option<PathBuf>,
    /// Arquivo aguardando o segundo clique em "Descartar".
    confirm_discard: Option<Selection>,
    /// Proximo arquivo a selecionar depois de aprovar ou descartar o atual.
    pending_next: Option<Selection>,
    /// Linhas preparadas com cara de segredo encontradas no ultimo Commit.
    secret_warning: Option<Vec<StagedSecret>>,
    /// Escopo da comparacao.
    scope: Scope,
    /// Bases para "Contra <branch>", da mais provavel para a menos.
    bases: Vec<String>,
    /// Raiz e branch para as quais `bases` foi lida; muda e a lista e relida.
    bases_key: Option<(PathBuf, Option<String>)>,
    bases_generation: u64,
    /// Arquivos do escopo atual quando ele vem de `git diff --name-status`.
    scope_files: Option<Result<ScopeFiles, GitError>>,
    scope_generation: u64,
    /// Testes e gerados ficam sob uma linha recolhida (espelha `config.toml`).
    collapse_generated: bool,
    /// Grupos com a linha "Testes e gerados" aberta.
    unfolded: Vec<Group>,
    /// Filtro rapido de caminhos.
    filter: String,
}

impl GitPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Valor salvo em `config.toml`; o app passa antes de abrir.
    pub fn set_collapse_generated(&mut self, on: bool) {
        self.collapse_generated = on;
    }

    /// Abre o painel para a pasta `cwd` e dispara a primeira leitura.
    pub fn open(&mut self, cwd: Option<PathBuf>) -> Task<Msg> {
        if self.cwd != cwd {
            self.root = None;
            self.status = None;
            self.selected = None;
            self.diff = None;
            self.notice = None;
            self.branches = None;
            self.new_branch.clear();
            self.scope = Scope::Changes;
            self.scope_files = None;
            self.bases.clear();
            self.bases_key = None;
        }
        self.open = true;
        self.cwd = cwd;
        self.confirm_remove = None;
        self.confirm_discard = None;
        let status = self.load_status();
        if self.view == View::Branches {
            Task::batch([status, self.load_branches()])
        } else {
            status
        }
    }

    /// Opens the panel on the changes view with `file` selected once the status loads.
    pub fn open_at(&mut self, cwd: Option<PathBuf>, file: PathBuf) -> Task<Msg> {
        self.view = View::Changes;
        if self.scope != Scope::Changes {
            self.scope = Scope::Changes;
            self.scope_files = None;
            self.selected = None;
            self.diff = None;
            self.diff_generation += 1;
            self.diff_loading = false;
        }
        self.pending_focus = Some(file);
        self.open(cwd)
    }

    pub fn close(&mut self) {
        self.open = false;
        // Invalida respostas em voo.
        self.status_generation += 1;
        self.diff_generation += 1;
        self.branches_generation += 1;
        self.scope_generation += 1;
        self.bases_generation += 1;
        self.status_loading = false;
        self.diff_loading = false;
        self.branches_loading = false;
        self.confirm_remove = None;
        self.confirm_discard = None;
        self.pending_next = None;
    }

    pub fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Close => {
                self.close();
                Task::none()
            }
            Msg::Noop => Task::none(),
            Msg::Refresh => {
                self.bases_key = None;
                let status = self.load_status();
                if self.view == View::Branches {
                    Task::batch([status, self.load_branches()])
                } else {
                    status
                }
            }
            Msg::Tick => {
                if !self.open || self.busy {
                    return Task::none();
                }
                let mut tasks = Vec::new();
                if !self.status_loading && !self.diff_loading {
                    tasks.push(self.load_status());
                }
                if self.view == View::Branches && !self.branches_loading {
                    tasks.push(self.load_branches());
                }
                Task::batch(tasks)
            }
            Msg::ShowView(view) => {
                self.view = view;
                self.confirm_remove = None;
                self.confirm_discard = None;
                if view == View::Branches && self.open {
                    self.load_branches()
                } else {
                    Task::none()
                }
            }
            Msg::BranchesLoaded(generation, result) => {
                if generation != self.branches_generation || !self.open {
                    return Task::none();
                }
                self.branches_loading = false;
                if self.branches.as_ref() != Some(&result) {
                    self.branches = Some(result);
                }
                Task::none()
            }
            Msg::NewBranchInput(value) => {
                self.new_branch = value;
                Task::none()
            }
            Msg::CreateBranch => {
                let name = self.new_branch.trim().to_string();
                if name.is_empty() {
                    return Task::none();
                }
                self.run_op(Op::CreateBranch(name))
            }
            Msg::CreateWorktree => {
                let name = self.new_branch.trim().to_string();
                let Some(root) = self.root.clone() else {
                    return Task::none();
                };
                if name.is_empty() {
                    return Task::none();
                }
                let path = git::suggested_worktree_path(&root, &name);
                self.run_op(Op::AddWorktree { branch: name, path })
            }
            Msg::ArmRemove(path) => {
                self.confirm_remove = Some(path);
                Task::none()
            }
            // O app abre a aba antes de chegar aqui.
            Msg::OpenTerminal(_)
            | Msg::Worktrees
            | Msg::Comment(_)
            | Msg::ReviewChangesWithAgent
            | Msg::GenerateTestsForDiff => Task::none(),
            Msg::StatusLoaded(generation, result) => {
                if generation != self.status_generation || !self.open {
                    return Task::none();
                }
                self.status_loading = false;
                match result {
                    Ok((root, status)) => {
                        // `open_at` volta ao escopo Alteracoes, entao o foco so vale nele.
                        let hint = self
                            .pending_focus
                            .take()
                            .and_then(|file| selection_for_file(&status, &root, &file))
                            .or_else(|| self.pending_next.take());
                        let next = match &self.scope {
                            Scope::Changes => match hint {
                                Some(hint) if is_listed(&status, &hint) => Some(hint),
                                _ => reconcile_selection(&status, self.selected.as_ref()),
                            },
                            Scope::Staged => {
                                let rows = scope_rows(&Scope::Staged, &status, None);
                                match hint {
                                    Some(hint) if rows.iter().any(|r| r.sel == hint) => Some(hint),
                                    _ => reconcile_rows(&rows, self.selected.as_ref()),
                                }
                            }
                            // A lista desses escopos chega com a leitura do diff.
                            Scope::Uncommitted | Scope::AgainstBase(_) => self.selected.clone(),
                        };
                        let key = (root.clone(), status.branch.head.clone());
                        self.root = Some(root);
                        self.status = Some(Ok(status));
                        let mut tasks = Vec::new();
                        if self.bases_key.as_ref() != Some(&key) {
                            self.bases_key = Some(key);
                            tasks.push(self.load_bases());
                        }
                        if self.scope.lists_from_diff() {
                            tasks.push(self.load_scope_files());
                        } else {
                            tasks.push(match next {
                                Some(sel) => self.load_diff(sel),
                                None => {
                                    self.selected = None;
                                    self.diff = None;
                                    Task::none()
                                }
                            });
                        }
                        Task::batch(tasks)
                    }
                    Err(err) => {
                        self.root = None;
                        self.status = Some(Err(err));
                        self.selected = None;
                        self.diff = None;
                        Task::none()
                    }
                }
            }
            Msg::Select(sel) => {
                self.confirm_discard = None;
                self.load_diff(sel)
            }
            Msg::SetScope(scope) => {
                if scope == self.scope {
                    return Task::none();
                }
                self.scope = scope;
                self.scope_files = None;
                self.confirm_discard = None;
                self.pending_next = None;
                self.selected = None;
                self.diff = None;
                // Respostas de diff do escopo anterior nao valem mais.
                self.diff_generation += 1;
                self.diff_loading = false;
                if self.scope.lists_from_diff() {
                    return self.load_scope_files();
                }
                let next = match &self.status {
                    Some(Ok(status)) => match &self.scope {
                        Scope::Changes => first_selection(status),
                        other => reconcile_rows(&scope_rows(other, status, None), None),
                    },
                    _ => None,
                };
                next.map_or_else(Task::none, |sel| self.load_diff(sel))
            }
            Msg::BasesLoaded(generation, bases) => {
                if generation == self.bases_generation {
                    self.bases = bases;
                }
                Task::none()
            }
            Msg::ScopeFilesLoaded(generation, scope, result) => {
                if generation != self.scope_generation || scope != self.scope || !self.open {
                    return Task::none();
                }
                let changed = self.scope_files.as_ref() != Some(&result);
                if changed {
                    self.scope_files = Some(result);
                }
                let next = match (&self.status, &self.scope_files) {
                    (Some(Ok(status)), Some(Ok(files))) => reconcile_rows(
                        &scope_rows(&self.scope, status, Some(files)),
                        self.selected.as_ref(),
                    ),
                    _ => None,
                };
                match next {
                    // A mesma selecao so recarrega o diff quando a lista mudou.
                    Some(sel) if changed || self.selected.as_ref() != Some(&sel) => {
                        self.load_diff(sel)
                    }
                    Some(_) => Task::none(),
                    None => {
                        self.selected = None;
                        self.diff = None;
                        Task::none()
                    }
                }
            }
            Msg::FilterInput(value) => {
                self.filter = value;
                Task::none()
            }
            Msg::ToggleCollapseGenerated => {
                self.collapse_generated = !self.collapse_generated;
                Task::none()
            }
            Msg::ToggleFold(group) => {
                if let Some(index) = self.unfolded.iter().position(|g| *g == group) {
                    self.unfolded.remove(index);
                } else {
                    self.unfolded.push(group);
                }
                Task::none()
            }
            Msg::Approve(sel) => {
                let next = self.next_after(&sel);
                let task = self.run_op(Op::Stage(vec![sel.path]));
                if self.busy {
                    self.pending_next = next;
                }
                task
            }
            Msg::Unapprove(sel) => {
                let paths = match &self.status {
                    Some(Ok(status)) => status
                        .find(&sel.path)
                        .map(unstage_paths)
                        .unwrap_or_else(|| vec![sel.path.clone()]),
                    _ => vec![sel.path.clone()],
                };
                let next = self.next_after(&sel);
                let task = self.run_op(Op::Unstage(paths));
                if self.busy {
                    self.pending_next = next;
                }
                task
            }
            Msg::ArmDiscard(sel) => {
                self.confirm_discard = Some(sel);
                Task::none()
            }
            Msg::Discard(sel) => {
                if self.confirm_discard.as_ref() != Some(&sel) || !can_discard(&sel) {
                    return Task::none();
                }
                let next = self.next_after(&sel);
                let untracked = sel.side == DiffSide::Untracked;
                let task = self.run_op(Op::Discard {
                    path: sel.path,
                    untracked,
                });
                if self.busy {
                    self.pending_next = next;
                }
                task
            }
            Msg::Run(op) => self.run_op(op),
            Msg::Commit => {
                let ready = matches!(
                    &self.status,
                    Some(Ok(status)) if can_commit(status, &self.message.text(), self.busy)
                );
                if ready {
                    self.run_op(Op::Commit(self.message.text()))
                } else {
                    Task::none()
                }
            }
            Msg::CommitAnyway => {
                let ready = self.secret_warning.is_some()
                    && matches!(
                        &self.status,
                        Some(Ok(status)) if can_commit(status, &self.message.text(), self.busy)
                    );
                if ready {
                    self.run_op(Op::CommitAnyway(self.message.text()))
                } else {
                    Task::none()
                }
            }
            Msg::ReviewSecrets => {
                let Some(first) = self
                    .secret_warning
                    .take()
                    .and_then(|w| w.into_iter().next())
                else {
                    return Task::none();
                };
                self.confirm_discard = None;
                self.load_diff(secret_selection(&first))
            }
            Msg::MessageAction(action) => {
                self.message.perform(action);
                Task::none()
            }
            Msg::OpDone(result) => {
                self.busy = false;
                self.confirm_remove = None;
                self.confirm_discard = None;
                if result.is_err() {
                    self.pending_next = None;
                }
                if !matches!(result, Ok(OpOutcome::SecretsFound(_))) {
                    self.secret_warning = None;
                }
                match result {
                    Ok(OpOutcome::SecretsFound(found)) => {
                        self.secret_warning = Some(found);
                    }
                    Ok(outcome) => {
                        match &outcome {
                            OpOutcome::Committed(_) => {
                                self.message = text_editor::Content::new();
                            }
                            OpOutcome::Switched(_) | OpOutcome::WorktreeAdded(_) => {
                                self.new_branch.clear();
                            }
                            OpOutcome::Changed
                            | OpOutcome::SecretsFound(_)
                            | OpOutcome::WorktreeRemoved
                            | OpOutcome::Discarded(_) => {}
                        }
                        self.notice = outcome.notice().map(|text| Notice {
                            text,
                            is_error: false,
                        });
                    }
                    Err(err) => {
                        self.notice = Some(Notice {
                            text: err.to_string(),
                            is_error: true,
                        });
                    }
                }
                if !self.open {
                    return Task::none();
                }
                let status = self.load_status();
                if self.view == View::Branches {
                    Task::batch([status, self.load_branches()])
                } else {
                    status
                }
            }
            Msg::DiffLoaded(generation, sel, result) => {
                if generation != self.diff_generation {
                    return Task::none();
                }
                // Mesmo sem a selecao, a leitura acabou: senao a atualizacao automatica, que
                // espera por ela, parava ate a pessoa escolher outro arquivo.
                self.diff_loading = false;
                if self.selected.as_ref() != Some(&sel) {
                    return Task::none();
                }
                // Evita redesenhar quando nada mudou numa atualizacao automatica.
                if self.diff.as_ref() != Some(&result) {
                    self.diff = Some(result);
                }
                Task::none()
            }
        }
    }

    fn run_op(&mut self, op: Op) -> Task<Msg> {
        if self.busy {
            return Task::none();
        }
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        let has_head = matches!(&self.status, Some(Ok(s)) if s.branch.oid.is_some());
        self.busy = true;
        self.notice = None;
        let activity = self.activity.clone();
        Task::perform(
            run_blocking(move || match op {
                Op::Stage(paths) => git::stage(&root, &paths).map(|_| OpOutcome::Changed),
                Op::StageTracked => git::stage_tracked(&root).map(|_| OpOutcome::Changed),
                Op::Unstage(paths) => {
                    git::unstage(&root, &paths, has_head).map(|_| OpOutcome::Changed)
                }
                Op::UnstageAll => git::unstage_all(&root, has_head).map(|_| OpOutcome::Changed),
                Op::Commit(message) => match git::staged_secrets(&root) {
                    // Se a conferencia falhar, o commit segue: ela nunca deve travar o trabalho.
                    Ok(found) if !found.is_empty() => Ok(OpOutcome::SecretsFound(found)),
                    _ => commit_and_record(&root, &message, &activity),
                },
                Op::CommitAnyway(message) => commit_and_record(&root, &message, &activity),
                Op::Switch(name) => {
                    git::switch_branch(&root, &name).map(|_| OpOutcome::Switched(name))
                }
                Op::CreateBranch(name) => git::create_branch(&root, &name).map(OpOutcome::Switched),
                Op::AddWorktree { branch, path } => {
                    git::add_worktree(&root, &path, &branch).map(|_| OpOutcome::WorktreeAdded(path))
                }
                Op::RemoveWorktree(path) => {
                    git::remove_worktree(&root, &path).map(|_| OpOutcome::WorktreeRemoved)
                }
                Op::Discard { path, untracked } => {
                    let paths = vec![path.clone()];
                    let result = if untracked {
                        git::discard_untracked(&root, &paths)
                    } else {
                        git::discard_tracked(&root, &paths)
                    };
                    result.map(|_| OpOutcome::Discarded(path))
                }
            }),
            |result| {
                Msg::OpDone(
                    result.unwrap_or_else(|| {
                        Err(GitError::Failed(tr("Operação interrompida").into()))
                    }),
                )
            },
        )
    }

    fn load_status(&mut self) -> Task<Msg> {
        let Some(cwd) = self.cwd.clone() else {
            self.status = Some(Err(GitError::NotARepository));
            return Task::none();
        };
        self.status_generation += 1;
        self.status_loading = true;
        let generation = self.status_generation;
        Task::perform(
            run_blocking(move || {
                let root = git::discover_root(&cwd)?;
                let status = git::read_status(&root)?;
                Ok((root, status))
            }),
            move |result| {
                Msg::StatusLoaded(
                    generation,
                    result.unwrap_or_else(|| {
                        Err(GitError::Failed(tr("Leitura interrompida").into()))
                    }),
                )
            },
        )
    }

    /// Arquivo seguinte (ou anterior, se for o ultimo) no mesmo grupo de `sel`.
    fn next_after(&self, sel: &Selection) -> Option<Selection> {
        let Some(Ok(status)) = &self.status else {
            return None;
        };
        next_in_group(status, sel)
    }

    fn load_branches(&mut self) -> Task<Msg> {
        let Some(cwd) = self.cwd.clone() else {
            return Task::none();
        };
        self.branches_generation += 1;
        self.branches_loading = true;
        let generation = self.branches_generation;
        Task::perform(
            run_blocking(move || {
                let root = git::discover_root(&cwd)?;
                let branches = git::list_branches(&root)?;
                let worktrees = git::list_worktrees(&root)?;
                let here = worktrees.iter().position(|wt| same_dir(&wt.path, &root));
                Ok(BranchData {
                    branches,
                    worktrees,
                    here,
                })
            }),
            move |result| {
                Msg::BranchesLoaded(
                    generation,
                    result.unwrap_or_else(|| {
                        Err(GitError::Failed(tr("Leitura interrompida").into()))
                    }),
                )
            },
        )
    }

    fn load_bases(&mut self) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        let current = match &self.status {
            Some(Ok(status)) => status.branch.head.clone(),
            _ => None,
        };
        self.bases_generation += 1;
        let generation = self.bases_generation;
        Task::perform(
            run_blocking(move || git::read_base_candidates(&root, current.as_deref())),
            move |result| {
                Msg::BasesLoaded(generation, result.and_then(Result::ok).unwrap_or_default())
            },
        )
    }

    fn load_scope_files(&mut self) -> Task<Msg> {
        let (Some(root), Some(side)) = (self.root.clone(), self.scope.diff_side()) else {
            return Task::none();
        };
        self.scope_generation += 1;
        let generation = self.scope_generation;
        let scope = self.scope.clone();
        Task::perform(
            run_blocking(move || git::list_scope_files(&root, &side)),
            move |result| {
                Msg::ScopeFilesLoaded(
                    generation,
                    scope.clone(),
                    result.unwrap_or_else(|| {
                        Err(GitError::Failed(tr("Leitura interrompida").into()))
                    }),
                )
            },
        )
    }

    fn load_diff(&mut self, sel: Selection) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        if self.selected.as_ref() != Some(&sel) {
            self.diff = None;
        }
        self.selected = Some(sel.clone());
        self.diff_generation += 1;
        self.diff_loading = true;
        let generation = self.diff_generation;
        let request = sel.clone();
        Task::perform(
            run_blocking(move || {
                git::read_diff(
                    &root,
                    &request.path,
                    request.orig_path.as_deref(),
                    request.side.clone(),
                )
            }),
            move |result| {
                Msg::DiffLoaded(
                    generation,
                    sel.clone(),
                    result.unwrap_or_else(|| {
                        Err(GitError::Failed(tr("Leitura interrompida").into()))
                    }),
                )
            },
        )
    }

    /// Aviso no proprio painel, que cobre os avisos da janela.
    pub fn show_notice(&mut self, text: String, is_error: bool) {
        self.notice = Some(Notice { text, is_error });
    }

    /// Raiz do repositorio aberto.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Lista deduplicada dos arquivos alterados no escopo atualmente selecionado.
    fn current_scope_files(&self) -> Vec<String> {
        let Some(Ok(status)) = self.status.as_ref() else {
            return Vec::new();
        };
        let mut files: Vec<String> = if self.scope == Scope::Changes {
            status.entries.iter().map(|e| e.path.clone()).collect()
        } else {
            let scope_files = self.scope_files.as_ref().and_then(|r| r.as_ref().ok());
            scope_rows(&self.scope, status, scope_files)
                .into_iter()
                .map(|r| r.sel.path)
                .collect()
        };
        files.sort();
        files.dedup();
        files
    }

    /// Resumo do escopo ativo (raiz do repo, título do escopo e arquivos alterados).
    pub fn current_scope_summary(&self) -> Option<(PathBuf, String, Vec<String>)> {
        let root = self.root.clone()?;
        let files = self.current_scope_files();
        Some((root, self.scope.title(), files))
    }

    pub fn view<'a>(
        &'a self,
        comments: &'a DiffComments,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let header = self.view_header(tokens, mono);

        let body: Element<'_, Msg> = match &self.status {
            None => muted_line(tr("Lendo o repositório..."), tokens).into(),
            Some(Err(err)) => self.view_error(err, tokens, mono),
            Some(Ok(_)) if self.view == View::Branches => self.view_branches(tokens, mono),
            Some(Ok(status)) => row![
                container(
                    column![
                        container(self.view_file_list(status, tokens, mono)).height(Length::Fill),
                        self.view_commit_box(status, tokens, mono),
                    ]
                    .spacing(10)
                )
                .width(Length::Fixed(320.0))
                .height(Length::Fill),
                vertical_rule(1).style(theme::hairline_rule),
                container(
                    column![
                        container(self.view_scope_bar(tokens)).padding([0, 16]),
                        container(self.view_diff(status, comments, tokens, mono))
                            .height(Length::Fill),
                    ]
                    .push_maybe(comments.view_bar(self.root(), tokens, mono).map(|bar| {
                        container(bar.map(Msg::Comment)).padding(iced::Padding {
                            left: 8.0,
                            ..iced::Padding::ZERO
                        })
                    }),)
                    .spacing(12)
                )
                .width(Length::Fill)
                .height(Length::Fill),
            ]
            .spacing(0)
            .height(Length::Fixed(540.0))
            .into(),
        };

        container(column![header, horizontal_rule(1).style(theme::hairline_rule), body].spacing(12))
            .padding(16)
            .width(Length::Fixed(1040.0))
            .style(theme::palette_card)
            .into()
    }

    fn view_header(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let mut title = row![
            icons::icon(Icon::GitBranch, 16.0, tokens.text_secondary),
            text("Git")
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if let Some(Ok(status)) = &self.status {
            title = title.push(
                text(status.branch.display_name())
                    .font(mono)
                    .size(13)
                    .color(tokens.text_secondary),
            );
            if status.branch.ahead > 0 {
                title = title.push(counter(Icon::ChevronUp, status.branch.ahead, tokens, mono));
            }
            if status.branch.behind > 0 {
                title = title.push(counter(
                    Icon::ChevronDown,
                    status.branch.behind,
                    tokens,
                    mono,
                ));
            }
            if let Some(upstream) = &status.branch.upstream {
                title = title.push(
                    text(upstream.clone())
                        .font(mono)
                        .size(12)
                        .color(tokens.text_muted),
                );
            }
        }

        if matches!(&self.status, Some(Ok(_))) {
            title = title.push(horizontal_space().width(6)).push(
                row![
                    self.view_tab(tr("Alterações"), View::Changes, tokens),
                    self.view_tab("Branches", View::Branches, tokens),
                ]
                .spacing(2),
            );
        }

        let refresh_color = if self.status_loading || self.branches_loading {
            tokens.accent
        } else {
            tokens.text_muted
        };
        let notice: Element<'_, Msg> = match &self.notice {
            Some(notice) => text(notice.text.clone())
                .font(tokens.font_regular())
                .size(13)
                .color(if notice.is_error {
                    tokens.danger
                } else {
                    tokens.success
                })
                .into(),
            None => horizontal_space().width(0).into(),
        };
        row![
            title,
            horizontal_space(),
            notice,
            button(icons::icon(Icon::Refresh, 14.0, refresh_color))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Refresh),
            button(icons::icon(Icon::Close, 14.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Close),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    }

    fn view_tab<'a>(&self, label: &'a str, view: View, tokens: ThemeTokens) -> Element<'a, Msg> {
        let active = self.view == view;
        button(
            text(label)
                .font(if active {
                    tokens.font_medium()
                } else {
                    tokens.font_regular()
                })
                .size(12),
        )
        .padding([3, 10])
        .style(theme::settings_segment_button(active))
        .on_press(Msg::ShowView(view))
        .into()
    }

    fn view_branches(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let data = match &self.branches {
            Some(Ok(data)) => data,
            Some(Err(err)) => {
                return container(muted_line(err.to_string(), tokens))
                    .padding([24, 8])
                    .height(Length::Fixed(540.0))
                    .into()
            }
            None => {
                return container(muted_line(tr("Lendo branches..."), tokens))
                    .padding([24, 8])
                    .height(Length::Fixed(540.0))
                    .into()
            }
        };
        row![
            container(self.view_branch_list(&data.branches, tokens, mono))
                .width(Length::Fixed(320.0))
                .height(Length::Fill),
            vertical_rule(1).style(theme::hairline_rule),
            container(
                column![
                    self.view_new_branch(tokens, mono),
                    horizontal_rule(1).style(theme::hairline_rule),
                    self.view_worktrees(data, tokens, mono),
                ]
                .spacing(14)
            )
            .padding([0, 16])
            .width(Length::Fill)
            .height(Length::Fill),
        ]
        .height(Length::Fixed(540.0))
        .into()
    }

    fn view_branch_list<'a>(
        &self,
        branches: &'a [LocalBranch],
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let mut list = Column::new().spacing(2).padding([0, 8]);
        list = list.push(
            container(
                row![
                    text(tr("Branches locais"))
                        .font(tokens.font_medium())
                        .size(12)
                        .color(tokens.text_muted),
                    text(branches.len().to_string())
                        .font(mono)
                        .size(12)
                        .color(tokens.text_muted),
                ]
                .spacing(6),
            )
            .padding(iced::Padding {
                top: 2.0,
                right: 0.0,
                bottom: 4.0,
                left: 6.0,
            }),
        );
        if branches.is_empty() {
            list = list
                .push(container(muted_line(tr("Nenhuma branch ainda"), tokens)).padding([8, 6]));
        }
        for branch in branches {
            let icon_color = if branch.is_head {
                tokens.accent
            } else {
                tokens.text_muted
            };
            let mut info = column![row![
                icons::icon(Icon::GitBranch, 13.0, icon_color),
                text(branch.name.clone())
                    .font(mono)
                    .size(13)
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(8)
            .align_y(Alignment::Center)]
            .spacing(2);
            if !branch.subject.is_empty() {
                info = info.push(
                    container(
                        text(branch.subject.clone())
                            .font(tokens.font_regular())
                            .size(12)
                            .color(tokens.text_muted)
                            .wrapping(Wrapping::None),
                    )
                    .padding(iced::Padding {
                        left: 21.0,
                        ..iced::Padding::ZERO
                    }),
                );
            }
            let action: Element<'a, Msg> = if branch.is_head {
                small_label(tr("atual"), tokens.accent, tokens)
            } else if branch.worktree.is_some() {
                small_label(tr("em worktree"), tokens.text_muted, tokens)
            } else {
                button(text(tr("Trocar")).font(tokens.font_regular()).size(12))
                    .padding([3, 10])
                    .style(theme::secondary_button)
                    .on_press_maybe((!self.busy).then(|| Msg::Run(Op::Switch(branch.name.clone()))))
                    .into()
            };
            list = list.push(
                container(
                    row![container(info).width(Length::Fill).clip(true), action]
                        .spacing(8)
                        .align_y(Alignment::Center),
                )
                .padding([5, 6]),
            );
        }
        scrollable(list)
            .style(theme::subtle_scrollbar)
            .height(Length::Fill)
            .into()
    }

    fn view_new_branch(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let name = self.new_branch.trim();
        let ready = !name.is_empty() && !self.busy;
        let input = text_input("nome-da-branch", &self.new_branch)
            .on_input(Msg::NewBranchInput)
            .on_submit(Msg::CreateBranch)
            .font(mono)
            .size(13)
            .padding([6, 8])
            .style(theme::command_input_style);
        let hint: Element<'_, Msg> = match (&self.root, name.is_empty()) {
            (Some(root), false) => text(trf(
                "Worktree em {path}",
                &[("path", &git::suggested_worktree_path(root, name).display())],
            ))
            .font(mono)
            .size(12)
            .color(tokens.text_muted)
            .wrapping(Wrapping::None)
            .into(),
            _ => muted_line(tr("A branch nova parte do commit atual."), tokens)
                .size(12)
                .into(),
        };
        column![
            text(tr("Nova branch"))
                .font(tokens.font_medium())
                .size(12)
                .color(tokens.text_muted),
            row![
                container(input).width(Length::Fill),
                button(
                    text(tr("Criar e trocar"))
                        .font(tokens.font_medium())
                        .size(13)
                )
                .padding([5, 12])
                .style(theme::primary_button)
                .on_press_maybe(ready.then_some(Msg::CreateBranch)),
                button(
                    text(tr("Criar worktree"))
                        .font(tokens.font_regular())
                        .size(13)
                )
                .padding([5, 12])
                .style(theme::secondary_button)
                .on_press_maybe(ready.then_some(Msg::CreateWorktree)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            container(hint).clip(true),
        ]
        .spacing(8)
        .into()
    }

    fn view_worktrees<'a>(
        &self,
        data: &'a BranchData,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let worktrees = &data.worktrees;
        let mut list = Column::new().spacing(2);
        list = list.push(
            row![
                text("Worktrees")
                    .font(tokens.font_medium())
                    .size(12)
                    .color(tokens.text_muted),
                text(worktrees.len().to_string())
                    .font(mono)
                    .size(12)
                    .color(tokens.text_muted),
                iced::widget::horizontal_space(),
                button(
                    text(tr("Ver PRs e testes"))
                        .font(tokens.font_regular())
                        .size(12)
                )
                .padding([3, 10])
                .style(theme::secondary_button)
                .on_press(Msg::Worktrees),
            ]
            .align_y(Alignment::Center)
            .spacing(6),
        );
        for (index, wt) in worktrees.iter().enumerate() {
            let is_here = data.here == Some(index);
            let branch_label = match &wt.branch {
                Some(branch) => branch.clone(),
                None if wt.bare => tr("repositório bare").to_string(),
                None if wt.head.is_empty() => tr("sem commits").to_string(),
                None => trf("HEAD solto em {head}", &[("head", &wt.head)]),
            };
            let mut tags = row![text(branch_label)
                .font(mono)
                .size(12)
                .color(tokens.text_secondary)
                .wrapping(Wrapping::None)]
            .spacing(8);
            if index == 0 {
                tags = tags.push(small_label(tr("principal"), tokens.text_muted, tokens));
            }
            if is_here {
                tags = tags.push(small_label(tr("esta"), tokens.accent, tokens));
            }
            if wt.locked {
                tags = tags.push(small_label(tr("travada"), tokens.warning, tokens));
            }
            if wt.prunable {
                tags = tags.push(small_label(tr("pasta sumiu"), tokens.warning, tokens));
            }
            let info = column![
                row![
                    icons::icon(Icon::GitFork, 13.0, tokens.text_muted),
                    text(wt.path.display().to_string())
                        .font(mono)
                        .size(13)
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                container(tags.align_y(Alignment::Center)).padding(iced::Padding {
                    left: 21.0,
                    ..iced::Padding::ZERO
                }),
            ]
            .spacing(3);

            let mut actions = row![].spacing(6).align_y(Alignment::Center);
            if !is_here && !wt.bare && !wt.prunable {
                actions = actions.push(
                    button(text(tr("Abrir aba")).font(tokens.font_regular()).size(12))
                        .padding([3, 10])
                        .style(theme::secondary_button)
                        .on_press(Msg::OpenTerminal(wt.path.clone())),
                );
            }
            if index > 0 && !is_here && !wt.locked {
                let armed = self.confirm_remove.as_deref() == Some(wt.path.as_path());
                let remove = if armed {
                    button(text(tr("Confirmar")).font(tokens.font_medium()).size(12))
                        .padding([3, 10])
                        .style(theme::danger_button)
                        .on_press_maybe(
                            (!self.busy).then(|| Msg::Run(Op::RemoveWorktree(wt.path.clone()))),
                        )
                } else {
                    button(text(tr("Remover")).font(tokens.font_regular()).size(12))
                        .padding([3, 10])
                        .style(theme::danger_ghost_button)
                        .on_press_maybe((!self.busy).then(|| Msg::ArmRemove(wt.path.clone())))
                };
                actions = actions.push(remove);
            }
            list = list.push(
                container(
                    row![container(info).width(Length::Fill).clip(true), actions]
                        .spacing(8)
                        .align_y(Alignment::Center),
                )
                .padding([6, 0]),
            );
        }
        scrollable(list)
            .style(theme::subtle_scrollbar)
            .height(Length::Fill)
            .into()
    }

    fn view_error(&self, err: &GitError, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let mut col = column![text(err.to_string())
            .font(tokens.font_regular())
            .size(13)
            .color(tokens.text_secondary)]
        .spacing(6);
        if let Some(cwd) = &self.cwd {
            col = col.push(
                text(cwd.display().to_string())
                    .font(mono)
                    .size(12)
                    .color(tokens.text_muted),
            );
        }
        if matches!(err, GitError::NotInstalled) {
            col = col.push(muted_line(
                tr("Instale o git e deixe-o no PATH para usar este painel."),
                tokens,
            ));
        }
        container(col).padding([24, 8]).into()
    }

    fn view_file_list<'a>(
        &'a self,
        status: &'a RepoStatus,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let mut list = Column::new().spacing(2).padding([0, 8]);
        if let Some(root) = &self.root {
            list = list.push(
                container(
                    text(root_label(root))
                        .font(mono)
                        .size(12)
                        .color(tokens.text_muted),
                )
                .padding([0, 6]),
            );
        }
        if self.scope != Scope::Changes {
            return scrollable(self.view_scope_list(list, status, tokens, mono))
                .style(theme::subtle_scrollbar)
                .height(Length::Fill)
                .into();
        }
        if status.is_clean() {
            list =
                list.push(container(muted_line(tr("Nada para commitar"), tokens)).padding([12, 6]));
        } else {
            list = list.push(self.view_list_tools(tokens, mono));
        }
        let filtering = !self.filter.trim().is_empty();
        let mut any_listed = false;
        for group in Group::ALL {
            let all_entries = group.entries(status);
            let listing = list_group(all_entries.clone(), self.collapse_generated, &self.filter);
            if listing.is_empty() {
                continue;
            }
            any_listed = true;
            let entries = all_entries;
            let mut header = row![
                text(tr(group.title()))
                    .font(tokens.font_medium())
                    .size(12)
                    .color(tokens.text_muted),
                text(listing.len().to_string())
                    .font(mono)
                    .size(12)
                    .color(tokens.text_muted),
                horizontal_space(),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            if let Some((icon, op)) = group_action(group, &entries) {
                header = header.push(self.action_button(icon, op, tokens));
            }
            list = list.push(container(header).padding(iced::Padding {
                top: 10.0,
                right: 0.0,
                bottom: 2.0,
                left: 6.0,
            }));
            let unfolded = filtering || self.unfolded.contains(&group);
            let folded_count = listing.folded.len();
            // `None` marca a linha "Testes e gerados", entre o codigo e os recolhidos.
            let mut rows: Vec<Option<&StatusEntry>> = listing.main.into_iter().map(Some).collect();
            if folded_count > 0 {
                rows.push(None);
            }
            if unfolded {
                rows.extend(listing.folded.into_iter().map(Some));
            }
            for row_entry in rows {
                let Some(entry) = row_entry else {
                    list =
                        list.push(self.view_fold_row(group, folded_count, unfolded, tokens, mono));
                    continue;
                };
                let sel = Selection::for_entry(entry, group.side());
                let selected = self.selected.as_ref() == Some(&sel);
                let kind = group.kind(entry);
                let (name, dir) = split_path(&entry.path);
                let letter = kind.map(ChangeKind::letter).unwrap_or(' ');
                let mut label = row![
                    text(letter.to_string())
                        .font(mono)
                        .size(12)
                        .color(kind_color(kind, tokens))
                        .width(Length::Fixed(12.0)),
                    text(name.to_string())
                        .font(tokens.font_regular())
                        .size(13)
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if !dir.is_empty() {
                    label = label.push(
                        text(dir.to_string())
                            .font(tokens.font_regular())
                            .size(12)
                            .color(tokens.text_muted)
                            .wrapping(Wrapping::None),
                    );
                }
                let (icon, op) = match group {
                    Group::Staged => (Icon::Minus, Op::Unstage(unstage_paths(entry))),
                    _ => (Icon::Plus, Op::Stage(vec![entry.path.clone()])),
                };
                list = list.push(
                    row![
                        button(label)
                            .width(Length::Fill)
                            .padding([4, 6])
                            .style(theme::palette_row_button(selected))
                            .on_press(Msg::Select(sel)),
                        self.action_button(icon, op, tokens),
                    ]
                    .spacing(2)
                    .align_y(Alignment::Center),
                );
            }
        }
        if filtering && !any_listed {
            list = list.push(
                container(muted_line(
                    trf(
                        "Nenhum caminho com “{filter}”",
                        &[("filter", &self.filter.trim())],
                    ),
                    tokens,
                ))
                .padding([12, 6]),
            );
        }
        if status.truncated {
            list = list.push(
                container(muted_line(
                    tr("Lista cortada: há mais arquivos do que o painel mostra."),
                    tokens,
                ))
                .padding([8, 6]),
            );
        }
        scrollable(list)
            .style(theme::subtle_scrollbar)
            .height(Length::Fill)
            .into()
    }

    /// Lista dos escopos sem grupos: um titulo com a contagem e os arquivos.
    fn view_scope_list<'a>(
        &'a self,
        mut list: Column<'a, Msg>,
        status: &'a RepoStatus,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Column<'a, Msg> {
        let files = match &self.scope_files {
            Some(Ok(files)) => Some(files),
            Some(Err(err)) if self.scope.lists_from_diff() => {
                return list.push(container(muted_line(err.to_string(), tokens)).padding([12, 6]));
            }
            _ if self.scope.lists_from_diff() => {
                return list.push(container(muted_line(tr("Lendo..."), tokens)).padding([12, 6]));
            }
            _ => None,
        };
        let rows = scope_rows(&self.scope, status, files);
        let header = row![
            text(self.scope.title())
                .font(tokens.font_medium())
                .size(12)
                .color(tokens.text_muted)
                .wrapping(Wrapping::None),
            text(rows.len().to_string())
                .font(mono)
                .size(12)
                .color(tokens.text_muted),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        list = list.push(container(header).padding(iced::Padding {
            top: 10.0,
            right: 0.0,
            bottom: 2.0,
            left: 6.0,
        }));
        if rows.is_empty() {
            return list
                .push(container(muted_line(self.scope.empty_text(), tokens)).padding([8, 6]));
        }
        for ScopeRow { sel, kind } in rows {
            let selected = self.selected.as_ref() == Some(&sel);
            let (name, dir) = split_path(&sel.path);
            let letter = kind.map(ChangeKind::letter).unwrap_or(' ');
            let mut label = row![
                text(letter.to_string())
                    .font(mono)
                    .size(12)
                    .color(kind_color(kind, tokens))
                    .width(Length::Fixed(12.0)),
                text(name.to_string())
                    .font(tokens.font_regular())
                    .size(13)
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if !dir.is_empty() {
                label = label.push(
                    text(dir.to_string())
                        .font(tokens.font_regular())
                        .size(12)
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None),
                );
            }
            let mut line = row![button(label)
                .width(Length::Fill)
                .padding([4, 6])
                .style(theme::palette_row_button(selected))
                .on_press(Msg::Select(sel.clone()))]
            .spacing(2)
            .align_y(Alignment::Center);
            if self.scope == Scope::Staged {
                let paths = status
                    .find(&sel.path)
                    .map(unstage_paths)
                    .unwrap_or_else(|| vec![sel.path.clone()]);
                line = line.push(self.action_button(Icon::Minus, Op::Unstage(paths), tokens));
            }
            list = list.push(line);
        }
        if files.is_some_and(|f| f.truncated) {
            list = list.push(
                container(muted_line(
                    tr("Lista cortada: há mais arquivos do que o painel mostra."),
                    tokens,
                ))
                .padding([8, 6]),
            );
        }
        list
    }

    /// Seletor discreto do escopo, no topo do diff.
    fn view_scope_bar(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let segment = |label: String, scope: Scope, active: bool| {
            button(
                text(label)
                    .font(if active {
                        tokens.font_medium()
                    } else {
                        tokens.font_regular()
                    })
                    .size(12)
                    .wrapping(Wrapping::None),
            )
            .padding([3, 10])
            .style(theme::settings_segment_button(active))
            .on_press(Msg::SetScope(scope))
        };
        let mut bar = row![
            segment(
                tr("Alterações").into(),
                Scope::Changes,
                self.scope == Scope::Changes
            ),
            segment(
                tr("Preparadas").into(),
                Scope::Staged,
                self.scope == Scope::Staged
            ),
            segment(
                tr("Não commitadas").into(),
                Scope::Uncommitted,
                self.scope == Scope::Uncommitted
            ),
        ]
        .spacing(2)
        .align_y(Alignment::Center);
        let current_base = match &self.scope {
            Scope::AgainstBase(base) => Some(base.clone()),
            _ => self.bases.first().cloned(),
        };
        if let Some(base) = current_base {
            let active = matches!(self.scope, Scope::AgainstBase(_));
            bar = bar.push(segment(
                trf("Contra {base}", &[("base", &base)]),
                Scope::AgainstBase(base.clone()),
                active,
            ));
            if active && self.bases.len() > 1 {
                bar = bar.push(
                    pick_list(self.bases.clone(), Some(base), |b| {
                        Msg::SetScope(Scope::AgainstBase(b))
                    })
                    .text_size(12)
                    .padding([3, 8])
                    .style(theme::settings_pick_list)
                    .menu_style(theme::settings_pick_menu),
                );
            }
        }
        let has_changes = !self.current_scope_files().is_empty();
        let agent_btn = |icon: Icon, label: &'static str, tip: &'static str, msg: Msg| {
            let color = if has_changes {
                tokens.text_secondary
            } else {
                tokens.text_muted
            };
            let btn = button(
                row![
                    icons::icon(icon, 12.0, color),
                    text(tr(label))
                        .font(tokens.font_medium())
                        .size(11)
                        .color(color)
                        .wrapping(Wrapping::None),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([3, 8])
            .style(theme::secondary_button)
            .on_press_maybe(has_changes.then_some(msg));
            tooltip(
                btn,
                container(text(tr(tip)).size(11).font(tokens.font_medium()))
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                tooltip::Position::Bottom,
            )
            .gap(4)
        };
        bar = bar
            .push(horizontal_space())
            .push(agent_btn(
                Icon::Agent,
                "Revisar",
                "Revisar mudanças do escopo atual com agente",
                Msg::ReviewChangesWithAgent,
            ))
            .push(agent_btn(
                Icon::Check,
                "Gerar testes",
                "Gerar testes para o diff atual com agente",
                Msg::GenerateTestsForDiff,
            ));
        bar.into()
    }

    /// Filtro rapido de caminhos e o botao que recolhe testes e gerados.
    fn view_list_tools<'a>(&self, tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
        let filter = text_input(tr("Filtrar caminhos"), &self.filter)
            .on_input(Msg::FilterInput)
            .font(mono)
            .size(12)
            .padding([4, 8])
            .width(Length::Fill)
            .style(theme::command_input_style);
        let toggle = button(
            text(tr("Recolher testes/gerados"))
                .font(tokens.font_regular())
                .size(12)
                .wrapping(Wrapping::None),
        )
        .padding([3, 8])
        .style(theme::settings_segment_button(self.collapse_generated))
        .on_press(Msg::ToggleCollapseGenerated);
        container(row![filter, toggle].spacing(6).align_y(Alignment::Center))
            .padding(iced::Padding {
                top: 8.0,
                right: 0.0,
                bottom: 0.0,
                left: 6.0,
            })
            .into()
    }

    /// Linha expansivel "Testes e gerados (N)" de um grupo.
    fn view_fold_row<'a>(
        &self,
        group: Group,
        count: usize,
        open: bool,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let chevron = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        button(
            row![
                icons::icon(chevron, 12.0, tokens.text_muted),
                text(tr("Testes e gerados"))
                    .font(tokens.font_regular())
                    .size(12)
                    .color(tokens.text_secondary),
                text(count.to_string())
                    .font(mono)
                    .size(12)
                    .color(tokens.text_muted),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([4, 6])
        .style(theme::palette_row_button(false))
        .on_press(Msg::ToggleFold(group))
        .into()
    }

    fn action_button<'a>(&self, icon: Icon, op: Op, tokens: ThemeTokens) -> Element<'a, Msg> {
        let color = if self.busy {
            tokens.text_muted
        } else {
            tokens.text_secondary
        };
        button(icons::icon(icon, 13.0, color))
            .padding([5, 5])
            .style(theme::icon_ghost_button)
            .on_press_maybe((!self.busy).then_some(Msg::Run(op)))
            .into()
    }

    fn view_commit_box<'a>(
        &'a self,
        status: &'a RepoStatus,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let staged = status.staged().count();
        let editor = text_editor(&self.message)
            .placeholder(tr("Mensagem do commit"))
            .font(mono)
            .size(13)
            .padding(8)
            .height(Length::Fixed(76.0))
            .key_binding(commit_key_binding)
            .on_action(Msg::MessageAction)
            .style(commit_editor_style);
        let enabled = can_commit(status, &self.message.text(), self.busy);
        let label = if self.busy {
            tr("Aguarde...")
        } else {
            "Commit"
        };
        let hint = if staged == 0 {
            tr("Nada preparado").to_string()
        } else if staged == 1 {
            tr("1 arquivo · Ctrl Enter").to_string()
        } else {
            trf("{staged} arquivos · Ctrl Enter", &[("staged", &staged)])
        };
        let mut body = Column::new().spacing(8);
        if let Some(found) = &self.secret_warning {
            body = body.push(self.view_secret_warning(found, tokens, mono));
        }
        body.push(
            column![
                editor,
                row![
                    text(hint)
                        .font(tokens.font_regular())
                        .size(12)
                        .color(tokens.text_muted),
                    horizontal_space(),
                    button(text(label).font(tokens.font_medium()).size(13))
                        .padding([5, 14])
                        .style(theme::primary_button)
                        .on_press_maybe(enabled.then_some(Msg::Commit)),
                ]
                .align_y(Alignment::Center),
            ]
            .spacing(8),
        )
        .padding([0, 8])
        .into()
    }

    /// Aviso discreto acima da mensagem: onde estao as linhas suspeitas (ja mascaradas) e as
    /// duas saidas, revisar ou commitar mesmo assim.
    fn view_secret_warning<'a>(
        &'a self,
        found: &'a [StagedSecret],
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let mut list = Column::new().spacing(2);
        for secret in found.iter().take(SECRET_LINES_SHOWN) {
            let place = text(secret_location(secret))
                .font(mono)
                .size(12)
                .color(tokens.text_primary)
                .wrapping(Wrapping::None);
            let preview = text(secret.preview.clone())
                .font(mono)
                .size(12)
                .color(tokens.text_muted)
                .wrapping(Wrapping::None);
            list = list.push(
                button(column![place, preview].spacing(1))
                    .padding([3, 6])
                    .width(Length::Fill)
                    .style(theme::icon_ghost_button)
                    .on_press(Msg::Select(secret_selection(secret))),
            );
        }
        if let Some(more) = secret_more_label(found.len()) {
            list = list.push(muted_line(more, tokens).size(12));
        }
        let small = |label: &'a str| text(label).font(tokens.font_regular()).size(12);
        let actions = row![
            horizontal_space(),
            button(small(tr("Revisar")))
                .padding([4, 10])
                .style(theme::secondary_button)
                .on_press_maybe((!self.busy).then_some(Msg::ReviewSecrets)),
            button(small(tr("Commitar mesmo assim")))
                .padding([4, 10])
                .style(theme::danger_ghost_button)
                .on_press_maybe((!self.busy).then_some(Msg::CommitAnyway)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let header = row![
            icons::icon(Icon::Alert, 13.0, tokens.warning),
            text(secret_warning_title(found.len()))
                .font(tokens.font_medium())
                .size(13)
                .color(tokens.text_primary),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let warning = tokens.warning;
        container(column![header, list, actions].spacing(6))
            .padding(8)
            .width(Length::Fill)
            .style(move |_: &Theme| container::Style {
                background: Some(Background::Color(Color { a: 0.08, ..warning })),
                border: Border {
                    color: Color { a: 0.35, ..warning },
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..container::Style::default()
            })
            .into()
    }

    /// Botoes de revisao do arquivo aberto no diff.
    fn review_actions<'a>(
        &self,
        status: &RepoStatus,
        sel: &Selection,
        tokens: ThemeTokens,
    ) -> Element<'a, Msg> {
        let conflicted = status
            .find(&sel.path)
            .is_some_and(StatusEntry::is_conflicted);
        let mut actions = row![].spacing(6).align_y(Alignment::Center);
        if conflicted || self.scope.lists_from_diff() {
            return actions.into();
        }
        let enabled = !self.busy;
        let small = |label: &'a str| text(label).font(tokens.font_regular()).size(12);
        match sel.side {
            DiffSide::Staged => {
                actions = actions.push(
                    button(small(tr("Tirar do índice")))
                        .padding([3, 10])
                        .style(theme::secondary_button)
                        .on_press_maybe(enabled.then(|| Msg::Unapprove(sel.clone()))),
                );
            }
            // So leitura: comparam com commits.
            DiffSide::Uncommitted | DiffSide::AgainstBase(_) => {}
            DiffSide::Unstaged | DiffSide::Untracked => {
                let armed = self.confirm_discard.as_ref() == Some(sel);
                let discard = if armed {
                    button(
                        text(if sel.side == DiffSide::Untracked {
                            tr("Apagar arquivo")
                        } else {
                            tr("Confirmar")
                        })
                        .font(tokens.font_medium())
                        .size(12),
                    )
                    .padding([3, 10])
                    .style(theme::danger_button)
                    .on_press_maybe(enabled.then(|| Msg::Discard(sel.clone())))
                } else {
                    button(small(tr("Descartar")))
                        .padding([3, 10])
                        .style(theme::danger_ghost_button)
                        .on_press_maybe(enabled.then(|| Msg::ArmDiscard(sel.clone())))
                };
                actions = actions.push(discard).push(
                    button(text(tr("Aprovar")).font(tokens.font_medium()).size(12))
                        .padding([3, 12])
                        .style(theme::primary_button)
                        .on_press_maybe(enabled.then(|| Msg::Approve(sel.clone()))),
                );
            }
        }
        actions.into()
    }

    fn view_diff<'a>(
        &'a self,
        status: &'a RepoStatus,
        comments: &'a DiffComments,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let Some(sel) = &self.selected else {
            let msg = if self.scope == Scope::Changes && status.is_clean() {
                tr("Árvore de trabalho limpa").to_string()
            } else if self.scope != Scope::Changes {
                match &self.scope_files {
                    None if self.scope.lists_from_diff() => tr("Lendo...").to_string(),
                    _ => self.scope.empty_text(),
                }
            } else {
                tr("Selecione um arquivo").to_string()
            };
            return container(muted_line(msg, tokens)).padding([12, 16]).into();
        };

        let mut head = row![text(sel.path.clone())
            .font(mono)
            .size(13)
            .color(tokens.text_primary)
            .wrapping(Wrapping::None)]
        .spacing(10)
        .align_y(Alignment::Center);
        if let Some(Ok(diff)) = &self.diff {
            head = head.push(
                text(format!("+{}", diff.added()))
                    .font(mono)
                    .size(12)
                    .color(tokens.success),
            );
            head = head.push(
                text(format!("-{}", diff.removed()))
                    .font(mono)
                    .size(12)
                    .color(tokens.danger),
            );
        }
        head = head.push(horizontal_space());
        head = head.push(self.review_actions(status, sel, tokens));
        head = head.push(
            text(side_label(&sel.side))
                .font(tokens.font_regular())
                .size(12)
                .color(tokens.text_muted),
        );

        let body: Element<'a, Msg> = match &self.diff {
            None => muted_line(tr("Carregando diff..."), tokens).into(),
            Some(Err(err)) => muted_line(err.to_string(), tokens).into(),
            Some(Ok(diff)) if diff.binary => muted_line(tr("Arquivo binário"), tokens).into(),
            Some(Ok(diff)) if diff.is_empty() => {
                muted_line(tr("Sem diferenças de conteúdo"), tokens).into()
            }
            Some(Ok(diff)) => view_diff_lines(
                diff,
                &comments.on_diff(self.root(), &sel.path, None, diff),
                tokens,
                mono,
            ),
        };

        column![
            container(head).padding([0, 16]),
            container(body).padding(iced::Padding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 8.0,
            }),
        ]
        .spacing(10)
        .into()
    }
}

fn view_diff_lines<'a>(
    diff: &'a FileDiff,
    comments: &OnDiff<'a>,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let mut col = Column::new().spacing(0);
    let mut shown = 0usize;
    for (pos, line) in diff.lines.iter().enumerate() {
        if line.kind == DiffLineKind::Meta {
            continue;
        }
        if shown >= MAX_RENDERED_DIFF_LINES {
            break;
        }
        shown += 1;
        let (marker, fg, bg) = match line.kind {
            DiffLineKind::Added => (
                "+",
                tokens.text_primary,
                tint(tokens.raised, tokens.success, 0.12),
            ),
            DiffLineKind::Removed => (
                "-",
                tokens.text_primary,
                tint(tokens.raised, tokens.danger, 0.12),
            ),
            DiffLineKind::Hunk => ("", tokens.accent, Color::TRANSPARENT),
            DiffLineKind::NoNewline => ("", tokens.text_muted, Color::TRANSPARENT),
            DiffLineKind::Context | DiffLineKind::Meta => {
                (" ", tokens.text_secondary, Color::TRANSPARENT)
            }
        };
        let number = |n: Option<u32>| {
            text(n.map(|n| n.to_string()).unwrap_or_default())
                .font(mono)
                .size(12)
                .width(Length::Fixed(40.0))
                .align_x(alignment::Horizontal::Right)
        };
        let content = row![
            comments.numbers(
                row![number(line.old_no), number(line.new_no)].spacing(6),
                tokens.text_muted,
                line,
                Msg::Comment
            ),
            text(marker)
                .font(mono)
                .size(12)
                .color(fg)
                .width(Length::Fixed(14.0))
                .align_x(alignment::Horizontal::Center),
            text(line.text.clone())
                .font(mono)
                .size(12)
                .color(fg)
                .width(Length::Fill)
                .wrapping(Wrapping::WordOrGlyph),
        ]
        .spacing(6);
        col = col.push(
            container(content)
                .width(Length::Fill)
                .padding([1, 8])
                .style(move |_theme| container::Style {
                    background: Some(Background::Color(bg)),
                    border: Border::default(),
                    ..container::Style::default()
                }),
        );
        col = col.push_maybe(comments.below(pos, tokens).map(|e| e.map(Msg::Comment)));
    }
    let rendered = diff
        .lines
        .iter()
        .filter(|l| l.kind != DiffLineKind::Meta)
        .count();
    if diff.truncated || rendered > shown {
        col = col.push(
            container(muted_line(
                tr("Diff grande: só o início aparece aqui. Use git diff no terminal para ver tudo."),
                tokens,
            ))
            .padding([8, 8]),
        );
    }
    col = col.push(
        container(muted_line(
            tr("Clique no número de uma linha para comentar e mandar ao agente."),
            tokens,
        ))
        .padding([8, 8]),
    );
    scrollable(col)
        .style(theme::subtle_scrollbar)
        .height(Length::Fill)
        .into()
}

/// Rotulo do lado comparado, no canto do diff.
pub fn side_label(side: &DiffSide) -> String {
    match side {
        DiffSide::Staged => tr("Preparado").to_string(),
        DiffSide::Unstaged => tr("Árvore de trabalho").to_string(),
        DiffSide::Untracked => tr("Novo arquivo").to_string(),
        DiffSide::Uncommitted => tr("Não commitado").to_string(),
        DiffSide::AgainstBase(base) => trf("Contra {base}", &[("base", &base)]),
    }
}

/// Selection showing the diff of `file` (absolute): unstaged changes first, then staged.
pub fn selection_for_file(status: &RepoStatus, root: &Path, file: &Path) -> Option<Selection> {
    let canonical = |p: &Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let file = canonical(file);
    let root = canonical(root);
    let entry = status.entries.iter().find(|e| root.join(&e.path) == file)?;
    let side = if entry.is_untracked() {
        DiffSide::Untracked
    } else if entry.worktree.is_some() {
        DiffSide::Unstaged
    } else {
        DiffSide::Staged
    };
    Some(Selection::for_entry(entry, side))
}

/// So arquivos da arvore de trabalho (rastreados ou nao) podem ser descartados.
pub fn can_discard(sel: &Selection) -> bool {
    matches!(sel.side, DiffSide::Unstaged | DiffSide::Untracked)
}

/// `sel` ainda aparece na lista, no mesmo lado.
pub fn is_listed(status: &RepoStatus, sel: &Selection) -> bool {
    Group::ALL.iter().any(|group| {
        group.side() == sel.side && group.entries(status).iter().any(|e| e.path == sel.path)
    })
}

/// Arquivo seguinte a `sel` no mesmo grupo, ou o anterior quando `sel` e o ultimo. Serve para
/// continuar a revisao depois de aprovar ou descartar um arquivo.
pub fn next_in_group(status: &RepoStatus, sel: &Selection) -> Option<Selection> {
    Group::ALL.iter().find_map(|group| {
        if group.side() != sel.side {
            return None;
        }
        let entries = group.entries(status);
        let index = entries.iter().position(|e| e.path == sel.path)?;
        let neighbor = entries
            .get(index + 1)
            .or_else(|| index.checked_sub(1).and_then(|i| entries.get(i)))?;
        Some(Selection::for_entry(neighbor, group.side()))
    })
}

/// Acao em massa do cabecalho de um grupo.
fn group_action(group: Group, entries: &[&StatusEntry]) -> Option<(Icon, Op)> {
    match group {
        Group::Staged => Some((Icon::Minus, Op::UnstageAll)),
        Group::Unstaged => Some((Icon::Plus, Op::StageTracked)),
        Group::Untracked => Some((
            Icon::Plus,
            Op::Stage(entries.iter().map(|e| e.path.clone()).collect()),
        )),
        // Conflitos sao resolvidos um a um.
        Group::Conflicts => None,
    }
}

/// Ctrl+Enter faz o commit; os demais atalhos globais nao viram texto.
fn commit_key_binding(press: text_editor::KeyPress) -> Option<text_editor::Binding<Msg>> {
    if press.status != text_editor::Status::Focused {
        return None;
    }
    if matches!(press.key.as_ref(), Key::Named(Named::Enter)) && press.modifiers.control() {
        return Some(text_editor::Binding::Custom(Msg::Commit));
    }
    text_editor::Binding::from_key_press(press)
}

pub(crate) fn commit_editor_style(
    theme: &Theme,
    status: text_editor::Status,
) -> text_editor::Style {
    let t = theme::tokens_from_theme(theme);
    let border = match status {
        text_editor::Status::Focused => t.border_active,
        _ => t.border_subtle,
    };
    text_editor::Style {
        background: Background::Color(t.bg_input),
        border: Border {
            color: border,
            width: 1.0,
            radius: theme::radius::CONTROL.into(),
        },
        icon: t.text_muted,
        placeholder: t.text_muted,
        value: t.text_primary,
        selection: theme::with_alpha(t.accent, if t.is_light { 0.25 } else { 0.34 }),
    }
}

fn counter<'a>(icon: Icon, n: u32, tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
    row![
        icons::icon(icon, 12.0, tokens.text_muted),
        text(n.to_string())
            .font(mono)
            .size(12)
            .color(tokens.text_secondary),
    ]
    .spacing(2)
    .align_y(Alignment::Center)
    .into()
}

/// Linhas suspeitas listadas no aviso; o resto vira "e mais N".
const SECRET_LINES_SHOWN: usize = 4;

fn secret_location(secret: &StagedSecret) -> String {
    format!("{}:{}", secret.path, secret.line)
}

/// O diff preparado do arquivo da linha suspeita.
fn secret_selection(secret: &StagedSecret) -> Selection {
    Selection {
        path: secret.path.clone(),
        orig_path: None,
        side: DiffSide::Staged,
    }
}

fn secret_warning_title(count: usize) -> String {
    match count {
        1 => tr("Possível segredo em 1 linha preparada").to_string(),
        n if n >= MAX_STAGED_SECRETS => trf(
            "Possíveis segredos em {n} ou mais linhas preparadas",
            &[("n", &n)],
        ),
        n => trf("Possíveis segredos em {n} linhas preparadas", &[("n", &n)]),
    }
}

fn secret_more_label(count: usize) -> Option<String> {
    let rest = count.saturating_sub(SECRET_LINES_SHOWN);
    (rest > 0).then(|| trf("e mais {rest}", &[("rest", &rest)]))
}

fn muted_line<'a>(content: impl text::IntoFragment<'a>, tokens: ThemeTokens) -> text::Text<'a> {
    text(content)
        .font(tokens.font_regular())
        .size(13)
        .color(tokens.text_muted)
}

fn kind_color(kind: Option<ChangeKind>, tokens: ThemeTokens) -> Color {
    match kind {
        Some(ChangeKind::Added | ChangeKind::Untracked) => tokens.success,
        Some(ChangeKind::Deleted | ChangeKind::Unmerged) => tokens.danger,
        Some(_) => tokens.warning,
        None => tokens.text_muted,
    }
}

/// Cor opaca entre o fundo do cartao e `over`, para faixas de diff discretas e previsiveis
/// (a mistura por alpha fica forte demais com blending linear).
fn tint(base: Color, over: Color, t: f32) -> Color {
    Color::from_rgb(
        base.r + (over.r - base.r) * t,
        base.g + (over.g - base.g) * t,
        base.b + (over.b - base.b) * t,
    )
}

fn small_label<'a>(label: &'a str, color: Color, tokens: ThemeTokens) -> Element<'a, Msg> {
    text(label)
        .font(tokens.font_regular())
        .size(12)
        .color(color)
        .into()
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn root_label(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string())
}

/// Roda `f` numa thread dedicada e devolve o resultado sem bloquear o executor da UI.
pub(crate) async fn run_blocking<T, F>(f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("orbit-git".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(records: &[&str]) -> RepoStatus {
        let mut raw = Vec::new();
        for r in records {
            raw.extend_from_slice(r.as_bytes());
            raw.push(0);
        }
        git::parse_status_v2(&raw)
    }

    fn sample() -> RepoStatus {
        status(&[
            "# branch.head main",
            "1 MM N... 100644 100644 100644 a b src/both.rs",
            "1 .M N... 100644 100644 100644 a b README.md",
            "? new.txt",
        ])
    }

    #[test]
    fn groups_split_entries_by_side() {
        let st = sample();
        let staged: Vec<_> = Group::Staged
            .entries(&st)
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        let unstaged: Vec<_> = Group::Unstaged
            .entries(&st)
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(staged, vec!["src/both.rs"]);
        assert_eq!(unstaged, vec!["src/both.rs", "README.md"]);
        assert_eq!(Group::Untracked.entries(&st).len(), 1);
        assert!(Group::Conflicts.entries(&st).is_empty());
    }

    #[test]
    fn first_selection_follows_group_order() {
        let sel = first_selection(&sample()).unwrap();
        assert_eq!(sel.path, "src/both.rs");
        assert_eq!(sel.side, DiffSide::Staged);

        let clean = status(&["# branch.head main"]);
        assert_eq!(first_selection(&clean), None);
    }

    #[test]
    fn reconcile_keeps_selection_or_falls_back() {
        let st = sample();
        let keep = Selection {
            path: "README.md".into(),
            orig_path: None,
            side: DiffSide::Unstaged,
        };
        assert_eq!(reconcile_selection(&st, Some(&keep)), Some(keep.clone()));

        // README.md nao esta preparado: a selecao cai no primeiro arquivo.
        let gone = Selection {
            side: DiffSide::Staged,
            ..keep
        };
        let next = reconcile_selection(&st, Some(&gone)).unwrap();
        assert_eq!(next.path, "src/both.rs");
    }

    #[test]
    fn staged_rename_keeps_origin_for_diff() {
        let st = status(&["2 R. N... 100644 100644 100644 a b R100 new.rs", "old.rs"]);
        let sel = first_selection(&st).unwrap();
        assert_eq!(sel.side, DiffSide::Staged);
        assert_eq!(sel.orig_path.as_deref(), Some("old.rs"));
    }

    #[test]
    fn unstaging_a_rename_includes_origin() {
        let st = status(&["2 R. N... 100644 100644 100644 a b R100 new.rs", "old.rs"]);
        let entry = st.find("new.rs").unwrap();
        assert_eq!(unstage_paths(entry), vec!["new.rs", "old.rs"]);
    }

    #[test]
    fn commit_needs_staged_files_and_message() {
        let st = sample();
        assert!(can_commit(&st, "feat: x", false));
        assert!(!can_commit(&st, "  \n ", false));
        assert!(!can_commit(&st, "feat: x", true));
        let nothing_staged = status(&["1 .M N... 100644 100644 100644 a b README.md"]);
        assert!(!can_commit(&nothing_staged, "feat: x", false));
    }

    #[test]
    fn group_actions() {
        let st = sample();
        let untracked = Group::Untracked.entries(&st);
        assert_eq!(
            group_action(Group::Untracked, &untracked).map(|(_, op)| op),
            Some(Op::Stage(vec!["new.txt".into()]))
        );
        assert_eq!(
            group_action(Group::Unstaged, &[]).map(|(_, op)| op),
            Some(Op::StageTracked)
        );
        assert_eq!(
            group_action(Group::Staged, &[]).map(|(_, op)| op),
            Some(Op::UnstageAll)
        );
        assert!(group_action(Group::Conflicts, &[]).is_none());
    }

    #[test]
    fn failed_op_shows_error_and_unblocks() {
        let mut panel = GitPanel {
            busy: true,
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::OpDone(Err(GitError::Failed("boom".into()))));
        assert!(!panel.busy);
        assert_eq!(
            panel.notice,
            Some(Notice {
                text: "boom".into(),
                is_error: true
            })
        );
        let _ = panel.update(Msg::OpDone(Ok(OpOutcome::Committed("abc1234".into()))));
        assert_eq!(panel.notice.unwrap().text, "Commit abc1234 criado");
    }

    fn secret(path: &str, line: usize) -> StagedSecret {
        StagedSecret {
            path: path.into(),
            line,
            preview: "token = \"••••\"".into(),
        }
    }

    #[test]
    fn secrets_found_keep_the_message_and_show_the_warning() {
        let mut panel = GitPanel {
            busy: true,
            root: Some(PathBuf::from("/repo")),
            status: Some(Ok(sample())),
            message: text_editor::Content::with_text("feat: x"),
            ..GitPanel::default()
        };
        let found = vec![secret("cfg/app.toml", 2), secret("b.rs", 9)];
        let _ = panel.update(Msg::OpDone(Ok(OpOutcome::SecretsFound(found.clone()))));
        assert!(!panel.busy);
        assert!(panel.notice.is_none());
        assert_eq!(panel.secret_warning.as_deref(), Some(found.as_slice()));
        assert_eq!(panel.message.text().trim_end(), "feat: x");

        // "Commitar mesmo assim" pula a conferencia; o commit feito some com o aviso.
        let _ = panel.update(Msg::CommitAnyway);
        assert!(panel.busy);
        let _ = panel.update(Msg::OpDone(Ok(OpOutcome::Committed("abc1234".into()))));
        assert!(panel.secret_warning.is_none());
    }

    #[test]
    fn commit_anyway_needs_a_warning_and_review_opens_the_staged_diff() {
        let mut panel = GitPanel {
            root: Some(PathBuf::from("/repo")),
            status: Some(Ok(sample())),
            message: text_editor::Content::with_text("feat: x"),
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::CommitAnyway);
        assert!(!panel.busy, "sem aviso, nada de commit sem conferir");

        panel.secret_warning = Some(vec![secret("cfg/app.toml", 2)]);
        let _ = panel.update(Msg::ReviewSecrets);
        assert!(panel.secret_warning.is_none());
        assert_eq!(
            panel.selected,
            Some(Selection {
                path: "cfg/app.toml".into(),
                orig_path: None,
                side: DiffSide::Staged,
            })
        );
    }

    #[test]
    fn a_diff_that_lost_its_selection_does_not_stop_the_refresh() {
        let mut panel = GitPanel {
            open: true,
            root: Some(PathBuf::from("/repo")),
            status: Some(Ok(sample())),
            ..GitPanel::default()
        };
        let sel = Selection {
            path: "a.rs".into(),
            orig_path: None,
            side: DiffSide::Unstaged,
        };
        let _ = panel.update(Msg::Select(sel.clone()));
        assert!(panel.diff_loading);
        // A lista ficou vazia antes de o diff chegar.
        panel.selected = None;
        let generation = panel.diff_generation;
        let _ = panel.update(Msg::DiffLoaded(generation, sel, Ok(FileDiff::default())));
        assert!(!panel.diff_loading);
        assert!(panel.diff.is_none());
    }

    #[test]
    fn other_operations_clear_the_secret_warning() {
        let mut panel = GitPanel {
            secret_warning: Some(vec![secret("a", 1)]),
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::OpDone(Ok(OpOutcome::Changed)));
        assert!(panel.secret_warning.is_none());
    }

    #[test]
    fn secret_warning_texts() {
        assert_eq!(
            secret_warning_title(1),
            "Possível segredo em 1 linha preparada"
        );
        assert_eq!(
            secret_warning_title(3),
            "Possíveis segredos em 3 linhas preparadas"
        );
        assert_eq!(
            secret_warning_title(MAX_STAGED_SECRETS),
            format!("Possíveis segredos em {MAX_STAGED_SECRETS} ou mais linhas preparadas")
        );
        assert_eq!(secret_more_label(4), None);
        assert_eq!(secret_more_label(6).as_deref(), Some("e mais 2"));
        assert_eq!(secret_location(&secret("src/a.rs", 12)), "src/a.rs:12");
    }

    #[test]
    fn split_path_separates_name_and_dir() {
        assert_eq!(split_path("a/b/c.rs"), ("c.rs", "a/b"));
        assert_eq!(split_path("top.rs"), ("top.rs", ""));
    }

    fn scope_file(path: &str, kind: ChangeKind) -> git::ScopeFile {
        git::ScopeFile {
            path: path.to_string(),
            orig_path: None,
            kind,
        }
    }

    fn base_files() -> ScopeFiles {
        ScopeFiles {
            files: vec![
                scope_file("src/lib.rs", ChangeKind::Modified),
                git::ScopeFile {
                    path: "src/new.rs".into(),
                    orig_path: Some("src/old.rs".into()),
                    kind: ChangeKind::Renamed,
                },
            ],
            truncated: false,
        }
    }

    #[test]
    fn scope_rows_per_scope() {
        let st = sample();
        assert!(scope_rows(&Scope::Changes, &st, None).is_empty());

        let staged = scope_rows(&Scope::Staged, &st, None);
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].sel.path, "src/both.rs");
        assert_eq!(staged[0].sel.side, DiffSide::Staged);

        // Nao commitadas: o diff contra HEAD e os nao rastreados no fim.
        let files = ScopeFiles {
            files: vec![
                scope_file("src/both.rs", ChangeKind::Modified),
                scope_file("README.md", ChangeKind::Modified),
            ],
            truncated: false,
        };
        let rows = scope_rows(&Scope::Uncommitted, &st, Some(&files));
        let got: Vec<(&str, &DiffSide)> = rows
            .iter()
            .map(|r| (r.sel.path.as_str(), &r.sel.side))
            .collect();
        assert_eq!(
            got,
            vec![
                ("src/both.rs", &DiffSide::Uncommitted),
                ("README.md", &DiffSide::Uncommitted),
                ("new.txt", &DiffSide::Untracked),
            ]
        );
        // Antes da leitura, nada aparece (nem os nao rastreados sozinhos).
        assert!(scope_rows(&Scope::Uncommitted, &st, None).is_empty());

        let base = Scope::AgainstBase("main".into());
        let rows = scope_rows(&base, &st, Some(&base_files()));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].sel.orig_path.as_deref(), Some("src/old.rs"));
        assert_eq!(rows[1].sel.side, DiffSide::AgainstBase("main".into()));
        assert_eq!(rows[1].kind, Some(ChangeKind::Renamed));
    }

    #[test]
    fn reconcile_rows_keeps_or_falls_back() {
        let st = sample();
        let rows = scope_rows(&Scope::AgainstBase("main".into()), &st, Some(&base_files()));
        let second = rows[1].sel.clone();
        assert_eq!(reconcile_rows(&rows, Some(&second)), Some(second));
        let other_side = Selection {
            side: DiffSide::Uncommitted,
            ..rows[1].sel.clone()
        };
        assert_eq!(
            reconcile_rows(&rows, Some(&other_side)),
            Some(rows[0].sel.clone())
        );
        assert_eq!(reconcile_rows(&[], Some(&other_side)), None);
    }

    #[test]
    fn switching_scope_lists_the_branch_against_the_base() {
        let mut panel = GitPanel {
            open: true,
            root: Some(PathBuf::from("/repo")),
            status: Some(Ok(sample())),
            selected: Some(unstaged("README.md")),
            bases: vec!["main".into(), "origin/main".into()],
            ..GitPanel::default()
        };
        let base = Scope::AgainstBase("main".into());
        let _ = panel.update(Msg::SetScope(base.clone()));
        assert_eq!(panel.scope, base);
        assert!(panel.selected.is_none());
        assert!(panel.scope_files.is_none());
        let generation = panel.scope_generation;

        // Resposta atrasada de outro escopo e ignorada.
        let _ = panel.update(Msg::ScopeFilesLoaded(
            generation,
            Scope::Uncommitted,
            Ok(base_files()),
        ));
        assert!(panel.scope_files.is_none());
        let _ = panel.update(Msg::ScopeFilesLoaded(
            generation - 1,
            base.clone(),
            Ok(base_files()),
        ));
        assert!(panel.scope_files.is_none());

        let _ = panel.update(Msg::ScopeFilesLoaded(generation, base, Ok(base_files())));
        let sel = panel.selected.clone().unwrap();
        assert_eq!(sel.path, "src/lib.rs");
        assert_eq!(sel.side, DiffSide::AgainstBase("main".into()));
        assert!(panel.diff_loading);

        // Voltar para Alteracoes cai no primeiro arquivo dos grupos.
        let _ = panel.update(Msg::SetScope(Scope::Changes));
        assert!(panel.scope_files.is_none());
        assert_eq!(panel.selected.unwrap().side, DiffSide::Staged);
    }

    #[test]
    fn staged_scope_selects_only_staged_files() {
        let mut panel = GitPanel {
            open: true,
            root: Some(PathBuf::from("/repo")),
            status: Some(Ok(sample())),
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::SetScope(Scope::Staged));
        assert_eq!(panel.selected.as_ref().unwrap().path, "src/both.rs");
        // A atualizacao do status mantem o escopo.
        let generation = panel.status_generation;
        let _ = panel.update(Msg::StatusLoaded(
            generation,
            Ok((PathBuf::from("/repo"), sample())),
        ));
        assert_eq!(panel.selected.unwrap().side, DiffSide::Staged);
    }

    #[test]
    fn bases_follow_the_latest_request() {
        let mut panel = GitPanel {
            open: true,
            bases_generation: 3,
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::BasesLoaded(2, vec!["old".into()]));
        assert!(panel.bases.is_empty());
        let _ = panel.update(Msg::BasesLoaded(3, vec!["main".into()]));
        assert_eq!(panel.bases, vec!["main".to_string()]);
    }

    #[test]
    fn group_titles_have_english_text() {
        for group in Group::ALL {
            assert!(crate::i18n::has_english(group.title()), "{}", group.title());
        }
        assert_eq!(
            crate::i18n::translate(crate::i18n::Language::English, Group::Untracked.title()),
            "Untracked"
        );
    }

    #[test]
    fn scope_texts() {
        let base = Scope::AgainstBase("origin/main".into());
        assert_eq!(base.title(), "Contra origin/main");
        assert_eq!(base.empty_text(), "Sem diferenças contra origin/main");
        assert_eq!(Scope::Uncommitted.title(), "Não commitadas");
        assert_eq!(side_label(&DiffSide::Uncommitted), "Não commitado");
        assert_eq!(
            side_label(&DiffSide::AgainstBase("main".into())),
            "Contra main"
        );
        assert!(base.lists_from_diff() && Scope::Uncommitted.lists_from_diff());
        assert!(!Scope::Staged.lists_from_diff() && !Scope::Changes.lists_from_diff());
    }

    fn mixed() -> RepoStatus {
        status(&[
            "# branch.head main",
            "1 .M N... 100644 100644 100644 a b src/lib.rs",
            "1 .M N... 100644 100644 100644 a b Cargo.lock",
            "1 .M N... 100644 100644 100644 a b tests/cli.rs",
            "1 .M N... 100644 100644 100644 a b web/App.spec.tsx",
            "1 .M N... 100644 100644 100644 a b src/view.rs",
            "2 R. N... 100644 100644 100644 a b R100 src/renamed.rs",
            "src/OldName.rs",
        ])
    }

    fn paths<'a>(entries: &[&'a StatusEntry]) -> Vec<&'a str> {
        entries.iter().map(|e| e.path.as_str()).collect()
    }

    #[test]
    fn collapsing_keeps_code_on_top() {
        let st = mixed();
        let listing = list_group(Group::Unstaged.entries(&st), true, "");
        assert_eq!(paths(&listing.main), vec!["src/lib.rs", "src/view.rs"]);
        assert_eq!(
            paths(&listing.folded),
            vec!["Cargo.lock", "tests/cli.rs", "web/App.spec.tsx"]
        );
        assert_eq!(listing.len(), 5);

        let flat = list_group(Group::Unstaged.entries(&st), false, "");
        assert!(flat.folded.is_empty());
        assert_eq!(flat.main.len(), 5);
    }

    #[test]
    fn filter_finds_collapsed_files_and_renames() {
        let st = mixed();
        let listing = list_group(Group::Unstaged.entries(&st), true, "  SPEC ");
        assert!(listing.main.is_empty());
        assert_eq!(paths(&listing.folded), vec!["web/App.spec.tsx"]);

        let listing = list_group(Group::Unstaged.entries(&st), true, "lib");
        assert_eq!(paths(&listing.main), vec!["src/lib.rs"]);
        assert!(listing.folded.is_empty());

        // A origem de uma renomeacao tambem conta.
        let listing = list_group(Group::Staged.entries(&st), true, "oldname");
        assert_eq!(paths(&listing.main), vec!["src/renamed.rs"]);

        assert!(list_group(Group::Unstaged.entries(&st), true, "nada-assim").is_empty());
    }

    #[test]
    fn list_tools_messages_update_the_panel() {
        let mut panel = GitPanel::default();
        panel.set_collapse_generated(true);
        let _ = panel.update(Msg::ToggleCollapseGenerated);
        assert!(!panel.collapse_generated);
        let _ = panel.update(Msg::FilterInput("src".into()));
        assert_eq!(panel.filter, "src");
        let _ = panel.update(Msg::ToggleFold(Group::Staged));
        assert_eq!(panel.unfolded, vec![Group::Staged]);
        let _ = panel.update(Msg::ToggleFold(Group::Staged));
        assert!(panel.unfolded.is_empty());
    }

    #[test]
    fn stale_responses_are_ignored() {
        let mut panel = GitPanel {
            open: true,
            status_generation: 5,
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::StatusLoaded(4, Ok((PathBuf::from("/repo"), sample()))));
        assert!(panel.status.is_none());

        let _ = panel.update(Msg::StatusLoaded(5, Err(GitError::NotARepository)));
        assert_eq!(panel.status, Some(Err(GitError::NotARepository)));
    }

    #[test]
    fn close_invalidates_in_flight_reads() {
        let mut panel = GitPanel {
            open: true,
            status_generation: 1,
            ..GitPanel::default()
        };
        panel.close();
        let _ = panel.update(Msg::StatusLoaded(1, Ok((PathBuf::from("/r"), sample()))));
        assert!(panel.status.is_none());
        assert!(!panel.is_open());
    }

    #[test]
    fn branch_ops_report_and_clear_the_name() {
        let mut panel = GitPanel {
            busy: true,
            new_branch: "feat/x".into(),
            confirm_remove: Some(PathBuf::from("/r-x")),
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::OpDone(Ok(OpOutcome::Switched("feat/x".into()))));
        assert!(!panel.busy);
        assert!(panel.new_branch.is_empty());
        assert!(panel.confirm_remove.is_none());
        assert_eq!(panel.notice.as_ref().unwrap().text, "Agora em feat/x");

        panel.new_branch = "nome-ruim".into();
        let _ = panel.update(Msg::OpDone(Err(GitError::Failed(
            "Nome de branch inválido: a..b".into(),
        ))));
        assert_eq!(panel.new_branch, "nome-ruim", "o nome fica para corrigir");
        assert!(panel.notice.as_ref().unwrap().is_error);

        assert_eq!(
            OpOutcome::WorktreeRemoved.notice().as_deref(),
            Some("Worktree removida")
        );
        assert_eq!(OpOutcome::Changed.notice(), None);
    }

    #[test]
    fn empty_branch_name_does_nothing() {
        let mut panel = GitPanel {
            open: true,
            root: Some(PathBuf::from("/r")),
            new_branch: "   ".into(),
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::CreateBranch);
        let _ = panel.update(Msg::CreateWorktree);
        assert!(!panel.busy);
    }

    #[test]
    fn remove_needs_a_second_click() {
        let mut panel = GitPanel::default();
        let _ = panel.update(Msg::ArmRemove(PathBuf::from("/r-x")));
        assert_eq!(panel.confirm_remove, Some(PathBuf::from("/r-x")));
        let _ = panel.update(Msg::ShowView(View::Changes));
        assert!(panel.confirm_remove.is_none());
    }

    #[test]
    fn stale_branch_lists_are_ignored() {
        let mut panel = GitPanel {
            open: true,
            view: View::Branches,
            branches_generation: 3,
            branches_loading: true,
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::BranchesLoaded(2, Ok(BranchData::default())));
        assert!(panel.branches.is_none());
        assert!(panel.branches_loading);
        let _ = panel.update(Msg::BranchesLoaded(3, Ok(BranchData::default())));
        assert_eq!(panel.branches, Some(Ok(BranchData::default())));
        assert!(!panel.branches_loading);
        panel.close();
        let _ = panel.update(Msg::BranchesLoaded(3, Err(GitError::NotARepository)));
        assert_eq!(panel.branches, Some(Ok(BranchData::default())));
    }

    fn review_sample() -> RepoStatus {
        status(&[
            "# branch.head main",
            "# branch.oid 1234567",
            "1 M. N... 100644 100644 100644 a b ok.rs",
            "1 .M N... 100644 100644 100644 a b a.rs",
            "1 .M N... 100644 100644 100644 a b b.rs",
            "1 .D N... 100644 100644 000000 a b c.rs",
            "? novo.txt",
        ])
    }

    fn unstaged(path: &str) -> Selection {
        Selection {
            path: path.into(),
            orig_path: None,
            side: DiffSide::Unstaged,
        }
    }

    #[test]
    fn review_moves_to_the_next_file_of_the_same_group() {
        let st = review_sample();
        assert_eq!(
            next_in_group(&st, &unstaged("a.rs")),
            Some(unstaged("b.rs"))
        );
        assert_eq!(
            next_in_group(&st, &unstaged("c.rs")),
            Some(unstaged("b.rs"))
        );
        let only_new = Selection {
            path: "novo.txt".into(),
            orig_path: None,
            side: DiffSide::Untracked,
        };
        assert_eq!(next_in_group(&st, &only_new), None);
        assert!(is_listed(&st, &unstaged("b.rs")));
        assert!(!is_listed(&st, &unstaged("ok.rs")));
    }

    #[test]
    fn discard_needs_a_second_click_on_the_same_file() {
        let mut panel = GitPanel {
            open: true,
            root: Some(PathBuf::from("/nao-existe")),
            status: Some(Ok(review_sample())),
            ..GitPanel::default()
        };
        // Sem armar, nada acontece.
        let _ = panel.update(Msg::Discard(unstaged("a.rs")));
        assert!(!panel.busy);
        // Armado em outro arquivo, tambem nao.
        let _ = panel.update(Msg::ArmDiscard(unstaged("b.rs")));
        let _ = panel.update(Msg::Discard(unstaged("a.rs")));
        assert!(!panel.busy);
        // Trocar de arquivo desarma.
        let _ = panel.update(Msg::Select(unstaged("a.rs")));
        assert!(panel.confirm_discard.is_none());
        // Preparados nao se descartam.
        let staged = Selection {
            path: "ok.rs".into(),
            orig_path: None,
            side: DiffSide::Staged,
        };
        assert!(!can_discard(&staged));
        let _ = panel.update(Msg::ArmDiscard(staged.clone()));
        let _ = panel.update(Msg::Discard(staged));
        assert!(!panel.busy);
        // Armado no mesmo arquivo, roda e guarda o proximo.
        let _ = panel.update(Msg::ArmDiscard(unstaged("a.rs")));
        let _ = panel.update(Msg::Discard(unstaged("a.rs")));
        assert!(panel.busy);
        assert_eq!(panel.pending_next, Some(unstaged("b.rs")));
    }

    #[test]
    fn approve_keeps_reviewing_in_place() {
        let mut panel = GitPanel {
            open: true,
            status_generation: 1,
            root: Some(PathBuf::from("/nao-existe")),
            status: Some(Ok(review_sample())),
            selected: Some(unstaged("a.rs")),
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::Approve(unstaged("a.rs")));
        assert!(panel.busy);
        assert_eq!(panel.pending_next, Some(unstaged("b.rs")));
        let _ = panel.update(Msg::OpDone(Ok(OpOutcome::Changed)));
        // A releitura depois da operacao cai no proximo arquivo, nao no topo da lista.
        let generation = panel.status_generation;
        let after = status(&[
            "# branch.head main",
            "# branch.oid 1234567",
            "1 M. N... 100644 100644 100644 a b ok.rs",
            "1 M. N... 100644 100644 100644 a b a.rs",
            "1 .M N... 100644 100644 100644 a b b.rs",
        ]);
        let _ = panel.update(Msg::StatusLoaded(
            generation,
            Ok((PathBuf::from("/nao-existe"), after)),
        ));
        assert_eq!(panel.selected, Some(unstaged("b.rs")));
        assert!(panel.pending_next.is_none());
    }

    #[test]
    fn failed_review_op_forgets_the_next_file() {
        let mut panel = GitPanel {
            busy: true,
            pending_next: Some(unstaged("b.rs")),
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::OpDone(Err(GitError::Failed("x".into()))));
        assert!(panel.pending_next.is_none());
        assert_eq!(
            OpOutcome::Discarded("src/a.rs".into()).notice().as_deref(),
            Some("Alterações descartadas em a.rs")
        );
    }
    #[test]
    fn selection_for_file_prefers_unstaged_then_staged_and_untracked() {
        let st = status(&[
            "# branch.head main",
            "1 MM N... 100644 100644 100644 a b src/both.rs",
            "1 M. N... 100644 100644 100644 a b staged.rs",
            "? new.txt",
        ]);
        let root = Path::new("/repo");
        let pick = |f: &str| selection_for_file(&st, root, &root.join(f));
        assert_eq!(
            pick("src/both.rs").map(|s| s.side),
            Some(DiffSide::Unstaged)
        );
        assert_eq!(pick("staged.rs").map(|s| s.side), Some(DiffSide::Staged));
        assert_eq!(pick("new.txt").map(|s| s.side), Some(DiffSide::Untracked));
        assert!(pick("intacto.rs").is_none());
    }

    #[test]
    fn open_at_selects_the_requested_file_when_status_arrives() {
        let mut panel = GitPanel::default();
        let _ = panel.open_at(
            Some(PathBuf::from("/repo")),
            PathBuf::from("/repo/README.md"),
        );
        assert_eq!(panel.view, View::Changes);
        let generation = panel.status_generation;
        let _ = panel.update(Msg::StatusLoaded(
            generation,
            Ok((PathBuf::from("/repo"), sample())),
        ));
        assert_eq!(panel.selected, Some(unstaged("README.md")));
        assert!(panel.pending_focus.is_none());
    }

    #[test]
    fn open_at_returns_to_the_changes_scope() {
        let mut panel = GitPanel {
            cwd: Some(PathBuf::from("/repo")),
            scope: Scope::AgainstBase("main".into()),
            scope_files: Some(Ok(ScopeFiles::default())),
            ..Default::default()
        };
        let _ = panel.open_at(
            Some(PathBuf::from("/repo")),
            PathBuf::from("/repo/README.md"),
        );
        assert_eq!(panel.scope, Scope::Changes);
        assert!(panel.scope_files.is_none());
        let generation = panel.status_generation;
        let _ = panel.update(Msg::StatusLoaded(
            generation,
            Ok((PathBuf::from("/repo"), sample())),
        ));
        assert_eq!(panel.selected, Some(unstaged("README.md")));
    }

    #[test]
    fn current_scope_summary_lists_deduped_files_for_active_scope() {
        let mut panel = GitPanel::default();
        assert!(panel.current_scope_summary().is_none());
        panel.root = Some(PathBuf::from("/repo"));
        panel.status = Some(Ok(sample()));
        panel.scope = Scope::Changes;
        let (root, title, files) = panel.current_scope_summary().unwrap();
        assert_eq!(root, PathBuf::from("/repo"));
        assert!(!title.is_empty());
        assert!(!files.is_empty());

        panel.scope = Scope::Staged;
        let (_, _, staged_files) = panel.current_scope_summary().unwrap();
        assert!(staged_files.len() <= files.len());
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use orbit_host::activity::Recorder;

    #[test]
    fn a_commit_from_the_git_panel_reaches_the_recorder() {
        let dir = std::env::temp_dir().join(format!("orbit-gitpanel-{}", uuid::Uuid::new_v4()));
        let root = dir.join("project");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let status = orbit_core::git::git_command(&root).args(args).status();
            assert!(status.unwrap().success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&["add", "a.txt"]);
        let recorder = Recorder::start(&dir.join("config"), true);
        commit_and_record(&root, "add a", &recorder).unwrap();
        let days = recorder.snapshot().unwrap().days();
        assert_eq!(days.values().next().unwrap().commits, 1);
        drop(recorder);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
