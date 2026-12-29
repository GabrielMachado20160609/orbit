//! Committable project settings: `.orbit/project.toml` at the root of a repository.
//!
//! The file comes from whoever wrote the repository, so it is untrusted input. It can only add
//! links, the Azure DevOps organization, link rules and *proposed* vault links. Nothing in it
//! runs a command, sets a variable or exposes a vault without approval on this computer.
//! Reading never writes. Writing keeps comments and never replaces a file it cannot fully read.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use toml_edit::{value, ArrayOfTables, DocumentMut, Item, Table};

use crate::links::{AzureDevOpsConfig, LinkRuleConfig, ProjectLink};
use crate::vault_links::{RawVaultLink, VaultLink, MAX_VAULT_LINKS};

pub const PROJECT_DIR: &str = ".orbit";
pub const PROJECT_FILE: &str = "project.toml";
pub const SCHEMA_VERSION: i64 = 1;
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
pub const MAX_LINKS: usize = 100;
pub const MAX_RULES: usize = 32;
pub const MAX_URL_LEN: usize = 2048;
pub const MAX_PATTERN_LEN: usize = 256;

/// What the repository declares, after validation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoConfig {
    pub links: Vec<ProjectLink>,
    pub azure_devops: AzureDevOpsConfig,
    pub link_rules: Vec<LinkRuleConfig>,
    pub vault_links: Vec<VaultLink>,
}

/// Result of reading the project file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectFile {
    /// Folder that holds (or would hold) `.orbit/`.
    pub root: PathBuf,
    /// Whether `root` is a git repository; only then is the file created by an edit.
    pub in_git: bool,
    pub exists: bool,
    pub config: RepoConfig,
    /// True when the file contains a `vault_links` key (even if every entry was skipped or had
    /// the wrong TOML type).
    pub vault_links_declared: bool,
    /// Entries that were skipped.
    pub warnings: Vec<String>,
    /// Why the file as a whole cannot be used. It is then never written.
    pub error: Option<String>,
}

impl ProjectFile {
    /// Whether edits made in the interface go to the repository file.
    pub fn accepts_edits(&self) -> bool {
        self.error.is_none() && (self.in_git || self.exists)
    }

    /// Whether this project file disables the "fall back to every configured vault" behavior.
    ///
    /// Fails closed whenever the file could not be loaded (invalid TOML, symlink, newer
    /// `schema_version`, oversized/unreadable file) or declares a `vault_links` section (even if
    /// all entries were rejected). A valid file with no `vault_links` section does not restrict
    /// vaults.
    pub fn restricts_vaults(&self) -> bool {
        self.error.is_some() || self.vault_links_declared || !self.config.vault_links.is_empty()
    }
}

/// One change to the project file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectEdit {
    /// Add a link, or rename and re-point the one whose URL is `replaces`.
    SaveLink {
        name: String,
        url: String,
        replaces: Option<String>,
    },
    RemoveLink {
        url: String,
    },
    SetAzureDevOps(AzureDevOpsConfig),
    AddVaultLink(VaultLink),
    RemoveVaultLink(VaultLink),
}

/// The nearest ancestor of `folder` with `.git`, else `folder` itself.
pub fn project_root(folder: &Path) -> (PathBuf, bool) {
    match folder.ancestors().find(|a| a.join(".git").exists()) {
        Some(root) => (root.to_path_buf(), true),
        None => (folder.to_path_buf(), false),
    }
}

pub fn file_path(root: &Path) -> PathBuf {
    root.join(PROJECT_DIR).join(PROJECT_FILE)
}

/// Last modification time of `.orbit/project.toml` for `folder`, when present and not a symlink.
pub fn file_mtime(folder: &Path) -> Option<std::time::SystemTime> {
    let (root, _) = project_root(folder);
    refuse_symlinks(&root).ok()?;
    fs::metadata(file_path(&root)).ok()?.modified().ok()
}

