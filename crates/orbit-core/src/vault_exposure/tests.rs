use super::*;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("orbit-exposure-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dunce::canonicalize(dir).unwrap())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn file_only(tmp: &Temp) -> VaultScope {
    let vault = tmp.0.join("vault/secret-folder");
    std::fs::create_dir_all(&vault).unwrap();
    let file = vault.join("one note.md");
    std::fs::write(&file, "hello").unwrap();
    VaultScope {
        access: VaultAccess {
            files: vec![file],
            ..VaultAccess::default()
        },
        config_dir: tmp.0.join("config"),
        workspace_id: Uuid::new_v4(),
    }
}

const KINDS: [AgentKind; 6] = [
    AgentKind::Claude,
    AgentKind::Codex,
    AgentKind::Copilot,
    AgentKind::OpenCode,
    AgentKind::Qwen,
    AgentKind::Agy,
];

#[test]
fn a_file_link_never_exposes_its_folder_or_vault() {
    let tmp = Temp::new();
    let scope = file_only(&tmp);
    let folder = tmp.0.join("vault/secret-folder");
    for kind in KINDS {
        for mode in [LaunchMode::New, LaunchMode::Restore] {
            let exposure = scope.expose(kind, Some("ctx"), mode, None);
            for path in [folder.clone(), tmp.0.join("vault")] {
                let path = path.to_string_lossy().into_owned();
                assert!(!exposure.args.contains(&path), "{kind:?}: {exposure:?}");
                let glob = format!("{path}/*");
                assert!(
                    !format!("{:?}", exposure.opencode).contains(&glob),
                    "{kind:?}"
                );
            }
        }
    }
}

#[test]
fn claude_reads_the_file_and_cannot_edit_it() {
    let tmp = Temp::new();
    let scope = file_only(&tmp);
    let exposure = scope.expose(AgentKind::Claude, Some("ctx"), LaunchMode::New, None);
    let rule = claude_rule_path(&scope.access.files[0]);
    let permissions = &exposure.claude_settings.as_ref().unwrap()["permissions"];
    assert_eq!(permissions["allow"][0], format!("Read({rule})"));
    assert_eq!(permissions["deny"][0], format!("Edit({rule})"));
    assert_eq!(exposure.args, ["--append-system-prompt", "ctx"]);

    let mut args = vec!["--settings".to_string(), r#"{"hooks":{}}"#.to_string()];
    exposure.apply_args(&mut args);
    assert_eq!(args.iter().filter(|a| *a == "--settings").count(), 1);
    let merged: Value = serde_json::from_str(&args[1]).unwrap();
    assert!(merged["hooks"].is_object() && merged["permissions"]["deny"].is_array());
}

#[test]
fn codex_never_gets_add_dir() {
    let access = VaultAccess::whole_vaults(vec![PathBuf::from("/v/a")]);
    let exposure = vault_exposure(&ExposureRequest {
        kind: AgentKind::Codex,
        access: &access,
        staged: None,
        context: Some("say \"hi\"\nnow"),
        mode: LaunchMode::New,
        headless_access: None,
        opencode_line: None,
        codex_has_instructions: false,
    });
    assert_eq!(exposure.args[0], "-c");
    assert!(exposure.args[1].starts_with("developer_instructions="));
    assert_eq!(exposure.env[0].0, "ORBIT_PROJECT_VAULTS");
    assert!(!exposure.args.iter().any(|a| a == "--add-dir"));

    // Existing user developer_instructions are never overwritten.
    let existing = vault_exposure(&ExposureRequest {
        kind: AgentKind::Codex,
        access: &access,
        staged: None,
        context: Some("ctx"),
        mode: LaunchMode::New,
        headless_access: None,
        opencode_line: None,
        codex_has_instructions: true,
    });
    assert!(existing.args.is_empty());
}

#[test]
fn copilot_skips_agent_config_dirs_and_headless_edit() {
    let tmp = Temp::new();
    let safe_dir = tmp.0.join("safe");
    let risky_dir = tmp.0.join("risky");
    std::fs::create_dir_all(&safe_dir).unwrap();
    std::fs::create_dir_all(risky_dir.join(".github")).unwrap();
    let note = safe_dir.join("note.md");
    std::fs::write(&note, "hi").unwrap();
    let scope = VaultScope {
        access: VaultAccess {
            vaults: vec![safe_dir.clone()],
            folders: vec![risky_dir.clone()],
            files: vec![note],
        },
        config_dir: tmp.0.join("config"),
        workspace_id: Uuid::new_v4(),
    };

    let tab = scope.expose(AgentKind::Copilot, Some("ctx"), LaunchMode::New, None);
    assert!(tab.args.contains(&safe_dir.to_string_lossy().into_owned()));
    assert!(!tab.args.contains(&risky_dir.to_string_lossy().into_owned()));
    assert!(tab.args.iter().filter(|a| *a == "--add-dir").count() == 2);

    // Headless Edit gets no `--add-dir` at all.
    let headless_edit = scope.expose_headless(AgentKind::Copilot, HeadlessAccess::Edit, None);
    assert!(headless_edit.args.is_empty());

    // Headless ReadOnly still gets `--add-dir` for safe dirs.
    let headless_ro = scope.expose_headless(AgentKind::Copilot, HeadlessAccess::ReadOnly, None);
    assert!(headless_ro
        .args
        .contains(&safe_dir.to_string_lossy().into_owned()));
}

#[test]
fn qwen_agy_and_custom_agent_exposure() {
    let tmp = Temp::new();
    let scope = file_only(&tmp);

    let qwen_new = scope.expose(AgentKind::Qwen, Some("ctx"), LaunchMode::New, None);
    assert!(qwen_new.args.contains(&"--include-directories".to_string()));
    assert!(qwen_new
        .args
        .contains(&"--append-system-prompt".to_string()));
    let qwen_restore = scope.expose(AgentKind::Qwen, Some("ctx"), LaunchMode::Restore, None);
    assert!(!qwen_restore
        .args
        .contains(&"--append-system-prompt".to_string()));

    let agy = scope.expose(AgentKind::Agy, Some("ctx"), LaunchMode::New, None);
    assert!(agy.args.contains(&"--add-dir".to_string()));
    let index = staging_dir(&scope.config_dir, scope.workspace_id).join(INDEX_FILE);
    let index_text = std::fs::read_to_string(index).unwrap();
    assert!(index_text.contains("not a set of instructions"));
    assert!(index_text.contains("ctx"));

    let custom = scope.custom_agent_env();
    assert_eq!(custom.len(), 1);
    assert_eq!(custom[0].0, "ORBIT_PROJECT_VAULT_FILES");
}

#[test]
fn copies_avoid_collisions_and_prune_orphans() {
    let tmp = Temp::new();
    let a = tmp.0.join("v1/AGENTS.md");
    let b = tmp.0.join("v2/AGENTS.md");
    std::fs::create_dir_all(a.parent().unwrap()).unwrap();
    std::fs::create_dir_all(b.parent().unwrap()).unwrap();
    std::fs::write(&a, "one").unwrap();
    std::fs::write(&b, "two").unwrap();
    let config_dir = tmp.0.join("config");
    let live = Uuid::new_v4();
    let orphan = Uuid::new_v4();
    let access = VaultAccess {
        files: vec![a, b],
        ..VaultAccess::default()
    };
    let staged = stage(&config_dir, live, &access, None).unwrap();
    assert_eq!(staged.copies.len(), 2);
    assert_ne!(staged.copies[0].1, staged.copies[1].1);
    assert!(staged
        .copies
        .iter()
        .all(|(_, c)| c.file_name().unwrap() != "AGENTS.md"));
    stage(&config_dir, orphan, &access, None).unwrap();
    assert!(staging_dir(&config_dir, orphan).is_dir());
    prune_orphans(&config_dir, &[live]);
    assert!(!staging_dir(&config_dir, orphan).exists());
    assert!(staging_dir(&config_dir, live).is_dir());
}

#[cfg(unix)]
#[test]
fn env_skips_only_unjoinable_path() {
    let access = VaultAccess::whole_vaults(vec![
        PathBuf::from("/v/good"),
        PathBuf::from("/v/bad:colon"),
    ]);
    let env = VaultScope {
        access,
        ..VaultScope::default()
    }
    .custom_agent_env();
    assert_eq!(env, vec![("ORBIT_PROJECT_VAULTS".into(), "/v/good".into())]);
}

#[test]
fn copies_are_private_and_pruned() {
    let tmp = Temp::new();
    let scope = file_only(&tmp);
    let staged = stage(&scope.config_dir, scope.workspace_id, &scope.access, None).unwrap();
    let copy = staged.copies[0].1.clone();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "hello");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&staged.dir), 0o700);
        assert_eq!(mode(&copy), 0o600);
    }
    let other = staged.dir.join("mine.txt");
    std::fs::write(&other, "keep").unwrap();
    prune_workspace(
        &scope.config_dir,
        scope.workspace_id,
        &VaultAccess::default(),
    );
    assert!(!copy.exists() && other.exists());
}

