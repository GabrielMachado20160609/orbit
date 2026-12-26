//! Launch arguments that let an agent tab pick its conversation back up after Orbit restarts.
//!
//! Each agent tab already has a stable UUID ([`crate::SessionId`]) that survives restarts in
//! the persisted session. Claude Code, GitHub Copilot and Qwen Code accept a caller-chosen conversation id,
//! so Orbit hands them that UUID when the tab is created. The other CLIs pick their own id; Orbit finds it out
//! while the tab runs and keeps it in [`crate::Session::conversation`]. The same field is set
//! when Claude Code moves to another conversation (`/clear`, `/resume`) and when the user opens
//! an old conversation ([`crate::agent_conversations`]).
//!
//! On the next launch Orbit asks the CLI to resume that conversation, if it still exists:
//! - Claude Code: `--resume <id>` (`--session-id <tab>` starts a new one).
//! - Codex: `codex resume <id>`.
//! - Gemini: `--resume <id>`.
//! - Antigravity: `--conversation <id>`.
//! - GitHub Copilot: `--resume <id>` (`--session-id <tab>` starts a new one).
//! - OpenCode: `--session <id>`, checked first by [`crate::opencode_hooks::can_resume`].
//! - Qwen Code: `--resume <id>` (`--session-id <tab>` starts a new one).

use std::path::{Path, PathBuf};

use directories::BaseDirs;
use uuid::Uuid;

use crate::agent::AgentKind;
use crate::agent_conversations::{self, Sources};

/// How an agent tab is being launched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    /// A brand-new tab created by the user or the orchestrator.
    New,
    /// A tab restored from the previous run of Orbit.
    Restore,
}

/// Arguments to pass to the agent CLI for the tab `session_id`, whose CLI conversation is
/// `conversation` when Orbit knows one other than the tab id.
///
/// `env` are the variables of the session, which may move Claude's configuration directory.
/// Only touches the file system for restores.
pub fn launch_args(
    kind: AgentKind,
    session_id: Uuid,
    mode: LaunchMode,
    conversation: Option<&str>,
    env: &[(String, String)],
) -> Vec<String> {
    let sources = || Sources {
        claude: claude_config_dir_in(env),
        codex: crate::codex_usage::codex_home(),
        gemini: agent_conversations::gemini_dir(),
        agy: crate::agent_costs::agy_config_dir(),
        copilot: agent_conversations::copilot_home(),
        qwen: agent_conversations::qwen_home(),
        ..Sources::default()
    };
    launch_args_in(kind, session_id, mode, conversation, sources)
}

fn launch_args_in(
    kind: AgentKind,
    session_id: Uuid,
    mode: LaunchMode,
    conversation: Option<&str>,
    sources: impl FnOnce() -> Sources,
) -> Vec<String> {
    let tab = session_id.to_string();
    if mode == LaunchMode::Restore {
        let sources = sources();
        // The tab id is the fallback where it is a real conversation of the CLI.
        let tab_id = takes_tab_id(kind).then_some(tab.as_str());
        let found = conversation
            .into_iter()
            .chain(tab_id)
            .find(|id| agent_conversations::exists(&sources, kind, id));
        if let Some(id) = found {
            return resume_args(kind, id);
        }
    }
    if takes_tab_id(kind) {
        vec!["--session-id".to_string(), tab]
    } else {
        Vec::new()
    }
}

/// Whether a new conversation can be given the tab's UUID (`--session-id`).
pub fn takes_tab_id(kind: AgentKind) -> bool {
    matches!(
        kind,
        AgentKind::Claude | AgentKind::Copilot | AgentKind::Qwen
    )
}

/// Arguments that make the CLI continue the conversation `id`. They come first on the command
/// line: for Codex, `resume` is a subcommand.
pub fn resume_args(kind: AgentKind, id: &str) -> Vec<String> {
    let flag = match kind {
        AgentKind::Claude | AgentKind::Gemini | AgentKind::Copilot | AgentKind::Qwen => "--resume",
        AgentKind::Codex => "resume",
        AgentKind::Agy => "--conversation",
        AgentKind::OpenCode => "--session",
    };
    vec![flag.to_string(), id.to_string()]
}

