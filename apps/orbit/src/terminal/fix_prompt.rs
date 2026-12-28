//! Prompt sent to a local agent by the "Corrigir com agente" block action.

use crate::i18n::{tr, trf};

/// Output lines kept (from the end) when the block output is long.
const MAX_OUTPUT_LINES: usize = 80;
/// Hard cap on output characters (from the end) so the prompt stays a reasonable paste.
const MAX_OUTPUT_CHARS: usize = 6_000;

/// Builds the request for an agent to diagnose and fix a failed command block.
/// Errors usually show up at the end, so long output keeps its tail.
pub fn build_fix_prompt(
    command: &str,
    output: &str,
    exit_code: Option<i32>,
    cwd: Option<&str>,
    vault_context: Option<&str>,
) -> String {
    let output = sanitize(output.trim_end());
    let (tail, omitted) = tail_lines(&output, MAX_OUTPUT_LINES, MAX_OUTPUT_CHARS);

    let mut prompt = opening(command, exit_code, cwd);
    if tail.is_empty() {
        prompt.push_str(tr("O comando não produziu saída."));
    } else {
        prompt.push_str(tr("Saída"));
        if omitted > 0 {
            prompt.push_str(&trf(
                " (últimas linhas; {omitted} linhas anteriores omitidas)",
                &[("omitted", &omitted)],
            ));
        }
        prompt.push_str(":\n```\n");
        prompt.push_str(&tail);
        prompt.push_str("\n```");
    }
    push_context(&mut prompt, vault_context);
    prompt
}

/// The same request for a test run: `details` already holds only what failed, so none of it is
/// cut here.
pub fn build_tests_prompt(
    command: &str,
    details: &str,
    exit_code: Option<i32>,
    cwd: Option<&str>,
    vault_context: Option<&str>,
) -> String {
    let mut prompt = opening(command, exit_code, cwd);
    prompt.push_str(tr("Testes que falharam"));
    prompt.push_str(":\n````\n");
    prompt.push_str(&sanitize(details.trim_end()));
    prompt.push_str("\n````");
    push_context(&mut prompt, vault_context);
    prompt
}

/// What failed, where, and the command.
fn opening(command: &str, exit_code: Option<i32>, cwd: Option<&str>) -> String {
    let mut prompt = String::from(tr("O comando abaixo falhou no terminal"));
    match exit_code {
        Some(code) => prompt.push_str(&format!(" (exit {code})")),
        None => prompt.push_str(tr(" (sem código de saída)")),
    }
    if let Some(cwd) = cwd.map(str::trim).filter(|cwd| !cwd.is_empty()) {
        prompt.push_str(&trf(" na pasta {cwd}", &[("cwd", &sanitize(cwd))]));
    }
    prompt.push_str(tr(
        ". Encontre a causa e corrija; se a correção for só o comando, me diga o comando certo.",
    ));
    prompt.push_str("\n\n");
    prompt.push_str(tr("Comando:"));
    prompt.push_str("\n```\n");
    prompt.push_str(&sanitize(command.trim()));
    prompt.push_str("\n```\n\n");
    prompt
}

fn push_context(prompt: &mut String, vault_context: Option<&str>) {
    if let Some(ctx) = vault_context.map(str::trim).filter(|c| !c.is_empty()) {
        prompt.push_str("\n\n");
        prompt.push_str(&sanitize(ctx));
    }
}

/// Wraps `text` in bracketed-paste markers and submits it, so multi-line prompts arrive in an
/// agent TUI as a single message instead of one message per line.
pub fn bracketed_paste_submit(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() + 13);
    bytes.extend_from_slice(b"\x1b[200~");
    bytes.extend_from_slice(text.as_bytes());
    bytes.extend_from_slice(b"\x1b[201~\r");
    bytes
}

/// Drops control characters (including ESC, which could end the bracketed paste early) while
/// keeping newlines and tabs.
fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect()
}