/// Web URLs, plus the two Obsidian actions that only show something.
pub fn check_link_url(url: &str) -> Result<(), String> {
    if url.len() > MAX_URL_LEN {
        return Err("the URL is too long".to_string());
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("the URL has spaces or control characters".to_string());
    }
    let lower = url.to_ascii_lowercase();
    let web = ["https://", "http://"].iter().any(|scheme| {
        lower
            .strip_prefix(scheme)
            .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
    });
    let obsidian = ["obsidian://open", "obsidian://search"]
        .iter()
        .any(|action| {
            lower
                .strip_prefix(action)
                .is_some_and(|rest| rest.starts_with('?') || rest.is_empty())
        });
    if web || obsidian {
        Ok(())
    } else {
        Err("only http, https and obsidian://open or obsidian://search are allowed".to_string())
    }
}

/// A rule pattern that compiles within a size limit and a template with a fixed web host.
pub fn check_link_rule(rule: &LinkRuleConfig) -> Result<(), String> {
    if rule.name.trim().is_empty() {
        return Err("a rule needs a name".to_string());
    }
    if rule.pattern.len() > MAX_PATTERN_LEN {
        return Err("the pattern is too long".to_string());
    }
    regex::RegexBuilder::new(&rule.pattern)
        .size_limit(1 << 16)
        .build()
        .map_err(|_| "the pattern is not a valid or small enough expression".to_string())?;
    check_link_url(&rule.url)?;
    let host = url_authority(&rule.url);
    if !is_http_url(&rule.url) || host.is_empty() || host.contains(['{', '}', '@']) {
        return Err("a rule URL needs a literal http or https host".to_string());
    }
    Ok(())
}

/// Recheck a repository link rule URL after placeholders are expanded so captures cannot inject
/// spaces, control characters, another scheme, userinfo, or a different host.
pub fn check_expanded_rule_url(template: &str, expanded: &str) -> Result<(), String> {
    check_link_url(expanded)?;
    if !is_http_url(expanded) {
        return Err("expanded rule URL must stay http or https".to_string());
    }
    let expected_host = url_authority(template);
    let actual_host = url_authority(expanded);
    if actual_host.is_empty()
        || actual_host.contains('@')
        || !actual_host.eq_ignore_ascii_case(expected_host)
    {
        return Err("expanded rule URL changed host".to_string());
    }
    Ok(())
}

fn is_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn url_authority(url: &str) -> &str {
    url.split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .unwrap_or_default()
}

/// `.orbit` or the file being a symlink could redirect reads and writes anywhere.
fn refuse_symlinks(root: &Path) -> Result<(), String> {
    for path in [root.join(PROJECT_DIR), file_path(root)] {
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{} is a symbolic link", path.display()));
        }
    }
    Ok(())
}

/// Text of the file, `None` when there is none.
fn read_text(root: &Path) -> Result<Option<String>, String> {
    refuse_symlinks(root)?;
    let path = file_path(root);
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "the file must be a regular file of at most {MAX_FILE_BYTES} bytes"
        ));
    }
    fs::read_to_string(&path)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn parse_document(text: &str) -> Result<DocumentMut, String> {
    let doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    match doc.get("schema_version").and_then(Item::as_integer) {
        Some(SCHEMA_VERSION) => Ok(doc),
        Some(v) if v > SCHEMA_VERSION => Err(format!(
            "schema_version {v} is newer than this Orbit understands ({SCHEMA_VERSION})"
        )),
        _ => Err(format!("schema_version = {SCHEMA_VERSION} is required")),
    }
}

/// Every `[[name]]` entry as string fields.
fn entries<'a>(doc: &'a DocumentMut, name: &str) -> impl Iterator<Item = &'a Table> {
    doc.get(name)
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flat_map(ArrayOfTables::iter)
}

fn text<'a>(table: &'a Table, key: &str) -> Option<&'a str> {
    table.get(key).and_then(Item::as_str)
}

