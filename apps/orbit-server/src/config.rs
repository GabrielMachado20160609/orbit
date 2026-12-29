//! `orbit-server` configuration (`config.toml`) and resolution of the state/runtime directories.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use directories::BaseDirs;
use serde::{Deserialize, Serialize};

/// Environment variable that points to the server `config.toml` file.
pub const CONFIG_ENV: &str = "ORBIT_SERVER_CONFIG";
/// Environment variable for the state directory (or systemd's `$STATE_DIRECTORY`).
pub const STATE_DIR_ENV: &str = "ORBIT_SERVER_STATE_DIR";

/// A project declared in `[[workspace]]` in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceConfig {
    pub name: String,
    pub path: PathBuf,
    #[serde(default)]
    pub linked_vaults: Vec<PathBuf>,
    /// Accept the vault links that this repository declares in `.orbit/project.toml`. They are
    /// looked up in the server's `vaults`.
    #[serde(default)]
    pub trust_repo_vault_links: bool,
}

/// Main configuration loaded from `$ORBIT_SERVER_CONFIG` or `~/.config/orbit-server/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// `orbit-relay` address (e.g. `https://orbit-relay.example.com`).
    pub relay_url: String,
    /// Name announced in `Hello` to the phone and the desktop app.
    pub server_name: String,
    /// Root folders where new workspaces may be created remotely (`CreateWorkspace`).
    pub allowed_roots: Vec<PathBuf>,
    /// Optional limit of concurrent sessions (`None` or `Some(0)` = no artificial limit).
    pub max_sessions: Option<usize>,
    /// Default shell for new terminals (`None` uses `$SHELL` / `/bin/bash` / `/bin/sh`).
    pub default_shell: Option<String>,
    /// Global Obsidian vaults exposed in the Notes tab.
    pub vaults: Vec<PathBuf>,
    /// The request queue carries on by itself after the server restarts. Turned off, it comes back
    /// paused. What the person paused, or what stopped halfway, waits for them either way.
    pub resume_queue_after_restart: bool,
    /// Projects the server opens at start.
    #[serde(default, rename = "workspace")]
    pub workspaces: Vec<WorkspaceConfig>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            relay_url: String::new(),
            server_name: default_server_name(),
            allowed_roots: Vec::new(),
            max_sessions: None,
            default_shell: None,
            vaults: Vec::new(),
            resume_queue_after_restart: false,
            workspaces: Vec::new(),
        }
    }
}

impl ServerConfig {
    /// Loads the configuration from `path` (error if the file does not exist or is invalid).
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read configuration {}: {e}", path.display()))?;
        Self::parse(&raw).map_err(|e| format!("TOML error in {}: {e}", path.display()))
    }

    /// The single `config.toml` parser (used by `load` and `check_config`), already with the
    /// normalizations the server applies at start.
    fn parse(raw: &str) -> Result<Self, toml::de::Error> {
        let mut cfg: Self = toml::from_str(raw)?;
        cfg.relay_url = cfg.relay_url.trim().trim_end_matches('/').to_string();
        if cfg.server_name.trim().is_empty() {
            cfg.server_name = default_server_name();
        }
        Ok(cfg)
    }

    /// Validates required fields before starting the server.
    pub fn validate(&self) -> Result<(), String> {
        if self.relay_url.is_empty() {
            return Err("Set `relay_url` in the orbit-server config.toml.".to_string());
        }
        let ok_scheme = self.relay_url.starts_with("https://")
            || self.relay_url.starts_with("wss://")
            || self.relay_url.starts_with("http://127.0.0.1")
            || self.relay_url.starts_with("http://localhost")
            || self.relay_url.starts_with("ws://127.0.0.1")
            || self.relay_url.starts_with("ws://localhost");
        if !ok_scheme {
            return Err(
                "relay_url must use https:// or wss:// (http:// only on localhost).".to_string(),
            );
        }
        Ok(())
    }

    /// Effective session limit (`None` when unlimited).
    pub fn effective_max_sessions(&self) -> Option<usize> {
        self.max_sessions.filter(|&n| n > 0)
    }
}

/// Top-level keys accepted in `config.toml` (mirrors the fields of `ServerConfig`).
const KNOWN_CONFIG_KEYS: &[&str] = &[
    "relay_url",
    "server_name",
    "allowed_roots",
    "max_sessions",
    "default_shell",
    "vaults",
    "resume_queue_after_restart",
    "workspace",
];

