//! Previa de PDF numa aba do editor: somente leitura, com as paginas renderizadas sob demanda
//! (so as visiveis e as vizinhas), em thread separada, pelo `hayro` (rasterizador em Rust puro).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::widget::image::Handle;
use iced::widget::scrollable::{self, Viewport};
use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_space, image as image_widget, row,
    scrollable as scroll_view, text, Column, Space,
};
use iced::{Alignment, Element, Length, Task};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::tabs::FileId;
use crate::theme::{self, ThemeTokens};

/// Maior PDF aceito.
const MAX_PDF_BYTES: u64 = 200 * 1024 * 1024;
/// Pontos PDF (1/72 pol.) para pixels logicos (96 dpi) em 100%.
const POINTS_TO_PX: f32 = 96.0 / 72.0;
/// Espaco entre paginas e margem da coluna.
const PAGE_GAP: f32 = 16.0;
/// Paginas renderizadas alem das visiveis, para cima e para baixo.
const PREFETCH_PAGES: usize = 1;
/// Paginas mantidas na memoria alem da janela visivel antes de liberar.
const KEEP_PAGES: usize = 4;
/// Maior pagina renderizada, em pixels.
const MAX_RENDER_SIDE: f32 = 6000.0;
const ZOOM_STEPS: &[u16] = &[50, 67, 75, 90, 100, 110, 125, 150, 175, 200, 250, 300];
const DEFAULT_ZOOM: u16 = 100;

#[derive(Debug, Clone)]
pub enum Msg {
    Scrolled(Viewport),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Rendered {
        generation: u64,
        page: usize,
        result: Result<RenderedPage, String>,
    },
}

#[derive(Debug, Clone)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct RenderedPage {
    pub handle: Handle,
    pub width: u32,
    pub height: u32,
}

pub struct PdfViewer {
    pub id: FileId,
    pub path: PathBuf,
    data: Arc<Vec<u8>>,
    /// Tamanho de cada pagina em pontos (ja com a rotacao aplicada).
    pages: Vec<(f32, f32)>,
    zoom: u16,
    generation: u64,
    rendered: HashMap<usize, RenderedPage>,
    in_flight: HashSet<usize>,
    failed: HashMap<usize, String>,
    scroll_offset: f32,
    viewport_height: f32,
    scroll_id: scrollable::Id,
}

