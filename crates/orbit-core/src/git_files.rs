//! Arquivos de um commit para a area de Git: o diff de todos os arquivos de uma vez, a
//! arvore de arquivos e o conteudo de um arquivo numa versao, o historico de um arquivo e
//! quem mudou cada linha (blame) numa versao.
//!
//! Tudo roda o `git` do sistema com os cuidados de [`crate::git`] e bloqueia; a UI chama
//! cada funcao numa thread propria.

use std::path::Path;

use crate::git::{
    parse_blame_porcelain, run, run_checked, BlameLine, ChangeKind, FileDiff, GitError, ScopeFile,
};
use crate::git_history::{commit_file_diff, is_valid_oid, parse_log, CommitDetail, CommitInfo};
use crate::i18n::trf;

/// Arquivos com diff lidos de uma vez no detalhe do commit.
pub const MAX_COMMIT_DIFF_FILES: usize = 60;
/// Linhas de diff somadas entre os arquivos do detalhe do commit.
pub const MAX_COMMIT_DIFF_LINES: usize = 6_000;
/// Arquivos listados na arvore de um commit.
pub const MAX_TREE_FILES: usize = 20_000;
/// Bytes lidos de um arquivo para mostrar o conteudo.
pub const MAX_BLOB_BYTES: usize = 1_000_000;

fn check_rev(rev: &str) -> Result<(), GitError> {
    if is_valid_oid(rev) {
        Ok(())
    } else {
        Err(GitError::Failed(trf(
            "Commit inválido: {oid}",
            &[("oid", &rev)],
        )))
    }
}

/// O diff de um arquivo dentro do detalhe do commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitFileDiff {
    pub file: ScopeFile,
    pub diff: Result<FileDiff, GitError>,
}

/// Diffs dos arquivos de um commit, na ordem da lista, ate [`MAX_COMMIT_DIFF_FILES`]
/// arquivos e cerca de [`MAX_COMMIT_DIFF_LINES`] linhas no total. Devolve tambem se ficou
/// algum arquivo de fora.
pub fn commit_diffs(
    root: &Path,
    detail: &CommitDetail,
    files: &[ScopeFile],
) -> (Vec<CommitFileDiff>, bool) {
    let mut out = Vec::new();
    let mut lines = 0usize;
    for file in files {
        if out.len() >= MAX_COMMIT_DIFF_FILES || lines >= MAX_COMMIT_DIFF_LINES {
            return (out, true);
        }
        let diff = commit_file_diff(root, detail, &file.path, file.orig_path.as_deref());
        if let Ok(d) = &diff {
            lines += d.lines.len();
        }
        out.push(CommitFileDiff {
            file: file.clone(),
            diff,
        });
    }
    (out, false)
}

/// Caminhos dos arquivos (blobs e submodulos) da arvore de `rev`, em ordem.
pub fn parse_tree_paths(raw: &[u8], max: usize) -> (Vec<String>, bool) {
    let mut paths: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    let truncated = paths.len() > max;
    paths.truncate(max);
    paths.sort();
    (paths, truncated)
}

/// Todos os arquivos da arvore de `rev`.
pub fn list_tree(root: &Path, rev: &str) -> Result<(Vec<String>, bool), GitError> {
    check_rev(rev)?;
    let output = run_checked(
        root,
        &["ls-tree", "-r", "-z", "--name-only", "--full-tree", rev],
    )?;
    Ok(parse_tree_paths(&output.stdout, MAX_TREE_FILES))
}

/// Conteudo de um arquivo numa versao.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlobText {
    pub lines: Vec<String>,
    pub binary: bool,
    /// O arquivo passou de [`MAX_BLOB_BYTES`] e so o inicio esta em `lines`.
    pub truncated: bool,
}

/// Separa o conteudo em linhas; com byte nulo no comeco, trata como binario.
pub fn blob_text(bytes: &[u8]) -> BlobText {
    let probe = &bytes[..bytes.len().min(8_000)];
    if probe.contains(&0) {
        return BlobText {
            binary: true,
            ..BlobText::default()
        };
    }
    let truncated = bytes.len() > MAX_BLOB_BYTES;
    let bytes = &bytes[..bytes.len().min(MAX_BLOB_BYTES)];
    let text = String::from_utf8_lossy(bytes);
    let body = text.strip_suffix('\n').unwrap_or(&text);
    let lines = if body.is_empty() && text.is_empty() {
        Vec::new()
    } else {
        body.split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
            .collect()
    };
    BlobText {
        lines,
        binary: false,
        truncated,
    }
}

