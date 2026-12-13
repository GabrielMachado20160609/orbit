//! Caminhos soltos sobre o terminal: cada arquivo vira um argumento entre aspas,
//! escapado conforme o shell da aba, separado por espaço e sem Enter.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Arrasto de um arquivo do explorador do Orbit até um terminal: começa com o botão
/// pressionado sobre a linha e vale enquanto ele não for solto. Soltar sobre a própria
/// linha continua sendo um clique; soltar sobre um terminal digita o caminho.
#[derive(Debug, Clone, PartialEq)]
pub struct ExplorerDrag {
    pub path: PathBuf,
    pressed_at: Instant,
    released: bool,
}

impl ExplorerDrag {
    pub fn new(path: PathBuf, pressed_at: Instant) -> Self {
        Self {
            path,
            pressed_at,
            released: false,
        }
    }

    /// Botão solto em qualquer lugar.
    pub fn release(&mut self) {
        self.released = true;
    }

    /// Outro clique depois deste arrasto: ele já terminou, mesmo que a soltura tenha
    /// passado antes de o arrasto ser registrado. O próprio clique que o criou (visto
    /// quase no mesmo instante) não conta.
    pub fn on_later_press(&mut self, at: Instant) {
        if at.saturating_duration_since(self.pressed_at) > Duration::from_millis(150) {
            self.released = true;
        }
    }

    /// Os terminais aceitam o soltar enquanto o botão segue pressionado.
    pub fn is_dragging(&self) -> bool {
        !self.released
    }
}

/// Regras de aspas do shell que vai receber os caminhos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropShell {
    /// PowerShell 7 ou Windows PowerShell: aspas simples, `'` dobrado.
    PowerShell,
    /// cmd.exe: aspas duplas (o Windows não aceita `"` em nomes de arquivo).
    Cmd,
    /// bash, zsh, sh, fish e afins: aspas simples, `'` vira `'\''`.
    Posix,
    /// Shell Linux do WSL: `C:\x` vira `/mnt/c/x`, depois como em [`DropShell::Posix`].
    Wsl,
}

/// Regras para uma aba de shell a partir do programa que ela roda.
pub fn drop_shell_for_program(program: &str, is_windows: bool) -> DropShell {
    let trimmed = program.trim();
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let lower = base.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "pwsh" | "pwsh-preview" | "powershell" => DropShell::PowerShell,
        "cmd" => DropShell::Cmd,
        "wsl" => DropShell::Wsl,
        // `C:\Windows\System32\bash.exe` é o atalho antigo do WSL.
        "bash" if is_windows && trimmed.to_ascii_lowercase().contains("system32") => DropShell::Wsl,
        "" if is_windows => DropShell::PowerShell,
        _ => DropShell::Posix,
    }
}

/// Regras para uma aba de agente (CLI de IA): aspas duplas no Windows, simples fora dele.
pub fn drop_shell_for_agent(is_windows: bool) -> DropShell {
    if is_windows {
        DropShell::Cmd
    } else {
        DropShell::Posix
    }
}

/// Caminho do Windows visto de dentro do WSL: `C:\a b` -> `/mnt/c/a b`,
/// `\\wsl$\Ubuntu\home\u` e `\\wsl.localhost\Ubuntu\home\u` -> `/home/u`.
/// Caminhos já no formato Linux passam como estão; outros compartilhamentos de rede
/// não têm equivalente e voltam `None`.
pub fn wsl_path(raw: &str) -> Option<String> {
    if raw.starts_with('/') {
        return Some(raw.to_string());
    }
    let mut text = raw.replace('/', "\\");
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        text = format!(r"\\{rest}");
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        text = rest.to_string();
    }
    if let Some(unc) = text.strip_prefix(r"\\") {
        let mut parts = unc.split('\\');
        let host = parts.next()?.to_ascii_lowercase();
        if host != "wsl$" && host != "wsl.localhost" {
            return None;
        }
        let _distro = parts.next().filter(|d| !d.is_empty())?;
        let rest: Vec<&str> = parts.filter(|p| !p.is_empty()).collect();
        return Some(format!("/{}", rest.join("/")));
    }
    let mut chars = text.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    if chars.next() != Some(':') {
        return None;
    }
    let rest: Vec<&str> = text[2..].split('\\').filter(|p| !p.is_empty()).collect();
    let mut out = format!("/mnt/{}", drive.to_ascii_lowercase());
    for part in rest {
        out.push('/');
        out.push_str(part);
    }
    Some(out)
}

