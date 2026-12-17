use std::path::PathBuf;

use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, slider, text, text_editor,
    text_input, Space,
};
use iced::{Alignment, Element, Length};
use orbit_core::{
    HexColor, ResolvedTheme, ThemeColorToken, ThemeDraft, ThemeExportFormat, ThemeFile,
    ThemeImportFormat, ThemeImportResult, ThemeTokenGroup, ALL_EXPORT_FORMATS, ANSI_BRIGHT_TOKENS,
    ANSI_NORMAL_TOKENS, INTERFACE_TOKENS, TERMINAL_TOKENS,
};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::terminal::FONT_REGULAR;
use crate::theme::{self, hex_to_color, ThemeTokens};

/// Messages emitted by the in-app color scheme editor inside Settings > Aparência.
#[derive(Debug, Clone)]
pub enum ThemeEditorMessage {
    ToggleOpen,
    HexInputChanged(ThemeColorToken, String),
    TogglePicker(ThemeColorToken),
    ClosePicker,
    SelectAnsiToken(ThemeColorToken),
    PickerHueChanged(f32),
    PickerSatChanged(f32),
    PickerLightChanged(f32),
    Save,
    BeginSaveAs,
    SaveAsNameChanged(String),
    ConfirmSaveAs,
    Duplicate,
    BeginRename,
    RenameNameChanged(String),
    ConfirmRename,
    RequestDelete,
    ConfirmDelete,
    CancelInlineAction,
    Discard,
    ResetDefault,
    // Import / Export
    ToggleImportPanel,
    PickImportFile,
    ImportFilePicked(Option<PathBuf>),
    ImportPasteAction(text_editor::Action),
    ConfirmImportPaste,
    SelectImportedScheme(usize),
    ToggleExportPanel,
    SelectExportFormat(ThemeExportFormat),
    ConfirmExportFile,
    ExportFilePicked(Option<PathBuf>),
    CloseIoPanel,
}

/// Active import/export panel inside Settings > Aparência.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeIoPanel {
    #[default]
    None,
    Import,
    Export,
}

/// Active inline sub-form inside the theme editor (at most one active at a time).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ThemeEditorInlineAction {
    #[default]
    None,
    SaveAs(String),
    Rename(String),
    ConfirmDelete,
}

/// UI state for the theme color editor embedded in Settings.
pub struct ThemeEditorState {
    open: bool,
    draft: ThemeDraft,
    selected_ansi: ThemeColorToken,
    picker_token: Option<ThemeColorToken>,
    /// Cached `(hue 0..=360, sat 0..=100, light 0..=100)` so dragging S=0 or L=0/100 preserves H.
    picker_hsl: (f32, f32, f32),
    inline_action: ThemeEditorInlineAction,
    io_panel: ThemeIoPanel,
    import_paste_content: text_editor::Content,
    pending_schemes: Vec<ThemeFile>,
    pending_import_format: Option<ThemeImportFormat>,
    export_format: ThemeExportFormat,
    feedback_error: Option<String>,
    feedback_info: Option<String>,
}