/// Keys accepted in each `[[workspace]]` (mirrors `WorkspaceConfig`).
const KNOWN_WORKSPACE_KEYS: &[&str] = &["name", "path", "linked_vaults", "trust_repo_vault_links"];

/// Summary of a successful `check-config`, for the CLI to print. It carries no secret: `relay_url`
/// goes as configured and whoever prints it sanitizes it (see `control::sanitize_relay_url`),
/// because a token may have been embedded in it by mistake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigCheckReport {
    pub config_path: PathBuf,
    pub server_name: String,
    pub relay_url: String,
    pub allowed_roots: Vec<PathBuf>,
    pub workspaces: usize,
    pub vaults: usize,
    /// Problems that do not stop the server from starting (the exit code stays 0).
    pub warnings: Vec<String>,
}

/// Arguments accepted after `orbit-server check-config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckConfigArgs {
    pub config_path: Option<PathBuf>,
}

/// Reads the arguments after `check-config`: only `--config PATH`. An unknown argument or
/// `--config` without a value is a usage error, so that a typo does not silently validate another
/// file (the default one).
pub fn parse_check_config_args(args: &[String]) -> Result<CheckConfigArgs, String> {
    let mut parsed = CheckConfigArgs { config_path: None };
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--config" => {
                let value = iter
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| {
                        "Usage: orbit-server check-config [--config PATH]".to_string()
                    })?;
                parsed.config_path = Some(PathBuf::from(value));
            }
            other => {
                return Err(format!(
                    "Unknown argument for check-config: {other}. \
                     Usage: orbit-server check-config [--config PATH]"
                ));
            }
        }
    }
    Ok(parsed)
}

/// Validates the `config.toml` at `path` without starting the server: opens no socket, does not
/// connect to the relay and creates no directory or file.
///
/// Reuses the `ServerConfig::load` parser and the `validate()` that `run` uses, and adds what only
/// makes sense to check before starting: unknown keys (a typo such as `allowed_root` would be
/// silently ignored by serde), each `allowed_roots` existing as a directory with an absolute path,
/// and the paths of `[[workspace]]`/`vaults`. All problems are collected at once; no value from the
/// file is echoed in the messages (only key names and paths), so that a secret embedded in
/// `relay_url` does not leak, not even in a TOML syntax error, whose `Display` includes the line.
pub fn check_config(path: &Path) -> Result<ConfigCheckReport, Vec<String>> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(vec![format!(
                "Configuration file not found: {}. Create config.toml \
                 (example in docs/SERVER.md) or point to another one with --config PATH / \
                 $ORBIT_SERVER_CONFIG.",
                path.display()
            )]);
        }
        Err(e) => {
            return Err(vec![format!(
                "Failed to read configuration {}: {e}. Check the file \
                 permissions for the user that runs orbit-server.",
                path.display()
            )]);
        }
    };

    let mut problems: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // Unknown keys: the typed parser ignores them, so check the raw table. If the TOML does not
    // even parse as a value, the typed parser error below already covers it.
    if let Ok(toml::Value::Table(table)) = raw.parse::<toml::Value>() {
        for key in table.keys() {
            if !KNOWN_CONFIG_KEYS.contains(&key.as_str()) {
                problems.push(format!(
                    "Unknown key `{key}` in config.toml (the server would ignore \
                     it). Accepted keys: {}.",
                    KNOWN_CONFIG_KEYS.join(", ")
                ));
            }
        }
        if let Some(toml::Value::Array(workspaces)) = table.get("workspace") {
            for (index, workspace) in workspaces.iter().enumerate() {
                if let toml::Value::Table(workspace) = workspace {
                    for key in workspace.keys() {
                        if !KNOWN_WORKSPACE_KEYS.contains(&key.as_str()) {
                            problems.push(format!(
                                "Unknown key `{key}` in [[workspace]] number {} \
                                 (the server would ignore it). Accepted keys: {}.",
                                index + 1,
                                KNOWN_WORKSPACE_KEYS.join(", ")
                            ));
                        }
                    }
                }
            }
        }
    }

    let cfg = match ServerConfig::parse(&raw) {
        Ok(cfg) => cfg,
        Err(e) => {
            // Only the message and the position: the full `Display` of the error includes the line,
            // which may contain an embedded secret.
            let position = e
                .span()
                .and_then(|span| line_col(&raw, span.start))
                .map(|(line, col)| format!(" (line {line}, column {col})"))
                .unwrap_or_default();
            problems.push(format!(
                "TOML error in {}{position}: {}",
                path.display(),
                e.message()
            ));
            return Err(problems);
        }
    };

    if let Err(e) = cfg.validate() {
        problems.push(e);
    }

    if cfg.allowed_roots.is_empty() {
        warnings.push(
            "`allowed_roots` is empty or missing: creating a new workspace from the \
             phone/browser is disabled (the declared [[workspace]] entries \
             still apply)."
                .to_string(),
        );
    }
    let mut seen_roots: Vec<PathBuf> = Vec::new();
    for root in &cfg.allowed_roots {
        check_allowed_root(root, &mut problems, &mut warnings);
        let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if seen_roots.contains(&canonical) {
            warnings.push(format!(
                "`allowed_roots` repeats {}: the duplicate is harmless, but can be removed.",
                root.display()
            ));
        } else {
            seen_roots.push(canonical);
        }
    }

    let mut seen_names: Vec<&str> = Vec::new();
    for workspace in &cfg.workspaces {
        if workspace.name.trim().is_empty() {
            problems.push(format!(
                "[[workspace]] with an empty `name` (path {}): give the project a name.",
                workspace.path.display()
            ));
        } else if seen_names.contains(&workspace.name.as_str()) {
            warnings.push(format!(
                "Two [[workspace]] entries named `{}`: the phone may show the \
                 two alike; rename one of them.",
                workspace.name
            ));
        } else {
            seen_names.push(workspace.name.as_str());
        }
        check_declared_dir(
            &format!("[[workspace]] `{}`", workspace.name),
            &workspace.path,
            &mut problems,
            &mut warnings,
        );
        for vault in &workspace.linked_vaults {
            check_declared_dir("`linked_vaults`", vault, &mut problems, &mut warnings);
        }
    }
    for vault in &cfg.vaults {
        check_declared_dir("`vaults`", vault, &mut problems, &mut warnings);
    }

    if let Some(shell) = cfg
        .default_shell
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let shell_path = Path::new(shell);
        if shell_path.is_absolute() && !shell_path.exists() {
            warnings.push(format!(
                "`default_shell` points to {shell}, which does not exist on this \
                 machine: new terminals will fail to open."
            ));
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = fs::metadata(path) {
            if metadata.permissions().mode() & 0o007 != 0 {
                warnings.push(format!(
                    "{} is accessible to other users of this machine. If it \
                     holds anything sensitive, tighten it with `chmod 0640` and the group of \
                     the server user.",
                    path.display()
                ));
            }
        }
    }

    if problems.is_empty() {
        Ok(ConfigCheckReport {
            config_path: path.to_path_buf(),
            server_name: cfg.server_name,
            relay_url: cfg.relay_url,
            allowed_roots: cfg.allowed_roots,
            workspaces: cfg.workspaces.len(),
            vaults: cfg.vaults.len(),
            warnings,
        })
    } else {
        Err(problems)
    }
}

