//! Leitura do estado git de um repositorio usando o `git` do sistema.
//!
//! Nada aqui toca a UI: as funcoes que executam `git` sao bloqueantes e devem rodar numa
//! thread propria. A interpretacao da saida (`status --porcelain=v2 -z` e diff unificado)
//! e pura e testada sem processo externo.

use crate::i18n::{tr, trf};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Limite de linhas de diff entregues a UI; o resto e descartado com `truncated = true`.
pub const MAX_DIFF_LINES: usize = 20_000;
/// Limite de bytes lidos de um arquivo nao rastreado para montar o diff.
pub const MAX_UNTRACKED_BYTES: u64 = 2 * 1024 * 1024;
/// Limite de entradas de status; repositorios gigantes nao travam a lista.
pub const MAX_STATUS_ENTRIES: usize = 5_000;

/// Tipo de mudanca de um lado (indice ou arvore de trabalho) de uma entrada de status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Modified,
    TypeChanged,
    Added,
    Deleted,
    Renamed,
    Copied,
    Unmerged,
    Untracked,
}

impl ChangeKind {
    /// Tipo pela letra do `git diff --name-status` (`M`, `A`, `R`...).
    pub fn from_code(code: char) -> Option<Self> {
        match code {
            'M' => Some(Self::Modified),
            'T' => Some(Self::TypeChanged),
            'A' => Some(Self::Added),
            'D' => Some(Self::Deleted),
            'R' => Some(Self::Renamed),
            'C' => Some(Self::Copied),
            'U' => Some(Self::Unmerged),
            _ => None,
        }
    }

    /// Letra curta usada na lista (mesma convencao do `git status --short`).
    pub fn letter(self) -> char {
        match self {
            Self::Modified => 'M',
            Self::TypeChanged => 'T',
            Self::Added => 'A',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Copied => 'C',
            Self::Unmerged => 'U',
            Self::Untracked => 'U',
        }
    }

    /// Rotulo em portugues para dicas e leitores de tela.
    pub fn label(self) -> &'static str {
        match self {
            Self::Modified => "Modificado",
            Self::TypeChanged => "Tipo alterado",
            Self::Added => "Adicionado",
            Self::Deleted => "Removido",
            Self::Renamed => "Renomeado",
            Self::Copied => "Copiado",
            Self::Unmerged => "Em conflito",
            Self::Untracked => "Não rastreado",
        }
    }
}

/// Uma linha do `git status`: um caminho com o estado do indice e da arvore de trabalho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    /// Caminho relativo a raiz do repositorio, com `/` como separador.
    pub path: String,
    /// Caminho de origem em renomeacoes e copias.
    pub orig_path: Option<String>,
    /// Mudanca registrada no indice (preparada para commit).
    pub index: Option<ChangeKind>,
    /// Mudanca na arvore de trabalho ainda nao preparada.
    pub worktree: Option<ChangeKind>,
}

impl StatusEntry {
    pub fn is_untracked(&self) -> bool {
        self.worktree == Some(ChangeKind::Untracked)
    }

    pub fn is_conflicted(&self) -> bool {
        self.index == Some(ChangeKind::Unmerged) || self.worktree == Some(ChangeKind::Unmerged)
    }

    /// Tem mudanca preparada (exceto conflitos, que tem grupo proprio).
    pub fn is_staged(&self) -> bool {
        !self.is_conflicted() && self.index.is_some()
    }

    /// Tem mudanca na arvore de trabalho que ainda nao foi preparada.
    pub fn is_unstaged(&self) -> bool {
        !self.is_conflicted() && !self.is_untracked() && self.worktree.is_some()
    }
}

/// Ramo atual e distancia do upstream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BranchInfo {
    /// Nome do ramo; `None` com HEAD destacado.
    pub head: Option<String>,
    /// Commit atual; `None` num repositorio sem commits.
    pub oid: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

impl BranchInfo {
    /// Short text for the header: the branch name, or the abbreviated commit when detached.
    pub fn display_name(&self) -> String {
        match (&self.head, &self.oid) {
            (Some(name), _) => name.clone(),
            (None, Some(oid)) => {
                crate::i18n::trf("HEAD destacado em {commit}", &[("commit", &short_oid(oid))])
            }
            (None, None) => crate::i18n::tr("HEAD destacado").to_string(),
        }
    }
}

fn short_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

/// Estado completo do repositorio lido de uma vez.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoStatus {
    pub branch: BranchInfo,
    pub entries: Vec<StatusEntry>,
    /// `true` quando havia mais que [`MAX_STATUS_ENTRIES`] entradas.
    pub truncated: bool,
}

impl RepoStatus {
    pub fn staged(&self) -> impl Iterator<Item = &StatusEntry> {
        self.entries.iter().filter(|e| e.is_staged())
    }

    pub fn unstaged(&self) -> impl Iterator<Item = &StatusEntry> {
        self.entries.iter().filter(|e| e.is_unstaged())
    }

    pub fn untracked(&self) -> impl Iterator<Item = &StatusEntry> {
        self.entries.iter().filter(|e| e.is_untracked())
    }

    pub fn conflicted(&self) -> impl Iterator<Item = &StatusEntry> {
        self.entries.iter().filter(|e| e.is_conflicted())
    }

    pub fn find(&self, path: &str) -> Option<&StatusEntry> {
        self.entries.iter().find(|e| e.path == path)
    }

    pub fn is_clean(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Interpreta `git status --porcelain=v2 --branch -z`.
pub fn parse_status_v2(raw: &[u8]) -> RepoStatus {
    let text = String::from_utf8_lossy(raw);
    let mut records = text.split('\0');
    let mut status = RepoStatus::default();

    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        if let Some(header) = record.strip_prefix("# ") {
            parse_branch_header(header, &mut status.branch);
            continue;
        }
        let entry = match record.as_bytes()[0] {
            b'1' => parse_ordinary(record),
            b'2' => {
                // Em `-z`, o caminho de origem vem como o registro seguinte.
                let orig = records.next().map(str::to_string);
                parse_renamed(record, orig)
            }
            b'u' => parse_unmerged(record),
            b'?' => record.strip_prefix("? ").map(|path| StatusEntry {
                path: path.to_string(),
                orig_path: None,
                index: None,
                worktree: Some(ChangeKind::Untracked),
            }),
            _ => None,
        };
        if let Some(entry) = entry {
            if status.entries.len() >= MAX_STATUS_ENTRIES {
                status.truncated = true;
                continue;
            }
            status.entries.push(entry);
        }
    }
    status
}

fn parse_branch_header(header: &str, branch: &mut BranchInfo) {
    let (key, value) = header.split_once(' ').unwrap_or((header, ""));
    match key {
        "branch.oid" => {
            branch.oid = (value != "(initial)" && !value.is_empty()).then(|| value.to_string())
        }
        "branch.head" => {
            branch.head = (value != "(detached)" && !value.is_empty()).then(|| value.to_string())
        }
        "branch.upstream" => branch.upstream = Some(value.to_string()),
        "branch.ab" => {
            for part in value.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    branch.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    branch.behind = n.parse().unwrap_or(0);
                }
            }
        }
        _ => {}
    }
}

fn split_xy(xy: &str) -> (Option<ChangeKind>, Option<ChangeKind>) {
    let mut chars = xy.chars();
    let x = chars.next().and_then(ChangeKind::from_code);
    let y = chars.next().and_then(ChangeKind::from_code);
    (x, y)
}

fn parse_ordinary(record: &str) -> Option<StatusEntry> {
    // 1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>
    let fields: Vec<&str> = record.splitn(9, ' ').collect();
    let (index, worktree) = split_xy(fields.get(1)?);
    Some(StatusEntry {
        path: fields.get(8)?.to_string(),
        orig_path: None,
        index,
        worktree,
    })
}

fn parse_renamed(record: &str, orig: Option<String>) -> Option<StatusEntry> {
    // 2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>
    let fields: Vec<&str> = record.splitn(10, ' ').collect();
    let (index, worktree) = split_xy(fields.get(1)?);
    Some(StatusEntry {
        path: fields.get(9)?.to_string(),
        orig_path: orig.filter(|o| !o.is_empty()),
        index,
        worktree,
    })
}

fn parse_unmerged(record: &str) -> Option<StatusEntry> {
    // u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>
    let fields: Vec<&str> = record.splitn(11, ' ').collect();
    Some(StatusEntry {
        path: fields.get(10)?.to_string(),
        orig_path: None,
        index: Some(ChangeKind::Unmerged),
        worktree: Some(ChangeKind::Unmerged),
    })
}

/// Qual versao de um arquivo comparar.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiffSide {
    /// Indice contra HEAD (`git diff --cached`).
    Staged,
    /// Arvore de trabalho contra o indice (`git diff`).
    Unstaged,
    /// Arquivo nao rastreado: todo o conteudo aparece como adicionado.
    Untracked,
    /// Arvore de trabalho contra HEAD, preparado ou nao (`git diff HEAD`).
    Uncommitted,
    /// HEAD contra o ponto em que saiu da base (`git diff <base>...HEAD`).
    AgainstBase(String),
}