fn posix_quote(text: &str) -> String {
    if text.chars().any(char::is_control) {
        // Aspas ANSI-C (bash, zsh, ksh): uma quebra de linha no nome não pode virar Enter.
        let mut out = String::from("$'");
        for ch in text.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '\'' => out.push_str("\\'"),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32 & 0xff)),
                c => out.push(c),
            }
        }
        out.push('\'');
        return out;
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Um caminho pronto para digitar no shell, ou `None` quando não dá para escrevê-lo
/// com segurança (por exemplo, caractere de controle num shell do Windows).
pub fn quote_path(path: &Path, shell: DropShell) -> Option<String> {
    let raw = path.to_string_lossy();
    if raw.is_empty() {
        return None;
    }
    match shell {
        DropShell::PowerShell => {
            if raw.chars().any(char::is_control) {
                return None;
            }
            // O PowerShell também trata as aspas tipográficas simples como aspas.
            let mut out = String::from("'");
            for ch in raw.chars() {
                if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
                    out.push(ch);
                }
                out.push(ch);
            }
            out.push('\'');
            Some(out)
        }
        DropShell::Cmd => {
            if raw.contains('"') || raw.chars().any(char::is_control) {
                return None;
            }
            Some(format!("\"{raw}\""))
        }
        DropShell::Posix => Some(posix_quote(&raw)),
        DropShell::Wsl => {
            let converted = wsl_path(&raw).unwrap_or_else(|| raw.replace('\\', "/"));
            Some(posix_quote(&converted))
        }
    }
}

