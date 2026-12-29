//! Notes as notebooks: shell code blocks (```bash, ```sh, ```powershell...) in a note
//! become cells with "Rodar" and "Inserir", while the rest stays rendered Markdown.

use iced::widget::markdown;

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

/// A piece of the note as written: Markdown text, or a shell command block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawSegment {
    Markdown(String),
    Command { lang: String, code: String },
}

/// A piece of the note ready to draw.
#[derive(Debug, Clone)]
pub enum NoteSegment {
    Markdown(Vec<markdown::Item>),
    Command { lang: String, code: String },
}

/// Parses each Markdown piece once, so the view only draws.
pub fn build_segments(source: &str) -> Vec<NoteSegment> {
    split_runnable(source)
        .into_iter()
        .filter_map(|segment| match segment {
            RawSegment::Markdown(text) if text.trim().is_empty() => None,
            RawSegment::Markdown(text) => {
                Some(NoteSegment::Markdown(markdown::parse(&text).collect()))
            }
            RawSegment::Command { lang, code } => Some(NoteSegment::Command { lang, code }),
        })
        .collect()
}

/// Splits the note at its shell code blocks. Other code blocks stay in the Markdown.
pub fn split_runnable(source: &str) -> Vec<RawSegment> {
    let mut out = Vec::new();
    let mut markdown_buf = String::new();
    let mut lines = source.split_inclusive('\n').peekable();

    while let Some(line) = lines.next() {
        let Some((fence, info)) = opening_fence(line) else {
            markdown_buf.push_str(line);
            continue;
        };
        // Collect the block up to its closing fence (or the end of the note).
        let mut body = String::new();
        let mut closed = false;
        let mut raw = line.to_string();
        for inner in lines.by_ref() {
            raw.push_str(inner);
            if is_closing_fence(inner, &fence) {
                closed = true;
                break;
            }
            body.push_str(inner);
        }
        let lang = info
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if closed && SHELL_LANGS.contains(&lang.as_str()) {
            let code = clean_code(&lang, &body);
            if !code.is_empty() {
                if !markdown_buf.is_empty() {
                    out.push(RawSegment::Markdown(std::mem::take(&mut markdown_buf)));
                }
                out.push(RawSegment::Command { lang, code });
                continue;
            }
        }
        markdown_buf.push_str(&raw);
    }
    if !markdown_buf.is_empty() {
        out.push(RawSegment::Markdown(markdown_buf));
    }
    out
}

/// `(fence, info string)` for a line that opens a fenced block (```` ``` ```` or `~~~`).
pub(crate) fn opening_fence(line: &str) -> Option<(String, String)> {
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

pub(crate) fn is_closing_fence(line: &str, fence: &str) -> bool {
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
fn clean_code(lang: &str, body: &str) -> String {
    let body = body.trim_end_matches(['\n', '\r', ' ']);
    if matches!(lang, "console" | "shell-session") {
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
    fn shell_blocks_become_cells_and_the_rest_stays_markdown() {
        let note = "# Deploy\n\nFirst build:\n\n```bash\ncargo build --release\n```\n\nThen:\n\n```rust\nfn main() {}\n```\n\n~~~sh\nls -la\npwd\n~~~\n";
        let segments = split_runnable(note);
        assert_eq!(
            segments,
            vec![
                RawSegment::Markdown("# Deploy\n\nFirst build:\n\n".into()),
                RawSegment::Command {
                    lang: "bash".into(),
                    code: "cargo build --release".into()
                },
                RawSegment::Markdown("\nThen:\n\n```rust\nfn main() {}\n```\n\n".into()),
                RawSegment::Command {
                    lang: "sh".into(),
                    code: "ls -la\npwd".into()
                },
            ]
        );
    }

    #[test]
    fn console_blocks_keep_only_the_typed_lines() {
        let note = "```console\n$ npm install\nadded 12 packages\n$ npm test\n```\n";
        assert_eq!(
            split_runnable(note),
            vec![RawSegment::Command {
                lang: "console".into(),
                code: "npm install\nnpm test".into()
            }]
        );
    }

    #[test]
    fn unclosed_or_empty_blocks_stay_in_the_markdown() {
        let unclosed = "text\n```bash\nrm -rf build\n";
        assert_eq!(
            split_runnable(unclosed),
            vec![RawSegment::Markdown(unclosed.into())]
        );
        let empty = "```sh\n\n```\n";
        assert_eq!(
            split_runnable(empty),
            vec![RawSegment::Markdown(empty.into())]
        );
        // A longer fence is only closed by one at least as long.
        let nested = "````bash\necho ```\n````\n";
        assert_eq!(
            split_runnable(nested),
            vec![RawSegment::Command {
                lang: "bash".into(),
                code: "echo ```".into()
            }]
        );
    }
}
