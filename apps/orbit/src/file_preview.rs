//! Visualizadores do editor: Markdown renderizado, JSON em árvore, CSV em tabela e SVG
//! como vetor.
//!
//! A prévia é um modo da própria aba de arquivo (botão "Prévia" no cabeçalho do editor): ela
//! lê o texto do buffer ao ligar e ao atualizar, então mostra também o que ainda não foi salvo.
//! O editor de texto volta ao desligar.

use std::collections::HashSet;
use std::path::Path;

use iced::widget::{
    button, column, container, horizontal_space, markdown, row, scrollable, svg, text, Column,
};
use iced::{Alignment, Color, ContentFit, Element, Font, Length, Padding, Pixels};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::mermaid::{self, Diagram, Done, Picture, RawPart, Request, WorkHandle};
use crate::theme::{self, ThemeTokens};

/// Nós da árvore JSON desenhados no máximo (o resto fica atrás de "mais N").
const MAX_JSON_ROWS: usize = 2_000;
/// Linhas da tabela CSV desenhadas no máximo.
const MAX_CSV_ROWS: usize = 500;
/// Colunas da tabela CSV desenhadas no máximo.
const MAX_CSV_COLUMNS: usize = 40;
const CSV_COLUMN_WIDTH: f32 = 150.0;
/// Tamanho máximo de SVG desenhado na prévia.
pub const MAX_SVG_BYTES: usize = 2 * 1024 * 1024;
/// Passos de zoom da prévia de SVG (fator sobre o tamanho natural).
const SVG_ZOOM_STEPS: &[f32] = &[0.1, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Markdown,
    Json,
    Csv(u8),
    Svg,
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
            "svg" => Some(Self::Svg),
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
    SvgZoomIn,
    SvgZoomOut,
    SvgZoomFit,
    SvgZoomActual,
    SvgToggleBackground,
}

/// O que o app deve fazer depois de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    OpenUrl(String),
}

enum Parsed {
    Markdown(Vec<MdPart>),
    Json(Result<serde_json::Value, String>),
    Csv(CsvTable),
    Svg(Result<SvgImage, String>),
}

/// A piece of the Markdown preview: text, or a `mermaid` block.
enum MdPart {
    Text(Vec<markdown::Item>),
    Diagram(DiagramPart),
}

struct DiagramPart {
    code: String,
    /// The block as code: shown while drawing and when the drawing fails.
    fallback: Vec<markdown::Item>,
    state: DiagramState,
}

enum DiagramState {
    Pending,
    /// The SVG (to switch themes) and the picture of the current variant.
    Ready {
        diagram: Diagram,
        picture: Picture,
    },
    Failed(String),
}

/// SVG válido pronto para desenhar.
pub struct SvgImage {
    source: String,
    handle: svg::Handle,
    /// Tamanho natural em px (largura, altura).
    pub size: (f32, f32),
}

pub struct FilePreview {
    pub kind: PreviewKind,
    parsed: Parsed,
    /// Variant and scale the diagrams should have; results for any other are ignored.
    light: bool,
    scale: f32,
    /// Drawings in progress; dropping it (preview closed, new theme) cancels them.
    work: Option<WorkHandle>,
    expanded: HashSet<String>,
    /// `None` ajusta o SVG à área; `Some(f)` usa `f` vezes o tamanho natural.
    svg_zoom: Option<f32>,
    svg_dark_background: bool,
}

impl FilePreview {
    pub fn new(kind: PreviewKind, source: &str) -> Self {
        let mut preview = Self {
            kind,
            parsed: Parsed::Markdown(Vec::new()),
            light: true,
            scale: mermaid::PICTURE_SCALE,
            work: None,
            expanded: HashSet::new(),
            svg_zoom: None,
            svg_dark_background: false,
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
            PreviewKind::Markdown => Parsed::Markdown(markdown_parts(source)),
            PreviewKind::Json => Parsed::Json(parse_json(source)),
            PreviewKind::Csv(delimiter) => Parsed::Csv(parse_csv(source, delimiter)),
            PreviewKind::Svg => Parsed::Svg(parse_svg(source).map(|size| SvgImage {
                source: source.to_string(),
                handle: svg_handle(source, self.svg_dark_background),
                size,
            })),
        };
    }

