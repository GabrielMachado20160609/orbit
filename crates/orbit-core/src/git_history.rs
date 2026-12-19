//! Historico do repositorio para a area de Git: log com grafo de branches, refs (branches
//! locais e remotas, tags), stashes, detalhe de commit, operacoes de remoto e preparo por
//! trecho ou por linha.
//!
//! Tudo roda o `git` do sistema com os mesmos cuidados de [`crate::git`]: sem prompt de
//! terminal, sem cor, caminhos literais. As funcoes bloqueiam; a UI chama cada uma numa
//! thread propria.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::Stdio;

use crate::git::{
    commit_failure, failure, git_command, git_command_with_magic, normalize_commit_message,
    parse_name_status, parse_unified_diff, run, run_checked, FileDiff, GitError, ScopeFiles,
    MAX_DIFF_LINES, MAX_STATUS_ENTRIES,
};
use crate::i18n::{tr, trf};

const FIELD: char = '\u{1f}';
const RECORD: char = '\u{1e}';

/// Commits lidos por pagina do historico.
pub const LOG_PAGE: usize = 400;

/// Um commit da lista do historico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    pub oid: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    /// Segundos desde a epoca (data do autor).
    pub time: i64,
    pub subject: String,
}

impl CommitInfo {
    pub fn short(&self) -> &str {
        short_oid(&self.oid)
    }

    pub fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }
}

/// Os 7 primeiros caracteres de um hash.
pub fn short_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

pub(crate) const LOG_FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1e";

/// Le a saida de `git log` no formato [`LOG_FORMAT`].
pub fn parse_log(raw: &str) -> Vec<CommitInfo> {
    raw.split(RECORD)
        .filter_map(|record| {
            let record = record.trim_start_matches(['\n', '\r']);
            if record.is_empty() {
                return None;
            }
            let mut f = record.split(FIELD);
            let oid = f.next()?.trim().to_string();
            if oid.is_empty() {
                return None;
            }
            let parents = f
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let author = f.next().unwrap_or_default().to_string();
            let email = f.next().unwrap_or_default().to_string();
            let time = f.next().unwrap_or_default().trim().parse().unwrap_or(0);
            let subject = f.next().unwrap_or_default().trim_end().to_string();
            Some(CommitInfo {
                oid,
                parents,
                author,
                email,
                time,
                subject,
            })
        })
        .collect()
}

/// Uma pagina do historico de todas as branches, tags e do HEAD, do mais novo ao mais velho.
pub fn read_log(root: &Path, skip: usize, max: usize) -> Result<Vec<CommitInfo>, GitError> {
    let skip = format!("--skip={skip}");
    let max = format!("--max-count={max}");
    let output = run(
        root,
        &[
            "log",
            "--date-order",
            "--branches",
            "--remotes",
            "--tags",
            "HEAD",
            "--no-color",
            LOG_FORMAT,
            &skip,
            &max,
            "--",
        ],
    )?;
    if !output.status.success() {
        let err = failure(&output);
        // Repositorio sem commits: historico vazio, nao erro.
        if let GitError::Failed(msg) = &err {
            if msg.contains("does not have any commits")
                || msg.contains("bad default revision")
                || msg.contains("unknown revision")
            {
                return Ok(Vec::new());
            }
        }
        return Err(err);
    }
    Ok(parse_log(&String::from_utf8_lossy(&output.stdout)))
}

// ---------------------------------------------------------------------------------------
// Grafo
// ---------------------------------------------------------------------------------------

/// Metade da linha do grafo onde um traco aparece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Half {
    /// Do topo da linha ate o centro.
    Top,
    /// Do centro ate a base.
    Bottom,
}

/// Um traco do grafo dentro de uma linha: da coluna `from` a coluna `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphEdge {
    pub half: Half,
    pub from: usize,
    pub to: usize,
    /// Indice de cor da faixa (o desenho escolhe a cor da paleta pelo resto).
    pub color: usize,
}

/// O que desenhar ao lado de um commit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GraphRow {
    /// Coluna do no do commit.
    pub lane: usize,
    pub color: usize,
    /// Colunas ocupadas nesta linha (largura do desenho).
    pub width: usize,
    pub edges: Vec<GraphEdge>,
}

/// Distribui os commits em faixas, como os clientes de git desenham o grafo. Os commits
/// precisam vir com filhos antes dos pais (`--date-order` ou `--topo-order`).
pub fn build_graph(commits: &[CommitInfo]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<(String, usize)>> = Vec::new();
    let mut next_color = 0usize;
    let mut rows = Vec::with_capacity(commits.len());

    let free_slot = |lanes: &mut Vec<Option<(String, usize)>>, skip: Option<usize>| -> usize {
        if let Some(i) = lanes
            .iter()
            .enumerate()
            .position(|(i, l)| l.is_none() && Some(i) != skip)
        {
            i
        } else {
            lanes.push(None);
            lanes.len() - 1
        }
    };

    for commit in commits {
        let targets: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.as_ref().is_some_and(|(oid, _)| *oid == commit.oid))
            .map(|(i, _)| i)
            .collect();
        let (node, color) = match targets.first() {
            Some(&i) => (i, lanes[i].as_ref().map(|(_, c)| *c).unwrap_or(0)),
            None => {
                let i = free_slot(&mut lanes, None);
                let c = next_color;
                next_color += 1;
                (i, c)
            }
        };

        let mut edges = Vec::new();
        let before_width = lanes.len();
        // Metade de cima: faixas que chegam neste commit convergem no no; as outras passam.
        let mut passing = Vec::new();
        for (i, lane) in lanes.iter().enumerate() {
            if let Some((oid, c)) = lane {
                if *oid == commit.oid {
                    edges.push(GraphEdge {
                        half: Half::Top,
                        from: i,
                        to: node,
                        color: *c,
                    });
                } else {
                    edges.push(GraphEdge {
                        half: Half::Top,
                        from: i,
                        to: i,
                        color: *c,
                    });
                    passing.push(i);
                }
            }
        }
        for &t in targets.iter().skip(1) {
            lanes[t] = None;
        }

        // Metade de baixo: o primeiro pai segue na faixa do no; os outros pais (merge) vao
        // para a faixa onde ja estao ou abrem uma nova.
        match commit.parents.first() {
            Some(first) => {
                lanes[node] = Some((first.clone(), color));
                edges.push(GraphEdge {
                    half: Half::Bottom,
                    from: node,
                    to: node,
                    color,
                });
            }
            None => lanes[node] = None,
        }
        for parent in commit.parents.iter().skip(1) {
            let existing = lanes
                .iter()
                .position(|l| l.as_ref().is_some_and(|(oid, _)| oid == parent));
            let (j, c) = match existing {
                Some(j) if j != node => (j, lanes[j].as_ref().map(|(_, c)| *c).unwrap_or(0)),
                Some(j) => (j, color),
                None => {
                    let j = free_slot(&mut lanes, Some(node));
                    let c = next_color;
                    next_color += 1;
                    lanes[j] = Some((parent.clone(), c));
                    (j, c)
                }
            };
            if j != node {
                edges.push(GraphEdge {
                    half: Half::Bottom,
                    from: node,
                    to: j,
                    color: c,
                });
            }
        }
        for i in passing {
            if let Some((_, c)) = &lanes[i] {
                edges.push(GraphEdge {
                    half: Half::Bottom,
                    from: i,
                    to: i,
                    color: *c,
                });
            }
        }

        let after_width = lanes.len();
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        rows.push(GraphRow {
            lane: node,
            color,
            width: before_width.max(after_width).max(node + 1),
            edges,
        });
    }
    rows
}

