//! Arquivos de um commit para a area de Git: o diff de todos os arquivos de uma vez, a
//! arvore de arquivos e o conteudo de um arquivo numa versao, o historico de um arquivo e
//! quem mudou cada linha (blame) numa versao.
//!
//! Tudo roda o `git` do sistema com os cuidados de [`crate::git`] e bloqueia; a UI chama
//! cada funcao numa thread propria.

use std::path::Path;

use crate::git::{run_checked, FileDiff, GitError, ScopeFile};
use crate::git_history::{commit_file_diff, is_valid_oid, CommitDetail};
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

#[cfg(test)]
mod tests {
    use super::*;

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