    /// Starts drawing what is missing for the `light` or dark variant and cancels what was still
    /// being drawn. `None` when there is nothing to draw.
    pub fn start_drawing(
        &mut self,
        light: bool,
    ) -> Option<iced::futures::channel::mpsc::UnboundedReceiver<Done>> {
        self.work = None;
        let requests = self.picture_requests(light);
        if requests.is_empty() {
            return None;
        }
        let (work, results) = mermaid::start(requests);
        self.work = Some(work);
        Some(results)
    }

    /// Requests for the drawing worker: diagrams not drawn yet and those with a picture of the
    /// other variant (theme switch). Remembers the variant; results for any other are ignored.
    fn picture_requests(&mut self, light: bool) -> Vec<Request> {
        self.light = light;
        let scale = self.scale;
        let mut requests: Vec<Request> = Vec::new();
        for diagram in self.diagrams() {
            if requests.iter().any(|request| request.code == diagram.code) {
                continue;
            }
            let request = match &diagram.state {
                DiagramState::Pending => Request {
                    code: diagram.code.clone(),
                    drawn: None,
                    light,
                    scale,
                },
                DiagramState::Ready {
                    diagram: drawn,
                    picture,
                } if picture.light != light => Request {
                    code: diagram.code.clone(),
                    drawn: Some((drawn.clone(), picture.allowance.clone())),
                    light,
                    scale,
                },
                _ => continue,
            };
            requests.push(request);
        }
        requests
    }

    /// Applies a drawing result. A result for another variant or scale, or for code that is not in
    /// the preview, is ignored. An error for a diagram that already has a picture keeps the
    /// previous picture on screen.
    pub fn apply_done(&mut self, done: Done) {
        if done.light != self.light || done.scale != self.scale {
            return;
        }
        let Parsed::Markdown(parts) = &mut self.parsed else {
            return;
        };
        for part in parts.iter_mut() {
            let MdPart::Diagram(diagram) = part else {
                continue;
            };
            if diagram.code != done.code {
                continue;
            }
            let next = match (&done.result, &diagram.state) {
                (Ok((drawn, picture)), _) => Some(DiagramState::Ready {
                    diagram: drawn.clone(),
                    picture: picture.clone(),
                }),
                (Err(err), DiagramState::Pending) => Some(DiagramState::Failed(err.clone())),
                (Err(_), _) => None,
            };
            if let Some(next) = next {
                diagram.state = next;
            }
        }
    }