/// An `allowed_roots` entry must be an existing directory with an absolute path: `CreateWorkspace`
/// confines paths against it (canonicalized).
fn check_allowed_root(root: &Path, problems: &mut Vec<String>, warnings: &mut Vec<String>) {
    if root.as_os_str().is_empty() {
        problems.push(
            "`allowed_roots` has an empty path: remove the entry or point it \
             to the projects folder."
                .to_string(),
        );
        return;
    }
    if !root.is_absolute() {
        problems.push(format!(
            "`allowed_roots` with relative path {}: use the absolute path \
             (e.g. /home/orbit/projects), otherwise it depends on the folder the \
             server was started from.",
            root.display()
        ));
        return;
    }
    if root == Path::new("/") {
        warnings.push(
            "`allowed_roots` includes `/`: this allows creating a workspace in \
             any folder of the machine. Point it only to the projects folder."
                .to_string(),
        );
    }
    match fs::metadata(root) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => problems.push(format!(
            "`allowed_roots` {} exists but is not a directory: point it to the \
             folder that contains the projects.",
            root.display()
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => problems.push(format!(
            "`allowed_roots` {} does not exist: create the folder (owned by the \
             server user) or fix the path in config.toml.",
            root.display()
        )),
        Err(e) => problems.push(format!(
            "Could not check `allowed_roots` {}: {e}. Check the \
             permissions for the user that runs orbit-server.",
            root.display()
        )),
    }
}

/// Path declared in `[[workspace]]`/`vaults`: relative is an error (it depends on the service
/// working directory); missing is a warning, because the server starts anyway and only records the
/// workspace that does not exist.
fn check_declared_dir(
    label: &str,
    dir: &Path,
    problems: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    if !dir.is_absolute() {
        problems.push(format!(
            "{label} with relative path {}: use the absolute path.",
            dir.display()
        ));
    } else if !dir.is_dir() {
        warnings.push(format!(
            "{label} {} does not exist or is not a directory: the server starts, \
             but this project/vault stays unavailable until the folder exists.",
            dir.display()
        ));
    }
}

/// Line and column (1-based) of byte `offset` in `raw`, to point at the syntax error without
/// echoing the line.
fn line_col(raw: &str, offset: usize) -> Option<(usize, usize)> {
    let prefix = raw.get(..offset.min(raw.len()))?;
    let line = prefix.matches('\n').count() + 1;
    let col = prefix
        .rsplit('\n')
        .next()
        .map_or(1, |tail| tail.chars().count() + 1);
    Some((line, col))
}

fn default_server_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "Orbit Server".to_string())
}

