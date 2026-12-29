use super::*;

struct Repo(PathBuf);

impl Repo {
    fn new(text: Option<&str>) -> Self {
        let root = std::env::temp_dir().join(format!("orbit-proj-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        if let Some(text) = text {
            fs::create_dir_all(root.join(PROJECT_DIR)).unwrap();
            fs::write(file_path(&root), text).unwrap();
        }
        Self(root)
    }

    fn text(&self) -> String {
        fs::read_to_string(file_path(&self.0)).unwrap()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const FILE: &str = r#"# Team settings.
schema_version = 1

[[links]]
name = "Board" # the sprint board
url = "https://dev.azure.com/acme/Portal/_boards"

[[links]]
name = "Bad"
url = "file:///etc/passwd"

[azure_devops]
org = "acme"
project = "Portal"

[[link_rules]]
name = "Jira"
pattern = '\b(PORT-\d+)\b'
url = "https://acme.atlassian.net/browse/{1}"

[[link_rules]]
name = "Evil"
pattern = '(x)'
url = "https://{1}/steal"

[[vault_links]]
vault = "Work"
scope = "folder"
path = "Projects/Portal"

[[vault_links]]
vault = "Work"
scope = "file"
path = "../../.ssh/id_rsa"
"#;

#[test]
fn loading_from_a_subfolder_skips_hostile_entries_and_writes_nothing() {
    let repo = Repo::new(Some(FILE));
    let file = load(&repo.0.join("sub"));
    assert_eq!(file.root, repo.0);
    assert_eq!(file.error, None);
    assert_eq!(file.config.links.len(), 1);
    assert_eq!(file.config.link_rules.len(), 1);
    assert_eq!(file.config.vault_links.len(), 1);
    assert_eq!(file.config.azure_devops.org, "acme");
    assert_eq!(file.warnings.len(), 3, "{:?}", file.warnings);
    assert_eq!(repo.text(), FILE);
    assert!(!Repo::new(None).0.join(PROJECT_DIR).exists());
}

#[test]
fn edits_keep_comments() {
    let repo = Repo::new(Some(FILE));
    edit(
        &repo.0,
        &ProjectEdit::SaveLink {
            name: "Wiki".into(),
            url: "https://example.com/wiki".into(),
            replaces: None,
        },
    )
    .unwrap();
    edit(
        &repo.0,
        &ProjectEdit::RemoveLink {
            url: "file:///etc/passwd".into(),
        },
    )
    .unwrap();
    let text = repo.text();
    assert!(text.contains("# Team settings."), "{text}");
    assert!(text.contains("# the sprint board"), "{text}");
    assert!(!text.contains("/etc/passwd"));
    assert_eq!(load(&repo.0).config.links.len(), 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(file_path(&repo.0)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o644);
    }
}

#[test]
fn a_broken_or_newer_file_is_never_overwritten() {
    for text in [
        "schema_version = 2\n",
        "schema_version = 1\n[[links]\n",
        "name = 1\n",
    ] {
        let repo = Repo::new(Some(text));
        let file = load(&repo.0);
        assert!(file.error.is_some(), "{text}");
        assert!(!file.accepts_edits());
        let change = ProjectEdit::RemoveLink { url: "x".into() };
        assert!(edit(&repo.0, &change).is_err());
        assert_eq!(repo.text(), text);
    }
    let huge = Repo::new(Some(&format!(
        "schema_version = 1\n#{}",
        "a".repeat(MAX_FILE_BYTES as usize)
    )));
    assert!(load(&huge.0).error.is_some());
}

#[cfg(unix)]
#[test]
fn a_symlinked_file_is_refused() {
    let target = Repo::new(Some(FILE));
    let repo = Repo::new(None);
    std::os::unix::fs::symlink(target.0.join(PROJECT_DIR), repo.0.join(PROJECT_DIR)).unwrap();
    assert!(load(&repo.0).error.is_some());
    let change = ProjectEdit::RemoveLink {
        url: "https://dev.azure.com/acme/Portal/_boards".into(),
    };
    assert!(edit(&repo.0, &change).is_err());
    assert_eq!(target.text(), FILE);
}

#[test]
fn url_allowlist() {
    for ok in [
        "https://a.com",
        "http://localhost:3000/x",
        "obsidian://open?vault=W",
        "obsidian://search?q=x",
    ] {
        assert!(check_link_url(ok).is_ok(), "{ok}");
    }
    for bad in [
        "javascript:alert(1)",
        "file:///x",
        "vscode://x",
        "obsidian://new?file=x",
        "obsidian://openx",
        "https://",
        "https://a.com/ x",
    ] {
        assert!(check_link_url(bad).is_err(), "{bad}");
    }
}

#[test]
fn repository_links_win_over_local_duplicates() {
    let repo = [ProjectLink::new("Team", "https://a.com")];
    let local = [
        ProjectLink::new("Mine", "https://A.com"),
        ProjectLink::new("Other", "https://b.com"),
    ];
    let merged = merge_links(&repo, &local);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].link.name, "Team");
    assert!(merged[0].in_repository && !merged[1].in_repository);
}

#[test]
fn expanded_repo_link_rules_recheck_host_and_chars() {
    use crate::links::{LinkDetector, LinkTarget, WorkspaceLinkContext};

    let mut detector = LinkDetector::default();
    detector.set_repo_rules(&[
        LinkRuleConfig {
            name: "Jira".into(),
            pattern: r"\b(PORT-\d+)\b".into(),
            url: "https://acme.atlassian.net/browse/{1}".into(),
        },
        LinkRuleConfig {
            name: "HostInjection".into(),
            pattern: r"INJ:(\S+)".into(),
            url: "https://acme.atlassian.net{1}".into(),
        },
    ]);
    let ctx = WorkspaceLinkContext::default();
    let ok = detector.detect_in_line("See PORT-42 today", &ctx);
    assert_eq!(ok.len(), 1);
    assert_eq!(
        ok[0].target,
        LinkTarget::Url("https://acme.atlassian.net/browse/PORT-42".into())
    );

    // A capture that changes the authority (via `@evil.com` or `.evil.com`) is rejected.
    let bad = detector.detect_in_line("INJ:@evil.com/x INJ:.evil.com/x", &ctx);
    assert!(
        bad.iter()
            .all(|d| !matches!(&d.target, LinkTarget::Url(u) if u.contains("evil.com"))),
        "{bad:?}"
    );
}

#[test]
fn invalid_or_rejected_vault_links_restrict_vault_fallback() {
    // Missing file and valid web-links-only file do not restrict vaults.
    assert!(!load(&Repo::new(None).0).restricts_vaults());
    let links_only = Repo::new(Some(
        "schema_version = 1\n\n[[links]]\nname = \"Docs\"\nurl = \"https://example.com\"\n",
    ));
    assert!(!load(&links_only.0).restricts_vaults());

    // Broken TOML, missing/newer schema_version, and oversized files fail closed.
    for broken in [
        "schema_version = 2\n",
        "schema_version = 1\n[[vault_links]\n",
        "name = 1\n",
    ] {
        let repo = Repo::new(Some(broken));
        let file = load(&repo.0);
        assert!(file.error.is_some(), "{broken}");
        assert!(file.restricts_vaults(), "{broken}");
    }
    let huge = Repo::new(Some(&format!(
        "schema_version = 1\n#{}",
        "a".repeat(MAX_FILE_BYTES as usize)
    )));
    assert!(load(&huge.0).restricts_vaults());

    // A file whose vault_links are all rejected (or wrong TOML type) still fails closed.
    for rejected in [
        "schema_version = 1\n\n[[vault_links]]\nvault = \"Work\"\nscope = \"file\"\npath = \"../../etc/passwd\"\n",
        "schema_version = 1\n\nvault_links = \"not-a-table\"\n",
    ] {
        let repo = Repo::new(Some(rejected));
        let file = load(&repo.0);
        assert_eq!(file.error, None, "{rejected}");
        assert!(file.config.vault_links.is_empty(), "{rejected}");
        assert!(file.restricts_vaults(), "{rejected}");
    }

    // Removing the last valid vault link via UI edit clears the section.
    let single = Repo::new(Some(
        "schema_version = 1\n\n[[vault_links]]\nvault = \"Work\"\nscope = \"vault\"\n",
    ));
    let link = load(&single.0).config.vault_links[0].clone();
    assert!(load(&single.0).restricts_vaults());
    edit(&single.0, &ProjectEdit::RemoveVaultLink(link)).unwrap();
    assert!(!load(&single.0).restricts_vaults());

    #[cfg(unix)]
    {
        let target = Repo::new(Some(FILE));
        let repo = Repo::new(None);
        std::os::unix::fs::symlink(target.0.join(PROJECT_DIR), repo.0.join(PROJECT_DIR)).unwrap();
        assert!(load(&repo.0).restricts_vaults());
    }
}