    fn diagrams(&self) -> impl Iterator<Item = &DiagramPart> {
        let parts: &[MdPart] = match &self.parsed {
            Parsed::Markdown(parts) => parts,
            _ => &[],
        };
        parts.iter().filter_map(|part| match part {
            MdPart::Diagram(diagram) => Some(diagram),
            MdPart::Text(_) => None,
        })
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
            Msg::SvgZoomIn => self.svg_zoom = Some(zoom_step(self.svg_zoom_or_fit(), true)),
            Msg::SvgZoomOut => self.svg_zoom = Some(zoom_step(self.svg_zoom_or_fit(), false)),
            Msg::SvgZoomFit => self.svg_zoom = None,
            Msg::SvgZoomActual => self.svg_zoom = Some(1.0),
            Msg::SvgToggleBackground => {
                self.svg_dark_background = !self.svg_dark_background;
                if let Parsed::Svg(Ok(image)) = &mut self.parsed {
                    image.handle = svg_handle(&image.source, self.svg_dark_background);
                }
            }
        }
        Outcome::None
    }

    /// Zoom atual; em "Ajustar" conta como 100% para o próximo passo.
    fn svg_zoom_or_fit(&self) -> f32 {
        self.svg_zoom.unwrap_or(1.0)
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        if let Parsed::Svg(parsed) = &self.parsed {
            return self.view_svg(parsed, tokens, mono);
        }
        let body: Element<'_, Msg> = match &self.parsed {
            Parsed::Markdown(parts) => view_markdown(parts, tokens, mono),
            Parsed::Json(Ok(value)) => self.view_json(value, tokens, mono),
            Parsed::Json(Err(err)) => container(
                column![
                    text(tr("JSON inválido"))
                        .size(15)
                        .font(tokens.font_medium())
                        .color(tokens.warning),
                    text(err).size(12).font(mono).color(tokens.text_secondary),
                    text(tr("Desligue a prévia para corrigir o arquivo."))
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                ]
                .spacing(8),
            )
            .padding(24)
            .into(),
            Parsed::Csv(table) => view_csv(table, tokens, mono),
            Parsed::Svg(_) => unreachable!("SVG has its own view"),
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

    fn view_svg<'a>(
        &'a self,
        parsed: &'a Result<SvgImage, String>,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let image = match parsed {
            Ok(image) => image,
            Err(err) => {
                return container(
                    column![
                        text(tr("Não foi possível desenhar o SVG"))
                            .size(15)
                            .font(tokens.font_medium())
                            .color(tokens.warning),
                        text(err.as_str())
                            .size(12)
                            .font(mono)
                            .color(tokens.text_secondary),
                        text(tr("Desligue a prévia para corrigir o arquivo."))
                            .size(12)
                            .font(tokens.font_regular())
                            .color(tokens.text_muted),
                    ]
                    .spacing(8),
                )
                .padding(24)
                .into();
            }
        };
        let tool = |label: String, msg: Msg| {
            button(text(label).size(11))
                .padding([3, 8])
                .style(theme::secondary_button)
                .on_press(msg)
        };
        let icon_tool = |icon: Icon, msg: Msg| {
            button(icons::icon(icon, 12.0, tokens.text_secondary))
                .padding([4, 6])
                .style(theme::secondary_button)
                .on_press(msg)
        };
        let (w, h) = image.size;
        let zoom_label = match self.svg_zoom {
            None => tr("Ajustado").to_string(),
            Some(z) => format!("{:.0}%", z * 100.0),
        };
        let tools = row![
            text(format!("{} × {} px", w.round(), h.round()))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            horizontal_space(),
            icon_tool(Icon::Minus, Msg::SvgZoomOut),
            text(zoom_label)
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_secondary),
            icon_tool(Icon::Plus, Msg::SvgZoomIn),
            tool(tr("Ajustar").to_string(), Msg::SvgZoomFit),
            tool("100%".to_string(), Msg::SvgZoomActual),
            tool(
                if self.svg_dark_background {
                    tr("Fundo claro")
                } else {
                    tr("Fundo escuro")
                }
                .to_string(),
                Msg::SvgToggleBackground,
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let backdrop = if self.svg_dark_background {
            Color::from_rgb8(0x1e, 0x1e, 0x22)
        } else {
            Color::from_rgb8(0xfa, 0xfa, 0xfa)
        };
        let border = tokens.border_subtle;
        let canvas_style = move |_: &iced::Theme| container::Style {
            background: Some(iced::Background::Color(backdrop)),
            border: iced::border::rounded(6).color(border).width(1.0),
            ..Default::default()
        };
        let stage: Element<'a, Msg> = match self.svg_zoom {
            None => container(
                svg(image.handle.clone())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(ContentFit::Contain),
            )
            .padding(16)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(canvas_style)
            .into(),
            Some(z) => {
                let (zw, zh) = zoomed_size(image.size, z);
                container(
                    scrollable(
                        container(
                            svg(image.handle.clone())
                                .width(Length::Fixed(zw))
                                .height(Length::Fixed(zh))
                                .content_fit(ContentFit::Fill),
                        )
                        .padding(16),
                    )
                    .direction(scrollable::Direction::Both {
                        vertical: scrollable::Scrollbar::default(),
                        horizontal: scrollable::Scrollbar::default(),
                    })
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::subtle_scrollbar),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .style(canvas_style)
                .into()
            }
        };
        column![tools, stage]
            .spacing(10)
            .padding([16, 20])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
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
            text(trf("{total} linhas visíveis", &[("total", &total)]))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            horizontal_space(),
            button(text(tr("Expandir tudo")).size(11))
                .padding([3, 8])
                .style(theme::secondary_button)
                .on_press(Msg::ExpandAll),
            button(text(tr("Recolher")).size(11))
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
                text(trf(
                    "mais {count} linhas; recolha nós para ver o resto",
                    &[("count", &(total - MAX_JSON_ROWS))],
                ))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            );
        }
        container(col).padding([16, 20]).into()
    }
}

