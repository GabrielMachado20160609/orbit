use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use iced::widget::text_input;
use ignore::WalkBuilder;

use crate::i18n::{tr, trf};
use crate::icons::Icon;

/// Directories always hidden from the file explorer even without a `.gitignore` entry.
pub const ALWAYS_IGNORED_DIRS: &[&str] = &[".git", "target", "node_modules"];

/// Visual icon category for an explorer entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileIconKind {
    Folder,
    Code,
    Markdown,
    Config,
    Generic,
}

impl FileIconKind {
    pub fn to_icon(self, is_expanded: bool) -> Icon {
        match self {
            Self::Folder => {
                if is_expanded {
                    Icon::FolderOpen
                } else {
                    Icon::Folder
                }
            }
            Self::Code => Icon::FileCode,
            Self::Markdown => Icon::FileMarkdown,
            Self::Config => Icon::FileConfig,
            Self::Generic => Icon::File,
        }
    }
}

/// Classify a file or directory path into an explorer icon category.
pub fn classify_file_icon(path: &Path, is_dir: bool) -> FileIconKind {
    if is_dir {
        return FileIconKind::Folder;
    }

    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let lower_name = file_name.to_ascii_lowercase();

    if matches!(
        lower_name.as_str(),
        "dockerfile"
            | "makefile"
            | "cargo.lock"
            | ".gitignore"
            | ".gitattributes"
            | ".dockerignore"
            | ".editorconfig"
            | ".env"
            | ".env.local"
            | ".env.example"
    ) || lower_name.starts_with(".env.")
    {
        return FileIconKind::Config;
    }

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());

    match ext.as_deref() {
        Some("md" | "markdown" | "mdx") => FileIconKind::Markdown,
        Some(
            "toml" | "json" | "jsonc" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "env" | "lock"
            | "xml" | "properties",
        ) => FileIconKind::Config,
        Some(
            "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "c" | "h" | "cpp"
            | "hpp" | "cc" | "java" | "kt" | "cs" | "rb" | "php" | "swift" | "sh" | "bash" | "zsh"
            | "ps1" | "sql" | "html" | "htm" | "css" | "scss" | "sass" | "vue" | "svelte" | "lua"
            | "zig",
        ) => FileIconKind::Code,
        _ => FileIconKind::Generic,
    }
}

/// Minimal git status badge displayed next to files in the explorer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitFileStatus {
    /// Modified, renamed, copied or type-changed (`M`).
    Modified,
    /// Untracked or newly added (`U`).
    Untracked,
}

/// Parse `git status --porcelain` output into a map of absolute paths -> [`GitFileStatus`].
pub fn parse_git_status_porcelain(
    output: &str,
    repo_root: &Path,
) -> HashMap<PathBuf, GitFileStatus> {
    let mut map = HashMap::new();

    for line in output.lines() {
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        if bytes[2] != b' ' {
            continue;
        }

        let status = if (x == '?' && y == '?') || x == 'A' || y == 'A' {
            GitFileStatus::Untracked
        } else if matches!(x, 'M' | 'R' | 'C' | 'T' | 'U')
            || matches!(y, 'M' | 'R' | 'C' | 'T' | 'U')
        {
            GitFileStatus::Modified
        } else {
            continue;
        };

        let raw_path = line[3..].trim();
        if raw_path.is_empty() {
            continue;
        }

        // Handle renames (`old/path -> new/path`) by taking the destination path.
        let target_raw = raw_path
            .rsplit_once(" -> ")
            .map(|(_, dst)| dst)
            .unwrap_or(raw_path);

        let cleaned = unquote_git_path(target_raw);
        let rel_path = PathBuf::from(cleaned.trim_end_matches('/'));
        if rel_path.as_os_str().is_empty() {
            continue;
        }

        let full_path = repo_root.join(rel_path);
        // Prefer Modified over Untracked if a path appears twice.
        map.entry(full_path)
            .and_modify(|existing| {
                if status == GitFileStatus::Modified {
                    *existing = GitFileStatus::Modified;
                }
            })
            .or_insert(status);
    }

    map
}

fn unquote_git_path(raw: &str) -> String {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let inner = &raw[1..raw.len() - 1];
        inner
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
            .replace("\\t", "\t")
    } else {
        raw.to_string()
    }
}

