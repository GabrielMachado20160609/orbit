//! Visualizadores do editor: Markdown renderizado, JSON em árvore e CSV em tabela.
//!
//! A prévia é um modo da própria aba de arquivo (botão "Prévia" no cabeçalho do editor): ela
//! lê o texto do buffer ao ligar e ao atualizar, então mostra também o que ainda não foi salvo.
//! O editor de texto volta ao desligar.

use std::collections::HashSet;
use std::path::Path;

use iced::widget::{
    button, column, container, horizontal_space, markdown, row, scrollable, text, Column,
};
use iced::{Alignment, Element, Font, Length, Padding, Pixels};

use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Nós da árvore JSON desenhados no máximo (o resto fica atrás de "mais N").
const MAX_JSON_ROWS: usize = 2_000;
/// Linhas da tabela CSV desenhadas no máximo.
const MAX_CSV_ROWS: usize = 500;
/// Colunas da tabela CSV desenhadas no máximo.
const MAX_CSV_COLUMNS: usize = 40;
const CSV_COLUMN_WIDTH: f32 = 150.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Markdown,
    Json,
    Csv(u8),
}

impl PreviewKind {
    /// Tipo de prévia pela extensão; `None` para arquivos sem visualizador.
    pub fn for_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "md" | "markdown" | "mdx" => Some(Self::Markdown),
            "json" | "geojson" => Some(Self::Json),
            "csv" => Some(Self::Csv(b',')),
            "tsv" | "tab" => Some(Self::Csv(b'\t')),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Link(markdown::Url),
    ToggleNode(String),
    ExpandAll,
    CollapseAll,
}

/// O que o app deve fazer depois de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    OpenUrl(String),
}

enum Parsed {
    Markdown(Vec<markdown::Item>),
    Json(Result<serde_json::Value, String>),
    Csv(CsvTable),
}

pub struct FilePreview {
    pub kind: PreviewKind,
    parsed: Parsed,
    expanded: HashSet<String>,
}

impl FilePreview {
    pub fn new(kind: PreviewKind, source: &str) -> Self {
        let mut preview = Self {
            kind,
            parsed: Parsed::Markdown(Vec::new()),
            expanded: HashSet::new(),
        };
        preview.refresh(source);
        if let Parsed::Json(Ok(value)) = &preview.parsed {
            // Começa com a raiz e o primeiro nível abertos.
            preview.expanded.insert(String::new());
            for (key, _) in children(value) {
                preview.expanded.insert(child_path("", &key));
            }
        }
        preview
    }

