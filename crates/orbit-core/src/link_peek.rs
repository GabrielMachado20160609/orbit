//! Extração de uma prévia de leitura a partir de HTML, para a prévia rápida
//! de link (Peek). Sem dependências de parser: um varredor de tags simples,
//! tolerante a HTML malformado, que nunca executa nada da página.

/// Limite de parágrafos extraídos.
pub const MAX_PARAGRAPHS: usize = 40;
/// Limite total de caracteres no corpo extraído.
pub const MAX_BODY_CHARS: usize = 8_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PagePreview {
    pub title: Option<String>,
    pub site_name: Option<String>,
    pub description: Option<String>,
    pub paragraphs: Vec<Paragraph>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paragraph {
    pub heading: bool,
    pub text: String,
}

/// Indica se o `Content-Type` da resposta pode virar prévia.
pub fn is_previewable_content_type(content_type: &str) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "text/html" | "application/xhtml+xml" | "text/plain" | ""
    )
}

/// Prévia de um texto puro: parágrafos separados por linha em branco.
pub fn extract_plain_text(body: &str) -> PagePreview {
    let mut out = PagePreview::default();
    let mut total = 0usize;
    for chunk in body.split("\n\n") {
        let text = collapse_ws(chunk);
        if text.is_empty() {
            continue;
        }
        if !push_paragraph(&mut out.paragraphs, &mut total, text, false) {
            break;
        }
    }
    out
}

/// Prévia de uma página HTML: título, nome do site, descrição e o texto
/// dos blocos de leitura (parágrafos, títulos, itens de lista, citações).
pub fn extract_preview(html: &str) -> PagePreview {
    let mut out = PagePreview::default();
    let mut og_title: Option<String> = None;
    let mut title_buf: Option<String> = None;
    let mut title_done = false;
    let mut block: Option<(bool, String)> = None;
    let mut skip_until: Option<&'static str> = None;
    let mut total = 0usize;
    let mut full = false;

    let bytes = html.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            let next = memchr(b'<', &bytes[i..]).map_or(bytes.len(), |n| i + n);
            let raw = &html[i..next];
            if skip_until.is_none() {
                if let Some(buf) = title_buf.as_mut() {
                    buf.push_str(raw);
                } else if let Some((_, buf)) = block.as_mut() {
                    buf.push_str(raw);
                }
            }
            i = next;
            continue;
        }
        // Comentários e declarações.
        if html[i..].starts_with("<!--") {
            i = html[i + 4..]
                .find("-->")
                .map_or(bytes.len(), |n| i + 4 + n + 3);
            continue;
        }
        let Some(end) = memchr(b'>', &bytes[i..]).map(|n| i + n) else {
            break;
        };
        let tag = &html[i + 1..end];
        i = end + 1;
        if tag.starts_with('!') || tag.starts_with('?') {
            continue;
        }
        let closing = tag.starts_with('/');
        let name = tag_name(tag.trim_start_matches('/'));

        if let Some(wanted) = skip_until {
            if closing && name == wanted {
                skip_until = None;
            }
            continue;
        }

        match name.as_str() {
            "script" | "style" | "noscript" | "svg" | "template" | "iframe" | "nav" | "footer"
            | "form" | "button" | "select"
                if !closing && !tag.trim_end().ends_with('/') =>
            {
                skip_until = Some(static_name(&name));
            }
            "title" if !title_done => {
                if closing {
                    if let Some(buf) = title_buf.take() {
                        let t = collapse_ws(&decode_entities(&buf));
                        if !t.is_empty() {
                            out.title = Some(t);
                        }
                    }
                    title_done = true;
                } else {
                    title_buf = Some(String::new());
                }
            }
            "meta" => {
                let key = attr(tag, "property")
                    .or_else(|| attr(tag, "name"))
                    .map(|k| k.to_ascii_lowercase());
                let content = attr(tag, "content").map(|c| collapse_ws(&decode_entities(&c)));
                if let (Some(key), Some(content)) = (key, content) {
                    if content.is_empty() {
                        continue;
                    }
                    match key.as_str() {
                        "og:title" => og_title = og_title.or(Some(content)),
                        "og:site_name" => out.site_name = out.site_name.or(Some(content)),
                        "og:description" => out.description = Some(content),
                        "description" if out.description.is_none() => {
                            out.description = Some(content)
                        }
                        _ => {}
                    }
                }
            }
            "p" | "h1" | "h2" | "h3" | "h4" | "li" | "blockquote" | "pre" | "dd" | "td"
            | "figcaption" => {
                if let Some((heading, buf)) = block.take() {
                    let text = collapse_ws(&decode_entities(&buf));
                    if !full && !text.is_empty() {
                        full = !push_paragraph(&mut out.paragraphs, &mut total, text, heading);
                    }
                }
                if !closing {
                    block = Some((name.starts_with('h'), String::new()));
                }
            }
            "br" => {
                if let Some((_, buf)) = block.as_mut() {
                    buf.push(' ');
                }
            }
            _ => {}
        }
    }
    if let Some((heading, buf)) = block.take() {
        let text = collapse_ws(&decode_entities(&buf));
        if !full && !text.is_empty() {
            push_paragraph(&mut out.paragraphs, &mut total, text, heading);
        }
    }
    if out.title.is_none() {
        out.title = og_title;
    }
    out
}

