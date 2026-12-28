//! Detecção e máscara de segredos comuns (tokens, PAT do Azure DevOps, senhas, credenciais em
//! URL). Usado ao copiar blocos do terminal e ao conferir o que vai num commit.

use regex::{Captures, Regex};
use std::sync::OnceLock;

/// Substituto usado no lugar de cada segredo encontrado.
pub const MASK: &str = "••••";

/// Padrões de segredo: tipo de padrão => regex. Cada regex tem teste próprio.
struct Patterns {
    alnum_run: Regex,
    github_token: Regex,
    sk_key: Regex,
    google_key: Regex,
    bearer: Regex,
    password: Regex,
    url_credentials: Regex,
    url_userinfo_token: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        // Sequências alfanuméricas; `mask_ado_pats` decide se são PAT do Azure DevOps.
        alnum_run: Regex::new(r"[A-Za-z0-9]+").expect("alnum_run"),
        // ghp_ / gho_ / ghu_ / ghs_ / ghr_ seguidos de 36+ caracteres.
        github_token: Regex::new(r"\bgh[pousr]_[A-Za-z0-9]{36,255}").expect("github_token"),
        // OpenAI / Anthropic: sk-..., sk-proj-..., sk-ant-...
        sk_key: Regex::new(r"\bsk-[A-Za-z0-9_-]{20,}").expect("sk_key"),
        // Chave de API do Google.
        google_key: Regex::new(r"\bAIza[0-9A-Za-z_-]{35}").expect("google_key"),
        bearer: Regex::new(r"(?i)\b(bearer\s+)([A-Za-z0-9._~+/=-]{12,})").expect("bearer"),
        // password=..., --password=..., Password=...; (connection string). Exige "=".
        password: Regex::new(
            r#"(?i)\b(password|passwd|pwd)(\s*=\s*)("[^"]*"|'[^']*'|[^\s"';&|]+)"#,
        )
        .expect("password"),
        // postgres://user:senha@host, mysql://, mongodb://, mongodb+srv://, redis://, amqp://, http(s)://.
        url_credentials: Regex::new(
            r"(?i)\b((?:postgres(?:ql)?|mysql|mongodb(?:\+srv)?|redis|amqp|https?)://[^\s:/@]+:)([^\s@/]+)(@)",
        )
        .expect("url_credentials"),
        // esquema://<token>@host (sem ":"): ex. PAT do Azure DevOps no lugar do usuário.
        url_userinfo_token: Regex::new(
            r"(?i)\b((?:postgres(?:ql)?|mysql|mongodb(?:\+srv)?|redis|amqp|https?)://)([^\s:/@]+)(@)",
        )
        .expect("url_userinfo_token"),
    })
}

/// Mascara segredos em `text`. Devolve o texto novo e quantos segredos foram trocados.
pub fn mask_secrets(text: &str) -> (String, usize) {
    let p = patterns();
    let mut count = 0usize;
    let mut out = text.to_string();

    // Credenciais em URL e em "password=" primeiro: são mais específicas que os tokens soltos.
    out = p
        .url_credentials
        .replace_all(&out, |c: &Captures| {
            count += 1;
            format!("{}{MASK}{}", &c[1], &c[3])
        })
        .into_owned();
    // `esquema://token@host`: só mascara se o valor parecer credencial (ver `looks_like_credential`).
    out = p
        .url_userinfo_token
        .replace_all(&out, |c: &Captures| {
            if !looks_like_credential(&c[2]) {
                return c[0].to_string();
            }
            count += 1;
            format!("{}{MASK}{}", &c[1], &c[3])
        })
        .into_owned();
    out = p
        .password
        .replace_all(&out, |c: &Captures| {
            if &c[3] == MASK {
                return c[0].to_string();
            }
            count += 1;
            format!("{}{}{MASK}", &c[1], &c[2])
        })
        .into_owned();
    out = p
        .bearer
        .replace_all(&out, |c: &Captures| {
            let token = &c[2];
            // "Bearer authentication" é prosa, não token: exige dígito ou separador no valor.
            if token.chars().all(|ch| ch.is_ascii_alphabetic()) {
                return c[0].to_string();
            }
            count += 1;
            format!("{}{MASK}", &c[1])
        })
        .into_owned();
    for re in [&p.github_token, &p.sk_key, &p.google_key] {
        out = re
            .replace_all(&out, |_: &Captures| {
                count += 1;
                MASK.to_string()
            })
            .into_owned();
    }
    let (out, n) = mask_ado_pats(&out);
    (out, count + n)
}