    /// Relê o texto do buffer (mantém o que estava aberto na árvore).
    pub fn refresh(&mut self, source: &str) {
        self.parsed = match self.kind {
            PreviewKind::Markdown => Parsed::Markdown(markdown::parse(source).collect()),
            PreviewKind::Json => Parsed::Json(parse_json(source)),
            PreviewKind::Csv(delimiter) => Parsed::Csv(parse_csv(source, delimiter)),
        };
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        match msg {
            Msg::Link(url) => return Outcome::OpenUrl(url.to_string()),
            Msg::ToggleNode(path) => {
                if !self.expanded.remove(&path) {
                    self.expanded.insert(path);
                }
            }
            Msg::ExpandAll => {
                if let Parsed::Json(Ok(value)) = &self.parsed {
                    let mut all = Vec::new();
                    collect_container_paths(value, String::new(), &mut all);
                    self.expanded.extend(all);
                }
            }
            Msg::CollapseAll => {
                self.expanded.clear();
                self.expanded.insert(String::new());
            }
        }
        Outcome::None
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let body: Element<'_, Msg> = match &self.parsed {
            Parsed::Markdown(items) => container(
                markdown::view(
                    items,
                    markdown::Settings {
                        h1_size: Pixels(24.0),
                        h2_size: Pixels(20.0),
                        h3_size: Pixels(17.0),
                        h4_size: Pixels(15.0),
                        code_size: Pixels(12.5),
                        ..markdown::Settings::with_text_size(14)
                    },
                    markdown::Style {
                        inline_code_highlight: markdown::Highlight {
                            background: tokens.bg_surface_alt.into(),
                            border: iced::border::rounded(3),
                        },
                        inline_code_padding: Padding::from([1, 4]),
                        inline_code_color: tokens.text_primary,
                        link_color: tokens.accent,
                    },
                )
                .map(Msg::Link),
            )
            .max_width(860.0)
            .padding([24, 32])
            .into(),
            Parsed::Json(Ok(value)) => self.view_json(value, tokens, mono),
            Parsed::Json(Err(err)) => container(
                column![
                    text("JSON inválido")
                        .size(14)
                        .font(tokens.font_medium())
                        .color(tokens.warning),
                    text(err).size(12).font(mono).color(tokens.text_secondary),
                    text("Desligue a prévia para corrigir o arquivo.")
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                ]
                .spacing(8),
            )
            .padding(24)
            .into(),
            Parsed::Csv(table) => view_csv(table, tokens, mono),
        };
        let horizontal = matches!(self.parsed, Parsed::Csv(_));
        let scroll = scrollable(container(body).width(if horizontal {
            Length::Shrink
        } else {
            Length::Fill
        }))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::subtle_scrollbar);
        if horizontal {
            scroll
                .direction(scrollable::Direction::Both {
                    vertical: scrollable::Scrollbar::default(),
                    horizontal: scrollable::Scrollbar::default(),
                })
                .into()
        } else {
            scroll.into()
        }
    }

    fn view_json<'a>(
        &'a self,
        value: &'a serde_json::Value,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let mut rows = Vec::new();
        flatten_json(value, None, String::new(), 0, &self.expanded, &mut rows);
        let total = rows.len();
        let mut col = Column::new().spacing(0);
        let tools = row![
            text(format!("{total} linhas visíveis"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            horizontal_space(),
            button(text("Expandir tudo").size(11))
                .padding([3, 8])
                .style(theme::secondary_button)
                .on_press(Msg::ExpandAll),
            button(text("Recolher").size(11))
                .padding([3, 8])
                .style(theme::secondary_button)
                .on_press(Msg::CollapseAll),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        col = col.push(container(tools).padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 8.0,
            left: 0.0,
        }));
        for row_data in rows.iter().take(MAX_JSON_ROWS) {
            col = col.push(json_row(row_data, tokens, mono));
        }
        if total > MAX_JSON_ROWS {
            col = col.push(
                text(format!(
                    "mais {} linhas; recolha nós para ver o resto",
                    total - MAX_JSON_ROWS
                ))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            );
        }
        container(col).padding([16, 20]).into()
    }
}

fn parse_json(source: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(source)
        .map_err(|e| format!("Linha {}, coluna {}: {e}", e.line(), e.column()))
}

fn child_path(parent: &str, key: &str) -> String {
    format!("{parent}\u{1f}{key}")
}

/// Filhos de um objeto ou lista, com a chave como texto (índice para listas).
fn children(value: &serde_json::Value) -> Vec<(String, &serde_json::Value)> {
    match value {
        serde_json::Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
        serde_json::Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => Vec::new(),
    }
}

fn collect_container_paths(value: &serde_json::Value, path: String, out: &mut Vec<String>) {
    if value.is_object() || value.is_array() {
        for (key, child) in children(value) {
            collect_container_paths(child, child_path(&path, &key), out);
        }
        out.push(path);
    }
}

/// Uma linha desenhada da árvore JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonRow {
    pub depth: usize,
    pub path: String,
    pub key: Option<String>,
    /// Texto do valor (folha) ou resumo do contêiner (`{3}` / `[2]`).
    pub summary: String,
    pub kind: JsonKind,
    /// `Some(aberto)` para objetos e listas.
    pub expanded: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonKind {
    Container,
    String,
    Number,
    Bool,
    Null,
}

/// Achata a árvore em linhas, descendo só pelos nós abertos.
pub fn flatten_json(
    value: &serde_json::Value,
    key: Option<String>,
    path: String,
    depth: usize,
    expanded: &HashSet<String>,
    out: &mut Vec<JsonRow>,
) {
    if out.len() > MAX_JSON_ROWS {
        // Conta o resto sem descer mais (o app só mostra a contagem).
        out.push(JsonRow {
            depth,
            path,
            key,
            summary: String::new(),
            kind: JsonKind::Null,
            expanded: None,
        });
        return;
    }
    use serde_json::Value;
    let (summary, kind) = match value {
        Value::Object(map) => (
            format!("{{{}}}", items_label(map.len())),
            JsonKind::Container,
        ),
        Value::Array(items) => (
            format!("[{}]", items_label(items.len())),
            JsonKind::Container,
        ),
        Value::String(s) => (format!("\"{s}\""), JsonKind::String),
        Value::Number(n) => (n.to_string(), JsonKind::Number),
        Value::Bool(b) => (b.to_string(), JsonKind::Bool),
        Value::Null => ("null".to_string(), JsonKind::Null),
    };
    let is_open = kind == JsonKind::Container && expanded.contains(&path);
    out.push(JsonRow {
        depth,
        path: path.clone(),
        key,
        summary,
        kind,
        expanded: (kind == JsonKind::Container).then_some(is_open),
    });
    if is_open {
        for (child_key, child) in children(value) {
            let p = child_path(&path, &child_key);
            flatten_json(child, Some(child_key), p, depth + 1, expanded, out);
        }
    }
}

