//! Layered Obsidian vault links: a whole vault, one folder or one file.
//!
//! A [`VaultLink`] names a configured vault (by its folder name) and a path inside it, so it can
//! be committed to a repository and resolved on each computer. [`resolve`] turns the links of a
//! project into the concrete paths ([`VaultAccess`]) that AI tools may see.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::notes::vault_paths_equal;

/// Longest vault-relative path accepted in a link.
pub const MAX_VAULT_PATH_LEN: usize = 512;
/// Most vault links one project may declare.
pub const MAX_VAULT_LINKS: usize = 32;

/// Folder name of a configured vault. Never a path.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VaultName(String);

impl VaultName {
    pub fn new(name: &str) -> Result<Self, String> {
        let name = name.trim();
        if name.is_empty() || name.len() > 128 {
            return Err("the vault name must have between 1 and 128 bytes".to_string());
        }
        if name.starts_with('.') || name.chars().any(|c| c.is_control() || "/\\:".contains(c)) {
            return Err(format!("\"{name}\" is not a vault folder name"));
        }
        Ok(Self(name.to_string()))
    }

    /// Name of the vault stored at `root`.
    pub fn of(root: &Path) -> Option<Self> {
        Self::new(root.file_name()?.to_str()?).ok()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Path inside a vault, `/`-separated, without `..`, hidden segments or drive prefixes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VaultRelPath(String);

impl VaultRelPath {
    pub fn new(path: &str) -> Result<Self, String> {
        if path.is_empty() || path.len() > MAX_VAULT_PATH_LEN {
            return Err(format!(
                "the path must have between 1 and {MAX_VAULT_PATH_LEN} bytes"
            ));
        }
        if path.starts_with('/') || path.starts_with('~') {
            return Err(format!("\"{path}\" must be relative to the vault"));
        }
        if path
            .chars()
            .any(|c| c.is_control() || c == '\\' || c == ':')
        {
            return Err(format!("\"{path}\" has a character that is not allowed"));
        }
        let path = path.trim_end_matches('/');
        if path
            .split('/')
            .any(|s| s.is_empty() || s.starts_with('.') || s.trim() != s)
        {
            return Err(format!("\"{path}\" has a segment that is not allowed"));
        }
        Ok(Self(path.to_string()))
    }

    /// `full` relative to the vault `root`, when it is inside it.
    pub fn within(root: &Path, full: &Path) -> Result<Self, String> {
        let rel = full
            .strip_prefix(root)
            .map_err(|_| "the path is outside the vault".to_string())?;
        let parts: Vec<&str> = rel.iter().filter_map(|c| c.to_str()).collect();
        if parts.len() != rel.iter().count() {
            return Err("the path is not valid UTF-8".to_string());
        }
        Self::new(&parts.join("/"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn join_onto(&self, root: &Path) -> PathBuf {
        self.0.split('/').fold(root.to_path_buf(), |p, s| p.join(s))
    }
}

/// What a link covers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum VaultTarget {
    Vault,
    Folder(VaultRelPath),
    File(VaultRelPath),
}

/// A vault, folder or file linked to a project.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "RawVaultLink", into = "RawVaultLink")]
pub struct VaultLink {
    pub vault: VaultName,
    pub target: VaultTarget,
}

/// On-disk form of a [`VaultLink`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RawVaultLink {
    pub vault: String,
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl TryFrom<RawVaultLink> for VaultLink {
    type Error = String;

    fn try_from(raw: RawVaultLink) -> Result<Self, String> {
        let vault = VaultName::new(&raw.vault)?;
        let path = |scope: &str| {
            let p = raw
                .path
                .as_deref()
                .ok_or_else(|| format!("a {scope} link needs a path"))?;
            VaultRelPath::new(p)
        };
        let target = match raw.scope.as_str() {
            "vault" if raw.path.is_none() => VaultTarget::Vault,
            "vault" => return Err("a vault link must not have a path".to_string()),
            "folder" => VaultTarget::Folder(path("folder")?),
            "file" => VaultTarget::File(path("file")?),
            other => return Err(format!("unknown scope \"{other}\"")),
        };
        Ok(Self { vault, target })
    }
}

impl From<VaultLink> for RawVaultLink {
    fn from(link: VaultLink) -> Self {
        let scope = link.scope().to_string();
        let path = link.path().map(str::to_string);
        Self {
            vault: link.vault.0,
            scope,
            path,
        }
    }
}

impl VaultLink {
    pub fn scope(&self) -> &'static str {
        match self.target {
            VaultTarget::Vault => "vault",
            VaultTarget::Folder(_) => "folder",
            VaultTarget::File(_) => "file",
        }
    }

    pub fn path(&self) -> Option<&str> {
        match &self.target {
            VaultTarget::Vault => None,
            VaultTarget::Folder(p) | VaultTarget::File(p) => Some(p.as_str()),
        }
    }

    /// Whether everything `other` gives is already given by `self`.
    pub fn covers(&self, other: &VaultLink) -> bool {
        if self.vault != other.vault || self == other {
            return false;
        }
        match (&self.target, other.path()) {
            (VaultTarget::Vault, Some(_)) => true,
            (VaultTarget::Folder(dir), Some(path)) => path
                .strip_prefix(dir.as_str())
                .is_some_and(|rest| rest.starts_with('/')),
            _ => false,
        }
    }
}

impl fmt::Display for VaultLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.path() {
            Some(path) => write!(f, "{}/{path}", self.vault.as_str()),
            None => f.write_str(self.vault.as_str()),
        }
    }
}

/// Paths a project exposes to AI tools. All are canonical and exist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VaultAccess {
    /// Whole vaults.
    pub vaults: Vec<PathBuf>,
    /// Single folders.
    pub folders: Vec<PathBuf>,
    /// Single files.
    pub files: Vec<PathBuf>,
}

