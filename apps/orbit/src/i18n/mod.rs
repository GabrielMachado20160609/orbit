//! Tradução da interface.
//!
//! O texto em português escrito no código é a chave: `tr("Configurações")` devolve o
//! próprio texto em português e a tradução do catálogo nos outros idiomas. Um texto sem
//! tradução aparece em português, então nada some da tela. `trf` faz o mesmo para textos
//! com campos `{nome}`.
//!
//! O idioma é global (`set_language`) porque as telas leem textos em muitos lugares; a
//! troca vale no próximo desenho da janela, sem reiniciar.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

pub use orbit_core::Language;
use orbit_core::UiLanguage;

mod en_agent_conversations;
mod en_agent_map;
mod en_agent_race;
mod en_agents;
mod en_approvals;
mod en_away;
mod en_chrome;
mod en_diff_comments;
mod en_editor;
mod en_env;
mod en_git;
mod en_git_view;
mod en_library;
mod en_messages;
mod en_misc;
mod en_notices;
mod en_output_cards;
mod en_panels;
mod en_queue;
mod en_request_undo;
mod en_settings;
mod en_usage;
mod en_whats_new;
mod en_worktree;
mod en_worktrees;

/// Catálogos em inglês, um por área da interface: (português, inglês).
const ENGLISH_CATALOGS: &[&[(&str, &str)]] = &[
    en_settings::ENTRIES,
    en_chrome::ENTRIES,
    en_output_cards::ENTRIES,
    en_panels::ENTRIES,
    en_request_undo::ENTRIES,
    en_agent_conversations::ENTRIES,
    en_agent_map::ENTRIES,
    en_agent_race::ENTRIES,
    en_agents::ENTRIES,
    en_approvals::ENTRIES,
    en_away::ENTRIES,
    en_editor::ENTRIES,
    en_notices::ENTRIES,
    en_git::ENTRIES,
    en_git_view::ENTRIES,
    en_messages::ENTRIES,
    en_misc::ENTRIES,
    en_env::ENTRIES,
    en_usage::ENTRIES,
    en_diff_comments::ENTRIES,
    en_whats_new::ENTRIES,
    en_library::ENTRIES,
    en_worktree::ENTRIES,
    en_worktrees::ENTRIES,
    en_queue::ENTRIES,
];

static CURRENT: AtomicU8 = AtomicU8::new(0);

fn language_code(language: Language) -> u8 {
    match language {
        Language::Portuguese => 0,
        Language::English => 1,
    }
}

/// Troca o idioma da interface.
pub fn set_language(language: Language) {
    CURRENT.store(language_code(language), Ordering::Relaxed);
    // Erros e mensagens que já saem prontos do núcleo (Git, Azure DevOps, temas...).
    orbit_core::i18n::set_language(language);
}

/// Aplica a preferência salva em `config.toml`; `Automático` segue o idioma do sistema,
/// lido uma vez por execução.
pub fn apply_preference(preference: UiLanguage) {
    static SYSTEM_LOCALE: OnceLock<Option<String>> = OnceLock::new();
    let system = SYSTEM_LOCALE.get_or_init(orbit_core::system_locale);
    set_language(preference.resolve(system.as_deref()));
}

/// Idioma em uso.
pub fn language() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::English,
        _ => Language::Portuguese,
    }
}

fn english_table() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| {
        ENGLISH_CATALOGS
            .iter()
            .flat_map(|catalog| catalog.iter().copied())
            .collect()
    })
}

/// Texto em `language`, ou o próprio texto em português quando não há tradução.
pub fn translate(language: Language, pt: &str) -> &str {
    match language {
        Language::Portuguese => pt,
        Language::English => english_table().get(pt).copied().unwrap_or(pt),
    }
}

