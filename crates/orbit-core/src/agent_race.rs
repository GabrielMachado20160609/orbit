//! A mesma tarefa para vários agentes, cada um numa worktree, para comparar os resultados.
//!
//! Todos partem do mesmo commit. O Orbit guarda uma foto de cada worktree
//! ([`crate::request_undo`]) antes de o agente começar e a cada comparação, então o resultado
//! de um agente não depende da branch, de commits nem de a worktree ainda existir.
//!
//! Trazer um resultado para o projeto muda só os arquivos, como um desfazer, e pode ser
//! desfeito. Fechar um agente apaga a worktree dele depois de guardar os arquivos dela; a
//! branch só sai se não tiver commits.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::agent::AgentKind;
use crate::agent_worktree::{self, AgentIsolation};
use crate::git::{FileDiff, GitError};
use crate::git_history;
use crate::i18n::tr;
use crate::request_undo::{self, FileChange, Plan, PlanFile, Snapshot, UndoError, UndoRepo};
use crate::storage::atomic_write_private;
use crate::worktree_close::{self, BranchFate};
use crate::worktree_setup;

/// Quantos agentes recebem a mesma tarefa.
pub const MIN_RUNNERS: usize = 2;
pub const MAX_RUNNERS: usize = 5;
/// Por quanto tempo os resultados ficam guardados depois que as worktrees saem.
pub const KEEP_DAYS: i64 = 7;

const FILE: &str = "agent-races.json";

/// Um agente da comparação.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Runner {
    pub id: Uuid,
    pub agent: AgentKind,
    /// Aba dele, depois de aberta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Uuid>,
    pub isolation: AgentIsolation,
    pub start_dir: PathBuf,
    /// A worktree antes de o agente começar.
    pub start: Snapshot,
    /// A worktree na última vez em que o Orbit olhou.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Snapshot>,
    /// A worktree já saiu.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// Uma tarefa enviada a vários agentes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Race {
    pub id: Uuid,
    pub task: String,
    pub created: DateTime<Utc>,
    /// Raiz do projeto, para onde o resultado escolhido vai.
    pub root: PathBuf,
    #[serde(deserialize_with = "known_runners")]
    pub runners: Vec<Runner>,
    /// O agente cujo resultado foi trazido por último.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<Uuid>,
}

/// Ignora agentes que o Orbit não oferece mais (ex.: `"Gemini"`) sem perder o arquivo todo.
fn known_runners<'de, D>(deserializer: D) -> std::result::Result<Vec<Runner>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut raw: Vec<serde_json::Value> = Vec::deserialize(deserializer)?;
    raw.retain(|r| {
        r.get("agent")
            .and_then(|a| a.as_str())
            .is_none_or(|a| AgentKind::from_id(a).is_some())
    });
    raw.into_iter()
        .map(|r| serde_json::from_value(r).map_err(serde::de::Error::custom))
        .collect()
}

impl Race {
    pub fn runner(&self, id: Uuid) -> Option<&Runner> {
        self.runners.iter().find(|r| r.id == id)
    }

    /// Nome de cada agente na tela: a CLI, com número quando ela aparece mais de uma vez.
    pub fn name(&self, id: Uuid) -> String {
        let Some(runner) = self.runner(id) else {
            return String::new();
        };
        let same: Vec<_> = self
            .runners
            .iter()
            .filter(|r| r.agent == runner.agent)
            .collect();
        let title = runner.agent.tab_title();
        match same.iter().position(|r| r.id == id) {
            Some(at) if same.len() > 1 => format!("{title} {}", at + 1),
            _ => title.to_string(),
        }
    }

    fn expired(&self, now: DateTime<Utc>) -> bool {
        self.runners.iter().all(|r| r.removed) && now - self.created > Duration::days(KEEP_DAYS)
    }
}

/// O que um agente mudou até agora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub runner: Uuid,
    pub files: Vec<FileChange>,
}