impl DiffSide {
    /// Revisao passada ao `git diff` para os lados que comparam com um commit.
    fn revision(&self) -> Result<Option<String>, GitError> {
        match self {
            DiffSide::Staged | DiffSide::Unstaged | DiffSide::Untracked => Ok(None),
            DiffSide::Uncommitted => Ok(Some("HEAD".to_string())),
            DiffSide::AgainstBase(base) => {
                if !is_valid_base(base) {
                    return Err(GitError::Failed(trf(
                        "Base inválida: {base}",
                        &[("base", base)],
                    )));
                }
                Ok(Some(format!("{base}...HEAD")))
            }
        }
    }
}

/// Uma base so pode ser um nome de ref: nada que o git leia como opcao ou intervalo.
pub fn is_valid_base(base: &str) -> bool {
    !base.is_empty()
        && !base.starts_with('-')
        && !base.contains("..")
        && !base.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Argumentos do `git diff` de um arquivo (sem os caminhos).
fn diff_args(side: &DiffSide) -> Result<Vec<String>, GitError> {
    let mut args: Vec<String> = ["diff", "--no-color", "--no-ext-diff", "-M"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if *side == DiffSide::Staged {
        args.push("--cached".to_string());
    }
    if let Some(rev) = side.revision()? {
        args.push(rev);
    }
    Ok(args)
}

/// Arquivo listado por `git diff --name-status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeFile {
    pub path: String,
    /// Origem de uma renomeacao ou copia.
    pub orig_path: Option<String>,
    pub kind: ChangeKind,
}

/// Arquivos de um escopo de comparacao, com aviso de corte.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScopeFiles {
    pub files: Vec<ScopeFile>,
    pub truncated: bool,
}

/// Le a saida de `git diff --name-status -z`. Renomeacoes e copias trazem a origem antes do
/// destino; codigos desconhecidos viram modificacao.
pub fn parse_name_status(raw: &[u8], max: usize) -> ScopeFiles {
    let text = String::from_utf8_lossy(raw);
    let mut fields = text.split('\0').filter(|f| !f.is_empty());
    let mut out = ScopeFiles::default();
    while let Some(code) = fields.next() {
        let letter = code.chars().next().unwrap_or('M');
        let kind = ChangeKind::from_code(letter).unwrap_or(ChangeKind::Modified);
        let (orig_path, path) = if matches!(letter, 'R' | 'C') {
            let orig = fields.next();
            (orig.map(str::to_string), fields.next())
        } else {
            (None, fields.next())
        };
        let Some(path) = path else {
            break;
        };
        if out.files.len() == max {
            out.truncated = true;
            break;
        }
        out.files.push(ScopeFile {
            path: path.to_string(),
            orig_path,
            kind,
        });
    }
    out
}

/// Arquivos alterados num lado que compara com um commit (`Uncommitted` ou `AgainstBase`).
/// Os outros lados vem de `read_status` e devolvem lista vazia.
pub fn list_scope_files(root: &Path, side: &DiffSide) -> Result<ScopeFiles, GitError> {
    let Some(rev) = side.revision()? else {
        return Ok(ScopeFiles::default());
    };
    let output = run_checked(
        root,
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--name-status",
            "-z",
            "-M",
            &rev,
            "--",
        ],
    )?;
    Ok(parse_name_status(&output.stdout, MAX_STATUS_ENTRIES))
}

/// Bases oferecidas para revisar a branch atual, na ordem de preferencia: a branch padrao do
/// remoto, depois `main`, `master` e `develop`, cada uma local e no remoto. A branch atual fica
/// de fora. `refs` sao nomes curtos (`main`, `origin/main`); `remote_head` e o alvo de
/// `origin/HEAD` (`origin/main`).
pub fn base_candidates(
    refs: &[String],
    remote_head: Option<&str>,
    current: Option<&str>,
) -> Vec<String> {
    const MAX: usize = 4;
    let has = |name: &str| refs.iter().any(|r| r == name);
    let mut names: Vec<String> = Vec::new();
    if let Some(head) = remote_head {
        if let Some((_, branch)) = head.split_once('/') {
            names.push(branch.to_string());
        }
    }
    for name in ["main", "master", "develop"] {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    let mut remotes: Vec<&str> = Vec::new();
    if let Some((remote, _)) = remote_head.and_then(|h| h.split_once('/')) {
        remotes.push(remote);
    }
    if !remotes.contains(&"origin") {
        remotes.push("origin");
    }
    let mut out: Vec<String> = Vec::new();
    let push = |candidate: String, out: &mut Vec<String>| {
        if has(&candidate)
            && Some(candidate.as_str()) != current
            && !out.contains(&candidate)
            && is_valid_base(&candidate)
        {
            out.push(candidate);
        }
    };
    for name in &names {
        push(name.clone(), &mut out);
        for remote in &remotes {
            push(format!("{remote}/{name}"), &mut out);
        }
    }
    out.truncate(MAX);
    out
}

/// Le as refs e a branch padrao do remoto e devolve [`base_candidates`].
pub fn read_base_candidates(root: &Path, current: Option<&str>) -> Result<Vec<String>, GitError> {
    let output = run_checked(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let refs: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|r| !r.is_empty() && !r.ends_with("/HEAD"))
        .map(str::to_string)
        .collect();
    let head = run(
        root,
        &["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"],
    )?;
    let remote_head = head
        .status
        .success()
        .then(|| String::from_utf8_lossy(&head.stdout).trim().to_string())
        .filter(|h| !h.is_empty());
    Ok(base_candidates(&refs, remote_head.as_deref(), current))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    /// Cabecalhos `diff --git`, `index`, `---`, `+++`, modos e renomeacoes.
    Meta,
    /// `@@ -a,b +c,d @@ contexto`.
    Hunk,
    Context,
    Added,
    Removed,
    /// `\ No newline at end of file`.
    NoNewline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    /// Numero da linha na versao antiga (contexto e removidas).
    pub old_no: Option<u32>,
    /// Numero da linha na versao nova (contexto e adicionadas).
    pub new_no: Option<u32>,
    /// Texto sem o prefixo `+`/`-`/espaco.
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub lines: Vec<DiffLine>,
    pub binary: bool,
    pub truncated: bool,
}

impl FileDiff {
    pub fn added(&self) -> usize {
        self.lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Added)
            .count()
    }

    pub fn removed(&self) -> usize {
        self.lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Removed)
            .count()
    }

    pub fn is_empty(&self) -> bool {
        !self.binary
            && !self
                .lines
                .iter()
                .any(|l| !matches!(l.kind, DiffLineKind::Meta))
    }
}

/// Interpreta um diff unificado (inclusive o combinado `diff --cc` de conflitos).
pub fn parse_unified_diff(raw: &str, max_lines: usize) -> FileDiff {
    let mut diff = FileDiff::default();
    let mut old_no = 0u32;
    let mut new_no = 0u32;
    let mut combined = false;
    let mut in_hunk = false;

    for line in raw.lines() {
        if diff.lines.len() >= max_lines {
            diff.truncated = true;
            break;
        }
        if line.starts_with("diff --") {
            combined = line.starts_with("diff --cc") || line.starts_with("diff --combined");
            in_hunk = false;
            diff.lines.push(meta(line));
            continue;
        }
        if line.starts_with("Binary files ") && line.ends_with(" differ") {
            diff.binary = true;
            diff.lines.push(meta(line));
            continue;
        }
        if line.starts_with("@@") {
            in_hunk = true;
            if let Some((old, new)) = parse_hunk_header(line) {
                old_no = old;
                new_no = new;
            }
            diff.lines.push(DiffLine {
                kind: DiffLineKind::Hunk,
                old_no: None,
                new_no: None,
                text: line.to_string(),
            });
            continue;
        }
        if !in_hunk {
            diff.lines.push(meta(line));
            continue;
        }
        if let Some(rest) = line.strip_prefix('\\') {
            diff.lines.push(DiffLine {
                kind: DiffLineKind::NoNewline,
                old_no: None,
                new_no: None,
                text: rest.trim_start().to_string(),
            });
            continue;
        }
        if combined {
            // Duas colunas de marcadores, uma por pai.
            let (marks, text) = split_at_char(line, 2);
            let kind = if marks.contains('+') {
                DiffLineKind::Added
            } else if marks.contains('-') {
                DiffLineKind::Removed
            } else {
                DiffLineKind::Context
            };
            diff.lines.push(DiffLine {
                kind,
                old_no: None,
                new_no: None,
                text: text.to_string(),
            });
            continue;
        }
        let (mark, text) = split_at_char(line, 1);
        let (kind, old, new) = match mark {
            "+" => {
                new_no += 1;
                (DiffLineKind::Added, None, Some(new_no))
            }
            "-" => {
                old_no += 1;
                (DiffLineKind::Removed, Some(old_no), None)
            }
            _ => {
                old_no += 1;
                new_no += 1;
                (DiffLineKind::Context, Some(old_no), Some(new_no))
            }
        };
        diff.lines.push(DiffLine {
            kind,
            old_no: old,
            new_no: new,
            text: text.to_string(),
        });
    }
    diff
}

