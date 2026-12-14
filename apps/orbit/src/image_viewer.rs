//! Visualizador de imagens numa aba de arquivo (PNG, JPEG, WebP): somente leitura, com
//! "Ajustar" (cabe no painel, sem ampliar) e zoom em passos com rolagem nos dois sentidos.

use std::path::{Path, PathBuf};

use iced::widget::image::Handle;
use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, image as image_widget, row,
    scrollable, text, Space,
};
use iced::{Alignment, ContentFit, Element, Length};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::tabs::FileId;
use crate::theme::{self, ThemeTokens};

/// Maior imagem aceita.
const MAX_IMAGE_BYTES: u64 = 50 * 1024 * 1024;
const ZOOM_STEPS: &[u16] = &[10, 25, 50, 75, 100, 150, 200, 300, 400];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    Fit,
    ZoomIn,
    ZoomOut,
    ActualSize,
}

/// `None` = ajustar ao painel; `Some(p)` = p% do tamanho real.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zoom {
    Fit,
    Percent(u16),
}

pub struct ImageViewer {
    pub id: FileId,
    pub path: PathBuf,
    handle: Handle,
    width: u32,
    height: u32,
    bytes: u64,
    zoom: Zoom,
}

/// Extensões que o visualizador abre (as que o decodificador do app suporta).
pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp"))
}

impl ImageViewer {
    pub fn open(id: FileId, path: PathBuf) -> Result<Self, String> {
        let name = file_name_of(&path);
        let meta = std::fs::metadata(&path).map_err(|e| {
            trf(
                "Não foi possível abrir {name}: {err}",
                &[("name", &name), ("err", &e)],
            )
        })?;
        if meta.len() > MAX_IMAGE_BYTES {
            return Err(trf(
                "{name} tem {size} e passa do limite de {limit} para o visualizador",
                &[
                    ("name", &name),
                    ("size", &format_bytes(meta.len())),
                    ("limit", &format_bytes(MAX_IMAGE_BYTES)),
                ],
            ));
        }
        let data = std::fs::read(&path).map_err(|e| {
            trf(
                "Não foi possível abrir {name}: {err}",
                &[("name", &name), ("err", &e)],
            )
        })?;
        let (width, height) = image_dimensions(&data).ok_or_else(|| {
            trf(
                "{name} não é uma imagem PNG, JPEG ou WebP válida",
                &[("name", &name)],
            )
        })?;
        Ok(Self {
            id,
            path,
            handle: Handle::from_bytes(data),
            width,
            height,
            bytes: meta.len(),
            zoom: Zoom::Fit,
        })
    }

    pub fn file_name(&self) -> String {
        file_name_of(&self.path)
    }

    pub fn update(&mut self, msg: Msg) {
        self.zoom = next_zoom(self.zoom, msg);
    }