fn push_paragraph(
    list: &mut Vec<Paragraph>,
    total: &mut usize,
    text: String,
    heading: bool,
) -> bool {
    // Fragmentos curtos fora de títulos costumam ser menus e rótulos.
    if !heading && text.chars().count() < 25 {
        return true;
    }
    if list.last().is_some_and(|p| p.text == text) {
        return true;
    }
    let remaining = MAX_BODY_CHARS.saturating_sub(*total);
    if remaining == 0 || list.len() >= MAX_PARAGRAPHS {
        return false;
    }
    let text = if text.chars().count() > remaining {
        let cut: String = text.chars().take(remaining).collect();
        format!("{}…", cut.trim_end())
    } else {
        text
    };
    *total += text.chars().count();
    list.push(Paragraph { heading, text });
    *total < MAX_BODY_CHARS && list.len() < MAX_PARAGRAPHS
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|b| *b == needle)
}

fn tag_name(tag: &str) -> String {
    tag.chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn static_name(name: &str) -> &'static str {
    match name {
        "script" => "script",
        "style" => "style",
        "noscript" => "noscript",
        "svg" => "svg",
        "template" => "template",
        "iframe" => "iframe",
        "nav" => "nav",
        "footer" => "footer",
        "form" => "form",
        "button" => "button",
        _ => "select",
    }
}

/// Valor de um atributo, com ou sem aspas.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0usize;
    while let Some(pos) = lower[from..].find(name) {
        let start = from + pos;
        from = start + name.len();
        let before_ok = start == 0
            || lower.as_bytes()[start - 1].is_ascii_whitespace()
            || lower.as_bytes()[start - 1] == b'/';
        if !before_ok {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
            _ => rest
                .split(|c: char| c.is_whitespace() || c == '>')
                .next()
                .unwrap_or("")
                .trim_end_matches('/'),
        };
        return Some(value.to_string());
    }
    None
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Decodifica as entidades mais comuns e as numéricas.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let Some(semi) = rest.find(';').filter(|n| *n <= 11) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            "laquo" => Some('«'),
            "raquo" => Some('»'),
            "copy" => Some('©'),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_title_meta_and_reading_blocks() {
        let html = r#"<!doctype html><html><head>
            <title>  Notas de versão &amp; mudanças </title>
            <meta property="og:site_name" content="Exemplo">
            <meta name=description content="Resumo curto da página">
            <style>p { color: red }</style>
            <script>var p = "<p>não deve aparecer</p>";</script>
            </head><body>
            <nav><p>Menu principal com links que não interessam aqui</p></nav>
            <h1>Versão 2.0</h1>
            <p>Este parágrafo descreve a versão com detalhe suficiente.<br>Segunda linha.</p>
            <!-- <p>comentado e ignorado de propósito, bem longo</p> -->
            <ul><li>Item de lista também conta como leitura, se for longo</li><li>curto</li></ul>
            <footer><p>Rodapé com direitos reservados e outros textos</p></footer>
            </body></html>"#;
        let p = extract_preview(html);
        assert_eq!(p.title.as_deref(), Some("Notas de versão & mudanças"));
        assert_eq!(p.site_name.as_deref(), Some("Exemplo"));
        assert_eq!(p.description.as_deref(), Some("Resumo curto da página"));
        let texts: Vec<&str> = p.paragraphs.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "Versão 2.0",
                "Este parágrafo descreve a versão com detalhe suficiente. Segunda linha.",
                "Item de lista também conta como leitura, se for longo",
            ]
        );
        assert!(p.paragraphs[0].heading);
    }

    #[test]
    fn caps_body_and_decodes_entities() {
        let html: String = (0..20)
            .map(|n| format!("<p>{n} {}</p>", "palavra ".repeat(200)))
            .collect();
        let p = extract_preview(&html);
        let total: usize = p.paragraphs.iter().map(|p| p.text.chars().count()).sum();
        assert!(total <= MAX_BODY_CHARS + 1);
        assert!(p.paragraphs.last().unwrap().text.ends_with('…'));
        assert_eq!(
            decode_entities("a &#233; &#xE7; &bogus; &"),
            "a é ç &bogus; &"
        );
    }

    #[test]
    fn plain_text_and_content_types() {
        let p = extract_plain_text(
            "Primeiro parágrafo de texto puro longo.\n\n\nSegundo bloco de texto, também longo.",
        );
        assert_eq!(p.paragraphs.len(), 2);
        assert!(is_previewable_content_type("text/html; charset=utf-8"));
        assert!(is_previewable_content_type("text/plain"));
        assert!(!is_previewable_content_type("application/pdf"));
        assert!(!is_previewable_content_type("image/png"));
    }

    #[test]
    fn og_title_is_fallback_and_malformed_html_is_safe() {
        let p = extract_preview(
            r#"<meta property="og:title" content="Só OG"><p>texto sem fechar e ainda assim lido até o fim"#,
        );
        assert_eq!(p.title.as_deref(), Some("Só OG"));
        assert_eq!(p.paragraphs.len(), 1);
        let p = extract_preview("<p>abc <b");
        assert!(p.paragraphs.is_empty());
    }
}