/// Splits the note into text and diagrams. Each text part becomes items ready to draw. Diagrams
/// past `MAX_DIAGRAMS` stay as code.
fn markdown_parts(source: &str) -> Vec<MdPart> {
    let mut diagrams = 0;
    mermaid::split_diagrams(source)
        .into_iter()
        .map(|part| match part {
            RawPart::Markdown(text) => MdPart::Text(markdown::parse(&text).collect()),
            RawPart::Diagram { code, raw } => {
                diagrams += 1;
                let state = if diagrams > mermaid::MAX_DIAGRAMS {
                    DiagramState::Failed(trf(
                        "A prévia desenha até {limit} diagramas por arquivo.",
                        &[("limit", &mermaid::MAX_DIAGRAMS)],
                    ))
                } else {
                    DiagramState::Pending
                };
                MdPart::Diagram(DiagramPart {
                    code,
                    fallback: markdown::parse(&raw).collect(),
                    state,
                })
            }
        })
        .collect()
}

fn view_markdown<'a>(parts: &'a [MdPart], tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
    let mut column = Column::new();
    for part in parts {
        column = column.push(match part {
            MdPart::Text(items) => markdown_view(items, tokens),
            MdPart::Diagram(diagram) => view_diagram(diagram, tokens, mono),
        });
    }
    container(column).max_width(860.0).padding([24, 32]).into()
}

/// Markdown text with the same look across the whole preview.
fn markdown_view<'a>(items: &'a [markdown::Item], tokens: ThemeTokens) -> Element<'a, Msg> {
    markdown::view(
        items,
        markdown::Settings {
            h1_size: Pixels(24.0),
            h2_size: Pixels(20.0),
            h3_size: Pixels(17.0),
            h4_size: Pixels(15.0),
            code_size: Pixels(13.0),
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
    .map(Msg::Link)
}

/// The finished diagram or, before that and on failure, the code block with its state.
fn view_diagram<'a>(part: &'a DiagramPart, tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
    let content: Element<'a, Msg> = match &part.state {
        DiagramState::Ready { diagram, picture } => view_drawing(diagram, picture, tokens),
        DiagramState::Pending => column![
            markdown_view(&part.fallback, tokens),
            text(tr("Desenhando o diagrama..."))
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        ]
        .spacing(8)
        .into(),
        DiagramState::Failed(err) => column![
            markdown_view(&part.fallback, tokens),
            text(tr("Não foi possível desenhar o diagrama"))
                .size(15)
                .font(tokens.font_medium())
                .color(tokens.warning),
            text(err.as_str())
                .size(12)
                .font(mono)
                .color(tokens.text_secondary),
        ]
        .spacing(8)
        .into(),
    };
    container(content).padding([12, 0]).into()
}

/// The diagram's picture, centered, with the front matter title above it when there is one. In a
/// dark theme without a dark version, the light one goes on a light card to stay readable.
fn view_drawing<'a>(
    diagram: &'a Diagram,
    picture: &'a Picture,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let drawn = view_picture(picture);
    let picture_el: Element<'a, Msg> = if picture.card {
        let card = container(drawn)
            .padding(mermaid::CARD_PADDING)
            .style(|_: &iced::Theme| container::Style {
                background: Some(Color::from_rgb8(0xfa, 0xfa, 0xfa).into()),
                border: iced::border::rounded(6),
                ..Default::default()
            });
        container(card).center_x(Length::Fill).into()
    } else {
        drawn
    };
    match &diagram.title {
        Some(title) => column![
            container(
                text(title.as_str())
                    .size(14)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary)
            )
            .center_x(Length::Fill),
            picture_el,
        ]
        .spacing(10)
        .into(),
        None => picture_el,
    }
}

