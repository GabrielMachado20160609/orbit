//! Discovery of PowerShell installations on Windows.
//!
//! `PATH` alone misses PowerShell 7 installed from the Microsoft Store (MSIX),
//! which only exposes an app execution alias under
//! `%LOCALAPPDATA%\Microsoft\WindowsApps`, and installs whose folder was never
//! added to `PATH`. Discovery therefore also looks at that alias folder, the
//! per-package alias folders (`Microsoft.PowerShell*`), `%ProgramFiles%\PowerShell\*`
//! and the `App Paths` registry keys. Every candidate must exist on disk, the list
//! is deduplicated by canonical path and PowerShell 7 is preferred over Windows
//! PowerShell 5.1.
//!
//! The ranking and deduplication are pure so they can be tested on any OS; only
//! [`discovered_powershells`] touches the file system and registry, and it returns
//! an empty list outside Windows.

use std::path::{Path, PathBuf};

/// Which PowerShell a binary is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PowerShellEdition {
    /// PowerShell 7+ (`pwsh.exe`).
    Core,
    /// PowerShell 7 preview builds (`pwsh-preview.exe` or a `*preview*` folder).
    CorePreview,
    /// Windows PowerShell 5.1 (`powershell.exe`).
    Windows,
}

/// Where a candidate was found. Earlier sources win ties within an edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PowerShellSource {
    /// A directory listed in `PATH`.
    Path,
    /// `%ProgramFiles%\PowerShell\<version>`.
    ProgramFiles,
    /// `App Paths` registry key (per user or per machine).
    AppPaths,
    /// `%LOCALAPPDATA%\Microsoft\WindowsApps\pwsh.exe` (Store app execution alias).
    StoreAlias,
    /// A `Microsoft.PowerShell*` package folder (alias folder or MSIX install).
    StorePackage,
}

/// One PowerShell binary that exists on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerShellCandidate {
    pub path: PathBuf,
    pub edition: PowerShellEdition,
    pub source: PowerShellSource,
}

impl PowerShellCandidate {
    /// Program string to launch: the bare file name when it was found through `PATH`
    /// (same behavior as before discovery existed), the full path otherwise.
    pub fn program(&self) -> String {
        let full = self.path.to_string_lossy();
        if self.source == PowerShellSource::Path {
            if let Some(name) = full.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()) {
                return name.to_string();
            }
        }
        full.into_owned()
    }
}

/// Classify a binary by its file name (and folder, for preview builds).
pub fn powershell_edition(path: &Path) -> Option<PowerShellEdition> {
    let text = path.to_string_lossy().replace('/', "\\");
    let mut parts = text.rsplitn(2, '\\');
    let name = parts.next()?.to_ascii_lowercase();
    let parent = parts.next().unwrap_or("").to_ascii_lowercase();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    match stem {
        "pwsh-preview" => Some(PowerShellEdition::CorePreview),
        "pwsh" => {
            let folder = parent.rsplit('\\').next().unwrap_or("");
            if folder.contains("preview") {
                Some(PowerShellEdition::CorePreview)
            } else {
                Some(PowerShellEdition::Core)
            }
        }
        "powershell" => Some(PowerShellEdition::Windows),
        _ => None,
    }
}

/// Key used to treat two paths as the same binary: Windows paths are
/// case-insensitive, accept both separators and may carry a `\\?\` prefix
/// after canonicalization.
pub fn powershell_dedup_key(path: &Path) -> String {
    let mut text = path.to_string_lossy().replace('/', "\\");
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        text = format!(r"\\{rest}");
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        text = rest.to_string();
    }
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text.to_lowercase()
}

/// Rank candidates (PowerShell 7 first, then preview, then Windows PowerShell 5.1;
/// within an edition by source, keeping discovery order otherwise) and drop
/// duplicates. `canonical` maps a path to its canonical form so aliases and
/// differently spelled paths collapse to one entry; the first ranked wins.
pub fn rank_powershells(
    candidates: Vec<PowerShellCandidate>,
    canonical: impl Fn(&Path) -> PathBuf,
) -> Vec<PowerShellCandidate> {
    let mut sorted = candidates;
    sorted.sort_by_key(|c| (c.edition, c.source));
    let mut seen = std::collections::HashSet::new();
    sorted.retain(|c| seen.insert(powershell_dedup_key(&canonical(&c.path))));
    sorted
}

