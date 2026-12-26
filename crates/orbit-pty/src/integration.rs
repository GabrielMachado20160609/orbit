use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Embedded Bash shell integration script (OSC 133 + OSC 633;P CWD).
pub const BASH_INTEGRATION_SCRIPT: &str = include_str!("../scripts/orbit_bash.sh");
/// Embedded Zsh shell integration script (OSC 133 + OSC 633;P CWD).
pub const ZSH_INTEGRATION_SCRIPT: &str = include_str!("../scripts/orbit_zsh.zsh");
/// Embedded PowerShell (pwsh 7+ and Windows PowerShell 5.1) integration script.
pub const PWSH_INTEGRATION_SCRIPT: &str = include_str!("../scripts/orbit_pwsh.ps1");
/// Embedded fish integration script (sourced through `--init-command`, after the user's config).
pub const FISH_INTEGRATION_SCRIPT: &str = include_str!("../scripts/orbit_fish.fish");

/// Integração enxuta, numa linha, para um shell que o Orbit não abriu (SSH, `docker exec`,
/// `bash` dentro de outro shell). Só marca prompt, comando, saída e pasta (OSC 133 / 633).
pub const REMOTE_BASH_LOADER: &str = include_str!("../scripts/orbit_remote_bash.sh");
/// Mesma coisa para zsh.
pub const REMOTE_ZSH_LOADER: &str = include_str!("../scripts/orbit_remote_zsh.zsh");

/// Linha que, digitada num shell bash ou zsh já aberto, liga os blocos do Orbit nele sem
/// gravar arquivo. Começa com espaço para ficar fora do histórico quando o shell ignora
/// essas linhas. Em outro shell, só imprime `unsupported`.
pub fn remote_integration_command(unsupported: &str) -> String {
    format!(
        " if [ -n \"${{ZSH_VERSION:-}}\" ]; then eval {zsh}; elif [ -n \"${{BASH_VERSION:-}}\" ]; then eval {bash}; else echo {msg}; fi",
        zsh = sh_single_quote(REMOTE_ZSH_LOADER.trim()),
        bash = sh_single_quote(REMOTE_BASH_LOADER.trim()),
        msg = sh_single_quote(unsupported),
    )
}

fn sh_single_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Recognized shell families for automatic OSC 133 shell integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
    PowerShell,
    Other,
}

/// Detect the shell family from an executable name or path (cross-platform `/` and `\`).
pub fn detect_shell_kind(program: &str) -> ShellKind {
    let trimmed = program.trim();
    if trimmed.is_empty() {
        return ShellKind::Other;
    }

    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let stem = base
        .strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".EXE"))
        .unwrap_or(base)
        .to_ascii_lowercase();

    match stem.as_str() {
        "bash" => ShellKind::Bash,
        "zsh" => ShellKind::Zsh,
        "fish" => ShellKind::Fish,
        "pwsh" | "pwsh-preview" | "powershell" => ShellKind::PowerShell,
        _ => ShellKind::Other,
    }
}

/// Windows default shell: PowerShell 7 on `PATH` first, then a PowerShell 7 found
/// outside `PATH` (Store/MSIX alias, `Program Files`, `App Paths`), then Windows
/// PowerShell 5.1, then `COMSPEC`.
pub fn resolve_windows_default_shell(
    path_has_pwsh: bool,
    discovered_pwsh: Option<&str>,
    path_has_powershell: bool,
    comspec: Option<&str>,
) -> (String, Vec<String>) {
    if !path_has_pwsh {
        if let Some(program) = discovered_pwsh.map(str::trim).filter(|s| !s.is_empty()) {
            return (program.to_string(), vec!["-NoLogo".to_string()]);
        }
    }
    resolve_default_shell_from(
        true,
        None,
        path_has_pwsh,
        path_has_powershell,
        comspec,
        false,
    )
}