/// Trechos (em bytes) de `text` que [`mask_secrets`] trocaria por [`MASK`], em ordem e sem
/// sobreposição. Serve para esconder segredos na tela sem mudar o texto.
pub fn secret_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let p = patterns();
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for c in p.url_credentials.captures_iter(text) {
        ranges.extend(c.get(2).map(|m| m.range()));
    }
    for c in p.url_userinfo_token.captures_iter(text) {
        if let Some(m) = c.get(2).filter(|m| looks_like_credential(m.as_str())) {
            ranges.push(m.range());
        }
    }
    for c in p.password.captures_iter(text) {
        ranges.extend(c.get(3).map(|m| m.range()));
    }
    for c in p.bearer.captures_iter(text) {
        if let Some(m) = c
            .get(2)
            .filter(|m| !m.as_str().chars().all(|ch| ch.is_ascii_alphabetic()))
        {
            ranges.push(m.range());
        }
    }
    for re in [&p.github_token, &p.sk_key, &p.google_key] {
        ranges.extend(re.find_iter(text).map(|m| m.range()));
    }
    for m in p.alnum_run.find_iter(text) {
        let s = m.as_str();
        if matches!(s.len(), 52 | 84)
            && s.bytes().any(|b| b.is_ascii_uppercase())
            && s.bytes().any(|b| b.is_ascii_lowercase())
            && s.bytes().any(|b| b.is_ascii_digit())
            && is_token_boundary(text[..m.start()].chars().next_back())
            && is_token_boundary(text[m.end()..].chars().next())
        {
            ranges.push(m.range());
        }
    }
    ranges.retain(|r| !r.is_empty());
    ranges.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

/// Regra para o valor antes do `@` em `esquema://valor@host`: é credencial se tiver 20+ caracteres
/// alfanuméricos, ou misturar maiúscula, minúscula e dígito. Assim `docs@host` e `user@host` ficam
/// intactos, e `MASK` já aplicado não é contado de novo.
fn looks_like_credential(v: &str) -> bool {
    if v == MASK {
        return false;
    }
    let alnum = v.bytes().filter(u8::is_ascii_alphanumeric).count();
    alnum >= 20
        || (v.bytes().any(|b| b.is_ascii_uppercase())
            && v.bytes().any(|b| b.is_ascii_lowercase())
            && v.bytes().any(|b| b.is_ascii_digit()))
}

/// Fronteira de token: início/fim do texto, espaço, aspas, `=`, `:`, `,`, `;`, `(`, `)`, `@` ou `/`
/// (os dois últimos cobrem PAT em URL: `https://user:PAT@host` e `https://host/org/PAT`).
fn is_token_boundary(c: Option<char>) -> bool {
    match c {
        None => true,
        Some(c) => {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\'' | '=' | ':' | ',' | ';' | '(' | ')' | '@' | '/'
                )
        }
    }
}