/// Whether a `WindowsApps` folder name belongs to a PowerShell package
/// (`Microsoft.PowerShell_8wekyb3d8bbwe`, `Microsoft.PowerShellPreview_...`,
/// `Microsoft.PowerShell_7.4.6.0_x64__8wekyb3d8bbwe`).
pub fn is_powershell_package_dir(name: &str) -> bool {
    name.to_ascii_lowercase()
        .starts_with("microsoft.powershell")
}

/// Clean the default value of an `App Paths` key: trims, drops surrounding quotes.
pub fn clean_app_path_value(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_end_matches('\0').trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed)
        .trim();
    (!unquoted.is_empty()).then(|| PathBuf::from(unquoted))
}

/// Inputs gathered from the environment, kept separate so collection is testable.
#[derive(Debug, Clone, Default)]
pub struct PowerShellSearch {
    /// Directories from `PATH`, in order.
    pub path_dirs: Vec<PathBuf>,
    /// `%LOCALAPPDATA%`.
    pub local_app_data: Option<PathBuf>,
    /// `%ProgramFiles%` (and `%ProgramW6432%` when different).
    pub program_files: Vec<PathBuf>,
    /// Version folders found under each `<ProgramFiles>\PowerShell`.
    pub program_files_versions: Vec<PathBuf>,
    /// Package folders under the `WindowsApps` alias folder and the MSIX install root.
    pub package_dirs: Vec<PathBuf>,
    /// Values read from the `App Paths` keys for `pwsh.exe` / `powershell.exe`.
    pub app_paths: Vec<PathBuf>,
}

/// Every place a PowerShell binary could be, in discovery order, before the
/// existence check and ranking.
pub fn powershell_candidate_paths(search: &PowerShellSearch) -> Vec<(PathBuf, PowerShellSource)> {
    const NAMES: [&str; 3] = ["pwsh.exe", "pwsh-preview.exe", "powershell.exe"];
    let mut out = Vec::new();
    for dir in &search.path_dirs {
        for name in NAMES {
            out.push((dir.join(name), PowerShellSource::Path));
        }
    }
    for dir in &search.program_files_versions {
        out.push((dir.join("pwsh.exe"), PowerShellSource::ProgramFiles));
    }
    for value in &search.app_paths {
        out.push((value.clone(), PowerShellSource::AppPaths));
    }
    if let Some(local) = &search.local_app_data {
        let apps = local.join("Microsoft").join("WindowsApps");
        out.push((apps.join("pwsh.exe"), PowerShellSource::StoreAlias));
        out.push((apps.join("pwsh-preview.exe"), PowerShellSource::StoreAlias));
    }
    for dir in &search.package_dirs {
        out.push((dir.join("pwsh.exe"), PowerShellSource::StorePackage));
        out.push((dir.join("pwsh-preview.exe"), PowerShellSource::StorePackage));
    }
    out
}

/// Turn raw locations into ranked, deduplicated candidates that exist.
pub fn collect_powershells(
    search: &PowerShellSearch,
    exists: impl Fn(&Path) -> bool,
    canonical: impl Fn(&Path) -> PathBuf,
) -> Vec<PowerShellCandidate> {
    let found = powershell_candidate_paths(search)
        .into_iter()
        .filter_map(|(path, source)| {
            let edition = powershell_edition(&path)?;
            exists(&path).then_some(PowerShellCandidate {
                path,
                edition,
                source,
            })
        })
        .collect();
    rank_powershells(found, canonical)
}

/// PowerShell installations on this machine, best first. Cached for the process
/// lifetime; empty outside Windows.
pub fn discovered_powershells() -> &'static [PowerShellCandidate] {
    static CACHE: std::sync::OnceLock<Vec<PowerShellCandidate>> = std::sync::OnceLock::new();
    CACHE.get_or_init(discover_now)
}

