use crate::i18n::{tr, trf};

/// Normalize a user-entered project URL so schemes are explicit (`https://` default)
/// and only safe web schemes (`http://`, `https://`) are accepted.
pub fn normalize_web_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(tr("URL não pode ficar vazia").to_string());
    }
    if trimmed.contains(char::is_whitespace) {
        return Err(tr("URL não pode conter espaços").to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(trimmed.to_string());
    }
    if lower.contains("://") {
        return Err(tr("Apenas URLs http:// ou https:// são suportadas").to_string());
    }
    // Reject non-http schemes like `javascript:...` or `mailto:...` while still allowing `localhost:3000`.
    let before_slash = trimmed.split('/').next().unwrap_or(trimmed);
    if let Some((_, after_colon)) = before_slash.split_once(':') {
        if after_colon.is_empty() || !after_colon.chars().all(|c| c.is_ascii_digit()) {
            return Err(tr("Apenas URLs http:// ou https:// são suportadas").to_string());
        }
    }
    Ok(format!("https://{trimmed}"))
}

/// Normalize a user-entered project link URL, allowing `http://`, `https://`, plus the two
/// read-only Obsidian deep-link actions (`obsidian://open`, `obsidian://search`).
pub fn normalize_project_link_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("obsidian://") {
        orbit_core::project_config::check_link_url(trimmed)?;
        return Ok(trimmed.to_string());
    }
    normalize_web_url(trimmed)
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
    /// Hyperlink do terminal (OSC 8) cujo texto mostra um endereco e cujo
    /// destino real e outro site.
    MisleadingText,
}

impl SuspiciousLink {
    pub fn reason(self) -> &'static str {
        match self {
            SuspiciousLink::NonHttpScheme => {
                tr("O link não usa http/https; abrir entrega o endereço a outro aplicativo do sistema.")
            }
            SuspiciousLink::Userinfo => {
                tr("O link tem userinfo antes do @: o host real é o que vem depois do @, não o nome antes dele.")
            }
            SuspiciousLink::StrangeHost => {
                tr("O host do link é incomum (punycode, caracteres não-ASCII ou codificados) e pode imitar um site conhecido.")
            }
            SuspiciousLink::MisleadingText => {
                tr("O texto do link mostra um endereço, mas o destino real é outro site.")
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

/// TLDs que, sem esquema, fazem o texto parecer um site (`github.com`).
const COMMON_TLDS: &[&str] = &[
    "com", "net", "org", "io", "dev", "app", "co", "br", "ai", "gov", "edu", "info", "me", "us",
    "uk", "de", "pt", "eu", "cloud", "site", "online", "xyz", "ru", "cn",
];

/// Host de um endereco web (`https://Host:443/x` ou `host.com/x`), em
/// minusculas, sem porta e sem `www.`. `None` quando o texto nao parece um
/// endereco web.
fn web_host(text: &str) -> Option<String> {
    let trimmed = text
        .trim()
        .trim_end_matches(['.', ',', ';', ':', ')', ']', '>', '"', '\''])
        .trim_start_matches(['(', '[', '<', '"', '\'']);
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return None;
    }
    let has_scheme = link_scheme(trimmed).is_some();
    let rest = match link_scheme(trimmed).as_deref() {
        Some("http" | "https") => trimmed.split_once("://")?.1,
        Some(_) => return None,
        None => trimmed,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    let host = authority
        .strip_prefix('[')
        .and_then(|r| r.split(']').next())
        .unwrap_or_else(|| authority.split(':').next().unwrap_or(authority))
        .to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let valid_chars = host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
    let ipv4 = labels.len() == 4
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.len() <= 3 && l.chars().all(|c| c.is_ascii_digit()));
    // Dominio precisa terminar num TLD de letras: `v1.2` nao e endereco.
    let domain = labels.len() >= 2
        && labels.iter().all(|l| !l.is_empty())
        && labels
            .last()
            .is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()));
    // Sem esquema, `README.md` ou `main.rs` sao nomes de arquivo: so conta como
    // endereco com `www.` ou um TLD comum de sites.
    let bare_ok = has_scheme
        || host.starts_with("www.")
        || labels.last().is_some_and(|tld| COMMON_TLDS.contains(tld));
    let looks_like_host = valid_chars && (host == "localhost" || ipv4 || (domain && bare_ok));
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    looks_like_host.then_some(host)
}

/// Verifica um hyperlink explicito do terminal (OSC 8): alem das regras de
/// [`suspicious_link`] para o destino, o texto visivel nao pode mostrar um
/// endereco de outro site (ex.: texto `github.com`, destino `evil.example`).
pub fn suspicious_hyperlink(text: &str, uri: &str) -> Option<SuspiciousLink> {
    if let Some(reason) = suspicious_link(uri) {
        return Some(reason);
    }
    match (web_host(text), web_host(uri)) {
        (Some(shown), Some(real)) if shown != real => Some(SuspiciousLink::MisleadingText),
        _ => None,
    }
}

