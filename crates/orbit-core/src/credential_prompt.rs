//! Deteccao de pedidos de senha ou confirmacao na linha do cursor do terminal.
//!
//! Quando um comando (ou agente) para numa linha como `[sudo] password for caio:` ou
//! `Are you sure you want to continue connecting (yes/no/[fingerprint])?`, a sessao passa a
//! "aguardar voce". O Orbit so sinaliza: nunca digita nada no lugar do usuario.

use chrono::{DateTime, Utc};

/// Linhas mais longas que isto nao sao tratadas como prompt.
const MAX_PROMPT_CHARS: usize = 240;

/// O que o prompt esta pedindo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialPromptKind {
    /// Senha (`sudo`, `ssh`, `su`, git por HTTPS...).
    Password,
    /// Frase secreta de chave (`ssh`, `gpg`, OpenSSL).
    Passphrase,
    /// Usuario ou login (`Username for ...`, `gh auth login`).
    Login,
    /// Confirmacao `(yes/no)`, `[Y/n]`.
    Confirmation,
}

impl CredentialPromptKind {
    /// Rotulo curto em portugues, usado depois de "aguardando você".
    pub fn label(self) -> &'static str {
        match self {
            Self::Password => "senha",
            Self::Passphrase => "frase secreta",
            Self::Login => "login",
            Self::Confirmation => "confirmação",
        }
    }
}

const PASSWORD_WORDS: &[&str] = &[
    "password",
    "senha",
    "passwort",
    "contraseña",
    "mot de passe",
    "pin for",
    "pin:",
];

const LOG_PREFIXES: &[&str] = &[
    "error", "erro", "warn", "info", "debug", "trace", "fatal", "fail", "panic", "note:", "hint:",
    "//", "#", "--", "*", ">",
];

const GITHUB_LOGIN_PHRASES: &[&str] = &[
    "paste your authentication token",
    "press enter to open github.com",
    "how would you like to authenticate github cli",
    "authenticate git with your github credentials",
];

const CONFIRM_SUFFIXES: &[&str] = &[
    "[y/n]",
    "(y/n)",
    "[s/n]",
    "(s/n)",
    "[yes/no]",
    "(yes/no)",
    "[sim/não]",
    "(sim/não)",
];

/// Remove do fim pontuacao de prompt (`?`, `:`) e espacos.
fn trim_prompt_tail(s: &str) -> &str {
    s.trim_end_matches(|c: char| c.is_whitespace() || c == '?' || c == ':')
}

/// Classifica a linha do cursor. Devolve `None` para linhas comuns de log, codigo ou saida.
///
/// A linha precisa *terminar* no pedido (`:` ou `?`, ou um seletor `[Y/n]`), nao comecar com
/// espaco (indentacao de YAML/codigo) nem com prefixo de log (`error:`, `INFO`, `#`...).
pub fn detect_credential_prompt(line: &str) -> Option<CredentialPromptKind> {
    let line = line.trim_end();
    if line.is_empty() || line.chars().count() > MAX_PROMPT_CHARS {
        return None;
    }
    if line.starts_with(char::is_whitespace) {
        return None;
    }
    let lower = line.to_lowercase();
    if LOG_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return None;
    }

    if GITHUB_LOGIN_PHRASES.iter().any(|p| lower.contains(p)) {
        return Some(CredentialPromptKind::Login);
    }

    // `(yes/no/[fingerprint])?` do ssh, `[Y/n]` do apt, `(y/N):` etc.
    let tail = trim_prompt_tail(&lower);
    if lower.contains("(yes/no") && (lower.ends_with('?') || lower.ends_with(':')) {
        return Some(CredentialPromptKind::Confirmation);
    }
    if CONFIRM_SUFFIXES.iter().any(|s| tail.ends_with(s)) {
        return Some(CredentialPromptKind::Confirmation);
    }

    // Daqui em diante so pedidos que terminam em ":".
    if !lower.ends_with(':') {
        return None;
    }
    let before = &lower[..lower.len() - 1];
    // `password: hunter2` ja respondido ou `key=value` nao sao pedidos.
    if before.contains('=') {
        return None;
    }
    if before.contains("passphrase") || before.contains("pass phrase") {
        return Some(CredentialPromptKind::Passphrase);
    }
    if PASSWORD_WORDS.iter().any(|w| before.contains(w)) || before.starts_with("[sudo]") {
        // `sudo: 3 incorrect password attempts:` e afins sao mensagens, nao pedidos.
        if before.contains("incorrect") || before.contains("failed") || before.contains("invalid") {
            return None;
        }
        return Some(CredentialPromptKind::Password);
    }
    if before.starts_with("username for") || before.starts_with("login for") {
        return Some(CredentialPromptKind::Login);
    }
    None
}

/// Pedido ativo numa sessao.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveCredentialPrompt {
    pub kind: CredentialPromptKind,
    /// Linha absoluta do cursor quando o pedido apareceu.
    pub line: i64,
    pub text: String,
    pub since: DateTime<Utc>,
}

/// Estado do pedido de senha/confirmacao de uma sessao.
///
/// `observe` e chamado depois de cada saida com a linha do cursor; `on_user_input` quando o
/// usuario digita. Um pedido ja respondido (mesma linha e texto) nao volta a ser sinalizado
/// so porque chegou outra saida sem mudar a linha.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CredentialPromptTracker {
    active: Option<ActiveCredentialPrompt>,
    acknowledged: Option<(i64, String)>,
}

impl CredentialPromptTracker {
    pub fn active(&self) -> Option<&ActiveCredentialPrompt> {
        self.active.as_ref()
    }