// ---------------------------------------------------------------------------------------
// Refs
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    Local,
    Remote,
    Tag,
}

/// Rotulo de ref mostrado ao lado de um commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefLabel {
    pub name: String,
    pub kind: RefKind,
    /// A branch local em que o HEAD esta.
    pub is_head: bool,
}

/// Branch local ou remota.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRef {
    /// Nome curto (`main`, `origin/main`).
    pub name: String,
    pub oid: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// O upstream configurado sumiu do remoto.
    pub gone: bool,
    pub is_head: bool,
}

impl BranchRef {
    /// Remoto de uma branch remota (`origin` em `origin/main`).
    pub fn remote(&self) -> Option<&str> {
        self.name.split_once('/').map(|(r, _)| r)
    }

    /// Nome sem o remoto (`main` em `origin/main`).
    pub fn short_name(&self) -> &str {
        self.name
            .split_once('/')
            .map(|(_, b)| b)
            .unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRef {
    pub name: String,
    /// Commit apontado (tags anotadas ja resolvidas).
    pub oid: String,
}

/// Todas as refs do repositorio.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoRefs {
    pub head_branch: Option<String>,
    pub head_oid: Option<String>,
    pub locals: Vec<BranchRef>,
    pub remotes: Vec<BranchRef>,
    pub tags: Vec<TagRef>,
    pub remote_names: Vec<String>,
}

impl RepoRefs {
    /// Rotulos por commit, com a branch do HEAD primeiro, depois locais, remotas e tags.
    pub fn labels_by_oid(&self) -> HashMap<String, Vec<RefLabel>> {
        let mut map: HashMap<String, Vec<RefLabel>> = HashMap::new();
        for b in &self.locals {
            map.entry(b.oid.clone()).or_default().push(RefLabel {
                name: b.name.clone(),
                kind: RefKind::Local,
                is_head: b.is_head,
            });
        }
        for b in &self.remotes {
            map.entry(b.oid.clone()).or_default().push(RefLabel {
                name: b.name.clone(),
                kind: RefKind::Remote,
                is_head: false,
            });
        }
        for t in &self.tags {
            map.entry(t.oid.clone()).or_default().push(RefLabel {
                name: t.name.clone(),
                kind: RefKind::Tag,
                is_head: false,
            });
        }
        for labels in map.values_mut() {
            labels.sort_by_key(|l| {
                (
                    !l.is_head,
                    match l.kind {
                        RefKind::Local => 0,
                        RefKind::Remote => 1,
                        RefKind::Tag => 2,
                    },
                )
            });
        }
        map
    }

    pub fn head_ref(&self) -> Option<&BranchRef> {
        self.locals.iter().find(|b| b.is_head)
    }

    /// Remoto para publicar uma branch sem upstream: `origin` se existir, senao o primeiro.
    pub fn default_remote(&self) -> Option<&str> {
        self.remote_names
            .iter()
            .find(|r| *r == "origin")
            .or_else(|| self.remote_names.first())
            .map(String::as_str)
    }
}

const REF_FORMAT: &str = "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(upstream:short)%1f%(upstream:track,nobracket)%1f%(HEAD)";

/// `ahead 2, behind 3` / `gone` de `%(upstream:track,nobracket)`.
fn parse_track(track: &str) -> (u32, u32, bool) {
    let mut ahead = 0;
    let mut behind = 0;
    let mut gone = false;
    for part in track.split(',').map(str::trim) {
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.trim().parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.trim().parse().unwrap_or(0);
        } else if part == "gone" {
            gone = true;
        }
    }
    (ahead, behind, gone)
}

/// Le a saida de `git for-each-ref` no formato [`REF_FORMAT`].
pub fn parse_refs(raw: &str) -> RepoRefs {
    let mut refs = RepoRefs::default();
    for line in raw.lines() {
        let f: Vec<&str> = line.split(FIELD).collect();
        if f.len() < 6 {
            continue;
        }
        let (full, oid, peeled, upstream, track, head) = (f[0], f[1], f[2], f[3], f[4], f[5]);
        let target = if peeled.is_empty() { oid } else { peeled }.to_string();
        if let Some(name) = full.strip_prefix("refs/heads/") {
            let (ahead, behind, gone) = parse_track(track);
            let is_head = head.trim() == "*";
            if is_head {
                refs.head_branch = Some(name.to_string());
                refs.head_oid = Some(target.clone());
            }
            refs.locals.push(BranchRef {
                name: name.to_string(),
                oid: target,
                upstream: (!upstream.is_empty()).then(|| upstream.to_string()),
                ahead,
                behind,
                gone,
                is_head,
            });
        } else if let Some(name) = full.strip_prefix("refs/remotes/") {
            if name.ends_with("/HEAD") {
                continue;
            }
            if let Some((remote, _)) = name.split_once('/') {
                if !refs.remote_names.iter().any(|r| r == remote) {
                    refs.remote_names.push(remote.to_string());
                }
            }
            refs.remotes.push(BranchRef {
                name: name.to_string(),
                oid: target,
                upstream: None,
                ahead: 0,
                behind: 0,
                gone: false,
                is_head: false,
            });
        } else if let Some(name) = full.strip_prefix("refs/tags/") {
            refs.tags.push(TagRef {
                name: name.to_string(),
                oid: target,
            });
        }
    }
    refs
}

