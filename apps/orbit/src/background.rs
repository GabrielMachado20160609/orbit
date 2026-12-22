use std::io::Cursor;
use std::path::{Path, PathBuf};

use iced::advanced::image as core_image;
use iced::advanced::image::Renderer as ImageRenderer;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::Tree;
use iced::advanced::{Renderer as _, Widget};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, slider, text,
};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Rectangle, Renderer, Size, Theme,
};
use image::imageops::{self, FilterType};
use orbit_core::{
    assess_background_contrast, average_rgba_color, compute_background_rects,
    compute_target_decode_size, should_redecode_for_resize, BackgroundContrastAssessment,
    BackgroundFitMode, BackgroundImageConfig, BackgroundScope, HexColor, ALL_BACKGROUND_FIT_MODES,
    ALL_BACKGROUND_SCOPES, MAX_BACKGROUND_BLUR,
};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Maximum allowed source image file size (64 MiB) to guard against OOM on malformed inputs.
const MAX_IMAGE_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum logical dimension when pre-blurring so Gaussian blur remains fast in background threads.
const BLUR_FAST_MAX_DIM: u32 = 960;

/// Messages emitted by the Settings > Aparência > Imagem de fundo subsection and async decoder.
#[derive(Debug, Clone)]
pub enum BackgroundImageMessage {
    ToggleSection,
    PickFile,
    FilePicked(Option<PathBuf>),
    RemoveImage,
    SelectMode(BackgroundFitMode),
    SelectScope(BackgroundScope),
    OpacityChanged(f32),
    OverlayChanged(f32),
    BlurChanged(f32),
    BlurReleased,
    AdjustContrast,
    /// Cria um tema com as cores da imagem de fundo atual.
    ThemeFromImage,
    /// Abre o seletor para criar um tema a partir de outra imagem.
    PickThemeImage,
    ThemeImagePicked(Option<PathBuf>),
    ThemeFromImageBuilt(Result<orbit_core::ThemeFile, String>),
    ImageDecoded {
        generation: u64,
        request: BackgroundDecodeRequest,
        result: Result<DecodedBackground, String>,
    },
}

/// Parameters identifying a background decode request.
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundDecodeRequest {
    pub path: PathBuf,
    pub viewport: (u32, u32),
    pub mode: BackgroundFitMode,
    pub blur: f32,
}

/// GPU-ready decoded background image cached across frames (never re-decoded per frame).
#[derive(Debug, Clone)]
pub struct DecodedBackground {
    pub handle: core_image::Handle,
    /// Logical image dimensions in pixels used for fit-mode rectangle math.
    pub layout_width: u32,
    pub layout_height: u32,
    /// Original source image dimensions before viewport scaling.
    pub original_width: u32,
    pub original_height: u32,
    /// Mean color of the decoded image (with alpha composited over theme bg).
    pub average_color: HexColor,
    /// Viewport dimensions used when resizing this cached texture.
    pub viewport_used: (u32, u32),
}

/// Active cached background state bound to the request that produced it.
#[derive(Debug, Clone)]
struct LoadedBackground {
    path: PathBuf,
    blur: f32,
    decoded: DecodedBackground,
}

/// Runtime state for background image decoding, caching, and Settings UI disclosure.
pub struct BackgroundImageState {
    section_open: bool,
    generation: u64,
    loading: bool,
    loaded: Option<LoadedBackground>,
    error: Option<String>,
    window_size: (u32, u32),
}

impl Default for BackgroundImageState {
    fn default() -> Self {
        Self::new()
    }
}

impl BackgroundImageState {
    pub fn new() -> Self {
        Self {
            section_open: false,
            generation: 0,
            loading: false,
            loaded: None,
            error: None,
            window_size: (1280, 800),
        }
    }

    #[cfg(test)]
    pub fn is_section_open(&self) -> bool {
        self.section_open
    }

    pub fn toggle_section(&mut self) {
        self.section_open = !self.section_open;
    }

    /// Update tracked window dimensions and return `true` if the cached image should re-decode.
    pub fn record_window_resize(&mut self, size: Size, config: &BackgroundImageConfig) -> bool {
        let new_w = size.width.round().clamp(1.0, 16_384.0) as u32;
        let new_h = size.height.round().clamp(1.0, 16_384.0) as u32;
        self.window_size = (new_w, new_h);

        let Some(loaded) = &self.loaded else {
            return false;
        };
        if !config.is_enabled() {
            return false;
        }
        if !should_redecode_for_resize(loaded.decoded.viewport_used, self.window_size, config.mode)
        {
            return false;
        }
        // Only re-decode if the newly computed target size actually differs from what we cached.
        let desired = compute_target_decode_size(
            loaded.decoded.original_width,
            loaded.decoded.original_height,
            new_w,
            new_h,
            config.mode,
        );
        desired != (loaded.decoded.layout_width, loaded.decoded.layout_height)
    }