fn meta(line: &str) -> DiffLine {
    DiffLine {
        kind: DiffLineKind::Meta,
        old_no: None,
        new_no: None,
        text: line.to_string(),
    }
}

fn split_at_char(line: &str, n: usize) -> (&str, &str) {
    let idx = line
        .char_indices()
        .nth(n)
        .map(|(i, _)| i)
        .unwrap_or(line.len());
    line.split_at(idx)
}

/// Le `@@ -a[,b] +c[,d] @@` e devolve o numero da linha anterior ao primeiro de cada lado.
fn parse_hunk_header(line: &str) -> Option<(u32, u32)> {
    let mut parts = line.split_whitespace().skip(1);
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let start = |range: &str| -> Option<u32> {
        let first = range.split(',').next()?;
        first.parse::<u32>().ok()
    };
    Some((start(old)?.saturating_sub(1), start(new)?.saturating_sub(1)))
}

/// Monta o diff de um arquivo nao rastreado: tudo adicionado, ou binario.
pub fn untracked_diff(
    path: &str,
    bytes: &[u8],
    truncated_read: bool,
    max_lines: usize,
) -> FileDiff {
    let header = format!("diff --git a/{path} b/{path}");
    let mut diff = FileDiff {
        lines: vec![meta(&header), meta("new file")],
        ..FileDiff::default()
    };
    let probe = &bytes[..bytes.len().min(8 * 1024)];
    if probe.contains(&0) {
        diff.binary = true;
        diff.lines.push(meta(crate::i18n::tr("Arquivo binário")));
        return diff;
    }
    let text = String::from_utf8_lossy(bytes);
    let count = text.lines().count();
    diff.lines.push(DiffLine {
        kind: DiffLineKind::Hunk,
        old_no: None,
        new_no: None,
        text: format!("@@ -0,0 +1,{count} @@"),
    });
    for (i, line) in text.lines().enumerate() {
        if diff.lines.len() >= max_lines {
            diff.truncated = true;
            break;
        }
        diff.lines.push(DiffLine {
            kind: DiffLineKind::Added,
            old_no: None,
            new_no: Some(i as u32 + 1),
            text: line.to_string(),
        });
    }
    if truncated_read {
        diff.truncated = true;
    }
    diff
}

/// Erro ao consultar o git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitError {
    /// O executavel `git` nao foi encontrado no PATH.
    NotInstalled,
    /// A pasta nao esta dentro de um repositorio.
    NotARepository,
    /// O comando falhou; carrega a primeira linha util do stderr.
    Failed(String),
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled => f.write_str(tr("git não encontrado no PATH")),
            Self::NotARepository => f.write_str(tr("Esta pasta não está em um repositório git")),
            Self::Failed(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for GitError {}

pub fn git_command(cwd: &Path) -> Command {
    let mut cmd = git_command_with_magic(cwd);
    // Caminhos vindos do status sao literais: `*`, `?` e `:(` nao viram pathspec.
    cmd.arg("--literal-pathspecs");
    cmd
}

/// Como [`git_command`], mas sem `--literal-pathspecs`: para comandos que montam pathspecs
/// proprios por dentro (o `stash -u` limpa os arquivos novos com `:/`).
pub(crate) fn git_command_with_magic(cwd: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .args([
            "--no-optional-locks",
            "-c",
            "core.quotepath=false",
            "-c",
            "color.ui=false",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub(crate) fn run(cwd: &Path, args: &[&str]) -> Result<Output, GitError> {
    git_command(cwd).args(args).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            GitError::NotInstalled
        } else {
            GitError::Failed(e.to_string())
        }
    })
}

pub(crate) fn failure(output: &Output) -> GitError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(tr("git falhou"));
    if line.contains("not a git repository") {
        GitError::NotARepository
    } else {
        GitError::Failed(line.to_string())
    }
}

/// Descobre a raiz do repositorio que contem `cwd`.
pub fn discover_root(cwd: &Path) -> Result<PathBuf, GitError> {
    let output = run(cwd, &["rev-parse", "--show-toplevel"])?;
    if !output.status.success() {
        return Err(failure(&output));
    }
    let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if root.is_empty() {
        return Err(GitError::NotARepository);
    }
    Ok(dunce::simplified(Path::new(&root)).to_path_buf())
}

/// Le ramo e status da raiz `root`.
pub fn read_status(root: &Path) -> Result<RepoStatus, GitError> {
    let output = run(
        root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
        ],
    )?;
    if !output.status.success() {
        return Err(failure(&output));
    }
    Ok(parse_status_v2(&output.stdout))
}

/// Tipo de arquivo para a lista do painel Git: testes e gerados podem ficar recolhidos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathClass {
    Code,
    /// `*_test.*`, `*.test.*`, `*.spec.*` ou dentro de `tests/`.
    Test,
    /// Lockfiles e snapshots (`Cargo.lock`, `package-lock.json`, `*.snap`...).
    Generated,
}

/// Lockfiles reconhecidos pelo nome exato.
const LOCKFILES: [&str; 4] = [
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
];

/// Classifica um caminho relativo do repositorio (separador `/` ou `\`).
pub fn classify_path(path: &str) -> PathClass {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    let Some((name, dirs)) = parts.split_last() else {
        return PathClass::Code;
    };
    let lower = name.to_ascii_lowercase();
    if LOCKFILES.contains(name) || lower.ends_with(".snap") {
        return PathClass::Generated;
    }
    let (stem, has_ext) = match lower.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => (stem, true),
        _ => (lower.as_str(), false),
    };
    let named_like_test =
        has_ext && (stem.ends_with("_test") || stem.ends_with(".test") || stem.ends_with(".spec"));
    if named_like_test || dirs.iter().any(|d| d.eq_ignore_ascii_case("tests")) {
        return PathClass::Test;
    }
    PathClass::Code
}

/// Le o diff de um arquivo. `orig_path` inclui a origem de uma renomeacao preparada.
pub fn read_diff(
    root: &Path,
    path: &str,
    orig_path: Option<&str>,
    side: DiffSide,
) -> Result<FileDiff, GitError> {
    if side == DiffSide::Untracked {
        return read_untracked(root, path);
    }
    let mut args = diff_args(&side)?;
    args.push("--".to_string());
    if let Some(orig) = orig_path {
        args.push(orig.to_string());
    }
    args.push(path.to_string());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run(root, &args)?;
    if !output.status.success() {
        return Err(failure(&output));
    }
    Ok(parse_unified_diff(
        &String::from_utf8_lossy(&output.stdout),
        MAX_DIFF_LINES,
    ))
}

fn read_untracked(root: &Path, path: &str) -> Result<FileDiff, GitError> {
    let full = root.join(path);
    let file = std::fs::File::open(&full).map_err(|e| GitError::Failed(e.to_string()))?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut bytes = Vec::new();
    file.take(MAX_UNTRACKED_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|e| GitError::Failed(e.to_string()))?;
    Ok(untracked_diff(
        path,
        &bytes,
        size > MAX_UNTRACKED_BYTES,
        MAX_DIFF_LINES,
    ))
}

/// Caminhos por chamada do git, para nao estourar o limite de linha de comando do Windows.
const PATHS_PER_CALL: usize = 200;

pub(crate) fn run_checked(cwd: &Path, args: &[&str]) -> Result<Output, GitError> {
    let output = run(cwd, args)?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(failure(&output))
    }
}

/// Roda `base -- <paths>` em lotes.
fn run_with_paths(root: &Path, base: &[&str], paths: &[String]) -> Result<(), GitError> {
    for chunk in paths.chunks(PATHS_PER_CALL) {
        let mut args: Vec<&str> = base.to_vec();
        args.push("--");
        args.extend(chunk.iter().map(String::as_str));
        run_checked(root, &args)?;
    }
    Ok(())
}

/// Prepara os caminhos para commit, inclusive remocoes e arquivos novos.
pub fn stage(root: &Path, paths: &[String]) -> Result<(), GitError> {
    run_with_paths(root, &["add", "-A"], paths)
}

/// Prepara todas as alteracoes de arquivos ja rastreados (sem os nao rastreados).
pub fn stage_tracked(root: &Path) -> Result<(), GitError> {
    run_checked(root, &["add", "-u"]).map(|_| ())
}

