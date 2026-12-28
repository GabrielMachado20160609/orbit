//! Nome de uma aba de agente: o assunto da conversa, no lugar de "claude" em todas.
//!
//! O Claude Code põe o assunto no título do terminal ("✳ Corrigir o login"). Antes disso, ou
//! quando ele não dá título, vale o primeiro pedido feito na aba. Sem nenhum dos dois, a aba
//! fica com o nome do agente, e o ícone ao lado já diz qual agente é.

use orbit_core::AgentKind;

/// Tamanho máximo do assunto; as telas estreitas cortam mais.
const MAX_CHARS: usize = 48;

/// Assunto no título que a CLI pôs no terminal, sem o símbolo de estado da frente. `None` para
/// o título padrão. Só o Claude Code escreve o assunto ali: as outras CLIs põem pasta e estado.
///
/// Sem o símbolo, o título não é dele: no Windows, um comando que o agente roda (`npm`, um
/// `.cmd`) também troca o título do terminal.
pub fn from_terminal_title(agent: Option<AgentKind>, title: &str) -> Option<String> {
    if agent != Some(AgentKind::Claude) {
        return None;
    }
    let (mark, topic) = title.trim().split_once(' ')?;
    if mark.chars().any(is_text) {
        return None;
    }
    let topic = tidy(topic)?;
    let generic = ["claude code", "claude"];
    (!generic.contains(&topic.to_lowercase().as_str())).then_some(topic)
}

/// Assunto tirado de um pedido: a primeira linha com texto. Comandos da CLI (`/clear`, `!ls`)
/// não dizem o assunto.
pub fn from_prompt(prompt: &str) -> Option<String> {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.starts_with(['/', '!', '#', '<']) {
        return None;
    }
    tidy(line)
}

/// Letra, número ou pontuação comum; o resto são os símbolos de estado (✳, ◐, ⠂).
fn is_text(c: char) -> bool {
    c.is_alphanumeric() || c.is_ascii_punctuation()
}

fn tidy(text: &str) -> Option<String> {
    let flat = |text: &str| -> String {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .collect()
    };
    let mut line = flat(text);
    // Masked before the cut: a secret split by it would no longer be recognized later.
    if line.chars().count() > MAX_CHARS {
        line = flat(&orbit_core::secrets::mask_secrets(text).0);
    }
    let text = line;
    if !text.chars().any(char::is_alphanumeric) {
        return None;
    }
    if text.chars().count() <= MAX_CHARS {
        return Some(text);
    }
    // Corta entre palavras quando dá.
    let cut: String = text.chars().take(MAX_CHARS - 1).collect();
    let cut = match cut.rsplit_once(' ') {
        Some((head, _)) if head.chars().count() > MAX_CHARS / 2 => head,
        _ => &cut,
    };
    Some(format!(
        "{}…",
        cut.trim_end_matches([',', '.', ';', ':', ' '])
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: Option<AgentKind> = Some(AgentKind::Claude);

    #[test]
    fn claude_title_gives_the_topic_without_the_state_mark() {
        for mark in ["✳ ", "◐ ", "⠂ "] {
            assert_eq!(
                from_terminal_title(CLAUDE, &format!("{mark}Corrigir o login")).as_deref(),
                Some("Corrigir o login")
            );
        }
        // Um assunto que começa com número ou aspas fica inteiro.
        assert_eq!(
            from_terminal_title(CLAUDE, "✳ 3 testes quebrados").as_deref(),
            Some("3 testes quebrados")
        );
    }

    #[test]
    fn default_titles_and_those_of_other_programs_are_not_topics() {
        for title in [
            "Claude Code",
            "✳ Claude Code",
            "claude",
            "",
            "✳ ",
            "C:\\Users\\caio\\claude.exe",
            "/usr/bin/claude",
            "~/dev/loja",
            "npm run test",
            "Administrator: C:\\WINDOWS\\system32\\cmd.exe",
        ] {
            assert_eq!(from_terminal_title(CLAUDE, title), None, "{title}");
        }
        assert_eq!(
            from_terminal_title(Some(AgentKind::Codex), "◇ Ready (loja)"),
            None
        );
        assert_eq!(from_terminal_title(None, "Corrigir o login"), None);
    }

    #[test]
    fn a_request_gives_its_first_line() {
        assert_eq!(
            from_prompt("\n  Arrume   o login\n\nDetalhes").as_deref(),
            Some("Arrume o login")
        );
        for command in ["/clear", "!ls", "", "   ", "???"] {
            assert_eq!(from_prompt(command), None, "{command}");
        }
    }

    #[test]
    fn long_requests_are_cut_between_words() {
        let long = from_prompt(
            "Troque a biblioteca de datas, porque a atual não entende o fuso de São Paulo",
        )
        .unwrap();
        assert_eq!(long, "Troque a biblioteca de datas, porque a atual…");
        let glued = from_prompt(&"á".repeat(200)).unwrap();
        assert_eq!(glued.chars().count(), MAX_CHARS);
    }

    #[test]
    fn secrets_are_masked_before_the_topic_is_cut() {
        // The 48-character cut falls inside the password, before the `@`.
        let prompt = "Fix the login of postgres://admin:TopicSecretPassw0rd@db.internal/app";
        let topics = [
            from_prompt(prompt),
            from_terminal_title(CLAUDE, &format!("\u{2733} {prompt}")),
        ];
        for topic in topics {
            let handover = orbit_core::context_guard::Handover {
                goal: topic,
                ..Default::default()
            }
            .render();
            assert!(handover.contains("postgres://admin:"), "{handover}");
            assert!(!handover.contains("Topic"), "{handover}");
        }
    }
}