#[cfg(unix)]
#[test]
fn a_symlinked_staging_folder_is_refused() {
    let tmp = Temp::new();
    let scope = file_only(&tmp);
    let elsewhere = tmp.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(&scope.config_dir).unwrap();
    std::os::unix::fs::symlink(&elsewhere, scope.config_dir.join(STAGING_DIR)).unwrap();
    assert!(stage(&scope.config_dir, scope.workspace_id, &scope.access, None).is_err());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[test]
fn opencode_configuration_is_merged_per_line() {
    let access = VaultAccess::whole_vaults(vec![PathBuf::from("/v/a")]);
    let mut request = ExposureRequest {
        kind: AgentKind::OpenCode,
        access: &access,
        staged: None,
        context: None,
        mode: LaunchMode::New,
        headless_access: None,
        opencode_line: Some(Line::V1),
        codex_has_instructions: false,
    };
    let mut env = vec![(
        opencode_hooks::CONFIG_ENV.to_string(),
        r#"{"plugin":["p"]}"#.to_string(),
    )];
    vault_exposure(&request).apply_env(&mut env);
    let config: Value = serde_json::from_str(&env[0].1).unwrap();
    assert_eq!(config["plugin"][0], "p");
    assert_eq!(config["permission"]["edit"]["/v/a/*"], "deny");
    request.opencode_line = Some(Line::V2);
    let config = vault_exposure(&request).opencode.unwrap();
    assert_eq!(config["permissions"][1]["effect"], "deny");
    request.opencode_line = None;
    let unknown = vault_exposure(&request).opencode.unwrap();
    assert!(unknown.get("permission").is_none() && unknown.get("permissions").is_none());
}