/// Caminho local de um link `file://` (host vazio, `localhost` ou o nome da
/// maquina), com `%xx` decodificado e `/C:/x` normalizado para `C:/x`.
pub fn file_uri_path(uri: &str) -> Option<std::path::PathBuf> {
    let trimmed = uri.trim();
    if link_scheme(trimmed).as_deref() != Some("file") {
        return None;
    }
    orbit_pty::parse_osc7_cwd(trimmed.as_bytes()).map(std::path::PathBuf::from)
}

/// Arquivo existente dentro do workspace, ja canonicalizado. Links que saem
/// do workspace (inclusive por `..` ou atalho simbolico) ficam de fora.
pub fn file_in_workspace(
    path: &std::path::Path,
    root: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let file = dunce::canonicalize(path).ok()?;
    let root = dunce::canonicalize(root).ok()?;
    (file.is_file() && file.starts_with(&root)).then_some(file)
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
        return Err(tr("Apenas URLs http:// ou https:// são suportadas").to_string());
    }
    open::that_detached(trimmed).map_err(|err| {
        trf(
            "Não foi possível abrir {url}: {err}",
            &[("url", &trimmed), ("err", &err)],
        )
    })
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
    open::that_detached(&normalized).map_err(|err| {
        trf(
            "Não foi possível abrir {url}: {err}",
            &[("url", &normalized), ("err", &err)],
        )
    })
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

        assert_eq!(
            normalize_project_link_url("obsidian://open?vault=Work&file=Plan").unwrap(),
            "obsidian://open?vault=Work&file=Plan"
        );
        assert_eq!(
            normalize_project_link_url("obsidian://search?query=orbit").unwrap(),
            "obsidian://search?query=orbit"
        );
        assert!(normalize_project_link_url("obsidian://new?file=x").is_err());
        assert!(normalize_project_link_url("file:///etc/passwd").is_err());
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

    #[test]
    fn hyperlink_text_cannot_show_another_site() {
        // Texto que mostra outro host: confirmacao.
        assert_eq!(
            suspicious_hyperlink("github.com", "https://evil.example/login"),
            Some(SuspiciousLink::MisleadingText)
        );
        assert_eq!(
            suspicious_hyperlink(
                "https://dev.azure.com/org",
                "https://dev.azure.com.evil.example/"
            ),
            Some(SuspiciousLink::MisleadingText)
        );
        // Mesmo host (maiusculas, www., porta, caminho diferente) passa.
        assert_eq!(
            suspicious_hyperlink("WWW.GitHub.com", "https://github.com/cpracideli/orbit"),
            None
        );
        assert_eq!(
            suspicious_hyperlink("(localhost:3000/docs)", "http://localhost:3000/"),
            None
        );
        // Texto comum (nao e endereco) nao compara hosts.
        assert_eq!(suspicious_hyperlink("Azure", "https://dev.azure.com"), None);
        assert_eq!(
            suspicious_hyperlink("ver detalhes", "https://example.com"),
            None
        );
        assert_eq!(suspicious_hyperlink("v1.2", "https://example.com"), None);
        assert_eq!(
            suspicious_hyperlink("README.md", "https://github.com/cpracideli/orbit"),
            None
        );
        assert_eq!(
            suspicious_hyperlink("https://docs.rs/iced", "https://evil.example/"),
            Some(SuspiciousLink::MisleadingText)
        );
        // As regras do destino continuam valendo.
        assert_eq!(
            suspicious_hyperlink("Azure", "https://dev.azure.com@evil.example/"),
            Some(SuspiciousLink::Userinfo)
        );
        assert_eq!(
            suspicious_hyperlink("relatorio.txt", "file:///tmp/relatorio.txt"),
            Some(SuspiciousLink::NonHttpScheme)
        );
    }

    #[test]
    fn parses_file_uris_and_keeps_them_inside_the_workspace() {
        assert_eq!(
            file_uri_path("file:///home/caio/my%20repo/a.rs"),
            Some(std::path::PathBuf::from("/home/caio/my repo/a.rs"))
        );
        assert_eq!(
            file_uri_path("file://localhost/C:/Users/Caio/a.rs"),
            Some(std::path::PathBuf::from("C:/Users/Caio/a.rs"))
        );
        assert_eq!(file_uri_path("https://example.com/a.rs"), None);
        assert_eq!(file_uri_path("/home/caio/a.rs"), None);

        let root = std::env::temp_dir().join(format!("orbit-osc8-{}", uuid::Uuid::new_v4()));
        let inside = root.join("src").join("main.rs");
        std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
        std::fs::write(&inside, "fn main() {}").unwrap();
        let outside =
            std::env::temp_dir().join(format!("orbit-osc8-out-{}.rs", uuid::Uuid::new_v4()));
        std::fs::write(&outside, "").unwrap();

        assert!(file_in_workspace(&inside, &root).is_some());
        // `..` que sai do workspace, pasta e arquivo inexistente ficam de fora.
        assert!(file_in_workspace(
            &root.join("src/../../").join(outside.file_name().unwrap()),
            &root
        )
        .is_none());
        assert!(file_in_workspace(&outside, &root).is_none());
        assert!(file_in_workspace(&root.join("src"), &root).is_none());
        assert!(file_in_workspace(&root.join("nao-existe.rs"), &root).is_none());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&outside);
    }
}
