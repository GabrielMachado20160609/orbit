//! Monta o texto Markdown de um bloco do terminal (para colar em Azure DevOps, Teams etc.)
//! e mascara segredos comuns antes de ele chegar à área de transferência.

pub use orbit_core::secrets::mask_secrets;

use crate::i18n::trf;

/// Maior sequência de crases consecutivas em `text`.
fn longest_backtick_run(text: &str) -> usize {
    let mut best = 0;
    let mut cur = 0;
    for ch in text.chars() {
        if ch == '`' {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

/// Markdown de um bloco: legenda em uma linha (cwd, duração, saída) e cerca ```console
/// com o comando e a saída. A cerca é sempre maior que qualquer sequência de crases no conteúdo.
/// Com `mask`, segredos são mascarados; devolve também quantos foram trocados.
pub fn block_markdown(
    command: &str,
    cwd: Option<&str>,
    duration: &str,
    exit_code: Option<i32>,
    output: &str,
    mask: bool,
) -> (String, usize) {
    let (mut command, mut output, mut cwd) = (
        command.trim_end().to_string(),
        output.trim_end().to_string(),
        cwd.map(|c| c.replace(['\r', '\n'], " ")),
    );
    let mut masked = 0;
    if mask {
        let (c, n1) = mask_secrets(&command);
        let (o, n2) = mask_secrets(&output);
        command = c;
        output = o;
        masked = n1 + n2;
        if let Some(dir) = cwd.as_mut() {
            let (d, n3) = mask_secrets(dir);
            *dir = d;
            masked += n3;
        }
    }

    let mut caption: Vec<String> = Vec::new();
    if let Some(dir) = cwd.filter(|d| !d.trim().is_empty()) {
        caption.push(format!("cwd: {}", dir.trim()));
    }
    if !duration.trim().is_empty() {
        caption.push(trf(
            "duração: {duration}",
            &[("duration", &duration.trim())],
        ));
    }
    if let Some(code) = exit_code {
        caption.push(trf("saída: {code}", &[("code", &code)]));
    }

    let mut body = format!("$ {command}");
    if !output.is_empty() {
        body.push('\n');
        body.push_str(&output);
    }
    let fence = "`".repeat((longest_backtick_run(&body) + 1).max(3));

    let mut md = String::new();
    if !caption.is_empty() {
        md.push_str(&caption.join(" | "));
        md.push_str("\n\n");
    }
    md.push_str(&format!("{fence}console\n{body}\n{fence}\n"));
    (md, masked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_with_caption_and_fence() {
        let (md, n) = block_markdown(
            "echo token=ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            Some("/home/u/proj"),
            "12ms",
            Some(0),
            "token=ghp_abcdefghijklmnopqrstuvwxyz0123456789\n",
            true,
        );
        assert_eq!(n, 2);
        assert_eq!(
            md,
            "cwd: /home/u/proj | duração: 12ms | saída: 0\n\n```console\n$ echo token=••••\ntoken=••••\n```\n"
        );
    }

    #[test]
    fn markdown_without_masking_keeps_secret() {
        let (md, n) = block_markdown(
            "echo ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            None,
            "",
            None,
            "",
            false,
        );
        assert_eq!(n, 0);
        assert!(md.contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789"));
    }

    #[test]
    fn markdown_with_empty_output_is_valid() {
        let (md, _) = block_markdown("true", Some("/tmp"), "1ms", Some(0), "", true);
        assert_eq!(
            md,
            "cwd: /tmp | duração: 1ms | saída: 0\n\n```console\n$ true\n```\n"
        );
        let (md, _) = block_markdown("true", None, "", None, "", true);
        assert_eq!(md, "```console\n$ true\n```\n");
    }

    #[test]
    fn markdown_fence_outgrows_backticks_in_output() {
        let (md, _) = block_markdown(
            "cat README.md",
            None,
            "",
            None,
            "```rust\nfn main() {}\n```\n",
            true,
        );
        assert!(md.starts_with("````console\n"));
        assert!(md.ends_with("\n````\n"));
        let (md, _) = block_markdown("x", None, "", None, "`````` six", true);
        assert!(md.starts_with("```````console\n"));
    }

    #[test]
    fn markdown_cwd_newlines_do_not_break_caption() {
        let (md, _) = block_markdown("ls", Some("/a\n/b"), "", Some(1), "", true);
        assert_eq!(md.lines().next(), Some("cwd: /a /b | saída: 1"));
    }
}