/// Run `git status --porcelain` in `root` and return parsed statuses.
///
/// Silently returns an empty map when `root` is not inside a git repository or
/// when `git` is unavailable.
pub fn load_git_status(root: &Path) -> HashMap<PathBuf, GitFileStatus> {
    let top_level = run_git_command(root, &["rev-parse", "--show-toplevel"])
        .map(|s| PathBuf::from(s.trim()))
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| dunce::canonicalize(&p).unwrap_or(p));

    let Some(repo_root) = top_level else {
        return HashMap::new();
    };

    let Some(porcelain) = run_git_command(&repo_root, &["status", "--porcelain", "-uall"]) else {
        return HashMap::new();
    };

    parse_git_status_porcelain(&porcelain, &repo_root)
}

fn run_git_command(cwd: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

/// A single node (file or directory) returned by lazy directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplorerEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub icon_kind: FileIconKind,
}

/// List immediate children of `dir` respecting `.gitignore` and skipping
/// `.git`, `target`, and `node_modules`.
///
/// Results are sorted directories-first, then alphabetically (case-insensitive).
pub fn list_directory(dir: &Path) -> Result<Vec<ExplorerEntry>, String> {
    if !dir.exists() {
        return Err(trf(
            "Diretório não encontrado: {path}",
            &[("path", &dir.display())],
        ));
    }
    if !dir.is_dir() {
        return Err(trf(
            "Não é um diretório: {path}",
            &[("path", &dir.display())],
        ));
    }

    let mut entries = Vec::new();
    let walker = WalkBuilder::new(dir)
        .max_depth(Some(1))
        .hidden(false)
        .parents(true)
        .ignore(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false)
        .build();

    for result in walker {
        let Ok(dent) = result else {
            continue;
        };
        if dent.depth() == 0 {
            continue;
        }
        let path = dent.into_path();
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy().to_string();
        if ALWAYS_IGNORED_DIRS.contains(&name.as_str()) {
            continue;
        }
        let is_dir = path.is_dir();
        let icon_kind = classify_file_icon(&path, is_dir);
        entries.push(ExplorerEntry {
            name,
            path,
            is_dir,
            icon_kind,
        });
    }

    sort_entries(&mut entries);
    Ok(entries)
}

fn sort_entries(entries: &mut [ExplorerEntry]) {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// Validate a file/folder name before creation or rename.
pub fn validate_entry_name(raw: &str) -> Result<&str, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(tr("Informe um nome válido.").to_string());
    }
    if name == "." || name == ".." {
        return Err(tr("Nome reservado não permitido.").to_string());
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(tr("O nome não pode conter separadores de caminho.").to_string());
    }
    Ok(name)
}

/// Create an empty file inside `parent` with the given `name`.
pub fn create_file_in(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let name = validate_entry_name(name)?;
    let target = parent.join(name);
    if target.exists() {
        return Err(trf(
            "Já existe um item chamado '{name}'.",
            &[("name", &name)],
        ));
    }
    fs::File::create(&target).map_err(|e| {
        trf(
            "Falha ao criar arquivo '{name}': {err}",
            &[("name", &name), ("err", &e)],
        )
    })?;
    Ok(target)
}

/// Create a directory inside `parent` with the given `name`.
pub fn create_dir_in(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let name = validate_entry_name(name)?;
    let target = parent.join(name);
    if target.exists() {
        return Err(trf(
            "Já existe um item chamado '{name}'.",
            &[("name", &name)],
        ));
    }
    fs::create_dir(&target).map_err(|e| {
        trf(
            "Falha ao criar pasta '{name}': {err}",
            &[("name", &name), ("err", &e)],
        )
    })?;
    Ok(target)
}

/// Rename `path` to `new_name` within its parent directory.
pub fn rename_entry(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let new_name = validate_entry_name(new_name)?;
    let Some(parent) = path.parent() else {
        return Err(tr("Não é possível renomear o diretório raiz.").to_string());
    };
    let target = parent.join(new_name);
    if target == path {
        return Ok(target);
    }
    if target.exists() {
        return Err(trf(
            "Já existe um item chamado '{name}'.",
            &[("name", &new_name)],
        ));
    }
    fs::rename(path, &target).map_err(|e| {
        trf(
            "Falha ao renomear para '{name}': {err}",
            &[("name", &new_name), ("err", &e)],
        )
    })?;
    Ok(target)
}

/// Move `path` to the OS recycle bin / trash.
pub fn trash_entry(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| trf("Falha ao mover para a lixeira: {err}", &[("err", &e)]))
}