impl PdfViewer {
    pub fn open(id: FileId, path: PathBuf) -> Result<Self, String> {
        let meta = fs::metadata(&path).map_err(|err| {
            trf(
                "Não foi possível abrir {path}: {err}",
                &[("path", &path.display()), ("err", &err)],
            )
        })?;
        if meta.len() > MAX_PDF_BYTES {
            return Err(trf(
                "PDF muito grande ({size} MiB; limite de {limit} MiB)",
                &[
                    (
                        "size",
                        &format!("{:.1}", meta.len() as f64 / (1024.0 * 1024.0)),
                    ),
                    ("limit", &(MAX_PDF_BYTES / (1024 * 1024))),
                ],
            ));
        }
        let data = fs::read(&path).map_err(|err| {
            trf(
                "Erro ao ler {path}: {err}",
                &[("path", &path.display()), ("err", &err)],
            )
        })?;
        let data = Arc::new(data);
        let pages = page_sizes(&data).map_err(|err| format!("{err}: {}", path.display()))?;
        Ok(Self {
            id,
            path,
            data,
            pages,
            zoom: DEFAULT_ZOOM,
            generation: 0,
            rendered: HashMap::new(),
            in_flight: HashSet::new(),
            failed: HashMap::new(),
            scroll_offset: 0.0,
            viewport_height: 900.0,
            scroll_id: scrollable::Id::unique(),
        })
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    /// Pede as primeiras paginas logo ao abrir.
    pub fn start(&mut self) -> Task<Msg> {
        self.request_visible()
    }

    pub fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Scrolled(viewport) => {
                self.scroll_offset = viewport.absolute_offset().y;
                self.viewport_height = viewport.bounds().height.max(1.0);
                self.request_visible()
            }
            Msg::ZoomIn => self.set_zoom(next_zoom(self.zoom, true)),
            Msg::ZoomOut => self.set_zoom(next_zoom(self.zoom, false)),
            Msg::ZoomReset => self.set_zoom(DEFAULT_ZOOM),
            Msg::Rendered {
                generation,
                page,
                result,
            } => {
                if generation != self.generation {
                    return Task::none();
                }
                self.in_flight.remove(&page);
                match result {
                    Ok(rendered) => {
                        self.rendered.insert(page, rendered);
                    }
                    Err(err) => {
                        self.failed.insert(page, err);
                    }
                }
                self.request_visible()
            }
        }
    }

    fn set_zoom(&mut self, zoom: u16) -> Task<Msg> {
        if zoom == self.zoom {
            return Task::none();
        }
        // Mantem a mesma posicao relativa no documento.
        let total = self.total_height();
        let ratio = if total > 0.0 {
            self.scroll_offset / total
        } else {
            0.0
        };
        self.zoom = zoom;
        self.generation += 1;
        self.rendered.clear();
        self.in_flight.clear();
        self.failed.clear();
        self.scroll_offset = ratio * self.total_height();
        let scroll = scrollable::scroll_to(
            self.scroll_id.clone(),
            scrollable::AbsoluteOffset {
                x: 0.0,
                y: self.scroll_offset,
            },
        );
        Task::batch([scroll, self.request_visible()])
    }

    fn scale(&self) -> f32 {
        f32::from(self.zoom) / 100.0 * POINTS_TO_PX
    }

    /// Tamanho exibido de uma pagina, em pixels logicos.
    fn display_size(&self, page: usize) -> (f32, f32) {
        let (w, h) = self.pages[page];
        let scale = self.scale();
        (w * scale, h * scale)
    }

    fn total_height(&self) -> f32 {
        (0..self.pages.len())
            .map(|i| self.display_size(i).1 + PAGE_GAP)
            .sum::<f32>()
            + PAGE_GAP
    }

    /// Paginas que cruzam a area visivel.
    fn visible_range(&self) -> (usize, usize) {
        visible_pages(
            &self
                .pages
                .iter()
                .enumerate()
                .map(|(i, _)| self.display_size(i).1)
                .collect::<Vec<_>>(),
            self.scroll_offset,
            self.viewport_height,
        )
    }

    /// Pagina "atual": a que ocupa o meio da area visivel.
    fn current_page(&self) -> usize {
        let middle = self.scroll_offset + self.viewport_height / 2.0;
        let mut y = PAGE_GAP;
        for i in 0..self.pages.len() {
            let h = self.display_size(i).1;
            if middle < y + h + PAGE_GAP {
                return i;
            }
            y += h + PAGE_GAP;
        }
        self.pages.len().saturating_sub(1)
    }

    fn request_visible(&mut self) -> Task<Msg> {
        if self.pages.is_empty() {
            return Task::none();
        }
        let (first, last) = self.visible_range();
        let first = first.saturating_sub(PREFETCH_PAGES);
        let last = (last + PREFETCH_PAGES).min(self.pages.len() - 1);

        // Libera as paginas longe da tela.
        let keep_from = first.saturating_sub(KEEP_PAGES);
        let keep_to = last + KEEP_PAGES;
        self.rendered.retain(|&p, _| p >= keep_from && p <= keep_to);

        let mut tasks = Vec::new();
        for page in first..=last {
            if self.rendered.contains_key(&page)
                || self.in_flight.contains(&page)
                || self.failed.contains_key(&page)
            {
                continue;
            }
            self.in_flight.insert(page);
            let data = self.data.clone();
            let scale = self.scale();
            let generation = self.generation;
            tasks.push(Task::perform(
                crate::git_panel::run_blocking(move || render_page(&data, page, scale)),
                move |result| Msg::Rendered {
                    generation,
                    page,
                    result: result
                        .unwrap_or_else(|| Err(tr("Falha ao renderizar a página").to_string())),
                },
            ));
        }
        Task::batch(tasks)
    }

    /// `pane_width` e a largura da area da aba, usada para centralizar as paginas.
    pub fn view(&self, tokens: ThemeTokens, pane_width: f32) -> Element<'_, Msg> {
        let total = self.pages.len();
        let page_label = if total == 0 {
            tr("Sem páginas").to_string()
        } else {
            trf(
                "Página {page} de {total}",
                &[("page", &(self.current_page() + 1)), ("total", &total)],
            )
        };
        let toolbar = row![
            icons::icon(Icon::FileText, 14.0, tokens.text_muted),
            text(self.file_name())
                .size(12.5)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
                .wrapping(Wrapping::None),
            text(tr("Somente leitura"))
                .size(12.0)
                .color(tokens.text_muted)
                .wrapping(Wrapping::None),
            horizontal_space(),
            text(page_label)
                .size(12.0)
                .color(tokens.text_secondary)
                .wrapping(Wrapping::None),
            Space::with_width(8),
            button(icons::icon(Icon::Minus, 13.0, tokens.text_muted))
                .padding([5, 6])
                .style(theme::icon_ghost_button)
                .on_press_maybe((self.zoom > ZOOM_STEPS[0]).then_some(Msg::ZoomOut)),
            button(
                text(format!("{}%", self.zoom))
                    .size(12.0)
                    .color(tokens.text_secondary)
                    .wrapping(Wrapping::None)
            )
            .padding([4, 6])
            .style(theme::icon_ghost_button)
            .on_press(Msg::ZoomReset),
            button(icons::icon(Icon::Plus, 13.0, tokens.text_muted))
                .padding([5, 6])
                .style(theme::icon_ghost_button)
                .on_press_maybe(
                    (self.zoom < *ZOOM_STEPS.last().unwrap_or(&DEFAULT_ZOOM))
                        .then_some(Msg::ZoomIn)
                ),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([6, 14]);

        // A rolagem horizontal exige largura fixa: a coluna ocupa a largura visivel ou a da
        // maior pagina (com zoom alto), e centraliza as paginas.
        let widest = (0..total)
            .map(|i| self.display_size(i).0)
            .fold(0.0_f32, f32::max)
            + 2.0 * PAGE_GAP
            + 2.0;
        let scroller = {
            let size = iced::Size::new((pane_width - 14.0).max(0.0), 0.0);
            let mut pages = Column::new()
                .spacing(PAGE_GAP)
                .padding(PAGE_GAP)
                .align_x(Alignment::Center)
                .width(Length::Fixed(size.width.max(widest)));
            for i in 0..total {
                let (w, h) = self.display_size(i);
                let body: Element<'_, Msg> = if let Some(rendered) = self.rendered.get(&i) {
                    image_widget(rendered.handle.clone())
                        .width(w)
                        .height(h)
                        .into()
                } else {
                    let label = match self.failed.get(&i) {
                        Some(err) => err.clone(),
                        None => trf("Carregando página {page}…", &[("page", &(i + 1))]),
                    };
                    container(text(label).size(12.0).color(tokens.text_muted))
                        .width(w)
                        .height(h)
                        .center_x(w)
                        .center_y(h)
                        .into()
                };
                pages = pages.push(
                    container(body)
                        .style(theme::settings_preview_box)
                        .padding(1),
                );
            }
            scroll_view(pages)
                .id(self.scroll_id.clone())
                .direction(scrollable::Direction::Both {
                    vertical: scrollable::Scrollbar::default(),
                    horizontal: scrollable::Scrollbar::default(),
                })
                .on_scroll(Msg::Scrolled)
                .width(Length::Fill)
                .height(Length::Fill)
        };

        column![
            toolbar,
            iced::widget::horizontal_rule(1).style(theme::subtle_rule),
            scroller
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

/// Se o caminho parece um PDF (pela extensao).
pub fn is_pdf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

fn next_zoom(current: u16, up: bool) -> u16 {
    if up {
        ZOOM_STEPS
            .iter()
            .copied()
            .find(|z| *z > current)
            .unwrap_or(current)
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|z| *z < current)
            .unwrap_or(current)
    }
}