/// The raster at the logical size that fits the column; it scrolls sideways when too wide. Each
/// tile is an `image` widget whose handle is made once (the same on every `view` call), laid out
/// in rows without gaps.
fn view_picture(picture: &Picture) -> Element<'_, Msg> {
    let (w, h) = picture.size;
    let mut rows: Vec<(f32, Vec<Element<'_, Msg>>)> = Vec::new();
    for tile in &picture.tiles {
        let img: Element<'_, Msg> = iced::widget::Image::new(tile.handle.clone())
            .width(Length::Fixed(tile.size.0))
            .height(Length::Fixed(tile.size.1))
            .content_fit(ContentFit::Fill)
            .filter_method(iced::widget::image::FilterMethod::Linear)
            .into();
        match rows.last_mut() {
            Some((y, row)) if *y == tile.y => row.push(img),
            _ => rows.push((tile.y, vec![img])),
        }
    }
    let mut column = Column::new();
    for (_, row) in rows {
        column = column.push(iced::widget::Row::with_children(row));
    }
    let img = container(column)
        .width(Length::Fixed(w))
        .height(Length::Fixed(h));
    if picture.scrolls {
        scrollable(img)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::default(),
            ))
            .style(theme::subtle_scrollbar)
            .width(Length::Fill)
            .into()
    } else {
        container(img).center_x(Length::Fill).into()
    }
}

