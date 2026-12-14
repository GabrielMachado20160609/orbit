//! Confirmação antes de colar no terminal texto com várias linhas ou caracteres de controle.
//!
//! Sem bracketed paste (cmd, PowerShell, muitas sessões SSH) cada quebra de linha colada
//! executa um comando na hora. O guarda decide quando perguntar, monta a prévia do diálogo
//! e oferece colar tudo numa linha só.

use iced::widget::{button, column, container, horizontal_rule, horizontal_space, row, text};
use iced::{Alignment, Element, Font, Length};
use orbit_core::PasteConfirmMode;
use orbit_term::is_unsafe_paste_char;

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Linhas mostradas na prévia do diálogo.
const PREVIEW_LINES: usize = 6;
/// Caracteres por linha na prévia antes de cortar com reticências.
const PREVIEW_COLUMNS: usize = 72;

/// Texto aguardando a escolha do usuário no diálogo.
#[derive(Debug, Clone)]
pub struct PendingPaste<S> {
    pub session_id: S,
    pub text: String,
}

/// Ação escolhida no diálogo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteChoice {
    Paste,
    OneLine,
    Cancel,
}

pub fn has_line_break(text: &str) -> bool {
    text.contains(['\n', '\r'])
}

pub fn has_control(text: &str) -> bool {
    text.chars().any(is_unsafe_paste_char)
}

/// Texto que pode executar algo sozinho ao ser colado: quebra de linha ou escape/controle.
pub fn is_risky(text: &str) -> bool {
    has_line_break(text) || has_control(text)
}

/// Decide se o colar passa pelo diálogo. `bracketed` diz se todos os terminais de destino
/// ligaram o bracketed paste (o programa recebe o texto como um bloco, sem executar).
pub fn needs_confirmation(mode: PasteConfirmMode, text: &str, bracketed: bool) -> bool {
    match mode {
        PasteConfirmMode::Never => false,
        PasteConfirmMode::Always => is_risky(text),
        PasteConfirmMode::WithoutBracketed => !bracketed && is_risky(text),
    }
}

/// Linhas de texto, contando uma quebra final como fim da última linha.
pub fn line_count(text: &str) -> usize {
    split_lines(text).count().max(1)
}

fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    let trimmed = text.trim_end_matches(['\n', '\r']);
    trimmed
        .split("\r\n")
        .flat_map(|part| part.split(['\n', '\r']))
}