/// Tira os caminhos do indice, mantendo a arvore de trabalho intacta. `has_head` e `false`
/// num repositorio sem commits, onde nao ha HEAD para voltar.
pub fn unstage(root: &Path, paths: &[String], has_head: bool) -> Result<(), GitError> {
    if has_head {
        run_with_paths(root, &["reset", "-q", "HEAD"], paths)
    } else {
        run_with_paths(root, &["rm", "--cached", "-r", "-q"], paths)
    }
}

/// Tira tudo do indice.
pub fn unstage_all(root: &Path, has_head: bool) -> Result<(), GitError> {
    if has_head {
        run_checked(root, &["reset", "-q"]).map(|_| ())
    } else {
        run_checked(root, &["rm", "--cached", "-r", "-q", "."]).map(|_| ())
    }
}

/// Descarta as alteracoes da arvore de trabalho nos caminhos rastreados, voltando cada um
/// para a versao do indice. O que ja esta preparado fica como esta.
pub fn discard_tracked(root: &Path, paths: &[String]) -> Result<(), GitError> {
    run_with_paths(root, &["restore", "--worktree"], paths)
}

/// Apaga arquivos nao rastreados. So aceita caminhos que o git lista como nao rastreados,
/// e nunca toca arquivos ignorados.
pub fn discard_untracked(root: &Path, paths: &[String]) -> Result<(), GitError> {
    run_with_paths(root, &["clean", "-f", "-q"], paths)
}

/// Limpa a mensagem de commit: tira espacos no fim das linhas, no inicio do titulo e linhas
/// vazias nas pontas.
/// Devolve `None` quando nao sobra texto.
pub fn normalize_commit_message(message: &str) -> Option<String> {
    let lines: Vec<&str> = message.lines().map(str::trim_end).collect();
    let start = lines.iter().position(|l| !l.is_empty())?;
    let end = lines.iter().rposition(|l| !l.is_empty())?;
    let mut out = lines[start].trim_start().to_string();
    for line in &lines[start + 1..=end] {
        out.push('\n');
        out.push_str(line);
    }
    Some(out)
}

/// Linhas preparadas (`git diff --cached`) que parecem conter segredos. So olha as linhas
/// adicionadas; arquivos binarios ficam de fora.
pub fn staged_secrets(root: &Path) -> Result<Vec<crate::secrets::StagedSecret>, GitError> {
    let output = run_checked(
        root,
        &[
            "diff",
            "--cached",
            "--no-color",
            "--no-ext-diff",
            "-M",
            "-U0",
        ],
    )?;
    Ok(crate::secrets::scan_added_lines(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

/// Faz o commit do que esta preparado e devolve o hash curto do novo commit.
///
/// A mensagem vai pelo stdin (`-F -`), sem editor. Linhas com `#` ficam: so o editor do git
/// poe comentarios, e aqui elas sao texto da pessoa (`#45 corrige o login`). Hooks do repositorio rodam normalmente.
pub fn commit(root: &Path, message: &str) -> Result<String, GitError> {
    use std::io::Write;

    let Some(message) = normalize_commit_message(message) else {
        return Err(GitError::Failed(
            tr("Escreva uma mensagem de commit").into(),
        ));
    };
    let mut child = git_command(root)
        .args(["commit", "--quiet", "--cleanup=whitespace", "-F", "-"])
        .env("GIT_EDITOR", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                GitError::NotInstalled
            } else {
                GitError::Failed(e.to_string())
            }
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(message.as_bytes())
            .map_err(|e| GitError::Failed(e.to_string()))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| GitError::Failed(e.to_string()))?;
    if !output.status.success() {
        return Err(commit_failure(&output));
    }
    let head = run_checked(root, &["rev-parse", "--short", "HEAD"])?;
    Ok(String::from_utf8_lossy(&head.stdout).trim().to_string())
}

/// O `git commit` costuma explicar o motivo no stdout (ex.: nada preparado).
pub(crate) fn commit_failure(output: &Output) -> GitError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(tr("git commit falhou"));
    GitError::Failed(line.to_string())
}

/// Branch local, como listada em `refs/heads`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBranch {
    pub name: String,
    /// Hash curto do ultimo commit.
    pub oid: String,
    pub upstream: Option<String>,
    /// Branch atual desta arvore de trabalho.
    pub is_head: bool,
    /// Pasta da worktree onde a branch esta em uso, quando nao e esta.
    pub worktree: Option<PathBuf>,
    /// Titulo do ultimo commit.
    pub subject: String,
}

/// Arvore de trabalho registrada no repositorio (`git worktree list`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Worktree {
    pub path: PathBuf,
    /// Hash curto do HEAD; vazio num repositorio sem commits.
    pub head: String,
    /// Branch em uso, sem `refs/heads/`; `None` quando o HEAD esta solto.
    pub branch: Option<String>,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// Separador de campos do `for-each-ref`; nao aparece em nomes de ref nem em caminhos.
const FIELD_SEP: char = '\u{1f}';

const BRANCH_FORMAT: &str = "%(refname:short)%1f%(objectname:short)%1f%(upstream:short)%1f%(HEAD)%1f%(worktreepath)%1f%(contents:subject)";

/// Le a saida do `for-each-ref` com [`BRANCH_FORMAT`]. `here` e a raiz desta arvore de
/// trabalho, para nao marcar a propria pasta como "em uso em outra worktree".
pub fn parse_branches(raw: &str, here: &Path) -> Vec<LocalBranch> {
    raw.lines()
        .filter_map(|line| {
            let mut fields = line.split(FIELD_SEP);
            let name = fields.next()?.trim();
            if name.is_empty() {
                return None;
            }
            let oid = fields.next().unwrap_or("").trim().to_string();
            let upstream = fields
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let is_head = fields.next().unwrap_or("").trim() == "*";
            let worktree = fields
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|p| dunce::simplified(Path::new(p)).to_path_buf())
                .filter(|p| !is_head && !same_path(p, here));
            let subject = fields.collect::<Vec<_>>().join(" ").trim().to_string();
            Some(LocalBranch {
                name: name.to_string(),
                oid,
                upstream,
                is_head,
                worktree,
                subject,
            })
        })
        .collect()
}

/// Le a saida de `git worktree list --porcelain`.
pub fn parse_worktrees(raw: &str) -> Vec<Worktree> {
    let mut out = Vec::new();
    let mut current: Option<Worktree> = None;
    for line in raw.lines() {
        if line.is_empty() {
            out.extend(current.take());
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            out.extend(current.take());
            current = Some(Worktree {
                path: dunce::simplified(Path::new(value)).to_path_buf(),
                ..Worktree::default()
            });
            continue;
        }
        let Some(wt) = current.as_mut() else {
            continue;
        };
        match key {
            "HEAD" => wt.head = short_oid(value).to_string(),
            "branch" => {
                wt.branch = Some(
                    value
                        .strip_prefix("refs/heads/")
                        .unwrap_or(value)
                        .to_string(),
                )
            }
            "bare" => wt.bare = true,
            "locked" => wt.locked = true,
            "prunable" => wt.prunable = true,
            _ => {}
        }
    }
    out.extend(current);
    out
}

fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Lista as branches locais.
pub fn list_branches(root: &Path) -> Result<Vec<LocalBranch>, GitError> {
    let format = format!("--format={BRANCH_FORMAT}");
    let output = run_checked(
        root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            &format,
            "refs/heads",
        ],
    )?;
    Ok(parse_branches(
        &String::from_utf8_lossy(&output.stdout),
        root,
    ))
}

/// Lista as arvores de trabalho do repositorio, a principal primeiro.
pub fn list_worktrees(root: &Path) -> Result<Vec<Worktree>, GitError> {
    let output = run_checked(root, &["worktree", "list", "--porcelain"])?;
    Ok(parse_worktrees(&String::from_utf8_lossy(&output.stdout)))
}