/// Last `max_lines` lines of `text`, trimmed to at most `max_chars` characters on a line
/// boundary. Returns the tail and how many lines were left out.
fn tail_lines(text: &str, max_lines: usize, max_chars: usize) -> (String, usize) {
    if text.trim().is_empty() {
        return (String::new(), 0);
    }
    let lines = text.lines().collect::<Vec<_>>();
    let mut kept = Vec::new();
    let mut chars = 0;
    for line in lines.iter().rev() {
        let len = line.chars().count() + 1;
        if kept.len() == max_lines || (!kept.is_empty() && chars + len > max_chars) {
            break;
        }
        let line = if len > max_chars {
            // A single huge line: keep its end.
            let skip = line.chars().count().saturating_sub(max_chars);
            line.chars().skip(skip).collect::<String>()
        } else {
            (*line).to_string()
        };
        chars += len;
        kept.push(line);
    }
    let omitted = lines.len() - kept.len();
    kept.reverse();
    (kept.join("\n"), omitted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_prompt_keeps_every_failure() {
        let details = (0..200).map(|n| format!("falha {n}\n")).collect::<String>();
        let prompt = build_tests_prompt("cargo test", &details, Some(101), Some("/a"), None);
        assert!(prompt.contains("(exit 101)"));
        assert!(prompt.contains("cargo test"));
        assert!(prompt.contains("falha 0\n") && prompt.contains("falha 199"));
        assert!(!build_tests_prompt("x", "a\x1b[201~b", None, None, None).contains('\x1b'));
    }

    #[test]
    fn includes_command_exit_code_cwd_and_output() {
        let prompt = build_fix_prompt(
            "ls /nao-existe",
            "ls: cannot access '/nao-existe': No such file or directory\n",
            Some(2),
            Some("/home/caio/orbit"),
            None,
        );
        assert!(prompt.starts_with(
            "O comando abaixo falhou no terminal (exit 2) na pasta /home/caio/orbit."
        ));
        assert!(prompt.contains("Comando:\n```\nls /nao-existe\n```"));
        assert!(prompt.contains(
            "Saída:\n```\nls: cannot access '/nao-existe': No such file or directory\n```"
        ));
        assert!(!prompt.contains("omitidas"));
    }

    #[test]
    fn keeps_the_tail_of_long_output() {
        let output = (1..=200)
            .map(|n| format!("linha {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = build_fix_prompt("cargo test", &output, Some(101), None, None);
        assert!(prompt.contains("120 linhas anteriores omitidas"));
        assert!(prompt.contains("linha 200\n```"));
        assert!(prompt.contains("```\nlinha 121\n"));
        assert!(!prompt.contains("linha 120\n"));
        assert!(!prompt.contains("na pasta"));
    }

    #[test]
    fn caps_output_characters() {
        let line = "x".repeat(100);
        let output = vec![line.as_str(); 79].join("\n");
        let prompt = build_fix_prompt("make", &output, Some(1), None, None);
        let fenced = prompt.split("```").nth(3).unwrap_or_default();
        assert!(fenced.chars().count() <= MAX_OUTPUT_CHARS + 2);
        assert!(prompt.contains("linhas anteriores omitidas"));

        let huge = "y".repeat(MAX_OUTPUT_CHARS * 2);
        let prompt = build_fix_prompt("make", &huge, Some(1), None, None);
        assert!(prompt.len() < MAX_OUTPUT_CHARS + 600);
    }

    #[test]
    fn handles_missing_output_and_strips_escape_sequences() {
        let prompt = build_fix_prompt("false", "", None, Some("  "), None);
        assert!(prompt.contains("(sem código de saída)"));
        assert!(prompt.contains("O comando não produziu saída."));
        assert!(!prompt.contains("na pasta"));

        let prompt = build_fix_prompt("echo", "\x1b[31merro\x1b[201~\x07", Some(1), None, None);
        assert!(!prompt.contains('\x1b'));
        assert!(!prompt.contains('\x07'));
        assert!(prompt.contains("[31merro"));
    }

    #[test]
    fn appends_vault_context_when_present() {
        let ctx = "## Reference notes (Obsidian)\n- /vault";
        let prompt = build_fix_prompt("false", "", Some(1), None, Some(ctx));
        assert!(prompt.ends_with(ctx));
        let without = build_fix_prompt("false", "", Some(1), None, Some("  "));
        assert!(!without.contains("Obsidian"));
        assert_eq!(without, build_fix_prompt("false", "", Some(1), None, None));
    }

    #[test]
    fn bracketed_paste_wraps_and_submits() {
        assert_eq!(
            bracketed_paste_submit("a\nb"),
            b"\x1b[200~a\nb\x1b[201~\r".to_vec()
        );
    }
}
