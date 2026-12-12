//! Launch arguments that let an agent tab pick its conversation back up after Orbit restarts.
//!
//! Each agent tab already has a stable UUID ([`crate::SessionId`]) that survives restarts in
//! the persisted session. For CLIs that accept a caller-chosen conversation id, Orbit hands
//! that UUID to the CLI when the tab is created, and on the next launch asks the CLI to resume
//! the same conversation if the CLI wrote a transcript for it.
//!
//! Supported today:
//! - Claude Code: `--session-id <uuid>` on first launch, `--resume <uuid>` once its transcript
//!   (`<config>/projects/<project>/<uuid>.jsonl`) exists.
//!
//! Other CLIs start fresh, as before.

use std::path::{Path, PathBuf};

use directories::BaseDirs;
use uuid::Uuid;

use crate::agent::AgentKind;

/// How an agent tab is being launched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    /// A brand-new tab created by the user or the orchestrator.
    New,
    /// A tab restored from the previous run of Orbit.
    Restore,
}

/// Arguments to pass to the agent CLI for the tab `session_id`.
///
/// Only touches the file system for restores of CLIs that support resuming.
pub fn launch_args(kind: AgentKind, session_id: Uuid, mode: LaunchMode) -> Vec<String> {
    match kind {
        AgentKind::Claude => {
            let resume = mode == LaunchMode::Restore
                && claude_config_dir()
                    .is_some_and(|dir| claude_transcript_exists(&dir, session_id));
            claude_args(session_id, resume)
        }
        AgentKind::Codex | AgentKind::Gemini | AgentKind::Agy => Vec::new(),
    }
}

/// Whether the CLI for `kind` can resume a conversation Orbit started.
pub fn supports_resume(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Claude)
}

/// Claude Code arguments: resume the conversation when its transcript exists, otherwise start
/// a new conversation that carries the tab's id so a later restart can find it.
pub fn claude_args(session_id: Uuid, transcript_exists: bool) -> Vec<String> {
    let flag = if transcript_exists {
        "--resume"
    } else {
        "--session-id"
    };
    vec![flag.to_string(), session_id.to_string()]
}

/// Claude Code's configuration directory: `CLAUDE_CONFIG_DIR` when set, else `~/.claude`.
pub fn claude_config_dir() -> Option<PathBuf> {
    let from_env = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let home = BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf());
    resolve_claude_config_dir(from_env.as_deref(), home.as_deref())
}

fn resolve_claude_config_dir(from_env: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    match from_env {
        Some(dir) if !dir.as_os_str().is_empty() => Some(dir.to_path_buf()),
        _ => home.map(|home| home.join(".claude")),
    }
}

/// Whether Claude Code saved a transcript for `session_id` under any project in `config_dir`.
///
/// Claude Code names project folders after an encoded form of the working directory, which
/// varies between versions and platforms, so every project folder is checked instead.
pub fn claude_transcript_exists(config_dir: &Path, session_id: Uuid) -> bool {
    let file_name = format!("{session_id}.jsonl");
    let Ok(projects) = std::fs::read_dir(config_dir.join("projects")) else {
        return false;
    };
    projects
        .flatten()
        .any(|project| project.path().join(&file_name).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orbit-agent-resume-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn claude_starts_with_the_tab_id_and_resumes_it_later() {
        let id = Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
        assert_eq!(
            claude_args(id, false),
            vec!["--session-id", "550e8400-e29b-41d4-a716-446655440000"]
        );
        assert_eq!(
            claude_args(id, true),
            vec!["--resume", "550e8400-e29b-41d4-a716-446655440000"]
        );
    }

    #[test]
    fn new_claude_tabs_never_resume() {
        let id = Uuid::new_v4();
        assert_eq!(
            launch_args(AgentKind::Claude, id, LaunchMode::New),
            claude_args(id, false)
        );
    }

    #[test]
    fn other_agents_start_fresh() {
        let id = Uuid::new_v4();
        for kind in [AgentKind::Codex, AgentKind::Gemini, AgentKind::Agy] {
            assert!(launch_args(kind, id, LaunchMode::Restore).is_empty());
            assert!(launch_args(kind, id, LaunchMode::New).is_empty());
            assert!(!supports_resume(kind));
        }
        assert!(supports_resume(AgentKind::Claude));
    }

    #[test]
    fn finds_transcript_in_any_project_folder() {
        let config = temp_dir("transcript");
        let id = Uuid::new_v4();
        assert!(!claude_transcript_exists(&config, id));

        let project = config.join("projects").join("-home-user-repo");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{}.jsonl", Uuid::new_v4())), "{}\n").unwrap();
        assert!(!claude_transcript_exists(&config, id));

        std::fs::write(project.join(format!("{id}.jsonl")), "{}\n").unwrap();
        assert!(claude_transcript_exists(&config, id));

        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn config_dir_prefers_env_then_home() {
        let home = Path::new("/home/ana");
        assert_eq!(
            resolve_claude_config_dir(Some(Path::new("/opt/claude")), Some(home)),
            Some(PathBuf::from("/opt/claude"))
        );
        assert_eq!(
            resolve_claude_config_dir(Some(Path::new("")), Some(home)),
            Some(home.join(".claude"))
        );
        assert_eq!(
            resolve_claude_config_dir(None, Some(home)),
            Some(home.join(".claude"))
        );
        assert_eq!(resolve_claude_config_dir(None, None), None);
    }
}
