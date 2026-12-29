//! Notes as notebooks: shell code blocks (```bash, ```sh, ```powershell...) in a note have
//! "Rodar" and "Inserir no prompt".

/// Fence languages that turn a code block into a runnable cell.
const SHELL_LANGS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "shell",
    "console",
    "shell-session",
    "powershell",
    "pwsh",
    "ps1",
    "cmd",
    "bat",
];

/// Whether the language of a block, as written after the fence, is one that runs.
pub fn is_shell(lang: &str) -> bool {
    SHELL_LANGS.contains(&lang.to_ascii_lowercase().as_str())
}

/// `(fence, info string)` for a line that opens a fenced block (```` ``` ```` or `~~~`).
pub fn opening_fence(line: &str) -> Option<(String, String)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let trimmed = line.trim_start_matches(' ').trim_end_matches(['\n', '\r']);
    let ch = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let count = trimmed.chars().take_while(|c| *c == ch).count();
    if count < 3 {
        return None;
    }
    let info = &trimmed[count..];
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some((trimmed[..count].to_string(), info.trim().to_string()))
}

pub fn is_closing_fence(line: &str, fence: &str) -> bool {
    let trimmed = line.trim_end_matches(['\n', '\r']);
    let indent = trimmed.len() - trimmed.trim_start_matches(' ').len();
    if indent > 3 {
        return false;
    }
    let rest = trimmed.trim_start_matches(' ');
    let ch = fence.chars().next().unwrap_or('`');
    let count = rest.chars().take_while(|c| *c == ch).count();
    count >= fence.len() && rest[count..].trim().is_empty()
}

/// The command to send: trailing blank lines cut and, for `console` sessions, only the
/// lines typed after a `$ ` / `> ` prompt (the output lines in between are dropped).
pub fn clean_code(lang: &str, body: &str) -> String {
    let lang = lang.to_ascii_lowercase();
    // The body comes as it is in the file; a `\r` sent to the shell would be another Enter.
    let body = body.replace("\r\n", "\n");
    let body = body.trim_end_matches(['\n', '\r', ' ']);
    if matches!(lang.as_str(), "console" | "shell-session") {
        let typed: Vec<&str> = body
            .lines()
            .filter_map(|l| {
                let l = l.trim_start();
                l.strip_prefix("$ ")
                    .or_else(|| l.strip_prefix("> "))
                    .or_else(|| (l == "$").then_some(""))
            })
            .filter(|l| !l.trim().is_empty())
            .collect();
        if !typed.is_empty() {
            return typed.join("\n");
        }
    }
    body.trim_start_matches(['\n', '\r']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_shell_blocks_run() {
        assert!(is_shell("bash") && is_shell("PowerShell"));
        assert!(!is_shell("rust") && !is_shell(""));
        assert_eq!(clean_code("sh", "\nls -la\npwd\n\n"), "ls -la\npwd");
        assert_eq!(clean_code("bash", " \n"), "");
        assert_eq!(clean_code("bash", "ls\r\npwd\r\n"), "ls\npwd");
    }

    #[test]
    fn console_blocks_keep_only_the_typed_lines() {
        let session = "$ npm install\nadded 12 packages\n$ npm test\n";
        assert_eq!(clean_code("Console", session), "npm install\nnpm test");
    }

    #[test]
    fn a_fence_is_closed_by_one_at_least_as_long() {
        let (fence, info) = opening_fence("````bash title").unwrap();
        assert_eq!((fence.as_str(), info.as_str()), ("````", "bash title"));
        assert!(!is_closing_fence("```", &fence));
        assert!(is_closing_fence("  `````  ", &fence));
        assert_eq!(opening_fence("``` a`b"), None);
    }
}