/// Primeira e ultima pagina que cruzam `[offset, offset + height)`, dadas as alturas exibidas.
fn visible_pages(heights: &[f32], offset: f32, height: f32) -> (usize, usize) {
    if heights.is_empty() {
        return (0, 0);
    }
    let bottom = offset + height;
    let mut y = PAGE_GAP;
    let mut first = None;
    let mut last = 0;
    for (i, h) in heights.iter().enumerate() {
        let (top, end) = (y, y + h);
        if end >= offset && top <= bottom {
            first.get_or_insert(i);
            last = i;
        } else if top > bottom {
            break;
        }
        y = end + PAGE_GAP;
    }
    match first {
        Some(first) => (first, last),
        None => {
            let last_page = heights.len() - 1;
            (last_page, last_page)
        }
    }
}

fn page_sizes(data: &Arc<Vec<u8>>) -> Result<Vec<(f32, f32)>, String> {
    let pdf = hayro::hayro_syntax::Pdf::new(data.clone()).map_err(|err| match err {
        hayro::hayro_syntax::LoadPdfError::Decryption(_) => {
            tr("PDF protegido por senha não é suportado").to_string()
        }
        hayro::hayro_syntax::LoadPdfError::Invalid => tr("PDF inválido").to_string(),
    })?;
    Ok(pdf
        .pages()
        .iter()
        .map(|page| page.render_dimensions())
        .collect())
}