/// Confere se `name` e um nome de branch valido e devolve a forma normalizada pelo git.
pub fn check_branch_name(root: &Path, name: &str) -> Result<String, GitError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(GitError::Failed(tr("Escreva o nome da branch").into()));
    }
    if name.starts_with('-') {
        return Err(GitError::Failed(trf(
            "Nome de branch inválido: {name}",
            &[("name", &name)],
        )));
    }
    let output = run(root, &["check-ref-format", "--branch", name])?;
    if !output.status.success() {
        return Err(GitError::Failed(trf(
            "Nome de branch inválido: {name}",
            &[("name", &name)],
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Troca para a branch local `name`. O git recusa quando a troca perderia alteracoes.
pub fn switch_branch(root: &Path, name: &str) -> Result<(), GitError> {
    let name = check_branch_name(root, name)?;
    run_checked(root, &["switch", "--no-guess", "--quiet", &name]).map(|_| ())
}

/// Cria a branch `name` a partir do HEAD atual e troca para ela, levando as alteracoes.
pub fn create_branch(root: &Path, name: &str) -> Result<String, GitError> {
    let name = check_branch_name(root, name)?;
    run_checked(root, &["switch", "--quiet", "-c", &name])?;
    Ok(name)
}

/// Pasta sugerida para uma worktree da branch `branch`: ao lado do repositorio, com o nome
/// `<repo>-<branch>` (barras viram `-`).
pub fn suggested_worktree_path(root: &Path, branch: &str) -> PathBuf {
    let repo = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".to_string());
    let slug: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches(|c| c == '-' || c == '.');
    let name = format!("{repo}-{}", if slug.is_empty() { "worktree" } else { slug });
    root.parent().unwrap_or(root).join(name)
}

/// Cria uma worktree nova em `path` com a branch nova `branch`, a partir do HEAD atual.
pub fn add_worktree(root: &Path, path: &Path, branch: &str) -> Result<(), GitError> {
    let branch = check_branch_name(root, branch)?;
    if path.exists() {
        return Err(GitError::Failed(trf(
            "A pasta {path} já existe",
            &[("path", &path.display())],
        )));
    }
    let path = path.to_string_lossy();
    run_checked(root, &["worktree", "add", "--quiet", "-b", &branch, &path]).map(|_| ())
}

/// Remove a worktree em `path`. O git recusa quando ela tem alteracoes nao commitadas.
pub fn remove_worktree(root: &Path, path: &Path) -> Result<(), GitError> {
    let path = path.to_string_lossy();
    run_checked(root, &["worktree", "remove", &path]).map(|_| ())
}

/// Limite de linhas anotadas lidas de `git blame`; arquivos maiores param aqui.
pub const MAX_BLAME_LINES: usize = 200_000;

/// Autoria de uma linha segundo `git blame --line-porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// Hash completo do commit; so zeros quando a linha ainda nao foi commitada.
    pub hash: String,
    pub author: String,
    /// Segundos Unix de `author-time`.
    pub author_time: i64,
    pub summary: String,
}

impl BlameLine {
    /// `true` para linhas alteradas na arvore de trabalho e ainda sem commit.
    pub fn is_uncommitted(&self) -> bool {
        !self.hash.is_empty() && self.hash.bytes().all(|b| b == b'0')
    }

    /// Os 7 primeiros caracteres do hash.
    pub fn short_hash(&self) -> &str {
        self.hash.get(..7).unwrap_or(&self.hash)
    }
}

fn is_blame_header(line: &str) -> Option<&str> {
    let hash = line.split(' ').next()?;
    let valid = matches!(hash.len(), 40 | 64) && hash.bytes().all(|b| b.is_ascii_hexdigit());
    (valid && line.len() > hash.len()).then_some(hash)
}

/// Interpreta a saida de `git blame --line-porcelain`: uma entrada por linha do arquivo,
/// na ordem do arquivo. Registros incompletos ou cortados sao ignorados.
pub fn parse_blame_porcelain(raw: &[u8]) -> Vec<BlameLine> {
    let text = String::from_utf8_lossy(raw);
    let mut out = Vec::new();
    let mut current: Option<BlameLine> = None;
    for line in text.split('\n') {
        if line.starts_with('\t') {
            // A linha de conteudo fecha o registro.
            if let Some(entry) = current.take() {
                out.push(entry);
                if out.len() >= MAX_BLAME_LINES {
                    break;
                }
            }
            continue;
        }
        if let Some(hash) = is_blame_header(line) {
            current = Some(BlameLine {
                hash: hash.to_ascii_lowercase(),
                author: String::new(),
                author_time: 0,
                summary: String::new(),
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        match key {
            "author" => entry.author = value.trim().to_string(),
            "author-time" => entry.author_time = value.trim().parse().unwrap_or(0),
            "summary" => entry.summary = value.trim().to_string(),
            _ => {}
        }
    }
    out
}

/// Executa `git blame --line-porcelain` para `file` a partir da pasta dele. Fora de um
/// repositorio, ou para um arquivo nao rastreado, devolve erro.
pub fn blame_file(file: &Path) -> Result<Vec<BlameLine>, GitError> {
    let dir = file
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .ok_or(GitError::NotARepository)?;
    let name = file
        .file_name()
        .ok_or_else(|| GitError::Failed(tr("caminho sem nome de arquivo").to_string()))?;
    let output = git_command(dir)
        .args(["blame", "--line-porcelain", "--"])
        .arg(name)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                GitError::NotInstalled
            } else {
                GitError::Failed(e.to_string())
            }
        })?;
    if !output.status.success() {
        return Err(failure(&output));
    }
    Ok(parse_blame_porcelain(&output.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(records: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for r in records {
            out.extend_from_slice(r.as_bytes());
            out.push(0);
        }
        out
    }

    #[test]
    fn parses_branch_headers() {
        let raw = z(&[
            "# branch.oid 1234567890abcdef",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -3",
        ]);
        let status = parse_status_v2(&raw);
        assert_eq!(status.branch.head.as_deref(), Some("main"));
        assert_eq!(status.branch.upstream.as_deref(), Some("origin/main"));
        assert_eq!((status.branch.ahead, status.branch.behind), (2, 3));
        assert_eq!(status.branch.display_name(), "main");
        assert!(status.is_clean());
    }

    #[test]
    fn detached_and_initial_heads() {
        let raw = z(&["# branch.oid abcdef0123456", "# branch.head (detached)"]);
        let status = parse_status_v2(&raw);
        assert_eq!(status.branch.head, None);
        assert_eq!(status.branch.display_name(), "HEAD destacado em abcdef0");

        let raw = z(&["# branch.oid (initial)", "# branch.head main"]);
        let status = parse_status_v2(&raw);
        assert_eq!(status.branch.oid, None);
        assert_eq!(status.branch.head.as_deref(), Some("main"));
    }

    #[test]
    fn parses_entries_with_spaces_renames_and_conflicts() {
        let raw = z(&[
            "# branch.head main",
            "1 .M N... 100644 100644 100644 aaa bbb src/main.rs",
            "1 A. N... 000000 100644 100644 000 ccc docs/new file.md",
            "1 MM N... 100644 100644 100644 aaa bbb both.rs",
            "2 R. N... 100644 100644 100644 aaa bbb R100 src/new name.rs",
            "src/old name.rs",
            "u UU N... 100644 100644 100644 100644 a b c conflict.txt",
            "? notes/todo list.txt",
        ]);
        let status = parse_status_v2(&raw);
        assert_eq!(status.entries.len(), 6);

        let main = status.find("src/main.rs").unwrap();
        assert_eq!(main.index, None);
        assert_eq!(main.worktree, Some(ChangeKind::Modified));
        assert!(main.is_unstaged() && !main.is_staged());

        let added = status.find("docs/new file.md").unwrap();
        assert_eq!(added.index, Some(ChangeKind::Added));
        assert!(added.is_staged() && !added.is_unstaged());

        let both = status.find("both.rs").unwrap();
        assert!(both.is_staged() && both.is_unstaged());

        let renamed = status.find("src/new name.rs").unwrap();
        assert_eq!(renamed.index, Some(ChangeKind::Renamed));
        assert_eq!(renamed.orig_path.as_deref(), Some("src/old name.rs"));

        let conflict = status.find("conflict.txt").unwrap();
        assert!(conflict.is_conflicted());
        assert!(!conflict.is_staged() && !conflict.is_unstaged());

        let untracked = status.find("notes/todo list.txt").unwrap();
        assert!(untracked.is_untracked() && !untracked.is_unstaged());

        assert_eq!(status.staged().count(), 3);
        assert_eq!(status.unstaged().count(), 2);
        assert_eq!(status.untracked().count(), 1);
        assert_eq!(status.conflicted().count(), 1);
    }

    #[test]
    fn caps_status_entries() {
        let records: Vec<String> = (0..MAX_STATUS_ENTRIES + 3)
            .map(|i| format!("? f{i}"))
            .collect();
        let refs: Vec<&str> = records.iter().map(String::as_str).collect();
        let status = parse_status_v2(&z(&refs));
        assert_eq!(status.entries.len(), MAX_STATUS_ENTRIES);
        assert!(status.truncated);
    }

    #[test]
    fn parses_unified_diff_with_line_numbers() {
        let raw = "diff --git a/a.rs b/a.rs\n\
                   index 1111..2222 100644\n\
                   --- a/a.rs\n\
                   +++ b/a.rs\n\
                   @@ -10,3 +10,4 @@ fn main() {\n \
                   keep\n\
                   -old\n\
                   +new\n\
                   +extra\n \
                   tail\n\
                   \\ No newline at end of file\n";
        let diff = parse_unified_diff(raw, MAX_DIFF_LINES);
        assert!(!diff.binary && !diff.truncated);
        assert_eq!(diff.added(), 2);
        assert_eq!(diff.removed(), 1);
        let body: Vec<_> = diff
            .lines
            .iter()
            .filter(|l| !matches!(l.kind, DiffLineKind::Meta))
            .collect();
        assert_eq!(body[0].kind, DiffLineKind::Hunk);
        assert_eq!(
            (body[1].kind, body[1].old_no, body[1].new_no),
            (DiffLineKind::Context, Some(10), Some(10))
        );
        assert_eq!(body[1].text, "keep");
        assert_eq!(
            (body[2].kind, body[2].old_no, body[2].new_no),
            (DiffLineKind::Removed, Some(11), None)
        );
        assert_eq!(
            (body[3].kind, body[3].new_no),
            (DiffLineKind::Added, Some(11))
        );
        assert_eq!(
            (body[4].kind, body[4].new_no),
            (DiffLineKind::Added, Some(12))
        );
        assert_eq!((body[5].old_no, body[5].new_no), (Some(12), Some(13)));
        assert_eq!(body[6].kind, DiffLineKind::NoNewline);
    }

    #[test]
    fn hunk_header_without_counts() {
        assert_eq!(parse_hunk_header("@@ -1 +1 @@"), Some((0, 0)));
        assert_eq!(parse_hunk_header("@@ -0,0 +1,5 @@"), Some((0, 0)));
        assert_eq!(parse_hunk_header("@@ broken"), None);
    }

    #[test]
    fn detects_binary_and_truncates() {
        let diff = parse_unified_diff(
            "diff --git a/x.png b/x.png\nBinary files a/x.png and b/x.png differ\n",
            MAX_DIFF_LINES,
        );
        assert!(diff.binary);
        assert!(!diff.is_empty());

        let mut raw = String::from("@@ -1,100 +1,100 @@\n");
        for i in 0..100 {
            raw.push_str(&format!("+line {i}\n"));
        }
        let diff = parse_unified_diff(&raw, 10);
        assert!(diff.truncated);
        assert_eq!(diff.lines.len(), 10);
    }

    #[test]
    fn combined_conflict_diff() {
        let raw =
            "diff --cc c.txt\n@@@ -1,1 -1,1 +1,5 @@@\n++<<<<<<< HEAD\n +ours\n  same\n- theirs\n";
        let diff = parse_unified_diff(raw, MAX_DIFF_LINES);
        let kinds: Vec<_> = diff.lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DiffLineKind::Meta,
                DiffLineKind::Hunk,
                DiffLineKind::Added,
                DiffLineKind::Added,
                DiffLineKind::Context,
                DiffLineKind::Removed,
            ]
        );
        assert_eq!(diff.lines[2].text, "<<<<<<< HEAD");
    }

    #[test]
    fn untracked_text_and_binary() {
        let diff = untracked_diff("a.txt", b"one\ntwo\n", false, MAX_DIFF_LINES);
        assert_eq!(diff.added(), 2);
        assert_eq!(diff.lines.last().unwrap().new_no, Some(2));
        assert!(!diff.truncated);

        let diff = untracked_diff("b.bin", &[1, 0, 2], false, MAX_DIFF_LINES);
        assert!(diff.binary);
        assert_eq!(diff.added(), 0);
    }

    #[test]
    fn empty_diff_is_empty() {
        assert!(parse_unified_diff("", MAX_DIFF_LINES).is_empty());
    }

    /// Repositorio temporario real; o teste e ignorado em silencio sem `git` no PATH.
    struct TempRepo(PathBuf);

    impl TempRepo {
        fn new() -> Option<Self> {
            let dir = std::env::temp_dir().join(format!("orbit-git-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).ok()?;
            let repo = Self(dir);
            repo.git(&["init", "-q", "-b", "main"])?;
            repo.git(&["config", "user.email", "orbit@example.invalid"])?;
            repo.git(&["config", "user.name", "Orbit Test"])?;
            repo.git(&["config", "commit.gpgsign", "false"])?;
            Some(repo)
        }

        fn git(&self, args: &[&str]) -> Option<()> {
            let out = git_command(&self.0).args(args).output().ok()?;
            out.status.success().then_some(())
        }

        fn write(&self, rel: &str, body: &str) {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, body).unwrap();
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_real_repository() {
        let Some(repo) = TempRepo::new() else {
            return;
        };
        repo.write("tracked.txt", "a\nb\n");
        repo.git(&["add", "."]).unwrap();
        repo.git(&["commit", "-q", "-m", "init"]).unwrap();

        repo.write("tracked.txt", "a\nB\n");
        repo.write("staged.txt", "s\n");
        repo.git(&["add", "staged.txt"]).unwrap();
        repo.write("dir/new file.txt", "x\ny\nz\n");

        let nested = repo.0.join("dir");
        let root = discover_root(&nested).unwrap();
        assert_eq!(
            dunce::canonicalize(&root).unwrap(),
            dunce::canonicalize(&repo.0).unwrap()
        );

        let status = read_status(&root).unwrap();
        assert_eq!(status.branch.head.as_deref(), Some("main"));
        assert!(status.branch.oid.is_some());
        assert_eq!(status.unstaged().count(), 1);
        assert_eq!(status.staged().count(), 1);
        assert_eq!(status.untracked().count(), 1);

        let diff = read_diff(&root, "tracked.txt", None, DiffSide::Unstaged).unwrap();
        assert_eq!((diff.added(), diff.removed()), (1, 1));

        let diff = read_diff(&root, "staged.txt", None, DiffSide::Staged).unwrap();
        assert_eq!((diff.added(), diff.removed()), (1, 0));

        let diff = read_diff(&root, "dir/new file.txt", None, DiffSide::Untracked).unwrap();
        assert_eq!(diff.added(), 3);
    }

    fn refs(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn name_status_parses_kinds_renames_and_odd_paths() {
        let raw = b"M\0src/a.rs\0A\0dir/new file.txt\0D\0gone.rs\0R087\0old.rs\0new.rs\0C100\0x.rs\0y.rs\0T\0link\0";
        let parsed = parse_name_status(raw, 100);
        assert!(!parsed.truncated);
        let got: Vec<(&str, Option<&str>, ChangeKind)> = parsed
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.orig_path.as_deref(), f.kind))
            .collect();
        assert_eq!(
            got,
            vec![
                ("src/a.rs", None, ChangeKind::Modified),
                ("dir/new file.txt", None, ChangeKind::Added),
                ("gone.rs", None, ChangeKind::Deleted),
                ("new.rs", Some("old.rs"), ChangeKind::Renamed),
                ("y.rs", Some("x.rs"), ChangeKind::Copied),
                ("link", None, ChangeKind::TypeChanged),
            ]
        );
    }

    #[test]
    fn name_status_handles_empty_truncation_and_cut_records() {
        assert_eq!(parse_name_status(b"", 10), ScopeFiles::default());
        let parsed = parse_name_status(b"M\0a\0M\0b\0M\0c\0", 2);
        assert_eq!(parsed.files.len(), 2);
        assert!(parsed.truncated);
        // Registro cortado no fim e codigo desconhecido.
        let parsed = parse_name_status(b"X\0odd\0R100\0only-origin\0", 10);
        assert_eq!(parsed.files.len(), 1);
        assert_eq!(parsed.files[0].kind, ChangeKind::Modified);
        assert!(!parsed.truncated);
    }

    #[test]
    fn diff_args_per_side() {
        let args = |side: DiffSide| diff_args(&side).unwrap()[4..].join(" ");
        assert_eq!(args(DiffSide::Unstaged), "");
        assert_eq!(args(DiffSide::Staged), "--cached");
        assert_eq!(args(DiffSide::Uncommitted), "HEAD");
        assert_eq!(
            args(DiffSide::AgainstBase("origin/main".into())),
            "origin/main...HEAD"
        );
        assert!(diff_args(&DiffSide::AgainstBase("--output=x".into())).is_err());
        assert!(diff_args(&DiffSide::AgainstBase("main..dev".into())).is_err());
        assert!(diff_args(&DiffSide::AgainstBase(String::new())).is_err());
    }

    #[test]
    fn base_candidates_prefer_the_remote_default_branch() {
        let all = refs(&["feature", "main", "origin/main", "origin/trunk", "trunk"]);
        assert_eq!(
            base_candidates(&all, Some("origin/trunk"), Some("feature")),
            refs(&["trunk", "origin/trunk", "main", "origin/main"])
        );
        // Sem origin/HEAD, main vem antes de master.
        let all = refs(&["master", "main", "origin/master", "dev"]);
        assert_eq!(
            base_candidates(&all, None, Some("dev")),
            refs(&["main", "master", "origin/master"])
        );
    }

    #[test]
    fn base_candidates_skip_the_current_branch_and_missing_refs() {
        let all = refs(&["main", "origin/main"]);
        assert_eq!(
            base_candidates(&all, Some("origin/main"), Some("main")),
            refs(&["origin/main"])
        );
        assert!(base_candidates(&refs(&["feature"]), None, Some("feature")).is_empty());
        // Outro remoto padrao tambem e consultado.
        let all = refs(&["upstream/main", "origin/main"]);
        assert_eq!(
            base_candidates(&all, Some("upstream/main"), None),
            refs(&["upstream/main", "origin/main"])
        );
        // Nunca mais que quatro.
        let all = refs(&[
            "main",
            "origin/main",
            "master",
            "origin/master",
            "develop",
            "origin/develop",
        ]);
        assert_eq!(base_candidates(&all, None, None).len(), 4);
    }

    #[test]
    fn scopes_against_head_and_base_in_real_repository() {
        let Some(repo) = TempRepo::new() else {
            return;
        };
        let root = repo.0.clone();
        repo.write("base.txt", "a\n");
        repo.git(&["add", "."]).unwrap();
        repo.git(&["commit", "-q", "-m", "init"]).unwrap();
        repo.git(&["checkout", "-q", "-b", "feature"]).unwrap();
        repo.write("feat.txt", "f\n");
        repo.write("base.txt", "a\nb\n");
        repo.git(&["add", "."]).unwrap();
        repo.git(&["commit", "-q", "-m", "feat"]).unwrap();
        // Alteracao preparada e outra nao: as duas entram em "Nao commitadas".
        repo.write("feat.txt", "f\ng\n");
        repo.write("staged.txt", "s\n");
        repo.git(&["add", "staged.txt"]).unwrap();

        let uncommitted = list_scope_files(&root, &DiffSide::Uncommitted).unwrap();
        let mut paths: Vec<&str> = uncommitted.files.iter().map(|f| f.path.as_str()).collect();
        paths.sort();
        assert_eq!(paths, vec!["feat.txt", "staged.txt"]);

        let base = DiffSide::AgainstBase("main".into());
        let against = list_scope_files(&root, &base).unwrap();
        let mut paths: Vec<&str> = against.files.iter().map(|f| f.path.as_str()).collect();
        paths.sort();
        assert_eq!(paths, vec!["base.txt", "feat.txt"]);
        let diff = read_diff(&root, "base.txt", None, base).unwrap();
        assert_eq!((diff.added(), diff.removed()), (1, 0));

        let diff = read_diff(&root, "feat.txt", None, DiffSide::Uncommitted).unwrap();
        assert_eq!(diff.added(), 1);

        assert_eq!(
            read_base_candidates(&root, Some("feature")).unwrap(),
            refs(&["main"])
        );
        assert!(list_scope_files(&root, &DiffSide::Staged)
            .unwrap()
            .files
            .is_empty());
    }

    #[test]
    fn classifies_tests_and_generated_paths() {
        use PathClass::*;
        let cases = [
            ("src/main.rs", Code),
            ("pkg/server_test.go", Test),
            ("web/app.test.ts", Test),
            ("web/App.Spec.tsx", Test),
            ("tests/cli.rs", Test),
            ("crates/core/tests/fixtures/data.json", Test),
            ("win\\tests\\a.rs", Test),
            ("Cargo.lock", Generated),
            ("apps/web/package-lock.json", Generated),
            ("pnpm-lock.yaml", Generated),
            ("yarn.lock", Generated),
            ("src/snapshots/view__render.snap", Generated),
            ("tests/snapshots/x.snap", Generated),
            // Parecidos que continuam sendo codigo.
            ("src/test_utils.rs", Code),
            ("src/latest.rs", Code),
            ("src/contest.spec", Code),
            ("_test", Code),
            ("docs/testing/guide.md", Code),
            ("cargo.lock.md", Code),
            ("", Code),
        ];
        for (path, want) in cases {
            assert_eq!(classify_path(path), want, "{path}");
        }
    }

    #[test]
    fn normalizes_commit_messages() {
        assert_eq!(normalize_commit_message("   \n \n"), None);
        assert_eq!(
            normalize_commit_message("\n feat: x  \n\n  body  \n\n"),
            Some("feat: x\n\n  body".to_string())
        );
    }

    #[test]
    fn staged_secrets_reads_only_staged_added_lines() {
        let Some(repo) = TempRepo::new() else {
            return;
        };
        let token = format!("ghp_{}", "a1B2c3D4e5".repeat(4));
        repo.write("old.txt", &format!("antigo {token}\nfica\n"));
        repo.git(&["add", "."]).unwrap();
        repo.git(&["commit", "-q", "-m", "init"]).unwrap();
        assert!(staged_secrets(&repo.0).unwrap().is_empty());

        // Tirar o segredo e renomear sem mudar nao conta; so o que entra no commit.
        repo.write("old.txt", "fica\n");
        repo.write("cfg/app.toml", &format!("nome = 1\ntoken = \"{token}\"\n"));
        repo.write("solto.txt", &format!("{token}\n"));
        repo.git(&["add", "old.txt", "cfg/app.toml"]).unwrap();
        let found = staged_secrets(&repo.0).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].path.as_str(), found[0].line), ("cfg/app.toml", 2));
        assert!(!found[0].preview.contains(&token));
    }

    #[test]
    fn stage_unstage_and_commit_in_real_repository() {
        let Some(repo) = TempRepo::new() else {
            return;
        };
        let root = repo.0.clone();

        // Sem HEAD: preparar e tirar do indice funcionam sem `reset`.
        repo.write("a.txt", "a\n");
        repo.write("weird [x] v1.txt", "w\n");
        let paths = vec!["a.txt".to_string(), "weird [x] v1.txt".to_string()];
        stage(&root, &paths).unwrap();
        assert_eq!(read_status(&root).unwrap().staged().count(), 2);
        unstage(&root, &paths[..1], false).unwrap();
        let status = read_status(&root).unwrap();
        assert_eq!(status.staged().count(), 1);
        assert_eq!(status.untracked().count(), 1);

        stage(&root, &paths).unwrap();
        assert!(matches!(commit(&root, "  \n"), Err(GitError::Failed(_))));
        let oid = commit(&root, "first\n\nbody\n").unwrap();
        assert!(!oid.is_empty());
        let status = read_status(&root).unwrap();
        assert!(status.is_clean());
        assert!(status.branch.oid.unwrap().starts_with(&oid));

        // Com HEAD: remocao + modificacao, preparar tudo e voltar.
        repo.write("a.txt", "changed\n");
        std::fs::remove_file(root.join("weird [x] v1.txt")).unwrap();
        stage_tracked(&root).unwrap();
        let status = read_status(&root).unwrap();
        assert_eq!(status.staged().count(), 2);
        assert_eq!(
            status.find("weird [x] v1.txt").unwrap().index,
            Some(ChangeKind::Deleted)
        );
        unstage_all(&root, true).unwrap();
        let status = read_status(&root).unwrap();
        assert_eq!(status.staged().count(), 0);
        assert_eq!(status.unstaged().count(), 2);

        // Nada preparado: o motivo do git chega na mensagem de erro.
        match commit(&root, "nothing") {
            Err(GitError::Failed(msg)) => assert!(!msg.is_empty()),
            other => panic!("esperava erro, veio {other:?}"),
        }
    }

    #[test]
    fn outside_repository_is_reported() {
        let dir = std::env::temp_dir().join(format!("orbit-git-norepo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let result = discover_root(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        match result {
            Err(GitError::NotARepository) | Err(GitError::NotInstalled) => {}
            // Um repositorio acima da pasta temporaria (raro) tambem e aceitavel.
            Ok(_) => {}
            Err(other) => panic!("erro inesperado: {other}"),
        }
    }

    #[test]
    fn parses_branches() {
        let here = Path::new("/repo");
        let raw = "main\u{1f}abc1234\u{1f}origin/main\u{1f}*\u{1f}/repo\u{1f}fix: titulo\nfeat/x\u{1f}def5678\u{1f}\u{1f} \u{1f}/repo-feat-x\u{1f}feat: outra\u{1f}coisa\nsolta\u{1f}0001111\u{1f}\u{1f} \u{1f}\u{1f}\n";
        let branches = parse_branches(raw, here);
        assert_eq!(branches.len(), 3);
        assert_eq!(branches[0].name, "main");
        assert!(branches[0].is_head);
        assert_eq!(branches[0].upstream.as_deref(), Some("origin/main"));
        assert_eq!(branches[0].worktree, None);
        assert_eq!(branches[0].subject, "fix: titulo");
        assert_eq!(branches[1].name, "feat/x");
        assert!(!branches[1].is_head);
        assert_eq!(branches[1].upstream, None);
        assert_eq!(branches[1].worktree, Some(PathBuf::from("/repo-feat-x")));
        assert_eq!(branches[1].subject, "feat: outra coisa");
        assert_eq!(branches[2].worktree, None);
        assert_eq!(branches[2].subject, "");
    }

    #[test]
    fn parses_worktrees() {
        let raw = "worktree /repo\nHEAD 1234567890abcdef\nbranch refs/heads/main\n\nworktree /repo-x\nHEAD fedcba0987654321\ndetached\nlocked motivo\n\nworktree /gone\nHEAD 1111111111111111\nbranch refs/heads/old\nprunable gitdir file points to non-existent location\n";
        let wts = parse_worktrees(raw);
        assert_eq!(wts.len(), 3);
        assert_eq!(wts[0].path, PathBuf::from("/repo"));
        assert_eq!(wts[0].branch.as_deref(), Some("main"));
        assert_eq!(wts[0].head, "1234567");
        assert_eq!(wts[1].branch, None);
        assert!(wts[1].locked);
        assert!(wts[2].prunable);
        assert_eq!(wts[2].branch.as_deref(), Some("old"));
    }

    #[test]
    fn suggests_worktree_path_next_to_repo() {
        let root = Path::new("/home/ana/orbit");
        assert_eq!(
            suggested_worktree_path(root, "feat/painel git"),
            PathBuf::from("/home/ana/orbit-feat-painel-git")
        );
        assert_eq!(
            suggested_worktree_path(root, "///"),
            PathBuf::from("/home/ana/orbit-worktree")
        );
    }

    #[test]
    fn branches_and_worktrees_in_real_repository() {
        let Some(repo) = TempRepo::new() else {
            return;
        };
        repo.write("a.txt", "a\n");
        repo.git(&["add", "."]).unwrap();
        repo.git(&["commit", "-q", "-m", "primeiro"]).unwrap();
        let root = discover_root(&repo.0).unwrap();

        assert!(check_branch_name(&root, "  ").is_err());
        assert!(check_branch_name(&root, "-x").is_err());
        assert!(check_branch_name(&root, "a..b").is_err());

        assert_eq!(create_branch(&root, "feat/um").unwrap(), "feat/um");
        let branches = list_branches(&root).unwrap();
        assert!(branches.iter().any(|b| b.name == "feat/um" && b.is_head));
        assert!(branches.iter().any(|b| b.name == "main" && !b.is_head));
        assert!(create_branch(&root, "main").is_err());

        switch_branch(&root, "main").unwrap();
        assert_eq!(
            read_status(&root).unwrap().branch.head.as_deref(),
            Some("main")
        );
        assert!(switch_branch(&root, "nao-existe").is_err());

        let wt_path = std::env::temp_dir().join(format!("orbit-wt-{}", uuid::Uuid::new_v4()));
        add_worktree(&root, &wt_path, "feat/dois").unwrap();
        assert!(add_worktree(&root, &wt_path, "feat/tres").is_err());
        let wts = list_worktrees(&root).unwrap();
        assert_eq!(wts.len(), 2);
        assert!(same_path(&wts[0].path, &root));
        assert_eq!(wts[1].branch.as_deref(), Some("feat/dois"));
        let branches = list_branches(&root).unwrap();
        let dois = branches.iter().find(|b| b.name == "feat/dois").unwrap();
        assert!(dois
            .worktree
            .as_ref()
            .is_some_and(|p| same_path(p, &wt_path)));
        assert!(switch_branch(&root, "feat/dois").is_err());

        std::fs::write(wt_path.join("sujo.txt"), "x").unwrap();
        assert!(remove_worktree(&root, &wt_path).is_err());
        std::fs::remove_file(wt_path.join("sujo.txt")).unwrap();
        remove_worktree(&root, &wt_path).unwrap();
        assert!(!wt_path.exists());
        assert_eq!(list_worktrees(&root).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&wt_path);
    }

    #[test]
    fn commit_keeps_lines_that_start_with_hash() {
        let Some(repo) = TempRepo::new() else {
            return;
        };
        let root = discover_root(&repo.0).unwrap();
        let message = "#45 corrige o login\n\n# Detalhes\n- item";
        repo.write("a.txt", "a\n");
        stage(&root, &["a.txt".into()]).unwrap();
        commit(&root, message).unwrap();
        assert_eq!(
            crate::git_history::last_commit_message(&root).unwrap(),
            message
        );
        // Pela area de Git, e corrigindo o ultimo commit.
        crate::git_history::commit_with(&root, message, true).unwrap();
        assert_eq!(
            crate::git_history::last_commit_message(&root).unwrap(),
            message
        );
    }

    #[test]
    fn discard_in_real_repository() {
        let Some(repo) = TempRepo::new() else {
            return;
        };
        repo.write("a.txt", "a\n");
        repo.write("b.txt", "b\n");
        repo.git(&["add", "."]).unwrap();
        repo.git(&["commit", "-q", "-m", "primeiro"]).unwrap();
        let root = discover_root(&repo.0).unwrap();

        // a.txt: parte preparada, parte nao; descartar so volta a parte nao preparada.
        repo.write("a.txt", "a\nprep\n");
        stage(&root, &["a.txt".into()]).unwrap();
        repo.write("a.txt", "a\nprep\nsolto\n");
        // b.txt apagado; novo [x].txt e ignorado.log nao rastreados.
        std::fs::remove_file(repo.0.join("b.txt")).unwrap();
        repo.write(".gitignore", "*.log\n");
        repo.write("novo [x].txt", "n\n");
        repo.write("ignorado.log", "i\n");

        discard_tracked(&root, &["a.txt".into(), "b.txt".into()]).unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.0.join("a.txt")).unwrap(),
            "a\nprep\n"
        );
        assert!(repo.0.join("b.txt").exists());

        discard_untracked(&root, &["novo [x].txt".into()]).unwrap();
        assert!(!repo.0.join("novo [x].txt").exists());
        assert!(repo.0.join("ignorado.log").exists());
        assert!(repo.0.join(".gitignore").exists());

        let status = read_status(&root).unwrap();
        assert!(status
            .find("a.txt")
            .is_some_and(|e| e.is_staged() && !e.is_unstaged()));
        assert!(status.find("b.txt").is_none());
    }

    #[test]
    fn parses_blame_porcelain_records() {
        let committed = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
        let zero = "0".repeat(40);
        let raw = format!(
            "{committed} 1 1 2\nauthor Caio\nauthor-mail <c@x>\nauthor-time 1700000000\nauthor-tz -0300\nsummary feat: título\nfilename a.rs\n\tfn main() {{\n\
             {committed} 2 2\nauthor Caio\nauthor-time 1700000000\nsummary feat: título\nfilename a.rs\n\t}}\n\
             {zero} 3 3 1\nauthor Not Committed Yet\nauthor-time 1700000500\nsummary Version of a.rs from a.rs\nfilename a.rs\n\t\n"
        );
        let lines = parse_blame_porcelain(raw.as_bytes());
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].author, "Caio");
        assert_eq!(lines[0].author_time, 1_700_000_000);
        assert_eq!(lines[0].summary, "feat: título");
        assert_eq!(lines[0].short_hash(), "a1b2c3d");
        assert!(!lines[1].is_uncommitted());
        assert!(lines[2].is_uncommitted());
    }

    #[test]
    fn blame_parser_ignores_noise_and_cut_records() {
        // Sem cabecalho valido, campos soltos nao viram linhas.
        assert!(parse_blame_porcelain(b"author X\n\tsolto\n").is_empty());
        assert!(parse_blame_porcelain(b"").is_empty());
        // Registro cortado antes do conteudo e descartado.
        let hash = "f".repeat(40);
        let raw = format!("{hash} 1 1 1\nauthor A\nsummary s\n");
        assert!(parse_blame_porcelain(raw.as_bytes()).is_empty());
        // Hash curto demais nao e cabecalho; conteudo com tab no meio nao confunde.
        let raw = format!("abc 1 1\n{hash} 1 1 1\nauthor A\n\tx\ty\n");
        let lines = parse_blame_porcelain(raw.as_bytes());
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].author, "A");
        assert_eq!(lines[0].author_time, 0);
        // UTF-8 invalido nao derruba o parser.
        let mut bytes = format!("{hash} 1 1 1\nauthor ").into_bytes();
        bytes.extend_from_slice(&[0xff, b'\n', b'\t', b'x', b'\n']);
        assert_eq!(parse_blame_porcelain(&bytes).len(), 1);
    }

    #[test]
    fn blame_in_real_repository() {
        let Some(repo) = TempRepo::new() else {
            return;
        };
        repo.write("src/a.txt", "um\ndois\n");
        repo.git(&["add", "."]).unwrap();
        repo.git(&["commit", "-q", "-m", "primeiro commit"])
            .unwrap();
        repo.write("src/a.txt", "um\nmudou\ntres\n");
        let lines = blame_file(&repo.0.join("src/a.txt")).unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].author, "Orbit Test");
        assert_eq!(lines[0].summary, "primeiro commit");
        assert!(!lines[0].is_uncommitted());
        assert!(lines[1].is_uncommitted());
        assert!(lines[2].is_uncommitted());
        // Arquivo nao rastreado e fora de repositorio falham sem panico.
        repo.write("novo.txt", "x\n");
        assert!(blame_file(&repo.0.join("novo.txt")).is_err());
        let outside = std::env::temp_dir().join(format!("orbit-blame-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("f.txt"), "x\n").unwrap();
        assert!(blame_file(&outside.join("f.txt")).is_err());
        let _ = std::fs::remove_dir_all(&outside);
    }
}
