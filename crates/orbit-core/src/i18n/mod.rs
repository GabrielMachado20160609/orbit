//! Tradução das mensagens que o núcleo mostra na interface (erros do Git, do Azure
//! DevOps, de temas, agentes, notas e snippets).
//!
//! Mesmo esquema do app: o texto em português escrito no código é a chave, e o
//! catálogo `en_core` tem a versão em inglês. O app chama [`set_language`] junto com a
//! troca de idioma da interface, então a mensagem já sai no idioma em uso.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

use crate::ui_language::Language;

mod en_core;

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Troca o idioma das mensagens do núcleo.
pub fn set_language(language: Language) {
    let code = match language {
        Language::Portuguese => 0,
        Language::English => 1,
    };
    CURRENT.store(code, Ordering::Relaxed);
}

/// Idioma em uso pelas mensagens do núcleo.
pub fn language() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::English,
        _ => Language::Portuguese,
    }
}

fn english_table() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| en_core::ENTRIES.iter().copied().collect())
}

/// Texto em `language`, ou o próprio texto em português quando não há tradução.
pub fn translate(language: Language, pt: &str) -> &str {
    match language {
        Language::Portuguese => pt,
        Language::English => english_table().get(pt).copied().unwrap_or(pt),
    }
}

/// Texto no idioma em uso.
pub fn tr(pt: &str) -> &str {
    translate(language(), pt)
}

/// Texto com campos `{nome}` no idioma em uso, já preenchido.
pub fn trf(pt: &str, args: &[(&str, &dyn Display)]) -> String {
    fill(tr(pt), args)
}

/// Troca cada `{nome}` pelo valor correspondente; campos sem valor ficam como estão.
pub fn fill(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let name = &after[..close];
                match args.iter().find(|(key, _)| *key == name) {
                    Some((_, value)) => out.push_str(&value.to_string()),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    fn placeholders(text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else { break };
            out.insert(after[..close].to_string());
            rest = &after[close + 1..];
        }
        out
    }

    #[test]
    fn catalog_has_no_duplicates_and_keeps_every_placeholder() {
        let mut seen = BTreeSet::new();
        for (pt, en) in en_core::ENTRIES {
            assert!(seen.insert(*pt), "texto repetido no catálogo: {pt:?}");
            assert!(!en.trim().is_empty(), "tradução vazia para {pt:?}");
            assert_ne!(pt, en, "tradução igual ao original: {pt:?}");
            assert_eq!(placeholders(pt), placeholders(en), "campos em {pt:?}");
        }
    }

    #[test]
    fn translate_falls_back_to_portuguese_and_fills_fields() {
        // Não troca o idioma global aqui: outros testes rodam em paralelo.
        let pt = "Esta pasta não está em um repositório git";
        assert_eq!(translate(Language::Portuguese, pt), pt);
        assert_eq!(
            translate(Language::English, pt),
            "This folder is not in a git repository"
        );
        assert_eq!(translate(Language::English, "sem tradução"), "sem tradução");
        assert_eq!(
            fill("Nome de branch inválido: {name}", &[("name", &"x")]),
            "Nome de branch inválido: x"
        );
        assert_eq!(fill("sem {campo}", &[]), "sem {campo}");
    }

    /// Decodifica o literal de string Rust que começa em `src` (logo após `"`).
    fn decode_literal(src: &str) -> Option<String> {
        let mut out = String::new();
        let mut chars = src.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    '\n' => {
                        while chars.peek().is_some_and(|c| c.is_whitespace()) {
                            chars.next();
                        }
                    }
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                },
                _ => out.push(ch),
            }
        }
        None
    }

    /// Textos passados como literal para `tr(...)` ou `trf(...)` em um arquivo.
    fn translated_literals(source: &str) -> Vec<String> {
        let mut found = Vec::new();
        for marker in ["tr(", "trf("] {
            let mut offset = 0;
            while let Some(pos) = source[offset..].find(marker) {
                let at = offset + pos;
                offset = at + marker.len();
                let before = source[..at].chars().next_back();
                let qualified = source[..at].ends_with("i18n::");
                if !qualified && before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':')
                {
                    continue;
                }
                let rest = source[offset..].trim_start();
                if let Some(body) = rest.strip_prefix('"') {
                    if let Some(text) = decode_literal(body) {
                        found.push(text);
                    }
                }
            }
        }
        found
    }

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn every_core_text_marked_for_translation_has_an_english_entry() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let mut missing = BTreeSet::new();
        let mut found = 0;
        for file in files {
            if file.starts_with(src.join("i18n")) {
                continue;
            }
            let source = std::fs::read_to_string(&file).unwrap();
            for text in translated_literals(&source) {
                found += 1;
                if translate(Language::English, &text) == text {
                    missing.insert(format!(
                        "{}: {text:?}",
                        file.file_name().unwrap().to_string_lossy()
                    ));
                }
            }
        }
        assert!(found > 0, "nenhum texto marcado encontrado");
        assert!(
            missing.is_empty(),
            "textos sem tradução em inglês:\n{}",
            missing.into_iter().collect::<Vec<_>>().join("\n")
        );
    }
}
