//! Rebase interativo sem editor: a lista de passos vem pronta da tela e entra no git por um
//! `GIT_SEQUENCE_EDITOR` que so copia o arquivo; mensagens novas entram por `exec`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::git::{commit_failure, git_command_with_magic, GitError};
use crate::git_history::{is_valid_oid, parse_log, CommitInfo};
use crate::i18n::tr;

/// O que fazer com cada commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebaseAction {
    Pick,
    /// Mantem o commit com outra mensagem.
    Reword,
    /// Junta ao commit de cima, somando as mensagens.
    Squash,
    /// Junta ao commit de cima, ficando so com a mensagem dele.
    Fixup,
    Drop,
}

impl RebaseAction {
    pub const ALL: [RebaseAction; 5] = [
        RebaseAction::Pick,
        RebaseAction::Reword,
        RebaseAction::Squash,
        RebaseAction::Fixup,
        RebaseAction::Drop,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pick => "Manter",
            Self::Reword => "Mudar a mensagem",
            Self::Squash => "Juntar ao anterior",
            Self::Fixup => "Juntar sem a mensagem",
            Self::Drop => "Remover",
        }
    }

    /// Junta ao commit anterior da lista.
    pub fn melds(self) -> bool {
        matches!(self, Self::Squash | Self::Fixup)
    }
}

impl std::fmt::Display for RebaseAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::tr(self.label()))
    }
}

/// Um passo do rebase, na ordem em que os commits serao reaplicados (o mais velho primeiro).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseStep {
    pub oid: String,
    pub subject: String,
    pub action: RebaseAction,
    /// Mensagem nova, para `Reword`.
    pub message: String,
}

/// Commits entre `base` (exclusivo) e o HEAD, do mais velho ao mais novo, sem merges.
pub fn rebase_commits(root: &Path, base: &str) -> Result<Vec<CommitInfo>, GitError> {
    if !is_valid_oid(base) {
        return Err(GitError::Failed(tr("Commit inválido").into()));
    }
    let range = format!("{base}..HEAD");
    let output = crate::git::run_checked(
        root,
        &[
            "log",
            "--reverse",
            "--no-merges",
            "--no-color",
            "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1e",
            &range,
            "--",
        ],
    )?;
    Ok(parse_log(&String::from_utf8_lossy(&output.stdout)))
}

/// Problema que impede comecar o rebase com esses passos, em texto para a tela.
pub fn validate_steps(steps: &[RebaseStep]) -> Option<&'static str> {
    let kept: Vec<&RebaseStep> = steps
        .iter()
        .filter(|s| s.action != RebaseAction::Drop)
        .collect();
    if kept.is_empty() {
        return Some("Mantenha ao menos um commit");
    }
    if kept[0].action.melds() {
        return Some("O primeiro commit mantido não pode ser juntado a um anterior");
    }
    if steps
        .iter()
        .any(|s| s.action == RebaseAction::Reword && s.message.trim().is_empty())
    {
        return Some("Escreva a nova mensagem dos commits renomeados");
    }
    None
}

