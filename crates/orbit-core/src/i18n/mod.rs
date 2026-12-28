//! Translation of the messages the core shows in the interface (errors from Git, Azure DevOps,
//! themes, agents, notes and snippets).
//!
//! Same scheme as the app: the Portuguese text written in the code is the key, and the `en_core`
//! catalog has the English version. The app calls [`set_language`] together with the interface
//! language change, so the message already comes out in the language in use.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

use crate::ui_language::Language;

mod en_core;

/// Language before [`set_language`] runs: English, so that hosts without a language setting
/// (Orbit Server) speak English. Unit tests start in Portuguese instead, so that they read
/// the source keys as written.
const fn initial_language(test_build: bool) -> Language {
    if test_build {
        Language::Portuguese
    } else {
        Language::English
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(language_code(initial_language(cfg!(test))));

const fn language_code(language: Language) -> u8 {
    match language {
        Language::Portuguese => 0,
        Language::English => 1,
    }
}

/// Changes the language of the core messages.
pub fn set_language(language: Language) {
    CURRENT.store(language_code(language), Ordering::Relaxed);
}

/// Language used by the core messages.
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

/// Text in `language`, or the Portuguese text itself when there is no translation.
pub fn translate(language: Language, pt: &str) -> &str {
    match language {
        Language::Portuguese => pt,
        Language::English => english_table().get(pt).copied().unwrap_or(pt),
    }
}

/// Text in the language in use.
pub fn tr(pt: &str) -> &str {
    translate(language(), pt)
}

/// Text with `{name}` fields in the language in use, already filled in.
pub fn trf(pt: &str, args: &[(&str, &dyn Display)]) -> String {
    fill(tr(pt), args)
}

/// Replaces each `{name}` with the matching value; fields without a value stay as they are.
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
            assert!(seen.insert(*pt), "duplicate text in the catalog: {pt:?}");
            assert!(!en.trim().is_empty(), "empty translation for {pt:?}");
            assert_ne!(pt, en, "translation equal to the source: {pt:?}");
            assert_eq!(placeholders(pt), placeholders(en), "fields in {pt:?}");
        }
    }

    #[test]
    fn release_builds_start_in_english() {
        assert_eq!(initial_language(false), Language::English);
    }

    #[test]
    fn translate_falls_back_to_portuguese_and_fills_fields() {
        // Does not change the global language here: other tests run in parallel.
        let pt = "Esta pasta não está em um repositório git";
        assert_eq!(translate(Language::Portuguese, pt), pt);
        assert_eq!(
            translate(Language::English, pt),
            "This folder is not in a git repository"
        );
        assert_eq!(
            translate(Language::English, "no translation"),
            "no translation"
        );
        assert_eq!(
            fill("Nome de branch inválido: {name}", &[("name", &"x")]),
            "Nome de branch inválido: x"
        );
        assert_eq!(fill("no {field}", &[]), "no {field}");
    }

    /// Decodes the Rust string literal that starts at `src` (right after `"`).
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

    /// Literals passed to `tr(...)` or `trf(...)` in a file.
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
        assert!(found > 0, "no marked text found");
        assert!(
            missing.is_empty(),
            "texts without an English translation:\n{}",
            missing.into_iter().collect::<Vec<_>>().join("\n")
        );
    }
}