fn items_label(n: usize) -> String {
    if n == 1 {
        "1 item".to_string()
    } else {
        format!("{n} itens")
    }
}

fn json_row<'a>(r: &JsonRow, tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
    let indent = r.depth as f32 * 16.0;
    let chevron: Element<'a, Msg> = match r.expanded {
        Some(open) => button(icons::icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            11.0,
            tokens.text_muted,
        ))
        .padding(2)
        .style(theme::icon_ghost_button)
        .on_press(Msg::ToggleNode(r.path.clone()))
        .into(),
        None => container(text("")).width(Length::Fixed(15.0)).into(),
    };
    let mut line = row![chevron].spacing(4).align_y(Alignment::Center);
    if let Some(key) = &r.key {
        line = line.push(
            text(format!("{key}:"))
                .size(12.5)
                .font(mono)
                .color(tokens.text_secondary),
        );
    }
    let value_color = match r.kind {
        JsonKind::Container | JsonKind::Null => tokens.text_muted,
        JsonKind::String => tokens.success,
        JsonKind::Number | JsonKind::Bool => tokens.accent,
    };
    line = line.push(
        text(truncate(&r.summary, 300))
            .size(12.5)
            .font(mono)
            .color(value_color),
    );
    container(line)
        .padding(Padding {
            top: 1.0,
            right: 0.0,
            bottom: 1.0,
            left: indent,
        })
        .into()
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}…")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CsvTable {
    pub rows: Vec<Vec<String>>,
    /// Linhas além das desenhadas.
    pub hidden_rows: usize,
    pub columns: usize,
}

/// Lê CSV/TSV com aspas (RFC 4180: `""` dentro de aspas e quebras de linha em campo). Para
/// `,`, troca por `;` quando a primeira linha tem mais `;` (planilhas em português).
pub fn parse_csv(source: &str, delimiter: u8) -> CsvTable {
    let first_line = source.lines().next().unwrap_or("");
    let delimiter =
        if delimiter == b',' && first_line.matches(';').count() > first_line.matches(',').count() {
            ';'
        } else {
            delimiter as char
        };
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut hidden_rows = 0;
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = source.trim_start_matches('\u{feff}').chars().peekable();
    let mut push_row = |row: Vec<String>, rows: &mut Vec<Vec<String>>| {
        if row.len() == 1 && row[0].is_empty() {
            return;
        }
        if rows.len() < MAX_CSV_ROWS + 1 {
            rows.push(row);
        } else {
            hidden_rows += 1;
        }
    };
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            in_quotes = true;
        } else if c == delimiter {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            push_row(std::mem::take(&mut row), &mut rows);
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        push_row(row, &mut rows);
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    CsvTable {
        rows,
        hidden_rows,
        columns,
    }
}

fn view_csv<'a>(table: &'a CsvTable, tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
    if table.rows.is_empty() {
        return container(
            text("Arquivo vazio")
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        )
        .padding(24)
        .into();
    }
    let columns = table.columns.min(MAX_CSV_COLUMNS);
    let cell = |value: &str, header: bool| -> Element<'a, Msg> {
        container(
            text(truncate(value, 80))
                .size(12)
                .font(if header { tokens.font_medium() } else { mono })
                .color(if header {
                    tokens.text_primary
                } else {
                    tokens.text_secondary
                })
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fixed(CSV_COLUMN_WIDTH))
        .padding([4, 8])
        .clip(true)
        .into()
    };
    let mut col = Column::new().spacing(0);
    for (i, r) in table.rows.iter().enumerate() {
        let header = i == 0;
        let mut line = row![container(
            text(if header { String::new() } else { i.to_string() })
                .size(11)
                .font(mono)
                .color(tokens.text_muted)
        )
        .width(Length::Fixed(44.0))
        .padding([4, 6])]
        .spacing(0);
        for c in 0..columns {
            line = line.push(cell(r.get(c).map_or("", String::as_str), header));
        }
        let styled = container(line).style(if header {
            theme::settings_section_card
        } else if i % 2 == 0 {
            csv_row_alt
        } else {
            csv_row
        });
        col = col.push(styled);
    }
    let mut notes = Vec::new();
    if table.hidden_rows > 0 {
        notes.push(format!("mais {} linhas não mostradas", table.hidden_rows));
    }
    if table.columns > MAX_CSV_COLUMNS {
        notes.push(format!(
            "mais {} colunas não mostradas",
            table.columns - MAX_CSV_COLUMNS
        ));
    }
    if !notes.is_empty() {
        col = col.push(
            container(
                text(notes.join(" · "))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            )
            .padding([8, 8]),
        );
    }
    container(col).padding([16, 20]).into()
}