fn parse_config(doc: &DocumentMut, warnings: &mut Vec<String>) -> RepoConfig {
    let mut config = RepoConfig::default();
    for entry in entries(doc, "links") {
        let name = text(entry, "name").unwrap_or_default().trim();
        let url = text(entry, "url").unwrap_or_default().trim();
        if config.links.len() == MAX_LINKS {
            warnings.push(format!("only the first {MAX_LINKS} links are used"));
            break;
        }
        match check_link_url(url) {
            Ok(()) if !name.is_empty() => config.links.push(ProjectLink::new(name, url)),
            Ok(()) => warnings.push("a link without a name was skipped".to_string()),
            Err(e) => warnings.push(format!("link \"{name}\" was skipped: {e}")),
        }
    }
    if let Some(azure) = doc.get("azure_devops").and_then(Item::as_table_like) {
        let get = |key| {
            azure
                .get(key)
                .and_then(Item::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let azure = AzureDevOpsConfig {
            org: get("org"),
            project: get("project"),
        }
        .sanitized();
        let plain = |s: &str| s.len() <= 128 && !s.contains(['/', '\\', '?', '#', '@', ':']);
        if plain(&azure.org) && plain(&azure.project) {
            config.azure_devops = azure;
        } else {
            warnings.push("azure_devops was skipped: org and project are plain names".to_string());
        }
    }
    for entry in entries(doc, "link_rules") {
        if config.link_rules.len() == MAX_RULES {
            warnings.push(format!("only the first {MAX_RULES} link rules are used"));
            break;
        }
        let rule = LinkRuleConfig {
            name: text(entry, "name").unwrap_or_default().to_string(),
            pattern: text(entry, "pattern").unwrap_or_default().to_string(),
            url: text(entry, "url").unwrap_or_default().to_string(),
        };
        match check_link_rule(&rule) {
            Ok(()) => config.link_rules.push(rule),
            Err(e) => warnings.push(format!("link rule \"{}\" was skipped: {e}", rule.name)),
        }
    }
    for entry in entries(doc, "vault_links") {
        if config.vault_links.len() == MAX_VAULT_LINKS {
            warnings.push(format!(
                "only the first {MAX_VAULT_LINKS} vault links are used"
            ));
            break;
        }
        match vault_link_of(entry) {
            Ok(link) if !config.vault_links.contains(&link) => config.vault_links.push(link),
            Ok(_) => {}
            Err(e) => warnings.push(format!("a vault link was skipped: {e}")),
        }
    }
    config
}

fn vault_link_of(entry: &Table) -> Result<VaultLink, String> {
    VaultLink::try_from(RawVaultLink {
        vault: text(entry, "vault").unwrap_or_default().to_string(),
        scope: text(entry, "scope").unwrap_or_default().to_string(),
        path: text(entry, "path").map(str::to_string),
    })
}

/// Read the project file of `folder`. Never writes and never fails: problems are reported in
/// the result.
pub fn load(folder: &Path) -> ProjectFile {
    let (root, in_git) = project_root(folder);
    let mut out = ProjectFile {
        root,
        in_git,
        ..ProjectFile::default()
    };
    match read_text(&out.root) {
        Ok(None) => {}
        Ok(Some(text)) => {
            out.exists = true;
            match parse_document(&text) {
                Ok(doc) => {
                    out.vault_links_declared = doc.contains_key("vault_links");
                    out.config = parse_config(&doc, &mut out.warnings);
                }
                Err(e) => out.error = Some(e),
            }
        }
        Err(e) => {
            out.exists = true;
            out.error = Some(e);
        }
    }
    out
}

fn table_list<'a>(doc: &'a mut DocumentMut, name: &str) -> Result<&'a mut ArrayOfTables, String> {
    doc.entry(name)
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| format!("`{name}` must be written as [[{name}]] tables"))
}

fn remove_where(list: &mut ArrayOfTables, matches: impl Fn(&Table) -> bool) {
    let found: Vec<usize> = list
        .iter()
        .enumerate()
        .filter_map(|(i, t)| matches(t).then_some(i))
        .collect();
    for i in found.into_iter().rev() {
        list.remove(i);
    }
}