fn shell_quote(path: &Path) -> String {
    // Aspas simples no `sh` (o git usa o `sh` dele tambem no Windows).
    let text = path.to_string_lossy().replace('\\', "/");
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Texto do `git-rebase-todo`. `message_file(i)` da o arquivo da mensagem nova do passo `i`.
pub fn build_todo(steps: &[RebaseStep], message_file: impl Fn(usize) -> PathBuf) -> String {
    let mut out = String::new();
    for (i, step) in steps.iter().enumerate() {
        let verb = match step.action {
            RebaseAction::Pick | RebaseAction::Reword => "pick",
            RebaseAction::Squash => "squash",
            RebaseAction::Fixup => "fixup",
            RebaseAction::Drop => "drop",
        };
        out.push_str(&format!("{verb} {} {}\n", step.oid, step.subject));
        if step.action == RebaseAction::Reword {
            out.push_str(&format!(
                "exec git commit --amend --allow-empty --no-verify --quiet -F {}\n",
                shell_quote(&message_file(i))
            ));
        }
    }
    out
}

/// Roda o rebase interativo a partir de `base` com os passos dados. Para no primeiro
/// conflito (a operacao fica em andamento, como num rebase comum).
pub fn run_interactive_rebase(
    root: &Path,
    base: &str,
    steps: &[RebaseStep],
) -> Result<(), GitError> {
    if !is_valid_oid(base) || steps.iter().any(|s| !is_valid_oid(&s.oid)) {
        return Err(GitError::Failed(tr("Commit inválido").into()));
    }
    if let Some(problem) = validate_steps(steps) {
        return Err(GitError::Failed(tr(problem).into()));
    }
    let dir = std::env::temp_dir().join(format!(
        "orbit-rebase-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| GitError::Failed(e.to_string()))?;
    let result = (|| {
        let message_file = |i: usize| dir.join(format!("msg-{i}.txt"));
        for (i, step) in steps.iter().enumerate() {
            if step.action == RebaseAction::Reword {
                std::fs::write(message_file(i), step.message.trim())
                    .map_err(|e| GitError::Failed(e.to_string()))?;
            }
        }
        let todo = dir.join("todo");
        std::fs::write(&todo, build_todo(steps, message_file))
            .map_err(|e| GitError::Failed(e.to_string()))?;
        let output = git_command_with_magic(root)
            .args(["rebase", "-i", "--no-autosquash", base])
            .env("GIT_SEQUENCE_EDITOR", format!("cp {}", shell_quote(&todo)))
            .env("GIT_EDITOR", "true")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| GitError::Failed(e.to_string()))?;
        if output.status.success() {
            return Ok(());
        }
        let all = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if all.contains("CONFLICT") || all.contains("conflict") || all.contains("could not apply") {
            return Err(GitError::Failed(
                tr("Há conflitos: resolva os arquivos em Alterações locais e continue").into(),
            ));
        }
        Err(commit_failure(&output))
    })();
    // Sem conflito, os arquivos ja foram lidos; com conflito o git ainda pode precisar das
    // mensagens no `exec` que vem depois, entao a pasta fica ate o proximo inicio do app.
    if result.is_ok() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::git_command;

    fn step(oid: &str, action: RebaseAction) -> RebaseStep {
        RebaseStep {
            oid: oid.into(),
            subject: format!("msg {oid}"),
            action,
            message: String::new(),
        }
    }

    #[test]
    fn validates_first_kept_commit_and_messages() {
        assert!(validate_steps(&[step("a", RebaseAction::Drop)]).is_some());
        assert!(validate_steps(&[
            step("a", RebaseAction::Drop),
            step("b", RebaseAction::Squash)
        ])
        .is_some());
        assert!(validate_steps(&[step("a", RebaseAction::Reword)]).is_some());
        let mut r = step("a", RebaseAction::Reword);
        r.message = "Nova".into();
        assert!(validate_steps(&[r, step("b", RebaseAction::Fixup)]).is_none());
    }

    #[test]
    fn builds_todo_with_exec_for_rewords() {
        let mut r = step("bbb", RebaseAction::Reword);
        r.message = "x".into();
        let todo = build_todo(
            &[
                step("aaa", RebaseAction::Pick),
                r,
                step("ccc", RebaseAction::Fixup),
            ],
            |i| PathBuf::from(format!("/tmp/it's/msg-{i}")),
        );
        assert_eq!(
            todo,
            "pick aaa msg aaa\npick bbb msg bbb\nexec git commit --amend --allow-empty --no-verify --quiet -F '/tmp/it'\\''s/msg-1'\nfixup ccc msg ccc\n"
        );
    }

    #[test]
    fn rewrites_history_in_a_real_repository() {
        let dir = std::env::temp_dir().join(format!("orbit-rebase-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            git_command(&dir)
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
        };
        if git(&["init", "-q"]).is_none() {
            return;
        }
        git(&["config", "user.name", "t"]).unwrap();
        git(&["config", "user.email", "t@x"]).unwrap();
        for (name, msg) in [("a", "um"), ("b", "dois"), ("c", "tres"), ("d", "quatro")] {
            std::fs::write(dir.join(name), name).unwrap();
            git(&["add", name]).unwrap();
            git(&["commit", "-q", "-m", msg]).unwrap();
        }
        let base = String::from_utf8(git(&["rev-parse", "HEAD~3"]).unwrap().stdout)
            .unwrap()
            .trim()
            .to_string();
        let commits = rebase_commits(&dir, &base).unwrap();
        let subjects: Vec<&str> = commits.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, ["dois", "tres", "quatro"]);

        // Inverte a ordem, renomeia "quatro", junta "tres" e remove "dois".
        let steps = vec![
            RebaseStep {
                oid: commits[2].oid.clone(),
                subject: "quatro".into(),
                action: RebaseAction::Reword,
                message: "quatro renomeado".into(),
            },
            RebaseStep {
                oid: commits[1].oid.clone(),
                subject: "tres".into(),
                action: RebaseAction::Fixup,
                message: String::new(),
            },
            RebaseStep {
                oid: commits[0].oid.clone(),
                subject: "dois".into(),
                action: RebaseAction::Drop,
                message: String::new(),
            },
        ];
        run_interactive_rebase(&dir, &base, &steps).unwrap();
        let log = String::from_utf8(git(&["log", "--format=%s"]).unwrap().stdout).unwrap();
        assert_eq!(log.lines().collect::<Vec<_>>(), ["quatro renomeado", "um"]);
        assert!(!dir.join("b").exists());
        assert!(dir.join("c").exists() && dir.join("d").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