/// Pure, testable default-shell resolver for both Windows and Unix environments.
pub fn resolve_default_shell_from(
    is_windows: bool,
    env_shell: Option<&str>,
    path_has_pwsh: bool,
    path_has_powershell: bool,
    comspec: Option<&str>,
    has_bin_bash: bool,
) -> (String, Vec<String>) {
    if is_windows {
        if path_has_pwsh {
            return ("pwsh.exe".to_string(), vec!["-NoLogo".to_string()]);
        }
        if path_has_powershell {
            return ("powershell.exe".to_string(), vec!["-NoLogo".to_string()]);
        }
        let fallback = comspec
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("cmd.exe");
        return (fallback.to_string(), Vec::new());
    }

    if let Some(shell) = env_shell.map(str::trim).filter(|s| !s.is_empty()) {
        return (shell.to_string(), Vec::new());
    }

    if has_bin_bash {
        ("/bin/bash".to_string(), Vec::new())
    } else {
        ("/bin/sh".to_string(), Vec::new())
    }
}

/// Detect the default interactive shell for the current operating system.
///
/// - Windows: `pwsh.exe` if found in `PATH`, otherwise `powershell.exe`, otherwise `COMSPEC`/`cmd.exe`.
/// - Unix: `$SHELL` if set and non-empty, otherwise `/bin/bash` if present, otherwise `/bin/sh`.
pub fn default_shell() -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        let has_in_path = |exe: &str| {
            std::env::var_os("PATH")
                .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(exe).is_file()))
                .unwrap_or(false)
        };
        let comspec = std::env::var("COMSPEC").ok();
        let discovered = crate::powershell::preferred_pwsh().map(|c| c.program());
        resolve_windows_default_shell(
            has_in_path("pwsh.exe"),
            discovered.as_deref(),
            has_in_path("powershell.exe"),
            comspec.as_deref(),
        )
    }

    #[cfg(not(windows))]
    {
        let env_shell = std::env::var("SHELL").ok();
        resolve_default_shell_from(
            false,
            env_shell.as_deref(),
            false,
            false,
            None,
            Path::new("/bin/bash").exists(),
        )
    }
}

/// Resolved command line and environment variables to launch a shell with OSC 133 integration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellLaunchPlan {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub shell_kind: ShellKind,
    pub integration_active: bool,
}

/// Default persistent/temp directory used by Orbit to store materialized shell integration scripts.
pub fn default_integration_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            if !local_app_data.is_empty() {
                return PathBuf::from(local_app_data)
                    .join("orbit")
                    .join("shell-integration");
            }
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(xdg_data) = std::env::var_os("XDG_DATA_HOME") {
            if !xdg_data.is_empty() {
                return PathBuf::from(xdg_data)
                    .join("orbit")
                    .join("shell-integration");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("orbit")
                    .join("shell-integration");
            }
        }
    }

    std::env::temp_dir().join("orbit-shell-integration")
}

/// Build a [`ShellLaunchPlan`] that automatically injects Orbit's OSC 133 integration
/// for Bash, Zsh, fish, and PowerShell without clobbering existing user rc/profile/prompt configs.
pub fn prepare_shell_launch(
    program: &str,
    base_args: &[String],
    integration_dir: &Path,
    enabled: bool,
) -> io::Result<ShellLaunchPlan> {
    let orig_zdotdir = std::env::var("ZDOTDIR").ok();
    prepare_shell_launch_with_zdotdir(
        program,
        base_args,
        integration_dir,
        enabled,
        orig_zdotdir.as_deref(),
    )
}

