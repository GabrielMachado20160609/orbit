/// Normalize a user-entered project URL so schemes are explicit (`https://` default)
/// and only safe web schemes (`http://`, `https://`) are accepted.
pub fn normalize_web_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL não pode ficar vazia".to_string());
    }
    if trimmed.contains(char::is_whitespace) {
        return Err("URL não pode conter espaços".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(trimmed.to_string());
    }
    if lower.contains("://") {
        return Err("Apenas URLs http:// ou https:// são suportadas".to_string());
    }
    // Reject non-http schemes like `javascript:...` or `mailto:...` while still allowing `localhost:3000`.
    let before_slash = trimmed.split('/').next().unwrap_or(trimmed);
    if let Some((_, after_colon)) = before_slash.split_once(':') {
        if after_colon.is_empty() || !after_colon.chars().all(|c| c.is_ascii_digit()) {
            return Err("Apenas URLs http:// ou https:// são suportadas".to_string());
        }
    }
    Ok(format!("https://{trimmed}"))
}

/// Por que um link pede confirmacao antes de abrir: ele nao e http/https, ou
/// o destino real pode ser diferente do que o texto do link sugere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspiciousLink {
    /// Esquema diferente de http/https (ex.: `mailto:`, `file:`, `vscode://`):
    /// abrir entrega o link a outro aplicativo do sistema.
    NonHttpScheme,
    /// Userinfo na autoridade (`https://github.com@exemplo.ru/`): o host real
    /// e o que vem depois do `@`, nao o nome conhecido antes dele.
    Userinfo,
    /// Host estranho: punycode (`xn--`), caracteres nao-ASCII (homografo),
    /// `%` ou `\` na autoridade, ou host vazio.
    StrangeHost,
}

impl SuspiciousLink {
    pub fn reason(self) -> &'static str {
        match self {
            SuspiciousLink::NonHttpScheme => {
                "O link não usa http/https; abrir entrega o endereço a outro aplicativo do sistema."
            }
            SuspiciousLink::Userinfo => {
                "O link tem userinfo antes do @: o host real é o que vem depois do @, não o nome antes dele."
            }
            SuspiciousLink::StrangeHost => {
                "O host do link é incomum (punycode, caracteres não-ASCII ou codificados) e pode imitar um site conhecido."
            }
        }
    }
}

/// Esquema do link, se houver um: `Some("https")` em `https://...`,
/// `Some("mailto")` em `mailto:...`. `host:porta` nao e esquema.
fn link_scheme(trimmed: &str) -> Option<String> {
    let before_slash = trimmed.split('/').next().unwrap_or(trimmed);
    let (candidate, after_colon) = before_slash.split_once(':')?;
    let valid = candidate.len() > 1
        && candidate
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        && candidate
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    // `localhost:3000` e host:porta, nao esquema.
    let host_port = !after_colon.is_empty() && after_colon.chars().all(|c| c.is_ascii_digit());
    if valid && !host_port {
        Some(candidate.to_ascii_lowercase())
    } else {
        None
    }
}

/// Esquemas que executam script: nunca abrem, nem com confirmacao.
pub fn is_blocked_link_scheme(url: &str) -> bool {
    matches!(
        link_scheme(url.trim()).as_deref(),
        Some("javascript" | "data" | "vbscript")
    )
}

/// Detecta link suspeito ou nao-http que pede confirmacao antes de abrir.
/// `None` para http/https comum (inclui `localhost:3000` e host sem esquema).
pub fn suspicious_link(url: &str) -> Option<SuspiciousLink> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return None;
    }
    if trimmed.starts_with("//") {
        return Some(SuspiciousLink::StrangeHost);
    }
    let authority = match link_scheme(trimmed).as_deref() {
        Some("http" | "https") => trimmed
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(trimmed),
        Some(_) => return Some(SuspiciousLink::NonHttpScheme),
        None => trimmed,
    };
    let authority = authority.split(['/', '?', '#']).next().unwrap_or(authority);
    if authority.contains('@') {
        return Some(SuspiciousLink::Userinfo);
    }
    let host = authority
        .strip_prefix('[')
        .and_then(|rest| rest.split(']').next())
        .unwrap_or_else(|| authority.split(':').next().unwrap_or(authority));
    let strange = host.is_empty()
        || !host.is_ascii()
        || host.contains(['%', '\\'])
        || host
            .split('.')
            .any(|label| label.to_ascii_lowercase().starts_with("xn--"));
    if strange {
        return Some(SuspiciousLink::StrangeHost);
    }
    None
}