/// "Colar em uma linha": junta as linhas não vazias com um espaço, sem quebra no fim.
pub fn join_lines(text: &str) -> String {
    split_lines(text)
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Mostra controles em notação de circunflexo (`^[` para ESC) para a prévia nunca os
/// interpretar e o usuário ver o que seria enviado.
fn visible(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            '\t' => out.push_str("    "),
            c if (c as u32) < 0x20 => {
                out.push('^');
                out.push(char::from(b'@' + c as u8));
            }
            '\u{7f}' => out.push_str("^?"),
            c if c.is_control() => out.push_str(&format!("<U+{:04X}>", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn truncate(line: &str, max: usize) -> String {
    if line.chars().count() <= max {
        return line.to_string();
    }
    let mut out: String = line.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Primeiras linhas visíveis da prévia e quantas ficaram de fora.
pub fn preview(text: &str) -> (Vec<String>, usize) {
    let lines: Vec<&str> = split_lines(text).collect();
    let shown = lines
        .iter()
        .take(PREVIEW_LINES)
        .map(|line| truncate(&visible(line), PREVIEW_COLUMNS))
        .collect();
    (shown, lines.len().saturating_sub(PREVIEW_LINES))
}

/// Resumo do diálogo, ex. "3 linhas" ou "1 linha com caracteres de controle".
pub fn summary(text: &str) -> String {
    let lines = line_count(text);
    let mut out = if lines == 1 {
        tr("1 linha").to_string()
    } else {
        trf("{lines} linhas", &[("lines", &lines)])
    };
    if has_control(text) {
        out.push_str(" com caracteres de controle (serão removidos)");
    }
    out
}

/// Diálogo de confirmação, no mesmo cartão discreto dos outros avisos.
pub fn view<'a, S>(
    pending: &'a PendingPaste<S>,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, PasteChoice> {
    let header = row![
        icons::icon(Icon::Alert, 16.0, tokens.warning),
        text(tr("Colar no terminal?"))
            .size(15)
            .font(tokens.font_semibold())
            .color(tokens.text_primary),
        horizontal_space(),
        text(summary(&pending.text))
            .size(12)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let (lines, hidden) = preview(&pending.text);
    let mut body = column![].spacing(2);
    for line in lines {
        body = body.push(text(line).size(12).font(mono).color(tokens.text_primary));
    }
    if hidden > 0 {
        let more = if hidden == 1 {
            tr("+1 linha").to_string()
        } else {
            trf("+{hidden} linhas", &[("hidden", &hidden)])
        };
        body = body.push(
            text(more)
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        );
    }
    let preview_box = container(body)
        .padding([8, 10])
        .width(Length::Fill)
        .style(theme::shortcut_badge);

    let action = |label: &'a str, primary: bool, choice: PasteChoice| {
        let label = text(label).size(12).font(if primary {
            tokens.font_medium()
        } else {
            tokens.font_regular()
        });
        button(label)
            .padding([7, if primary { 14 } else { 12 }])
            .style(if primary {
                theme::primary_button
            } else {
                theme::secondary_button
            })
            .on_press(choice)
    };
    let actions = row![
        action(tr("Cancelar"), false, PasteChoice::Cancel),
        horizontal_space(),
        action(tr("Colar em uma linha"), false, PasteChoice::OneLine),
        action(tr("Colar"), true, PasteChoice::Paste),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    container(
        column![
            header,
            text(tr(
                "Cada quebra de linha pode executar um comando assim que for colada."
            ))
            .size(13)
            .font(tokens.font_regular())
            .color(tokens.text_secondary),
            preview_box,
            horizontal_rule(1).style(theme::subtle_rule),
            actions,
        ]
        .spacing(14),
    )
    .padding(18)
    .width(Length::Fixed(520.0))
    .style(theme::palette_card)
    .into()
}

/// Segmentos "Sem bracketed paste / Sempre / Nunca" de Configurações > Terminal.
pub fn settings_control<'a>(
    current: PasteConfirmMode,
    tokens: ThemeTokens,
) -> Element<'a, PasteConfirmMode> {
    let mut segments = row![].spacing(2);
    for mode in PasteConfirmMode::ALL {
        segments = segments.push(
            button(
                container(text(tr(mode.label())).size(12).font(tokens.font_regular()))
                    .center_x(Length::Shrink)
                    .padding([0, 4]),
            )
            .padding([5, 12])
            .style(theme::settings_segment_button(current == mode))
            .on_press(mode),
        );
    }
    container(segments)
        .padding(2)
        .style(theme::settings_segment_track)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_label_has_english_text() {
        for mode in PasteConfirmMode::ALL {
            assert!(crate::i18n::has_english(mode.label()), "{}", mode.label());
        }
    }

    #[test]
    fn single_clean_line_never_asks() {
        for mode in PasteConfirmMode::ALL {
            assert!(!needs_confirmation(mode, "git status", false));
            assert!(!needs_confirmation(mode, "git status", true));
        }
    }

    #[test]
    fn multiline_without_bracketed_paste_asks_by_default() {
        let text = "cd /tmp\nrm -rf build\nls";
        assert!(needs_confirmation(
            PasteConfirmMode::WithoutBracketed,
            text,
            false
        ));
        assert!(!needs_confirmation(
            PasteConfirmMode::WithoutBracketed,
            text,
            true
        ));
        assert!(needs_confirmation(PasteConfirmMode::Always, text, true));
        assert!(!needs_confirmation(PasteConfirmMode::Never, text, false));
    }

    #[test]
    fn trailing_newline_and_controls_count_as_risky() {
        assert!(is_risky("ls\n"));
        assert!(is_risky("ls\r"));
        assert!(is_risky("echo \x1b[31m"));
        assert!(is_risky("a\x03"));
        assert!(!is_risky("a\tb"));
        assert!(!is_risky("ação"));
    }

    #[test]
    fn counts_lines_ignoring_final_break() {
        assert_eq!(line_count("a\nb\nc"), 3);
        assert_eq!(line_count("a\r\nb\r\nc\r\n"), 3);
        assert_eq!(line_count("a\rb"), 2);
        assert_eq!(line_count("só uma\n"), 1);
        assert_eq!(line_count(""), 1);
    }

    #[test]
    fn one_line_joins_with_single_spaces() {
        assert_eq!(join_lines("a\nb\nc"), "a b c");
        assert_eq!(join_lines("a  \r\n\r\nb\r\n"), "a b");
        assert_eq!(join_lines("echo 1 &&\n  echo 2"), "echo 1 &&   echo 2");
        assert_eq!(join_lines("\n\n"), "");
    }

    #[test]
    fn preview_shows_controls_and_truncates() {
        let (lines, hidden) = preview("a\x1b[2Jb\nsecond\n");
        assert_eq!(lines, vec!["a^[[2Jb".to_string(), "second".to_string()]);
        assert_eq!(hidden, 0);

        let many = (1..=9)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let (lines, hidden) = preview(&many);
        assert_eq!(lines.len(), PREVIEW_LINES);
        assert_eq!(hidden, 3);

        let long = "x".repeat(200);
        let (lines, _) = preview(&long);
        assert_eq!(lines[0].chars().count(), PREVIEW_COLUMNS);
        assert!(lines[0].ends_with('…'));
        assert_eq!(visible("\u{7f}\u{9b}"), "^?<U+009B>");
    }

    #[test]
    fn summary_mentions_line_count_and_controls() {
        assert_eq!(summary("a\nb\nc"), "3 linhas");
        assert_eq!(
            summary("a\x1b"),
            "1 linha com caracteres de controle (serão removidos)"
        );
    }
}
