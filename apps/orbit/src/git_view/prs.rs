//! Pull requests do GitHub para a barra lateral da area de Git: pelo GitHub CLI (`gh`),
//! que usa a conta ja conectada nele, ou pela API publica do GitHub. So leitura.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use orbit_core::git_extras::{self, PullRequest, GH_PR_FIELDS, MAX_PULL_REQUESTS};
use orbit_core::links::detect_git_remote_in_dir;

use crate::i18n::tr;

/// Pull requests abertos do repositorio em `root`. `Ok(None)` quando o `origin` nao e do
/// GitHub.
pub fn fetch_pull_requests(root: &Path) -> Result<Option<Vec<PullRequest>>, String> {
    let Some(remote) = detect_git_remote_in_dir(root).filter(|r| r.is_github()) else {
        return Ok(None);
    };
    if let Some(prs) = from_gh(root) {
        return Ok(Some(prs));
    }
    let url = git_extras::github_pulls_api_url(&remote.owner, &remote.repo)
        .ok_or_else(|| tr("Endereço do GitHub inválido").to_string())?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(concat!("orbit/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let mut request = client
        .get(url)
        .header("Accept", "application/vnd.github+json");
    // Token que a pessoa ja deixou no ambiente para o gh e outras ferramentas.
    if let Some(token) = ["GH_TOKEN", "GITHUB_TOKEN"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
    {
        request = request.bearer_auth(token.trim());
    }
    let response = request.send().map_err(|e| e.to_string())?;
    let status = response.status();
    if status.as_u16() == 404 || status.as_u16() == 401 {
        return Err(tr(
            "O GitHub não mostrou os pull requests. Para repositórios privados, instale o GitHub CLI (gh) e entre com gh auth login.",
        )
        .to_string());
    }
    if status.as_u16() == 403 {
        return Err(
            tr("Limite de consultas do GitHub atingido; tente de novo mais tarde.").to_string(),
        );
    }
    if !status.is_success() {
        return Err(status.to_string());
    }
    let body = response.text().map_err(|e| e.to_string())?;
    git_extras::parse_github_api_pulls(&body).map(Some)
}

/// Pergunta ao `gh`, se ele estiver instalado e conectado.
fn from_gh(root: &Path) -> Option<Vec<PullRequest>> {
    let limit = MAX_PULL_REQUESTS.to_string();
    let mut cmd = Command::new("gh");
    cmd.current_dir(root)
        .args([
            "pr",
            "list",
            "--state",
            "open",
            "--limit",
            &limit,
            "--json",
            GH_PR_FIELDS,
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    git_extras::parse_gh_prs(&String::from_utf8_lossy(&output.stdout)).ok()
}