/// `rev:path` com o caminho a partir da raiz.
fn object_spec(rev: &str, path: &str) -> String {
    format!("{rev}:{}", path.trim_start_matches("./"))
}

/// Conteudo de `path` como estava em `rev`.
pub fn read_blob(root: &Path, rev: &str, path: &str) -> Result<BlobText, GitError> {
    check_rev(rev)?;
    let spec = object_spec(rev, path);
    let output = run_checked(root, &["cat-file", "blob", &spec])?;
    Ok(blob_text(&output.stdout))
}

/// Commits lidos no historico de um arquivo.
pub const MAX_FILE_HISTORY: usize = 1_000;

/// Um commit do historico de um arquivo, com o caminho que ele tinha naquele commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCommit {
    pub commit: CommitInfo,
    pub path: String,
    /// Caminho de antes, quando o commit renomeou o arquivo.
    pub orig_path: Option<String>,
    pub kind: ChangeKind,
}

const FILE_LOG_FORMAT: &str = "--format=%x1e%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s";

/// Tira as aspas que o git poe em caminhos com caracteres especiais.
fn unquote(path: &str) -> String {
    path.strip_prefix('"')
        .and_then(|p| p.strip_suffix('"'))
        .map(|p| p.replace("\\\"", "\"").replace("\\\\", "\\"))
        .unwrap_or_else(|| path.to_string())
}

/// Le a saida de `git log --follow --name-status` no formato [`FILE_LOG_FORMAT`].
pub fn parse_file_log(raw: &str, fallback_path: &str) -> Vec<FileCommit> {
    let mut out = Vec::new();
    for record in raw.split('\u{1e}') {
        let record = record.trim_start_matches(['\n', '\r']);
        if record.is_empty() {
            continue;
        }
        let (header, rest) = record.split_once('\n').unwrap_or((record, ""));
        let Some(commit) = parse_log(&format!("{header}\u{1e}")).into_iter().next() else {
            continue;
        };
        let mut path = fallback_path.to_string();
        let mut orig_path = None;
        let mut kind = ChangeKind::Modified;
        if let Some(line) = rest.lines().find(|l| l.contains('\t')) {
            let mut parts = line.split('\t');
            let code = parts.next().unwrap_or("M");
            kind = ChangeKind::from_code(code.chars().next().unwrap_or('M'))
                .unwrap_or(ChangeKind::Modified);
            match (parts.next(), parts.next()) {
                (Some(old), Some(new)) => {
                    orig_path = Some(unquote(old));
                    path = unquote(new);
                }
                (Some(only), None) => path = unquote(only),
                _ => {}
            }
        }
        out.push(FileCommit {
            commit,
            path,
            orig_path,
            kind,
        });
    }
    out
}

/// Commits que mexeram em `path`, do mais novo ao mais velho, seguindo renomeacoes, a partir
/// de `rev` (um hash) ou do HEAD.
pub fn file_history(
    root: &Path,
    rev: Option<&str>,
    path: &str,
) -> Result<Vec<FileCommit>, GitError> {
    if let Some(rev) = rev {
        check_rev(rev)?;
    }
    let max = format!("--max-count={MAX_FILE_HISTORY}");
    let mut args = vec![
        "log",
        "--follow",
        "--no-color",
        "--name-status",
        "-M",
        FILE_LOG_FORMAT,
        &max,
    ];
    args.push(rev.unwrap_or("HEAD"));
    args.push("--");
    args.push(path);
    let output = run_checked(root, &args)?;
    Ok(parse_file_log(
        &String::from_utf8_lossy(&output.stdout),
        path,
    ))
}

/// Diff de um arquivo no commit de um item do historico do arquivo.
pub fn file_commit_diff(root: &Path, item: &FileCommit) -> Result<FileDiff, GitError> {
    let detail = CommitDetail {
        oid: item.commit.oid.clone(),
        parents: item.commit.parents.clone(),
        author: String::new(),
        author_email: String::new(),
        author_time: 0,
        committer: String::new(),
        committer_email: String::new(),
        committer_time: 0,
        subject: String::new(),
        body: String::new(),
    };
    commit_file_diff(root, &detail, &item.path, item.orig_path.as_deref())
}

/// Uma linha do arquivo com o commit que a escreveu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameRow {
    pub blame: BlameLine,
    pub text: String,
}