/// PAT do Azure DevOps: token autônomo [A-Za-z0-9] de 52 ou 84 caracteres, com ao menos uma
/// maiúscula, uma minúscula e um dígito (parece aleatório). Hash hex, base32 minúsculo e prosa
/// não casam.
fn mask_ado_pats(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut count = 0;
    for m in patterns().alnum_run.find_iter(text) {
        let s = m.as_str();
        if !matches!(s.len(), 52 | 84)
            || !s.bytes().any(|b| b.is_ascii_uppercase())
            || !s.bytes().any(|b| b.is_ascii_lowercase())
            || !s.bytes().any(|b| b.is_ascii_digit())
            || !is_token_boundary(text[..m.start()].chars().next_back())
            || !is_token_boundary(text[m.end()..].chars().next())
        {
            continue;
        }
        out.push_str(&text[last..m.start()]);
        out.push_str(MASK);
        last = m.end();
        count += 1;
    }
    out.push_str(&text[last..]);
    (out, count)
}

/// Linha preparada para commit que parece conter um segredo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedSecret {
    /// Caminho do arquivo como o git mostra (relativo à raiz do repositório).
    pub path: String,
    /// Número da linha (a partir de 1) na versão preparada do arquivo.
    pub line: usize,
    /// Trecho da linha com os segredos já mascarados, para mostrar sem vazar.
    pub preview: String,
}

/// Máximo de achados guardados; o resto só entra na contagem de quem chama.
pub const MAX_STAGED_SECRETS: usize = 50;
/// Tamanho máximo do trecho mostrado de cada linha.
const PREVIEW_CHARS: usize = 80;

/// File names that hold credentials, wherever they are in the repository. Templates such as
/// `.env.example` are fine.
pub fn is_sensitive_path(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let name = name.to_ascii_lowercase();
    if name == ".env" || name == ".envrc" || name.starts_with(".env.") {
        const TEMPLATES: &[&str] = &["example", "sample", "template", "dist", "defaults"];
        return !name.split('.').any(|part| TEMPLATES.contains(&part));
    }
    const NAMES: &[&str] = &[
        ".netrc",
        ".pgpass",
        ".git-credentials",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "credentials.json",
        "settings.local.json",
    ];
    const EXTENSIONS: &[&str] = &[".p12", ".pfx", ".keystore", ".jks", ".kdbx", ".ppk"];
    NAMES.contains(&name.as_str()) || EXTENSIONS.iter().any(|e| name.ends_with(e))
}

/// Like [`scan_added_lines`], for commits made without a person looking at them: it also finds
/// private keys and, because nobody can wave a false alarm through, ignores a `password = expr`
/// of source code whose value is an expression and not a literal.
pub fn scan_unattended_commit(diff: &str) -> Vec<StagedSecret> {
    scan_diff(diff, |path, line| {
        if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY") {
            return Some("private key".to_string());
        }
        let (masked, found) = mask_secrets(line);
        (found > code_passwords(path, line)).then_some(masked)
    })
}

/// How many `password = value` matches of `line` are plain code: the file is source code and
/// the value is an expression outside any string, an empty literal or a placeholder.
fn code_passwords(path: &str, line: &str) -> usize {
    const SOURCE: &[&str] = &[
        "rs", "js", "jsx", "mjs", "cjs", "ts", "tsx", "py", "go", "java", "kt", "kts", "swift",
        "c", "h", "cc", "cpp", "hpp", "cs", "rb", "php", "scala", "dart", "vue", "svelte",
    ];
    let is_source = path
        .rsplit_once('.')
        .is_some_and(|(_, ext)| SOURCE.contains(&ext.to_ascii_lowercase().as_str()));
    if !is_source {
        return 0;
    }
    patterns()
        .password
        .captures_iter(line)
        .filter(|c| {
            let value = &c[3];
            if value.starts_with(['"', '\'']) {
                return value.len() <= 2;
            }
            let before = &line[..c.get(0).map_or(0, |m| m.start())];
            let in_string = ['"', '\'', '`']
                .iter()
                .any(|q| before.matches(*q).count() % 2 == 1);
            !in_string || value.starts_with(['{', '$', '%', '<'])
        })
        .count()
}