impl Standing {
    pub fn added(&self) -> usize {
        self.files.iter().map(|f| f.added).sum()
    }

    pub fn removed(&self) -> usize {
        self.files.iter().map(|f| f.removed).sum()
    }
}

/// O que sobrou depois de fechar um agente.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dropped {
    /// A branch ficou, porque o agente fez commits nela.
    pub kept_branch: Option<String>,
}

type Result<T> = std::result::Result<T, UndoError>;

/// As comparações guardadas em `config_dir`.
#[derive(Debug, Clone, Default)]
pub struct Races {
    config_dir: PathBuf,
}

/// Quem muda o arquivo das comparações lê, muda e grava de uma vez.
fn hold() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn failed(text: &str) -> UndoError {
    UndoError::Git(GitError::Failed(text.to_string()))
}

fn canonical(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

impl Races {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            config_dir: config_dir.to_path_buf(),
        }
    }

    fn read(&self) -> Vec<Race> {
        let mut races: Vec<Race> = std::fs::read(self.config_dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        races.retain(|r| !r.runners.is_empty());
        races
    }

    fn write(&self, races: &[Race]) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(races).map_err(|e| UndoError::Io(e.to_string()))?;
        atomic_write_private(&self.config_dir.join(FILE), &bytes)?;
        Ok(())
    }

    /// As do repositório em `root`, da mais nova à mais antiga.
    pub fn list(&self, root: &Path) -> Vec<Race> {
        let mut races = self.read();
        let root = canonical(root);
        races.retain(|r| r.root == root && !r.expired(Utc::now()));
        races.sort_by_key(|r| std::cmp::Reverse(r.created));
        races
    }

    /// Abas dos agentes que ainda têm worktree, de todos os projetos.
    pub fn sessions(&self) -> HashSet<Uuid> {
        let races = self.read();
        let runners = races.iter().flat_map(|r| &r.runners);
        runners
            .filter(|r| !r.removed)
            .filter_map(|r| r.session)
            .collect()
    }

    fn update(&self, id: Uuid, change: impl FnOnce(&mut Race)) -> Result<Race> {
        let _held = hold();
        let mut races = self.read();
        let race = races
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or(UndoError::NotFound)?;
        change(race);
        let race = race.clone();
        self.write(&races)?;
        Ok(race)
    }

    fn update_runner(&self, race: Uuid, id: Uuid, change: impl FnOnce(&mut Runner)) -> Result<()> {
        self.update(race, |race| {
            if let Some(runner) = race.runners.iter_mut().find(|r| r.id == id) {
                change(runner);
            }
        })
        .map(|_| ())
    }

    fn snapshots(&self, root: &Path) -> Result<UndoRepo> {
        UndoRepo::open(&request_undo::undo_dir(&self.config_dir), root)
    }

    /// Cria uma worktree por agente e fotografa cada uma. Se uma falhar, as já criadas saem.
    /// Devolve também quantos arquivos locais ([`worktree_setup::copy_files`]) foram junto.
    pub fn create(
        &self,
        cwd: &Path,
        agents: &[AgentKind],
        task: &str,
        copy: &str,
    ) -> Result<(Race, usize)> {
        if !(MIN_RUNNERS..=MAX_RUNNERS).contains(&agents.len()) || task.trim().is_empty() {
            return Err(failed(tr("Escolha de 2 a 5 agentes e escreva a tarefa")));
        }
        let mut runners = Vec::new();
        let mut copied = 0;
        let made = agents.iter().try_for_each(|kind| -> Result<()> {
            let suffix = agent_worktree::random_suffix();
            let begun = agent_worktree::prepare(cwd, *kind, &suffix)?;
            let iso = begun.isolation;
            let files = worktree_setup::copy_files(&iso.repo_root, &iso.worktree, copy);
            copied = copied.max(files.len());
            // Na lista antes da foto: se ela falhar, a worktree sai com as outras.
            runners.push(Runner {
                id: Uuid::new_v4(),
                agent: *kind,
                session: None,
                start_dir: begun.start_dir,
                start: Snapshot {
                    tree: String::new(),
                    at: Utc::now(),
                    head: git_history::branch_tip(&iso.repo_root, &iso.branch),
                    branch: None,
                    large: Default::default(),
                },
                result: None,
                removed: false,
                isolation: iso,
            });
            let runner = runners.last_mut().expect("acabou de entrar");
            let iso = &runner.isolation;
            let shots = self.snapshots(&iso.repo_root)?.beside(&iso.worktree);
            runner.start = shots.capture()?;
            Ok(())
        });
        let saved = made.and_then(|()| {
            let race = Race {
                id: Uuid::new_v4(),
                task: task.trim().to_string(),
                created: Utc::now(),
                root: canonical(&runners[0].isolation.repo_root),
                runners: runners.clone(),
                chosen: None,
            };
            let _held = hold();
            let mut races = self.read();
            races.retain(|r| !r.expired(Utc::now()));
            races.push(race.clone());
            self.write(&races)?;
            self.release_old(&race.root, &races);
            Ok(race)
        });
        if saved.is_err() {
            for runner in &runners {
                // Recém-criada e sem agente dentro: nada a perder.
                let _ = remove_worktree(&runner.isolation, runner.start.head.as_ref());
            }
        }
        saved.map(|race| (race, copied))
    }

    /// Solta as fotos das comparações que já saíram da lista.
    fn release_old(&self, root: &Path, races: &[Race]) {
        let trees: BTreeSet<String> = races
            .iter()
            .filter(|r| r.root == root)
            .flat_map(|r| &r.runners)
            .flat_map(|r| [Some(&r.start), r.result.as_ref()])
            .flatten()
            .map(|s| s.tree.clone())
            .collect();
        if let Ok(repo) = self.snapshots(root) {
            let _ = repo.keep_only(&trees);
        }
    }

    /// Liga um agente à aba em que ele abriu.
    pub fn opened(&self, race: Uuid, runner: Uuid, session: Uuid) -> Result<()> {
        self.update_runner(race, runner, |r| r.session = Some(session))
    }

    /// Fotografa as worktrees que ainda existem e compara cada uma com o começo.
    pub fn refresh(&self, id: Uuid) -> Result<(Race, Vec<Standing>)> {
        let race = self.get(id)?;
        let repo = self.snapshots(&race.root)?;
        for runner in race.runners.iter().filter(|r| !r.removed) {
            self.look(&race, runner, &repo)?;
        }
        let race = self.get(id)?;
        let standings = race
            .runners
            .iter()
            .map(|r| {
                Ok(Standing {
                    runner: r.id,
                    files: match &r.result {
                        Some(result) => repo.compare(&r.start, result)?,
                        None => Vec::new(),
                    },
                })
            })
            .collect::<Result<_>>()?;
        Ok((race, standings))
    }

    /// Guarda como a worktree está agora. Uma que foi apagada por fora fica com a última foto.
    fn look(&self, race: &Race, runner: &Runner, repo: &UndoRepo) -> Result<()> {
        if !runner.isolation.worktree.join(".git").exists() {
            return self.update_runner(race.id, runner.id, |r| r.removed = true);
        }
        let now = repo.beside(&runner.isolation.worktree).capture()?;
        self.update_runner(race.id, runner.id, |r| r.result = Some(now))
    }

    fn get(&self, id: Uuid) -> Result<Race> {
        let races = self.read();
        races
            .into_iter()
            .find(|r| r.id == id)
            .ok_or(UndoError::NotFound)
    }

    pub fn file_diff(&self, race: &Race, runner: Uuid, path: &str) -> Result<FileDiff> {
        let runner = race.runner(runner).ok_or(UndoError::NotFound)?;
        let result = runner.result.as_ref().ok_or(UndoError::NotFound)?;
        self.snapshots(&race.root)?
            .file_diff(&runner.start, result, path)
    }

    /// A diferença que um arquivo de [`Races::plan`] faz no projeto.
    pub fn preview(&self, race: &Race, file: &PlanFile) -> Result<FileDiff> {
        self.snapshots(&race.root)?.preview(file)
    }

    /// O que muda no projeto ao trazer o resultado de `runner`. Não muda nada.
    pub fn plan(&self, id: Uuid, runner: Uuid) -> Result<Plan> {
        let race = self.get(id)?;
        let repo = self.snapshots(&race.root)?;
        if let Some(r) = race.runner(runner).filter(|r| !r.removed) {
            self.look(&race, r, &repo)?;
        }
        let race = self.get(id)?;
        let r = race.runner(runner).ok_or(UndoError::NotFound)?;
        let result = r.result.as_ref().ok_or(UndoError::NotFound)?;
        repo.plan_carry(
            r.session.unwrap_or(r.id),
            &race.name(runner),
            &race.task,
            &r.start,
            result,
        )
    }

    /// Traz para o projeto o que `plan` mostrou.
    pub fn bring(&self, id: Uuid, runner: Uuid, plan: &Plan) -> Result<request_undo::Report> {
        let race = self.get(id)?;
        let paths = plan.files.iter().map(|f| f.path.clone()).collect();
        let report = self.snapshots(&race.root)?.undo(plan, &paths)?;
        if report.done > 0 || plan.files.is_empty() {
            self.update(id, |r| r.chosen = Some(runner))?;
        }
        Ok(report)
    }

    /// Apaga a worktree de um agente, já com a aba dele fechada. Os arquivos ficam guardados
    /// antes, e sem isso nada é apagado.
    pub fn drop_runner(&self, id: Uuid, runner: Uuid) -> Result<Dropped> {
        let race = self.get(id)?;
        let r = race.runner(runner).ok_or(UndoError::NotFound)?;
        if r.removed {
            return Ok(Dropped::default());
        }
        let repo = self.snapshots(&race.root)?;
        self.look(&race, r, &repo)?;
        let iso = &r.isolation;
        let dropped = remove_worktree(iso, r.start.head.as_ref())?;
        repo.beside(&iso.worktree).forget_index();
        self.update_runner(id, runner, |r| r.removed = true)?;
        Ok(dropped)
    }
}

