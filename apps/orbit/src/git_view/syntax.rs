//! Cores de sintaxe (funcoes, variaveis, strings...) para o codigo mostrado na area de Git:
//! diffs, arquivo numa versao, blame e conflitos. Usa o mesmo destaque do editor do Orbit
//! (`crate::code_highlight`).
//!
//! O destaque custa caro, entao cada texto e destacado uma vez e guardado num cache pelo
//! conteudo; a tela so le as cores prontas.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use iced::advanced::text::highlighter::Highlighter as _;
use iced::Color;

use crate::code_highlight::{self, Highlighter, Palette, Settings};
use orbit_core::git::{DiffLineKind, FileDiff};

/// Trechos coloridos de uma linha (intervalos em bytes).
pub type LineSpans = Vec<(Range<usize>, Color)>;

/// Linhas acima disso ficam sem cor (o destaque de arquivos enormes trava a tela).
const MAX_HIGHLIGHT_LINES: usize = 6_000;
/// Linhas mais longas que isso ficam sem cor.
const MAX_LINE_LEN: usize = 2_000;
/// Textos guardados antes de limpar o cache.
const MAX_ENTRIES: usize = 64;

#[derive(Default)]
pub struct SyntaxCache {
    map: RefCell<HashMap<u64, Rc<Vec<LineSpans>>>>,
}

impl std::fmt::Debug for SyntaxCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SyntaxCache")
    }
}

/// Token do destaque pelo nome do arquivo; `None` para texto sem linguagem conhecida.
pub fn token_for(path: &str) -> Option<&'static str> {
    let (token, _) = crate::editor::detect_syntax(Path::new(path));
    code_highlight::knows(token).then_some(token)
}

fn settings(token: &str, palette: Palette) -> Settings {
    Settings {
        token: token.to_string(),
        palette,
    }
}

fn highlight(h: &mut Highlighter, line: &str) -> LineSpans {
    if line.len() > MAX_LINE_LEN {
        // Mantem o estado do destaque andando, mas sem cor nessa linha.
        let _ = h.highlight_line("").count();
        return Vec::new();
    }
    h.highlight_line(line)
        .filter_map(|(range, hl)| {
            let color = hl.color()?;
            (range.end <= line.len()
                && line.is_char_boundary(range.start)
                && line.is_char_boundary(range.end))
            .then_some((range, color))
        })
        .collect()
}

/// Cores de cada linha de um diff, na ordem de `diff.lines` (cabecalhos ficam vazios). O
/// lado antigo (contexto e removidas) e o novo (contexto e adicionadas) sao destacados em
/// separado, recomecando a cada trecho.
pub fn diff_spans(token: &str, palette: Palette, diff: &FileDiff) -> Vec<LineSpans> {
    let mut out = vec![Vec::new(); diff.lines.len()];
    if diff.lines.len() > MAX_HIGHLIGHT_LINES {
        return out;
    }
    let mut old = Highlighter::new(&settings(token, palette));
    let mut new = Highlighter::new(&settings(token, palette));
    for (i, line) in diff.lines.iter().enumerate() {
        match line.kind {
            DiffLineKind::Hunk => {
                old = Highlighter::new(&settings(token, palette));
                new = Highlighter::new(&settings(token, palette));
            }
            DiffLineKind::Context => {
                let _ = highlight(&mut old, &line.text);
                out[i] = highlight(&mut new, &line.text);
            }
            DiffLineKind::Removed => out[i] = highlight(&mut old, &line.text),
            DiffLineKind::Added => out[i] = highlight(&mut new, &line.text),
            _ => {}
        }
    }
    out
}

/// Cores de cada linha de um texto inteiro.
pub fn text_spans<'a>(
    token: &str,
    palette: Palette,
    lines: impl Iterator<Item = &'a str>,
) -> Vec<LineSpans> {
    let mut h = Highlighter::new(&settings(token, palette));
    lines
        .take(MAX_HIGHLIGHT_LINES)
        .map(|l| highlight(&mut h, l))
        .collect()
}

fn key(token: &str, palette: Palette, kind: u8, parts: impl Iterator<Item = u64>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    token.hash(&mut hasher);
    palette.hash(&mut hasher);
    kind.hash(&mut hasher);
    for p in parts {
        p.hash(&mut hasher);
    }
    hasher.finish()
}

fn hash_str(s: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

impl SyntaxCache {
    fn get_or(&self, key: u64, make: impl FnOnce() -> Vec<LineSpans>) -> Rc<Vec<LineSpans>> {
        if let Some(found) = self.map.borrow().get(&key) {
            return found.clone();
        }
        let value = Rc::new(make());
        let mut map = self.map.borrow_mut();
        if map.len() >= MAX_ENTRIES {
            map.clear();
        }
        map.insert(key, value.clone());
        value
    }

    /// Cores de um diff do arquivo `path`; `None` quando a linguagem nao e conhecida.
    pub fn diff(
        &self,
        path: &str,
        palette: Palette,
        diff: &FileDiff,
    ) -> Option<Rc<Vec<LineSpans>>> {
        let token = token_for(path)?;
        let k = key(
            token,
            palette,
            0,
            diff.lines
                .iter()
                .map(|l| hash_str(&l.text) ^ (l.kind as u64)),
        );
        Some(self.get_or(k, || diff_spans(token, palette, diff)))
    }

    /// Cores de um texto do arquivo `path`; `None` quando a linguagem nao e conhecida.
    pub fn lines<'a>(
        &self,
        path: &str,
        palette: Palette,
        lines: impl Iterator<Item = &'a str> + Clone,
    ) -> Option<Rc<Vec<LineSpans>>> {
        let token = token_for(path)?;
        let k = key(token, palette, 1, lines.clone().map(hash_str));
        Some(self.get_or(k, || text_spans(token, palette, lines)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::git::parse_unified_diff;

    #[test]
    fn colors_code_and_skips_unknown_files() {
        let spans = text_spans(
            "rs",
            Palette::sample(false),
            ["fn main() {", "    let x = 1;", "}"].into_iter(),
        );
        assert_eq!(spans.len(), 3);
        // Mais de uma cor na linha com palavra-chave e nome de funcao.
        let colors: std::collections::HashSet<String> =
            spans[0].iter().map(|(_, c)| format!("{c:?}")).collect();
        assert!(colors.len() > 1, "{spans:?}");
        assert_eq!(token_for("notas.txt"), None);
        assert_eq!(token_for("src/app.js"), Some("js"));
    }

    #[test]
    fn diff_spans_follow_the_diff_lines() {
        let raw = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,2 @@\n fn a() {}\n-let x = 1;\n+let y = 2;\n";
        let diff = parse_unified_diff(raw, 100);
        let spans = diff_spans("rs", Palette::sample(false), &diff);
        assert_eq!(spans.len(), diff.lines.len());
        let colored = spans.iter().filter(|s| !s.is_empty()).count();
        assert!(colored >= 3, "{spans:?}");
        let cache = SyntaxCache::default();
        let a = cache.diff("a.rs", Palette::sample(false), &diff).unwrap();
        let b = cache.diff("a.rs", Palette::sample(false), &diff).unwrap();
        assert!(Rc::ptr_eq(&a, &b));
        assert!(cache.diff("a.txt", Palette::sample(false), &diff).is_none());
    }
}