/// Extra CLI arguments that expose the project's reference vaults to the agent. Only Claude
/// Code supports them: `--add-dir` per vault and, for a new conversation, a compact
/// `--append-system-prompt` with the notes context (kept short for the Windows command line).
pub fn vault_launch_args(
    kind: AgentKind,
    vaults: &[PathBuf],
    context: Option<&str>,
    mode: LaunchMode,
) -> Vec<String> {
    if kind != AgentKind::Claude || vaults.is_empty() {
        return Vec::new();
    }
    let mut args = Vec::new();
    for vault in vaults {
        args.push("--add-dir".to_string());
        args.push(vault.to_string_lossy().into_owned());
    }
    if mode == LaunchMode::New {
        if let Some(ctx) = context.map(str::trim).filter(|c| !c.is_empty()) {
            args.push("--append-system-prompt".to_string());
            args.push(ctx.to_string());
        }
    }
    args
}

/// Environment exported to agent tabs: `ORBIT_PROJECT_VAULTS` with the vault paths joined by
/// the OS path-list separator. Empty when no vault is mapped.
pub fn vault_env(vaults: &[PathBuf]) -> Vec<(String, String)> {
    if vaults.is_empty() {
        return Vec::new();
    }
    match std::env::join_paths(vaults) {
        Ok(joined) => vec![(
            "ORBIT_PROJECT_VAULTS".to_string(),
            joined.to_string_lossy().into_owned(),
        )],
        Err(_) => Vec::new(),
    }
}

/// Claude Code's configuration directory: `CLAUDE_CONFIG_DIR` when set, else `~/.claude`.
pub fn claude_config_dir() -> Option<PathBuf> {
    let from_env = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let home = BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf());
    resolve_claude_config_dir(from_env.as_deref(), home.as_deref())
}

/// `CLAUDE_CONFIG_DIR` set by the session variables, if any.
pub fn claude_dir_from_env(env: &[(String, String)]) -> Option<PathBuf> {
    env.iter()
        .rev()
        .find(|(k, v)| k.eq_ignore_ascii_case("CLAUDE_CONFIG_DIR") && !v.is_empty())
        .map(|(_, v)| PathBuf::from(v))
}