/// Inline input action active inside the explorer sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplorerInlineAction {
    NewFile { parent: PathBuf },
    NewFolder { parent: PathBuf },
    Rename { target: PathBuf },
}

impl ExplorerInlineAction {
    pub fn placeholder(&self) -> &'static str {
        match self {
            Self::NewFile { .. } => tr("nome-do-arquivo.rs"),
            Self::NewFolder { .. } => tr("nome-da-pasta"),
            Self::Rename { .. } => tr("novo-nome"),
        }
    }
}

/// Flattened tree row ready for rendering in the explorer panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleRow {
    pub entry: ExplorerEntry,
    pub depth: usize,
    pub is_expanded: bool,
    pub git_status: Option<GitFileStatus>,
}

/// Lazy-loaded workspace file tree state with git status indicators and inline CRUD actions.
pub struct FileExplorer {
    root: PathBuf,
    open: bool,
    expanded: HashSet<PathBuf>,
    children: HashMap<PathBuf, Vec<ExplorerEntry>>,
    selected: Option<PathBuf>,
    git_status: HashMap<PathBuf, GitFileStatus>,
    inline_action: Option<ExplorerInlineAction>,
    inline_input: String,
    inline_input_id: text_input::Id,
    error: Option<String>,
}

impl FileExplorer {
    pub fn new(root: PathBuf, open: bool) -> Self {
        let canonical_root = dunce::canonicalize(&root).unwrap_or(root);
        let mut explorer = Self {
            root: canonical_root,
            open,
            expanded: HashSet::new(),
            children: HashMap::new(),
            selected: None,
            git_status: HashMap::new(),
            inline_action: None,
            inline_input: String::new(),
            inline_input_id: text_input::Id::unique(),
            error: None,
        };
        if open {
            explorer.refresh();
        }
        explorer
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn root_display_name(&self) -> String {
        self.root
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| self.root.display().to_string())
    }

    pub fn selected(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    pub fn selected_is_dir(&self) -> bool {
        self.selected.as_ref().is_some_and(|p| p.is_dir())
    }

    pub fn inline_action(&self) -> Option<&ExplorerInlineAction> {
        self.inline_action.as_ref()
    }

    pub fn has_inline_action(&self) -> bool {
        self.inline_action.is_some()
    }

    pub fn inline_input(&self) -> &str {
        &self.inline_input
    }

    pub fn inline_input_id(&self) -> text_input::Id {
        self.inline_input_id.clone()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_error(&mut self, msg: String) {
        self.error = Some(msg);
    }

    /// Toggle panel visibility. Refreshes contents and git status when opening.
    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        if self.open {
            self.refresh();
        } else {
            self.cancel_inline_action();
        }
        self.open
    }

    /// Switch the explorer root (e.g. when switching active workspace).
    pub fn set_root(&mut self, root: PathBuf) {
        let canonical = dunce::canonicalize(&root).unwrap_or(root);
        if self.root == canonical {
            return;
        }
        self.root = canonical;
        self.expanded.clear();
        self.children.clear();
        self.selected = None;
        self.git_status.clear();
        self.cancel_inline_action();
        self.error = None;
        if self.open {
            self.refresh();
        }
    }

    /// Reload root, all currently expanded directories, and git status.
    pub fn refresh(&mut self) {
        self.error = None;
        match list_directory(&self.root) {
            Ok(entries) => {
                self.children.insert(self.root.clone(), entries);
            }
            Err(err) => {
                self.error = Some(err);
                self.children.remove(&self.root);
            }
        }

        let expanded_dirs: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        for dir in expanded_dirs {
            if !dir.is_dir() {
                self.expanded.remove(&dir);
                self.children.remove(&dir);
                continue;
            }
            if let Ok(entries) = list_directory(&dir) {
                self.children.insert(dir, entries);
            }
        }

        if let Some(ref sel) = self.selected {
            if !sel.exists() {
                self.selected = None;
            }
        }

        self.refresh_git_status();
    }

    /// Refresh only git status badges (cheap enough after saving a file).
    pub fn refresh_git_status(&mut self) {
        self.git_status = load_git_status(&self.root);
    }

    pub fn select(&mut self, path: PathBuf) {
        self.selected = Some(path);
        self.error = None;
    }

    /// Expands every folder between the root and `path` and selects it. `false` when the
    /// path is outside the root.
    pub fn reveal(&mut self, path: &Path) -> bool {
        let canonical = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let Ok(rel) = canonical.strip_prefix(&self.root) else {
            return false;
        };
        if !self.children.contains_key(&self.root) {
            if let Ok(entries) = list_directory(&self.root) {
                self.children.insert(self.root.clone(), entries);
            }
        }
        let mut dir = self.root.clone();
        let parts: Vec<_> = rel.components().collect();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            dir.push(part);
            self.reload_dir(&dir);
        }
        self.select(canonical);
        true
    }