/// Texto a digitar no terminal: caminhos entre aspas separados por espaço, com um
/// espaço no fim para o próximo argumento. Nunca contém quebra de linha.
pub fn format_dropped_paths<P: AsRef<Path>>(paths: &[P], shell: DropShell) -> String {
    let mut out = String::new();
    for path in paths {
        if let Some(quoted) = quote_path(path.as_ref(), shell) {
            out.push_str(&quoted);
            out.push(' ');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_drag_accepts_drop_only_while_pressed() {
        let t0 = Instant::now();
        let mut drag = ExplorerDrag::new(PathBuf::from("/w/a b.txt"), t0);
        assert!(drag.is_dragging());
        drag.release();
        assert!(!drag.is_dragging());
        assert_eq!(drag.path, PathBuf::from("/w/a b.txt"));

        // O clique que criou o arrasto não o encerra; um clique posterior, sim.
        let mut drag = ExplorerDrag::new(PathBuf::from("/w/x"), t0);
        drag.on_later_press(t0 + Duration::from_millis(5));
        assert!(drag.is_dragging());
        drag.on_later_press(t0 - Duration::from_millis(5));
        assert!(drag.is_dragging());
        drag.on_later_press(t0 + Duration::from_secs(2));
        assert!(!drag.is_dragging());
    }

    fn q(path: &str, shell: DropShell) -> Option<String> {
        quote_path(Path::new(path), shell)
    }

    #[test]
    fn picks_rules_from_the_shell_program() {
        assert_eq!(
            drop_shell_for_program(r"C:\Program Files\PowerShell\7\pwsh.exe", true),
            DropShell::PowerShell
        );
        assert_eq!(
            drop_shell_for_program("powershell.exe", true),
            DropShell::PowerShell
        );
        assert_eq!(
            drop_shell_for_program(r"C:\Windows\system32\CMD.EXE", true),
            DropShell::Cmd
        );
        assert_eq!(drop_shell_for_program("wsl.exe", true), DropShell::Wsl);
        assert_eq!(
            drop_shell_for_program(r"C:\Windows\System32\bash.exe", true),
            DropShell::Wsl
        );
        assert_eq!(
            drop_shell_for_program(r"C:\Program Files\Git\bin\bash.exe", true),
            DropShell::Posix
        );
        assert_eq!(drop_shell_for_program("/bin/zsh", false), DropShell::Posix);
        assert_eq!(
            drop_shell_for_program("/usr/bin/fish", false),
            DropShell::Posix
        );
        assert_eq!(drop_shell_for_program("", false), DropShell::Posix);
        assert_eq!(drop_shell_for_agent(true), DropShell::Cmd);
        assert_eq!(drop_shell_for_agent(false), DropShell::Posix);
    }

    #[test]
    fn two_files_with_spaces_become_two_arguments_per_shell() {
        let paths = [
            PathBuf::from(r"C:\Users\Ana\Meus Docs\relatório final.pdf"),
            PathBuf::from(r"C:\Temp\a b.txt"),
        ];
        assert_eq!(
            format_dropped_paths(&paths, DropShell::PowerShell),
            r"'C:\Users\Ana\Meus Docs\relatório final.pdf' 'C:\Temp\a b.txt' "
        );
        assert_eq!(
            format_dropped_paths(&paths, DropShell::Cmd),
            r#""C:\Users\Ana\Meus Docs\relatório final.pdf" "C:\Temp\a b.txt" "#
        );
        assert_eq!(
            format_dropped_paths(&paths, DropShell::Wsl),
            "'/mnt/c/Users/Ana/Meus Docs/relatório final.pdf' '/mnt/c/Temp/a b.txt' "
        );
        let unix = ["/home/ana/meu arquivo.txt", "/tmp/outro arquivo"];
        assert_eq!(
            format_dropped_paths(&unix, DropShell::Posix),
            "'/home/ana/meu arquivo.txt' '/tmp/outro arquivo' "
        );
    }

    #[test]
    fn quotes_inside_names_are_escaped() {
        assert_eq!(
            q("/tmp/it's here", DropShell::Posix).as_deref(),
            Some(r"'/tmp/it'\''s here'")
        );
        assert_eq!(
            q(r"C:\it's\d’x", DropShell::PowerShell).as_deref(),
            Some(r"'C:\it''s\d’’x'")
        );
        assert_eq!(
            q(r"D:\it's", DropShell::Wsl).as_deref(),
            Some(r"'/mnt/d/it'\''s'")
        );
        assert_eq!(
            q("/tmp/$HOME `x` !", DropShell::Posix).as_deref(),
            Some("'/tmp/$HOME `x` !'")
        );
        assert_eq!(q(r#"/tmp/a"b"#, DropShell::Cmd), None);
    }

    #[test]
    fn control_characters_never_reach_the_prompt_as_keys() {
        let posix = q("/tmp/linha\nnova\tx", DropShell::Posix).unwrap();
        assert_eq!(posix, r"$'/tmp/linha\nnova\tx'");
        assert!(!posix.contains('\n'));
        assert_eq!(
            q("/tmp/a'b\\\u{1b}", DropShell::Posix).as_deref(),
            Some(r"$'/tmp/a\'b\\\x1b'")
        );
        assert_eq!(q("/tmp/a\nb", DropShell::PowerShell), None);
        assert_eq!(q("/tmp/a\nb", DropShell::Cmd), None);
        let text = format_dropped_paths(&["/ok", "/tmp/a\nb"], DropShell::Cmd);
        assert_eq!(text, "\"/ok\" ");
    }

    #[test]
    fn converts_windows_paths_for_wsl() {
        assert_eq!(wsl_path(r"C:\Users\x").as_deref(), Some("/mnt/c/Users/x"));
        assert_eq!(wsl_path("e:/dados/").as_deref(), Some("/mnt/e/dados"));
        assert_eq!(wsl_path(r"C:\").as_deref(), Some("/mnt/c"));
        assert_eq!(
            wsl_path(r"\\?\C:\Program Files\x").as_deref(),
            Some("/mnt/c/Program Files/x")
        );
        assert_eq!(
            wsl_path(r"\\wsl$\Ubuntu\home\ana\a b").as_deref(),
            Some("/home/ana/a b")
        );
        assert_eq!(
            wsl_path(r"\\wsl.localhost\Debian\etc\hosts").as_deref(),
            Some("/etc/hosts")
        );
        assert_eq!(wsl_path(r"\\wsl$\Ubuntu").as_deref(), Some("/"));
        assert_eq!(wsl_path("/home/ana").as_deref(), Some("/home/ana"));
        assert_eq!(wsl_path(r"\\server\share\x"), None);
        assert_eq!(wsl_path("relative\\x"), None);
        // Compartilhamento de rede sem equivalente: só troca as barras.
        assert_eq!(
            q(r"\\server\share\a b", DropShell::Wsl).as_deref(),
            Some("'//server/share/a b'")
        );
    }

    #[test]
    fn empty_input_types_nothing() {
        assert_eq!(format_dropped_paths::<PathBuf>(&[], DropShell::Posix), "");
        assert_eq!(q("", DropShell::Posix), None);
    }
}