/// Abre um link nao-http depois da confirmacao do usuario, entregando o
/// endereco ao aplicativo padrao do sistema. Esquemas de script e texto sem
/// esquema continuam recusados.
pub fn open_url_after_confirmation(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.contains(char::is_whitespace)
        || is_blocked_link_scheme(trimmed)
        || link_scheme(trimmed).is_none()
    {
        return Err("Apenas URLs http:// ou https:// são suportadas".to_string());
    }
    open::that_detached(trimmed).map_err(|err| format!("Não foi possível abrir {trimmed}: {err}"))
}

/// Centralized URL opener for Orbit.
///
/// Today both `external = true` and `external = false` launch the OS default browser via
/// `open::that_detached` so the UI thread never blocks. Milestone M13 will route
/// `external = false` to Orbit's integrated browser view through this single entry point.
pub fn open_url(url: &str, external: bool) -> Result<(), String> {
    let normalized = normalize_web_url(url)?;
    // Reserved for M13 integrated browser routing.
    let _ = external;
    open::that_detached(&normalized)
        .map_err(|err| format!("Não foi possível abrir {normalized}: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_validates_web_urls() {
        assert_eq!(
            normalize_web_url("https://github.com/cpracideli/orbit").unwrap(),
            "https://github.com/cpracideli/orbit"
        );
        assert_eq!(
            normalize_web_url("http://localhost:3000").unwrap(),
            "http://localhost:3000"
        );
        assert_eq!(
            normalize_web_url("github.com/cpracideli/orbit").unwrap(),
            "https://github.com/cpracideli/orbit"
        );
        assert_eq!(
            normalize_web_url("localhost:3000/docs").unwrap(),
            "https://localhost:3000/docs"
        );
        assert!(normalize_web_url("").is_err());
        assert!(normalize_web_url("javascript:alert(1)").is_err());
        assert!(normalize_web_url("file:///etc/passwd").is_err());
        assert!(normalize_web_url("https://example.com/has space").is_err());
    }

    #[test]
    fn flags_suspicious_or_non_http_links() {
        // Nao-http pede confirmacao; esquema de script e bloqueado de vez.
        assert_eq!(
            suspicious_link("mailto:alguem@example.com"),
            Some(SuspiciousLink::NonHttpScheme)
        );
        assert_eq!(
            suspicious_link("file:///etc/passwd"),
            Some(SuspiciousLink::NonHttpScheme)
        );
        assert_eq!(
            suspicious_link("vscode://file/home/caio/orbit"),
            Some(SuspiciousLink::NonHttpScheme)
        );
        assert!(is_blocked_link_scheme("javascript:alert(1)"));
        assert!(is_blocked_link_scheme("DATA:text/html;base64,SGVsbG8="));
        assert!(!is_blocked_link_scheme("mailto:alguem@example.com"));
        assert!(open_url_after_confirmation("javascript:alert(1)").is_err());
        assert!(open_url_after_confirmation("example.com/sem-esquema").is_err());
        assert!(open_url_after_confirmation("mailto: com espaco").is_err());

        // Userinfo esconde o host real depois do @.
        assert_eq!(
            suspicious_link("https://github.com@evil.example/login"),
            Some(SuspiciousLink::Userinfo)
        );
        assert_eq!(
            suspicious_link("https://user:senha@example.com/"),
            Some(SuspiciousLink::Userinfo)
        );

        // Host estranho: punycode, homografo nao-ASCII, % ou \ na autoridade.
        assert_eq!(
            suspicious_link("https://xn--githb-2ya.example/"),
            Some(SuspiciousLink::StrangeHost)
        );
        assert_eq!(
            suspicious_link("https://gith\u{0443}b.example/"),
            Some(SuspiciousLink::StrangeHost)
        );
        assert_eq!(
            suspicious_link("https://%65vil.example/"),
            Some(SuspiciousLink::StrangeHost)
        );
        assert_eq!(
            suspicious_link("//evil.example/login"),
            Some(SuspiciousLink::StrangeHost)
        );

        // Links comuns nao pedem confirmacao.
        assert_eq!(suspicious_link("https://github.com/cpracideli/orbit"), None);
        assert_eq!(suspicious_link("http://localhost:3000/docs"), None);
        assert_eq!(suspicious_link("localhost:3000/docs"), None);
        assert_eq!(suspicious_link("github.com/cpracideli/orbit"), None);
        assert_eq!(suspicious_link("http://127.0.0.1:8080/health"), None);
        assert_eq!(suspicious_link("https://example.com/@usuario"), None);
        assert_eq!(suspicious_link(""), None);
    }
}