/// Branches, remotas e tags do repositorio, mais o commit do HEAD.
pub fn read_refs(root: &Path) -> Result<RepoRefs, GitError> {
    let output = run_checked(
        root,
        &[
            "for-each-ref",
            REF_FORMAT,
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;
    let mut refs = parse_refs(&String::from_utf8_lossy(&output.stdout));
    // Remotos sem nenhuma branch buscada ainda.
    if let Ok(out) = run_checked(root, &["remote"]) {
        for name in String::from_utf8_lossy(&out.stdout).lines() {
            let name = name.trim();
            if !name.is_empty() && !refs.remote_names.iter().any(|r| r == name) {
                refs.remote_names.push(name.to_string());
            }
        }
    }
    if refs.head_oid.is_none() {
        if let Ok(out) = run_checked(root, &["rev-parse", "--verify", "--quiet", "HEAD"]) {
            let oid = String::from_utf8_lossy(&out.stdout).trim().to_string();
            refs.head_oid = (!oid.is_empty()).then_some(oid);
        }
    }
    Ok(refs)
}

// ---------------------------------------------------------------------------------------
// Stashes
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashEntry {
    /// `stash@{0}`.
    pub selector: String,
    pub oid: String,
    pub time: i64,
    /// Mensagem como o git a mostra (`On main: wip`).
    pub message: String,
}

impl StashEntry {
    /// Mensagem sem o prefixo `On <branch>: ` / `WIP on <branch>: `; num stash sem mensagem
    /// (`WIP on main: 1a2b3c4 titulo`) tira tambem o hash.
    pub fn title(&self) -> &str {
        let Some((prefix, rest)) = self.message.split_once(": ") else {
            return &self.message;
        };
        if prefix.starts_with("WIP on ") {
            if let Some((hash, title)) = rest.split_once(' ') {
                if hash.len() >= 7 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
                    return title;
                }
            }
        }
        rest
    }
}

pub fn parse_stashes(raw: &str) -> Vec<StashEntry> {
    raw.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(FIELD).collect();
            if f.len() < 4 || f[0].is_empty() {
                return None;
            }
            Some(StashEntry {
                selector: f[0].to_string(),
                oid: f[1].to_string(),
                time: f[2].trim().parse().unwrap_or(0),
                message: f[3].to_string(),
            })
        })
        .collect()
}

pub fn read_stashes(root: &Path) -> Result<Vec<StashEntry>, GitError> {
    let output = run_checked(root, &["stash", "list", "--format=%gd%x1f%H%x1f%at%x1f%gs"])?;
    Ok(parse_stashes(&String::from_utf8_lossy(&output.stdout)))
}

fn check_stash(selector: &str) -> Result<(), GitError> {
    let ok = selector
        .strip_prefix("stash@{")
        .and_then(|r| r.strip_suffix('}'))
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    if ok {
        Ok(())
    } else {
        Err(GitError::Failed(trf(
            "Stash inválido: {name}",
            &[("name", &selector)],
        )))
    }
}

/// Guarda as alteracoes (inclusive arquivos novos) num stash.
pub fn stash_save(root: &Path, message: &str) -> Result<(), GitError> {
    let message = message.trim();
    let mut args = vec!["stash", "push", "--include-untracked", "--quiet"];
    if !message.is_empty() {
        args.push("-m");
        args.push(message);
    }
    // Sem `--literal-pathspecs`: o stash apaga os arquivos novos com um pathspec `:/`.
    let output = git_command_with_magic(root)
        .args(&args)
        .output()
        .map_err(|e| GitError::Failed(e.to_string()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(failure(&output))
    }
}

pub fn stash_apply(root: &Path, selector: &str, pop: bool) -> Result<(), GitError> {
    check_stash(selector)?;
    let verb = if pop { "pop" } else { "apply" };
    run_may_conflict(root, &["stash", verb, selector])
}

/// Roda um comando que pode parar em conflito (merge, rebase, cherry-pick, pull, stash).
/// O git explica o motivo no stdout; um conflito vira uma mensagem que diz onde resolver.
fn run_may_conflict(root: &Path, args: &[&str]) -> Result<(), GitError> {
    let output = git_command(root)
        .args(args)
        .env("GIT_EDITOR", "true")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                GitError::NotInstalled
            } else {
                GitError::Failed(e.to_string())
            }
        })?;
    if output.status.success() {
        return Ok(());
    }
    let all = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if all.contains("CONFLICT") || all.contains("conflict") {
        return Err(GitError::Failed(
            tr("Há conflitos: resolva os arquivos em Alterações locais e continue").into(),
        ));
    }
    Err(commit_failure(&output))
}

pub fn stash_drop(root: &Path, selector: &str) -> Result<(), GitError> {
    check_stash(selector)?;
    run_checked(root, &["stash", "drop", "--quiet", selector]).map(|_| ())
}

// ---------------------------------------------------------------------------------------
// Detalhe de commit
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetail {
    pub oid: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    pub author_time: i64,
    pub committer: String,
    pub committer_email: String,
    pub committer_time: i64,
    pub subject: String,
    /// Corpo da mensagem sem o titulo.
    pub body: String,
}

pub fn parse_commit_detail(raw: &str) -> Option<CommitDetail> {
    let mut f = raw.splitn(9, FIELD);
    let oid = f.next()?.trim().to_string();
    if oid.is_empty() {
        return None;
    }
    let parents = f.next()?.split_whitespace().map(str::to_string).collect();
    let author = f.next()?.to_string();
    let author_email = f.next()?.to_string();
    let author_time = f.next()?.trim().parse().unwrap_or(0);
    let committer = f.next()?.to_string();
    let committer_email = f.next()?.to_string();
    let committer_time = f.next()?.trim().parse().unwrap_or(0);
    let message = f.next().unwrap_or_default().trim();
    let (subject, body) = match message.split_once('\n') {
        Some((s, b)) => (s.trim().to_string(), b.trim().to_string()),
        None => (message.to_string(), String::new()),
    };
    Some(CommitDetail {
        oid,
        parents,
        author,
        author_email,
        author_time,
        committer,
        committer_email,
        committer_time,
        subject,
        body,
    })
}

