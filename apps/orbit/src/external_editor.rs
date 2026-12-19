//! Opens a folder or a file (at a line) in VS Code or Cursor.
//!
//! The editor's own command line (`code` / `cursor`) is used when it is on `PATH` or in
//! the usual install folder; otherwise the editor's `vscode://` / `cursor://` address is
//! handed to the system, which works whenever the app is installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::i18n::{tr, trf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalEditor {
    VsCode,
    Cursor,
}

impl ExternalEditor {
    pub const ALL: [ExternalEditor; 2] = [ExternalEditor::VsCode, ExternalEditor::Cursor];

    pub fn label(self) -> &'static str {
        match self {
            Self::VsCode => "VS Code",
            Self::Cursor => "Cursor",
        }
    }

    fn cli_name(self) -> &'static str {
        match self {
            Self::VsCode => "code",
            Self::Cursor => "cursor",
        }
    }

    fn url_scheme(self) -> &'static str {
        match self {
            Self::VsCode => "vscode",
            Self::Cursor => "cursor",
        }
    }

    /// Install folders the CLI lives in when it was never added to `PATH`.
    fn known_cli_paths(self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if cfg!(target_os = "macos") {
            let app = match self {
                Self::VsCode => "/Applications/Visual Studio Code.app",
                Self::Cursor => "/Applications/Cursor.app",
            };
            out.push(
                Path::new(app)
                    .join("Contents/Resources/app/bin")
                    .join(self.cli_name()),
            );
        }
        if cfg!(windows) {
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                let local = PathBuf::from(local).join("Programs");
                match self {
                    Self::VsCode => {
                        out.push(local.join("Microsoft VS Code").join("bin").join("code.cmd"))
                    }
                    Self::Cursor => out.push(
                        local
                            .join("cursor")
                            .join("resources")
                            .join("app")
                            .join("bin")
                            .join("cursor.cmd"),
                    ),
                }
            }
            if self == Self::VsCode {
                if let Some(pf) = std::env::var_os("ProgramFiles") {
                    out.push(
                        PathBuf::from(pf)
                            .join("Microsoft VS Code")
                            .join("bin")
                            .join("code.cmd"),
                    );
                }
            }
        }
        out
    }

    /// The editor's command line, if it can be found.
    pub fn find_cli(self) -> Option<PathBuf> {
        which_in_path(self.cli_name()).or_else(|| {
            self.known_cli_paths()
                .into_iter()
                .find(|candidate| candidate.is_file())
        })
    }

    /// First editor installed, VS Code before Cursor.
    pub fn first_installed() -> Option<ExternalEditor> {
        Self::ALL
            .into_iter()
            .find(|editor| editor.find_cli().is_some())
    }

    /// Opens `target` (a folder, or a file at `line`) with `folder` as the window's folder.
    pub fn open(
        self,
        target: &Path,
        line: Option<usize>,
        folder: Option<&Path>,
    ) -> Result<(), String> {
        let not_opened = |err: &dyn std::fmt::Display| {
            trf(
                "Não foi possível abrir no {editor}: {err}",
                &[("editor", &self.label()), ("err", err)],
            )
        };
        if let Some(cli) = self.find_cli() {
            // No Windows o CLI é um `code.cmd`. A biblioteca padrão do Rust roda `.cmd` pelo
            // `cmd.exe` escapando cada argumento; montar o `cmd /C` à mão deixava um `&` ou
            // `%` no nome do arquivo virar comando.
            let mut cmd = Command::new(&cli);
            cmd.args(cli_args(target, line, folder))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            return cmd.spawn().map(|_| ()).map_err(|err| not_opened(&err));
        }
        let url = editor_url(self.url_scheme(), target, line);
        open::that_detached(&url).map_err(|_| {
            trf(
                "{editor} não foi encontrado neste computador",
                &[("editor", &self.label())],
            )
        })
    }
}

/// Arguments for `code` / `cursor`: the folder first (so the file opens in that window),
/// then the file, with `--goto` when there is a line.
pub fn cli_args(target: &Path, line: Option<usize>, folder: Option<&Path>) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(folder) = folder.filter(|f| *f != target) {
        args.push(folder.to_string_lossy().into_owned());
    }
    match line {
        Some(line) => {
            args.push("--goto".to_string());
            args.push(format!("{}:{}", target.to_string_lossy(), line.max(1)));
        }
        None => args.push(target.to_string_lossy().into_owned()),
    }
    args
}

/// `vscode://file/<absolute path>[:line]`, with `/` separators and spaces escaped.
pub fn editor_url(scheme: &str, target: &Path, line: Option<usize>) -> String {
    let raw = target.to_string_lossy().replace('\\', "/");
    let path = if raw.starts_with('/') {
        raw
    } else {
        format!("/{raw}")
    };
    let mut encoded = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            ' ' => encoded.push_str("%20"),
            '#' => encoded.push_str("%23"),
            '?' => encoded.push_str("%3F"),
            '%' => encoded.push_str("%25"),
            _ => encoded.push(ch),
        }
    }
    match line {
        Some(line) => format!("{scheme}://file{encoded}:{}", line.max(1)),
        None => format!("{scheme}://file{encoded}"),
    }
}

fn which_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) {
        &[".cmd", ".exe", ".bat"]
    } else {
        &[""]
    };
    std::env::split_paths(&path).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|candidate| candidate.is_file())
    })
}

/// Notice shown when no editor could be found at all.
pub fn none_installed_notice() -> String {
    tr("VS Code ou Cursor não foram encontrados neste computador").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_args_open_the_folder_and_go_to_the_line() {
        let file = Path::new("/w/src/main.rs");
        assert_eq!(
            cli_args(file, Some(42), Some(Path::new("/w"))),
            vec!["/w", "--goto", "/w/src/main.rs:42"]
        );
        assert_eq!(
            cli_args(Path::new("/w"), None, Some(Path::new("/w"))),
            vec!["/w"]
        );
        assert_eq!(cli_args(file, None, None), vec!["/w/src/main.rs"]);
    }

    #[test]
    fn editor_url_uses_forward_slashes_and_escapes_spaces() {
        assert_eq!(
            editor_url("vscode", Path::new("/home/caio/my app/a.rs"), Some(7)),
            "vscode://file/home/caio/my%20app/a.rs:7"
        );
        assert_eq!(
            editor_url("cursor", Path::new(r"C:\code\orbit"), None),
            "cursor://file/C:/code/orbit"
        );
    }
}