fn apply_edit(doc: &mut DocumentMut, edit: &ProjectEdit) -> Result<(), String> {
    let url_is = |t: &Table, url: &str| {
        text(t, "url").is_some_and(|u| u.trim().eq_ignore_ascii_case(url.trim()))
    };
    match edit {
        ProjectEdit::SaveLink {
            name,
            url,
            replaces,
        } => {
            check_link_url(url)?;
            if name.trim().is_empty() {
                return Err("a link needs a name".to_string());
            }
            let list = table_list(doc, "links")?;
            let old = replaces.as_deref().unwrap_or(url);
            let at = list.iter().position(|t| url_is(t, old));
            match at.and_then(|i| list.get_mut(i)) {
                Some(entry) => {
                    entry["name"] = value(name.trim());
                    entry["url"] = value(url.as_str());
                }
                None => {
                    if list.len() >= MAX_LINKS {
                        return Err(format!("a project keeps at most {MAX_LINKS} links"));
                    }
                    let mut entry = Table::new();
                    entry["name"] = value(name.trim());
                    entry["url"] = value(url.as_str());
                    list.push(entry);
                }
            }
        }
        ProjectEdit::RemoveLink { url } => {
            remove_where(table_list(doc, "links")?, |t| url_is(t, url));
        }
        ProjectEdit::SetAzureDevOps(azure) => {
            if azure.org.trim().is_empty() && azure.project.trim().is_empty() {
                doc.remove("azure_devops");
            } else {
                let table = doc
                    .entry("azure_devops")
                    .or_insert_with(|| Item::Table(Table::new()))
                    .as_table_like_mut()
                    .ok_or("`azure_devops` must be a table")?;
                table.insert("org", value(azure.org.trim()));
                table.insert("project", value(azure.project.trim()));
            }
        }
        ProjectEdit::AddVaultLink(link) => {
            let list = table_list(doc, "vault_links")?;
            if list
                .iter()
                .any(|t| vault_link_of(t).ok().as_ref() == Some(link))
            {
                return Ok(());
            }
            if list.len() >= MAX_VAULT_LINKS {
                return Err(format!(
                    "a project keeps at most {MAX_VAULT_LINKS} vault links"
                ));
            }
            let mut entry = Table::new();
            entry["vault"] = value(link.vault.as_str());
            entry["scope"] = value(link.scope());
            if let Some(path) = link.path() {
                entry["path"] = value(path);
            }
            list.push(entry);
        }
        ProjectEdit::RemoveVaultLink(link) => {
            let list = table_list(doc, "vault_links")?;
            remove_where(list, |t| vault_link_of(t).ok().as_ref() == Some(link));
            if list.is_empty() {
                doc.remove("vault_links");
            }
        }
    }
    Ok(())
}

/// Re-read the file, apply one change and write it back atomically.
pub fn edit(root: &Path, change: &ProjectEdit) -> Result<(), String> {
    let mut doc = match read_text(root)? {
        Some(text) => parse_document(&text)?,
        None => {
            let mut doc = DocumentMut::new();
            doc["schema_version"] = value(SCHEMA_VERSION);
            doc
        }
    };
    apply_edit(&mut doc, change)?;
    let out = doc.to_string();
    if out.len() as u64 > MAX_FILE_BYTES {
        return Err("the project file would become too large".to_string());
    }
    write_shared(root, out.as_bytes()).map_err(|e| e.to_string())
}

/// Atomic write of a file meant to be committed (0644, unlike Orbit's private files).
fn write_shared(root: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = root.join(PROJECT_DIR);
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".{PROJECT_FILE}.{}.tmp", uuid::Uuid::new_v4()));
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o644))?;
        }
        file.sync_all()?;
        fs::rename(&tmp, file_path(root))
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// A link shown for a project and where it is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedLink {
    pub link: ProjectLink,
    pub in_repository: bool,
}

/// Repository links first, then the local ones whose URL the repository does not have.
pub fn merge_links(repository: &[ProjectLink], local: &[ProjectLink]) -> Vec<MergedLink> {
    let mut out: Vec<MergedLink> = Vec::new();
    let tagged = repository
        .iter()
        .map(|l| (l, true))
        .chain(local.iter().map(|l| (l, false)));
    for (link, in_repository) in tagged {
        if !out
            .iter()
            .any(|m| m.link.url.eq_ignore_ascii_case(&link.url))
        {
            out.push(MergedLink {
                link: link.clone(),
                in_repository,
            });
        }
    }
    out
}

#[cfg(test)]
#[path = "project_config/tests.rs"]
mod tests;
