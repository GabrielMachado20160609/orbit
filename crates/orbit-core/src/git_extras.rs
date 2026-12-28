//! O que a barra lateral da area de Git mostra alem de branches e tags: submodulos,
//! worktrees e pull requests do GitHub.
//!
//! Os comandos do git bloqueiam; a UI chama cada funcao numa thread propria. A leitura dos
//! pull requests (pelo GitHub CLI ou pela API) fica no app; aqui so o que e puro: montar o
//! endereco e ler o JSON.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::git::{run_checked, GitError};

/// Estado de um submodulo segundo `git submodule status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmoduleState {
    /// No commit que o repositorio pai espera.
    Ok,
    /// Ainda nao foi baixado (`git submodule update --init`).
    NotInitialized,
    /// Em outro commit do que o pai espera.
    Changed,
    /// Com conflito de merge.
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    pub path: String,
    pub oid: String,
    pub state: SubmoduleState,
    /// Nome descritivo que o git mostra entre parenteses (tag ou branch), se houver.
    pub describe: Option<String>,
}

/// Le a saida de `git submodule status`.
pub fn parse_submodule_status(raw: &str) -> Vec<Submodule> {
    raw.lines()
        .filter_map(|line| {
            let mut chars = line.chars();
            let first = chars.next()?;
            let state = match first {
                '-' => SubmoduleState::NotInitialized,
                '+' => SubmoduleState::Changed,
                'U' => SubmoduleState::Conflict,
                _ => SubmoduleState::Ok,
            };
            let rest = line.get(1..)?.trim();
            let (oid, rest) = rest.split_once(' ')?;
            let (path, describe) = match rest.rsplit_once(" (") {
                Some((path, d)) if d.ends_with(')') => {
                    (path, Some(d.trim_end_matches(')').to_string()))
                }
                _ => (rest, None),
            };
            Some(Submodule {
                path: path.trim().to_string(),
                oid: oid.to_string(),
                state,
                describe,
            })
        })
        .collect()
}

/// Submodulos do repositorio (vazio quando nao ha `.gitmodules`).
pub fn list_submodules(root: &Path) -> Result<Vec<Submodule>, GitError> {
    if !root.join(".gitmodules").is_file() {
        return Ok(Vec::new());
    }
    let output = run_checked(root, &["submodule", "status"])?;
    Ok(parse_submodule_status(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

/// Baixa ou poe o submodulo no commit que o repositorio pai espera.
pub fn update_submodule(root: &Path, path: &str) -> Result<(), GitError> {
    run_checked(
        root,
        &["submodule", "update", "--init", "--recursive", "--", path],
    )
    .map(|_| ())
}

/// Pasta de um submodulo.
pub fn submodule_dir(root: &Path, path: &str) -> PathBuf {
    root.join(path)
}

// ---------------------------------------------------------------------------------------
// Pull requests do GitHub
// ---------------------------------------------------------------------------------------

/// Pull request aberto no GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    /// Branch de origem (`headRefName`).
    pub branch: String,
    pub author: String,
    pub url: String,
    pub draft: bool,
}

/// Campos pedidos ao `gh pr list --json`.
pub const GH_PR_FIELDS: &str = "number,title,headRefName,author,url,isDraft";
/// Pull requests lidos de uma vez.
pub const MAX_PULL_REQUESTS: usize = 50;

fn https_url(url: &str) -> Option<String> {
    url.starts_with("https://").then(|| url.to_string())
}

/// Le a saida de `gh pr list --json` com [`GH_PR_FIELDS`].
pub fn parse_gh_prs(json: &str) -> Result<Vec<PullRequest>, String> {
    let value: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let items = value.as_array().ok_or("response has no list")?;
    Ok(items
        .iter()
        .filter_map(|item| {
            Some(PullRequest {
                number: item.get("number")?.as_u64()?,
                title: item.get("title")?.as_str()?.to_string(),
                branch: item
                    .get("headRefName")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                author: item
                    .pointer("/author/login")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                url: https_url(item.get("url")?.as_str()?)?,
                draft: item
                    .get("isDraft")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect())
}

/// Endereco da API do GitHub com os pull requests abertos de `owner/repo`.
pub fn github_pulls_api_url(owner: &str, repo: &str) -> Option<String> {
    let ok = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (ok(owner) && ok(repo)).then(|| {
        format!(
            "https://api.github.com/repos/{owner}/{repo}/pulls?state=open&per_page={MAX_PULL_REQUESTS}"
        )
    })
}

/// Le a resposta de `GET /repos/{owner}/{repo}/pulls`.
pub fn parse_github_api_pulls(json: &str) -> Result<Vec<PullRequest>, String> {
    let value: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let items = value.as_array().ok_or("response has no list")?;
    Ok(items
        .iter()
        .filter_map(|item| {
            Some(PullRequest {
                number: item.get("number")?.as_u64()?,
                title: item.get("title")?.as_str()?.to_string(),
                branch: item
                    .pointer("/head/ref")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                author: item
                    .pointer("/user/login")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                url: https_url(item.get("html_url")?.as_str()?)?,
                draft: item.get("draft").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_submodule_status_lines() {
        let raw = " 1234abcd libs/ui (v1.2.0)\n-5678ef01 vendor/x\n+9abc0123 tools (heads/main)\nU0000aaaa broken\n";
        let subs = parse_submodule_status(raw);
        assert_eq!(subs.len(), 4);
        assert_eq!(subs[0].path, "libs/ui");
        assert_eq!(subs[0].state, SubmoduleState::Ok);
        assert_eq!(subs[0].describe.as_deref(), Some("v1.2.0"));
        assert_eq!(subs[1].state, SubmoduleState::NotInitialized);
        assert_eq!(subs[1].describe, None);
        assert_eq!(subs[2].state, SubmoduleState::Changed);
        assert_eq!(subs[3].state, SubmoduleState::Conflict);
    }

    #[test]
    fn reads_pull_requests_from_gh_and_the_api() {
        let gh = r#"[{"number":7,"title":"Busca","headRefName":"feature/busca","author":{"login":"ana"},"url":"https://github.com/o/r/pull/7","isDraft":true},{"number":8,"title":"x","url":"javascript:alert(1)"}]"#;
        let prs = parse_gh_prs(gh).unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].branch, "feature/busca");
        assert_eq!(prs[0].author, "ana");
        assert!(prs[0].draft);
        let api = r#"[{"number":3,"title":"Fix","head":{"ref":"fix/a"},"user":{"login":"bia"},"html_url":"https://github.com/o/r/pull/3","draft":false}]"#;
        let prs = parse_github_api_pulls(api).unwrap();
        assert_eq!(prs[0].number, 3);
        assert_eq!(prs[0].branch, "fix/a");
        assert!(parse_gh_prs("{}").is_err());
    }

    #[test]
    fn api_url_only_for_plain_names() {
        assert_eq!(
            github_pulls_api_url("cpracideli", "orbit").as_deref(),
            Some("https://api.github.com/repos/cpracideli/orbit/pulls?state=open&per_page=50")
        );
        assert!(github_pulls_api_url("a/b", "c").is_none());
        assert!(github_pulls_api_url("", "c").is_none());
    }
}