/// Default configuration file path: `$ORBIT_SERVER_CONFIG` or `~/.config/orbit-server/config.toml`.
pub fn default_config_path() -> PathBuf {
    if let Some(env) = std::env::var_os(CONFIG_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(env);
    }
    if let Some(base) = BaseDirs::new() {
        return base
            .home_dir()
            .join(".config")
            .join("orbit-server")
            .join("config.toml");
    }
    PathBuf::from("orbit-server.toml")
}

/// State directory: `$ORBIT_SERVER_STATE_DIR`, `$STATE_DIRECTORY` (systemd) or
/// `~/.local/state/orbit-server`.
pub fn default_state_dir() -> PathBuf {
    for var in [STATE_DIR_ENV, "STATE_DIRECTORY"] {
        if let Some(val) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            // systemd may list several paths separated by `:`; we use the first one.
            let text = val.to_string_lossy();
            if let Some(first) = text.split(':').find(|s| !s.is_empty()) {
                return PathBuf::from(first);
            }
        }
    }
    if let Some(base) = BaseDirs::new() {
        return base
            .home_dir()
            .join(".local")
            .join("state")
            .join("orbit-server");
    }
    PathBuf::from(".orbit-server-state")
}

/// Path of the local Unix control socket: `$RUNTIME_DIRECTORY/orbit-server.sock`,
/// `$XDG_RUNTIME_DIR/orbit-server.sock` or `/tmp/orbit-server-<uid>.sock`.
pub fn default_socket_path() -> PathBuf {
    if let Some(val) = std::env::var_os("ORBIT_SERVER_SOCKET").filter(|v| !v.is_empty()) {
        return PathBuf::from(val);
    }
    for var in ["RUNTIME_DIRECTORY", "XDG_RUNTIME_DIR"] {
        if let Some(val) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            let text = val.to_string_lossy();
            if let Some(first) = text.split(':').find(|s| !s.is_empty()) {
                return PathBuf::from(first).join("orbit-server.sock");
            }
        }
    }
    let suffix = crate::security::current_uid().unwrap_or(0);
    std::env::temp_dir().join(format!("orbit-server-{suffix}.sock"))
}

