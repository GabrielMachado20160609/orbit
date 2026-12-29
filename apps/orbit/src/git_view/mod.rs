//! Area de Git em tela cheia, no modelo dos clientes de git de mesa: barra lateral com
//! alteracoes locais, todos os commits, branches, remotos, tags e stashes; historico com
//! grafo de branches; detalhe do commit; preparo por arquivo, trecho ou linha; commit;
//! buscar, puxar, enviar e stash.
//!
//! Todo `git` roda numa thread propria por pedido ([`git_panel::run_blocking`]); cada
//! leitura leva uma geracao e respostas velhas sao descartadas. Acoes que apagam ou
//! sobrescrevem trabalho passam por uma confirmacao na tela.

mod graph;
mod prs;
mod syntax;
mod view;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use iced::widget::{scrollable, text_editor, text_input};
use iced::Task;
use orbit_core::git::{self, DiffSide, FileDiff, GitError, RepoStatus, ScopeFiles, Worktree};
use orbit_core::git_conflict::{self, Choice, ConflictFile};
use orbit_core::git_extras::{self, PullRequest, Submodule};
use orbit_core::git_files::{self, BlameRow, BlobText, CommitFileDiff, FileCommit};
use orbit_core::git_history::{
    self, CommitDetail, CommitInfo, GraphRow, HunkAction, InProgress, RefLabel, RepoRefs,
    ResetMode, StashEntry,
};
use orbit_core::git_rebase::{self, RebaseAction, RebaseStep};
use orbit_core::secrets::StagedSecret;

use crate::diff_comments::DiffComments;
use crate::git_panel::run_blocking;
use crate::i18n::{tr, trf};

pub use view::sidebar;

/// Intervalo da atualizacao automatica enquanto a area esta na tela.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(4);
/// Altura de uma linha do historico (o grafo e desenhado nessa altura).
pub const ROW_HEIGHT: f32 = 28.0;
/// Janela para dois cliques contarem como clique duplo.
const DOUBLE_CLICK: Duration = Duration::from_millis(420);

pub fn commit_list_id() -> scrollable::Id {
    scrollable::Id::new("orbit-git-commits")
}

pub fn summary_input_id() -> text_input::Id {
    text_input::Id::new("orbit-git-summary")
}

pub fn dialog_input_id() -> text_input::Id {
    text_input::Id::new("orbit-git-dialog")
}

/// O que ocupa a area principal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Alteracoes locais: arquivos, diff e caixa de commit.
    #[default]
    Changes,
    /// Todos os commits com o grafo.
    History,
    /// Historico e blame de um arquivo.
    File,
}

/// Aba da tela de um arquivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileTab {
    #[default]
    History,
    Blame,
}

/// Arquivo aberto na tela de historico e blame.
#[derive(Debug, Clone)]
pub struct FileState {
    pub path: String,
    /// Versao de onde o historico e o blame partem; `None` e o HEAD.
    pub rev: Option<String>,
    pub tab: FileTab,
    /// Tela de onde veio, para o Voltar.
    pub back: Mode,
    pub commits: Option<Result<Vec<FileCommit>, GitError>>,
    pub selected: Option<usize>,
    pub diff: Option<Result<FileDiff, GitError>>,
    pub blame: Option<Result<Vec<BlameRow>, GitError>>,
}

/// Aba do detalhe do commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailTab {
    #[default]
    Commit,
    Changes,
    /// Todos os arquivos do commit, com o conteudo de cada um naquela versao.
    Tree,
}

/// Como o diff aparece: uma coluna so ou a versao antiga ao lado da nova.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffLayout {
    #[default]
    Unified,
    Split,
}

/// Arvore de arquivos de um commit e o arquivo aberto nela.
#[derive(Debug, Clone, Default)]
pub struct TreeState {
    pub oid: String,
    pub paths: Vec<String>,
    pub truncated: bool,
    pub loading: bool,
    pub error: Option<GitError>,
    /// Pastas abertas, pelo caminho completo.
    pub open_dirs: HashSet<String>,
    pub selected: Option<String>,
    pub content: Option<Result<BlobText, GitError>>,
}

/// Arquivo de alteracoes locais em revisao.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSel {
    pub path: String,
    pub orig_path: Option<String>,
    pub side: DiffSide,
}

/// Secoes da barra lateral que podem ser recolhidas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Favorites,
    Branches,
    Remotes,
    Tags,
    Stashes,
    Submodules,
    Worktrees,
    PullRequests,
}

/// Item escolhido na barra lateral; mostra as acoes dele logo abaixo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideItem {
    Local(String),
    Remote(String),
    Tag(String),
    Stash(String),
    Submodule(String),
    Worktree(PathBuf),
    PullRequest(u64),
}

/// Operacao que escreve no repositorio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Fetch,
    Pull {
        rebase: bool,
    },
    Push {
        force: bool,
    },
    StashSave(String),
    StashApply {
        selector: String,
        pop: bool,
    },
    StashDrop(String),
    Checkout(String),
    CheckoutRemote {
        name: String,
        local_exists: bool,
    },
    CheckoutDetached(String),
    CreateBranch {
        name: String,
        at: Option<String>,
        checkout: bool,
    },
    DeleteBranch {
        name: String,
        force: bool,
    },
    DeleteRemoteBranch(String),
    CreateTag {
        name: String,
        at: String,
    },
    DeleteTag(String),
    Merge(String),
    Rebase(String),
    CherryPick(String),
    Revert(String),
    Reset {
        oid: String,
        mode: ResetMode,
    },
    Stage(Vec<String>),
    StageAll,
    Unstage(Vec<String>),
    UnstageAll,
    Discard {
        tracked: Vec<String>,
        untracked: Vec<String>,
    },
    Hunk {
        path: String,
        header: String,
        lines: Option<Vec<usize>>,
        action: HunkAction,
    },
    Commit {
        message: String,
        amend: bool,
    },
    /// Rebase interativo da branch atual sobre `base` com os passos escolhidos.
    InteractiveRebase {
        base: String,
        steps: Vec<RebaseStep>,
    },
    /// Grava o arquivo com os conflitos resolvidos e o prepara.
    SaveResolution {
        path: String,
        content: String,
    },
    Resolve {
        path: String,
        ours: bool,
    },
    Finish {
        op: InProgress,
        abort: bool,
    },
    /// Marca ou desmarca uma branch (ref completa) como favorita.
    Favorite {
        refname: String,
        on: bool,
    },
    /// Mescla `source` em `target`, fazendo checkout de `target` antes se precisar.
    MergeInto {
        source: String,
        target: String,
    },
    /// Rebase de `branch` sobre `onto`, fazendo checkout de `branch` antes se precisar.
    RebaseOnto {
        branch: String,
        onto: String,
    },
    /// Baixa o submodulo ou o poe no commit que o repositorio espera.
    UpdateSubmodule(String),
    RemoveWorktree(PathBuf),
}

impl Op {
    /// Texto da barra enquanto roda.
    fn busy_label(&self) -> String {
        match self {
            Op::Fetch => tr("Baixando dos remotos...").into(),
            Op::Pull { .. } => tr("Puxando...").into(),
            Op::Push { .. } => tr("Enviando...").into(),
            Op::Commit { .. } => tr("Fazendo commit...").into(),
            _ => tr("Aplicando...").into(),
        }
    }

    /// Operacoes de rede ou que mexem no HEAD relem o historico depois.
    fn changes_history(&self) -> bool {
        !matches!(
            self,
            Op::Stage(_)
                | Op::StageAll
                | Op::Unstage(_)
                | Op::UnstageAll
                | Op::Discard { .. }
                | Op::Hunk { .. }
                | Op::Resolve { .. }
                | Op::SaveResolution { .. }
                | Op::Favorite { .. }
        )
    }

    fn run(&self, root: &Path, refs: &RepoRefs, has_head: bool) -> Result<String, GitError> {
        use git_history as h;
        match self {
            Op::Fetch => h::fetch_all(root).map(|_| tr("Remotos atualizados").into()),
            Op::Pull { rebase } => h::pull(root, *rebase).map(|_| tr("Branch atualizada").into()),
            Op::Push { force } => {
                let head = refs.head_ref().ok_or_else(|| {
                    GitError::Failed(tr("Faça checkout de uma branch para enviar").into())
                })?;
                h::push(
                    root,
                    &head.name,
                    head.upstream.is_some() && !head.gone,
                    refs.default_remote(),
                    *force,
                )
                .map(|_| trf("{name} enviada", &[("name", &head.name)]))
            }
            Op::StashSave(message) => {
                h::stash_save(root, message).map(|_| tr("Alterações guardadas no stash").into())
            }
            Op::StashApply { selector, pop } => {
                h::stash_apply(root, selector, *pop).map(|_| tr("Stash aplicado").into())
            }
            Op::StashDrop(selector) => {
                h::stash_drop(root, selector).map(|_| tr("Stash apagado").into())
            }
            Op::Checkout(name) => {
                git::switch_branch(root, name).map(|_| trf("Agora em {name}", &[("name", name)]))
            }
            Op::CheckoutRemote { name, local_exists } => {
                h::checkout_remote(root, name, *local_exists)
                    .map(|local| trf("Agora em {name}", &[("name", &local)]))
            }
            Op::CheckoutDetached(oid) => h::checkout_detached(root, oid).map(|_| {
                trf(
                    "HEAD solto em {oid}",
                    &[("oid", &git_history::short_oid(oid))],
                )
            }),
            Op::CreateBranch { name, at, checkout } => {
                h::create_branch_at(root, name, at.as_deref(), *checkout)
                    .map(|name| trf("Branch {name} criada", &[("name", &name)]))
            }
            Op::DeleteBranch { name, force } => h::delete_branch(root, name, *force)
                .map(|_| trf("Branch {name} apagada", &[("name", name)])),
            Op::DeleteRemoteBranch(name) => h::delete_remote_branch(root, name)
                .map(|_| trf("Branch {name} apagada", &[("name", name)])),
            Op::CreateTag { name, at } => {
                h::create_tag(root, name, at).map(|_| trf("Tag {name} criada", &[("name", name)]))
            }
            Op::DeleteTag(name) => {
                h::delete_tag(root, name).map(|_| trf("Tag {name} apagada", &[("name", name)]))
            }
            Op::Merge(name) => {
                h::merge(root, name).map(|_| trf("{name} mesclada", &[("name", name)]))
            }
            Op::Rebase(name) => h::rebase_onto(root, name)
                .map(|_| trf("Rebase sobre {name} feito", &[("name", name)])),
            Op::CherryPick(oid) => h::cherry_pick(root, oid).map(|_| {
                trf(
                    "{oid} aplicado na branch atual",
                    &[("oid", &git_history::short_oid(oid))],
                )
            }),
            Op::Revert(oid) => h::revert(root, oid)
                .map(|_| trf("{oid} revertido", &[("oid", &git_history::short_oid(oid))])),
            Op::Reset { oid, mode } => h::reset_to(root, oid, *mode).map(|_| {
                trf(
                    "Branch movida para {oid}",
                    &[("oid", &git_history::short_oid(oid))],
                )
            }),
            Op::Stage(paths) => git::stage(root, paths).map(|_| String::new()),
            Op::StageAll => git::stage(root, &[".".to_string()]).map(|_| String::new()),
            Op::Unstage(paths) => git::unstage(root, paths, has_head).map(|_| String::new()),
            Op::UnstageAll => git::unstage_all(root, has_head).map(|_| String::new()),
            Op::Discard { tracked, untracked } => {
                if !tracked.is_empty() {
                    git::discard_tracked(root, tracked)?;
                }
                if !untracked.is_empty() {
                    git::discard_untracked(root, untracked)?;
                }
                Ok(tr("Alterações descartadas").into())
            }
            Op::Hunk {
                path,
                header,
                lines,
                action,
            } => h::apply_hunk(root, path, header, lines.as_deref(), *action).map(|_| {
                if *action == HunkAction::Discard {
                    tr("Trecho descartado").into()
                } else {
                    String::new()
                }
            }),
            Op::Commit { message, amend } => h::commit_with(root, message, *amend)
                .map(|oid| trf("Commit {oid} criado", &[("oid", &oid)])),
            Op::InteractiveRebase { base, steps } => {
                git_rebase::run_interactive_rebase(root, base, steps)
                    .map(|_| tr("Rebase interativo concluído").into())
            }
            Op::SaveResolution { path, content } => {
                git_conflict::save_resolution(root, path, content)
                    .map(|_| trf("{path} resolvido", &[("path", path)]))
            }
            Op::Resolve { path, ours } => h::resolve_with_side(root, path, *ours)
                .map(|_| trf("{path} resolvido", &[("path", path)])),
            Op::MergeInto { source, target } => {
                if refs.head_branch.as_deref() != Some(target.as_str()) {
                    git::switch_branch(root, target)?;
                }
                h::merge(root, source).map(|_| {
                    trf(
                        "{source} mesclada em {target}",
                        &[("source", source), ("target", target)],
                    )
                })
            }
            Op::RebaseOnto { branch, onto } => {
                if refs.head_branch.as_deref() != Some(branch.as_str()) {
                    git::switch_branch(root, branch)?;
                }
                h::rebase_onto(root, onto).map(|_| {
                    trf(
                        "Rebase de {branch} sobre {onto} feito",
                        &[("branch", branch), ("onto", onto)],
                    )
                })
            }
            Op::UpdateSubmodule(path) => git_extras::update_submodule(root, path)
                .map(|_| trf("Submódulo {path} atualizado", &[("path", path)])),
            Op::RemoveWorktree(path) => git::remove_worktree(root, path).map(|_| {
                trf(
                    "Worktree {path} removida",
                    &[("path", &path.display().to_string())],
                )
            }),
            Op::Favorite { refname, on } => {
                git_files::set_favorite(root, refname, *on).map(|_| String::new())
            }
            Op::Finish { op, abort } => h::finish_in_progress(root, *op, *abort).map(|_| {
                if *abort {
                    tr("Operação abortada").into()
                } else {
                    tr("Operação concluída").into()
                }
            }),
        }
    }
}

