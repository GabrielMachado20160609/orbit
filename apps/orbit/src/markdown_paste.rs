//! Colar uma URL sobre texto selecionado em Markdown cria `[texto](url)`.
//!
//! Vale para arquivos `.md`/`.markdown` no editor nativo e para o editor de notas. A
//! colagem vira um passo só: um `Ctrl+Z` logo em seguida devolve o texto original.
//! `Ctrl+Shift+V` continua colando o texto puro.

use std::path::Path;
use std::sync::Arc;

use iced::widget::text_editor::{self, Action, Content, Edit, Motion};

/// `true` para arquivos em que a colagem vira link.
pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

/// A única URL `http(s)://` do texto, sem espaços; `None` para qualquer outra coisa.
pub fn single_url(text: &str) -> Option<&str> {
    let url = text.trim();
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &url[8..]
    } else if lower.starts_with("http://") {
        &url[7..]
    } else {
        return None;
    };
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or("");
    if host.is_empty() || host.starts_with(':') || host.starts_with('.') {
        return None;
    }
    Some(url)
}

/// Escapa `\`, `[` e `]` do texto do link.
pub fn escape_link_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '[' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Escapa parênteses e sinais de menor/maior do destino do link.
pub fn escape_link_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        match c {
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            _ => out.push(c),
        }
    }
    out
}

/// O texto que substitui `selection` quando `clipboard` tem uma URL; `None` quando a
/// colagem deve ser a normal (sem seleção, várias linhas, seleção já é URL...).
pub fn link_for_paste(selection: &str, clipboard: &str) -> Option<String> {
    if selection.contains(['\n', '\r']) {
        return None;
    }
    let label = selection.trim();
    if label.is_empty() || single_url(label).is_some() {
        return None;
    }
    let url = single_url(clipboard)?;
    let lead = &selection[..selection.len() - selection.trim_start().len()];
    let trail = &selection[selection.trim_end().len()..];
    Some(format!(
        "{lead}[{}]({}){trail}",
        escape_link_text(label),
        escape_link_url(url)
    ))
}

/// O necessário para desfazer a última colagem de link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkPasteUndo {
    original: String,
    link: String,
    /// Linha e byte do cursor logo após o link.
    end: (usize, usize),
}

/// Cola o texto do clipboard em `content`, como link quando der. Devolve o desfazer da
/// colagem de link, se houve uma.
pub fn paste(content: &mut Content, clipboard: &str, markdown: bool) -> Option<LinkPasteUndo> {
    let selection = content.selection();
    let link = markdown
        .then(|| {
            selection
                .as_deref()
                .and_then(|s| link_for_paste(s, clipboard))
        })
        .flatten();
    let Some(link) = link else {
        content.perform(Action::Edit(Edit::Paste(Arc::new(clipboard.to_string()))));
        return None;
    };
    let original = selection.unwrap_or_default();
    content.perform(Action::Edit(Edit::Paste(Arc::new(link.clone()))));
    Some(LinkPasteUndo {
        original,
        link,
        end: content.cursor_position(),
    })
}

/// Desfaz a colagem de link se o cursor ainda está logo depois dele. `false` quando o
/// buffer mudou e não há o que desfazer.
pub fn undo(content: &mut Content, undo: &LinkPasteUndo) -> bool {
    let (line, end) = undo.end;
    if content.cursor_position() != undo.end || content.selection().is_some() {
        return false;
    }
    let Some(start) = end.checked_sub(undo.link.len()) else {
        return false;
    };
    let matches = content
        .line(line)
        .is_some_and(|text| text.get(start..end) == Some(undo.link.as_str()));
    if !matches {
        return false;
    }
    let mut steps = 0;
    while content.cursor_position().1 > start && steps <= undo.link.len() {
        content.perform(Action::Select(Motion::Left));
        steps += 1;
    }
    if content.cursor_position() != (line, start)
        || content.selection().as_deref() != Some(undo.link.as_str())
    {
        content.perform(Action::Move(Motion::Right));
        return false;
    }
    content.perform(Action::Edit(Edit::Paste(Arc::new(undo.original.clone()))));
    true
}

/// `Ctrl+V` sem Shift nem Alt (no macOS, `Cmd+V`).
pub fn is_link_paste_press(press: &text_editor::KeyPress) -> bool {
    use iced::keyboard::Key;
    matches!(press.key.as_ref(), Key::Character("v"))
        && press.modifiers.command()
        && !press.modifiers.shift()
        && !press.modifiers.alt()
}