/// Renderiza uma pagina em RGBA. Roda fora da thread da interface.
fn render_page(data: &Arc<Vec<u8>>, page: usize, scale: f32) -> Result<RenderedPage, String> {
    let pdf =
        hayro::hayro_syntax::Pdf::new(data.clone()).map_err(|_| tr("PDF inválido").to_string())?;
    let pages = pdf.pages();
    let page_ref = pages
        .get(page)
        .ok_or_else(|| tr("Página não encontrada").to_string())?;
    let (w, h) = page_ref.render_dimensions();
    // Limita o tamanho do bitmap mantendo a proporcao.
    let largest = (w.max(h) * scale).max(1.0);
    let scale = if largest > MAX_RENDER_SIDE {
        scale * MAX_RENDER_SIDE / largest
    } else {
        scale
    };
    let settings = hayro::PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
    };
    let cache = hayro::RenderCache::new();
    let pixmap = hayro::render(
        page_ref,
        &cache,
        &hayro::hayro_interpret::InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &settings,
    );
    let (pw, ph) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    if pw == 0 || ph == 0 {
        return Err(tr("Página vazia").to_string());
    }
    let rgba = pixmap.take_rgba8(hayro::vello_cpu::peniko::ImageAlphaType::Alpha);
    Ok(RenderedPage {
        handle: Handle::from_rgba(pw, ph, rgba),
        width: pw,
        height: ph,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PDF minimo de duas paginas (A4 e paisagem), com os offsets do xref calculados.
    fn sample_pdf() -> Vec<u8> {
        let content = "0 0 1 rg 100 100 200 200 re f";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 5 0 R >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 842 595] /Contents 5 0 R >>".to_string(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn reads_page_sizes_and_renders_on_demand() {
        let data = Arc::new(sample_pdf());
        let sizes = page_sizes(&data).expect("pdf valido");
        assert_eq!(sizes, vec![(595.0, 842.0), (842.0, 595.0)]);
        let page = render_page(&data, 0, 0.5).expect("renderiza");
        assert_eq!((page.width, page.height), (297, 421));
        assert!(render_page(&data, 5, 1.0).is_err());
    }

    #[test]
    fn rejects_invalid_pdf() {
        let data = Arc::new(b"isto nao e um pdf".to_vec());
        assert!(page_sizes(&data).is_err());
    }

    #[test]
    fn visible_pages_follow_scroll() {
        let heights = [1000.0, 1000.0, 1000.0, 1000.0];
        assert_eq!(visible_pages(&heights, 0.0, 800.0), (0, 0));
        assert_eq!(visible_pages(&heights, 900.0, 800.0), (0, 1));
        assert_eq!(visible_pages(&heights, 2100.0, 500.0), (2, 2));
        assert_eq!(visible_pages(&heights, 99_999.0, 500.0), (3, 3));
    }

    #[test]
    fn zoom_steps_clamp_at_the_ends() {
        assert_eq!(next_zoom(100, true), 110);
        assert_eq!(next_zoom(100, false), 90);
        assert_eq!(next_zoom(300, true), 300);
        assert_eq!(next_zoom(50, false), 50);
        assert!(is_pdf_path(Path::new("/tmp/Relatorio.PDF")));
        assert!(!is_pdf_path(Path::new("/tmp/notas.md")));
    }
}