pub fn prepare_shell_launch_with_zdotdir(
    program: &str,
    base_args: &[String],
    integration_dir: &Path,
    enabled: bool,
    orig_zdotdir: Option<&str>,
) -> io::Result<ShellLaunchPlan> {
    let shell_kind = detect_shell_kind(program);
    let passthrough = || ShellLaunchPlan {
        program: program.to_string(),
        args: base_args.to_vec(),
        env: Vec::new(),
        shell_kind,
        integration_active: false,
    };

    if !enabled {
        return Ok(passthrough());
    }

    match shell_kind {
        ShellKind::Bash => {
            if has_flag(base_args, &["-c", "--rcfile", "--norc", "--noprofile"]) {
                return Ok(passthrough());
            }

            fs::create_dir_all(integration_dir)?;
            let script_path = integration_dir.join("orbit_bash.sh");
            write_if_changed(&script_path, BASH_INTEGRATION_SCRIPT)?;

            let escaped_script = shell_single_quote(&script_path.to_string_lossy());
            let rcfile_content = format!(
                "# Orbit Bash integration wrapper\n\
                 if [ -f /etc/bash.bashrc ]; then . /etc/bash.bashrc; fi\n\
                 if [ -f \"$HOME/.bashrc\" ]; then . \"$HOME/.bashrc\"; fi\n\
                 if [ -f {escaped_script} ]; then . {escaped_script}; fi\n"
            );
            let rcfile_path = integration_dir.join("orbit_bashrc.sh");
            write_if_changed(&rcfile_path, &rcfile_content)?;

            let mut args = Vec::with_capacity(base_args.len() + 2);
            args.push("--rcfile".to_string());
            args.push(rcfile_path.to_string_lossy().into_owned());
            args.extend(base_args.iter().cloned());

            Ok(ShellLaunchPlan {
                program: program.to_string(),
                args,
                env: vec![("ORBIT_SHELL_INTEGRATION".to_string(), "1".to_string())],
                shell_kind,
                integration_active: true,
            })
        }
        ShellKind::Zsh => {
            if has_flag(base_args, &["-c", "-f", "--no-rcs"]) {
                return Ok(passthrough());
            }

            let zdotdir = integration_dir.join("zsh");
            fs::create_dir_all(&zdotdir)?;

            let script_path = zdotdir.join("orbit_zsh.zsh");
            write_if_changed(&script_path, ZSH_INTEGRATION_SCRIPT)?;
            let escaped_script = shell_single_quote(&script_path.to_string_lossy());

            // Keep ZDOTDIR pointing at Orbit's wrapper dir through .zshenv/.zprofile so zsh
            // loads our .zshrc, then immediately restore the user's real ZDOTDIR inside .zshrc.
            let zshenv = "# Orbit Zsh wrapper (.zshenv)\n\
                __orbit_orig=\"${ORBIT_ORIG_ZDOTDIR:-$HOME}\"\n\
                if [[ -r \"$__orbit_orig/.zshenv\" ]]; then\n\
                    source \"$__orbit_orig/.zshenv\"\n\
                fi\n\
                unset __orbit_orig\n";
            let zprofile = "# Orbit Zsh wrapper (.zprofile)\n\
                __orbit_orig=\"${ORBIT_ORIG_ZDOTDIR:-$HOME}\"\n\
                if [[ -r \"$__orbit_orig/.zprofile\" ]]; then\n\
                    source \"$__orbit_orig/.zprofile\"\n\
                fi\n\
                unset __orbit_orig\n";
            let zshrc = format!(
                "# Orbit Zsh wrapper (.zshrc)\n\
                 if [[ -n \"${{ORBIT_ORIG_ZDOTDIR:-}}\" ]]; then\n\
                     export ZDOTDIR=\"$ORBIT_ORIG_ZDOTDIR\"\n\
                 else\n\
                     unset ZDOTDIR\n\
                 fi\n\
                 __orbit_orig=\"${{ZDOTDIR:-$HOME}}\"\n\
                 if [[ -r \"$__orbit_orig/.zshrc\" ]]; then\n\
                     source \"$__orbit_orig/.zshrc\"\n\
                 fi\n\
                 unset __orbit_orig\n\
                 if [[ -r {escaped_script} ]]; then\n\
                     source {escaped_script}\n\
                 fi\n"
            );
            let zlogin = "# Orbit Zsh wrapper (.zlogin)\n\
                __orbit_orig=\"${ORBIT_ORIG_ZDOTDIR:-$HOME}\"\n\
                if [[ -r \"$__orbit_orig/.zlogin\" ]]; then\n\
                    source \"$__orbit_orig/.zlogin\"\n\
                fi\n\
                unset __orbit_orig\n";

            write_if_changed(&zdotdir.join(".zshenv"), zshenv)?;
            write_if_changed(&zdotdir.join(".zprofile"), zprofile)?;
            write_if_changed(&zdotdir.join(".zshrc"), &zshrc)?;
            write_if_changed(&zdotdir.join(".zlogin"), zlogin)?;

            let mut env = vec![
                (
                    "ZDOTDIR".to_string(),
                    zdotdir.to_string_lossy().into_owned(),
                ),
                ("ORBIT_SHELL_INTEGRATION".to_string(), "1".to_string()),
            ];
            if let Some(orig) = orig_zdotdir.filter(|s| !s.is_empty()) {
                env.push(("ORBIT_ORIG_ZDOTDIR".to_string(), orig.to_string()));
            } else {
                env.push(("ORBIT_ORIG_ZDOTDIR".to_string(), String::new()));
            }

            Ok(ShellLaunchPlan {
                program: program.to_string(),
                args: base_args.to_vec(),
                env,
                shell_kind,
                integration_active: true,
            })
        }
        ShellKind::Fish => {
            if has_flag(base_args, &["-c", "--command", "-n", "--no-execute"]) {
                return Ok(passthrough());
            }

            fs::create_dir_all(integration_dir)?;
            let script_path = integration_dir.join("orbit_fish.fish");
            write_if_changed(&script_path, FISH_INTEGRATION_SCRIPT)?;

            // `--init-command` runs after config.fish and conf.d, so the script sees (and
            // wraps) the prompt the user configured.
            let escaped_script = shell_single_quote(&script_path.to_string_lossy());
            let mut args = base_args.to_vec();
            args.push("--init-command".to_string());
            args.push(format!("source {escaped_script}"));

            Ok(ShellLaunchPlan {
                program: program.to_string(),
                args,
                env: vec![("ORBIT_SHELL_INTEGRATION".to_string(), "1".to_string())],
                shell_kind,
                integration_active: true,
            })
        }
        ShellKind::PowerShell => {
            if has_flag_case_insensitive(base_args, &["-command", "-c", "-file", "-f"]) {
                return Ok(passthrough());
            }

            fs::create_dir_all(integration_dir)?;
            let script_path = integration_dir.join("orbit_pwsh.ps1");
            write_if_changed(&script_path, PWSH_INTEGRATION_SCRIPT)?;

            let ps_escaped = script_path.to_string_lossy().replace('\'', "''");
            let mut args = base_args.to_vec();
            if !has_flag_case_insensitive(&args, &["-noexit"]) {
                args.push("-NoExit".to_string());
            }
            args.push("-Command".to_string());
            args.push(format!(". '{ps_escaped}'"));

            Ok(ShellLaunchPlan {
                program: program.to_string(),
                args,
                env: vec![("ORBIT_SHELL_INTEGRATION".to_string(), "1".to_string())],
                shell_kind,
                integration_active: true,
            })
        }
        ShellKind::Other => Ok(passthrough()),
    }
}