    /// Expand or collapse a directory lazily (reads from disk on demand).
    pub fn toggle_dir(&mut self, dir: &Path) {
        self.selected = Some(dir.to_path_buf());
        self.error = None;
        if self.expanded.contains(dir) {
            self.expanded.remove(dir);
            return;
        }

        if !self.children.contains_key(dir) {
            match list_directory(dir) {
                Ok(entries) => {
                    self.children.insert(dir.to_path_buf(), entries);
                }
                Err(err) => {
                    self.error = Some(err);
                    return;
                }
            }
        }
        self.expanded.insert(dir.to_path_buf());
    }

    /// Ensure `dir` is expanded and its children are reloaded from disk.
    pub fn reload_dir(&mut self, dir: &Path) {
        if let Ok(entries) = list_directory(dir) {
            self.children.insert(dir.to_path_buf(), entries);
            if dir != self.root {
                self.expanded.insert(dir.to_path_buf());
            }
        }
    }

    /// Directory used for "New File", "New Folder", or "Open Terminal Here".
    pub fn target_dir(&self) -> PathBuf {
        if let Some(ref sel) = self.selected {
            if sel.is_dir() {
                return sel.clone();
            }
            if let Some(parent) = sel.parent() {
                return parent.to_path_buf();
            }
        }
        self.root.clone()
    }

    pub fn start_new_file(&mut self, parent: Option<PathBuf>) {
        let dir = parent.unwrap_or_else(|| self.target_dir());
        self.inline_action = Some(ExplorerInlineAction::NewFile { parent: dir });
        self.inline_input.clear();
        self.error = None;
    }

    pub fn start_new_folder(&mut self, parent: Option<PathBuf>) {
        let dir = parent.unwrap_or_else(|| self.target_dir());
        self.inline_action = Some(ExplorerInlineAction::NewFolder { parent: dir });
        self.inline_input.clear();
        self.error = None;
    }

    pub fn start_rename(&mut self, target: PathBuf) {
        let current_name = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        self.selected = Some(target.clone());
        self.inline_action = Some(ExplorerInlineAction::Rename { target });
        self.inline_input = current_name;
        self.error = None;
    }

    pub fn set_inline_input(&mut self, value: String) {
        self.inline_input = value;
        self.error = None;
    }

    pub fn cancel_inline_action(&mut self) {
        self.inline_action = None;
        self.inline_input.clear();
        self.error = None;
    }