/// Varre um diff unificado (`git diff --cached`) e olha só as linhas adicionadas (`+`).
/// Linhas removidas e de contexto não contam: tirar um segredo do código não deve bloquear.
pub fn scan_added_lines(diff: &str) -> Vec<StagedSecret> {
    scan_diff(diff, |_, line| {
        let (masked, n) = mask_secrets(line);
        (n > 0).then_some(masked)
    })
}

/// Runs `check` (path, line) on every added line; it returns the masked line of a finding.
fn scan_diff(diff: &str, check: impl Fn(&str, &str) -> Option<String>) -> Vec<StagedSecret> {
    let mut found = Vec::new();
    let mut path: Option<String> = None;
    let mut new_line = 0usize;
    let mut in_hunk = false;
    for raw in diff.lines() {
        if raw.starts_with("diff --git ") {
            path = None;
            in_hunk = false;
            continue;
        }
        if !in_hunk {
            if let Some(rest) = raw.strip_prefix("+++ ") {
                path = parse_diff_path(rest);
                continue;
            }
        }
        if let Some(header) = raw.strip_prefix("@@ ") {
            in_hunk = true;
            new_line = parse_new_start(header).unwrap_or(1);
            continue;
        }
        if !in_hunk {
            continue;
        }
        match raw.as_bytes().first() {
            Some(b'+') => {
                let content = &raw[1..];
                if let Some(file) = &path {
                    let hit = (found.len() < MAX_STAGED_SECRETS)
                        .then(|| check(file, content))
                        .flatten();
                    if let Some(masked) = hit {
                        found.push(StagedSecret {
                            path: file.clone(),
                            line: new_line,
                            preview: preview_line(&masked),
                        });
                    }
                }
                new_line += 1;
            }
            Some(b' ') => new_line += 1,
            // `-` (removida) e `\ No newline at end of file` não avançam a versão nova.
            _ => {}
        }
    }
    found
}

/// `b/caminho` do cabeçalho `+++`; `/dev/null` (arquivo apagado) não tem linhas novas.
fn parse_diff_path(rest: &str) -> Option<String> {
    let rest = rest.trim_end_matches('\t').trim_end();
    if rest == "/dev/null" {
        return None;
    }
    let unquoted = rest
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .unwrap_or(rest);
    Some(unquoted.strip_prefix("b/").unwrap_or(unquoted).to_string())
}

/// Início da versão nova em `-a,b +c,d @@`.
fn parse_new_start(header: &str) -> Option<usize> {
    let plus = header.split_whitespace().find(|p| p.starts_with('+'))?;
    plus[1..].split(',').next()?.parse().ok()
}