/// The best PowerShell 7 (stable or preview) found, if any.
pub fn preferred_pwsh() -> Option<&'static PowerShellCandidate> {
    discovered_powershells()
        .iter()
        .find(|c| c.edition != PowerShellEdition::Windows)
}

#[cfg(not(windows))]
fn discover_now() -> Vec<PowerShellCandidate> {
    Vec::new()
}

#[cfg(windows)]
fn discover_now() -> Vec<PowerShellCandidate> {
    let env_dir = |key: &str| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let path_dirs = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let local_app_data = env_dir("LOCALAPPDATA");
    let mut program_files: Vec<PathBuf> = Vec::new();
    for key in ["ProgramFiles", "ProgramW6432"] {
        if let Some(dir) = env_dir(key) {
            if !program_files
                .iter()
                .any(|d| powershell_dedup_key(d) == powershell_dedup_key(&dir))
            {
                program_files.push(dir);
            }
        }
    }

    let subdirs = |root: &Path, keep: &dyn Fn(&str) -> bool| -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                    .filter(|e| keep(&e.file_name().to_string_lossy()))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default();
        // Newest version folder first ("7" before "6", "7-preview" after "7").
        dirs.sort_by(|a, b| b.cmp(a));
        dirs
    };

    let mut program_files_versions = Vec::new();
    let mut package_dirs = Vec::new();
    for root in &program_files {
        program_files_versions.extend(subdirs(&root.join("PowerShell"), &|_| true));
        // MSIX install root; usually not listable without admin rights.
        package_dirs.extend(subdirs(
            &root.join("WindowsApps"),
            &is_powershell_package_dir,
        ));
    }
    if let Some(local) = &local_app_data {
        package_dirs.extend(subdirs(
            &local.join("Microsoft").join("WindowsApps"),
            &is_powershell_package_dir,
        ));
    }

    let search = PowerShellSearch {
        path_dirs,
        local_app_data,
        program_files,
        program_files_versions,
        package_dirs,
        app_paths: registry::app_paths(&["pwsh.exe", "powershell.exe"]),
    };
    collect_powershells(
        &search,
        // App execution aliases are reparse points that `metadata` cannot follow,
        // so also accept anything `symlink_metadata` can see.
        |p| p.is_file() || std::fs::symlink_metadata(p).is_ok(),
        |p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()),
    )
}