/// Um hash completo ou abreviado; nada que o git leia como opcao ou intervalo.
pub fn is_valid_oid(oid: &str) -> bool {
    (4..=64).contains(&oid.len()) && oid.chars().all(|c| c.is_ascii_hexdigit())
}

fn check_oid(oid: &str) -> Result<(), GitError> {
    if is_valid_oid(oid) {
        Ok(())
    } else {
        Err(GitError::Failed(trf(
            "Commit inválido: {oid}",
            &[("oid", &oid)],
        )))
    }
}

pub fn read_commit(root: &Path, oid: &str) -> Result<CommitDetail, GitError> {
    check_oid(oid)?;
    let output = run_checked(
        root,
        &[
            "show",
            "-s",
            "--no-color",
            "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%B",
            oid,
            "--",
        ],
    )?;
    parse_commit_detail(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| GitError::Failed(tr("git falhou").into()))
}

/// Arquivos alterados por um commit, contra o primeiro pai (ou tudo, no commit raiz).
pub fn commit_files(root: &Path, detail: &CommitDetail) -> Result<ScopeFiles, GitError> {
    check_oid(&detail.oid)?;
    let output = match detail.parents.first() {
        Some(parent) => {
            check_oid(parent)?;
            run_checked(
                root,
                &[
                    "diff",
                    "--no-color",
                    "--no-ext-diff",
                    "--name-status",
                    "-z",
                    "-M",
                    parent,
                    &detail.oid,
                    "--",
                ],
            )?
        }
        None => run_checked(
            root,
            &[
                "diff-tree",
                "--root",
                "-r",
                "-z",
                "-M",
                "--no-commit-id",
                "--name-status",
                &detail.oid,
                "--",
            ],
        )?,
    };
    Ok(parse_name_status(&output.stdout, MAX_STATUS_ENTRIES))
}

/// Diff de um arquivo num commit, contra o primeiro pai.
pub fn commit_file_diff(
    root: &Path,
    detail: &CommitDetail,
    path: &str,
    orig_path: Option<&str>,
) -> Result<FileDiff, GitError> {
    check_oid(&detail.oid)?;
    let mut args: Vec<&str> = match detail.parents.first() {
        Some(parent) => {
            check_oid(parent)?;
            vec![
                "diff",
                "--no-color",
                "--no-ext-diff",
                "-M",
                parent,
                &detail.oid,
            ]
        }
        None => vec![
            "diff-tree",
            "-p",
            "--root",
            "-M",
            "--no-color",
            "--no-commit-id",
            &detail.oid,
        ],
    };
    args.push("--");
    if let Some(orig) = orig_path {
        args.push(orig);
    }
    args.push(path);
    let output = run_checked(root, &args)?;
    Ok(parse_unified_diff(
        &String::from_utf8_lossy(&output.stdout),
        MAX_DIFF_LINES,
    ))
}

/// Mensagem completa do ultimo commit, para corrigir (`--amend`).
pub fn last_commit_message(root: &Path) -> Result<String, GitError> {
    let output = run_checked(root, &["log", "-1", "--no-color", "--format=%B"])?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string())
}

/// Commit do que esta preparado; `amend` refaz o ultimo commit com a nova mensagem.
pub fn commit_with(root: &Path, message: &str, amend: bool) -> Result<String, GitError> {
    let Some(message) = normalize_commit_message(message) else {
        return Err(GitError::Failed(
            tr("Escreva uma mensagem de commit").into(),
        ));
    };
    let mut args = vec!["commit", "--quiet", "--cleanup=strip", "-F", "-"];
    if amend {
        args.push("--amend");
    }
    let output = run_with_stdin(root, &args, message.as_bytes())?;
    if !output.status.success() {
        return Err(commit_failure(&output));
    }
    let head = run_checked(root, &["rev-parse", "--short", "HEAD"])?;
    Ok(String::from_utf8_lossy(&head.stdout).trim().to_string())
}

fn run_with_stdin(
    root: &Path,
    args: &[&str],
    input: &[u8],
) -> Result<std::process::Output, GitError> {
    let mut child = git_command(root)
        .args(args)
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
            .write_all(input)
            .map_err(|e| GitError::Failed(e.to_string()))?;
    }
    child
        .wait_with_output()
        .map_err(|e| GitError::Failed(e.to_string()))
}

// ---------------------------------------------------------------------------------------
// Branches, tags e commits
// ---------------------------------------------------------------------------------------