fn csv_row(_theme: &iced::Theme) -> container::Style {
    container::Style::default()
}

fn csv_row_alt(theme: &iced::Theme) -> container::Style {
    let t = theme::tokens_from_theme(theme);
    container::Style {
        background: Some(iced::Background::Color(t.bg_surface_alt)),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn kinds_by_extension() {
        let k = |p: &str| PreviewKind::for_path(&PathBuf::from(p));
        assert_eq!(k("README.md"), Some(PreviewKind::Markdown));
        assert_eq!(k("data.JSON"), Some(PreviewKind::Json));
        assert_eq!(k("a.csv"), Some(PreviewKind::Csv(b',')));
        assert_eq!(k("a.tsv"), Some(PreviewKind::Csv(b'\t')));
        assert_eq!(k("main.rs"), None);
        assert_eq!(k("Makefile"), None);
    }

    #[test]
    fn csv_handles_quotes_newlines_crlf_and_semicolons() {
        let t = parse_csv(
            "a,b\r\n\"x, y\",\"diz \"\"oi\"\"\"\n\"multi\nlinha\",3\n",
            b',',
        );
        assert_eq!(
            t.rows,
            vec![
                vec!["a".to_string(), "b".to_string()],
                vec!["x, y".to_string(), "diz \"oi\"".to_string()],
                vec!["multi\nlinha".to_string(), "3".to_string()],
            ]
        );
        assert_eq!(t.columns, 2);
        let pt = parse_csv("nome;valor\nAna;1,5\n", b',');
        assert_eq!(pt.rows[1], vec!["Ana".to_string(), "1,5".to_string()]);
        let tsv = parse_csv("a\tb\nc\n", b'\t');
        assert_eq!(tsv.columns, 2);
        assert_eq!(tsv.rows[1], vec!["c".to_string()]);
        assert!(parse_csv("", b',').rows.is_empty());
    }

    #[test]
    fn csv_caps_rows() {
        let big: String = (0..MAX_CSV_ROWS + 10).map(|i| format!("{i}\n")).collect();
        let t = parse_csv(&big, b',');
        assert_eq!(t.rows.len(), MAX_CSV_ROWS + 1);
        assert_eq!(t.hidden_rows, 9);
    }

    #[test]
    fn json_tree_starts_with_first_level_open_and_toggles() {
        let source = r#"{"a": {"b": [1, true, null]}, "c": "x"}"#;
        let mut p = FilePreview::new(PreviewKind::Json, source);
        let Parsed::Json(Ok(value)) = &p.parsed else {
            panic!("json");
        };
        let mut rows = Vec::new();
        flatten_json(value, None, String::new(), 0, &p.expanded, &mut rows);
        // raiz, a (aberto), b (fechado), c
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].summary, "{2 itens}");
        assert_eq!(rows[1].key.as_deref(), Some("a"));
        assert_eq!(rows[2].expanded, Some(false));
        assert_eq!(rows[3].summary, "\"x\"");

        p.update(Msg::ExpandAll);
        let Parsed::Json(Ok(value)) = &p.parsed else {
            panic!("json");
        };
        let mut rows = Vec::new();
        flatten_json(value, None, String::new(), 0, &p.expanded, &mut rows);
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[4].kind, JsonKind::Bool);
        assert_eq!(rows[3].depth, 3);

        p.update(Msg::CollapseAll);
        assert_eq!(p.expanded.len(), 1);
        let path_a = child_path("", "a");
        p.update(Msg::ToggleNode(path_a.clone()));
        assert!(p.expanded.contains(&path_a));
        p.update(Msg::ToggleNode(path_a.clone()));
        assert!(!p.expanded.contains(&path_a));
    }

    #[test]
    fn invalid_json_reports_position_and_links_open() {
        let mut p = FilePreview::new(PreviewKind::Json, "{\"a\": }");
        assert!(matches!(&p.parsed, Parsed::Json(Err(e)) if e.starts_with("Linha 1")));
        let url = markdown::Url::parse("https://example.com/x").unwrap();
        assert_eq!(
            p.update(Msg::Link(url)),
            Outcome::OpenUrl("https://example.com/x".into())
        );
    }
}