/// Janela sobre a area: pede um nome, uma escolha ou uma confirmacao.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    NewBranch {
        name: String,
        at: Option<String>,
        checkout: bool,
    },
    NewTag {
        name: String,
        at: String,
    },
    Stash {
        message: String,
    },
    Pull {
        rebase: bool,
    },
    Push {
        force: bool,
    },
    Confirm(Confirm),
    /// Escolha do tipo de reset para um commit.
    Reset(String),
    /// Rebase interativo: um passo por commit depois de `base`, do mais velho ao mais novo.
    Rebase {
        base: String,
        steps: Vec<RebaseStep>,
    },
    /// Segredos nas linhas preparadas: revisar ou commitar mesmo assim.
    Secrets(Vec<StagedSecret>),
    /// Uma branch solta sobre outra: mesclar ou fazer rebase.
    Drop {
        source: String,
        target: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm {
    pub title: String,
    pub body: String,
    pub action: String,
    /// Pinta o botao de perigo (apaga ou sobrescreve trabalho).
    pub danger: bool,
    pub op: Op,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub is_error: bool,
}

/// Conflitos de um arquivo e a escolha feita para cada um.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeState {
    pub path: String,
    pub file: ConflictFile,
    pub choices: Vec<Option<Choice>>,
    /// Texto digitado na coluna do meio; vence a escolha do mesmo conflito.
    pub custom: Vec<Option<String>>,
}

impl MergeState {
    pub fn new(path: String, file: ConflictFile) -> Self {
        let n = file.conflict_count();
        Self {
            path,
            file,
            choices: vec![None; n],
            custom: vec![None; n],
        }
    }

    fn is_resolved(&self, index: usize) -> bool {
        self.custom.get(index).is_some_and(Option::is_some)
            || self.choices.get(index).is_some_and(Option::is_some)
    }

    pub fn chosen(&self) -> usize {
        (0..self.choices.len())
            .filter(|i| self.is_resolved(*i))
            .count()
    }

    pub fn complete(&self) -> bool {
        !self.choices.is_empty() && (0..self.choices.len()).all(|i| self.is_resolved(i))
    }

    /// Linhas que ficam no lugar do conflito `index`: o texto digitado ou a escolha.
    pub fn result_lines(&self, index: usize) -> Option<Vec<String>> {
        if let Some(Some(typed)) = self.custom.get(index) {
            return Some(typed_lines(typed));
        }
        let choice = self.choices.get(index).copied().flatten()?;
        self.file
            .conflicts()
            .nth(index)
            .map(|c| c.lines_for(choice))
    }

    /// O arquivo com tudo resolvido como esta na tela.
    pub fn resolved_text(&self) -> String {
        let picks: Vec<Option<Vec<String>>> = (0..self.choices.len())
            .map(|i| self.result_lines(i))
            .collect();
        self.file.resolve_lines(&picks)
    }
}

/// Linhas de um texto do editor (que sempre termina com uma quebra de linha).
fn typed_lines(text: &str) -> Vec<String> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    if body.is_empty() {
        return Vec::new();
    }
    body.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect()
}

/// Leitura rapida do estado do repositorio (a cada atualizacao).
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub root: PathBuf,
    pub status: RepoStatus,
    pub refs: RepoRefs,
    pub stashes: Vec<StashEntry>,
    pub in_progress: Option<InProgress>,
    pub favorites: Vec<String>,
    pub submodules: Vec<Submodule>,
    pub worktrees: Vec<Worktree>,
}

fn read_snapshot(cwd: &Path) -> Result<Snapshot, GitError> {
    let root = git::discover_root(cwd)?;
    let status = git::read_status(&root)?;
    let refs = git_history::read_refs(&root)?;
    let stashes = git_history::read_stashes(&root).unwrap_or_default();
    let in_progress = git_history::in_progress(&root);
    let favorites = git_files::read_favorites(&root);
    let submodules = git_extras::list_submodules(&root).unwrap_or_default();
    let worktrees = git::list_worktrees(&root).unwrap_or_default();
    Ok(Snapshot {
        root,
        status,
        refs,
        stashes,
        in_progress,
        favorites,
        submodules,
        worktrees,
    })
}

#[derive(Debug, Clone)]
pub enum Msg {
    Noop,
    Refresh,
    Tick,
    SnapshotLoaded(u64, Result<Snapshot, GitError>),
    LogLoaded(u64, usize, Result<Vec<CommitInfo>, GitError>),
    LoadMore,
    SetMode(Mode),
    // Historico
    SelectCommit(String),
    DetailLoaded(u64, Result<(CommitDetail, ScopeFiles), GitError>),
    SetDetailTab(DetailTab),
    SelectDetailFile(String, Option<String>),
    DetailDiffLoaded(u64, Result<FileDiff, GitError>),
    /// Diffs de todos os arquivos do commit, para a aba Commit.
    DetailDiffsLoaded(u64, (Vec<CommitFileDiff>, bool)),
    /// Recolhe ou abre o diff de um arquivo na aba Commit.
    ToggleCommitFile(String),
    SetDiffLayout(DiffLayout),
    TreeLoaded(u64, Result<(Vec<String>, bool), GitError>),
    ToggleTreeDir(String),
    SelectTreeFile(String),
    BlobLoaded(u64, String, Result<BlobText, GitError>),
    /// Abre o historico ou o blame de um arquivo a partir de uma versao (`None`: HEAD).
    OpenFile {
        path: String,
        rev: Option<String>,
        tab: FileTab,
    },
    CloseFile,
    SetFileTab(FileTab),
    FileHistoryLoaded(u64, Result<Vec<FileCommit>, GitError>),
    SelectFileCommit(usize),
    FileDiffLoaded(u64, Result<FileDiff, GitError>),
    BlameLoaded(u64, Result<Vec<BlameRow>, GitError>),
    /// Vai para um commit no historico (do blame ou do historico de um arquivo).
    GotoCommit(String),
    /// Mostra no grafo so estas branches (refs completas); vazio mostra todas.
    GraphOnly(Vec<String>),
    PullRequestsLoaded(PathBuf, Result<Option<Vec<PullRequest>>, String>),
    /// Abre um endereco http(s) no navegador do sistema.
    OpenUrl(String),
    /// Botao apertado numa branch da barra lateral: escolhe e comeca a arrastar.
    SidePress(SideItem),
    /// Botao solto numa branch da barra lateral: solta o que estava sendo arrastado.
    SideRelease(SideItem),
    /// O mouse entrou (`true`) ou saiu de um item da barra lateral.
    SideHover(SideItem, bool),
    /// Botao solto fora de um alvo: cancela o arraste.
    DragEnd,
    /// Comeca a arrastar o passo `n` do rebase interativo.
    RebaseDragStart(usize),
    /// O passo arrastado passou por cima da posicao `n`.
    RebaseDragOver(usize),
    CommitFilter(String),
    CopyText(String),
    // Barra lateral
    SidebarFilter(String),
    ToggleSection(Section),
    ToggleFolder(String),
    SelectSide(SideItem),
    // Alteracoes locais
    SelectChange(ChangeSel),
    ChangeDiffLoaded(u64, ChangeSel, Result<FileDiff, GitError>),
    ConflictLoaded(u64, String, Result<ConflictFile, GitError>),
    /// Escolha para o conflito `n` do arquivo; a mesma escolha de novo desfaz.
    ChooseConflict(usize, Choice),
    /// A mesma escolha para todos os conflitos do arquivo.
    ChooseAll(Choice),
    /// Passa o conflito `n` para edicao livre na coluna do meio.
    EditConflict(usize),
    /// Digitacao no editor do conflito `n`.
    ConflictEdit(usize, text_editor::Action),
    SaveResolution,
    /// Abre o rebase interativo a partir do commit (exclusivo).
    StartRebase(String),
    RebaseLoaded(String, Result<Vec<CommitInfo>, GitError>),
    RebaseSetAction(usize, RebaseAction),
    RebaseMove(usize, bool),
    RebaseMessage(usize, String),
    ToggleLine(usize, usize),
    /// Comentarios nas linhas do diff; tratado pelo app, que conhece os agentes.
    Comment(crate::diff_comments::Msg),
    /// Envia as alterações locais para o agente revisar; tratado pelo app.
    ReviewChangesWithAgent,
    /// Pede ao agente para gerar testes para as alterações locais; tratado pelo app.
    GenerateTestsForDiff,
    ClearLines,
    Summary(String),
    Description(text_editor::Action),
    ToggleAmend,
    AmendMessage(Result<String, GitError>),
    Commit,
    SecretsChecked(Result<Vec<StagedSecret>, GitError>),
    CommitAnyway,
    // Operacoes
    Run(Op),
    OpDone(Op, Result<String, GitError>),
    Open(Dialog),
    DialogText(String),
    DialogToggle,
    DialogSubmit,
    /// Enter com a janela aberta: confirma so as janelas sem campo de texto e sem perigo.
    DialogEnter,
    CloseDialog,
    DismissNotice,
    /// Abre uma aba de terminal na raiz; tratado pelo app.
    OpenTerminal(PathBuf),
}