/// `Ctrl+Z` sem Shift nem Alt (no macOS, `Cmd+Z`).
pub fn is_undo_press(press: &text_editor::KeyPress) -> bool {
    use iced::keyboard::Key;
    matches!(press.key.as_ref(), Key::Character("z"))
        && press.modifiers.command()
        && !press.modifiers.shift()
        && !press.modifiers.alt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(content: &Content) -> String {
        content.text().trim_end_matches('\n').to_string()
    }

    #[test]
    fn markdown_paths() {
        assert!(is_markdown_path(Path::new("notas/README.md")));
        assert!(is_markdown_path(Path::new("a.MarkDown")));
        assert!(!is_markdown_path(Path::new("main.rs")));
        assert!(!is_markdown_path(Path::new("Cargo.toml")));
        assert!(!is_markdown_path(Path::new("md")));
    }

    #[test]
    fn single_url_rules() {
        assert_eq!(
            single_url(" https://a.dev/x?y=1 \n"),
            Some("https://a.dev/x?y=1")
        );
        assert_eq!(single_url("HTTP://exemplo.com"), Some("HTTP://exemplo.com"));
        assert_eq!(
            single_url("https://user@host.io"),
            Some("https://user@host.io")
        );
        assert_eq!(single_url("https://a.dev b"), None);
        assert_eq!(single_url("https://a.dev\nhttps://b.dev"), None);
        assert_eq!(single_url("ftp://a.dev"), None);
        assert_eq!(single_url("javascript:alert(1)"), None);
        assert_eq!(single_url("https://"), None);
        assert_eq!(single_url("https:///caminho"), None);
        assert_eq!(single_url("texto"), None);
        assert_eq!(single_url(""), None);
    }

    #[test]
    fn builds_escaped_links() {
        assert_eq!(
            link_for_paste("Orbit", "https://orbit.dev").as_deref(),
            Some("[Orbit](https://orbit.dev)")
        );
        assert_eq!(
            link_for_paste("a [b] \\c", "https://x.io/a_(b)").as_deref(),
            Some("[a \\[b\\] \\\\c](https://x.io/a_%28b%29)")
        );
        assert_eq!(
            link_for_paste("  palavra ", "https://x.io").as_deref(),
            Some("  [palavra](https://x.io) ")
        );
        assert_eq!(
            link_for_paste("título", "https://x.io/<a>").as_deref(),
            Some("[título](https://x.io/%3Ca%3E)")
        );
    }

    #[test]
    fn falls_back_to_plain_paste() {
        assert_eq!(link_for_paste("", "https://x.io"), None);
        assert_eq!(link_for_paste("   ", "https://x.io"), None);
        assert_eq!(link_for_paste("duas\nlinhas", "https://x.io"), None);
        assert_eq!(link_for_paste("https://ja-e-url.io", "https://x.io"), None);
        assert_eq!(link_for_paste("texto", "não é url"), None);
        assert_eq!(link_for_paste("texto", "https://a.io https://b.io"), None);
    }

    fn select_word(content: &mut Content, line: usize, from: usize, len: usize) {
        content.perform(Action::Move(Motion::DocumentStart));
        for _ in 0..line {
            content.perform(Action::Move(Motion::Down));
        }
        for _ in 0..from {
            content.perform(Action::Move(Motion::Right));
        }
        for _ in 0..len {
            content.perform(Action::Select(Motion::Right));
        }
    }

    #[test]
    fn paste_and_undo_in_one_step() {
        let mut content = Content::with_text("# Título\nveja o Orbit aqui");
        select_word(&mut content, 1, 7, 5);
        assert_eq!(content.selection().as_deref(), Some("Orbit"));
        let undo_info = paste(&mut content, "https://orbit.dev", true).unwrap();
        assert_eq!(
            text(&content),
            "# Título\nveja o [Orbit](https://orbit.dev) aqui"
        );
        assert!(undo(&mut content, &undo_info));
        assert_eq!(text(&content), "# Título\nveja o Orbit aqui");
        // Só desfaz uma vez.
        assert!(!undo(&mut content, &undo_info));
        assert_eq!(text(&content), "# Título\nveja o Orbit aqui");
    }

    #[test]
    fn undo_refuses_after_cursor_moved_or_text_changed() {
        let mut content = Content::with_text("ação rápida");
        select_word(&mut content, 0, 0, 4);
        let info = paste(&mut content, "https://x.io", true).unwrap();
        assert_eq!(text(&content), "[ação](https://x.io) rápida");
        content.perform(Action::Move(Motion::End));
        assert!(!undo(&mut content, &info));
        assert_eq!(text(&content), "[ação](https://x.io) rápida");
    }

    #[test]
    fn plain_paste_outside_markdown_or_without_selection() {
        let mut content = Content::with_text("fn main() {}");
        select_word(&mut content, 0, 3, 4);
        assert!(paste(&mut content, "https://x.io", false).is_none());
        assert_eq!(text(&content), "fn https://x.io() {}");

        let mut content = Content::with_text("texto");
        content.perform(Action::Move(Motion::End));
        assert!(paste(&mut content, "https://x.io", true).is_none());
        assert_eq!(text(&content), "textohttps://x.io");
    }
}