impl ThemeEditorState {
    pub fn new(initial_theme: &ResolvedTheme) -> Self {
        let draft = ThemeDraft::from_theme(initial_theme);
        Self {
            open: false,
            draft,
            selected_ansi: ThemeColorToken::AnsiRed,
            picker_token: None,
            picker_hsl: (0.0, 0.0, 50.0),
            inline_action: ThemeEditorInlineAction::None,
            io_panel: ThemeIoPanel::None,
            import_paste_content: text_editor::Content::new(),
            pending_schemes: Vec::new(),
            pending_import_format: None,
            export_format: ThemeExportFormat::OrbitToml,
            feedback_error: None,
            feedback_info: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn io_panel(&self) -> ThemeIoPanel {
        self.io_panel
    }

    pub fn export_format(&self) -> ThemeExportFormat {
        self.export_format
    }

    pub fn is_dirty(&self) -> bool {
        self.draft.is_dirty()
    }

    pub fn has_live_draft(&self) -> bool {
        self.open && self.draft.is_dirty()
    }

    pub fn draft(&self) -> &ThemeDraft {
        &self.draft
    }

    pub fn inline_action(&self) -> &ThemeEditorInlineAction {
        &self.inline_action
    }

    pub fn toggle_open(&mut self, current_theme: &ResolvedTheme) {
        if self.open {
            self.close_and_discard(current_theme);
        } else {
            self.sync_to_theme(current_theme);
            self.open = true;
        }
    }

    /// Close the editor and discard any unsaved draft state.
    pub fn close_and_discard(&mut self, current_theme: &ResolvedTheme) {
        self.open = false;
        self.io_panel = ThemeIoPanel::None;
        self.pending_schemes.clear();
        self.pending_import_format = None;
        self.sync_to_theme(current_theme);
    }

    /// Re-synchronize the editor draft to a newly selected or reloaded theme.
    pub fn sync_to_theme(&mut self, theme: &ResolvedTheme) {
        self.draft = ThemeDraft::from_theme(theme);
        self.inline_action = ThemeEditorInlineAction::None;
        self.picker_token = None;
        self.feedback_error = None;
        self.feedback_info = None;
    }

    /// Mark the active draft as saved under a new/updated theme ID and name.
    pub fn mark_saved(&mut self, id: String, name: String, is_builtin: bool, info_msg: String) {
        self.draft.mark_saved(id, name, is_builtin);
        self.inline_action = ThemeEditorInlineAction::None;
        self.feedback_error = None;
        self.feedback_info = Some(info_msg);
        if let Some(tok) = self.picker_token {
            self.sync_picker_hsl_from_token(tok);
        }
    }

    pub fn set_error(&mut self, msg: impl Into<String>) {
        self.feedback_error = Some(msg.into());
        self.feedback_info = None;
    }

    pub fn set_info(&mut self, msg: impl Into<String>) {
        self.feedback_info = Some(msg.into());
        self.feedback_error = None;
    }

    /// Handle Escape while Settings is open: close I/O panel, inline sub-form or HSL picker first.
    ///
    /// Returns `true` if Escape was consumed by the theme editor.
    pub fn handle_escape(&mut self) -> bool {
        if self.io_panel != ThemeIoPanel::None {
            self.close_io_panel();
            return true;
        }
        if !self.open {
            return false;
        }
        if self.inline_action != ThemeEditorInlineAction::None {
            self.inline_action = ThemeEditorInlineAction::None;
            self.feedback_error = None;
            return true;
        }
        if self.picker_token.is_some() {
            self.picker_token = None;
            return true;
        }
        false
    }

    pub fn toggle_import_panel(&mut self) {
        self.feedback_error = None;
        self.feedback_info = None;
        if self.io_panel == ThemeIoPanel::Import {
            self.close_io_panel();
        } else {
            self.io_panel = ThemeIoPanel::Import;
            self.pending_schemes.clear();
            self.pending_import_format = None;
        }
    }

    pub fn toggle_export_panel(&mut self) {
        self.feedback_error = None;
        self.feedback_info = None;
        if self.io_panel == ThemeIoPanel::Export {
            self.close_io_panel();
        } else {
            self.io_panel = ThemeIoPanel::Export;
        }
    }

    pub fn close_io_panel(&mut self) {
        self.io_panel = ThemeIoPanel::None;
        self.pending_schemes.clear();
        self.pending_import_format = None;
        self.feedback_error = None;
    }

    pub fn select_export_format(&mut self, fmt: ThemeExportFormat) {
        self.export_format = fmt;
        self.feedback_error = None;
    }

    pub fn perform_import_paste_action(&mut self, action: text_editor::Action) {
        self.import_paste_content.perform(action);
        self.feedback_error = None;
    }

    pub fn import_paste_text(&self) -> String {
        self.import_paste_content.text()
    }

    /// Process a parsed [`ThemeImportResult`].
    ///
    /// Returns `true` when a single theme was loaded immediately into the live draft (caller
    /// should refresh live preview), or `false` when multiple schemes await user selection.
    pub fn handle_import_result(&mut self, result: ThemeImportResult) -> bool {
        self.feedback_error = None;
        if result.themes.len() == 1 {
            let theme = result.themes.into_iter().next().unwrap();
            self.apply_imported_theme(theme, result.format);
            true
        } else {
            self.pending_import_format = Some(result.format);
            self.pending_schemes = result.themes;
            self.io_panel = ThemeIoPanel::Import;
            self.feedback_info = Some(trf(
                "{count} esquemas encontrados ({format}). Escolha um abaixo.",
                &[
                    ("count", &self.pending_schemes.len()),
                    ("format", &result.format.label()),
                ],
            ));
            false
        }
    }

    /// Select one scheme from a multi-scheme import (e.g. Windows Terminal `settings.json`).
    pub fn select_pending_scheme(&mut self, index: usize) -> bool {
        if index >= self.pending_schemes.len() {
            return false;
        }
        let chosen = self.pending_schemes.swap_remove(index);
        let format = self
            .pending_import_format
            .unwrap_or(ThemeImportFormat::WindowsTerminal);
        self.apply_imported_theme(chosen, format);
        true
    }

    fn apply_imported_theme(&mut self, imported: ThemeFile, format: ThemeImportFormat) {
        let imported_name = imported.name.clone();
        self.draft.load_imported(imported);
        self.open = true;
        self.io_panel = ThemeIoPanel::None;
        self.pending_schemes.clear();
        self.pending_import_format = None;
        self.import_paste_content = text_editor::Content::new();
        self.inline_action = ThemeEditorInlineAction::None;
        self.picker_token = None;
        self.feedback_error = None;
        self.feedback_info = Some(trf(
            "Tema \"{name}\" importado ({format}) como rascunho. Use \"Salvar como novo\" para guardar.",
            &[("name", &imported_name), ("format", &format.label())],
        ));
    }

    pub fn on_hex_input(&mut self, token: ThemeColorToken, raw: String) -> bool {
        self.feedback_error = None;
        self.feedback_info = None;
        let applied = self.draft.set_hex_input(token, raw);
        if applied && self.picker_token == Some(token) {
            self.sync_picker_hsl_from_token(token);
        }
        applied
    }

    pub fn toggle_picker(&mut self, token: ThemeColorToken) {
        self.feedback_error = None;
        if token.group() == ThemeTokenGroup::Ansi {
            self.selected_ansi = token;
        }
        if self.picker_token == Some(token) {
            self.picker_token = None;
        } else {
            self.picker_token = Some(token);
            self.sync_picker_hsl_from_token(token);
        }
    }

    pub fn close_picker(&mut self) {
        self.picker_token = None;
    }

    pub fn select_ansi_token(&mut self, token: ThemeColorToken) {
        if token.group() != ThemeTokenGroup::Ansi {
            return;
        }
        self.selected_ansi = token;
        if let Some(active) = self.picker_token {
            if active.group() == ThemeTokenGroup::Ansi {
                self.picker_token = Some(token);
                self.sync_picker_hsl_from_token(token);
            }
        }
    }

    pub fn update_picker_hue(&mut self, hue: f32) -> bool {
        let Some(token) = self.picker_token else {
            return false;
        };
        self.picker_hsl.0 = hue.clamp(0.0, 360.0);
        self.apply_picker_hsl(token);
        true
    }

    pub fn update_picker_sat(&mut self, sat_pct: f32) -> bool {
        let Some(token) = self.picker_token else {
            return false;
        };
        self.picker_hsl.1 = sat_pct.clamp(0.0, 100.0);
        self.apply_picker_hsl(token);
        true
    }

    pub fn update_picker_light(&mut self, light_pct: f32) -> bool {
        let Some(token) = self.picker_token else {
            return false;
        };
        self.picker_hsl.2 = light_pct.clamp(0.0, 100.0);
        self.apply_picker_hsl(token);
        true
    }

    pub fn begin_save_as(&mut self) {
        self.feedback_error = None;
        self.feedback_info = None;
        let suggested = if self.draft.is_imported() {
            self.draft.name().to_string()
        } else if self.draft.source_is_builtin() {
            format!("{} Custom", self.draft.name())
        } else {
            trf("{name} Novo", &[("name", &self.draft.name())])
        };
        self.inline_action = ThemeEditorInlineAction::SaveAs(suggested);
    }

    pub fn set_save_as_name(&mut self, name: String) {
        self.feedback_error = None;
        if matches!(self.inline_action, ThemeEditorInlineAction::SaveAs(_)) {
            self.inline_action = ThemeEditorInlineAction::SaveAs(name);
        }
    }

    pub fn begin_rename(&mut self) {
        if !self.draft.can_overwrite_source() {
            return;
        }
        self.feedback_error = None;
        self.feedback_info = None;
        self.inline_action = ThemeEditorInlineAction::Rename(self.draft.name().to_string());
    }

    pub fn set_rename_name(&mut self, name: String) {
        self.feedback_error = None;
        if matches!(self.inline_action, ThemeEditorInlineAction::Rename(_)) {
            self.inline_action = ThemeEditorInlineAction::Rename(name);
        }
    }

    pub fn request_delete(&mut self) {
        if !self.draft.can_overwrite_source() {
            return;
        }
        self.feedback_error = None;
        self.feedback_info = None;
        self.inline_action = ThemeEditorInlineAction::ConfirmDelete;
    }

    pub fn cancel_inline_action(&mut self) {
        self.inline_action = ThemeEditorInlineAction::None;
        self.feedback_error = None;
    }

    pub fn discard(&mut self) {
        self.draft.discard();
        self.inline_action = ThemeEditorInlineAction::None;
        self.feedback_error = None;
        self.feedback_info = None;
        if let Some(tok) = self.picker_token {
            self.sync_picker_hsl_from_token(tok);
        }
    }

    pub fn reset_to_default(&mut self) {
        self.draft.reset_to_default();
        self.inline_action = ThemeEditorInlineAction::None;
        self.feedback_error = None;
        self.feedback_info = None;
        if let Some(tok) = self.picker_token {
            self.sync_picker_hsl_from_token(tok);
        }
    }

    fn sync_picker_hsl_from_token(&mut self, token: ThemeColorToken) {
        let color = self.draft.token_color(token);
        let (h, s, l) = color.to_hsl();
        self.picker_hsl = (h.round(), (s * 100.0).round(), (l * 100.0).round());
    }

    fn apply_picker_hsl(&mut self, token: ThemeColorToken) {
        self.feedback_error = None;
        self.feedback_info = None;
        let current = self.draft.token_color(token);
        let (h, s_pct, l_pct) = self.picker_hsl;
        let next = HexColor::from_hsla(h, s_pct / 100.0, l_pct / 100.0, current.a);
        self.draft.set_token_color(token, next);
    }

    /// Render the compact Import / Export panel (or standalone I/O feedback) in Settings > Aparência.
    pub fn view_io_panel<'a>(
        &'a self,
        tokens: ThemeTokens,
    ) -> Option<Element<'a, ThemeEditorMessage>> {
        match self.io_panel {
            ThemeIoPanel::None => {
                if self.open {
                    return None;
                }
                if let Some(ref err) = self.feedback_error {
                    return Some(
                        container(
                            row![
                                icons::icon(Icon::Alert, 12.0, tokens.danger),
                                text(err)
                                    .size(11)
                                    .font(tokens.font_regular())
                                    .color(tokens.danger),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 8])
                        .width(Length::Fill)
                        .style(theme::status_badge(tokens.danger))
                        .into(),
                    );
                }
                if let Some(ref info) = self.feedback_info {
                    return Some(
                        container(
                            text(info)
                                .size(11)
                                .font(tokens.font_regular())
                                .color(tokens.accent),
                        )
                        .padding([5, 8])
                        .width(Length::Fill)
                        .style(theme::status_badge(tokens.accent))
                        .into(),
                    );
                }
                None
            }
            ThemeIoPanel::Import => {
                let header = row![
                    icons::icon(Icon::Import, 12.0, tokens.accent),
                    text(tr("Importar esquema de cores"))
                        .size(12)
                        .font(tokens.font_semibold())
                        .color(tokens.text_primary),
                    horizontal_space(),
                    button(icons::icon(Icon::Close, 11.0, tokens.text_muted))
                        .padding([3, 3])
                        .style(theme::icon_ghost_button)
                        .on_press(ThemeEditorMessage::CloseIoPanel),
                ]
                .spacing(6)
                .align_y(Alignment::Center);

                let file_row = row![
                    button(
                        row![
                            icons::icon(Icon::FolderOpen, 11.0, tokens.on_accent),
                            text(tr("Abrir arquivo...")).size(11).font(tokens.font_medium()),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([5, 10])
                    .style(theme::primary_button)
                    .on_press(ThemeEditorMessage::PickImportFile),
                    text("Windows Terminal (.json), iTerm2 (.itermcolors), VS Code (.json), Alacritty/Orbit (.toml)")
                        .size(10)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let paste_box = container(
                    text_editor(&self.import_paste_content)
                        .placeholder(tr("Ou cole aqui o JSON, TOML ou XML (.itermcolors)..."))
                        .on_action(ThemeEditorMessage::ImportPasteAction)
                        .font(FONT_REGULAR)
                        .size(11)
                        .height(Length::Fixed(96.0))
                        .style(theme::code_editor_style),
                )
                .width(Length::Fill);

                let paste_actions = row![
                    text(tr(
                        "O tema importado abre como rascunho com preview ao vivo."
                    ))
                    .size(10)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
                    horizontal_space(),
                    button(
                        row![
                            icons::icon(Icon::Import, 11.0, tokens.text_primary),
                            text(tr("Importar texto"))
                                .size(11)
                                .font(tokens.font_medium()),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([5, 10])
                    .style(theme::secondary_button)
                    .on_press(ThemeEditorMessage::ConfirmImportPaste),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let mut col = column![header, file_row, paste_box, paste_actions].spacing(8);

                if !self.pending_schemes.is_empty() {
                    col = col.push(horizontal_rule(1).style(theme::subtle_rule));
                    col = col.push(
                        text(tr("Escolha um esquema do arquivo:"))
                            .size(11)
                            .font(tokens.font_medium())
                            .color(tokens.text_secondary),
                    );
                    let mut scheme_list = column![].spacing(4);
                    for (idx, scheme) in self.pending_schemes.iter().enumerate() {
                        let bg = hex_to_color(scheme.terminal.bg.unwrap_or(scheme.colors.bg));
                        let fg = hex_to_color(scheme.terminal.fg.unwrap_or(scheme.text.primary));
                        let accent = hex_to_color(scheme.accent.base);
                        let item = button(
                            row![
                                container(Space::new(Length::Fixed(12.0), Length::Fixed(12.0)))
                                    .style(theme::theme_swatch_chip(bg, tokens.border_strong)),
                                container(Space::new(Length::Fixed(12.0), Length::Fixed(12.0)))
                                    .style(theme::theme_swatch_chip(fg, tokens.border_strong)),
                                container(Space::new(Length::Fixed(12.0), Length::Fixed(12.0)))
                                    .style(theme::theme_swatch_chip(accent, tokens.border_strong)),
                                text(&scheme.name)
                                    .size(11)
                                    .font(tokens.font_medium())
                                    .color(tokens.text_primary),
                                horizontal_space(),
                                text(tr("Carregar"))
                                    .size(10)
                                    .font(tokens.font_regular())
                                    .color(tokens.accent),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                        )
                        .padding([5, 8])
                        .width(Length::Fill)
                        .style(theme::secondary_button)
                        .on_press(ThemeEditorMessage::SelectImportedScheme(idx));
                        scheme_list = scheme_list.push(item);
                    }
                    col = col.push(scheme_list);
                }

                if !self.open {
                    if let Some(ref err) = self.feedback_error {
                        col = col.push(
                            container(
                                row![
                                    icons::icon(Icon::Alert, 12.0, tokens.danger),
                                    text(err)
                                        .size(11)
                                        .font(tokens.font_regular())
                                        .color(tokens.danger),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center),
                            )
                            .padding([6, 8])
                            .width(Length::Fill)
                            .style(theme::status_badge(tokens.danger)),
                        );
                    } else if let Some(ref info) = self.feedback_info {
                        col = col.push(
                            container(
                                text(info)
                                    .size(11)
                                    .font(tokens.font_regular())
                                    .color(tokens.accent),
                            )
                            .padding([5, 8])
                            .width(Length::Fill)
                            .style(theme::status_badge(tokens.accent)),
                        );
                    }
                }

                Some(
                    container(col)
                        .padding(10)
                        .width(Length::Fill)
                        .style(theme::theme_editor_subcard)
                        .into(),
                )
            }
            ThemeIoPanel::Export => {
                let header = row![
                    icons::icon(Icon::Export, 12.0, tokens.accent),
                    text(trf("Exportar \"{name}\"", &[("name", &self.draft.name())]))
                        .size(12)
                        .font(tokens.font_semibold())
                        .color(tokens.text_primary),
                    horizontal_space(),
                    button(icons::icon(Icon::Close, 11.0, tokens.text_muted))
                        .padding([3, 3])
                        .style(theme::icon_ghost_button)
                        .on_press(ThemeEditorMessage::CloseIoPanel),
                ]
                .spacing(6)
                .align_y(Alignment::Center);

                let mut fmt_row = row![].spacing(6).align_y(Alignment::Center);
                for &fmt in ALL_EXPORT_FORMATS {
                    let selected = self.export_format == fmt;
                    fmt_row = fmt_row.push(
                        button(text(fmt.label()).size(11).font(tokens.font_regular()))
                            .padding([5, 9])
                            .style(theme::choice_button(selected))
                            .on_press(ThemeEditorMessage::SelectExportFormat(fmt)),
                    );
                }

                let action_row = row![
                    text(tr(
                        "Exporta as cores atuais (incluindo edições em rascunho)."
                    ))
                    .size(10)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
                    horizontal_space(),
                    button(
                        row![
                            icons::icon(Icon::Save, 11.0, tokens.on_accent),
                            text(tr("Salvar arquivo..."))
                                .size(11)
                                .font(tokens.font_medium()),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([5, 10])
                    .style(theme::primary_button)
                    .on_press(ThemeEditorMessage::ConfirmExportFile),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let mut col = column![header, fmt_row, action_row].spacing(8);

                if !self.open {
                    if let Some(ref err) = self.feedback_error {
                        col = col.push(
                            container(
                                row![
                                    icons::icon(Icon::Alert, 12.0, tokens.danger),
                                    text(err)
                                        .size(11)
                                        .font(tokens.font_regular())
                                        .color(tokens.danger),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center),
                            )
                            .padding([6, 8])
                            .width(Length::Fill)
                            .style(theme::status_badge(tokens.danger)),
                        );
                    }
                }

                Some(
                    container(col)
                        .padding(10)
                        .width(Length::Fill)
                        .style(theme::theme_editor_subcard)
                        .into(),
                )
            }
        }
    }

    /// Render the compact color scheme editor inside Settings > Aparência.
    pub fn view<'a>(&'a self, tokens: ThemeTokens) -> Element<'a, ThemeEditorMessage> {
        let is_builtin = self.draft.source_is_builtin();
        let is_imported = self.draft.is_imported();
        let can_overwrite = self.draft.can_overwrite_source();
        let is_dirty = self.draft.is_dirty();
        let has_errors = self.draft.has_errors();

        let badge_label = if is_imported {
            tr("Importado")
        } else if is_builtin {
            tr("Integrado")
        } else {
            tr("Personalizado")
        };
        let badge_color = if is_imported {
            tokens.accent
        } else if is_builtin {
            tokens.text_muted
        } else {
            tokens.accent
        };

        // Editor header row: name + kind badge + dirty badge + discard/reset controls
        let mut header_row = row![
            text(format!("Editor: {}", self.draft.name()))
                .size(12)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            container(text(badge_label).size(10).font(tokens.font_medium()))
                .padding([2, 6])
                .style(theme::status_badge(badge_color)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        if is_dirty {
            header_row = header_row.push(
                container(text(tr("Não salvo")).size(10).font(tokens.font_medium()))
                    .padding([2, 6])
                    .style(theme::status_badge(tokens.warning)),
            );
        }

        header_row = header_row.push(horizontal_space());

        if is_dirty {
            header_row = header_row.push(
                button(
                    text(tr("Descartar"))
                        .size(11)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary),
                )
                .padding([4, 8])
                .style(theme::secondary_button)
                .on_press(ThemeEditorMessage::Discard),
            );
        }

        header_row = header_row.push(
            button(
                row![
                    icons::icon(Icon::Refresh, 11.0, tokens.text_secondary),
                    text(tr("Restaurar padrão"))
                        .size(11)
                        .font(tokens.font_regular()),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([4, 8])
            .style(theme::secondary_button)
            .on_press(ThemeEditorMessage::ResetDefault),
        );

        // Action toolbar row: Save / Save As / Duplicate / Rename / Delete
        let mut actions_row = row![].spacing(6).align_y(Alignment::Center);

        if can_overwrite {
            let mut save_btn = button(
                row![
                    icons::icon(Icon::Save, 11.0, tokens.on_accent),
                    text(tr("Salvar")).size(11).font(tokens.font_medium()),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([5, 10])
            .style(theme::primary_button);
            if is_dirty && !has_errors {
                save_btn = save_btn.on_press(ThemeEditorMessage::Save);
            }

            let save_as_btn = button(
                text(tr("Salvar como..."))
                    .size(11)
                    .font(tokens.font_regular()),
            )
            .padding([5, 9])
            .style(theme::secondary_button)
            .on_press(ThemeEditorMessage::BeginSaveAs);

            let dup_btn = button(
                row![
                    icons::icon(Icon::Copy, 11.0, tokens.text_secondary),
                    text(tr("Duplicar")).size(11).font(tokens.font_regular()),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .style(theme::secondary_button)
            .on_press(ThemeEditorMessage::Duplicate);

            let rename_btn = button(
                row![
                    icons::icon(Icon::Edit, 11.0, tokens.text_secondary),
                    text(tr("Renomear")).size(11).font(tokens.font_regular()),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .style(theme::secondary_button)
            .on_press(ThemeEditorMessage::BeginRename);

            let delete_btn = button(
                row![
                    icons::icon(Icon::Trash, 11.0, tokens.danger),
                    text(tr("Excluir"))
                        .size(11)
                        .font(tokens.font_regular())
                        .color(tokens.danger),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([5, 8])
            .style(theme::danger_ghost_button)
            .on_press(ThemeEditorMessage::RequestDelete);

            actions_row = actions_row
                .push(save_btn)
                .push(save_as_btn)
                .push(dup_btn)
                .push(rename_btn)
                .push(horizontal_space())
                .push(delete_btn);
        } else {
            let mut save_new_btn = button(
                row![
                    icons::icon(Icon::Save, 11.0, tokens.on_accent),
                    text(tr("Salvar como novo"))
                        .size(11)
                        .font(tokens.font_medium()),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([5, 10])
            .style(theme::primary_button);
            if !has_errors {
                save_new_btn = save_new_btn.on_press(ThemeEditorMessage::BeginSaveAs);
            }

            let dup_btn = button(
                row![
                    icons::icon(Icon::Copy, 11.0, tokens.text_secondary),
                    text(tr("Duplicar")).size(11).font(tokens.font_regular()),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .style(theme::secondary_button)
            .on_press(ThemeEditorMessage::Duplicate);

            actions_row = actions_row
                .push(save_new_btn)
                .push(dup_btn)
                .push(horizontal_space())
                .push(
                    text(if is_imported {
                        tr("Salve como novo tema para guardar em themes/")
                    } else {
                        tr("Temas integrados são somente leitura")
                    })
                    .size(10)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
                );
        }

        let mut root = column![header_row, actions_row].spacing(8);

        // Inline action sub-form (Save As / Rename / Delete confirmation)
        if let Some(subform) = self.view_inline_action(tokens) {
            root = root.push(subform);
        }

        // Validation / operation feedback
        if let Some(ref err) = self.feedback_error {
            root = root.push(
                container(
                    row![
                        icons::icon(Icon::Alert, 12.0, tokens.danger),
                        text(err)
                            .size(11)
                            .font(tokens.font_regular())
                            .color(tokens.danger),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 8])
                .width(Length::Fill)
                .style(theme::status_badge(tokens.danger)),
            );
        } else if let Some(ref info) = self.feedback_info {
            root = root.push(
                container(
                    text(info)
                        .size(11)
                        .font(tokens.font_regular())
                        .color(tokens.accent),
                )
                .padding([5, 8])
                .width(Length::Fill)
                .style(theme::status_badge(tokens.accent)),
            );
        }

        // Discreet WCAG AA contrast warning (< 4.5:1)
        let warnings = self.draft.contrast_warnings();
        if !warnings.is_empty() {
            let summary = warnings
                .iter()
                .map(|w| format!("{} ({:.1}:1)", w.pair_label, w.ratio))
                .collect::<Vec<_>>()
                .join(" · ");
            root = root.push(
                container(
                    row![
                        icons::icon(Icon::Alert, 12.0, tokens.warning),
                        text(trf(
                            "Contraste baixo (< 4.5:1): {summary}",
                            &[("summary", &summary)]
                        ))
                        .size(10)
                        .font(tokens.font_regular())
                        .color(tokens.warning),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 8])
                .width(Length::Fill)
                .style(theme::status_badge(tokens.warning)),
            );
        }

        // Group 1: Interface
        root = root
            .push(horizontal_rule(1).style(theme::subtle_rule))
            .push(self.view_token_group("INTERFACE", INTERFACE_TOKENS, tokens));
        if let Some(tok) = self.picker_token {
            if tok.group() == ThemeTokenGroup::Interface {
                root = root.push(self.view_hsl_picker(tok, tokens));
            }
        }

        // Group 2: Terminal
        root = root
            .push(horizontal_rule(1).style(theme::subtle_rule))
            .push(self.view_token_group("TERMINAL", TERMINAL_TOKENS, tokens));
        if let Some(tok) = self.picker_token {
            if tok.group() == ThemeTokenGroup::Terminal {
                root = root.push(self.view_hsl_picker(tok, tokens));
            }
        }

        // Group 3: ANSI 16 colors (compact 8x2 grid + selected token hex editor)
        root = root
            .push(horizontal_rule(1).style(theme::subtle_rule))
            .push(self.view_ansi_section(tokens));
        if let Some(tok) = self.picker_token {
            if tok.group() == ThemeTokenGroup::Ansi {
                root = root.push(self.view_hsl_picker(tok, tokens));
            }
        }

        root.into()
    }

    fn view_inline_action<'a>(
        &'a self,
        tokens: ThemeTokens,
    ) -> Option<Element<'a, ThemeEditorMessage>> {
        match &self.inline_action {
            ThemeEditorInlineAction::None => None,
            ThemeEditorInlineAction::SaveAs(name) => {
                let input = text_input(tr("Nome do novo tema"), name)
                    .id(text_input::Id::new("orbit-theme-save-as"))
                    .on_input(ThemeEditorMessage::SaveAsNameChanged)
                    .on_submit(ThemeEditorMessage::ConfirmSaveAs)
                    .font(tokens.font_regular())
                    .padding([5, 8])
                    .size(12)
                    .style(theme::command_input_style);

                let box_el = container(
                    column![
                        text(tr("Salvar como novo tema em themes/"))
                            .size(11)
                            .font(tokens.font_medium())
                            .color(tokens.text_secondary),
                        row![
                            input,
                            button(text(tr("Salvar")).size(11).font(tokens.font_medium()))
                                .padding([5, 11])
                                .style(theme::primary_button)
                                .on_press(ThemeEditorMessage::ConfirmSaveAs),
                            button(text(tr("Cancelar")).size(11).font(tokens.font_regular()))
                                .padding([5, 9])
                                .style(theme::secondary_button)
                                .on_press(ThemeEditorMessage::CancelInlineAction),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(6),
                )
                .padding(10)
                .width(Length::Fill)
                .style(theme::theme_editor_subcard);
                Some(box_el.into())
            }
            ThemeEditorInlineAction::Rename(name) => {
                let input = text_input(tr("Novo nome do tema"), name)
                    .id(text_input::Id::new("orbit-theme-rename"))
                    .on_input(ThemeEditorMessage::RenameNameChanged)
                    .on_submit(ThemeEditorMessage::ConfirmRename)
                    .font(tokens.font_regular())
                    .padding([5, 8])
                    .size(12)
                    .style(theme::command_input_style);

                let box_el = container(
                    column![
                        text(tr("Renomear tema personalizado"))
                            .size(11)
                            .font(tokens.font_medium())
                            .color(tokens.text_secondary),
                        row![
                            input,
                            button(text(tr("Confirmar")).size(11).font(tokens.font_medium()))
                                .padding([5, 11])
                                .style(theme::primary_button)
                                .on_press(ThemeEditorMessage::ConfirmRename),
                            button(text(tr("Cancelar")).size(11).font(tokens.font_regular()))
                                .padding([5, 9])
                                .style(theme::secondary_button)
                                .on_press(ThemeEditorMessage::CancelInlineAction),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(6),
                )
                .padding(10)
                .width(Length::Fill)
                .style(theme::theme_editor_subcard);
                Some(box_el.into())
            }
            ThemeEditorInlineAction::ConfirmDelete => {
                let box_el = container(
                    row![
                        icons::icon(Icon::Alert, 13.0, tokens.danger),
                        text(trf(
                            "Excluir \"{name}\" permanentemente?",
                            &[("name", &self.draft.name())],
                        ))
                        .size(11)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary),
                        horizontal_space(),
                        button(text(tr("Cancelar")).size(11).font(tokens.font_regular()))
                            .padding([4, 9])
                            .style(theme::secondary_button)
                            .on_press(ThemeEditorMessage::CancelInlineAction),
                        button(text(tr("Excluir")).size(11).font(tokens.font_medium()))
                            .padding([4, 10])
                            .style(theme::danger_button)
                            .on_press(ThemeEditorMessage::ConfirmDelete),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([8, 10])
                .width(Length::Fill)
                .style(theme::theme_editor_subcard);
                Some(box_el.into())
            }
        }
    }

    fn view_token_group<'a>(
        &'a self,
        title: &'static str,
        group_tokens: &'static [ThemeColorToken],
        tokens: ThemeTokens,
    ) -> Element<'a, ThemeEditorMessage> {
        let mut col = column![text(title)
            .size(10)
            .font(tokens.font_semibold())
            .color(tokens.text_muted),]
        .spacing(6);

        for pair in group_tokens.chunks(2) {
            let mut r = row![].spacing(10).align_y(Alignment::Center);
            for &tok in pair {
                r = r.push(self.view_token_field(tok, tokens));
            }
            if pair.len() == 1 {
                r = r.push(Space::new(Length::Fill, Length::Shrink));
            }
            col = col.push(r);
        }

        col.into()
    }

    fn view_token_field<'a>(
        &'a self,
        token: ThemeColorToken,
        tokens: ThemeTokens,
    ) -> Element<'a, ThemeEditorMessage> {
        let color = hex_to_color(self.draft.token_color(token));
        let raw_hex = self.draft.token_input(token);
        let invalid = self.draft.token_error(token).is_some();
        let picker_active = self.picker_token == Some(token);

        let swatch_btn = button(Space::new(Length::Fixed(18.0), Length::Fixed(18.0)))
            .padding(0)
            .width(Length::Fixed(22.0))
            .height(Length::Fixed(22.0))
            .style(theme::color_swatch_button(color, picker_active))
            .on_press(ThemeEditorMessage::TogglePicker(token));

        let hex_input = text_input("#000000", raw_hex)
            .on_input(move |val| ThemeEditorMessage::HexInputChanged(token, val))
            .font(FONT_REGULAR)
            .padding([4, 7])
            .size(11)
            .width(Length::Fixed(86.0))
            .style(theme::hex_input_style(invalid));

        row![
            swatch_btn,
            text(tr(token.label()))
                .size(11)
                .font(tokens.font_regular())
                .color(if invalid {
                    tokens.danger
                } else {
                    tokens.text_secondary
                })
                .width(Length::Fill),
            hex_input,
        ]
        .spacing(6)
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .into()
    }

    fn view_ansi_section<'a>(&'a self, tokens: ThemeTokens) -> Element<'a, ThemeEditorMessage> {
        let header = row![
            text(tr("ANSI (16 CORES)"))
                .size(10)
                .font(tokens.font_semibold())
                .color(tokens.text_muted),
            horizontal_space(),
            text(tr("Clique numa cor para editar"))
                .size(10)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        ]
        .align_y(Alignment::Center);

        let normal_row = self.view_ansi_grid_row(ANSI_NORMAL_TOKENS, tokens);
        let bright_row = self.view_ansi_grid_row(ANSI_BRIGHT_TOKENS, tokens);

        // Selected ANSI token inline editor bar (swatch + hex input + HSL toggle)
        let sel = self.selected_ansi;
        let sel_idx = sel.ansi_index().unwrap_or(0);
        let sel_color = hex_to_color(self.draft.token_color(sel));
        let sel_raw = self.draft.token_input(sel);
        let sel_invalid = self.draft.token_error(sel).is_some();
        let picker_open = self.picker_token == Some(sel);

        let sel_swatch = button(Space::new(Length::Fixed(18.0), Length::Fixed(18.0)))
            .padding(0)
            .width(Length::Fixed(22.0))
            .height(Length::Fixed(22.0))
            .style(theme::color_swatch_button(sel_color, picker_open))
            .on_press(ThemeEditorMessage::TogglePicker(sel));

        let sel_input = text_input("#000000", sel_raw)
            .on_input(move |val| ThemeEditorMessage::HexInputChanged(sel, val))
            .font(FONT_REGULAR)
            .padding([4, 7])
            .size(11)
            .width(Length::Fixed(88.0))
            .style(theme::hex_input_style(sel_invalid));

        let hsl_toggle = button(text("HSL").size(10).font(tokens.font_medium()))
            .padding([4, 8])
            .style(theme::choice_button(picker_open))
            .on_press(ThemeEditorMessage::TogglePicker(sel));

        let editor_bar = row![
            sel_swatch,
            text(format!("ANSI {sel_idx} · {}", tr(sel.label())))
                .size(11)
                .font(tokens.font_medium())
                .color(if sel_invalid {
                    tokens.danger
                } else {
                    tokens.text_primary
                }),
            horizontal_space(),
            sel_input,
            hsl_toggle,
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        column![header, normal_row, bright_row, editor_bar]
            .spacing(6)
            .into()
    }

    fn view_ansi_grid_row<'a>(
        &'a self,
        row_tokens: &'static [ThemeColorToken],
        tokens: ThemeTokens,
    ) -> Element<'a, ThemeEditorMessage> {
        let mut r = row![].spacing(4).align_y(Alignment::Center);
        for &tok in row_tokens {
            let color = hex_to_color(self.draft.token_color(tok));
            let is_selected = self.selected_ansi == tok;
            let has_err = self.draft.token_error(tok).is_some();
            let swatch_border = if has_err {
                tokens.danger
            } else {
                tokens.border_subtle
            };

            let cell_content = column![
                container(Space::new(Length::Fill, Length::Fixed(13.0)))
                    .width(Length::Fill)
                    .style(theme::theme_swatch_chip(color, swatch_border)),
                text(tr(tok.short_label()))
                    .size(10)
                    .font(if is_selected {
                        tokens.font_semibold()
                    } else {
                        tokens.font_regular()
                    })
                    .color(if has_err {
                        tokens.danger
                    } else if is_selected {
                        tokens.text_primary
                    } else {
                        tokens.text_muted
                    }),
            ]
            .spacing(3)
            .align_x(Alignment::Center);

            let cell = button(cell_content)
                .padding([4, 4])
                .width(Length::Fill)
                .style(theme::ansi_swatch_cell_button(is_selected))
                .on_press(ThemeEditorMessage::SelectAnsiToken(tok));

            r = r.push(cell);
        }
        r.into()
    }

    fn view_hsl_picker<'a>(
        &'a self,
        token: ThemeColorToken,
        tokens: ThemeTokens,
    ) -> Element<'a, ThemeEditorMessage> {
        let hex_color = self.draft.token_color(token);
        let swatch = hex_to_color(hex_color);
        let (h, s_pct, l_pct) = self.picker_hsl;

        let group_label = match token.group() {
            ThemeTokenGroup::Interface => "Interface",
            ThemeTokenGroup::Terminal => "Terminal",
            ThemeTokenGroup::Ansi => "ANSI",
        };

        let header = row![
            container(Space::new(Length::Fixed(16.0), Length::Fixed(16.0)))
                .style(theme::theme_swatch_chip(swatch, tokens.border_strong)),
            text(format!("{group_label} · {}", tr(token.label())))
                .size(11)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
            text(hex_color.to_hex())
                .size(11)
                .font(FONT_REGULAR)
                .color(tokens.text_muted),
            horizontal_space(),
            button(icons::icon(Icon::Close, 11.0, tokens.text_muted))
                .padding([3, 3])
                .style(theme::icon_ghost_button)
                .on_press(ThemeEditorMessage::ClosePicker),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let hue_row = row![
            text("H")
                .size(10)
                .font(FONT_REGULAR)
                .color(tokens.text_muted)
                .width(Length::Fixed(14.0)),
            slider(0.0..=360.0, h, ThemeEditorMessage::PickerHueChanged)
                .step(1.0_f32)
                .style(theme::channel_slider_style(tokens.accent)),
            text(format!("{h:.0}°"))
                .size(10)
                .font(FONT_REGULAR)
                .color(tokens.text_secondary)
                .width(Length::Fixed(34.0)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let sat_row = row![
            text("S")
                .size(10)
                .font(FONT_REGULAR)
                .color(tokens.text_muted)
                .width(Length::Fixed(14.0)),
            slider(0.0..=100.0, s_pct, ThemeEditorMessage::PickerSatChanged)
                .step(1.0_f32)
                .style(theme::channel_slider_style(tokens.accent)),
            text(format!("{s_pct:.0}%"))
                .size(10)
                .font(FONT_REGULAR)
                .color(tokens.text_secondary)
                .width(Length::Fixed(34.0)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let light_row = row![
            text("L")
                .size(10)
                .font(FONT_REGULAR)
                .color(tokens.text_muted)
                .width(Length::Fixed(14.0)),
            slider(0.0..=100.0, l_pct, ThemeEditorMessage::PickerLightChanged)
                .step(1.0_f32)
                .style(theme::channel_slider_style(tokens.accent)),
            text(format!("{l_pct:.0}%"))
                .size(10)
                .font(FONT_REGULAR)
                .color(tokens.text_secondary)
                .width(Length::Fixed(34.0)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(column![header, hue_row, sat_row, light_row].spacing(6))
            .padding(10)
            .width(Length::Fill)
            .style(theme::theme_editor_subcard)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::{ThemeCatalog, DEFAULT_THEME_ID};

    #[test]
    fn every_color_token_label_has_english_text() {
        // Nomes iguais em inglês não precisam de entrada no catálogo.
        const SAME_IN_ENGLISH: &[&str] = &["Cursor", "Magenta", "Magenta+", "Mag.", "+Mag."];
        for token in orbit_core::theme_editor::ALL_THEME_COLOR_TOKENS {
            for text in [token.label(), token.short_label()] {
                assert!(
                    crate::i18n::has_english(text) || SAME_IN_ENGLISH.contains(&text),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn picker_preserves_hue_when_dragging_saturation_or_lightness_to_extremes() {
        let catalog = ThemeCatalog::builtins_only();
        let dark = catalog.find(DEFAULT_THEME_ID).unwrap();
        let mut editor = ThemeEditorState::new(dark);
        editor.toggle_open(dark);

        editor.toggle_picker(ThemeColorToken::UiAccent);
        assert!(editor.update_picker_hue(140.0));
        assert!(editor.update_picker_sat(0.0));
        assert_eq!(editor.picker_hsl.0, 140.0);

        // Restoring saturation must keep the chosen 140 deg hue (greenish)
        assert!(editor.update_picker_sat(70.0));
        assert!(editor.update_picker_light(50.0));
        let color = editor.draft().token_color(ThemeColorToken::UiAccent);
        assert!(
            color.g > color.r && color.g > color.b,
            "expected green, got {color}"
        );
    }

    #[test]
    fn escape_closes_inline_action_before_picker_and_settings() {
        let catalog = ThemeCatalog::builtins_only();
        let dark = catalog.find(DEFAULT_THEME_ID).unwrap();
        let mut editor = ThemeEditorState::new(dark);
        editor.toggle_open(dark);

        editor.toggle_picker(ThemeColorToken::UiBackground);
        editor.begin_save_as();
        assert!(matches!(
            editor.inline_action(),
            ThemeEditorInlineAction::SaveAs(_)
        ));

        // 1st Esc closes inline SaveAs form
        assert!(editor.handle_escape());
        assert_eq!(*editor.inline_action(), ThemeEditorInlineAction::None);
        assert!(editor.picker_token.is_some());

        // 2nd Esc closes HSL picker
        assert!(editor.handle_escape());
        assert!(editor.picker_token.is_none());

        // 3rd Esc returns false so Settings modal can close
        assert!(!editor.handle_escape());
    }

    #[test]
    fn import_multi_scheme_opens_draft_and_uses_save_as_flow() {
        let catalog = ThemeCatalog::builtins_only();
        let dark = catalog.find(DEFAULT_THEME_ID).unwrap();
        let mut editor = ThemeEditorState::new(dark);

        let multi_json = r##"{
            "schemes": [
                { "name": "Alpha Dark", "background": "#101218", "foreground": "#e0e6f0", "blue": "#4c8dff" },
                { "name": "Beta Light", "background": "#f8f9fb", "foreground": "#1a1f29", "blue": "#1a56db" }
            ]
        }"##;
        let parsed = orbit_core::import_themes_from_str(multi_json, None).unwrap();
        assert!(!editor.handle_import_result(parsed));
        assert_eq!(editor.io_panel(), ThemeIoPanel::Import);
        assert!(!editor.is_open());

        // Choosing the second scheme opens editor as live imported draft
        assert!(editor.select_pending_scheme(1));
        assert!(editor.is_open());
        assert!(editor.has_live_draft());
        assert!(editor.draft().is_imported());
        assert!(!editor.draft().can_overwrite_source());
        assert_eq!(editor.draft().name(), "Beta Light");
        assert_eq!(editor.io_panel(), ThemeIoPanel::None);

        // BeginSaveAs pre-fills exact imported name
        editor.begin_save_as();
        assert_eq!(
            editor.inline_action(),
            &ThemeEditorInlineAction::SaveAs("Beta Light".to_string())
        );

        // Discard reverts back to original theme
        editor.discard();
        assert!(!editor.draft().is_imported());
        assert!(!editor.is_dirty());
        assert_eq!(editor.draft().source_id(), DEFAULT_THEME_ID);
    }

    #[test]
    fn escape_closes_io_panel_when_editor_closed() {
        let catalog = ThemeCatalog::builtins_only();
        let dark = catalog.find(DEFAULT_THEME_ID).unwrap();
        let mut editor = ThemeEditorState::new(dark);

        editor.toggle_export_panel();
        assert_eq!(editor.io_panel(), ThemeIoPanel::Export);
        assert!(editor.handle_escape());
        assert_eq!(editor.io_panel(), ThemeIoPanel::None);
        assert!(!editor.handle_escape());
    }
}