/// Quem mudou cada linha de `path` como estava em `rev`.
pub fn blame_at(root: &Path, rev: &str, path: &str) -> Result<Vec<BlameRow>, GitError> {
    check_rev(rev)?;
    let output = run_checked(root, &["blame", "--line-porcelain", rev, "--", path])?;
    let blame = parse_blame_porcelain(&output.stdout);
    let blob = read_blob(root, rev, path)?;
    if blob.binary {
        return Ok(Vec::new());
    }
    Ok(blame
        .into_iter()
        .zip(
            blob.lines
                .into_iter()
                .chain(std::iter::repeat(String::new())),
        )
        .map(|(blame, text)| BlameRow { blame, text })
        .collect())
}

/// Pagina do historico so das branches `refs` (refs completas, `refs/heads/...`). Sem refs,
/// igual a [`crate::git_history::read_log`].
pub fn read_log_of(
    root: &Path,
    refs: &[String],
    skip: usize,
    max: usize,
) -> Result<Vec<CommitInfo>, GitError> {
    if refs.is_empty() {
        return crate::git_history::read_log(root, skip, max);
    }
    let skip = format!("--skip={skip}");
    let max = format!("--max-count={max}");
    let mut args = vec![
        "log",
        "--date-order",
        "--no-color",
        crate::git_history::LOG_FORMAT,
        &skip,
        &max,
    ];
    for r in refs {
        // So refs completas: nada que o git possa ler como opcao.
        if r.starts_with("refs/") && !r.contains("..") {
            args.push(r);
        }
    }
    args.push("--");
    let output = run_checked(root, &args)?;
    Ok(parse_log(&String::from_utf8_lossy(&output.stdout)))
}

// ---------------------------------------------------------------------------------------
// Favoritas
// ---------------------------------------------------------------------------------------

/// Chave do `.git/config` do repositorio com as branches favoritas (refs completas).
const FAVORITE_KEY: &str = "orbit.favorite";

/// Branches favoritas do repositorio (`refs/heads/...` ou `refs/remotes/...`).
pub fn read_favorites(root: &Path) -> Vec<String> {
    let Ok(output) = run(root, &["config", "--local", "--get-all", FAVORITE_KEY]) else {
        return Vec::new();
    };
    // Sem a chave, o git sai com 1: nenhuma favorita.
    let mut out: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("refs/"))
        .map(str::to_string)
        .collect();
    out.dedup();
    out
}