/// [`claude_config_dir`] as seen by a session that gets `env`.
pub fn claude_config_dir_in(env: &[(String, String)]) -> Option<PathBuf> {
    claude_dir_from_env(env).or_else(claude_config_dir)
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

    const TAB: &str = "550e8400-e29b-41d4-a716-446655440000";
    const OTHER: &str = "11111111-2222-4333-8444-555555555555";

    fn claude_with(ids: &[&str]) -> (PathBuf, Sources) {
        let config = temp_dir("launch");
        let project = config.join("projects").join("-tmp-demo");
        std::fs::create_dir_all(&project).unwrap();
        for id in ids {
            std::fs::write(project.join(format!("{id}.jsonl")), "{}\n").unwrap();
        }
        let sources = Sources {
            claude: Some(config.clone()),
            ..Sources::default()
        };
        (config, sources)
    }

    #[test]
    fn claude_starts_with_the_tab_id_and_resumes_it_later() {
        let tab = Uuid::parse_str(TAB).unwrap();
        let (empty, none) = claude_with(&[]);
        let (config, one) = claude_with(&[TAB]);
        let claude = AgentKind::Claude;
        let run =
            |mode, sources: &Sources| launch_args_in(claude, tab, mode, None, || sources.clone());
        assert_eq!(run(LaunchMode::New, &one), ["--session-id", TAB]);
        assert_eq!(run(LaunchMode::Restore, &none), ["--session-id", TAB]);
        assert_eq!(run(LaunchMode::Restore, &one), ["--resume", TAB]);
        let _ = std::fs::remove_dir_all(&empty);
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn claude_follows_the_tab_to_another_conversation() {
        let tab = Uuid::parse_str(TAB).unwrap();
        let (config, both) = claude_with(&[TAB, OTHER]);
        let (config2, only_tab) = claude_with(&[TAB]);
        let run = |sources: &Sources| {
            launch_args_in(
                AgentKind::Claude,
                tab,
                LaunchMode::Restore,
                Some(OTHER),
                || sources.clone(),
            )
        };
        assert_eq!(run(&both), ["--resume", OTHER]);
        // A conversa nova sumiu (ou nunca teve pedido): volta à da aba.
        assert_eq!(run(&only_tab), ["--resume", TAB]);
        let _ = std::fs::remove_dir_all(&config);
        let _ = std::fs::remove_dir_all(&config2);
    }

    #[test]
    fn other_agents_resume_only_a_conversation_that_exists() {
        let tab = Uuid::parse_str(TAB).unwrap();
        let home = temp_dir("codex");
        let day = home.join("sessions/2026/12/20");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(
            day.join(format!("rollout-2026-12-20T10-00-00-{OTHER}.jsonl")),
            "{}\n",
        )
        .unwrap();
        let sources = Sources {
            codex: Some(home.clone()),
            ..Sources::default()
        };
        let run = |mode, id| launch_args_in(AgentKind::Codex, tab, mode, id, || sources.clone());
        assert_eq!(run(LaunchMode::Restore, Some(OTHER)), ["resume", OTHER]);
        assert!(run(LaunchMode::Restore, Some(TAB)).is_empty());
        assert!(run(LaunchMode::Restore, None).is_empty());
        assert!(run(LaunchMode::New, Some(OTHER)).is_empty());
        assert_eq!(resume_args(AgentKind::Gemini, "x"), ["--resume", "x"]);
        assert_eq!(resume_args(AgentKind::Agy, "x"), ["--conversation", "x"]);
        assert_eq!(resume_args(AgentKind::OpenCode, "x"), ["--session", "x"]);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn copilot_starts_with_the_tab_id_and_resumes_it_later() {
        let tab = Uuid::parse_str(TAB).unwrap();
        let home = temp_dir("copilot");
        let sources = Sources {
            copilot: Some(home.clone()),
            ..Sources::default()
        };
        let run = |mode| launch_args_in(AgentKind::Copilot, tab, mode, None, || sources.clone());
        assert_eq!(run(LaunchMode::New), ["--session-id", TAB]);
        assert_eq!(run(LaunchMode::Restore), ["--session-id", TAB]);
        let session = home.join("session-state").join(TAB);
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(session.join("events.jsonl"), "{}\n").unwrap();
        assert_eq!(run(LaunchMode::Restore), ["--resume", TAB]);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn qwen_starts_with_the_tab_id_and_resumes_it_later() {
        let tab = Uuid::parse_str(TAB).unwrap();
        let home = temp_dir("qwen");
        let sources = Sources {
            qwen: Some(home.clone()),
            ..Sources::default()
        };
        let run = |mode| launch_args_in(AgentKind::Qwen, tab, mode, None, || sources.clone());
        assert_eq!(run(LaunchMode::New), ["--session-id", TAB]);
        assert_eq!(run(LaunchMode::Restore), ["--session-id", TAB]);
        let chats = home.join("projects").join("-tmp-demo").join("chats");
        std::fs::create_dir_all(&chats).unwrap();
        std::fs::write(chats.join(format!("{TAB}.jsonl")), "{}\n").unwrap();
        assert_eq!(run(LaunchMode::Restore), ["--resume", TAB]);
        let _ = std::fs::remove_dir_all(&home);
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
        let env = [("CLAUDE_CONFIG_DIR".to_string(), "/opt/pessoal".to_string())];
        assert_eq!(
            claude_config_dir_in(&env),
            Some(PathBuf::from("/opt/pessoal"))
        );
        assert_eq!(claude_dir_from_env(&[]), None);
    }

    #[test]
    fn vault_args_only_for_claude_with_vaults() {
        let vaults = vec![PathBuf::from("/v/a"), PathBuf::from("/v/b")];
        assert!(
            vault_launch_args(AgentKind::Codex, &vaults, Some("x"), LaunchMode::New).is_empty()
        );
        assert!(vault_launch_args(AgentKind::Claude, &[], Some("x"), LaunchMode::New).is_empty());
        assert_eq!(
            vault_launch_args(AgentKind::Claude, &vaults, Some(" ctx "), LaunchMode::New),
            vec![
                "--add-dir",
                "/v/a",
                "--add-dir",
                "/v/b",
                "--append-system-prompt",
                "ctx"
            ]
        );
    }

    #[test]
    fn vault_args_skip_system_prompt_on_restore_or_empty_context() {
        let vaults = vec![PathBuf::from("/v/a")];
        let restore =
            vault_launch_args(AgentKind::Claude, &vaults, Some("ctx"), LaunchMode::Restore);
        assert_eq!(restore, vec!["--add-dir", "/v/a"]);
        let empty = vault_launch_args(AgentKind::Claude, &vaults, Some("  "), LaunchMode::New);
        assert_eq!(empty, vec!["--add-dir", "/v/a"]);
    }

    #[test]
    fn vault_env_joins_paths_with_os_separator() {
        assert!(vault_env(&[]).is_empty());
        let vaults = vec![PathBuf::from("/v/a"), PathBuf::from("/v/b")];
        let env = vault_env(&vaults);
        assert_eq!(env.len(), 1);
        assert_eq!(env[0].0, "ORBIT_PROJECT_VAULTS");
        let split: Vec<PathBuf> = std::env::split_paths(&env[0].1).collect();
        assert_eq!(split, vaults);
    }
}
