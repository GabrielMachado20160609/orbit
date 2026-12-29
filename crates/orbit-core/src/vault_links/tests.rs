use super::*;
use std::fs;

struct Vault(PathBuf);

impl Vault {
    fn new(tag: &str, name: &str) -> Self {
        let base = std::env::temp_dir().join(format!("orbit-vl-{tag}-{}", uuid::Uuid::new_v4()));
        let root = base.join(name);
        fs::create_dir_all(root.join("Projects/Portal")).unwrap();
        fs::write(root.join("Projects/Portal/Plan.md"), "# Plan").unwrap();
        fs::write(root.join("Top.md"), "# Top").unwrap();
        Self(dunce::canonicalize(root).unwrap())
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn link(vault: &str, scope: &str, path: Option<&str>) -> Result<VaultLink, String> {
    VaultLink::try_from(RawVaultLink {
        vault: vault.into(),
        scope: scope.into(),
        path: path.map(Into::into),
    })
}

#[test]
fn hostile_paths_and_scopes_are_rejected() {
    for path in [
        "",
        "/etc/passwd",
        "~/x",
        "../x",
        "a/../b",
        "a\\b",
        "C:/x",
        "a//b",
        ".obsidian/x",
        "a/.git",
    ] {
        assert!(link("Work", "file", Some(path)).is_err(), "{path:?}");
    }
    assert!(link("Work", "vault", Some("a")).is_err());
    assert!(link("Work", "folder", None).is_err());
    assert!(link("Work", "tree", Some("a")).is_err());
    assert!(link("../Work", "vault", None).is_err());
}

#[test]
fn repository_links_wait_for_approval_on_this_computer() {
    let vault = Vault::new("approve", "Work");
    let configured = [vault.0.clone()];
    let repository = [link("Work", "folder", Some("Projects/Portal")).unwrap()];
    let repo = Path::new("/repo/a");
    let mut set = VaultLinkSet {
        configured: &configured,
        repository: &repository,
        repo_root: Some(repo),
        ..VaultLinkSet::default()
    };
    let out = resolve(&set);
    assert!(out.access.is_empty());
    assert!(out.declares_links());
    assert_eq!(out.states[0].status, LinkStatus::Pending);

    let approvals = [VaultApproval::new(repo, repository[0].clone())];
    set.approvals = &approvals;
    assert_eq!(
        resolve(&set).access.folders,
        [vault.0.join("Projects/Portal")]
    );

    // The same repository content somewhere else asks again.
    set.repo_root = Some(Path::new("/repo/b"));
    assert!(resolve(&set).access.is_empty());
}

#[test]
fn wider_links_include_narrower_ones() {
    let vault = Vault::new("cover", "Work");
    let configured = [vault.0.clone()];
    let local = [
        link("Work", "file", Some("Projects/Portal/Plan.md")).unwrap(),
        link("Work", "folder", Some("Projects")).unwrap(),
        link("Work", "file", Some("Top.md")).unwrap(),
    ];
    let out = resolve(&VaultLinkSet {
        configured: &configured,
        local: &local,
        ..VaultLinkSet::default()
    });
    assert_eq!(out.access.folders, [vault.0.join("Projects")]);
    assert_eq!(out.access.files, [vault.0.join("Top.md")]);
    assert!(out.access.vaults.is_empty());
    assert_eq!(out.states[0].status, LinkStatus::Included);
}

#[test]
fn a_name_shared_by_two_vaults_needs_a_choice() {
    let a = Vault::new("dup-a", "Work");
    let b = Vault::new("dup-b", "Work");
    let configured = [a.0.clone(), b.0.clone()];
    let local = [link("Work", "vault", None).unwrap()];
    let mut set = VaultLinkSet {
        configured: &configured,
        local: &local,
        ..VaultLinkSet::default()
    };
    assert_eq!(resolve(&set).states[0].status, LinkStatus::Ambiguous);
    let choices = BTreeMap::from([("Work".to_string(), b.0.clone())]);
    set.choices = Some(&choices);
    assert_eq!(resolve(&set).access.vaults, std::slice::from_ref(&b.0));
}

#[cfg(unix)]
#[test]
fn a_symlink_cannot_leave_the_vault() {
    let vault = Vault::new("escape", "Work");
    let outside = Vault::new("outside", "Secret");
    std::os::unix::fs::symlink(&outside.0, vault.0.join("Out")).unwrap();
    std::os::unix::fs::symlink(outside.0.join("Top.md"), vault.0.join("Leak.md")).unwrap();
    for target in [
        link("Work", "folder", Some("Out")).unwrap(),
        link("Work", "file", Some("Leak.md")).unwrap(),
        link("Work", "file", Some("Out/Top.md")).unwrap(),
    ] {
        assert_eq!(resolve_target(&vault.0, &target.target), None, "{target}");
    }
}
