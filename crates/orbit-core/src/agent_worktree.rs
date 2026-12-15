//! Worktree isolada para um agente: uma branch e uma pasta próprias, criadas a partir do
//! commit atual do repositório, para que o agente trabalhe sem mexer na árvore principal.

use crate::i18n::tr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::agent::AgentKind;
use crate::git::{self, GitError};

/// Onde um agente isolado trabalha e de onde ele partiu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentIsolation {
    /// Raiz da árvore principal do repositório.
    pub repo_root: PathBuf,
    /// Pasta da worktree do agente.
    pub worktree: PathBuf,
    /// Branch criada para o agente.
    pub branch: String,
    /// Branch (ou commit, com HEAD destacado) de onde o agente partiu.
    pub base: String,
}

/// Resultado de [`prepare`]: a worktree criada e a pasta onde o agente deve abrir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolatedStart {
    pub isolation: AgentIsolation,
    /// Pasta equivalente a `cwd` dentro da worktree (a raiz dela se a subpasta não existir).
    pub start_dir: PathBuf,
}

/// Nome da branch de um agente isolado: `orbit/<cli>-<sufixo>`.
pub fn branch_name(kind: AgentKind, suffix: &str) -> String {
    format!("orbit/{}-{suffix}", kind.id())
}

/// Sufixo curto e aleatório para [`branch_name`].
pub fn random_suffix() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

/// Cria a branch e a worktree do agente a partir do HEAD do repositório que contém `cwd`.
/// Faz chamadas ao git e deve rodar fora da thread da UI.
pub fn prepare(cwd: &Path, kind: AgentKind, suffix: &str) -> Result<IsolatedStart, GitError> {
    let root = git::discover_root(cwd)?;
    let branch_info = git::read_status(&root)?.branch;
    let Some(oid) = branch_info.oid else {
        return Err(GitError::Failed(
            tr("O repositório ainda não tem commits; faça o primeiro commit antes de isolar um agente")
                .to_string(),
        ));
    };
    let base = branch_info
        .head
        .unwrap_or_else(|| oid.get(..7).unwrap_or(&oid).to_string());
    let branch = branch_name(kind, suffix);
    let worktree = git::suggested_worktree_path(&root, &branch);
    git::add_worktree(&root, &worktree, &branch)?;
    let start_dir = subdir_in(&root, cwd, &worktree);
    Ok(IsolatedStart {
        isolation: AgentIsolation {
            repo_root: root,
            worktree,
            branch,
            base,
        },
        start_dir,
    })
}

/// Leva a subpasta de `cwd` relativa a `root` para dentro de `worktree`, se ela existir lá.
fn subdir_in(root: &Path, cwd: &Path, worktree: &Path) -> PathBuf {
    let cwd = dunce::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    match cwd.strip_prefix(&root) {
        Ok(rel) if !rel.as_os_str().is_empty() => {
            let candidate = worktree.join(rel);
            if candidate.is_dir() {
                candidate
            } else {
                worktree.to_path_buf()
            }
        }
        _ => worktree.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn branch_name_uses_the_cli_id() {
        assert_eq!(
            branch_name(AgentKind::Claude, "1a2b3c4d"),
            "orbit/claude-1a2b3c4d"
        );
        assert_eq!(random_suffix().len(), 8);
        assert_ne!(random_suffix(), random_suffix());
    }

    fn git(dir: &Path, args: &[&str]) -> bool {
        Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn prepare_creates_branch_and_worktree_from_head() {
        let base = std::env::temp_dir().join(format!("orbit-iso-{}", random_suffix()));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        if !git(&repo, &["init", "-q"]) {
            let _ = std::fs::remove_dir_all(&base);
            return; // git indisponível
        }

        let empty = prepare(&repo, AgentKind::Codex, "00000000");
        assert!(empty.is_err());

        std::fs::write(repo.join("src/a.txt"), "a\n").unwrap();
        assert!(git(&repo, &["add", "."]));
        assert!(git(&repo, &["commit", "-q", "-m", "primeiro"]));

        let start = prepare(&repo.join("src"), AgentKind::Claude, "abcd1234").unwrap();
        assert_eq!(start.isolation.branch, "orbit/claude-abcd1234");
        assert_eq!(start.isolation.base, "main");
        assert!(start
            .isolation
            .worktree
            .ends_with("repo-orbit-claude-abcd1234"));
        assert!(start.isolation.worktree.join("src/a.txt").is_file());
        assert_eq!(start.start_dir, start.isolation.worktree.join("src"));

        let again = prepare(&repo, AgentKind::Claude, "abcd1234");
        assert!(again.is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