    /// Avalia a linha do cursor. Devolve `true` quando um pedido novo acabou de aparecer.
    pub fn observe(&mut self, cursor_line: i64, text: &str, now: DateTime<Utc>) -> bool {
        let text = text.trim_end();
        let Some(kind) = detect_credential_prompt(text) else {
            self.active = None;
            self.acknowledged = None;
            return false;
        };
        if self
            .acknowledged
            .as_ref()
            .is_some_and(|(line, t)| *line == cursor_line && t == text)
        {
            return false;
        }
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.line == cursor_line && a.text == text)
        {
            return false;
        }
        self.active = Some(ActiveCredentialPrompt {
            kind,
            line: cursor_line,
            text: text.to_string(),
            since: now,
        });
        true
    }

    /// O usuario respondeu (ou comecou a responder): o pedido deixa de aguardar.
    pub fn on_user_input(&mut self) {
        if let Some(active) = self.active.take() {
            self.acknowledged = Some((active.line, active.text));
        }
    }

    /// Saiu da tela (tela alternativa, sessao encerrada): esquece tudo.
    pub fn clear(&mut self) {
        self.active = None;
        self.acknowledged = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use CredentialPromptKind::*;

    #[test]
    fn detects_real_prompts() {
        let cases = [
            ("[sudo] password for caio: ", Password),
            ("[sudo] senha para caio:", Password),
            ("Password:", Password),
            ("caio@192.168.0.10's password: ", Password),
            ("Password for 'https://caio@github.com': ", Password),
            ("Enter password:", Password),
            ("Senha:", Password),
            ("Enter PIN for 'PIV Card Holder pin (PIV_II)':", Password),
            ("Enter passphrase for key '/home/caio/.ssh/id_ed25519': ", Passphrase),
            ("Enter passphrase (empty for no passphrase):", Passphrase),
            ("Enter PEM pass phrase:", Passphrase),
            (
                "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
                Confirmation,
            ),
            ("Do you want to continue? [Y/n] ", Confirmation),
            (":: Proceed with installation? [Y/n]", Confirmation),
            ("Overwrite? (y/N):", Confirmation),
            ("Deseja continuar? [S/n]", Confirmation),
            ("Username for 'https://github.com': ", Login),
            ("? Paste your authentication token: ", Login),
            ("Press Enter to open github.com in your browser...", Login),
            (
                "? How would you like to authenticate GitHub CLI?  [Use arrows to move, type to filter]",
                Login,
            ),
        ];
        for (line, kind) in cases {
            assert_eq!(detect_credential_prompt(line), Some(kind), "{line:?}");
        }
    }

    #[test]
    fn ignores_normal_output_and_logs() {
        let cases = [
            "",
            "caio@host:~/orbit$",
            "PS C:\\Users\\caio>",
            "Password changed successfully.",
            "passwd: password updated successfully",
            "error: password authentication failed for user \"postgres\"",
            "ERROR: password:",
            "INFO password reset requested:",
            "WARN password: field is deprecated:",
            "sudo: 3 incorrect password attempts:",
            "Permission denied, please try again.",
            "password: hunter2",
            "  password:",
            "    db_password:",
            "# password:",
            "// TODO: ask for password:",
            "let password = read_password()?;",
            "Checking password policy...",
            "Remember to set (yes/no) flags in the config file",
            "Reading package lists... Done",
            "Compiling orbit v0.37.0",
            "test credential_prompt::tests::detects_real_prompts ... ok",
            "password_hash=abc:",
        ];
        for line in cases {
            assert_eq!(detect_credential_prompt(line), None, "{line:?}");
        }
    }

    #[test]
    fn very_long_lines_are_not_prompts() {
        let line = format!("{} password:", "x".repeat(300));
        assert_eq!(detect_credential_prompt(&line), None);
    }

    #[test]
    fn tracker_raises_once_and_clears_when_the_line_moves_on() {
        let t0 = Utc::now();
        let mut tracker = CredentialPromptTracker::default();
        assert!(!tracker.observe(10, "$ sudo apt update", t0));
        assert!(tracker.observe(11, "[sudo] password for caio: ", t0));
        assert_eq!(tracker.active().map(|a| a.kind), Some(Password));
        // Outra saida sem mudar a linha nao sinaliza de novo nem muda o inicio.
        assert!(!tracker.observe(11, "[sudo] password for caio:", t0 + Duration::seconds(5)));
        assert_eq!(tracker.active().map(|a| a.since), Some(t0));
        // A saida seguiu: nao aguarda mais.
        assert!(!tracker.observe(12, "Hit:1 http://archive.ubuntu.com", t0));
        assert!(tracker.active().is_none());
    }

    #[test]
    fn user_input_acknowledges_until_a_new_prompt_appears() {
        let t0 = Utc::now();
        let mut tracker = CredentialPromptTracker::default();
        assert!(tracker.observe(5, "Password:", t0));
        tracker.on_user_input();
        assert!(tracker.active().is_none());
        // Mesma linha (sem eco ao digitar a senha): continua respondido.
        assert!(!tracker.observe(5, "Password:", t0));
        assert!(tracker.active().is_none());
        // Senha errada: o sudo pergunta de novo numa linha nova.
        assert!(!tracker.observe(6, "Sorry, try again.", t0));
        assert!(tracker.observe(7, "[sudo] password for caio:", t0));
        assert!(tracker.active().is_some());
    }

    #[test]
    fn same_prompt_text_on_a_new_line_is_a_new_prompt() {
        let t0 = Utc::now();
        let mut tracker = CredentialPromptTracker::default();
        assert!(tracker.observe(1, "Password:", t0));
        tracker.on_user_input();
        assert!(tracker.observe(3, "Password:", t0));
        tracker.clear();
        assert!(tracker.active().is_none());
    }
}