    /// Check whether changing fit mode requires re-decoding at a different cached resolution.
    pub fn needs_redecode_for_mode(&self, mode: BackgroundFitMode) -> bool {
        let Some(loaded) = &self.loaded else {
            return false;
        };
        let desired = compute_target_decode_size(
            loaded.decoded.original_width,
            loaded.decoded.original_height,
            self.window_size.0,
            self.window_size.1,
            mode,
        );
        desired != (loaded.decoded.layout_width, loaded.decoded.layout_height)
    }

    /// Check whether changing blur radius requires re-decoding the cached texture.
    pub fn needs_redecode_for_blur(&self, blur: f32) -> bool {
        let target = BackgroundImageConfig::clamp_blur(blur);
        match &self.loaded {
            Some(loaded) => (loaded.blur - target).abs() >= 0.25,
            None => true,
        }
    }

    /// Check whether a configuration reloaded from disk needs an image decode the cache cannot serve.
    pub fn needs_redecode_after_reload(
        &self,
        previous: &BackgroundImageConfig,
        next: &BackgroundImageConfig,
    ) -> bool {
        let Some(path) = next.normalized_path() else {
            return false;
        };
        if previous.normalized_path() != Some(path) {
            return true;
        }
        (previous.mode != next.mode && self.needs_redecode_for_mode(next.mode))
            || ((previous.blur - next.blur).abs() >= 0.01
                && self.needs_redecode_for_blur(next.blur))
    }

    /// Advance the decode generation counter and mark loading active.
    pub fn begin_decode(
        &mut self,
        config: &BackgroundImageConfig,
    ) -> Option<(u64, BackgroundDecodeRequest)> {
        let path = config.normalized_path()?.to_path_buf();
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        self.error = None;
        Some((
            self.generation,
            BackgroundDecodeRequest {
                path,
                viewport: self.window_size,
                mode: config.mode,
                blur: BackgroundImageConfig::clamp_blur(config.blur),
            },
        ))
    }