    pub fn view(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let zoom_label = match self.zoom {
            Zoom::Fit => "100%".to_string(),
            Zoom::Percent(p) => format!("{p}%"),
        };
        let fit_active = self.zoom == Zoom::Fit;
        let toolbar = row![
            icons::icon(Icon::Image, 14.0, tokens.text_muted),
            text(self.file_name())
                .size(12.5)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
                .wrapping(Wrapping::None),
            text(format!(
                "{} × {} px · {}",
                self.width,
                self.height,
                format_bytes(self.bytes)
            ))
            .size(12.0)
            .color(tokens.text_muted)
            .wrapping(Wrapping::None),
            horizontal_space(),
            button(
                text(tr("Ajustar"))
                    .size(12.0)
                    .color(if fit_active {
                        tokens.accent
                    } else {
                        tokens.text_secondary
                    })
                    .wrapping(Wrapping::None)
            )
            .padding([4, 8])
            .style(theme::icon_ghost_button)
            .on_press(Msg::Fit),
            Space::with_width(4),
            button(icons::icon(Icon::Minus, 13.0, tokens.text_muted))
                .padding([5, 6])
                .style(theme::icon_ghost_button)
                .on_press_maybe(
                    (next_zoom(self.zoom, Msg::ZoomOut) != self.zoom).then_some(Msg::ZoomOut)
                ),
            button(
                text(zoom_label)
                    .size(12.0)
                    .color(tokens.text_secondary)
                    .wrapping(Wrapping::None)
            )
            .padding([4, 6])
            .style(theme::icon_ghost_button)
            .on_press(Msg::ActualSize),
            button(icons::icon(Icon::Plus, 13.0, tokens.text_muted))
                .padding([5, 6])
                .style(theme::icon_ghost_button)
                .on_press_maybe(
                    (next_zoom(self.zoom, Msg::ZoomIn) != self.zoom).then_some(Msg::ZoomIn)
                ),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([6, 14]);

        let body: Element<'_, Msg> = match self.zoom {
            Zoom::Fit => container(
                image_widget(self.handle.clone())
                    .content_fit(ContentFit::ScaleDown)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .padding(16)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into(),
            Zoom::Percent(p) => {
                let scale = f32::from(p) / 100.0;
                let w = (self.width as f32 * scale).max(1.0);
                let h = (self.height as f32 * scale).max(1.0);
                scrollable(
                    container(
                        image_widget(self.handle.clone())
                            .content_fit(ContentFit::Fill)
                            .width(Length::Fixed(w))
                            .height(Length::Fixed(h)),
                    )
                    .padding(16),
                )
                .direction(scrollable::Direction::Both {
                    vertical: scrollable::Scrollbar::default(),
                    horizontal: scrollable::Scrollbar::default(),
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::subtle_scrollbar)
                .into()
            }
        };

        column![
            toolbar,
            horizontal_rule(1).style(theme::hairline_rule),
            body
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Largura e altura lidas só do cabeçalho (sem decodificar a imagem inteira).
fn image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    image::io::Reader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
        .filter(|(w, h)| *w > 0 && *h > 0)
}

pub fn next_zoom(current: Zoom, msg: Msg) -> Zoom {
    let first = ZOOM_STEPS[0];
    let last = ZOOM_STEPS[ZOOM_STEPS.len() - 1];
    match msg {
        Msg::Fit => Zoom::Fit,
        Msg::ActualSize => Zoom::Percent(100),
        Msg::ZoomIn => match current {
            Zoom::Fit => Zoom::Percent(100),
            Zoom::Percent(p) => {
                Zoom::Percent(ZOOM_STEPS.iter().copied().find(|s| *s > p).unwrap_or(last))
            }
        },
        Msg::ZoomOut => match current {
            Zoom::Fit => Zoom::Percent(50),
            Zoom::Percent(p) => Zoom::Percent(
                ZOOM_STEPS
                    .iter()
                    .rev()
                    .copied()
                    .find(|s| *s < p)
                    .unwrap_or(first),
            ),
        },
    }
}

fn format_bytes(n: u64) -> String {
    const KB: f64 = 1024.0;
    let n = n as f64;
    if n < KB {
        format!("{n:.0} B")
    } else if n < KB * KB {
        format!("{:.0} KB", n / KB)
    } else {
        format!("{:.1} MB", n / KB / KB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([40, 90, 200, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut out),
                image::ImageOutputFormat::Png,
            )
            .unwrap();
        out
    }

    #[test]
    fn detects_supported_extensions() {
        assert!(is_image_path(Path::new("a/b/Foto.PNG")));
        assert!(is_image_path(Path::new("x.jpeg")));
        assert!(is_image_path(Path::new("x.webp")));
        assert!(!is_image_path(Path::new("x.svg")));
        assert!(!is_image_path(Path::new("png")));
    }

    #[test]
    fn opens_png_and_rejects_non_images() {
        let dir = std::env::temp_dir().join(format!("orbit-img-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("a.png");
        std::fs::write(&good, tiny_png(7, 3)).unwrap();
        let viewer = ImageViewer::open(uuid::Uuid::new_v4(), good).unwrap();
        assert_eq!((viewer.width, viewer.height), (7, 3));
        assert_eq!(viewer.file_name(), "a.png");

        let bad = dir.join("b.png");
        std::fs::write(&bad, b"nao sou imagem").unwrap();
        let err = ImageViewer::open(uuid::Uuid::new_v4(), bad).err().unwrap();
        assert!(err.contains("não é uma imagem"));
        assert!(ImageViewer::open(uuid::Uuid::new_v4(), dir.join("nada.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zoom_steps() {
        assert_eq!(next_zoom(Zoom::Fit, Msg::ZoomIn), Zoom::Percent(100));
        assert_eq!(
            next_zoom(Zoom::Percent(100), Msg::ZoomIn),
            Zoom::Percent(150)
        );
        assert_eq!(
            next_zoom(Zoom::Percent(400), Msg::ZoomIn),
            Zoom::Percent(400)
        );
        assert_eq!(
            next_zoom(Zoom::Percent(100), Msg::ZoomOut),
            Zoom::Percent(75)
        );
        assert_eq!(
            next_zoom(Zoom::Percent(10), Msg::ZoomOut),
            Zoom::Percent(10)
        );
        assert_eq!(
            next_zoom(Zoom::Percent(30), Msg::ZoomOut),
            Zoom::Percent(25)
        );
        assert_eq!(next_zoom(Zoom::Percent(250), Msg::Fit), Zoom::Fit);
        assert_eq!(next_zoom(Zoom::Fit, Msg::ActualSize), Zoom::Percent(100));
        assert_eq!(format_bytes(2048), "2 KB");
    }
}