impl VaultAccess {
    pub fn whole_vaults(vaults: Vec<PathBuf>) -> Self {
        Self {
            vaults,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.vaults.is_empty() && self.folders.is_empty() && self.files.is_empty()
    }

    /// Whole vaults and folders: the directories a CLI may be given.
    pub fn dirs(&self) -> impl Iterator<Item = &PathBuf> {
        self.vaults.iter().chain(&self.folders)
    }

    /// Whether `path` (canonical) is inside the linked content.
    pub fn allows(&self, path: &Path) -> bool {
        self.dirs().any(|d| path.starts_with(d))
            || self.files.iter().any(|f| vault_paths_equal(f, path))
    }
}

/// Where a link was declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkOrigin {
    /// Kept in the local state of this computer.
    Local,
    /// Committed in `.orbit/project.toml`.
    Repository,
}

/// What became of a declared link on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkStatus {
    Linked,
    /// Already covered by a wider link.
    Included,
    /// Declared by the repository and not yet approved here.
    Pending,
    /// The vault or the path does not exist, or leaves the vault.
    NotFound,
    /// Several configured vaults have this name and none was chosen.
    Ambiguous,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkState {
    pub link: VaultLink,
    pub origin: LinkOrigin,
    pub status: LinkStatus,
}

/// Approval given on this computer to a vault link declared by a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultApproval {
    pub repo_root: PathBuf,
    #[serde(flatten)]
    pub link: RawVaultLinkKey,
}

/// [`VaultLink`] as stored inside an approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawVaultLinkKey {
    pub link: VaultLink,
}

impl VaultApproval {
    pub fn new(repo_root: &Path, link: VaultLink) -> Self {
        Self {
            repo_root: repo_root.to_path_buf(),
            link: RawVaultLinkKey { link },
        }
    }

    fn matches(&self, repo_root: &Path, link: &VaultLink) -> bool {
        vault_paths_equal(&self.repo_root, repo_root) && self.link.link == *link
    }
}

/// Everything needed to turn declared links into paths.
#[derive(Debug, Clone, Default)]
pub struct VaultLinkSet<'a> {
    /// Vaults configured on this computer.
    pub configured: &'a [PathBuf],
    /// Whole vaults linked by path (the format used before layered links).
    pub whole: &'a [PathBuf],
    pub local: &'a [VaultLink],
    pub repository: &'a [VaultLink],
    pub repo_root: Option<&'a Path>,
    pub approvals: &'a [VaultApproval],
    /// Vault chosen for a name that several configured vaults share.
    pub choices: Option<&'a BTreeMap<String, PathBuf>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolution {
    pub access: VaultAccess,
    pub states: Vec<LinkState>,
}

impl Resolution {
    /// Whether the project declares anything, approved or not. A project that does must never
    /// fall back to "every configured vault".
    pub fn declares_links(&self) -> bool {
        !self.states.is_empty() || !self.access.is_empty()
    }
}