/// Marca ou desmarca `refname` como favorita, guardando no `.git/config` do repositorio.
pub fn set_favorite(root: &Path, refname: &str, on: bool) -> Result<(), GitError> {
    if !refname.starts_with("refs/") || refname.contains(['\n', '\r']) {
        return Err(GitError::Failed(trf(
            "Branch inválida: {name}",
            &[("name", &refname)],
        )));
    }
    let mut list = read_favorites(root);
    let present = list.iter().any(|r| r == refname);
    if on == present {
        return Ok(());
    }
    if on {
        run_checked(root, &["config", "--local", "--add", FAVORITE_KEY, refname])?;
        return Ok(());
    }
    list.retain(|r| r != refname);
    // `--unset-all` sem a chave sai com 5; nao e erro.
    let _ = run(root, &["config", "--local", "--unset-all", FAVORITE_KEY]);
    for r in &list {
        run_checked(root, &["config", "--local", "--add", FAVORITE_KEY, r])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_log_reads_paths_and_renames() {
        let raw = "\u{1e}aaaa1111\u{1f}bbbb2222\u{1f}Ana\u{1f}ana@x\u{1f}10\u{1f}Renomeia\n\nR090\tsrc/velho.rs\tsrc/novo.rs\n\u{1e}bbbb2222\u{1f}\u{1f}Bia\u{1f}bia@x\u{1f}5\u{1f}Cria\n\nA\tsrc/velho.rs\n";
        let items = parse_file_log(raw, "src/novo.rs");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].commit.subject, "Renomeia");
        assert_eq!(items[0].path, "src/novo.rs");
        assert_eq!(items[0].orig_path.as_deref(), Some("src/velho.rs"));
        assert_eq!(items[0].kind, ChangeKind::Renamed);
        assert_eq!(items[1].path, "src/velho.rs");
        assert_eq!(items[1].kind, ChangeKind::Added);
        assert!(items[1].commit.parents.is_empty());
    }

    #[test]
    fn history_blame_tree_and_favorites_in_a_real_repository() {
        let dir = std::env::temp_dir().join(format!("orbit-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            crate::git::git_command(&dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Ana")
                .env("GIT_AUTHOR_EMAIL", "ana@x")
                .env("GIT_COMMITTER_NAME", "Ana")
                .env("GIT_COMMITTER_EMAIL", "ana@x")
                .output()
                .ok()
                .filter(|o| o.status.success())
        };
        if git(&["init", "-q", "-b", "main"]).is_none() {
            return; // sem git no ambiente
        }
        git(&["config", "user.name", "Ana"]).unwrap();
        git(&["config", "user.email", "ana@x"]).unwrap();
        std::fs::write(dir.join("a.txt"), "um\ndois\ntres\n").unwrap();
        git(&["add", "."]).unwrap();
        git(&["commit", "-q", "-m", "cria"]).unwrap();
        git(&["mv", "a.txt", "b.txt"]).unwrap();
        git(&["commit", "-q", "-m", "renomeia"]).unwrap();
        std::fs::write(dir.join("b.txt"), "um\nDOIS\ntres\n").unwrap();
        git(&["commit", "-q", "-am", "muda"]).unwrap();
        let head = String::from_utf8(git(&["rev-parse", "HEAD"]).unwrap().stdout).unwrap();
        let head = head.trim();

        let history = file_history(&dir, None, "b.txt").unwrap();
        let subjects: Vec<&str> = history.iter().map(|h| h.commit.subject.as_str()).collect();
        assert_eq!(subjects, vec!["muda", "renomeia", "cria"]);
        assert_eq!(history[2].path, "a.txt");
        let diff = file_commit_diff(&dir, &history[0]).unwrap();
        assert_eq!((diff.added(), diff.removed()), (1, 1));

        let blame = blame_at(&dir, head, "b.txt").unwrap();
        assert_eq!(blame.len(), 3);
        assert_eq!(blame[1].text, "DOIS");
        assert_eq!(blame[1].blame.summary, "muda");
        assert_eq!(blame[0].blame.summary, "cria");

        let (paths, _) = list_tree(&dir, head).unwrap();
        assert_eq!(paths, vec!["b.txt"]);
        assert_eq!(read_blob(&dir, head, "b.txt").unwrap().lines[1], "DOIS");

        assert!(read_favorites(&dir).is_empty());
        set_favorite(&dir, "refs/heads/main", true).unwrap();
        set_favorite(&dir, "refs/heads/outra", true).unwrap();
        set_favorite(&dir, "refs/heads/main", true).unwrap();
        assert_eq!(
            read_favorites(&dir),
            vec!["refs/heads/main", "refs/heads/outra"]
        );
        set_favorite(&dir, "refs/heads/main", false).unwrap();
        assert_eq!(read_favorites(&dir), vec!["refs/heads/outra"]);
        assert!(set_favorite(&dir, "main", true).is_err());

        let only = read_log_of(&dir, &["refs/heads/main".to_string()], 0, 10).unwrap();
        assert_eq!(only.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unquotes_special_paths() {
        assert_eq!(unquote("\"a b\\\"c.txt\""), "a b\"c.txt");
        assert_eq!(unquote("plain.rs"), "plain.rs");
    }

    #[test]
    fn tree_paths_are_sorted_and_capped() {
        let raw = b"src/b.rs\0README.md\0src/a.rs\0";
        let (paths, truncated) = parse_tree_paths(raw, 10);
        assert_eq!(paths, vec!["README.md", "src/a.rs", "src/b.rs"]);
        assert!(!truncated);
        let (paths, truncated) = parse_tree_paths(raw, 2);
        assert_eq!(paths.len(), 2);
        assert!(truncated);
    }

    #[test]
    fn blob_text_splits_lines_and_spots_binaries() {
        let t = blob_text(b"a\r\nb\n");
        assert_eq!(t.lines, vec!["a", "b"]);
        assert!(!t.binary);
        assert!(blob_text(b"\x89PNG\0\0").binary);
        assert!(blob_text(b"").lines.is_empty());
        assert_eq!(blob_text(b"sem fim").lines, vec!["sem fim"]);
    }

    #[test]
    fn object_spec_uses_the_path_from_the_root() {
        assert_eq!(object_spec("abc1234", "./src/a.rs"), "abc1234:src/a.rs");
    }
}