/// Ensures the directory exists with 0700 permission on Unix.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toml_config_with_workspaces_and_unlimited_default() {
        let dir = std::env::temp_dir().join(format!("orbit-srv-cfg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        fs::write(
            &file,
            r#"
relay_url = "https://relay.example.com/"
server_name = "Oracle ARM"
allowed_roots = ["/srv/projects"]

[[workspace]]
name = "orbit"
path = "/srv/projects/orbit"
"#,
        )
        .unwrap();

        let cfg = ServerConfig::load(&file).unwrap();
        assert_eq!(cfg.relay_url, "https://relay.example.com");
        assert_eq!(cfg.server_name, "Oracle ARM");
        assert_eq!(cfg.effective_max_sessions(), None);
        assert_eq!(cfg.workspaces.len(), 1);
        assert_eq!(cfg.workspaces[0].name, "orbit");
        assert!(cfg.validate().is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    fn temp_config(name: &str, contents: &str) -> (PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("orbit-srv-check-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        fs::write(&file, contents).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        }
        (dir, file)
    }

    #[test]
    fn parses_check_config_args() {
        assert_eq!(
            parse_check_config_args(&[]).unwrap(),
            CheckConfigArgs { config_path: None }
        );
        assert_eq!(
            parse_check_config_args(&["--config".to_string(), "/tmp/c.toml".to_string()]).unwrap(),
            CheckConfigArgs {
                config_path: Some(PathBuf::from("/tmp/c.toml"))
            }
        );
        assert!(parse_check_config_args(&["--confg".to_string()]).is_err());
        assert!(parse_check_config_args(&["--config".to_string()]).is_err());
        assert!(parse_check_config_args(&["--config".to_string(), "--json".to_string()]).is_err());
    }

    #[test]
    fn check_config_accepts_valid_temp_config() {
        let (dir, file) = temp_config("valid", "");
        let projects = dir.join("projects");
        let workspace = projects.join("orbit");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(
            &file,
            format!(
                "relay_url = \"https://relay.example.com/\"\n\
                 server_name = \"Test\"\n\
                 allowed_roots = [{:?}]\n\n\
                 [[workspace]]\nname = \"orbit\"\npath = {:?}\n",
                projects.to_string_lossy(),
                workspace.to_string_lossy()
            ),
        )
        .unwrap();

        let report = check_config(&file).unwrap();
        assert_eq!(report.config_path, file);
        assert_eq!(report.server_name, "Test");
        assert_eq!(report.relay_url, "https://relay.example.com");
        assert_eq!(report.allowed_roots, [projects]);
        assert_eq!(report.workspaces, 1);
        assert_eq!(report.vaults, 0);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_config_rejects_invalid_toml_without_echoing_secret() {
        // Even with a credential embedded in relay_url, the syntax error cannot echo the line (the
        // toml `Display` carries the snippet).
        let (dir, file) = temp_config(
            "invalid",
            "relay_url = \"https://secret-user:test-secret@relay.example.com\"\n\
             allowed_roots = [\n",
        );
        let problems = check_config(&file).unwrap_err();
        let joined = problems.join("\n");
        assert!(joined.contains("TOML error"), "{joined}");
        assert!(joined.contains("line"), "{joined}");
        assert!(!joined.contains("test-secret"), "{joined}");
        assert!(!joined.contains("secret-user"), "{joined}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_config_rejects_missing_allowed_root_and_collects_problems() {
        let (dir, file) = temp_config("missing-root", "");
        let missing = dir.join("does-not-exist");
        fs::write(
            &file,
            format!(
                "relay_url = \"http://relay.example.com\"\n\
                 allowed_root = [{:?}]\n\
                 allowed_roots = [{:?}, \"relative/projects\"]\n",
                missing.to_string_lossy(),
                missing.to_string_lossy()
            ),
        )
        .unwrap();

        let problems = check_config(&file).unwrap_err();
        let joined = problems.join("\n");
        // All at once: relay without https, misspelled key, missing root and relative root, each
        // one saying what to fix.
        assert!(problems.len() >= 4, "{joined}");
        assert!(joined.contains("https://"), "{joined}");
        assert!(joined.contains("`allowed_root`"), "{joined}");
        assert!(joined.contains(&missing.display().to_string()), "{joined}");
        assert!(joined.contains("does not exist"), "{joined}");
        assert!(joined.contains("relative"), "{joined}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_config_rejects_missing_file_and_root_that_is_file() {
        let (dir, file) = temp_config("root-file", "");
        let problems = check_config(&dir.join("no-config.toml")).unwrap_err();
        assert!(problems[0].contains("not found"), "{problems:?}");
        assert!(problems[0].contains("--config"), "{problems:?}");

        fs::write(
            &file,
            format!(
                "relay_url = \"https://relay.example.com\"\nallowed_roots = [{:?}]\n",
                file.to_string_lossy()
            ),
        )
        .unwrap();
        let problems = check_config(&file).unwrap_err();
        assert!(
            problems.iter().any(|p| p.contains("is not a directory")),
            "{problems:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_config_warns_when_allowed_roots_absent() {
        // Without allowed_roots the server starts (it just does not create remote workspaces): it
        // is a warning, not an error.
        let (dir, file) = temp_config("no-roots", "relay_url = \"https://relay.example.com\"\n");
        let report = check_config(&file).unwrap();
        assert!(report.allowed_roots.is_empty());
        assert!(
            report.warnings.iter().any(|w| w.contains("allowed_roots")),
            "{:?}",
            report.warnings
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_non_https_remote_relay_url() {
        let cfg = ServerConfig {
            relay_url: "http://relay.example.com".into(),
            ..Default::default()
        };
        assert!(cfg.validate().is_err());

        let local = ServerConfig {
            relay_url: "http://127.0.0.1:8787".into(),
            ..Default::default()
        };
        assert!(local.validate().is_ok());
    }
}