fn has_flag(args: &[String], flags: &[&str]) -> bool {
    args.iter().any(|arg| flags.contains(&arg.as_str()))
}

fn has_flag_case_insensitive(args: &[String], flags: &[&str]) -> bool {
    args.iter().any(|arg| {
        let lower = arg.to_ascii_lowercase();
        flags.contains(&lower.as_str())
    })
}

fn shell_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

fn write_if_changed(path: &Path, content: &str) -> io::Result<()> {
    if let Ok(existing) = fs::read_to_string(path) {
        if existing == content {
            return Ok(());
        }
    }
    fs::write(path, content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_loaders_are_single_lines() {
        assert!(!REMOTE_BASH_LOADER.trim().contains('\n'));
        assert!(!REMOTE_ZSH_LOADER.trim().contains('\n'));
        let cmd = remote_integration_command("it's not supported");
        assert!(cmd.starts_with(' '));
        assert!(!cmd.contains('\n'));
    }

    #[cfg(unix)]
    #[test]
    fn remote_command_installs_hooks_once_in_bash() {
        if std::process::Command::new("bash")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let cmd = remote_integration_command("no");
        let script = format!("{cmd}\n{cmd}\ndeclare -p PROMPT_COMMAND PS0");
        let out = std::process::Command::new("bash")
            .args(["--norc", "--noprofile", "-c", &script])
            .output()
            .expect("bash");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(stdout.matches("__orbit_r_a").count(), 1, "{stdout}");
        assert_eq!(stdout.matches("__orbit_r_b").count(), 1, "{stdout}");
        assert!(stdout.contains("__orbit_r_x"), "{stdout}");
    }

    fn temp_test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "orbit-integration-test-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn detects_shell_kind_across_unix_and_windows_paths() {
        assert_eq!(detect_shell_kind("/bin/bash"), ShellKind::Bash);
        assert_eq!(detect_shell_kind("bash.exe"), ShellKind::Bash);
        assert_eq!(detect_shell_kind("/usr/local/bin/zsh"), ShellKind::Zsh);
        assert_eq!(detect_shell_kind("pwsh"), ShellKind::PowerShell);
        assert_eq!(detect_shell_kind("/usr/bin/fish"), ShellKind::Fish);
        assert_eq!(detect_shell_kind("fish"), ShellKind::Fish);
        assert_eq!(
            detect_shell_kind(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            ShellKind::PowerShell
        );
        assert_eq!(
            detect_shell_kind(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.EXE"),
            ShellKind::PowerShell
        );
        assert_eq!(detect_shell_kind("cmd.exe"), ShellKind::Other);
        assert_eq!(detect_shell_kind("/bin/sh"), ShellKind::Other);
        assert_eq!(detect_shell_kind(""), ShellKind::Other);
    }

    #[test]
    fn windows_default_shell_uses_pwsh_found_outside_path() {
        let store = r"C:\Users\a\AppData\Local\Microsoft\WindowsApps\pwsh.exe";
        // Store PowerShell 7 beats Windows PowerShell 5.1 on PATH.
        assert_eq!(
            resolve_windows_default_shell(false, Some(store), true, Some("cmd.exe")),
            (store.to_string(), vec!["-NoLogo".to_string()])
        );
        // pwsh on PATH keeps the bare name, as before.
        assert_eq!(
            resolve_windows_default_shell(true, Some(store), true, None),
            ("pwsh.exe".to_string(), vec!["-NoLogo".to_string()])
        );
        // Nothing discovered: unchanged fallbacks.
        assert_eq!(
            resolve_windows_default_shell(false, None, true, None),
            ("powershell.exe".to_string(), vec!["-NoLogo".to_string()])
        );
        assert_eq!(
            resolve_windows_default_shell(false, Some("  "), false, Some("cmd.exe")),
            ("cmd.exe".to_string(), Vec::new())
        );
        assert_eq!(
            detect_shell_kind(r"C:\Program Files\PowerShell\7-preview\pwsh-preview.exe"),
            ShellKind::PowerShell
        );
    }

    #[test]
    fn resolves_default_shell_for_windows_and_unix() {
        // Windows prefers pwsh.exe over powershell.exe
        assert_eq!(
            resolve_default_shell_from(true, None, true, true, Some("cmd.exe"), false),
            ("pwsh.exe".to_string(), vec!["-NoLogo".to_string()])
        );
        // Falls back to powershell.exe when pwsh is absent
        assert_eq!(
            resolve_default_shell_from(true, None, false, true, Some("cmd.exe"), false),
            ("powershell.exe".to_string(), vec!["-NoLogo".to_string()])
        );
        // Falls back to COMSPEC when neither PowerShell exists
        assert_eq!(
            resolve_default_shell_from(
                true,
                None,
                false,
                false,
                Some(r"C:\Windows\System32\cmd.exe"),
                false
            ),
            (r"C:\Windows\System32\cmd.exe".to_string(), Vec::new())
        );

        // Unix prefers $SHELL
        assert_eq!(
            resolve_default_shell_from(false, Some("/usr/bin/zsh"), false, false, None, true),
            ("/usr/bin/zsh".to_string(), Vec::new())
        );
        // Falls back to /bin/bash then /bin/sh
        assert_eq!(
            resolve_default_shell_from(false, Some("   "), false, false, None, true),
            ("/bin/bash".to_string(), Vec::new())
        );
        assert_eq!(
            resolve_default_shell_from(false, None, false, false, None, false),
            ("/bin/sh".to_string(), Vec::new())
        );
    }

    #[test]
    fn generates_bash_rcfile_launch_plan_and_chains_bashrc() {
        let dir = temp_test_dir("bash");
        let plan = prepare_shell_launch_with_zdotdir("/bin/bash", &[], &dir, true, None)
            .expect("bash plan");

        assert!(plan.integration_active);
        assert_eq!(plan.shell_kind, ShellKind::Bash);
        assert_eq!(plan.args.len(), 2);
        assert_eq!(plan.args[0], "--rcfile");
        let rc_path = PathBuf::from(&plan.args[1]);
        assert!(rc_path.is_file());

        let rc_body = fs::read_to_string(&rc_path).unwrap();
        assert!(rc_body.contains("$HOME/.bashrc"));
        assert!(rc_body.contains("orbit_bash.sh"));
        assert!(dir.join("orbit_bash.sh").is_file());

        // Non-interactive -c passes through without --rcfile
        let passthrough = prepare_shell_launch_with_zdotdir(
            "/bin/bash",
            &["-c".to_string(), "echo hi".to_string()],
            &dir,
            true,
            None,
        )
        .unwrap();
        assert!(!passthrough.integration_active);
        assert_eq!(passthrough.args, vec!["-c", "echo hi"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generates_zsh_zdotdir_launch_plan_preserving_original_zdotdir() {
        let dir = temp_test_dir("zsh");
        let plan = prepare_shell_launch_with_zdotdir(
            "/usr/bin/zsh",
            &[],
            &dir,
            true,
            Some("/home/user/.config/zsh"),
        )
        .expect("zsh plan");

        assert!(plan.integration_active);
        assert_eq!(plan.shell_kind, ShellKind::Zsh);
        assert!(plan.args.is_empty());

        let zdotdir_env = plan
            .env
            .iter()
            .find(|(k, _)| k == "ZDOTDIR")
            .map(|(_, v)| v.as_str())
            .unwrap();
        let orig_env = plan
            .env
            .iter()
            .find(|(k, _)| k == "ORBIT_ORIG_ZDOTDIR")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert_eq!(orig_env, "/home/user/.config/zsh");

        let zdot_path = PathBuf::from(zdotdir_env);
        assert!(zdot_path.join(".zshenv").is_file());
        assert!(zdot_path.join(".zprofile").is_file());
        assert!(zdot_path.join(".zshrc").is_file());
        assert!(zdot_path.join(".zlogin").is_file());
        assert!(zdot_path.join("orbit_zsh.zsh").is_file());

        let zshrc = fs::read_to_string(zdot_path.join(".zshrc")).unwrap();
        assert!(zshrc.contains("export ZDOTDIR=\"$ORBIT_ORIG_ZDOTDIR\""));
        assert!(zshrc.contains(".zshrc"));
        assert!(zshrc.contains("orbit_zsh.zsh"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generates_fish_launch_plan_sourcing_after_user_config() {
        let dir = temp_test_dir("fish");
        let plan = prepare_shell_launch_with_zdotdir(
            "/usr/bin/fish",
            &["-l".to_string()],
            &dir,
            true,
            None,
        )
        .unwrap();
        assert_eq!(plan.shell_kind, ShellKind::Fish);
        assert!(plan.integration_active);
        assert_eq!(plan.args[0], "-l");
        assert_eq!(plan.args[1], "--init-command");
        let script = dir.join("orbit_fish.fish");
        assert_eq!(
            plan.args[2],
            format!("source {}", shell_single_quote(&script.to_string_lossy()))
        );
        assert_eq!(
            fs::read_to_string(&script).unwrap(),
            FISH_INTEGRATION_SCRIPT
        );

        // Running a one-off command keeps fish untouched.
        let plan = prepare_shell_launch_with_zdotdir(
            "fish",
            &["-c".to_string(), "echo hi".to_string()],
            &dir,
            true,
            None,
        )
        .unwrap();
        assert!(!plan.integration_active);
        assert_eq!(plan.args, vec!["-c".to_string(), "echo hi".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generates_powershell_launch_plan_with_noexit_and_dot_source() {
        let dir = temp_test_dir("pwsh");
        let plan = prepare_shell_launch_with_zdotdir(
            "pwsh.exe",
            &["-NoLogo".to_string()],
            &dir,
            true,
            None,
        )
        .expect("pwsh plan");

        assert!(plan.integration_active);
        assert_eq!(plan.shell_kind, ShellKind::PowerShell);
        assert_eq!(plan.args[0], "-NoLogo");
        assert_eq!(plan.args[1], "-NoExit");
        assert_eq!(plan.args[2], "-Command");
        assert!(plan.args[3].starts_with(". '"));
        assert!(plan.args[3].contains("orbit_pwsh.ps1"));
        assert!(dir.join("orbit_pwsh.ps1").is_file());

        // Disabled integration leaves args untouched
        let disabled = prepare_shell_launch_with_zdotdir(
            "powershell.exe",
            &["-NoLogo".to_string()],
            &dir,
            false,
            None,
        )
        .unwrap();
        assert!(!disabled.integration_active);
        assert_eq!(disabled.args, vec!["-NoLogo"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn embedded_scripts_contain_expected_osc133_markers_and_prompt_chaining() {
        assert!(BASH_INTEGRATION_SCRIPT.contains("133;A"));
        assert!(BASH_INTEGRATION_SCRIPT.contains("133;B"));
        assert!(BASH_INTEGRATION_SCRIPT.contains("133;C"));
        assert!(BASH_INTEGRATION_SCRIPT.contains("133;D;"));
        assert!(BASH_INTEGRATION_SCRIPT.contains("133;E;"));
        assert!(BASH_INTEGRATION_SCRIPT.contains("dur_us="));
        assert!(BASH_INTEGRATION_SCRIPT.contains("EPOCHREALTIME"));
        assert!(BASH_INTEGRATION_SCRIPT.contains("PROMPT_COMMAND"));

        assert!(ZSH_INTEGRATION_SCRIPT.contains("133;A"));
        assert!(ZSH_INTEGRATION_SCRIPT.contains("133;B"));
        assert!(ZSH_INTEGRATION_SCRIPT.contains("133;C"));
        assert!(ZSH_INTEGRATION_SCRIPT.contains("133;D;"));
        assert!(ZSH_INTEGRATION_SCRIPT.contains("133;E;"));
        assert!(ZSH_INTEGRATION_SCRIPT.contains("dur_us="));
        assert!(ZSH_INTEGRATION_SCRIPT.contains("EPOCHREALTIME"));
        assert!(ZSH_INTEGRATION_SCRIPT.contains("precmd"));
        assert!(ZSH_INTEGRATION_SCRIPT.contains("preexec"));

        assert!(FISH_INTEGRATION_SCRIPT.contains("133;A"));
        assert!(FISH_INTEGRATION_SCRIPT.contains("133;B"));
        assert!(FISH_INTEGRATION_SCRIPT.contains("133;C"));
        assert!(FISH_INTEGRATION_SCRIPT.contains("133;D;"));
        assert!(FISH_INTEGRATION_SCRIPT.contains("133;E;"));
        assert!(FISH_INTEGRATION_SCRIPT.contains("dur_us="));
        assert!(FISH_INTEGRATION_SCRIPT.contains("fish_preexec"));
        assert!(FISH_INTEGRATION_SCRIPT.contains("fish_postexec"));
        assert!(FISH_INTEGRATION_SCRIPT.contains("__orbit_user_fish_prompt"));

        // PowerShell 5.1 compatibility: must use [char]0x1b rather than backtick-e
        assert!(!PWSH_INTEGRATION_SCRIPT.contains("`e"));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("[char]0x1b"));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("133;A"));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("133;B"));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("133;C"));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("133;D;"));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("133;E;"));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("dur_us="));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("Stopwatch"));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("__OrbitOrigPrompt"));
        assert!(PWSH_INTEGRATION_SCRIPT.contains("function global:PSConsoleHostReadLine"));
        // PSReadLine 2.2 calls this handler for every history line: fake blocks on startup.
        assert!(!PWSH_INTEGRATION_SCRIPT.contains("-AddToHistoryHandler"));
    }
}