    /// Commit the active inline action. Returns the affected `(old_path, new_path)` when
    /// a file/folder was renamed, or `created_file` when a new file was created.
    pub fn commit_inline_action(&mut self) -> Result<InlineActionOutcome, String> {
        let Some(action) = self.inline_action.clone() else {
            return Ok(InlineActionOutcome::None);
        };
        let input = self.inline_input.clone();

        match action {
            ExplorerInlineAction::NewFile { parent } => {
                let created = create_file_in(&parent, &input)?;
                self.inline_action = None;
                self.inline_input.clear();
                self.error = None;
                self.reload_dir(&parent);
                self.selected = Some(created.clone());
                self.refresh_git_status();
                Ok(InlineActionOutcome::CreatedFile(created))
            }
            ExplorerInlineAction::NewFolder { parent } => {
                let created = create_dir_in(&parent, &input)?;
                self.inline_action = None;
                self.inline_input.clear();
                self.error = None;
                self.reload_dir(&parent);
                self.selected = Some(created.clone());
                self.refresh_git_status();
                Ok(InlineActionOutcome::CreatedFolder(created))
            }
            ExplorerInlineAction::Rename { target } => {
                let renamed = rename_entry(&target, &input)?;
                let parent = target
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.root.clone());
                self.inline_action = None;
                self.inline_input.clear();
                self.error = None;
                if self.expanded.remove(&target) {
                    self.expanded.insert(renamed.clone());
                }
                if let Some(cached) = self.children.remove(&target) {
                    self.children.insert(renamed.clone(), cached);
                }
                self.reload_dir(&parent);
                self.selected = Some(renamed.clone());
                self.refresh_git_status();
                Ok(InlineActionOutcome::Renamed {
                    old_path: target,
                    new_path: renamed,
                })
            }
        }
    }

    /// Send `target` to trash and refresh the parent directory.
    pub fn delete_to_trash(&mut self, target: &Path) -> Result<(), String> {
        trash_entry(target)?;
        self.expanded.remove(target);
        self.children.remove(target);
        if self.selected.as_deref() == Some(target) {
            self.selected = None;
        }
        let parent = target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.root.clone());
        self.reload_dir(&parent);
        self.refresh_git_status();
        self.error = None;
        Ok(())
    }

    /// Return the flattened visible tree rows for UI rendering.
    pub fn visible_rows(&self) -> Vec<VisibleRow> {
        let mut rows = Vec::new();
        self.collect_rows(&self.root, 0, &mut rows);
        rows
    }

    fn collect_rows(&self, dir: &Path, depth: usize, out: &mut Vec<VisibleRow>) {
        let Some(entries) = self.children.get(dir) else {
            return;
        };
        for entry in entries {
            let is_expanded = entry.is_dir && self.expanded.contains(&entry.path);
            let git_status = if entry.is_dir {
                self.dir_git_status(&entry.path)
            } else {
                self.git_status.get(&entry.path).copied()
            };
            out.push(VisibleRow {
                entry: entry.clone(),
                depth,
                is_expanded,
                git_status,
            });
            if is_expanded {
                self.collect_rows(&entry.path, depth + 1, out);
            }
        }
    }

    fn dir_git_status(&self, dir: &Path) -> Option<GitFileStatus> {
        let mut found: Option<GitFileStatus> = None;
        for (path, &status) in &self.git_status {
            if path.starts_with(dir) {
                if status == GitFileStatus::Modified {
                    return Some(GitFileStatus::Modified);
                }
                found = Some(status);
            }
        }
        found
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineActionOutcome {
    None,
    CreatedFile(PathBuf),
    CreatedFolder(PathBuf),
    Renamed {
        old_path: PathBuf,
        new_path: PathBuf,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "orbit_explorer_test_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dunce::canonicalize(&dir).unwrap_or(dir)
    }

    #[test]
    fn list_directory_respects_gitignore_and_always_ignored_dirs() {
        let root = make_temp_dir("ignore");
        fs::write(root.join(".gitignore"), "ignored.log\nbuild_out/\n").unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::create_dir_all(root.join("node_modules")).unwrap();
        fs::create_dir_all(root.join("build_out")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("ignored.log"), "secret").unwrap();
        fs::write(root.join("README.md"), "# Orbit").unwrap();
        fs::write(root.join("Cargo.toml"), "[package]").unwrap();

        let entries = list_directory(&root).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();

        assert!(names.contains(&"src"));
        assert!(names.contains(&"README.md"));
        assert!(names.contains(&"Cargo.toml"));
        assert!(!names.contains(&".git"));
        assert!(!names.contains(&"target"));
        assert!(!names.contains(&"node_modules"));
        assert!(!names.contains(&"ignored.log"));
        assert!(!names.contains(&"build_out"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_directory_sorts_folders_first_then_alphabetically() {
        let root = make_temp_dir("sort");
        fs::create_dir_all(root.join("zeta_dir")).unwrap();
        fs::create_dir_all(root.join("Alpha_dir")).unwrap();
        fs::write(root.join("beta.rs"), "").unwrap();
        fs::write(root.join("aardvark.md"), "").unwrap();
        fs::write(root.join("Cargo.toml"), "").unwrap();

        let entries = list_directory(&root).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();

        assert_eq!(
            names,
            vec![
                "Alpha_dir",
                "zeta_dir",
                "aardvark.md",
                "beta.rs",
                "Cargo.toml"
            ]
        );
        assert!(entries[0].is_dir);
        assert!(entries[1].is_dir);
        assert!(!entries[2].is_dir);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_git_status_porcelain_modified_untracked_and_renamed() {
        let root = PathBuf::from("/repo");
        let porcelain = concat!(
            " M apps/orbit/src/app.rs\n",
            "?? apps/orbit/src/explorer.rs\n",
            "A  Cargo.toml\n",
            "R  old/name.rs -> new/name.rs\n",
            "?? \"docs/file with spaces.md\"\n",
            " D removed.txt\n",
        );

        let statuses = parse_git_status_porcelain(porcelain, &root);
        assert_eq!(
            statuses.get(&root.join("apps/orbit/src/app.rs")),
            Some(&GitFileStatus::Modified)
        );
        assert_eq!(
            statuses.get(&root.join("apps/orbit/src/explorer.rs")),
            Some(&GitFileStatus::Untracked)
        );
        assert_eq!(
            statuses.get(&root.join("Cargo.toml")),
            Some(&GitFileStatus::Untracked)
        );
        assert_eq!(
            statuses.get(&root.join("new/name.rs")),
            Some(&GitFileStatus::Modified)
        );
        assert_eq!(
            statuses.get(&root.join("docs/file with spaces.md")),
            Some(&GitFileStatus::Untracked)
        );
        assert!(!statuses.contains_key(&root.join("removed.txt")));
    }

    #[test]
    fn creates_renames_and_validates_entries_in_tempdir() {
        let root = make_temp_dir("crud");

        assert!(validate_entry_name("").is_err());
        assert!(validate_entry_name("..").is_err());
        assert!(validate_entry_name("a/b").is_err());
        assert!(validate_entry_name("a\\b").is_err());

        let folder = create_dir_in(&root, "nested").unwrap();
        assert!(folder.is_dir());
        assert!(create_dir_in(&root, "nested").is_err());

        let file = create_file_in(&folder, "hello.rs").unwrap();
        assert!(file.is_file());
        assert!(create_file_in(&folder, "hello.rs").is_err());

        let renamed = rename_entry(&file, "world.rs").unwrap();
        assert!(!file.exists());
        assert!(renamed.is_file());
        assert_eq!(renamed.file_name().unwrap(), "world.rs");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn explorer_lazy_expands_directories_on_demand() {
        let root = make_temp_dir("lazy");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("inside.rs"), "fn main() {}").unwrap();
        fs::write(root.join("top.md"), "# Top").unwrap();

        let mut explorer = FileExplorer::new(root.clone(), true);
        let initial = explorer.visible_rows();
        assert_eq!(initial.len(), 2);
        assert_eq!(initial[0].entry.name, "sub");
        assert!(!initial[0].is_expanded);
        assert_eq!(initial[1].entry.name, "top.md");

        // Expand `sub` lazily
        explorer.toggle_dir(&sub);
        let expanded = explorer.visible_rows();
        assert_eq!(expanded.len(), 3);
        assert!(expanded[0].is_expanded);
        assert_eq!(expanded[1].entry.name, "inside.rs");
        assert_eq!(expanded[1].depth, 1);

        // Collapse `sub`
        explorer.toggle_dir(&sub);
        let collapsed = explorer.visible_rows();
        assert_eq!(collapsed.len(), 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn classifies_file_icons_by_type() {
        assert_eq!(
            classify_file_icon(Path::new("src"), true),
            FileIconKind::Folder
        );
        assert_eq!(
            classify_file_icon(Path::new("main.rs"), false),
            FileIconKind::Code
        );
        assert_eq!(
            classify_file_icon(Path::new("README.md"), false),
            FileIconKind::Markdown
        );
        assert_eq!(
            classify_file_icon(Path::new("Cargo.toml"), false),
            FileIconKind::Config
        );
        assert_eq!(
            classify_file_icon(Path::new(".gitignore"), false),
            FileIconKind::Config
        );
        assert_eq!(
            classify_file_icon(Path::new("notes.txt"), false),
            FileIconKind::Generic
        );
    }
    #[test]
    fn reveal_expands_ancestors_and_selects_the_file() {
        let root = make_temp_dir("reveal");
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::write(root.join("src/deep/a.rs"), "").unwrap();
        let mut explorer = FileExplorer::new(root.clone(), false);
        assert!(explorer.reveal(&root.join("src/deep/a.rs")));
        assert_eq!(
            explorer.selected(),
            Some(root.join("src/deep/a.rs").as_path())
        );
        let visible: Vec<PathBuf> = explorer
            .visible_rows()
            .into_iter()
            .map(|r| r.entry.path)
            .collect();
        assert!(visible.contains(&root.join("src/deep/a.rs")));
        assert!(!explorer.reveal(Path::new("/fora/da/raiz.rs")));
        let _ = fs::remove_dir_all(&root);
    }
}
