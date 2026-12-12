//! Histórico de comandos salvo por workspace, para o Ctrl+R lembrar abas já fechadas.
//!
//! Cada workspace tem um arquivo `history/<id>.json` na pasta de configuração com os comandos
//! das sessões que foram encerradas. As sessões abertas continuam vindo dos próprios blocos.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{CommandBlock, WorkspaceId};

/// Execuções guardadas por workspace; as mais antigas saem primeiro.
pub const MAX_RECORDS: usize = 2_000;

const HISTORY_DIR_NAME: &str = "history";

/// Uma execução de comando.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRecord {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub at: DateTime<Utc>,
}

impl HistoryRecord {
    /// `None` para comando vazio.
    pub fn from_block(block: &CommandBlock) -> Option<Self> {
        if block.command.trim().is_empty() {
            return None;
        }
        Some(Self {
            command: block.command.trim().to_string(),
            cwd: block.cwd.clone(),
            exit_code: block.exit_code,
            at: block.started_at,
        })
    }
}

/// `<config>/history/<workspace>.json`.
pub fn history_path(config_dir: &Path, workspace: WorkspaceId) -> PathBuf {
    config_dir
        .join(HISTORY_DIR_NAME)
        .join(format!("{workspace}.json"))
}

/// Junta as execuções novas às salvas, sem repetir a mesma execução (comando e horário),
/// em ordem cronológica e limitadas às `MAX_RECORDS` mais recentes.
pub fn merge(
    existing: Vec<HistoryRecord>,
    new: impl IntoIterator<Item = HistoryRecord>,
) -> Vec<HistoryRecord> {
    let mut all = existing;
    all.extend(new);
    all.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.command.cmp(&b.command)));
    all.dedup_by(|a, b| a.at == b.at && a.command == b.command);
    if all.len() > MAX_RECORDS {
        all.drain(..all.len() - MAX_RECORDS);
    }
    all
}

/// Lê o histórico salvo. Arquivo ausente ou corrompido vira histórico vazio.
pub fn load(path: &Path) -> Vec<HistoryRecord> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Acrescenta execuções ao arquivo (escrita atômica por arquivo temporário).
pub fn append(path: &Path, new: impl IntoIterator<Item = HistoryRecord>) -> io::Result<()> {
    let mut new = new.into_iter().peekable();
    if new.peek().is_none() {
        return Ok(());
    }
    let merged = merge(load(path), new);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string(&merged).map_err(io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

/// Apaga o histórico de um workspace removido.
pub fn remove(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn record(command: &str, secs: i64) -> HistoryRecord {
        HistoryRecord {
            command: command.to_string(),
            cwd: Some("/tmp".to_string()),
            exit_code: Some(0),
            at: Utc.timestamp_opt(1_700_000_000 + secs, 0).unwrap(),
        }
    }

    fn block(command: &str) -> CommandBlock {
        let mut b = CommandBlock::new(command.to_string());
        b.cwd = Some("/srv".to_string());
        b.exit_code = Some(2);
        b
    }

    #[test]
    fn skips_blank_commands_and_trims() {
        assert!(HistoryRecord::from_block(&block("")).is_none());
        assert!(HistoryRecord::from_block(&block("   ")).is_none());
        let r = HistoryRecord::from_block(&block("cargo test  ")).unwrap();
        assert_eq!(r.command, "cargo test");
        assert_eq!(r.cwd.as_deref(), Some("/srv"));
        assert_eq!(r.exit_code, Some(2));
    }

    #[test]
    fn merge_dedupes_same_run_sorts_and_caps() {
        let merged = merge(
            vec![record("b", 2), record("a", 1)],
            vec![record("a", 1), record("a", 3)],
        );
        let cmds: Vec<_> = merged.iter().map(|r| (r.command.as_str(), r.at)).collect();
        assert_eq!(cmds.len(), 3);
        assert_eq!(merged[0], record("a", 1));
        assert_eq!(merged[2], record("a", 3));

        let many: Vec<_> = (0..(MAX_RECORDS as i64 + 10))
            .map(|i| record("x", i))
            .collect();
        let capped = merge(Vec::new(), many);
        assert_eq!(capped.len(), MAX_RECORDS);
        assert_eq!(capped[0], record("x", 10));
    }

    #[test]
    fn append_and_load_round_trip_per_workspace() {
        let dir = std::env::temp_dir().join(format!("orbit-history-{}", uuid::Uuid::new_v4()));
        let ws_a = uuid::Uuid::new_v4();
        let ws_b = uuid::Uuid::new_v4();
        let path_a = history_path(&dir, ws_a);
        let path_b = history_path(&dir, ws_b);

        assert!(load(&path_a).is_empty());
        append(&path_a, vec![record("make", 1)]).unwrap();
        append(&path_a, vec![record("make", 1), record("ls", 2)]).unwrap();
        append(&path_b, Vec::new()).unwrap();
        assert_eq!(load(&path_a), vec![record("make", 1), record("ls", 2)]);
        assert!(!path_b.exists());

        fs::write(&path_b, "{not json").unwrap();
        assert!(load(&path_b).is_empty());
        append(&path_b, vec![record("pwd", 5)]).unwrap();
        assert_eq!(load(&path_b), vec![record("pwd", 5)]);

        remove(&path_a);
        assert!(load(&path_a).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