fn parse_json(source: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(source).map_err(|e| {
        trf(
            "Linha {line}, coluna {column}: {err}",
            &[("line", &e.line()), ("column", &e.column()), ("err", &e)],
        )
    })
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
        trf("{n} itens", &[("n", &n)])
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
                .size(13)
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
            .size(13)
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
            text(tr("Arquivo vazio"))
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
        notes.push(trf(
            "mais {count} linhas não mostradas",
            &[("count", &table.hidden_rows)],
        ));
    }
    if table.columns > MAX_CSV_COLUMNS {
        notes.push(trf(
            "mais {count} colunas não mostradas",
            &[("count", &(table.columns - MAX_CSV_COLUMNS))],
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

/// Valida o SVG e devolve o tamanho natural (largura, altura) em px.
pub fn parse_svg(source: &str) -> Result<(f32, f32), String> {
    parse_svg_with(source, &usvg::Options::default())
}

/// Natural size of the SVG, within `MAX_SVG_BYTES`, parsed with the given options.
pub fn parse_svg_with(source: &str, options: &usvg::Options) -> Result<(f32, f32), String> {
    if source.len() > MAX_SVG_BYTES {
        let mb = source.len() as f64 / (1024.0 * 1024.0);
        return Err(trf(
            "Arquivo com {size} MB; a prévia desenha SVG de até {limit} MB.",
            &[
                ("size", &format!("{mb:.1}")),
                ("limit", &(MAX_SVG_BYTES / (1024 * 1024))),
            ],
        ));
    }
    if source.trim().is_empty() {
        return Err(tr("O arquivo está vazio.").to_string());
    }
    let tree =
        usvg::Tree::from_data(source.as_bytes(), options).map_err(|err| svg_error_message(&err))?;
    let size = tree.size();
    Ok((size.width(), size.height()))
}

fn svg_error_message(err: &usvg::Error) -> String {
    match err {
        usvg::Error::ParsingFailed(inner) => trf("XML inválido: {inner}", &[("inner", inner)]),
        usvg::Error::InvalidSize => tr("O SVG não tem largura e altura válidas.").to_string(),
        usvg::Error::NotAnUtf8Str => tr("O arquivo não é texto UTF-8.").to_string(),
        other => other.to_string(),
    }
}

/// Texto do SVG para o fundo escolhido. `currentColor` herda a cor do texto, que fora de
/// uma página é preto: no fundo escuro ele vira um tom claro para o desenho continuar visível.
pub fn svg_for_background(source: &str, dark: bool) -> std::borrow::Cow<'_, str> {
    if dark && source.contains("currentColor") {
        std::borrow::Cow::Owned(source.replace("currentColor", "#f4f4f5"))
    } else {
        std::borrow::Cow::Borrowed(source)
    }
}

fn svg_handle(source: &str, dark: bool) -> svg::Handle {
    svg::Handle::from_memory(svg_for_background(source, dark).into_owned().into_bytes())
}

/// Próximo passo de zoom a partir de `current`, para cima ou para baixo, nos limites.
pub fn zoom_step(current: f32, up: bool) -> f32 {
    let current = if current.is_finite() && current > 0.0 {
        current
    } else {
        1.0
    };
    let found = if up {
        SVG_ZOOM_STEPS.iter().copied().find(|s| *s > current + 1e-3)
    } else {
        SVG_ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|s| *s < current - 1e-3)
    };
    found.unwrap_or(if up {
        SVG_ZOOM_STEPS[SVG_ZOOM_STEPS.len() - 1]
    } else {
        SVG_ZOOM_STEPS[0]
    })
}

/// Tamanho em px do SVG com zoom, com mínimo de 1 px por lado.
pub fn zoomed_size(size: (f32, f32), zoom: f32) -> (f32, f32) {
    ((size.0 * zoom).max(1.0), (size.1 * zoom).max(1.0))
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
        assert_eq!(k("logo.SVG"), Some(PreviewKind::Svg));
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

    #[test]
    fn svg_parsing_reads_size_and_rejects_broken_xml() {
        let ok = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>"#;
        assert_eq!(parse_svg(ok), Ok((40.0, 20.0)));
        let view_box = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 12"/>"#;
        assert_eq!(parse_svg(view_box), Ok((24.0, 12.0)));
        let broken = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect></svg>"#;
        assert!(parse_svg(broken).unwrap_err().starts_with("XML inválido"));
        assert!(parse_svg("").is_err());
        assert!(parse_svg("não é svg").is_err());
        let huge = format!("<svg>{}</svg>", " ".repeat(MAX_SVG_BYTES));
        assert!(parse_svg(&huge).unwrap_err().contains("2 MB"));
    }

    #[test]
    fn svg_preview_survives_broken_buffer_and_keeps_zoom() {
        let ok = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
        let mut p = FilePreview::new(PreviewKind::Svg, ok);
        assert!(matches!(p.parsed, Parsed::Svg(Ok(_))));
        p.update(Msg::SvgZoomIn);
        p.update(Msg::SvgToggleBackground);
        p.refresh("<svg");
        assert!(matches!(p.parsed, Parsed::Svg(Err(_))));
        p.refresh(ok);
        assert_eq!(p.svg_zoom, Some(1.5));
        assert!(p.svg_dark_background);
        p.update(Msg::SvgZoomFit);
        assert_eq!(p.svg_zoom, None);
        p.update(Msg::SvgZoomOut);
        assert_eq!(p.svg_zoom, Some(0.75));
    }

    #[test]
    fn diagram_goes_from_pending_to_ready_or_failed() {
        let source = "Texto\n\n```mermaid\nflowchart TD\n    A[Início] --> B[Fim]\n```\n";
        let code = "flowchart TD\n    A[Início] --> B[Fim]".to_string();
        let scale = mermaid::PICTURE_SCALE;
        let mut p = FilePreview::new(PreviewKind::Markdown, source);
        let requests = p.picture_requests(true);
        assert_eq!(requests.len(), 1);
        assert!(requests[0].drawn.is_none());
        assert!(matches!(first_state(&p), Some(DiagramState::Pending)));

        // A result for code that is not in the preview changes nothing.
        p.apply_done(Done {
            code: "outro".into(),
            light: true,
            scale,
            result: Err("x".into()),
        });
        assert!(matches!(first_state(&p), Some(DiagramState::Pending)));

        let drawn = mermaid::render(&code).unwrap();
        let picture = mermaid::picture(&drawn, true, scale).unwrap();
        // A result for the other variant is ignored.
        p.apply_done(Done {
            code: code.clone(),
            light: false,
            scale,
            result: Ok((drawn.clone(), picture.clone())),
        });
        assert!(matches!(first_state(&p), Some(DiagramState::Pending)));
        p.apply_done(Done {
            code: code.clone(),
            light: true,
            scale,
            result: Ok((drawn.clone(), picture.clone())),
        });
        assert!(p.picture_requests(true).is_empty());
        assert!(matches!(first_state(&p), Some(DiagramState::Ready { .. })));

        let mut failed = FilePreview::new(PreviewKind::Markdown, source);
        failed.picture_requests(true);
        failed.apply_done(Done {
            code: code.clone(),
            light: true,
            scale,
            result: Err("erro".into()),
        });
        assert!(matches!(
            first_state(&failed),
            Some(DiagramState::Failed(err)) if err == "erro"
        ));
        assert!(failed.picture_requests(true).is_empty());
    }

    #[test]
    fn variant_is_replaced_after_a_theme_flip_and_stale_results_are_ignored() {
        let source = "```mermaid\nflowchart TD\n    A --> B\n```\n";
        let code = "flowchart TD\n    A --> B".to_string();
        let scale = mermaid::PICTURE_SCALE;
        let drawn = mermaid::render(&code).unwrap();
        let mut p = FilePreview::new(PreviewKind::Markdown, source);
        p.picture_requests(true);
        let light = mermaid::picture(&drawn, true, scale).unwrap();
        p.apply_done(Done {
            code: code.clone(),
            light: true,
            scale,
            result: Ok((drawn.clone(), light)),
        });

        // Dark theme: asks for the dark picture from the same SVG, without running merman again.
        let requests = p.picture_requests(false);
        assert_eq!(requests.len(), 1);
        assert!(requests[0].drawn.is_some());
        let dark = mermaid::picture(&drawn, false, scale).unwrap();
        // A light result that arrives late does not replace the dark one.
        p.apply_done(Done {
            code: code.clone(),
            light: true,
            scale,
            result: Ok((
                drawn.clone(),
                mermaid::picture(&drawn, true, scale).unwrap(),
            )),
        });
        // Until the dark one arrives, the light one stays on screen.
        assert!(matches!(
            first_state(&p),
            Some(DiagramState::Ready { picture, .. }) if picture.light
        ));
        p.apply_done(Done {
            code: code.clone(),
            light: false,
            scale,
            result: Ok((drawn.clone(), dark)),
        });
        assert!(matches!(
            first_state(&p),
            Some(DiagramState::Ready { picture, .. }) if !picture.light
        ));
    }

    #[test]
    fn diagrams_past_the_limit_stay_as_code() {
        let source: String = (0..mermaid::MAX_DIAGRAMS + 2)
            .map(|i| format!("```mermaid\npie\n    \"x{i}\" : 1\n```\n"))
            .collect();
        let mut p = FilePreview::new(PreviewKind::Markdown, &source);
        assert_eq!(p.picture_requests(true).len(), mermaid::MAX_DIAGRAMS);
        let failed = p
            .diagrams()
            .filter(|diagram| matches!(diagram.state, DiagramState::Failed(_)))
            .count();
        assert_eq!(failed, 2);
    }

    fn first_state(p: &FilePreview) -> Option<&DiagramState> {
        p.diagrams().next().map(|diagram| &diagram.state)
    }

    #[test]
    fn zoom_steps_and_limits() {
        assert_eq!(zoom_step(1.0, true), 1.5);
        assert_eq!(zoom_step(1.0, false), 0.75);
        assert_eq!(zoom_step(1.2, true), 1.5);
        assert_eq!(zoom_step(1.2, false), 1.0);
        assert_eq!(zoom_step(8.0, true), 8.0);
        assert_eq!(zoom_step(0.1, false), 0.1);
        assert_eq!(zoom_step(f32::NAN, true), 1.5);
        assert_eq!(zoom_step(0.0, false), 0.75);
        assert_eq!(zoomed_size((40.0, 20.0), 2.0), (80.0, 40.0));
        assert_eq!(zoomed_size((0.0, 3.0), 0.1), (1.0, 1.0));
    }

    #[test]
    fn real_logo_renders_as_vector() {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons/orbit-logo.svg");
        let source = std::fs::read_to_string(path).unwrap();
        let (w, h) = parse_svg(&source).unwrap();
        assert!(w > 0.0 && h > 0.0);
    }

    #[test]
    fn current_color_follows_background() {
        let src = r#"<path fill="currentColor" stroke="currentColor"/>"#;
        assert_eq!(svg_for_background(src, false), src);
        assert_eq!(
            svg_for_background(src, true),
            r##"<path fill="#f4f4f5" stroke="#f4f4f5"/>"##
        );
        let plain = r#"<rect fill="red"/>"#;
        assert!(matches!(
            svg_for_background(plain, true),
            std::borrow::Cow::Borrowed(_)
        ));
    }
}