/// Tira a worktree e, se o agente não fez commits, a branch. `start` é o commit de partida.
fn remove_worktree(iso: &AgentIsolation, start: Option<&String>) -> Result<Dropped> {
    let root = &iso.repo_root;
    // Só sai a que ainda está no commit de onde o agente partiu.
    let tip = git_history::branch_tip(root, &iso.branch);
    let fate = match &tip {
        None => BranchFate::NoBranch,
        Some(_) if tip.as_ref() == start => BranchFate::Deleted,
        Some(_) => BranchFate::Kept,
    };
    if iso.worktree.join(".git").exists() {
        let path = canonical(&iso.worktree);
        let work = worktree_close::read(root)?
            .works
            .into_iter()
            .find(|w| canonical(&w.path) == path)
            .ok_or(UndoError::NotFound)?;
        // O agente pode ter trocado de branch: a que sai é a que o Orbit criou.
        let own = work.branch.as_ref() == Some(&iso.branch);
        let now = if own { fate } else { BranchFate::NoBranch };
        worktree_close::finish(root, &work, now, true)?;
        if own {
            return Ok(Dropped {
                kept_branch: (fate == BranchFate::Kept).then(|| iso.branch.clone()),
            });
        }
    }
    let gone = fate == BranchFate::NoBranch
        || (fate == BranchFate::Deleted
            && git_history::delete_branch(root, &iso.branch, true).is_ok());
    Ok(Dropped {
        kept_branch: (!gone).then(|| iso.branch.clone()),
    })
}

#[cfg(test)]
mod tests;
