//! Short structural index of a repository for the planner: directories, packages, entry points
//! and detected commands. File contents are never copied.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use crate::project_tasks::{detect_tasks, ProjectTask};

/// The map is always shorter than this many characters.
pub const CODEBASE_MAP_MAX_CHARS: usize = 2400;

const MAX_FILES: usize = 20_000;
const MAX_WALK_DEPTH: usize = 4;
const MAX_LIST: usize = 14;
const MAX_NAME_CHARS: usize = 80;

const MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "Gemfile",
    "composer.json",
    "CMakeLists.txt",
    "Makefile",
    "justfile",
    "Dockerfile",
];
const ENTRY_POINTS: &[&str] = &[
    "main.rs",
    "lib.rs",
    "main.go",
    "main.py",
    "__main__.py",
    "app.py",
    "index.ts",
    "index.tsx",
    "index.js",
    "main.ts",
    "main.tsx",
    "main.js",
];
const GUIDES: &[&str] = &["CLAUDE.md", "AGENTS.md", "README.md", "CONTRIBUTING.md"];
const SKIPPED_DIRS: &[&str] = &["target", "node_modules", "dist", "build", "vendor", "venv"];

/// Map of the repository at `root`, cached by its `HEAD` commit. `None` when there is nothing to
/// list. Blocks on the file system and on git.
pub fn codebase_map(root: &Path) -> Option<String> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, String), String>>> = OnceLock::new();
    let key = git(root, &["rev-parse", "HEAD"]).map(|sha| (root.to_path_buf(), sha));
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(hit) = key
        .as_ref()
        .and_then(|k| cache.lock().ok()?.get(k).cloned())
    {
        return Some(hit);
    }
    let files = git(root, &["ls-files", "-z"])
        .map(|out| {
            out.split('\0')
                .filter(|f| !f.is_empty())
                .take(MAX_FILES)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|files| !files.is_empty())
        .unwrap_or_else(|| walk(root));
    if files.is_empty() {
        return None;
    }
    let map = render(&files, &detect_tasks(root));
    if let (Some(key), Ok(mut cache)) = (key, cache.lock()) {
        cache.insert(key, map.clone());
    }
    Some(map)
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Files of a folder that is not a git repository, sorted.
fn walk(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let skipped = name.starts_with('.') || SKIPPED_DIRS.contains(&name.as_str());
                if !skipped && depth < MAX_WALK_DEPTH {
                    stack.push((entry.path(), format!("{prefix}{name}/"), depth + 1));
                }
            } else if kind.is_file() && files.len() < MAX_FILES {
                files.push(format!("{prefix}{name}"));
            }
        }
    }
    files.sort();
    files
}

/// A name from the repository on one bounded line.
fn clean(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect()
}

fn section(out: &mut String, title: &str, mut items: Vec<String>) {
    if items.is_empty() {
        return;
    }
    let omitted = items.len().saturating_sub(MAX_LIST);
    items.truncate(MAX_LIST);
    if omitted > 0 {
        items.push(format!("(+{omitted} more)"));
    }
    let line = format!("{title}: {}\n", items.join(", "));
    // Whole sections only, so the map never ends mid-name.
    if out.chars().count() + line.chars().count() < CODEBASE_MAP_MAX_CHARS {
        out.push_str(&line);
    }
}

fn render(files: &[String], tasks: &[ProjectTask]) -> String {
    let mut dirs: BTreeMap<String, usize> = BTreeMap::new();
    for file in files {
        let parts: Vec<&str> = file.split('/').collect();
        if parts.len() > 1 {
            let depth = (parts.len() - 1).min(2);
            *dirs.entry(parts[..depth].join("/")).or_default() += 1;
        }
    }
    let mut dirs: Vec<(String, usize)> = dirs.into_iter().collect();
    dirs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    // Shallow paths first: they describe the repository better.
    let named = |names: &[&str]| {
        let mut found: Vec<&String> = files
            .iter()
            .filter(|f| names.contains(&f.rsplit('/').next().unwrap_or(f)))
            .collect();
        found.sort_by_key(|f| (f.matches('/').count(), f.as_str()));
        found.into_iter().map(|f| clean(f)).collect::<Vec<_>>()
    };

    let mut out = format!("Files: {}\n", files.len());
    section(
        &mut out,
        "Top directories",
        dirs.iter()
            .map(|(dir, count)| format!("{} ({count})", clean(dir)))
            .collect(),
    );
    section(&mut out, "Manifests", named(MANIFESTS));
    section(&mut out, "Entry points", named(ENTRY_POINTS));
    section(&mut out, "Guides", named(GUIDES));
    section(
        &mut out,
        "Commands",
        tasks.iter().map(|t| clean(&t.command)).collect(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_map_is_deterministic_and_bounded() {
        let files: Vec<String> = (0..2000)
            .map(|i| format!("crates/{}{i}/src/lib.rs", "long-name-".repeat(6)))
            .chain(["CLAUDE.md".to_string(), "Cargo.toml".to_string()])
            .collect();
        let map = render(&files, &[]);
        assert_eq!(map, render(&files, &[]));
        assert!(map.chars().count() < CODEBASE_MAP_MAX_CHARS);
        assert!(map.contains("Manifests: Cargo.toml"));
        assert!(map.contains("Guides: CLAUDE.md"));
    }

    #[test]
    fn the_map_is_reused_until_head_moves() {
        let dir = std::env::temp_dir().join(format!("orbit-map-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| assert!(git(&dir, args).is_some(), "git {args:?}");
        let commit = |name: &str| {
            std::fs::write(dir.join(name), "secret content").unwrap();
            run(&["add", "."]);
            run(&[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "c",
            ]);
        };
        run(&["init", "-q"]);
        commit("main.py");
        let first = codebase_map(&dir).unwrap();
        assert!(first.contains("main.py") && !first.contains("secret content"));
        std::fs::write(dir.join("app.py"), "").unwrap();
        run(&["add", "."]);
        assert_eq!(codebase_map(&dir).unwrap(), first, "same HEAD, cached");
        commit("index.js");
        assert!(codebase_map(&dir).unwrap().contains("app.py"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