/// Runs `op`, reporting a commit or amend to the activity recorder.
fn run_and_record(
    op: &Op,
    root: &Path,
    refs: &RepoRefs,
    has_head: bool,
    activity: &orbit_host::activity::ActivityHandle,
) -> Result<String, GitError> {
    let amend = matches!(op, Op::Commit { amend: true, .. });
    // The commit an amend replaces has to be read before it runs.
    let amended_from = (amend && activity.enabled())
        .then(|| orbit_host::activity::head_commit(root))
        .flatten();
    let done = op.run(root, refs, has_head)?;
    // An amend of an unknown commit would count as a new one, so it is not reported.
    if matches!(op, Op::Commit { .. }) && activity.enabled() && amend == amended_from.is_some() {
        if let Some(oid) = orbit_host::activity::head_commit(root) {
            activity.record(orbit_host::activity::ActivityFact::Commit {
                root: root.to_path_buf(),
                oid,
                amended_from,
            });
        }
    }
    Ok(done)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClickTarget {
    Commit(usize),
    Side(usize),
}

pub struct GitView {
    /// Where commits and amends made here are reported.
    pub activity: orbit_host::activity::ActivityHandle,
    cwd: Option<PathBuf>,
    root: Option<PathBuf>,
    error: Option<GitError>,
    loading: bool,
    snapshot_gen: u64,
    log_gen: u64,
    detail_gen: u64,
    diff_gen: u64,
    pub mode: Mode,

    status: Option<RepoStatus>,
    refs: RepoRefs,
    labels: HashMap<String, Vec<RefLabel>>,
    stashes: Vec<StashEntry>,
    in_progress: Option<InProgress>,
    /// Branches favoritas (refs completas), guardadas no `.git/config` do repositorio.
    favorites: Vec<String>,
    submodules: Vec<Submodule>,
    worktrees: Vec<Worktree>,
    /// Pull requests do GitHub; `Ok(None)` quando o repositorio nao e do GitHub.
    prs: Option<Result<Option<Vec<PullRequest>>, String>>,
    prs_loading: bool,
    /// Raiz para a qual os pull requests foram lidos.
    prs_root: Option<PathBuf>,
    /// So estas branches no grafo (refs completas); vazio mostra todas.
    graph_only: Vec<String>,
    file: Option<FileState>,
    file_gen: u64,
    /// Branch sendo arrastada e a branch embaixo do mouse.
    drag: Option<SideItem>,
    drag_over: Option<SideItem>,
    hover_side: Option<SideItem>,
    /// Passo do rebase interativo sendo arrastado.
    rebase_drag: Option<usize>,

    commits: Vec<CommitInfo>,
    graph: Vec<GraphRow>,
    log_loading: bool,
    log_complete: bool,
    /// Chave das refs com que o historico foi lido; mudou, o historico e relido.
    log_key: Option<String>,

    selected_commit: Option<String>,
    detail: Option<CommitDetail>,
    detail_files: Option<ScopeFiles>,
    detail_tab: DetailTab,
    detail_file: Option<(String, Option<String>)>,
    detail_diff: Option<Result<FileDiff, GitError>>,
    /// Diffs de todos os arquivos do commit e se algum ficou de fora.
    detail_diffs: Option<(Vec<CommitFileDiff>, bool)>,
    /// Arquivos recolhidos na aba Commit.
    collapsed_files: HashSet<String>,
    pub diff_layout: DiffLayout,
    tree: Option<TreeState>,
    tree_gen: u64,
    commit_filter: String,

    selected_change: Option<ChangeSel>,
    change_diff: Option<Result<FileDiff, GitError>>,
    /// Linhas escolhidas no diff: (trecho, linha do corpo do trecho).
    selected_lines: BTreeSet<(usize, usize)>,
    /// Comentarios para o agente, por repositorio; o painel Git mostra os mesmos.
    pub comments: DiffComments,
    /// Arquivo em conflito aberto no editor de tres paineis.
    merge: Option<MergeState>,
    /// Editores da coluna do meio, por conflito, quando a pessoa digita o resultado.
    merge_editors: HashMap<usize, text_editor::Content>,
    summary: String,
    description: text_editor::Content,
    amend: bool,

    sidebar_filter: String,
    collapsed: HashSet<Section>,
    closed_folders: HashSet<String>,
    side_item: Option<SideItem>,

    busy: Option<String>,
    notice: Option<(Notice, Instant)>,
    dialog: Option<Dialog>,
    last_click: Option<(ClickTarget, Instant)>,
    /// Cores de sintaxe ja calculadas para o codigo mostrado.
    syntax: syntax::SyntaxCache,
}

impl Default for GitView {
    fn default() -> Self {
        let mut collapsed = HashSet::new();
        collapsed.insert(Section::Tags);
        Self {
            activity: Default::default(),
            cwd: None,
            root: None,
            error: None,
            loading: false,
            snapshot_gen: 0,
            log_gen: 0,
            detail_gen: 0,
            diff_gen: 0,
            mode: Mode::History,
            status: None,
            refs: RepoRefs::default(),
            labels: HashMap::new(),
            stashes: Vec::new(),
            in_progress: None,
            favorites: Vec::new(),
            submodules: Vec::new(),
            worktrees: Vec::new(),
            prs: None,
            prs_loading: false,
            prs_root: None,
            graph_only: Vec::new(),
            file: None,
            file_gen: 0,
            drag: None,
            drag_over: None,
            hover_side: None,
            rebase_drag: None,
            commits: Vec::new(),
            graph: Vec::new(),
            log_loading: false,
            log_complete: false,
            log_key: None,
            selected_commit: None,
            detail: None,
            detail_files: None,
            detail_tab: DetailTab::Commit,
            detail_file: None,
            detail_diff: None,
            detail_diffs: None,
            collapsed_files: HashSet::new(),
            diff_layout: DiffLayout::Unified,
            tree: None,
            tree_gen: 0,
            commit_filter: String::new(),
            selected_change: None,
            change_diff: None,
            selected_lines: BTreeSet::new(),
            comments: DiffComments::default(),
            merge: None,
            merge_editors: HashMap::new(),
            summary: String::new(),
            description: text_editor::Content::new(),
            amend: false,
            sidebar_filter: String::new(),
            collapsed,
            closed_folders: HashSet::new(),
            side_item: None,
            busy: None,
            notice: None,
            dialog: None,
            last_click: None,
            syntax: syntax::SyntaxCache::default(),
        }
    }
}

/// Chave que muda quando qualquer ref aponta para outro commit.
fn refs_key(refs: &RepoRefs) -> String {
    let mut key = refs.head_oid.clone().unwrap_or_default();
    for b in refs.locals.iter().chain(&refs.remotes) {
        key.push_str(&b.name);
        key.push_str(&b.oid);
    }
    for t in &refs.tags {
        key.push_str(&t.name);
        key.push_str(&t.oid);
    }
    key
}

impl GitView {
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Pasta de onde o repositorio foi descoberto.
    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    /// Ainda nao sabe de qual pasta ler.
    pub fn needs_repo(&self) -> bool {
        self.cwd.is_none()
    }

    pub fn has_dialog(&self) -> bool {
        self.dialog.is_some()
    }

    /// Abre (ou reabre) a area para a pasta `cwd`; outro repositorio zera o estado.
    pub fn open(&mut self, cwd: Option<PathBuf>) -> Task<Msg> {
        if cwd.is_some() && self.cwd != cwd {
            let mode = self.mode;
            let diff_layout = self.diff_layout;
            let collapsed = std::mem::take(&mut self.collapsed);
            let comments = std::mem::take(&mut self.comments);
            *self = Self {
                mode,
                diff_layout,
                collapsed,
                comments,
                ..Self::default()
            };
            self.cwd = cwd;
        }
        self.load_snapshot()
    }

    fn load_snapshot(&mut self) -> Task<Msg> {
        let Some(cwd) = self.cwd.clone() else {
            self.error = Some(GitError::NotARepository);
            return Task::none();
        };
        self.snapshot_gen += 1;
        self.loading = true;
        let generation = self.snapshot_gen;
        Task::perform(run_blocking(move || read_snapshot(&cwd)), move |result| {
            Msg::SnapshotLoaded(
                generation,
                result.unwrap_or(Err(GitError::Failed(tr("Leitura interrompida").into()))),
            )
        })
    }

    fn load_log(&mut self, skip: usize) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        if skip == 0 {
            self.log_gen += 1;
        }
        self.log_loading = true;
        let generation = self.log_gen;
        let only = self.graph_only.clone();
        Task::perform(
            run_blocking(move || git_files::read_log_of(&root, &only, skip, git_history::LOG_PAGE)),
            move |result| {
                Msg::LogLoaded(
                    generation,
                    skip,
                    result.unwrap_or(Err(GitError::Failed(tr("Leitura interrompida").into()))),
                )
            },
        )
    }

    fn load_detail(&mut self, oid: String) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        self.detail_gen += 1;
        let generation = self.detail_gen;
        Task::perform(
            run_blocking(move || {
                let detail = git_history::read_commit(&root, &oid)?;
                let files = git_history::commit_files(&root, &detail)?;
                Ok((detail, files))
            }),
            move |result| {
                Msg::DetailLoaded(
                    generation,
                    result.unwrap_or(Err(GitError::Failed(tr("Leitura interrompida").into()))),
                )
            },
        )
    }

    pub(super) fn pull_request(&self, number: u64) -> Option<&PullRequest> {
        self.prs
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .and_then(Option::as_ref)
            .and_then(|prs| prs.iter().find(|p| p.number == number))
    }

    fn load_pull_requests(&mut self) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        if self.prs_loading {
            return Task::none();
        }
        self.prs_root = Some(root.clone());
        self.prs_loading = true;
        let request = root.clone();
        Task::perform(
            run_blocking(move || prs::fetch_pull_requests(&request)),
            move |result| {
                Msg::PullRequestsLoaded(
                    root.clone(),
                    result.unwrap_or(Err(tr("Leitura interrompida").to_string())),
                )
            },
        )
    }

    /// Escolhe o commit do detalhe e le tudo dele de novo.
    fn show_commit(&mut self, oid: String) -> Task<Msg> {
        self.selected_commit = Some(oid.clone());
        self.detail_file = None;
        self.detail_diff = None;
        self.detail_diffs = None;
        self.collapsed_files.clear();
        let tree = self.load_tree();
        Task::batch([self.load_detail(oid), tree])
    }

    /// Le o que falta da aba aberta na tela do arquivo.
    fn load_file(&mut self) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        let Some(file) = &self.file else {
            return Task::none();
        };
        let path = file.path.clone();
        let rev = file.rev.clone();
        let (tab, need_history, need_blame, selected) = (
            file.tab,
            file.commits.is_none(),
            file.blame.is_none(),
            file.selected,
        );
        self.file_gen += 1;
        let generation = self.file_gen;
        match tab {
            FileTab::History if need_history => Task::perform(
                run_blocking(move || git_files::file_history(&root, rev.as_deref(), &path)),
                move |result| {
                    Msg::FileHistoryLoaded(
                        generation,
                        result.unwrap_or(Err(GitError::Failed(tr("Leitura interrompida").into()))),
                    )
                },
            ),
            // Ja lido: rele so o diff do commit escolhido (a geracao mudou).
            FileTab::History => match selected {
                Some(i) => self.update(Msg::SelectFileCommit(i)),
                None => Task::none(),
            },
            FileTab::Blame if need_blame => {
                let head = self.refs.head_oid.clone();
                Task::perform(
                    run_blocking(move || {
                        let rev = rev.or(head).ok_or_else(|| {
                            GitError::Failed(tr("O repositório ainda não tem commits").into())
                        })?;
                        git_files::blame_at(&root, &rev, &path)
                    }),
                    move |result| {
                        Msg::BlameLoaded(
                            generation,
                            result.unwrap_or(Err(GitError::Failed(
                                tr("Leitura interrompida").into(),
                            ))),
                        )
                    },
                )
            }
            FileTab::Blame => Task::none(),
        }
    }

    fn load_detail_diffs(&mut self) -> Task<Msg> {
        let (Some(root), Some(detail), Some(files)) = (
            self.root.clone(),
            self.detail.clone(),
            self.detail_files.clone(),
        ) else {
            return Task::none();
        };
        let generation = self.detail_gen;
        Task::perform(
            run_blocking(move || git_files::commit_diffs(&root, &detail, &files.files)),
            move |result| Msg::DetailDiffsLoaded(generation, result.unwrap_or((Vec::new(), false))),
        )
    }

    /// Le a arvore do commit escolhido, se a aba de arvore esta aberta e ela mudou.
    fn load_tree(&mut self) -> Task<Msg> {
        if self.detail_tab != DetailTab::Tree {
            return Task::none();
        }
        let (Some(root), Some(oid)) = (self.root.clone(), self.selected_commit.clone()) else {
            return Task::none();
        };
        if self.tree.as_ref().is_some_and(|t| t.oid == oid) {
            return Task::none();
        }
        // Mantem as pastas abertas e o arquivo escolhido ao trocar de commit.
        let (open_dirs, selected) = self
            .tree
            .take()
            .map(|t| (t.open_dirs, t.selected))
            .unwrap_or_default();
        self.tree = Some(TreeState {
            oid: oid.clone(),
            loading: true,
            open_dirs,
            selected,
            ..TreeState::default()
        });
        self.tree_gen += 1;
        let generation = self.tree_gen;
        Task::perform(
            run_blocking(move || git_files::list_tree(&root, &oid)),
            move |result| {
                Msg::TreeLoaded(
                    generation,
                    result.unwrap_or(Err(GitError::Failed(tr("Leitura interrompida").into()))),
                )
            },
        )
    }

    fn load_blob(&mut self) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        let Some(tree) = &mut self.tree else {
            return Task::none();
        };
        let Some(path) = tree.selected.clone() else {
            return Task::none();
        };
        tree.content = None;
        let oid = tree.oid.clone();
        self.tree_gen += 1;
        let generation = self.tree_gen;
        let request = path.clone();
        Task::perform(
            run_blocking(move || git_files::read_blob(&root, &oid, &request)),
            move |result| {
                Msg::BlobLoaded(
                    generation,
                    path.clone(),
                    result.unwrap_or(Err(GitError::Failed(tr("Leitura interrompida").into()))),
                )
            },
        )
    }

    fn load_detail_diff(&mut self) -> Task<Msg> {
        let (Some(root), Some(detail), Some((path, orig))) = (
            self.root.clone(),
            self.detail.clone(),
            self.detail_file.clone(),
        ) else {
            return Task::none();
        };
        self.diff_gen += 1;
        let generation = self.diff_gen;
        Task::perform(
            run_blocking(move || {
                git_history::commit_file_diff(&root, &detail, &path, orig.as_deref())
            }),
            move |result| {
                Msg::DetailDiffLoaded(
                    generation,
                    result.unwrap_or(Err(GitError::Failed(tr("Leitura interrompida").into()))),
                )
            },
        )
    }

    fn is_conflicted(&self, path: &str) -> bool {
        self.status
            .as_ref()
            .and_then(|s| s.find(path))
            .is_some_and(|e| e.is_conflicted())
    }

    fn load_conflict(&mut self, path: String) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        let generation = self.diff_gen;
        let request = path.clone();
        Task::perform(
            run_blocking(move || git_conflict::read_conflict_file(&root, &request)),
            move |result| {
                Msg::ConflictLoaded(
                    generation,
                    path.clone(),
                    result.unwrap_or(Err(GitError::Failed(tr("Leitura interrompida").into()))),
                )
            },
        )
    }

    fn load_change_diff(&mut self) -> Task<Msg> {
        let diff = self.load_change_diff_only();
        match self.selected_change.clone() {
            Some(sel) if self.is_conflicted(&sel.path) => {
                let conflict = self.load_conflict(sel.path);
                Task::batch([diff, conflict])
            }
            _ => {
                self.merge = None;
                diff
            }
        }
    }

    fn load_change_diff_only(&mut self) -> Task<Msg> {
        let (Some(root), Some(sel)) = (self.root.clone(), self.selected_change.clone()) else {
            return Task::none();
        };
        self.diff_gen += 1;
        let generation = self.diff_gen;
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
                Msg::ChangeDiffLoaded(
                    generation,
                    sel.clone(),
                    result.unwrap_or(Err(GitError::Failed(tr("Leitura interrompida").into()))),
                )
            },
        )
    }

    pub fn set_notice(&mut self, text: impl Into<String>, is_error: bool) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        self.notice = Some((Notice { text, is_error }, Instant::now()));
    }

    fn has_head(&self) -> bool {
        self.refs.head_oid.is_some()
    }

    /// Escolhe o arquivo de alteracoes a mostrar depois de uma leitura: mantem o atual se
    /// ainda existe, senao o primeiro da lista.
    fn reconcile_change(&mut self) -> bool {
        let Some(status) = &self.status else {
            return false;
        };
        let rows = view::change_rows(status);
        let keep = self
            .selected_change
            .as_ref()
            .is_some_and(|sel| rows.iter().any(|r| r.sel == *sel));
        if keep {
            return false;
        }
        let next = rows.first().map(|r| r.sel.clone());
        let changed = next != self.selected_change;
        self.selected_change = next;
        self.selected_lines.clear();
        if self.selected_change.is_none() {
            self.change_diff = None;
        }
        changed
    }

    fn is_double(&mut self, target: ClickTarget) -> bool {
        let now = Instant::now();
        let double = self
            .last_click
            .is_some_and(|(t, at)| t == target && now.duration_since(at) < DOUBLE_CLICK);
        self.last_click = if double { None } else { Some((target, now)) };
        double
    }

    /// Confirmacoes das operacoes que apagam ou sobrescrevem trabalho.
    fn confirm_for(&self, op: &Op) -> Option<Confirm> {
        let c = |title: String, body: String, action: &str, danger: bool| Confirm {
            title,
            body,
            action: tr(action).to_string(),
            danger,
            op: op.clone(),
        };
        match op {
            Op::DeleteBranch { name, force } => Some(c(
                trf("Apagar a branch {name}?", &[("name", name)]),
                if *force {
                    tr("Os commits que só existem nela deixam de ter um nome e podem se perder.").into()
                } else {
                    tr("O git recusa se ela tiver commits que não estão em outra branch.").into()
                },
                "Apagar",
                true,
            )),
            Op::DeleteRemoteBranch(name) => Some(c(
                trf("Apagar {name} no remoto?", &[("name", name)]),
                tr("A branch some do servidor para todo mundo que usa o repositório.").into(),
                "Apagar no remoto",
                true,
            )),
            Op::DeleteTag(name) => Some(c(
                trf("Apagar a tag {name}?", &[("name", name)]),
                tr("Só a tag local é apagada; no remoto ela continua.").into(),
                "Apagar",
                true,
            )),
            Op::StashDrop(selector) => Some(c(
                trf("Apagar o stash {name}?", &[("name", selector)]),
                tr("As alterações guardadas nele se perdem.").into(),
                "Apagar",
                true,
            )),
            Op::Reset {
                oid,
                mode: ResetMode::Hard,
            } => Some(c(
                trf(
                    "Resetar com --hard para {oid}?",
                    &[("oid", &git_history::short_oid(oid))],
                ),
                tr("A branch volta para esse commit e todas as alterações locais se perdem.")
                    .into(),
                "Resetar e descartar",
                true,
            )),
            Op::Reset { oid, mode } => Some(c(
                trf(
                    "Mover a branch para {oid}?",
                    &[("oid", &git_history::short_oid(oid))],
                ),
                if *mode == ResetMode::Soft {
                    tr("Os commits depois dele saem da branch e as mudanças ficam preparadas.")
                        .into()
                } else {
                    tr("Os commits depois dele saem da branch e as mudanças ficam nos arquivos, sem preparar.")
                        .into()
                },
                "Mover a branch",
                false,
            )),
            Op::Discard { tracked, untracked } => {
                let n = tracked.len() + untracked.len();
                Some(c(
                    if n == 1 {
                        let path = tracked.first().or(untracked.first()).cloned().unwrap_or_default();
                        trf("Descartar as alterações em {path}?", &[("path", &path)])
                    } else {
                        trf("Descartar as alterações em {n} arquivos?", &[("n", &n)])
                    },
                    if untracked.is_empty() {
                        tr("Os arquivos voltam para a última versão preparada ou do commit.").into()
                    } else {
                        tr("Arquivos novos são apagados do disco. Não dá para desfazer.").into()
                    },
                    "Descartar",
                    true,
                ))
            }
            Op::Hunk {
                action: HunkAction::Discard,
                path,
                ..
            } => Some(c(
                trf("Descartar este trecho de {path}?", &[("path", path)]),
                tr("As linhas voltam para a versão preparada. Não dá para desfazer.").into(),
                "Descartar",
                true,
            )),
            Op::Push { force: true } => Some(c(
                tr("Forçar o envio?").into(),
                tr("O remoto passa a ter exatamente a sua branch. O git recusa se alguém enviou algo que você ainda não buscou.").into(),
                "Forçar envio",
                true,
            )),
            Op::Rebase(name) => Some(c(
                trf("Fazer rebase sobre {name}?", &[("name", name)]),
                tr("Os commits da branch atual são reescritos em cima dela. Evite em branches que outras pessoas já usam.").into(),
                "Fazer rebase",
                false,
            )),
            Op::RemoveWorktree(path) => Some(c(
                trf(
                    "Remover a worktree {path}?",
                    &[("path", &path.display().to_string())],
                ),
                tr("A pasta é apagada do disco. O git recusa se ela tiver alterações sem commit; a branch continua.").into(),
                "Remover",
                true,
            )),
            Op::Finish { abort: true, op } => Some(c(
                trf("Abortar: {op}?", &[("op", &tr(op.label()))]),
                tr("O repositório volta para o estado de antes da operação.").into(),
                "Abortar",
                true,
            )),
            _ => None,
        }
    }

    fn run_op(&mut self, op: Op) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        if self.busy.is_some() {
            return Task::none();
        }
        self.busy = Some(op.busy_label());
        let refs = self.refs.clone();
        let has_head = self.has_head();
        let done = op.clone();
        let activity = self.activity.clone();
        Task::perform(
            run_blocking(move || run_and_record(&op, &root, &refs, has_head, &activity)),
            move |result| {
                Msg::OpDone(
                    done.clone(),
                    result.unwrap_or(Err(GitError::Failed(tr("Operação interrompida").into()))),
                )
            },
        )
    }

    pub fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Noop => Task::none(),
            Msg::Refresh => {
                self.log_key = None;
                // Os pull requests sao relidos quando o snapshot chega.
                self.prs_root = None;
                self.load_snapshot()
            }
            Msg::Tick => {
                if let Some((_, at)) = &self.notice {
                    if at.elapsed() > Duration::from_secs(8) {
                        self.notice = None;
                    }
                }
                if self.loading || self.busy.is_some() || self.cwd.is_none() {
                    return Task::none();
                }
                self.load_snapshot()
            }
            Msg::SnapshotLoaded(generation, result) => {
                if generation != self.snapshot_gen {
                    return Task::none();
                }
                self.loading = false;
                let snapshot = match result {
                    Ok(s) => s,
                    Err(err) => {
                        self.error = Some(err);
                        self.root = None;
                        return Task::none();
                    }
                };
                self.error = None;
                self.root = Some(snapshot.root);
                let status_changed = self.status.as_ref() != Some(&snapshot.status);
                self.status = Some(snapshot.status);
                self.labels = snapshot.refs.labels_by_oid();
                self.refs = snapshot.refs;
                self.stashes = snapshot.stashes;
                self.in_progress = snapshot.in_progress;
                self.favorites = snapshot.favorites;
                self.submodules = snapshot.submodules;
                self.worktrees = snapshot.worktrees;
                let mut tasks = Vec::new();
                let mut key = refs_key(&self.refs);
                key.push_str(&self.graph_only.join(" "));
                if self.log_key.as_ref() != Some(&key) {
                    self.log_key = Some(key);
                    tasks.push(self.load_log(0));
                }
                if self.prs_root.as_ref() != self.root.as_ref() {
                    tasks.push(self.load_pull_requests());
                }
                let switched = self.reconcile_change();
                if switched || (status_changed && self.selected_change.is_some()) {
                    tasks.push(self.load_change_diff());
                }
                Task::batch(tasks)
            }
            Msg::LogLoaded(generation, skip, result) => {
                if generation != self.log_gen {
                    return Task::none();
                }
                self.log_loading = false;
                match result {
                    Ok(page) => {
                        self.log_complete = page.len() < git_history::LOG_PAGE;
                        if skip == 0 {
                            self.commits = page;
                        } else {
                            self.commits.extend(page);
                        }
                        self.graph = git_history::build_graph(&self.commits);
                        let keep = self
                            .selected_commit
                            .as_ref()
                            .is_some_and(|oid| self.commits.iter().any(|c| &c.oid == oid));
                        if !keep {
                            let first = self
                                .refs
                                .head_oid
                                .clone()
                                .filter(|h| self.commits.iter().any(|c| &c.oid == h))
                                .or_else(|| self.commits.first().map(|c| c.oid.clone()));
                            if let Some(oid) = first {
                                return self.update(Msg::SelectCommit(oid));
                            }
                            self.selected_commit = None;
                            self.detail = None;
                            self.detail_files = None;
                        } else if skip == 0 {
                            if let Some(oid) = self.selected_commit.clone() {
                                return self.load_detail(oid);
                            }
                        }
                    }
                    Err(err) => self.set_notice(err.to_string(), true),
                }
                Task::none()
            }
            Msg::LoadMore => {
                if self.log_loading || self.log_complete {
                    return Task::none();
                }
                let skip = self.commits.len();
                self.load_log(skip)
            }
            Msg::SetMode(mode) => {
                self.mode = mode;
                self.side_item = None;
                if mode == Mode::Changes && self.selected_change.is_some() {
                    return self.load_change_diff();
                }
                Task::none()
            }
            Msg::SelectCommit(oid) => {
                self.mode = Mode::History;
                let index = self.commits.iter().position(|c| c.oid == oid);
                if let Some(i) = index {
                    if self.is_double(ClickTarget::Commit(i)) {
                        // Clique duplo num commit com branch local: checkout dela.
                        if let Some(label) = self.labels.get(&oid).and_then(|l| {
                            l.iter()
                                .find(|l| l.kind == git_history::RefKind::Local && !l.is_head)
                        }) {
                            let name = label.name.clone();
                            return self.update(Msg::Run(Op::Checkout(name)));
                        }
                    }
                }
                if self.selected_commit.as_ref() == Some(&oid) && self.detail.is_some() {
                    return Task::none();
                }
                self.show_commit(oid)
            }
            Msg::DetailLoaded(generation, result) => {
                if generation != self.detail_gen {
                    return Task::none();
                }
                match result {
                    Ok((detail, files)) => {
                        let first = files
                            .files
                            .first()
                            .map(|f| (f.path.clone(), f.orig_path.clone()));
                        let keep = self
                            .detail_file
                            .as_ref()
                            .is_some_and(|(p, _)| files.files.iter().any(|f| &f.path == p));
                        self.detail = Some(detail);
                        self.detail_files = Some(files);
                        if !keep {
                            self.detail_file = first;
                        }
                        let diffs = self.load_detail_diffs();
                        if self.detail_file.is_some() {
                            return Task::batch([diffs, self.load_detail_diff()]);
                        }
                        self.detail_diff = None;
                        return diffs;
                    }
                    Err(err) => self.set_notice(err.to_string(), true),
                }
                Task::none()
            }
            Msg::SetDetailTab(tab) => {
                self.detail_tab = tab;
                self.load_tree()
            }
            Msg::DetailDiffsLoaded(generation, diffs) => {
                if generation == self.detail_gen {
                    self.detail_diffs = Some(diffs);
                }
                Task::none()
            }
            Msg::ToggleCommitFile(path) => {
                if !self.collapsed_files.remove(&path) {
                    self.collapsed_files.insert(path);
                }
                Task::none()
            }
            Msg::SetDiffLayout(layout) => {
                self.diff_layout = layout;
                Task::none()
            }
            Msg::TreeLoaded(generation, result) => {
                if generation != self.tree_gen {
                    return Task::none();
                }
                let Some(tree) = &mut self.tree else {
                    return Task::none();
                };
                tree.loading = false;
                match result {
                    Ok((paths, truncated)) => {
                        tree.paths = paths;
                        tree.truncated = truncated;
                        tree.error = None;
                        if tree.open_dirs.is_empty() {
                            // Primeira vez: abre as pastas dos arquivos alterados no commit.
                            if let Some(files) = &self.detail_files {
                                for f in &files.files {
                                    tree.open_dirs.extend(view::parent_dirs(&f.path));
                                }
                            }
                        }
                        let keep = tree
                            .selected
                            .as_ref()
                            .is_some_and(|p| tree.paths.iter().any(|x| x == p));
                        if !keep {
                            tree.selected = self
                                .detail_files
                                .as_ref()
                                .and_then(|f| {
                                    f.files
                                        .iter()
                                        .find(|f| tree.paths.contains(&f.path))
                                        .map(|f| f.path.clone())
                                })
                                .or_else(|| tree.paths.first().cloned());
                        }
                        if let Some(path) = tree.selected.clone() {
                            tree.open_dirs.extend(view::parent_dirs(&path));
                        }
                        return self.load_blob();
                    }
                    Err(err) => tree.error = Some(err),
                }
                Task::none()
            }
            Msg::ToggleTreeDir(dir) => {
                if let Some(tree) = &mut self.tree {
                    if !tree.open_dirs.remove(&dir) {
                        tree.open_dirs.insert(dir);
                    }
                }
                Task::none()
            }
            Msg::SelectTreeFile(path) => {
                if let Some(tree) = &mut self.tree {
                    if tree.selected.as_ref() == Some(&path) {
                        return Task::none();
                    }
                    tree.selected = Some(path);
                }
                self.load_blob()
            }
            Msg::OpenFile { path, rev, tab } => {
                let back = match self.mode {
                    Mode::File => self.file.as_ref().map_or(Mode::History, |f| f.back),
                    other => other,
                };
                self.file = Some(FileState {
                    path,
                    rev,
                    tab,
                    back,
                    commits: None,
                    selected: None,
                    diff: None,
                    blame: None,
                });
                self.mode = Mode::File;
                self.side_item = None;
                self.load_file()
            }
            Msg::CloseFile => {
                if let Some(file) = self.file.take() {
                    self.mode = file.back;
                }
                Task::none()
            }
            Msg::SetFileTab(tab) => {
                if let Some(file) = &mut self.file {
                    file.tab = tab;
                }
                self.load_file()
            }
            Msg::FileHistoryLoaded(generation, result) => {
                if generation != self.file_gen {
                    return Task::none();
                }
                let Some(file) = &mut self.file else {
                    return Task::none();
                };
                let first = result.as_ref().is_ok_and(|c| !c.is_empty());
                file.commits = Some(result);
                if first && file.selected.is_none() {
                    return self.update(Msg::SelectFileCommit(0));
                }
                Task::none()
            }
            Msg::SelectFileCommit(index) => {
                let Some(root) = self.root.clone() else {
                    return Task::none();
                };
                let Some(file) = &mut self.file else {
                    return Task::none();
                };
                let Some(item) = file
                    .commits
                    .as_ref()
                    .and_then(|c| c.as_ref().ok())
                    .and_then(|c| c.get(index))
                    .cloned()
                else {
                    return Task::none();
                };
                file.selected = Some(index);
                file.diff = None;
                self.file_gen += 1;
                let generation = self.file_gen;
                Task::perform(
                    run_blocking(move || git_files::file_commit_diff(&root, &item)),
                    move |result| {
                        Msg::FileDiffLoaded(
                            generation,
                            result.unwrap_or(Err(GitError::Failed(
                                tr("Leitura interrompida").into(),
                            ))),
                        )
                    },
                )
            }
            Msg::FileDiffLoaded(generation, result) => {
                if generation == self.file_gen {
                    if let Some(file) = &mut self.file {
                        file.diff = Some(result);
                    }
                }
                Task::none()
            }
            Msg::BlameLoaded(generation, result) => {
                if generation == self.file_gen {
                    if let Some(file) = &mut self.file {
                        file.blame = Some(result);
                    }
                }
                Task::none()
            }
            Msg::GotoCommit(oid) => {
                self.mode = Mode::History;
                match self.commits.iter().position(|c| c.oid == oid) {
                    Some(i) => {
                        let scroll = scrollable::scroll_to(
                            commit_list_id(),
                            scrollable::AbsoluteOffset {
                                x: 0.0,
                                y: (i as f32 * ROW_HEIGHT - ROW_HEIGHT * 4.0).max(0.0),
                            },
                        );
                        let select = if self.selected_commit.as_ref() != Some(&oid) {
                            self.show_commit(oid)
                        } else {
                            Task::none()
                        };
                        Task::batch([scroll, select])
                    }
                    None => self.show_commit(oid),
                }
            }
            Msg::SidePress(item) => {
                self.drag =
                    matches!(item, SideItem::Local(_) | SideItem::Remote(_)).then(|| item.clone());
                self.drag_over = None;
                self.update(Msg::SelectSide(item))
            }
            Msg::SideRelease(target) => {
                let source = self.drag.take();
                self.drag_over = None;
                if let (Some(source), SideItem::Local(target)) = (source, &target) {
                    let source = match source {
                        SideItem::Local(name) | SideItem::Remote(name) => name,
                        _ => return Task::none(),
                    };
                    if &source != target && self.busy.is_none() {
                        self.dialog = Some(Dialog::Drop {
                            source,
                            target: target.clone(),
                        });
                    }
                }
                Task::none()
            }
            Msg::SideHover(item, entered) => {
                if entered {
                    if self.drag.is_some() {
                        self.drag_over = Some(item.clone());
                    }
                    self.hover_side = Some(item);
                } else {
                    if self.hover_side.as_ref() == Some(&item) {
                        self.hover_side = None;
                    }
                    if self.drag_over.as_ref() == Some(&item) {
                        self.drag_over = None;
                    }
                }
                Task::none()
            }
            Msg::DragEnd => {
                self.drag = None;
                self.drag_over = None;
                self.rebase_drag = None;
                Task::none()
            }
            Msg::RebaseDragStart(index) => {
                self.rebase_drag = Some(index);
                Task::none()
            }
            Msg::RebaseDragOver(target) => {
                if let (Some(from), Some(Dialog::Rebase { steps, .. })) =
                    (self.rebase_drag, &mut self.dialog)
                {
                    if from != target && from < steps.len() && target < steps.len() {
                        let step = steps.remove(from);
                        steps.insert(target, step);
                        self.rebase_drag = Some(target);
                    }
                }
                Task::none()
            }
            Msg::PullRequestsLoaded(root, result) => {
                if self.root.as_ref() == Some(&root) {
                    self.prs_loading = false;
                    self.prs = Some(result);
                }
                Task::none()
            }
            Msg::OpenUrl(url) => {
                if let Err(err) = crate::links::open_url(&url, true) {
                    self.set_notice(err, true);
                }
                Task::none()
            }
            Msg::GraphOnly(refs) => {
                self.graph_only = refs;
                self.mode = Mode::History;
                self.log_key = None;
                self.commits.clear();
                self.graph.clear();
                self.load_snapshot()
            }
            Msg::BlobLoaded(generation, path, result) => {
                if generation == self.tree_gen {
                    if let Some(tree) = &mut self.tree {
                        if tree.selected.as_ref() == Some(&path) {
                            tree.content = Some(result);
                        }
                    }
                }
                Task::none()
            }
            Msg::SelectDetailFile(path, orig) => {
                self.detail_tab = DetailTab::Changes;
                self.detail_file = Some((path, orig));
                self.load_detail_diff()
            }
            Msg::DetailDiffLoaded(generation, result) => {
                if generation == self.diff_gen {
                    self.detail_diff = Some(result);
                }
                Task::none()
            }
            Msg::CommitFilter(value) => {
                self.commit_filter = value;
                Task::none()
            }
            Msg::CopyText(value) => {
                self.set_notice(tr("Copiado"), false);
                iced::clipboard::write(value)
            }
            Msg::SidebarFilter(value) => {
                self.sidebar_filter = value;
                Task::none()
            }
            Msg::ToggleSection(section) => {
                if !self.collapsed.remove(&section) {
                    self.collapsed.insert(section);
                }
                Task::none()
            }
            Msg::ToggleFolder(key) => {
                if !self.closed_folders.remove(&key) {
                    self.closed_folders.insert(key);
                }
                Task::none()
            }
            Msg::SelectSide(item) => {
                let index = view::side_click_index(&item);
                let double = self.is_double(ClickTarget::Side(index));
                if double {
                    match &item {
                        SideItem::Local(name) => {
                            let is_head = self.refs.head_branch.as_deref() == Some(name.as_str());
                            if !is_head {
                                return self.update(Msg::Run(Op::Checkout(name.clone())));
                            }
                        }
                        SideItem::Remote(name) => {
                            let local = name.split_once('/').map(|(_, b)| b).unwrap_or(name);
                            let local_exists = self.refs.locals.iter().any(|b| b.name == local);
                            return self.update(Msg::Run(Op::CheckoutRemote {
                                name: name.clone(),
                                local_exists,
                            }));
                        }
                        _ => {}
                    }
                }
                let oid = match &item {
                    SideItem::Local(name) => self
                        .refs
                        .locals
                        .iter()
                        .find(|b| &b.name == name)
                        .map(|b| b.oid.clone()),
                    SideItem::Remote(name) => self
                        .refs
                        .remotes
                        .iter()
                        .find(|b| &b.name == name)
                        .map(|b| b.oid.clone()),
                    SideItem::Tag(name) => self
                        .refs
                        .tags
                        .iter()
                        .find(|t| &t.name == name)
                        .map(|t| t.oid.clone()),
                    SideItem::Stash(sel) => self
                        .stashes
                        .iter()
                        .find(|s| &s.selector == sel)
                        .map(|s| s.oid.clone()),
                    SideItem::Submodule(_) | SideItem::Worktree(_) | SideItem::PullRequest(_) => {
                        None
                    }
                };
                self.side_item = if self.side_item.as_ref() == Some(&item) && !double {
                    None
                } else {
                    Some(item.clone())
                };
                let Some(oid) = oid else {
                    return Task::none();
                };
                self.mode = Mode::History;
                if matches!(item, SideItem::Stash(_)) {
                    // Stash nao esta no historico: mostra so o detalhe.
                    return self.show_commit(oid);
                }
                match self.commits.iter().position(|c| c.oid == oid) {
                    Some(i) => {
                        let scroll = scrollable::scroll_to(
                            commit_list_id(),
                            scrollable::AbsoluteOffset {
                                x: 0.0,
                                y: (i as f32 * ROW_HEIGHT - ROW_HEIGHT * 4.0).max(0.0),
                            },
                        );
                        let select = if self.selected_commit.as_ref() != Some(&oid) {
                            self.show_commit(oid)
                        } else {
                            Task::none()
                        };
                        Task::batch([scroll, select])
                    }
                    None => {
                        self.set_notice(
                            tr("Esse commit está mais para trás no histórico; use \"Carregar mais\"."),
                            false,
                        );
                        Task::none()
                    }
                }
            }
            Msg::SelectChange(sel) => {
                self.mode = Mode::Changes;
                if self.selected_change.as_ref() == Some(&sel) {
                    return Task::none();
                }
                self.selected_change = Some(sel);
                self.selected_lines.clear();
                self.change_diff = None;
                self.load_change_diff()
            }
            Msg::ChangeDiffLoaded(generation, sel, result) => {
                if generation == self.diff_gen && self.selected_change.as_ref() == Some(&sel) {
                    if self.change_diff.as_ref() != Some(&result) {
                        self.selected_lines.clear();
                    }
                    self.change_diff = Some(result);
                }
                Task::none()
            }
            Msg::ConflictLoaded(generation, path, result) => {
                let current = self
                    .selected_change
                    .as_ref()
                    .is_some_and(|sel| sel.path == path);
                if generation != self.diff_gen || !current {
                    return Task::none();
                }
                match result {
                    Ok(file) => {
                        let same = self
                            .merge
                            .as_ref()
                            .is_some_and(|m| m.path == path && m.file == file);
                        if !same {
                            self.merge_editors.clear();
                            self.merge = Some(MergeState::new(path, file));
                        }
                    }
                    Err(_) => self.merge = None,
                }
                Task::none()
            }
            Msg::ChooseConflict(index, choice) => {
                if let Some(merge) = &mut self.merge {
                    // Escolher um lado troca o texto digitado pela escolha.
                    let typed = merge.custom.get_mut(index).and_then(Option::take).is_some();
                    self.merge_editors.remove(&index);
                    if let Some(slot) = merge.choices.get_mut(index) {
                        *slot = if *slot == Some(choice) && !typed {
                            None
                        } else {
                            Some(choice)
                        };
                    }
                }
                Task::none()
            }
            Msg::ChooseAll(choice) => {
                if let Some(merge) = &mut self.merge {
                    merge.choices.iter_mut().for_each(|c| *c = Some(choice));
                    merge.custom.iter_mut().for_each(|c| *c = None);
                    self.merge_editors.clear();
                }
                Task::none()
            }
            Msg::EditConflict(index) => {
                let Some(merge) = &mut self.merge else {
                    return Task::none();
                };
                if index >= merge.choices.len() || self.merge_editors.contains_key(&index) {
                    return Task::none();
                }
                // Comeca do que ja esta no resultado; sem escolha, das duas versoes.
                let start = merge.result_lines(index).unwrap_or_else(|| {
                    merge
                        .file
                        .conflicts()
                        .nth(index)
                        .map(|c| c.lines_for(Choice::OursThenTheirs))
                        .unwrap_or_default()
                });
                let text = start.join("\n");
                merge.custom[index] = Some(format!("{text}\n"));
                self.merge_editors
                    .insert(index, text_editor::Content::with_text(&text));
                Task::none()
            }
            Msg::ConflictEdit(index, action) => {
                if let (Some(merge), Some(editor)) =
                    (&mut self.merge, self.merge_editors.get_mut(&index))
                {
                    editor.perform(action);
                    if let Some(slot) = merge.custom.get_mut(index) {
                        *slot = Some(editor.text());
                    }
                }
                Task::none()
            }
            Msg::SaveResolution => {
                let Some(merge) = self.merge.as_ref().filter(|m| m.complete()) else {
                    return Task::none();
                };
                let op = Op::SaveResolution {
                    path: merge.path.clone(),
                    content: merge.resolved_text(),
                };
                self.update(Msg::Run(op))
            }
            Msg::StartRebase(base) => {
                if self.change_count() > 0 {
                    self.set_notice(
                        tr("Guarde no stash ou faça commit das alterações antes do rebase"),
                        true,
                    );
                    return Task::none();
                }
                if self.refs.head_branch.is_none() {
                    self.set_notice(tr("Faça checkout de uma branch para o rebase"), true);
                    return Task::none();
                }
                let Some(root) = self.root.clone() else {
                    return Task::none();
                };
                let request = base.clone();
                Task::perform(
                    run_blocking(move || git_rebase::rebase_commits(&root, &request)),
                    move |result| {
                        Msg::RebaseLoaded(
                            base.clone(),
                            result.unwrap_or(Err(GitError::Failed(
                                tr("Leitura interrompida").into(),
                            ))),
                        )
                    },
                )
            }
            Msg::RebaseLoaded(base, result) => {
                match result {
                    Ok(commits) if commits.is_empty() => self.set_notice(
                        tr("Escolha um commit mais antigo da branch atual para o rebase"),
                        false,
                    ),
                    Ok(commits) => {
                        let steps = commits
                            .into_iter()
                            .map(|c| RebaseStep {
                                message: c.subject.clone(),
                                subject: c.subject,
                                oid: c.oid,
                                action: RebaseAction::Pick,
                            })
                            .collect();
                        self.dialog = Some(Dialog::Rebase { base, steps });
                    }
                    Err(err) => self.set_notice(err.to_string(), true),
                }
                Task::none()
            }
            Msg::RebaseSetAction(index, action) => {
                if let Some(Dialog::Rebase { steps, .. }) = &mut self.dialog {
                    if let Some(step) = steps.get_mut(index) {
                        step.action = action;
                    }
                }
                if action == RebaseAction::Reword {
                    return text_input::focus(text_input::Id::new(format!(
                        "orbit-git-rebase-{index}"
                    )));
                }
                Task::none()
            }
            Msg::RebaseMove(index, up) => {
                if let Some(Dialog::Rebase { steps, .. }) = &mut self.dialog {
                    let target = if up {
                        index.checked_sub(1)
                    } else {
                        (index + 1 < steps.len()).then_some(index + 1)
                    };
                    if let Some(target) = target {
                        steps.swap(index, target);
                    }
                }
                Task::none()
            }
            Msg::RebaseMessage(index, value) => {
                if let Some(Dialog::Rebase { steps, .. }) = &mut self.dialog {
                    if let Some(step) = steps.get_mut(index) {
                        step.message = value;
                    }
                }
                Task::none()
            }
            Msg::ToggleLine(hunk, line) => {
                // Linhas de trechos diferentes nao se misturam: escolher num trecho limpa os
                // outros.
                self.selected_lines.retain(|(h, _)| *h == hunk);
                if !self.selected_lines.remove(&(hunk, line)) {
                    self.selected_lines.insert((hunk, line));
                }
                Task::none()
            }
            Msg::ClearLines => {
                self.selected_lines.clear();
                Task::none()
            }
            Msg::Summary(value) => {
                self.summary = value;
                Task::none()
            }
            Msg::Description(action) => {
                self.description.perform(action);
                Task::none()
            }
            Msg::ToggleAmend => {
                self.amend = !self.amend;
                if self.amend
                    && self.summary.trim().is_empty()
                    && self.description.text().trim().is_empty()
                {
                    if let Some(root) = self.root.clone() {
                        return Task::perform(
                            run_blocking(move || git_history::last_commit_message(&root)),
                            |r| {
                                Msg::AmendMessage(r.unwrap_or(Err(GitError::Failed(
                                    tr("Leitura interrompida").into(),
                                ))))
                            },
                        );
                    }
                }
                Task::none()
            }
            Msg::AmendMessage(result) => {
                if let Ok(message) = result {
                    if self.amend && self.summary.trim().is_empty() {
                        let (summary, body) = match message.split_once('\n') {
                            Some((s, b)) => (s.to_string(), b.trim().to_string()),
                            None => (message, String::new()),
                        };
                        self.summary = summary;
                        self.description = text_editor::Content::with_text(&body);
                    }
                }
                Task::none()
            }
            Msg::Commit => {
                if !self.can_commit() {
                    return Task::none();
                }
                let Some(root) = self.root.clone() else {
                    return Task::none();
                };
                self.busy = Some(tr("Fazendo commit...").into());
                Task::perform(run_blocking(move || git::staged_secrets(&root)), |r| {
                    Msg::SecretsChecked(r.unwrap_or(Ok(Vec::new())))
                })
            }
            Msg::SecretsChecked(result) => {
                self.busy = None;
                match result {
                    Ok(secrets) if !secrets.is_empty() => {
                        self.dialog = Some(Dialog::Secrets(secrets));
                        Task::none()
                    }
                    _ => self.update(Msg::CommitAnyway),
                }
            }
            Msg::CommitAnyway => {
                self.dialog = None;
                let message = self.commit_message();
                let amend = self.amend;
                self.run_op(Op::Commit { message, amend })
            }
            Msg::Run(op) => {
                if let Some(confirm) = self.confirm_for(&op) {
                    if !matches!(&self.dialog, Some(Dialog::Confirm(c)) if c.op == op) {
                        self.dialog = Some(Dialog::Confirm(confirm));
                        return Task::none();
                    }
                }
                self.dialog = None;
                self.run_op(op)
            }
            Msg::OpDone(op, result) => {
                self.busy = None;
                match result {
                    Ok(message) => {
                        if matches!(op, Op::Commit { .. }) {
                            self.summary.clear();
                            self.description = text_editor::Content::new();
                            self.amend = false;
                        }
                        if matches!(op, Op::Hunk { .. }) {
                            self.selected_lines.clear();
                        }
                        if matches!(op, Op::SaveResolution { .. } | Op::Resolve { .. }) {
                            self.merge = None;
                            self.merge_editors.clear();
                        }
                        if matches!(
                            op,
                            Op::DeleteBranch { .. }
                                | Op::DeleteRemoteBranch(_)
                                | Op::DeleteTag(_)
                                | Op::StashDrop(_)
                                | Op::RemoveWorktree(_)
                        ) {
                            self.side_item = None;
                        }
                        self.set_notice(message, false);
                    }
                    Err(err) => {
                        let text = err.to_string();
                        // Apagar sem forca recusado por commits soltos: oferece forcar.
                        if let Op::DeleteBranch { name, force: false } = &op {
                            if text.contains("not fully merged") {
                                let forced = Op::DeleteBranch {
                                    name: name.clone(),
                                    force: true,
                                };
                                if let Some(mut confirm) = self.confirm_for(&forced) {
                                    confirm.title = trf(
                                        "{name} tem commits que não estão em outra branch. Apagar mesmo assim?",
                                        &[("name", name)],
                                    );
                                    confirm.action = tr("Apagar mesmo assim").into();
                                    self.dialog = Some(Dialog::Confirm(confirm));
                                }
                            }
                        }
                        self.set_notice(text, true);
                    }
                }
                if op.changes_history() {
                    self.log_key = None;
                }
                if matches!(op, Op::Fetch | Op::Push { .. }) {
                    self.prs_root = None;
                }
                self.load_snapshot()
            }
            Msg::Open(dialog) => {
                self.dialog = Some(dialog);
                text_input::focus(dialog_input_id())
            }
            Msg::DialogText(value) => {
                match &mut self.dialog {
                    Some(Dialog::NewBranch { name, .. }) | Some(Dialog::NewTag { name, .. }) => {
                        *name = value
                    }
                    Some(Dialog::Stash { message }) => *message = value,
                    _ => {}
                }
                Task::none()
            }
            Msg::DialogToggle => {
                match &mut self.dialog {
                    Some(Dialog::NewBranch { checkout, .. }) => *checkout = !*checkout,
                    Some(Dialog::Pull { rebase }) => *rebase = !*rebase,
                    Some(Dialog::Push { force }) => *force = !*force,
                    _ => {}
                }
                Task::none()
            }
            Msg::DialogSubmit => {
                let Some(dialog) = self.dialog.take() else {
                    return Task::none();
                };
                let op = match dialog {
                    Dialog::NewBranch { name, at, checkout } => {
                        if name.trim().is_empty() {
                            self.dialog = Some(Dialog::NewBranch { name, at, checkout });
                            return Task::none();
                        }
                        Op::CreateBranch {
                            name: name.trim().to_string(),
                            at,
                            checkout,
                        }
                    }
                    Dialog::NewTag { name, at } => {
                        if name.trim().is_empty() {
                            self.dialog = Some(Dialog::NewTag { name, at });
                            return Task::none();
                        }
                        Op::CreateTag {
                            name: name.trim().to_string(),
                            at,
                        }
                    }
                    Dialog::Stash { message } => Op::StashSave(message),
                    Dialog::Pull { rebase } => Op::Pull { rebase },
                    Dialog::Push { force } => Op::Push { force },
                    Dialog::Confirm(confirm) => {
                        self.dialog = Some(Dialog::Confirm(confirm.clone()));
                        return self.update(Msg::Run(confirm.op));
                    }
                    Dialog::Secrets(_) => return self.update(Msg::CommitAnyway),
                    Dialog::Reset(_) | Dialog::Drop { .. } => return Task::none(),
                    Dialog::Rebase { base, steps } => {
                        if git_rebase::validate_steps(&steps).is_some() {
                            self.dialog = Some(Dialog::Rebase { base, steps });
                            return Task::none();
                        }
                        Op::InteractiveRebase { base, steps }
                    }
                };
                self.update(Msg::Run(op))
            }
            Msg::DialogEnter => match &self.dialog {
                Some(Dialog::Pull { .. }) | Some(Dialog::Push { force: false }) => {
                    self.update(Msg::DialogSubmit)
                }
                Some(Dialog::Confirm(c)) if !c.danger => self.update(Msg::DialogSubmit),
                _ => Task::none(),
            },
            Msg::CloseDialog => {
                self.dialog = None;
                self.rebase_drag = None;
                Task::none()
            }
            Msg::DismissNotice => {
                self.notice = None;
                Task::none()
            }
            Msg::OpenTerminal(_)
            | Msg::Comment(_)
            | Msg::ReviewChangesWithAgent
            | Msg::GenerateTestsForDiff => Task::none(),
        }
    }

    fn commit_message(&self) -> String {
        let body = self.description.text();
        let body = body.trim();
        if body.is_empty() {
            self.summary.trim().to_string()
        } else {
            format!("{}\n\n{}", self.summary.trim(), body)
        }
    }

    /// Por que o commit ainda nao pode ser feito, ja traduzido, ou `None`.
    pub fn commit_blocked_reason(&self) -> Option<&'static str> {
        if self.busy.is_some() {
            return None;
        }
        if self.in_progress == Some(InProgress::Rebase) {
            return Some(tr("Termine o rebase para fazer commit"));
        }
        let staged = self
            .status
            .as_ref()
            .is_some_and(|s| s.staged().next().is_some());
        if !staged && !(self.amend && self.has_head()) {
            return Some(tr("Prepare arquivos, trechos ou linhas para o commit"));
        }
        if self.summary.trim().is_empty() {
            return Some(tr("Escreva um resumo para o commit"));
        }
        None
    }

    pub fn can_commit(&self) -> bool {
        let staged = self
            .status
            .as_ref()
            .is_some_and(|s| s.staged().next().is_some());
        self.busy.is_none()
            && (staged || (self.amend && self.has_head()))
            && !self.summary.trim().is_empty()
            && self.in_progress != Some(InProgress::Rebase)
    }

    /// Quantos arquivos tem alteracoes locais (badge da barra lateral e do menu).
    pub fn change_count(&self) -> usize {
        self.status.as_ref().map_or(0, |s| s.entries.len())
    }

    /// Resumo das alterações locais da área de Git (raiz, rótulo do escopo e caminhos).
    pub fn changes_summary(&self) -> Option<(PathBuf, String, Vec<String>)> {
        let root = self.root.clone()?;
        let status = self.status.as_ref()?;
        let mut files: Vec<String> = status.entries.iter().map(|e| e.path.clone()).collect();
        files.sort();
        files.dedup();
        Some((root, tr("Alterações").to_string(), files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destructive_operations_ask_first() {
        let view = GitView::default();
        let ask = |op: Op| view.confirm_for(&op).is_some();
        assert!(ask(Op::DeleteBranch {
            name: "x".into(),
            force: false
        }));
        assert!(ask(Op::DeleteRemoteBranch("origin/x".into())));
        assert!(ask(Op::StashDrop("stash@{0}".into())));
        assert!(ask(Op::Reset {
            oid: "abcdef1".into(),
            mode: ResetMode::Hard
        }));
        assert!(ask(Op::Push { force: true }));
        assert!(ask(Op::Discard {
            tracked: vec!["a".into()],
            untracked: vec![]
        }));
        assert!(ask(Op::Hunk {
            path: "a".into(),
            header: "@@".into(),
            lines: None,
            action: HunkAction::Discard
        }));
        assert!(!ask(Op::Push { force: false }));
        assert!(!ask(Op::Fetch));
        assert!(!ask(Op::Stage(vec!["a".into()])));
        assert!(!ask(Op::Checkout("main".into())));
    }

    #[test]
    fn confirmed_operation_runs_on_second_request() {
        let mut view = GitView::default();
        let op = Op::DeleteTag("v1".into());
        let _ = view.update(Msg::Run(op.clone()));
        assert!(matches!(&view.dialog, Some(Dialog::Confirm(c)) if c.op == op));
        // Sem raiz, a segunda chamada fecha a janela e nao roda nada.
        let _ = view.update(Msg::Run(op));
        assert!(view.dialog.is_none());
    }

    #[test]
    fn texts_translated_at_display_time_have_english() {
        use crate::i18n::has_english;
        for op in [
            InProgress::Merge,
            InProgress::Rebase,
            InProgress::CherryPick,
            InProgress::Revert,
        ] {
            assert!(has_english(op.label()), "{}", op.label());
        }
        for text in [
            "Alterações locais",
            "Todos os commits",
            "Autor",
            "Commit por",
            "Pais",
            "Suave",
            "Misto",
            "Total",
            "Mantém as mudanças preparadas.",
            "Mantém as mudanças nos arquivos, sem preparar.",
            "Descarta todas as mudanças locais.",
            "nome-da-branch",
            "Mensagem (opcional)",
            "Apagar",
            "Apagar no remoto",
            "Descartar",
            "Forçar envio",
            "Fazer rebase",
            "Mover a branch",
            "Resetar e descartar",
            "Abortar",
        ] {
            assert!(has_english(text), "{text}");
        }
    }

    #[test]
    fn merge_choices_toggle_and_complete() {
        let file = git_conflict::parse_conflicts(
            "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\nmeio\n<<<<<<< HEAD\nc\n=======\nd\n>>>>>>> x\n",
        );
        let mut view = GitView {
            selected_change: Some(ChangeSel {
                path: "f".into(),
                orig_path: None,
                side: DiffSide::Unstaged,
            }),
            merge: Some(MergeState::new("f".into(), file)),
            ..GitView::default()
        };
        let _ = view.update(Msg::ChooseConflict(0, Choice::Ours));
        assert_eq!(view.merge.as_ref().unwrap().chosen(), 1);
        // A mesma escolha de novo desfaz.
        let _ = view.update(Msg::ChooseConflict(0, Choice::Ours));
        assert_eq!(view.merge.as_ref().unwrap().chosen(), 0);
        let _ = view.update(Msg::ChooseAll(Choice::Theirs));
        let merge = view.merge.as_ref().unwrap();
        assert!(merge.complete());
        assert_eq!(merge.resolved_text(), "b\nmeio\nd\n");
    }

    #[test]
    fn typed_result_wins_until_a_side_is_picked() {
        let file = git_conflict::parse_conflicts(
            "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\nmeio\n<<<<<<< HEAD\nc\n=======\nd\n>>>>>>> x\n",
        );
        let mut view = GitView {
            merge: Some(MergeState::new("f".into(), file)),
            ..GitView::default()
        };
        // Editar sem escolha comeca com as duas versoes.
        let _ = view.update(Msg::EditConflict(0));
        let merge = view.merge.as_ref().unwrap();
        assert_eq!(merge.result_lines(0), Some(vec!["a".into(), "b".into()]));
        assert_eq!(merge.chosen(), 1);
        let _ = view.update(Msg::ConflictEdit(
            0,
            text_editor::Action::Edit(text_editor::Edit::Insert('z')),
        ));
        let _ = view.update(Msg::ChooseConflict(1, Choice::Theirs));
        let merge = view.merge.as_ref().unwrap();
        assert!(merge.complete());
        assert_eq!(merge.resolved_text(), "za\nb\nmeio\nd\n");
        // Escolher um lado descarta o texto digitado.
        let _ = view.update(Msg::ChooseConflict(0, Choice::Ours));
        let merge = view.merge.as_ref().unwrap();
        assert_eq!(merge.resolved_text(), "a\nmeio\nd\n");
        assert!(view.merge_editors.is_empty());
    }

    #[test]
    fn graph_filter_and_file_view_switch_modes() {
        let mut view = GitView {
            log_key: Some("x".into()),
            ..GitView::default()
        };
        let _ = view.update(Msg::GraphOnly(vec!["refs/heads/main".into()]));
        assert_eq!(view.graph_only, vec!["refs/heads/main".to_string()]);
        assert_eq!(view.log_key, None);
        assert_eq!(view.mode, Mode::History);
        let _ = view.update(Msg::OpenFile {
            path: "src/a.rs".into(),
            rev: None,
            tab: FileTab::Blame,
        });
        assert_eq!(view.mode, Mode::File);
        let _ = view.update(Msg::CloseFile);
        assert_eq!(view.mode, Mode::History);
        assert!(view.file.is_none());
    }

    #[test]
    fn dropping_a_branch_on_another_asks_what_to_do() {
        let mut view = GitView::default();
        let _ = view.update(Msg::SidePress(SideItem::Remote("origin/x".into())));
        let _ = view.update(Msg::SideHover(SideItem::Local("main".into()), true));
        assert_eq!(view.drag_over, Some(SideItem::Local("main".into())));
        let _ = view.update(Msg::SideRelease(SideItem::Local("main".into())));
        assert_eq!(
            view.dialog,
            Some(Dialog::Drop {
                source: "origin/x".into(),
                target: "main".into(),
            })
        );
        assert!(view.drag.is_none());
        // Soltar na mesma branch ou numa remota nao abre nada.
        view.dialog = None;
        let _ = view.update(Msg::SidePress(SideItem::Local("main".into())));
        let _ = view.update(Msg::SideRelease(SideItem::Local("main".into())));
        let _ = view.update(Msg::SidePress(SideItem::Local("main".into())));
        let _ = view.update(Msg::SideRelease(SideItem::Remote("origin/x".into())));
        assert!(view.dialog.is_none());
    }

    #[test]
    fn dragging_a_rebase_step_moves_it() {
        let step = |oid: &str| RebaseStep {
            oid: oid.into(),
            subject: oid.into(),
            message: oid.into(),
            action: RebaseAction::Pick,
        };
        let mut view = GitView {
            dialog: Some(Dialog::Rebase {
                base: "aaaa".into(),
                steps: vec![step("a"), step("b"), step("c")],
            }),
            ..GitView::default()
        };
        let _ = view.update(Msg::RebaseDragStart(2));
        let _ = view.update(Msg::RebaseDragOver(1));
        let _ = view.update(Msg::RebaseDragOver(0));
        let _ = view.update(Msg::DragEnd);
        let _ = view.update(Msg::RebaseDragOver(2));
        let Some(Dialog::Rebase { steps, .. }) = &view.dialog else {
            panic!("rebase fechou");
        };
        let order: Vec<&str> = steps.iter().map(|s| s.oid.as_str()).collect();
        assert_eq!(order, vec!["c", "a", "b"]);
    }

    #[test]
    fn commit_reason_explains_the_disabled_button() {
        let mut view = GitView::default();
        assert!(view.commit_blocked_reason().is_some());
        view.summary = "Arruma".into();
        view.amend = true;
        view.refs.head_oid = Some("abc".into());
        assert_eq!(view.commit_blocked_reason(), None);
        assert!(view.can_commit());
    }

    #[test]
    fn refs_key_changes_when_a_branch_moves() {
        let mut refs = RepoRefs::default();
        refs.locals.push(git_history::BranchRef {
            name: "main".into(),
            oid: "a".into(),
            upstream: None,
            ahead: 0,
            behind: 0,
            gone: false,
            is_head: true,
        });
        let before = refs_key(&refs);
        refs.locals[0].oid = "b".into();
        assert_ne!(before, refs_key(&refs));
    }

    #[test]
    fn commit_needs_summary_and_staged_or_amend() {
        let mut view = GitView::default();
        assert!(!view.can_commit());
        view.summary = "Corrige".into();
        assert!(!view.can_commit());
        view.amend = true;
        view.refs.head_oid = Some("abc".into());
        assert!(view.can_commit());
        assert_eq!(view.commit_message(), "Corrige");
    }

    #[test]
    fn changes_summary_returns_root_and_sorted_deduped_paths() {
        let mut view = GitView::default();
        assert!(view.changes_summary().is_none());
        view.root = Some(PathBuf::from("/repo"));
        view.status = Some(orbit_core::git::parse_status_v2(
            b"# branch.head main\x001 MM N... 100644 100644 100644 aaa bbb src/z.rs\x00? src/a.rs\x00",
        ));
        let (root, scope, files) = view.changes_summary().unwrap();
        assert_eq!(root, PathBuf::from("/repo"));
        assert!(!scope.is_empty());
        assert_eq!(files, vec!["src/a.rs".to_string(), "src/z.rs".to_string()]);
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use orbit_host::activity::Recorder;

    #[test]
    fn commits_and_amends_from_the_git_area_reach_the_recorder() {
        let dir = std::env::temp_dir().join(format!("orbit-gitview-{}", uuid::Uuid::new_v4()));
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
        let recorder = Recorder::start(&dir.join("config"), true);
        let commit = |text: &str, amend: bool| {
            std::fs::write(root.join("a.txt"), text).unwrap();
            git(&["add", "a.txt"]);
            let op = Op::Commit {
                message: "change".to_string(),
                amend,
            };
            run_and_record(&op, &root, &RepoRefs::default(), true, &recorder).unwrap();
        };
        commit("a\n", false);
        commit("a\nb\n", true);
        let days = recorder.snapshot().unwrap().days();
        let stats = days.values().next().unwrap();
        assert_eq!((stats.commits, stats.added), (1, 2));
        drop(recorder);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