/// Nome de ref existente (branch, remota, tag): nunca comeca com `-` nem tem espaco.
pub fn is_safe_ref(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains("..")
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn check_ref(name: &str) -> Result<(), GitError> {
    if is_safe_ref(name) {
        Ok(())
    } else {
        Err(GitError::Failed(trf(
            "Nome inválido: {name}",
            &[("name", &name)],
        )))
    }
}

/// Faz checkout de uma branch remota: troca para a local de mesmo nome se ela existir, senao
/// cria uma local que acompanha a remota.
pub fn checkout_remote(
    root: &Path,
    remote_branch: &str,
    local_exists: bool,
) -> Result<String, GitError> {
    check_ref(remote_branch)?;
    let local = remote_branch
        .split_once('/')
        .map(|(_, b)| b)
        .unwrap_or(remote_branch)
        .to_string();
    if local_exists {
        crate::git::switch_branch(root, &local)?;
    } else {
        run_checked(root, &["switch", "--quiet", "--track", remote_branch])?;
    }
    Ok(local)
}

/// Cria uma branch no commit `at` (ou no HEAD); `checkout` troca para ela.
pub fn create_branch_at(
    root: &Path,
    name: &str,
    at: Option<&str>,
    checkout: bool,
) -> Result<String, GitError> {
    let name = crate::git::check_branch_name(root, name)?;
    if let Some(at) = at {
        check_oid(at)?;
    }
    let mut args: Vec<&str> = if checkout {
        vec!["switch", "--quiet", "-c", &name]
    } else {
        vec!["branch", "--quiet", &name]
    };
    if let Some(at) = at {
        args.push(at);
    }
    run_checked(root, &args)?;
    Ok(name)
}

/// Apaga a branch local. Sem `force`, o git recusa se ela tiver commits fora de outras
/// branches.
pub fn delete_branch(root: &Path, name: &str, force: bool) -> Result<(), GitError> {
    check_ref(name)?;
    let flag = if force { "-D" } else { "-d" };
    run_checked(root, &["branch", "--quiet", flag, name]).map(|_| ())
}

/// Apaga uma branch no remoto (`origin/feature` apaga `feature` em `origin`).
pub fn delete_remote_branch(root: &Path, remote_branch: &str) -> Result<(), GitError> {
    check_ref(remote_branch)?;
    let Some((remote, branch)) = remote_branch.split_once('/') else {
        return Err(GitError::Failed(trf(
            "Nome inválido: {name}",
            &[("name", &remote_branch)],
        )));
    };
    run_checked(root, &["push", "--quiet", remote, "--delete", branch]).map(|_| ())
}

pub fn create_tag(root: &Path, name: &str, at: &str) -> Result<(), GitError> {
    let name = name.trim();
    check_ref(name)?;
    check_oid(at)?;
    let output = run(root, &["check-ref-format", &format!("refs/tags/{name}")])?;
    if !output.status.success() {
        return Err(GitError::Failed(trf(
            "Nome inválido: {name}",
            &[("name", &name)],
        )));
    }
    run_checked(root, &["tag", name, at]).map(|_| ())
}

pub fn delete_tag(root: &Path, name: &str) -> Result<(), GitError> {
    check_ref(name)?;
    run_checked(root, &["tag", "-d", name]).map(|_| ())
}

/// Mescla a ref `name` na branch atual.
pub fn merge(root: &Path, name: &str) -> Result<(), GitError> {
    check_ref(name)?;
    run_may_conflict(root, &["merge", "--no-edit", name])
}

/// Reaplica a branch atual sobre `onto`.
pub fn rebase_onto(root: &Path, onto: &str) -> Result<(), GitError> {
    check_ref(onto)?;
    run_may_conflict(root, &["rebase", onto])
}

pub fn cherry_pick(root: &Path, oid: &str) -> Result<(), GitError> {
    check_oid(oid)?;
    run_may_conflict(root, &["cherry-pick", oid])
}

pub fn revert(root: &Path, oid: &str) -> Result<(), GitError> {
    check_oid(oid)?;
    run_may_conflict(root, &["revert", "--no-edit", oid])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

/// Move a branch atual para `oid`.
pub fn reset_to(root: &Path, oid: &str, mode: ResetMode) -> Result<(), GitError> {
    check_oid(oid)?;
    let flag = match mode {
        ResetMode::Soft => "--soft",
        ResetMode::Mixed => "--mixed",
        ResetMode::Hard => "--hard",
    };
    run_checked(root, &["reset", "--quiet", flag, oid]).map(|_| ())
}

/// Checkout de um commit, deixando o HEAD solto.
pub fn checkout_detached(root: &Path, oid: &str) -> Result<(), GitError> {
    check_oid(oid)?;
    run_checked(root, &["switch", "--quiet", "--detach", oid]).map(|_| ())
}

// ---------------------------------------------------------------------------------------
// Remoto
// ---------------------------------------------------------------------------------------

/// Busca todos os remotos, limpando branches que sumiram.
pub fn fetch_all(root: &Path) -> Result<(), GitError> {
    run_checked(root, &["fetch", "--all", "--prune", "--quiet"]).map(|_| ())
}

/// Puxa a branch atual do upstream, por merge ou rebase.
pub fn pull(root: &Path, rebase: bool) -> Result<(), GitError> {
    let mode = if rebase { "--rebase" } else { "--no-rebase" };
    run_may_conflict(root, &["pull", "--no-edit", mode])
}

/// Envia a branch atual. Sem upstream, publica em `remote` e passa a acompanhar.
/// `force` usa `--force-with-lease`, que recusa se o remoto andou desde a ultima busca.
pub fn push(
    root: &Path,
    branch: &str,
    has_upstream: bool,
    remote: Option<&str>,
    force: bool,
) -> Result<(), GitError> {
    check_ref(branch)?;
    let mut args = vec!["push", "--quiet"];
    if force {
        args.push("--force-with-lease");
    }
    let spec;
    if !has_upstream {
        let Some(remote) = remote else {
            return Err(GitError::Failed(
                tr("Nenhum remoto configurado neste repositório").into(),
            ));
        };
        check_ref(remote)?;
        spec = format!("HEAD:refs/heads/{branch}");
        args.extend(["--set-upstream", remote, spec.as_str()]);
    }
    run_checked(root, &args).map(|_| ())
}

// ---------------------------------------------------------------------------------------
// Operacao em andamento (merge, rebase, cherry-pick, revert)
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InProgress {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl InProgress {
    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "Merge em andamento",
            Self::Rebase => "Rebase em andamento",
            Self::CherryPick => "Cherry-pick em andamento",
            Self::Revert => "Revert em andamento",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }
}

/// Qual operacao parou no meio, se alguma.
pub fn in_progress(root: &Path) -> Option<InProgress> {
    let output = run(
        root,
        &[
            "rev-parse",
            "--git-path",
            "MERGE_HEAD",
            "--git-path",
            "rebase-merge",
            "--git-path",
            "rebase-apply",
            "--git-path",
            "CHERRY_PICK_HEAD",
            "--git-path",
            "REVERT_HEAD",
        ],
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let paths: Vec<&str> = text.lines().collect();
    let exists = |i: usize| paths.get(i).is_some_and(|p| root.join(p).exists());
    if exists(1) || exists(2) {
        Some(InProgress::Rebase)
    } else if exists(0) {
        Some(InProgress::Merge)
    } else if exists(3) {
        Some(InProgress::CherryPick)
    } else if exists(4) {
        Some(InProgress::Revert)
    } else {
        None
    }
}

/// Continua ou aborta a operacao em andamento.
pub fn finish_in_progress(root: &Path, op: InProgress, abort: bool) -> Result<(), GitError> {
    let flag = if abort { "--abort" } else { "--continue" };
    let output = git_command(root)
        .args([op.command(), flag])
        .env("GIT_EDITOR", "true")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| GitError::Failed(e.to_string()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(commit_failure(&output))
    }
}

/// Resolve um conflito ficando com um dos lados inteiro e preparando o arquivo.
pub fn resolve_with_side(root: &Path, path: &str, ours: bool) -> Result<(), GitError> {
    let side = if ours { "--ours" } else { "--theirs" };
    run_checked(root, &["checkout", side, "--", path])?;
    run_checked(root, &["add", "--", path]).map(|_| ())
}

// ---------------------------------------------------------------------------------------
// Preparo por trecho e por linha
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkAction {
    /// Do diff da arvore de trabalho para o indice.
    Stage,
    /// Do diff preparado de volta para a arvore de trabalho.
    Unstage,
    /// Desfaz o trecho na arvore de trabalho (perde as alteracoes).
    Discard,
}

/// Um diff cru de um arquivo dividido em cabecalho e trechos (cada um com sua linha `@@`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFileDiff {
    pub header: Vec<String>,
    pub hunks: Vec<Vec<String>>,
}

pub fn split_raw_diff(raw: &str) -> RawFileDiff {
    let mut header = Vec::new();
    let mut hunks: Vec<Vec<String>> = Vec::new();
    for line in raw.lines() {
        if line.starts_with("@@") {
            hunks.push(vec![line.to_string()]);
        } else if let Some(h) = hunks.last_mut() {
            h.push(line.to_string());
        } else {
            header.push(line.to_string());
        }
    }
    RawFileDiff { header, hunks }
}

fn parse_hunk_range(part: &str) -> Option<(u32, u32)> {
    let part = &part[1..];
    match part.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((part.parse().ok()?, 1)),
    }
}

/// Monta um trecho so com as linhas escolhidas. `selected` indexa as linhas do corpo (sem a
/// linha `@@`). Linhas nao escolhidas somem (adicoes) ou viram contexto (remocoes); com
/// `reverse` (aplicar ao contrario, para tirar do indice) os papeis se invertem.
/// Devolve `None` quando nada escolhido muda o arquivo.
pub fn select_hunk_lines(
    hunk: &[String],
    selected: &[usize],
    reverse: bool,
) -> Option<Vec<String>> {
    let header = hunk.first()?;
    let mut parts = header.split_whitespace();
    parts.next()?; // @@
    let (old_start, _) = parse_hunk_range(parts.next()?)?;
    let (new_start, _) = parse_hunk_range(parts.next()?)?;
    let tail = header
        .splitn(4, ' ')
        .nth(3)
        .and_then(|rest| rest.split_once("@@").map(|(_, t)| t.to_string()))
        .unwrap_or_default();

    let (drop_mark, keep_mark) = if reverse { ('-', '+') } else { ('+', '-') };
    let mut body = Vec::new();
    let mut old_count = 0u32;
    let mut new_count = 0u32;
    let mut changed = false;
    let mut last_dropped = false;
    for (i, line) in hunk.iter().skip(1).enumerate() {
        let mark = line.chars().next().unwrap_or(' ');
        let chosen = selected.contains(&i);
        if mark == '\\' {
            if !last_dropped {
                body.push(line.clone());
            }
            continue;
        }
        last_dropped = false;
        match mark {
            '+' | '-' if chosen => {
                changed = true;
                if mark == '+' {
                    new_count += 1;
                } else {
                    old_count += 1;
                }
                body.push(line.clone());
            }
            m if m == drop_mark => {
                last_dropped = true;
            }
            m if m == keep_mark => {
                old_count += 1;
                new_count += 1;
                body.push(format!(" {}", &line[1..]));
            }
            _ => {
                old_count += 1;
                new_count += 1;
                body.push(line.clone());
            }
        }
    }
    if !changed {
        return None;
    }
    let mut out = vec![format!(
        "@@ -{old_start},{old_count} +{new_start},{new_count} @@{tail}"
    )];
    out.extend(body);
    Some(out)
}

fn read_raw_diff(root: &Path, path: &str, cached: bool) -> Result<RawFileDiff, GitError> {
    let mut args = vec!["diff", "--no-color", "--no-ext-diff"];
    if cached {
        args.push("--cached");
    }
    args.extend(["--", path]);
    let output = run_checked(root, &args)?;
    Ok(split_raw_diff(&String::from_utf8_lossy(&output.stdout)))
}

/// Aplica (prepara, tira do indice ou descarta) o trecho de `path` que comeca com
/// `hunk_header`. `lines`, quando dado, restringe as linhas do trecho (indices do corpo).
/// Se o arquivo mudou e o trecho nao existe mais, devolve erro sem tocar em nada.
pub fn apply_hunk(
    root: &Path,
    path: &str,
    hunk_header: &str,
    lines: Option<&[usize]>,
    action: HunkAction,
) -> Result<(), GitError> {
    let cached = action == HunkAction::Unstage;
    let raw = read_raw_diff(root, path, cached)?;
    let Some(hunk) = raw
        .hunks
        .iter()
        .find(|h| h.first().map(String::as_str) == Some(hunk_header))
    else {
        return Err(GitError::Failed(
            tr("O arquivo mudou; atualize e tente de novo").into(),
        ));
    };
    let reverse = action != HunkAction::Stage;
    let hunk = match lines {
        Some(selected) => select_hunk_lines(hunk, selected, reverse)
            .ok_or_else(|| GitError::Failed(tr("Escolha ao menos uma linha alterada").into()))?,
        None => hunk.clone(),
    };
    let mut patch = raw.header.join("\n");
    patch.push('\n');
    patch.push_str(&hunk.join("\n"));
    patch.push('\n');

    let mut args = vec!["apply", "--whitespace=nowarn", "--recount"];
    match action {
        HunkAction::Stage => args.push("--cached"),
        HunkAction::Unstage => args.extend(["--cached", "--reverse"]),
        HunkAction::Discard => args.push("--reverse"),
    }
    args.push("-");
    let output = run_with_stdin(root, &args, patch.as_bytes())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(failure(&output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(oid: &str, parents: &[&str]) -> CommitInfo {
        CommitInfo {
            oid: oid.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: "a".into(),
            email: "a@x".into(),
            time: 0,
            subject: oid.into(),
        }
    }

    #[test]
    fn parses_log_records() {
        let raw = "aaa\u{1f}bbb ccc\u{1f}Ana\u{1f}ana@x\u{1f}1700000000\u{1f}Merge x\u{1e}\nbbb\u{1f}\u{1f}Bia\u{1f}b@x\u{1f}1\u{1f}Init\u{1e}\n";
        let log = parse_log(raw);
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].parents, vec!["bbb", "ccc"]);
        assert!(log[0].is_merge());
        assert_eq!(log[0].time, 1_700_000_000);
        assert!(log[1].parents.is_empty());
        assert_eq!(log[1].subject, "Init");
    }

    #[test]
    fn linear_history_stays_in_one_lane() {
        let rows = build_graph(&[c("c", &["b"]), c("b", &["a"]), c("a", &[])]);
        assert!(rows.iter().all(|r| r.lane == 0 && r.width == 1));
        assert!(rows.iter().all(|r| r.color == rows[0].color));
        // O commit raiz nao tem traco para baixo.
        assert!(!rows[2].edges.iter().any(|e| e.half == Half::Bottom));
    }

    #[test]
    fn branch_and_merge_use_a_second_lane() {
        // m = merge de f em main; f e b saem de a.
        let rows = build_graph(&[
            c("m", &["b", "f"]),
            c("f", &["a"]),
            c("b", &["a"]),
            c("a", &[]),
        ]);
        assert_eq!(rows[0].lane, 0);
        // O segundo pai abre a faixa 1.
        assert!(rows[0]
            .edges
            .iter()
            .any(|e| e.half == Half::Bottom && e.from == 0 && e.to == 1));
        assert_eq!(rows[1].lane, 1);
        assert_ne!(rows[1].color, rows[0].color);
        assert_eq!(rows[2].lane, 0);
        // Em `a` as duas faixas convergem.
        assert_eq!(rows[3].lane, 0);
        assert!(rows[3]
            .edges
            .iter()
            .any(|e| e.half == Half::Top && e.from == 1 && e.to == 0));
        assert_eq!(rows[3].width, 2);
    }

    #[test]
    fn unrelated_tips_get_their_own_lanes() {
        let rows = build_graph(&[c("x", &["a"]), c("y", &["a"]), c("a", &[])]);
        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[1].lane, 1);
        // x passa pela linha de y.
        assert!(rows[1]
            .edges
            .iter()
            .any(|e| e.from == 0 && e.to == 0 && e.half == Half::Top));
        assert_eq!(rows[2].lane, 0);
    }

    #[test]
    fn freed_lanes_are_reused() {
        let rows = build_graph(&[
            c("m", &["b", "f"]),
            c("f", &["a"]),
            c("b", &["a"]),
            c("a", &["z"]),
            c("t", &["z"]),
            c("z", &[]),
        ]);
        // Depois da convergencia em `a`, a faixa 1 fica livre para `t`.
        assert_eq!(rows[4].lane, 1);
    }

    #[test]
    fn parses_refs_with_tracking_and_peeled_tags() {
        let raw = [
            "refs/heads/main\u{1f}aaa\u{1f}\u{1f}origin/main\u{1f}ahead 2, behind 1\u{1f}*",
            "refs/heads/old\u{1f}bbb\u{1f}\u{1f}origin/old\u{1f}gone\u{1f} ",
            "refs/remotes/origin/HEAD\u{1f}aaa\u{1f}\u{1f}\u{1f}\u{1f} ",
            "refs/remotes/origin/main\u{1f}ccc\u{1f}\u{1f}\u{1f}\u{1f} ",
            "refs/tags/v1\u{1f}ddd\u{1f}aaa\u{1f}\u{1f}\u{1f} ",
        ]
        .join("\n");
        let refs = parse_refs(&raw);
        assert_eq!(refs.head_branch.as_deref(), Some("main"));
        assert_eq!(refs.head_oid.as_deref(), Some("aaa"));
        assert_eq!((refs.locals[0].ahead, refs.locals[0].behind), (2, 1));
        assert!(refs.locals[1].gone);
        assert_eq!(refs.remotes.len(), 1);
        assert_eq!(refs.remotes[0].remote(), Some("origin"));
        assert_eq!(refs.remotes[0].short_name(), "main");
        assert_eq!(refs.tags[0].oid, "aaa");
        assert_eq!(refs.default_remote(), Some("origin"));
        let labels = refs.labels_by_oid();
        let on_head = &labels["aaa"];
        assert!(on_head[0].is_head);
        assert_eq!(on_head[1].kind, RefKind::Tag);
    }

    #[test]
    fn parses_stashes_and_titles() {
        let raw = "stash@{0}\u{1f}abc\u{1f}10\u{1f}On main: deixar para depois\nstash@{1}\u{1f}def\u{1f}5\u{1f}WIP on dev: 1234567 msg\n";
        let s = parse_stashes(raw);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].title(), "deixar para depois");
        assert_eq!(s[1].title(), "msg");
        let wip = StashEntry {
            selector: "stash@{2}".into(),
            oid: "x".into(),
            time: 0,
            message: "WIP on main: 67ba53c Rascunho das notas".into(),
        };
        assert_eq!(wip.title(), "Rascunho das notas");
        assert!(check_stash("stash@{1}").is_ok());
        assert!(check_stash("--all").is_err());
        assert!(check_stash("stash@{x}").is_err());
    }

    #[test]
    fn parses_commit_detail_with_body() {
        let raw = "abc\u{1f}p1 p2\u{1f}Ana\u{1f}a@x\u{1f}10\u{1f}GitHub\u{1f}g@x\u{1f}11\u{1f}Título\n\nCorpo da\nmensagem\n";
        let d = parse_commit_detail(raw).unwrap();
        assert_eq!(d.subject, "Título");
        assert_eq!(d.body, "Corpo da\nmensagem");
        assert_eq!(d.parents.len(), 2);
        assert_eq!(d.committer, "GitHub");
    }

    #[test]
    fn refuses_option_like_names() {
        assert!(!is_safe_ref("--force"));
        assert!(!is_safe_ref("a b"));
        assert!(!is_safe_ref("main..dev"));
        assert!(is_safe_ref("feature/x"));
        assert!(is_valid_oid("abc1234"));
        assert!(!is_valid_oid("HEAD"));
        assert!(!is_valid_oid("-abc"));
    }

    #[test]
    fn parses_track_variants() {
        assert_eq!(parse_track(""), (0, 0, false));
        assert_eq!(parse_track("behind 4"), (0, 4, false));
        assert_eq!(parse_track("gone"), (0, 0, true));
    }

    fn hunk(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn splits_raw_diff_into_header_and_hunks() {
        let raw = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n+b\n c\n@@ -10 +10 @@ fn\n-d\n+e\n";
        let d = split_raw_diff(raw);
        assert_eq!(d.header.len(), 4);
        assert_eq!(d.hunks.len(), 2);
        assert_eq!(d.hunks[1][0], "@@ -10 +10 @@ fn");
    }

    #[test]
    fn selecting_lines_drops_other_additions_and_keeps_other_removals() {
        let h = hunk(&["@@ -1,3 +1,3 @@ ctx", " a", "-b", "+B", "-c", "+C"]);
        // So a troca de b por B (indices 1 e 2 do corpo).
        let out = select_hunk_lines(&h, &[1, 2], false).unwrap();
        assert_eq!(out, hunk(&["@@ -1,3 +1,3 @@ ctx", " a", "-b", "+B", " c"]));
        // So a adicao B: b fica como contexto.
        let out = select_hunk_lines(&h, &[2], false).unwrap();
        assert_eq!(out, hunk(&["@@ -1,3 +1,4 @@ ctx", " a", " b", "+B", " c"]));
        // Nada alterado escolhido.
        assert!(select_hunk_lines(&h, &[0], false).is_none());
    }

    #[test]
    fn selecting_lines_in_reverse_swaps_roles() {
        let h = hunk(&["@@ -1,2 +1,2 @@", "-b", "+B", " c"]);
        // Tirar do indice so a remocao de b: a adicao B vira contexto, nada some.
        let out = select_hunk_lines(&h, &[0], true).unwrap();
        assert_eq!(out, hunk(&["@@ -1,3 +1,2 @@", "-b", " B", " c"]));
    }

    #[test]
    fn hunk_patch_round_trip_in_a_real_repository() {
        let dir = std::env::temp_dir().join(format!("orbit-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            git_command(&dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@x")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@x")
                .output()
                .ok()
                .filter(|o| o.status.success())
        };
        if git(&["init", "-q"]).is_none() {
            return; // sem git no ambiente
        }
        // Identidade local: o merge do teste roda sem as variaveis de autor (o CI nao tem
        // user.name configurado).
        git(&["config", "user.name", "t"]).unwrap();
        git(&["config", "user.email", "t@x"]).unwrap();
        let body: String = (1..=30).map(|i| format!("linha {i}\n")).collect();
        std::fs::write(dir.join("f.txt"), &body).unwrap();
        git(&["add", "f.txt"]).unwrap();
        git(&["commit", "-q", "-m", "init"]).unwrap();
        let changed = body
            .replace("linha 2\n", "linha dois\n")
            .replace("linha 28\n", "linha vinte e oito\n");
        std::fs::write(dir.join("f.txt"), changed).unwrap();

        let raw = read_raw_diff(&dir, "f.txt", false).unwrap();
        assert_eq!(raw.hunks.len(), 2);
        let first = raw.hunks[0][0].clone();
        apply_hunk(&dir, "f.txt", &first, None, HunkAction::Stage).unwrap();
        let staged = read_raw_diff(&dir, "f.txt", true).unwrap();
        assert_eq!(staged.hunks.len(), 1);
        let unstaged = read_raw_diff(&dir, "f.txt", false).unwrap();
        assert_eq!(unstaged.hunks.len(), 1);

        let staged_header = staged.hunks[0][0].clone();
        apply_hunk(&dir, "f.txt", &staged_header, None, HunkAction::Unstage).unwrap();
        assert!(read_raw_diff(&dir, "f.txt", true).unwrap().hunks.is_empty());

        // Uma linha so: preparar so a adicao do segundo trecho.
        let raw = read_raw_diff(&dir, "f.txt", false).unwrap();
        let second = raw.hunks[1].clone();
        let plus = second
            .iter()
            .skip(1)
            .position(|l| l.starts_with('+'))
            .unwrap();
        apply_hunk(&dir, "f.txt", &second[0], Some(&[plus]), HunkAction::Stage).unwrap();
        let staged = read_raw_diff(&dir, "f.txt", true).unwrap();
        assert_eq!(staged.hunks.len(), 1);
        assert!(staged.hunks[0].iter().all(|l| !l.starts_with('-')));

        // Trecho que nao existe mais.
        assert!(apply_hunk(&dir, "f.txt", "@@ -99 +99 @@", None, HunkAction::Stage).is_err());

        // Descartar o primeiro trecho restaura a linha 2.
        let raw = read_raw_diff(&dir, "f.txt", false).unwrap();
        apply_hunk(&dir, "f.txt", &raw.hunks[0][0], None, HunkAction::Discard).unwrap();
        let now = std::fs::read_to_string(dir.join("f.txt")).unwrap();
        assert!(now.contains("linha 2\n"));

        // Log, refs e grafo do repositorio de verdade.
        let log = read_log(&dir, 0, 10).unwrap();
        assert_eq!(log.len(), 1);
        let refs = read_refs(&dir).unwrap();
        assert!(refs.head_branch.is_some());
        let detail = read_commit(&dir, &log[0].oid).unwrap();
        assert_eq!(detail.subject, "init");
        let files = commit_files(&dir, &detail).unwrap();
        assert_eq!(files.files.len(), 1);
        let diff = commit_file_diff(&dir, &detail, "f.txt", None).unwrap();
        assert_eq!(diff.added(), 30);
        assert_eq!(in_progress(&dir), None);

        // Stash leva os arquivos novos e limpa a pasta; aplicar traz de volta.
        std::fs::write(dir.join("novo.txt"), "x").unwrap();
        stash_save(&dir, "teste").unwrap();
        assert!(!dir.join("novo.txt").exists());
        let stashes = read_stashes(&dir).unwrap();
        assert_eq!(stashes.len(), 1);
        assert_eq!(stashes[0].title(), "teste");
        stash_apply(&dir, &stashes[0].selector, true).unwrap();
        assert!(dir.join("novo.txt").exists());
        assert!(read_stashes(&dir).unwrap().is_empty());
        std::fs::remove_file(dir.join("novo.txt")).unwrap();

        // Merge com conflito: operacao em andamento, abortar volta ao normal.
        git(&["checkout", "-q", "-b", "outra"]).unwrap();
        std::fs::write(dir.join("f.txt"), "outra versao\n").unwrap();
        git(&["commit", "-q", "-am", "outra"]).unwrap();
        git(&["checkout", "-q", "-"]).unwrap();
        std::fs::write(dir.join("f.txt"), "minha versao\n").unwrap();
        git(&["commit", "-q", "-am", "minha"]).unwrap();
        let err = merge(&dir, "outra").unwrap_err();
        assert!(err.to_string().contains(tr(
            "Há conflitos: resolva os arquivos em Alterações locais e continue"
        )));
        assert_eq!(in_progress(&dir), Some(InProgress::Merge));
        finish_in_progress(&dir, InProgress::Merge, true).unwrap();
        assert_eq!(in_progress(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