    /// Clear loaded texture and error state (solid theme background restored).
    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = false;
        self.loaded = None;
        self.error = None;
    }

    /// Apply an asynchronous decode result if it matches the latest generation.
    ///
    /// Returns `true` if state changed (so callers can refresh theme tokens and terminal caches).
    pub fn finish_decode(
        &mut self,
        generation: u64,
        request: BackgroundDecodeRequest,
        result: Result<DecodedBackground, String>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.loading = false;
        match result {
            Ok(decoded) => {
                self.error = None;
                self.loaded = Some(LoadedBackground {
                    path: request.path,
                    blur: request.blur,
                    decoded,
                });
            }
            Err(err) => {
                self.loaded = None;
                self.error = Some(err);
            }
        }
        true
    }

    /// Returns `true` when a decoded background texture is ready for the active config.
    pub fn has_active_image(&self, config: &BackgroundImageConfig) -> bool {
        self.active_decoded(config).is_some()
    }

    /// Return the active decoded texture if it matches the currently configured image path.
    pub fn active_decoded(&self, config: &BackgroundImageConfig) -> Option<&DecodedBackground> {
        let path = config.normalized_path()?;
        let loaded = self.loaded.as_ref()?;
        if loaded.path == path {
            Some(&loaded.decoded)
        } else {
            None
        }
    }

    /// Evaluate terminal text legibility against the decoded image average color + overlay.
    pub fn contrast_assessment(
        &self,
        config: &BackgroundImageConfig,
        tokens: &ThemeTokens,
    ) -> Option<BackgroundContrastAssessment> {
        let decoded = self.active_decoded(config)?;
        let term_fg = HexColor::rgb(
            tokens.terminal_palette.default_fg.r,
            tokens.terminal_palette.default_fg.g,
            tokens.terminal_palette.default_fg.b,
        );
        let theme_bg = HexColor::rgb(
            tokens.terminal_palette.default_bg.r,
            tokens.terminal_palette.default_bg.g,
            tokens.terminal_palette.default_bg.b,
        );
        Some(assess_background_contrast(
            term_fg,
            theme_bg,
            decoded.average_color,
            config.opacity,
            config.overlay,
        ))
    }

    /// Build a reusable background image widget for the terminal pane or entire window.
    pub fn view_background<'a, Message: 'a>(
        &self,
        config: &BackgroundImageConfig,
        base_color: Color,
    ) -> Option<Element<'a, Message>> {
        let decoded = self.active_decoded(config)?;
        Some(
            BackgroundImageWidget::new(
                decoded.handle.clone(),
                Size::new(decoded.layout_width as f32, decoded.layout_height as f32),
                config.mode,
                config.opacity,
                config.overlay,
                base_color,
            )
            .into(),
        )
    }

    /// Render the collapsible "Imagem de fundo" subsection inside Settings > Aparência.
    pub fn view_settings_subsection<'a>(
        &'a self,
        config: &'a BackgroundImageConfig,
        tokens: ThemeTokens,
        narrow: bool,
        density: crate::density::DensityMetrics,
    ) -> Element<'a, BackgroundImageMessage> {
        let is_open = self.section_open;
        let has_path = config.is_enabled();
        let assessment = self.contrast_assessment(config, &tokens);

        // Thumbnail (also the "choose image" button).
        let thumb_inner: Element<'a, BackgroundImageMessage> =
            if let Some(decoded) = self.active_decoded(config) {
                iced::widget::image(decoded.handle.clone())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(iced::ContentFit::Cover)
                    .into()
            } else {
                container(icons::icon(Icon::Image, 14.0, tokens.fg4))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .into()
            };
        let thumb = button(
            container(thumb_inner)
                .width(Length::Fixed(72.0))
                .height(Length::Fixed(46.0))
                .clip(true)
                .style(theme::settings_theme_thumb(
                    tokens.sel,
                    tokens.accent,
                    false,
                    tokens.line,
                )),
        )
        .padding(0)
        .style(theme::bare_button)
        .on_press(BackgroundImageMessage::PickFile);

        let description: String = if self.loading {
            tr("Carregando...").to_string()
        } else if self.error.is_some() {
            tr("Indisponível: usando o fundo sólido do tema.").to_string()
        } else if let Some(path) = config.normalized_path() {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(tr("Ativa"));
            let mut label = truncate_label(file_name, 30);
            if assessment.is_some_and(|a| a.is_low_contrast) {
                label.push_str(" · contraste baixo");
            }
            label
        } else {
            tr("Aparece atrás do terminal com opacidade baixa.").to_string()
        };

        let opacity_pct = (config.opacity * 100.0).round();
        let mut control = row![thumb].spacing(12).align_y(Alignment::Center);
        if has_path {
            control = control.push(
                column![
                    row![
                        text(tr("Opacidade"))
                            .size(12)
                            .font(tokens.font_regular())
                            .color(tokens.text_muted),
                        horizontal_space(),
                        text(format!("{opacity_pct:.0}%"))
                            .size(12)
                            .font(tokens.font_regular())
                            .color(tokens.text_muted),
                    ],
                    slider(
                        0.0..=100.0,
                        opacity_pct,
                        BackgroundImageMessage::OpacityChanged
                    )
                    .step(1.0_f32)
                    .width(Length::Fill)
                    .style(theme::settings_row_slider(tokens.accent)),
                ]
                .spacing(4)
                .width(Length::Fixed(160.0)),
            );
        }

        let main_row = crate::settings_ui::settings_row(
            tr("Arquivo e opacidade"),
            description,
            control.into(),
            narrow,
            density,
            tokens,
        );

        let toggle = button(
            row![
                icons::icon(
                    if is_open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    11.0,
                    tokens.text_muted,
                ),
                text(if is_open {
                    tr("Ocultar ajustes")
                } else {
                    tr("Mais ajustes")
                })
                .size(12)
                .font(tokens.font_regular()),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([4, 8])
        .style(theme::settings_text_action(false))
        .on_press(BackgroundImageMessage::ToggleSection);

        if !is_open {
            return column![main_row, toggle].spacing(2).into();
        }

        // File picker + remove action row
        let file_desc = if let Some(path) = config.normalized_path() {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("imagem");
            if let Some(decoded) = self.active_decoded(config) {
                format!(
                    "{} ({}×{})",
                    truncate_label(name, 30),
                    decoded.original_width,
                    decoded.original_height
                )
            } else {
                truncate_label(name, 36)
            }
        } else {
            tr("PNG, JPG ou WebP — fundo sólido do tema quando vazio").to_string()
        };

        let mut file_row = row![
            text(file_desc)
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            horizontal_space(),
            button(
                row![
                    icons::icon(Icon::FolderOpen, 11.0, tokens.text_primary),
                    text(tr("Escolher imagem..."))
                        .size(11)
                        .font(tokens.font_regular()),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([5, 10])
            .style(theme::secondary_button)
            .on_press(BackgroundImageMessage::PickFile),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if has_path {
            file_row = file_row.push(
                button(
                    row![
                        icons::icon(Icon::Trash, 11.0, tokens.danger),
                        text(tr("Remover imagem"))
                            .size(11)
                            .font(tokens.font_regular()),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::danger_button)
                .on_press(BackgroundImageMessage::RemoveImage),
            );
        }

        let mut body = column![file_row].spacing(10);

        if has_path {
            body = body.push(
                row![
                    text(tr("Gera um tema novo com as cores desta imagem."))
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                    horizontal_space(),
                    button(
                        row![
                            icons::icon(Icon::Image, 11.0, tokens.text_primary),
                            text(tr("Criar tema com estas cores"))
                                .size(11)
                                .font(tokens.font_regular()),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([5, 10])
                    .style(theme::secondary_button)
                    .on_press(BackgroundImageMessage::ThemeFromImage),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }

        // Missing or corrupt file warning (graceful fallback to solid background)
        if let Some(err) = &self.error {
            body = body.push(
                container(
                    row![
                        icons::icon(Icon::Alert, 13.0, tokens.warning),
                        text(trf("Usando fundo sólido: {err}", &[("err", err)]))
                            .size(11)
                            .font(tokens.font_regular())
                            .color(tokens.warning),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                )
                .padding([6, 9])
                .width(Length::Fill)
                .style(theme::status_badge(tokens.warning)),
            );
        }

        // Low-contrast legibility warning with 1-click auto-adjust
        if let Some(assess) = assessment {
            if assess.is_low_contrast {
                let mut warn_row = row![
                    icons::icon(Icon::Alert, 13.0, tokens.warning),
                    text(trf(
                        "Contraste médio {ratio}:1 abaixo de 4.5:1; o texto pode ficar difícil de ler.",
                        &[("ratio", &format!("{:.1}", assess.contrast_ratio))],
                    ))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.warning),
                    horizontal_space(),
                ]
                .spacing(7)
                .align_y(Alignment::Center);

                if assess.recommended_overlay.is_some() {
                    warn_row = warn_row.push(
                        button(
                            text(tr("Ajustar contraste"))
                                .size(11)
                                .font(tokens.font_medium()),
                        )
                        .padding([4, 9])
                        .style(theme::secondary_button)
                        .on_press(BackgroundImageMessage::AdjustContrast),
                    );
                }

                body = body.push(
                    container(warn_row)
                        .padding([6, 9])
                        .width(Length::Fill)
                        .style(theme::status_badge(tokens.warning)),
                );
            }
        }

        // Fit mode + scope selectors
        let mut mode_buttons = row![].spacing(6);
        for &mode in ALL_BACKGROUND_FIT_MODES {
            mode_buttons = mode_buttons.push(
                button(text(mode.label()).size(11).font(tokens.font_regular()))
                    .padding([4, 9])
                    .style(theme::choice_button(config.mode == mode))
                    .on_press(BackgroundImageMessage::SelectMode(mode)),
            );
        }

        let mode_row = row![
            text(tr("Modo"))
                .size(11)
                .font(tokens.font_medium())
                .color(tokens.text_secondary)
                .width(Length::Fixed(78.0)),
            mode_buttons,
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut scope_buttons = row![].spacing(6);
        for &scope in ALL_BACKGROUND_SCOPES {
            scope_buttons = scope_buttons.push(
                button(text(scope.label()).size(11).font(tokens.font_regular()))
                    .padding([4, 9])
                    .style(theme::choice_button(config.scope == scope))
                    .on_press(BackgroundImageMessage::SelectScope(scope)),
            );
        }

        let scope_row = row![
            text(tr("Alcance"))
                .size(11)
                .font(tokens.font_medium())
                .color(tokens.text_secondary)
                .width(Length::Fixed(78.0)),
            scope_buttons,
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        body = body
            .push(horizontal_rule(1).style(theme::subtle_rule))
            .push(mode_row)
            .push(scope_row);

        // Sliders: Overlay (scrim), Blur (opacity lives in the main row)
        let overlay_pct = (config.overlay * 100.0).round();
        let overlay_row = row![
            text("Overlay")
                .size(11)
                .font(tokens.font_medium())
                .color(tokens.text_secondary)
                .width(Length::Fixed(78.0)),
            slider(
                0.0..=100.0,
                overlay_pct,
                BackgroundImageMessage::OverlayChanged
            )
            .step(1.0_f32)
            .width(Length::Fill)
            .style(theme::settings_row_slider(tokens.accent)),
            text(format!("{overlay_pct:.0}%"))
                .size(11)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
                .width(Length::Fixed(42.0)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let blur_px = config.blur.round().clamp(0.0, MAX_BACKGROUND_BLUR);
        let blur_label = if blur_px < 0.5 {
            "Off".to_string()
        } else {
            format!("{blur_px:.0} px")
        };
        let blur_row = row![
            text(tr("Desfoque"))
                .size(11)
                .font(tokens.font_medium())
                .color(tokens.text_secondary)
                .width(Length::Fixed(78.0)),
            slider(
                0.0..=MAX_BACKGROUND_BLUR,
                blur_px,
                BackgroundImageMessage::BlurChanged
            )
            .step(1.0_f32)
            .on_release(BackgroundImageMessage::BlurReleased)
            .width(Length::Fill)
            .style(theme::settings_row_slider(tokens.accent)),
            text(blur_label)
                .size(11)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
                .width(Length::Fixed(42.0)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        body = body
            .push(horizontal_rule(1).style(theme::subtle_rule))
            .push(overlay_row)
            .push(blur_row);

        let mut footer_hint = String::from(tr(
            "Overlay escurece com a cor de fundo do tema para preservar legibilidade.",
        ));
        if let Some(assess) = assessment {
            footer_hint = trf(
                "Contraste médio estimado: {ratio}:1 (mínimo recomendado 4.5:1).",
                &[("ratio", &format!("{:.1}", assess.contrast_ratio))],
            );
        }
        body = body.push(
            text(footer_hint)
                .size(10)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        );

        column![main_row, toggle, container(body).padding([8, 0])]
            .spacing(2)
            .into()
    }
}

/// Custom Iced widget rendering a cached RGBA image behind terminal panes or the full window,
/// clipped to its allocated bounds, with configurable fit mode, opacity, and theme scrim overlay.
pub struct BackgroundImageWidget {
    handle: core_image::Handle,
    image_size: Size,
    mode: BackgroundFitMode,
    opacity: f32,
    overlay: f32,
    base_color: Color,
}

impl BackgroundImageWidget {
    pub fn new(
        handle: core_image::Handle,
        image_size: Size,
        mode: BackgroundFitMode,
        opacity: f32,
        overlay: f32,
        base_color: Color,
    ) -> Self {
        Self {
            handle,
            image_size,
            mode,
            opacity: BackgroundImageConfig::clamp_opacity(opacity),
            overlay: BackgroundImageConfig::clamp_overlay(overlay),
            base_color,
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for BackgroundImageWidget {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: iced::mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }

        // Layer 1: Solid theme background behind image (visible for Contain / Center / opacity < 1).
        renderer.fill_quad(
            Quad {
                bounds,
                border: Border::default(),
                shadow: Default::default(),
            },
            Background::Color(self.base_color),
        );

        // Layer 2: Cached image clipped to container bounds.
        if self.opacity > 0.001 {
            let rects = compute_background_rects(
                bounds.width,
                bounds.height,
                self.image_size.width,
                self.image_size.height,
                self.mode,
            );
            if !rects.is_empty() {
                renderer.with_layer(bounds, |renderer| {
                    for rect in rects {
                        let draw_bounds = Rectangle {
                            x: bounds.x + rect.x,
                            y: bounds.y + rect.y,
                            width: rect.width,
                            height: rect.height,
                        };
                        renderer.draw_image(
                            core_image::Image::new(self.handle.clone())
                                .filter_method(core_image::FilterMethod::Linear)
                                .opacity(self.opacity)
                                .snap(true),
                            draw_bounds,
                        );
                    }
                });
            }
        }

        // Layer 3: Theme-colored scrim overlay on its own layer so it always renders ABOVE the
        // image pass in both iced_wgpu and iced_tiny_skia.
        if self.overlay > 0.001 {
            let scrim = Color::from_rgba(
                self.base_color.r,
                self.base_color.g,
                self.base_color.b,
                self.overlay,
            );
            renderer.with_layer(bounds, |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border::default(),
                        shadow: Default::default(),
                    },
                    Background::Color(scrim),
                );
            });
        }
    }
}

impl<'a, Message: 'a> From<BackgroundImageWidget> for Element<'a, Message, Theme, Renderer> {
    fn from(widget: BackgroundImageWidget) -> Self {
        Element::new(widget)
    }
}

/// Decode, resize, optionally blur, and analyze a background image on a worker thread.
pub async fn decode_background_image_async(
    generation: u64,
    request: BackgroundDecodeRequest,
    fallback_bg: HexColor,
) -> BackgroundImageMessage {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    let req_clone = request.clone();
    std::thread::spawn(move || {
        let result = decode_background_image(
            &req_clone.path,
            req_clone.viewport,
            req_clone.mode,
            req_clone.blur,
            fallback_bg,
        );
        let _ = tx.send(result);
    });
    let result = rx
        .await
        .unwrap_or_else(|_| Err(tr("Falha interna ao decodificar imagem.").to_string()));
    BackgroundImageMessage::ImageDecoded {
        generation,
        request,
        result,
    }
}

/// Synchronous background image decoder (PNG / JPEG / WebP) executed off the UI thread.
pub fn decode_background_image(
    path: &Path,
    viewport: (u32, u32),
    mode: BackgroundFitMode,
    blur: f32,
    fallback_bg: HexColor,
) -> Result<DecodedBackground, String> {
    let meta = std::fs::metadata(path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => tr("Arquivo de imagem não encontrado.").to_string(),
        std::io::ErrorKind::PermissionDenied => tr("Sem permissão para ler a imagem.").to_string(),
        _ => trf("Não foi possível acessar a imagem: {err}", &[("err", &err)]),
    })?;

    if !meta.is_file() {
        return Err(tr("O caminho selecionado não é um arquivo válido.").to_string());
    }
    if meta.len() == 0 {
        return Err(tr("O arquivo de imagem está vazio.").to_string());
    }
    if meta.len() > MAX_IMAGE_FILE_BYTES {
        return Err(tr("Imagem muito grande (limite de 64 MB).").to_string());
    }

    let bytes = std::fs::read(path)
        .map_err(|err| trf("Erro ao ler arquivo de imagem: {err}", &[("err", &err)]))?;
    decode_background_image_bytes(&bytes, viewport, mode, blur, fallback_bg)
}

/// Decode image bytes (PNG, JPEG, WebP), resize to target cache dimensions, apply optional blur,
/// compute mean color, and return a reusable `Handle::from_rgba`.
pub fn decode_background_image_bytes(
    bytes: &[u8],
    viewport: (u32, u32),
    mode: BackgroundFitMode,
    blur: f32,
    fallback_bg: HexColor,
) -> Result<DecodedBackground, String> {
    let reader = image::io::Reader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| trf("Formato de imagem inválido: {err}", &[("err", &err)]))?;

    let decoded = reader.decode().map_err(|_| {
        tr("Imagem corrompida ou formato não suportado (use PNG, JPG ou WebP).").to_string()
    })?;

    let original_width = decoded.width();
    let original_height = decoded.height();
    if original_width == 0 || original_height == 0 {
        return Err(tr("Imagem com dimensões inválidas.").to_string());
    }

    let (layout_width, layout_height) = compute_target_decode_size(
        original_width,
        original_height,
        viewport.0,
        viewport.1,
        mode,
    );

    let mut rgba = decoded.into_rgba8();
    if (layout_width, layout_height) != (original_width, original_height) {
        rgba = imageops::resize(&rgba, layout_width, layout_height, FilterType::Triangle);
    }

    let sigma = BackgroundImageConfig::clamp_blur(blur);
    if sigma >= 0.5 {
        // Pre-blur once off the UI thread. For large images with sigma >= 2px, downscale by 2x
        // before Gaussian blur and let GPU bilinear filtering reconstruct smoothly (much faster).
        let (w, h) = rgba.dimensions();
        if sigma >= 2.0 && (w > BLUR_FAST_MAX_DIM || h > BLUR_FAST_MAX_DIM) {
            let scale = (BLUR_FAST_MAX_DIM as f32 / w.max(h) as f32).clamp(0.25, 0.5);
            let bw = (w as f32 * scale).round().max(1.0) as u32;
            let bh = (h as f32 * scale).round().max(1.0) as u32;
            let small = imageops::resize(&rgba, bw, bh, FilterType::Triangle);
            rgba = imageops::blur(&small, (sigma * scale).max(0.5));
        } else {
            rgba = imageops::blur(&rgba, sigma);
        }
    }

    let (tex_w, tex_h) = rgba.dimensions();
    let average_color = average_rgba_color(rgba.as_raw(), fallback_bg);
    let handle = core_image::Handle::from_rgba(tex_w, tex_h, rgba.into_raw());

    Ok(DecodedBackground {
        handle,
        layout_width,
        layout_height,
        original_width,
        original_height,
        average_color,
        viewport_used: viewport,
    })
}

fn truncate_label(raw: &str, max_chars: usize) -> String {
    let count = raw.chars().count();
    if count <= max_chars {
        raw.to_string()
    } else if max_chars <= 3 {
        raw.chars().take(max_chars).collect()
    } else {
        let mut out: String = raw.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

/// Decodifica a imagem, reduz e monta um tema com as cores dela (fora da thread da UI).
pub async fn build_theme_from_image_async(path: PathBuf) -> BackgroundImageMessage {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(build_theme_from_image(&path));
    });
    let result = rx
        .await
        .unwrap_or_else(|_| Err(tr("Falha interna ao decodificar imagem.").to_string()));
    BackgroundImageMessage::ThemeFromImageBuilt(result)
}

fn build_theme_from_image(path: &Path) -> Result<orbit_core::ThemeFile, String> {
    let img = image::open(path).map_err(|err| err.to_string())?;
    let small = img.thumbnail(96, 96).to_rgb8();
    let pixels: Vec<[u8; 3]> = small.pixels().map(|p| p.0).collect();
    let palette = orbit_core::extract_palette(&pixels)
        .ok_or_else(|| tr("A imagem está vazia.").to_string())?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("imagem");
    let name = trf("Tema de {name}", &[("name", &stem)]);
    Ok(orbit_core::theme_from_palette(&name, &palette))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn sample_rgba_image(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba(color))
    }

    fn encode_image(img: &RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        let dyn_img = if matches!(format, ImageFormat::Jpeg) {
            image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(img.clone()).to_rgb8())
        } else {
            image::DynamicImage::ImageRgba8(img.clone())
        };
        dyn_img
            .write_to(&mut buf, format)
            .expect("encode test fixture");
        buf.into_inner()
    }

    #[test]
    fn decodes_png_jpeg_and_webp_and_applies_resize_and_blur() {
        let fallback = HexColor::rgb(13, 14, 19);

        // PNG (with downscale + blur)
        let png_bytes = encode_image(
            &sample_rgba_image(640, 480, [40, 120, 220, 255]),
            ImageFormat::Png,
        );
        let decoded_png = decode_background_image_bytes(
            &png_bytes,
            (320, 240),
            BackgroundFitMode::Cover,
            3.0,
            fallback,
        )
        .expect("decode png");
        assert_eq!(decoded_png.original_width, 640);
        assert_eq!(decoded_png.original_height, 480);
        assert_eq!(decoded_png.layout_width, 320);
        assert_eq!(decoded_png.layout_height, 240);
        assert!((i16::from(decoded_png.average_color.b) - 220).abs() <= 4);

        // JPEG
        let jpg_bytes = encode_image(
            &sample_rgba_image(200, 100, [200, 60, 40, 255]),
            ImageFormat::Jpeg,
        );
        let decoded_jpg = decode_background_image_bytes(
            &jpg_bytes,
            (1280, 800),
            BackgroundFitMode::Contain,
            0.0,
            fallback,
        )
        .expect("decode jpeg");
        assert_eq!(decoded_jpg.layout_width, 200);
        assert_eq!(decoded_jpg.layout_height, 100);
        assert!(decoded_jpg.average_color.r > 180);

        // WebP (lossless encoder in image 0.24)
        let webp_bytes = encode_image(
            &sample_rgba_image(128, 128, [30, 190, 90, 255]),
            ImageFormat::WebP,
        );
        let decoded_webp = decode_background_image_bytes(
            &webp_bytes,
            (1280, 800),
            BackgroundFitMode::Tile,
            0.0,
            fallback,
        )
        .expect("decode webp");
        assert_eq!(decoded_webp.layout_width, 128);
        assert_eq!(decoded_webp.layout_height, 128);
        assert!((i16::from(decoded_webp.average_color.g) - 190).abs() <= 2);
    }

    #[test]
    fn handles_missing_and_corrupted_files_without_panicking() {
        let fallback = HexColor::rgb(13, 14, 19);
        let missing = PathBuf::from("/nonexistent/orbit-test-missing-bg.png");
        let err = decode_background_image(
            &missing,
            (1280, 800),
            BackgroundFitMode::Cover,
            0.0,
            fallback,
        )
        .expect_err("missing file must error cleanly");
        assert!(err.contains("não encontrado"));

        // Corrupted bytes
        let corrupt = decode_background_image_bytes(
            b"not a valid image payload at all",
            (1280, 800),
            BackgroundFitMode::Cover,
            0.0,
            fallback,
        )
        .expect_err("corrupt bytes must error cleanly");
        assert!(!corrupt.is_empty());

        // Empty file on disk
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let empty_path = std::env::temp_dir().join(format!("orbit-empty-bg-{nonce}.png"));
        fs::write(&empty_path, []).expect("write empty file");
        let empty_err = decode_background_image(
            &empty_path,
            (1280, 800),
            BackgroundFitMode::Cover,
            0.0,
            fallback,
        )
        .expect_err("empty file must error cleanly");
        assert!(empty_err.contains("vazio"));
        let _ = fs::remove_file(&empty_path);
    }

    #[test]
    fn state_discards_stale_generations_and_tracks_resize_invalidation() {
        let mut state = BackgroundImageState::new();
        assert!(!state.is_section_open(), "collapsed by default");

        let cfg = BackgroundImageConfig {
            path: Some(PathBuf::from("/tmp/wall.png")),
            mode: BackgroundFitMode::Cover,
            ..BackgroundImageConfig::default()
        };

        let (gen1, req1) = state.begin_decode(&cfg).expect("begin decode 1");
        let (gen2, req2) = state.begin_decode(&cfg).expect("begin decode 2");
        assert_ne!(gen1, gen2);

        let fake_decoded = DecodedBackground {
            handle: core_image::Handle::from_rgba(1280, 800, vec![0; 1280 * 800 * 4]),
            layout_width: 1280,
            layout_height: 800,
            original_width: 3840,
            original_height: 2160,
            average_color: HexColor::rgb(20, 20, 20),
            viewport_used: (1280, 800),
        };

        // Stale result from gen1 is ignored
        assert!(!state.finish_decode(gen1, req1, Ok(fake_decoded.clone())));
        assert!(!state.has_active_image(&cfg));

        // Latest gen2 is accepted
        assert!(state.finish_decode(gen2, req2, Ok(fake_decoded)));
        assert!(state.has_active_image(&cfg));

        // Small resize does not invalidate; large resize does
        assert!(!state.record_window_resize(Size::new(1310.0, 820.0), &cfg));
        assert!(state.record_window_resize(Size::new(1920.0, 1080.0), &cfg));

        // Removing image clears active state immediately
        state.clear();
        assert!(!state.has_active_image(&cfg));
    }

    #[test]
    fn reload_redecodes_only_when_the_cache_cannot_serve_the_new_config() {
        let state = BackgroundImageState::new();
        let none = BackgroundImageConfig::default();
        let wall = BackgroundImageConfig {
            path: Some(PathBuf::from("/tmp/wall.png")),
            ..BackgroundImageConfig::default()
        };

        // No image before or after the reload: nothing to decode
        assert!(!state.needs_redecode_after_reload(&none, &none));
        assert!(!state.needs_redecode_after_reload(&wall, &none));

        // Image added or its path changed: decode it
        assert!(state.needs_redecode_after_reload(&none, &wall));
        let other = BackgroundImageConfig {
            path: Some(PathBuf::from("/tmp/other.png")),
            ..BackgroundImageConfig::default()
        };
        assert!(state.needs_redecode_after_reload(&wall, &other));

        // Same image with only overlay, opacity or scope changed: the cache is still valid
        let restyled = BackgroundImageConfig {
            opacity: 0.5,
            overlay: 0.3,
            scope: BackgroundScope::Window,
            ..wall.clone()
        };
        assert!(!state.needs_redecode_after_reload(&wall, &restyled));

        // Same image with blur changed and nothing loaded yet: decode it
        let blurred = BackgroundImageConfig {
            blur: 4.0,
            ..wall.clone()
        };
        assert!(state.needs_redecode_after_reload(&wall, &blurred));
    }
}