#[cfg(windows)]
mod registry {
    use super::clean_app_path_value;
    use std::path::PathBuf;
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ,
        RRF_RT_REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn default_value(root: HKEY, subkey: &str) -> Option<String> {
        let subkey = wide(subkey);
        let mut buf = vec![0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: pointers reference live, correctly sized buffers; read-only query
        // of the key's default value (null value name).
        let status = unsafe {
            RegGetValueW(
                root,
                subkey.as_ptr(),
                std::ptr::null(),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        let len = (size as usize / 2).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..len]);
        Some(text.trim_end_matches('\0').to_string())
    }

    pub(super) fn app_paths(names: &[&str]) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for name in names {
            let subkey = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{name}");
            for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
                if let Some(path) =
                    default_value(root, &subkey).and_then(|v| clean_app_path_value(&v))
                {
                    out.push(path);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(path: &str, source: PowerShellSource) -> PowerShellCandidate {
        let path = PathBuf::from(path);
        PowerShellCandidate {
            edition: powershell_edition(&path).unwrap(),
            path,
            source,
        }
    }

    fn identity(p: &Path) -> PathBuf {
        p.to_path_buf()
    }

    #[test]
    fn classifies_editions_by_name_and_folder() {
        let ed = |p: &str| powershell_edition(Path::new(p));
        assert_eq!(
            ed(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            Some(PowerShellEdition::Core)
        );
        assert_eq!(
            ed(r"C:\Program Files\PowerShell\7-preview\pwsh.exe"),
            Some(PowerShellEdition::CorePreview)
        );
        assert_eq!(
            ed(r"C:\Users\a\AppData\Local\Microsoft\WindowsApps\pwsh-preview.exe"),
            Some(PowerShellEdition::CorePreview)
        );
        assert_eq!(
            ed(r"C:\Windows\System32\WindowsPowerShell\v1.0\PowerShell.EXE"),
            Some(PowerShellEdition::Windows)
        );
        assert_eq!(ed("pwsh"), Some(PowerShellEdition::Core));
        assert_eq!(ed(r"C:\Windows\System32\cmd.exe"), None);
        assert_eq!(ed(r"C:\tools\pwshell.exe"), None);
    }

    #[test]
    fn dedup_key_ignores_case_separators_prefix_and_trailing_slash() {
        let a = powershell_dedup_key(Path::new(r"\\?\C:\Program Files\PowerShell\7\pwsh.exe"));
        let b = powershell_dedup_key(Path::new("c:/program files/powershell/7/PWSH.EXE"));
        assert_eq!(a, b);
        assert_eq!(
            powershell_dedup_key(Path::new(r"C:\Tools\")),
            powershell_dedup_key(Path::new(r"c:\tools"))
        );
        assert_eq!(powershell_dedup_key(Path::new(r"C:\")), r"c:\");
        assert_eq!(
            powershell_dedup_key(Path::new(r"\\?\UNC\server\share\pwsh.exe")),
            r"\\server\share\pwsh.exe"
        );
    }

    #[test]
    fn prefers_pwsh_7_over_windows_powershell_whatever_the_order() {
        let ranked = rank_powershells(
            vec![
                cand(
                    r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
                    PowerShellSource::Path,
                ),
                cand(
                    r"C:\Program Files\PowerShell\7-preview\pwsh.exe",
                    PowerShellSource::ProgramFiles,
                ),
                cand(
                    r"C:\Users\a\AppData\Local\Microsoft\WindowsApps\pwsh.exe",
                    PowerShellSource::StoreAlias,
                ),
            ],
            identity,
        );
        let editions: Vec<_> = ranked.iter().map(|c| c.edition).collect();
        assert_eq!(
            editions,
            vec![
                PowerShellEdition::Core,
                PowerShellEdition::CorePreview,
                PowerShellEdition::Windows
            ]
        );
        assert_eq!(ranked[0].source, PowerShellSource::StoreAlias);
    }

    #[test]
    fn same_binary_from_several_sources_appears_once_with_best_source() {
        let ranked = rank_powershells(
            vec![
                cand(
                    r"C:\Program Files\PowerShell\7\pwsh.exe",
                    PowerShellSource::AppPaths,
                ),
                cand(
                    r"c:\program files\powershell\7\PWSH.exe",
                    PowerShellSource::Path,
                ),
                cand(
                    r"C:/Program Files/PowerShell/7/pwsh.exe",
                    PowerShellSource::ProgramFiles,
                ),
            ],
            identity,
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].source, PowerShellSource::Path);
        assert_eq!(ranked[0].program(), "PWSH.exe");
    }

    #[test]
    fn canonical_mapping_collapses_alias_into_its_target() {
        let target = r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.4.6.0_x64__8wekyb3d8bbwe\pwsh.exe";
        let alias = r"C:\Users\a\AppData\Local\Microsoft\WindowsApps\pwsh.exe";
        let canonical = |p: &Path| {
            if p == Path::new(alias) {
                PathBuf::from(target)
            } else {
                p.to_path_buf()
            }
        };
        let ranked = rank_powershells(
            vec![
                cand(target, PowerShellSource::StorePackage),
                cand(alias, PowerShellSource::StoreAlias),
            ],
            canonical,
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].source, PowerShellSource::StoreAlias);
        assert_eq!(ranked[0].program(), alias);
    }

    #[test]
    fn path_order_is_kept_between_equal_candidates() {
        let ranked = rank_powershells(
            vec![
                cand(r"D:\tools\pwsh\pwsh.exe", PowerShellSource::Path),
                cand(
                    r"C:\Program Files\PowerShell\7\pwsh.exe",
                    PowerShellSource::Path,
                ),
            ],
            identity,
        );
        assert_eq!(ranked[0].path, PathBuf::from(r"D:\tools\pwsh\pwsh.exe"));
        assert_eq!(ranked.len(), 2);
    }

    #[test]
    fn store_pwsh_outside_path_is_found_without_duplicates() {
        let search = PowerShellSearch {
            path_dirs: vec![
                PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0"),
                // WindowsApps is often on PATH too: same alias, must not repeat.
                PathBuf::from(r"C:\Users\a\AppData\Local\Microsoft\WindowsApps"),
            ],
            local_app_data: Some(PathBuf::from(r"C:\Users\a\AppData\Local")),
            package_dirs: vec![PathBuf::from(
                r"C:\Users\a\AppData\Local\Microsoft\WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe",
            )],
            ..Default::default()
        };
        let existing = [
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            r"C:\Users\a\AppData\Local\Microsoft\WindowsApps\pwsh.exe",
            r"C:\Users\a\AppData\Local\Microsoft\WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe\pwsh.exe",
        ];
        // Both aliases point at the same MSIX binary.
        let canonical = |p: &Path| {
            if p.to_string_lossy().contains("WindowsApps") {
                PathBuf::from(
                    r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.5.0.0_x64__8wekyb3d8bbwe\pwsh.exe",
                )
            } else {
                p.to_path_buf()
            }
        };
        let found = collect_powershells(
            &search,
            |p| {
                existing
                    .iter()
                    .any(|e| powershell_dedup_key(Path::new(e)) == powershell_dedup_key(p))
            },
            canonical,
        );
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].edition, PowerShellEdition::Core);
        assert_eq!(found[0].program(), "pwsh.exe");
        assert_eq!(found[1].edition, PowerShellEdition::Windows);
        assert_eq!(found[1].program(), "powershell.exe");
    }

    #[test]
    fn missing_binaries_and_unknown_names_are_skipped() {
        let search = PowerShellSearch {
            path_dirs: vec![PathBuf::from(r"C:\bin")],
            program_files_versions: vec![PathBuf::from(r"C:\Program Files\PowerShell\7")],
            app_paths: vec![
                PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe"),
                PathBuf::from(r"C:\weird\notashell.exe"),
            ],
            ..Default::default()
        };
        assert!(collect_powershells(&search, |_| false, identity).is_empty());
        let found = collect_powershells(&search, |_| true, identity);
        // PATH pwsh, pwsh-preview, powershell + Program Files pwsh; App Paths
        // pwsh duplicates Program Files and the unknown exe is ignored.
        assert_eq!(found.len(), 4);
        assert_eq!(found[0].path, PathBuf::from(r"C:\bin").join("pwsh.exe"));
        assert_eq!(found[0].program(), "pwsh.exe");
        assert_eq!(found[1].source, PowerShellSource::ProgramFiles);
        assert_eq!(
            powershell_dedup_key(Path::new(&found[1].program())),
            powershell_dedup_key(Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe"))
        );
        assert!(found.iter().all(|c| c.source != PowerShellSource::AppPaths));
    }

    #[test]
    fn package_dir_and_app_path_values_are_parsed() {
        assert!(is_powershell_package_dir(
            "Microsoft.PowerShell_8wekyb3d8bbwe"
        ));
        assert!(is_powershell_package_dir(
            "microsoft.powershellpreview_8wekyb3d8bbwe"
        ));
        assert!(!is_powershell_package_dir(
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe"
        ));
        assert_eq!(
            clean_app_path_value("  \"C:\\Program Files\\PowerShell\\7\\pwsh.exe\"\0"),
            Some(PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe"))
        );
        assert_eq!(clean_app_path_value("  "), None);
        assert_eq!(clean_app_path_value("\"\""), None);
    }

    #[test]
    fn discovery_is_empty_off_windows() {
        if !cfg!(windows) {
            assert!(discovered_powershells().is_empty());
            assert!(preferred_pwsh().is_none());
        }
    }
}