/// Text in the language in use for a message whose source is English, as in the crates without
/// a catalog of their own (`orbit_host::flow_text`). Without a translation it stays in English.
pub fn from_english(en: &'static str) -> &'static str {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    match language() {
        Language::English => en,
        Language::Portuguese => TABLE
            .get_or_init(|| english_table().iter().map(|(pt, en)| (*en, *pt)).collect())
            .get(en)
            .copied()
            .unwrap_or(en),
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

/// Se o texto em português tem tradução em inglês.
#[cfg(test)]
pub fn has_english(pt: &str) -> bool {
    english_table().contains_key(pt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_sources_use_the_same_catalog() {
        // Tests run in Portuguese, the default until a preference is applied.
        let en = "retrying on the executor";
        assert_eq!(translate(Language::English, from_english(en)), en);
        assert_ne!(from_english(en), en);
        assert_eq!(
            from_english("text without a translation"),
            "text without a translation"
        );
    }
    use std::collections::BTreeSet;
    use std::path::Path;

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
    fn english_catalog_has_no_duplicates_and_keeps_every_placeholder() {
        let mut seen = BTreeSet::new();
        for (pt, en) in ENGLISH_CATALOGS.iter().flat_map(|c| c.iter()) {
            assert!(seen.insert(*pt), "texto repetido no catálogo: {pt:?}");
            assert!(!en.trim().is_empty(), "tradução vazia para {pt:?}");
            assert_ne!(pt, en, "tradução igual ao original: {pt:?}");
            assert_eq!(
                placeholders(pt),
                placeholders(en),
                "campos diferentes em {pt:?} -> {en:?}"
            );
        }
    }

    #[test]
    fn translate_falls_back_to_portuguese_and_fills_fields() {
        assert_eq!(
            translate(Language::Portuguese, "Configurações"),
            "Configurações"
        );
        assert_eq!(translate(Language::English, "Configurações"), "Settings");
        assert_eq!(
            translate(Language::English, "texto sem tradução"),
            "texto sem tradução"
        );
        assert_eq!(
            fill(
                "Ativo: {name} ({count})",
                &[("name", &"Orbit"), ("count", &3)]
            ),
            "Ativo: Orbit (3)"
        );
        assert_eq!(fill("sem {campo}", &[]), "sem {campo}");
        assert_eq!(fill("chave aberta {", &[]), "chave aberta {");
    }

    #[test]
    fn language_codes_round_trip() {
        // Não troca o idioma global aqui: outros testes rodam em paralelo.
        for language in Language::ALL {
            let code = language_code(language);
            let back = match code {
                1 => Language::English,
                _ => Language::Portuguese,
            };
            assert_eq!(back, language);
        }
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
                    't' => out.push('\t'),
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
                // `crate::i18n::tr(` conta; `outro::tr(` e `meu_tr(` não.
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

    fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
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
    fn texts_translated_at_display_time_have_english() {
        use orbit_core::credential_prompt::CredentialPromptKind;
        for kind in [
            CredentialPromptKind::Password,
            CredentialPromptKind::Passphrase,
            CredentialPromptKind::Confirmation,
        ] {
            assert!(has_english(kind.label()), "{}", kind.label());
        }
        assert_eq!(tr(CredentialPromptKind::Login.label()), "login");
        assert!(has_english(crate::browser::WEBVIEW2_MISSING_NOTICE));
    }

    #[test]
    fn every_text_marked_for_translation_has_an_english_entry() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let mut missing = BTreeSet::new();
        for file in files {
            if file.starts_with(src.join("i18n")) {
                continue;
            }
            let source = std::fs::read_to_string(&file).unwrap();
            for text in translated_literals(&source) {
                if !has_english(&text) {
                    missing.insert(format!(
                        "{}: {text:?}",
                        file.file_name().unwrap().to_string_lossy()
                    ));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "textos sem tradução em inglês:\n{}",
            missing.into_iter().collect::<Vec<_>>().join("\n")
        );
    }

    #[test]
    fn literal_scanner_reads_escapes_and_continued_lines() {
        let source = "x(tr(\"Linha \\\"um\\\"\")); y = trf(\n    \"Olá {nome}, \\\n     tudo bem\",\n &[]); attr(\"não\"); meu_tr(\"não\"); crate::i18n::tr(\"Sim\"); outro::tr(\"não\");";
        assert_eq!(
            translated_literals(source),
            vec![
                "Linha \"um\"".to_string(),
                "Sim".to_string(),
                "Olá {nome}, tudo bem".to_string()
            ]
        );
    }
}