/// The configured vault called `name`.
fn find_vault<'a>(set: &VaultLinkSet<'a>, name: &VaultName) -> Result<&'a PathBuf, LinkStatus> {
    if let Some(chosen) = set.choices.and_then(|c| c.get(name.as_str())) {
        if let Some(found) = set
            .configured
            .iter()
            .chain(set.whole)
            .find(|v| vault_paths_equal(v, chosen))
        {
            return Ok(found);
        }
    }
    let mut matches: Vec<&'a PathBuf> = Vec::new();
    for vault in set.configured.iter().chain(set.whole) {
        let same = VaultName::of(vault).as_ref() == Some(name);
        if same && !matches.iter().any(|m| vault_paths_equal(m, vault)) {
            matches.push(vault);
        }
    }
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(LinkStatus::NotFound),
        _ => Err(LinkStatus::Ambiguous),
    }
}

/// Canonical path of `link` inside the vault at `root`, checked for containment and type, so a
/// symlink cannot point a link outside its vault.
pub fn resolve_target(root: &Path, target: &VaultTarget) -> Option<PathBuf> {
    let root = dunce::canonicalize(root).ok().filter(|r| r.is_dir())?;
    let rel = match target {
        VaultTarget::Vault => return Some(root),
        VaultTarget::Folder(rel) | VaultTarget::File(rel) => rel,
    };
    let full = dunce::canonicalize(rel.join_onto(&root)).ok()?;
    // Also re-checks the resolved path: a symlink may lead to a hidden folder of the vault.
    VaultRelPath::within(&root, &full).ok()?;
    let right_kind = match target {
        VaultTarget::Folder(_) => full.is_dir(),
        _ => full.is_file(),
    };
    right_kind.then_some(full)
}

/// Resolve the declared links of a project on this computer.
pub fn resolve(set: &VaultLinkSet<'_>) -> Resolution {
    let mut out = Resolution::default();
    // (link, origin, canonical path) of everything that may be exposed.
    let mut ready: Vec<(VaultLink, LinkOrigin, PathBuf)> = Vec::new();

    for vault in set.whole {
        let (Some(name), Some(path)) = (
            VaultName::of(vault),
            resolve_target(vault, &VaultTarget::Vault),
        ) else {
            // A hidden or unusual folder name cannot be named in a link but stays usable.
            if let Some(path) = resolve_target(vault, &VaultTarget::Vault) {
                out.access.vaults.push(path);
            }
            continue;
        };
        let link = VaultLink {
            vault: name,
            target: VaultTarget::Vault,
        };
        ready.push((link, LinkOrigin::Local, path));
    }

    let declared = set
        .local
        .iter()
        .map(|l| (l, LinkOrigin::Local))
        .chain(set.repository.iter().map(|l| (l, LinkOrigin::Repository)));
    for (link, origin) in declared {
        let approved = origin == LinkOrigin::Local
            || set
                .repo_root
                .is_some_and(|root| set.approvals.iter().any(|a| a.matches(root, link)));
        let status = if !approved {
            Err(LinkStatus::Pending)
        } else {
            find_vault(set, &link.vault)
                .and_then(|root| resolve_target(root, &link.target).ok_or(LinkStatus::NotFound))
        };
        match status {
            Ok(path) => ready.push((link.clone(), origin, path)),
            Err(status) => out.states.push(LinkState {
                link: link.clone(),
                origin,
                status,
            }),
        }
    }

    for (i, (link, origin, path)) in ready.iter().enumerate() {
        // Covered by a wider link of the same vault, or a repeat of an earlier one.
        let included = ready.iter().enumerate().any(|(j, (other, _, other_path))| {
            (other.covers(link) && path.starts_with(other_path)) || (j < i && other_path == path)
        });
        out.states.push(LinkState {
            link: link.clone(),
            origin: *origin,
            status: if included {
                LinkStatus::Included
            } else {
                LinkStatus::Linked
            },
        });
        if included {
            continue;
        }
        let list = match link.target {
            VaultTarget::Vault => &mut out.access.vaults,
            VaultTarget::Folder(_) => &mut out.access.folders,
            VaultTarget::File(_) => &mut out.access.files,
        };
        list.push(path.clone());
    }
    out
}

#[cfg(test)]
#[path = "vault_links/tests.rs"]
mod tests;