fn preview_line(masked: &str) -> String {
    let trimmed = masked.trim();
    if trimmed.chars().count() <= PREVIEW_CHARS {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(PREVIEW_CHARS - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(s: &str) -> String {
        mask_secrets(s).0
    }

    fn pat(len: usize) -> String {
        let base = "Ab3dEf9hIj0LmN1pQr8TuV5xYz2CgKoSwB7DeFhJkMnPqRtUvXyZ";
        base.chars().cycle().take(len).collect()
    }

    #[test]
    fn sensitive_names_and_templates() {
        for path in [
            ".env",
            "apps/web/.env.local",
            ".ENV.production",
            "keys/id_ed25519",
            "a\\b\\.netrc",
            "cert.p12",
            ".claude/settings.local.json",
        ] {
            assert!(is_sensitive_path(path), "{path}");
        }
        for path in [
            ".env.example",
            ".env.local.sample",
            "environment.rs",
            "src/env.ts",
            "id_rsa.pub",
        ] {
            assert!(!is_sensitive_path(path), "{path}");
        }
    }

    #[test]
    fn unattended_scan_blocks_literals_and_lets_code_through() {
        let hits = |path: &str, line: &str| {
            let diff =
                format!("diff --git a/{path} b/{path}\n+++ b/{path}\n@@ -0,0 +1 @@\n+{line}\n");
            scan_unattended_commit(&diff).len()
        };
        assert_eq!(hits("a.rs", "let password = form.password.trim();"), 0);
        assert_eq!(hits("a.py", "login(user=user, password=password)"), 0);
        assert_eq!(hits("a.ts", "const password = \"\";"), 0);
        assert_eq!(hits("a.js", "const url = `x?password=${pw}`;"), 0);
        assert_eq!(hits("a.ts", "const password = \"hunter2!\";"), 1);
        assert_eq!(hits("a.cs", "var c = \"Server=x;Password=hunter2;\";"), 1);
        assert_eq!(hits("app.properties", "password=hunter2"), 1);
        assert_eq!(hits("k.txt", "-----BEGIN OPENSSH PRIVATE KEY-----"), 1);
        let key = format!("let k = \"sk-{}\"; let password = x;", "a1".repeat(12));
        assert_eq!(hits("a.rs", &key), 1);
    }

    #[test]
    fn url_userinfo_token_without_colon_is_masked() {
        let t = pat(52);
        // (a) PAT no lugar do usuário, host preservado.
        let (a, n) = mask_secrets(&format!(
            "git clone https://{t}@dev.azure.com/org/proj/_git/repo"
        ));
        assert_eq!(
            a,
            format!("git clone https://{MASK}@dev.azure.com/org/proj/_git/repo")
        );
        assert_eq!(n, 1);
        // (e) outros esquemas.
        let e = masked(&format!(
            "postgres://{}@db.example.com/x",
            "Ab3dEf9hIj0LmN1pQr8T"
        ));
        assert_eq!(e, format!("postgres://{MASK}@db.example.com/x"));
        let lower = masked("redis://abcdefghijklmnopqrstuvwxyz@cache/0");
        assert_eq!(lower, format!("redis://{MASK}@cache/0"));
    }

    #[test]
    fn url_userinfo_plain_user_and_ports_untouched() {
        // (b) usuário:senha mascara só a senha.
        let (b, n) = mask_secrets("https://user:pass@host/x");
        assert_eq!(b, format!("https://user:{MASK}@host/x"));
        assert_eq!(n, 1);
        // (c) sem cara de token.
        for s in [
            "https://docs@example.com",
            "https://user@host/x",
            "write to me@example.com",
        ] {
            assert_eq!(masked(s), s);
        }
        // (d) host:porta.
        for s in [
            "host:5432",
            "localhost:8080",
            "https://example.com:8080/path",
        ] {
            assert_eq!(masked(s), s);
        }
    }

    #[test]
    fn url_secret_count_with_two_urls() {
        let t = pat(52);
        let text = format!(
            "git clone https://{t}@dev.azure.com/a\ncurl https://u:senha@h/x https://docs@h"
        );
        let (o, n) = mask_secrets(&text);
        assert_eq!(n, 2);
        assert!(!o.contains(&t) && !o.contains("senha"));
        assert!(o.contains("https://docs@h"));
    }

    #[test]
    fn ado_pat_masks_52_and_84_char_mixed_tokens() {
        for len in [52, 84] {
            let t = pat(len);
            assert_eq!(t.len(), len);
            assert_eq!(masked(&format!("pat={t}")), format!("pat={MASK}"));
            assert_eq!(masked(&t), MASK);
            assert_eq!(
                masked(&format!("(\"{t}\", {t})")),
                format!("(\"{MASK}\", {MASK})")
            );
            assert_eq!(mask_secrets(&format!("a:{t};b")).1, 1);
        }
    }

    #[test]
    fn ado_pat_requires_exact_length_and_boundaries() {
        let t = pat(52);
        assert_eq!(masked(&pat(51)), pat(51));
        assert_eq!(masked(&pat(53)), pat(53));
        assert_eq!(masked(&pat(83)), pat(83));
        assert_eq!(masked(&pat(85)), pat(85));
        assert_eq!(masked(&format!("x{t}")), format!("x{t}"));
        assert_eq!(masked(&format!("{t}x")), format!("{t}x"));
        assert_eq!(masked(&format!("a_{t}")), format!("a_{t}"));
    }

    #[test]
    fn ado_pat_ignores_non_random_strings() {
        let hex40 = "a94a8fe5ccb19ba61c4c0873d391e987982fbbd3";
        let base32 = "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz";
        let upper = "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let nodigit = "AbCdEfGhIjKlMnOpQrStUvWxYzAbCdEfGhIjKlMnOpQrStUvWxYz";
        assert_eq!(base32.len(), 52);
        for s in [
            hex40,
            base32,
            upper,
            nodigit,
            "hello world and other plain words",
        ] {
            assert_eq!(masked(s), s);
        }
    }

    #[test]
    fn ado_pat_masked_in_urls() {
        let t52 = pat(52);
        let t84 = pat(84);
        let a = masked(&format!("git clone https://user:{t52}@dev.azure.com/x"));
        assert!(!a.contains(&t52));
        assert!(a.contains("dev.azure.com/x"));
        let b = masked(&format!("https://dev.azure.com/org/{t84}"));
        assert!(!b.contains(&t84));
        assert_eq!(b, format!("https://dev.azure.com/org/{MASK}"));
        let c = masked(&format!("https://host/a/{t52}/b"));
        assert_eq!(c, format!("https://host/a/{MASK}/b"));
        // Segmento só minúsculo/dígitos não parece aleatório.
        let low: String = "abc123def456ghi789jkl012mno345pqr678stu901vwx234yz56".into();
        assert_eq!(low.len(), 52);
        let u = format!("https://host/a/{low}");
        assert_eq!(masked(&u), u);
    }

    #[test]
    fn https_url_password_is_masked() {
        assert_eq!(
            masked("https://user:s3cret@example.com/repo"),
            format!("https://user:{MASK}@example.com/repo")
        );
        let plain = "https://example.com:8080/path";
        assert_eq!(masked(plain), plain);
    }

    #[test]
    fn ado_pat_not_masked_twice() {
        let once = masked(&format!("pat={}", pat(84)));
        assert_eq!(masked(&once), once);
        assert_eq!(mask_secrets(&once).1, 0);
    }

    #[test]
    fn github_tokens_all_prefixes() {
        for prefix in ["ghp", "gho", "ghu", "ghs", "ghr"] {
            let t = format!("{prefix}_abcdefghijklmnopqrstuvwxyz0123456789");
            assert_eq!(masked(&format!("token={t}")), format!("token={MASK}"));
        }
        // Curto demais ou prefixo desconhecido: fica como está.
        assert_eq!(masked("ghp_curto"), "ghp_curto");
        assert_eq!(
            masked("ghx_abcdefghijklmnopqrstuvwxyz0123456789"),
            "ghx_abcdefghijklmnopqrstuvwxyz0123456789"
        );
    }

    #[test]
    fn sk_keys_match_but_not_inside_words() {
        assert_eq!(
            masked("key sk-abcdefghijklmnopqrstuvwx"),
            format!("key {MASK}")
        );
        assert_eq!(masked("sk-ant-api03-abcdefghijklmnop_qrstuv"), MASK);
        assert_eq!(masked("sk-proj-abcdefghijklmnopqrstuvwxyz"), MASK);
        // Meio de palavra e valores curtos.
        assert_eq!(
            masked("disk-abcdefghijklmnopqrstuvwxyz"),
            "disk-abcdefghijklmnopqrstuvwxyz"
        );
        assert_eq!(
            masked("task-abcdefghijklmnopqrstuvwxyz"),
            "task-abcdefghijklmnopqrstuvwxyz"
        );
        assert_eq!(masked("sk-short"), "sk-short");
    }

    #[test]
    fn google_keys() {
        let key = "AIzaSyA-1234567890abcdefghijklmnopqrstu";
        assert_eq!(key.len(), 39);
        assert_eq!(masked(&format!("key={key}")), format!("key={MASK}"));
        assert_eq!(masked("AIzaShort"), "AIzaShort");
        assert_eq!(
            masked("xAIzaSyA-1234567890abcdefghijklmnopqrstu"),
            "xAIzaSyA-1234567890abcdefghijklmnopqrstu"
        );
    }

    #[test]
    fn bearer_tokens() {
        assert_eq!(
            masked("Authorization: Bearer eyJhbGciOi.abc123.def456"),
            format!("Authorization: Bearer {MASK}")
        );
        assert_eq!(
            masked("curl -H 'bearer abcd1234efgh5678'"),
            format!("curl -H 'bearer {MASK}'")
        );
        // Prosa e valores curtos.
        assert_eq!(
            masked("Bearer authentication is used"),
            "Bearer authentication is used"
        );
        assert_eq!(masked("Bearer abc"), "Bearer abc");
    }

    #[test]
    fn password_assignments() {
        assert_eq!(masked("password=hunter2"), format!("password={MASK}"));
        assert_eq!(
            masked("mysql --password=hunter2 -u root"),
            format!("mysql --password={MASK} -u root")
        );
        assert_eq!(masked("PASSWORD = \"a b c\""), format!("PASSWORD = {MASK}"));
        assert_eq!(masked("pwd='x y'"), format!("pwd={MASK}"));
        // Sem "=": prosa, prompt ou nome de campo.
        assert_eq!(masked("password"), "password");
        assert_eq!(masked("Enter password: "), "Enter password: ");
        assert_eq!(masked("passwordless login"), "passwordless login");
    }

    #[test]
    fn connection_strings() {
        assert_eq!(
            masked("Server=db;Database=app;User Id=sa;Password=S3cret!;Encrypt=true"),
            format!("Server=db;Database=app;User Id=sa;Password={MASK};Encrypt=true")
        );
        assert_eq!(
            masked("postgres://admin:s3cr3t@db.local:5432/app"),
            format!("postgres://admin:{MASK}@db.local:5432/app")
        );
        for scheme in [
            "postgresql",
            "mysql",
            "mongodb",
            "mongodb+srv",
            "redis",
            "amqp",
        ] {
            assert_eq!(
                masked(&format!("{scheme}://u:pw@h/db")),
                format!("{scheme}://u:{MASK}@h/db")
            );
        }
        // Sem credenciais: não muda.
        assert_eq!(
            masked("postgres://db.local:5432/app"),
            "postgres://db.local:5432/app"
        );
        assert_eq!(masked("mongodb://user@host/db"), "mongodb://user@host/db");
    }

    #[test]
    fn mask_counts_replacements() {
        let (text, n) = mask_secrets("a ghp_abcdefghijklmnopqrstuvwxyz0123456789 b password=x");
        assert_eq!(n, 2);
        assert!(!text.contains("ghp_") && !text.contains("=x"));
    }

    fn token() -> String {
        format!("ghp_{}", "a1B2c3D4e5".repeat(4))
    }

    #[test]
    fn scan_reports_added_lines_with_new_line_numbers() {
        let t = token();
        let diff = format!(
            "diff --git a/src/app.rs b/src/app.rs\n\
             index 1111111..2222222 100644\n\
             --- a/src/app.rs\n\
             +++ b/src/app.rs\n\
             @@ -10,3 +10,4 @@ fn main() {{\n\
             \x20let a = 1;\n\
             -let old = \"{t}\";\n\
             +let token = \"{t}\";\n\
             +let ok = 2;\n\
             \x20}}\n"
        );
        let found = scan_added_lines(&diff);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "src/app.rs");
        assert_eq!(found[0].line, 11);
        assert_eq!(found[0].preview, format!("let token = \"{MASK}\";"));
        assert!(!found[0].preview.contains(&t));
    }

    #[test]
    fn scan_ignores_removed_context_and_deleted_files() {
        let t = token();
        let diff = format!(
            "diff --git a/old.env b/old.env\n\
             deleted file mode 100644\n\
             --- a/old.env\n\
             +++ /dev/null\n\
             @@ -1 +0,0 @@\n\
             -password=hunter22\n\
             diff --git a/b.txt b/b.txt\n\
             --- a/b.txt\n\
             +++ b/b.txt\n\
             @@ -1,2 +1,2 @@\n\
             \x20token {t}\n\
             -x\n\
             +y\n"
        );
        assert!(scan_added_lines(&diff).is_empty());
        assert!(scan_added_lines("").is_empty());
    }

    #[test]
    fn scan_handles_new_files_multiple_hunks_and_quoted_paths() {
        let diff = "diff --git a/.env b/.env\n\
             new file mode 100644\n\
             --- /dev/null\n\
             +++ b/.env\n\
             @@ -0,0 +1,2 @@\n\
             +DEBUG=1\n\
             +PASSWORD=supersecreta\n\
             diff --git \"a/m\u{e9}u arquivo.cfg\" \"b/m\u{e9}u arquivo.cfg\"\n\
             --- \"a/m\u{e9}u arquivo.cfg\"\n\
             +++ \"b/m\u{e9}u arquivo.cfg\"\n\
             @@ -1,1 +1,1 @@\n\
             -a\n\
             +a\n\
             @@ -40,0 +41,1 @@\n\
             +url = postgres://app:senha123@db/x\n\
             \\ No newline at end of file\n";
        let found = scan_added_lines(diff);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].path.as_str(), found[0].line), (".env", 2));
        assert_eq!(found[0].preview, format!("PASSWORD={MASK}"));
        assert_eq!(
            (found[1].path.as_str(), found[1].line),
            ("m\u{e9}u arquivo.cfg", 41)
        );
    }

    #[test]
    fn scan_does_not_treat_plus_plus_plus_lines_inside_hunks_as_headers() {
        let t = token();
        let diff = format!(
            "diff --git a/x.md b/x.md\n--- a/x.md\n+++ b/x.md\n@@ -1,0 +1,2 @@\n\
             +++ b/fake\n+{t}\n"
        );
        let found = scan_added_lines(&diff);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].path.as_str(), found[0].line), ("x.md", 2));
    }

    #[test]
    fn scan_caps_results_and_truncates_long_previews() {
        let long = format!("{}password=abc{}", "x ".repeat(60), " y".repeat(60));
        let mut diff = String::from("--- a/f\n+++ b/f\n@@ -0,0 +1,100 @@\n");
        for _ in 0..100 {
            diff.push('+');
            diff.push_str(&long);
            diff.push('\n');
        }
        let found = scan_added_lines(&diff);
        assert_eq!(found.len(), MAX_STAGED_SECRETS);
        assert_eq!(found[49].line, 50);
        assert!(found[0].preview.chars().count() <= 80);
        assert!(found[0].preview.ends_with('…'));
    }

    #[test]
    fn secret_ranges_cover_what_mask_secrets_hides() {
        let samples = [
            "export GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789AB",
            "curl -H 'Authorization: Bearer abc.def-123456789xyz' https://x",
            "psql postgres://ana:s3cr3t@db:5432/app",
            "git clone https://AbcdefGhijk1234567890xyz@dev.azure.com/org",
            "Server=x;Password=hunter2;User=sa",
            "OPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz",
            "nada aqui, só texto e um hash 3f786850e387550fdab836ed7e6dc881de23001b",
        ];
        for text in samples {
            let ranges = secret_ranges(text);
            let mut rebuilt = String::new();
            let mut last = 0;
            for r in &ranges {
                rebuilt.push_str(&text[last..r.start]);
                rebuilt.push_str(MASK);
                last = r.end;
            }
            rebuilt.push_str(&text[last..]);
            assert_eq!(rebuilt, mask_secrets(text).0, "{text}");
        }
        assert!(secret_ranges("Bearer authentication").is_empty());
    }
}
