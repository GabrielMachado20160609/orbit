use crate::i18n::{tr, trf};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde_json::{Map as JsonMap, Value as JsonValue};

use crate::theme::{
    builtin_theme_file, HexColor, ThemeAccentConfig, ThemeAnsiConfig, ThemeAppearance,
    ThemeColorsConfig, ThemeFile, ThemeSemanticConfig, ThemeTerminalConfig, ThemeTextConfig,
    ThemeUiConfig, DEFAULT_THEME_ID, LIGHT_THEME_ID,
};
use crate::theme_editor::WCAG_AA_MIN_CONTRAST;

/// Supported external (and native) color scheme formats for import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeImportFormat {
    OrbitToml,
    WindowsTerminal,
    ITerm2,
    VsCode,
    Alacritty,
}

impl ThemeImportFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::OrbitToml => "Orbit (TOML)",
            Self::WindowsTerminal => "Windows Terminal (JSON)",
            Self::ITerm2 => "iTerm2 (.itermcolors)",
            Self::VsCode => "VS Code (JSON)",
            Self::Alacritty => "Alacritty (TOML)",
        }
    }
}

/// Supported formats when exporting a theme from Orbit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeExportFormat {
    OrbitToml,
    WindowsTerminalJson,
    AlacrittyToml,
}

pub const ALL_EXPORT_FORMATS: &[ThemeExportFormat] = &[
    ThemeExportFormat::OrbitToml,
    ThemeExportFormat::WindowsTerminalJson,
    ThemeExportFormat::AlacrittyToml,
];

impl ThemeExportFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::OrbitToml => "Orbit (.toml)",
            Self::WindowsTerminalJson => "Windows Terminal (.json)",
            Self::AlacrittyToml => "Alacritty (.toml)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::OrbitToml | Self::AlacrittyToml => "toml",
            Self::WindowsTerminalJson => "json",
        }
    }

    pub fn suggested_filename(self, slug: &str) -> String {
        let base = if slug.trim().is_empty() {
            "orbit-theme"
        } else {
            slug.trim()
        };
        match self {
            Self::OrbitToml => format!("{base}.toml"),
            Self::WindowsTerminalJson => format!("{base}.windows-terminal.json"),
            Self::AlacrittyToml => format!("{base}.alacritty.toml"),
        }
    }
}

/// Result of importing a color scheme file or pasted snippet.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeImportResult {
    pub format: ThemeImportFormat,
    /// One or more imported themes (Windows Terminal `settings.json` may contain multiple schemes).
    pub themes: Vec<ThemeFile>,
}

/// Errors produced when parsing or converting an imported color scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeImportError {
    EmptyInput,
    UnsupportedFormat(String),
    ParseError(String),
    InvalidColor { field: String, value: String },
    MissingColors(String),
    Io(String),
}

impl fmt::Display for ThemeImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyInput => {
                f.write_str(tr("Conteúdo vazio. Cole um tema ou selecione um arquivo."))
            }
            Self::UnsupportedFormat(msg) => f.write_str(&trf(
                "Formato de tema não reconhecido: {msg}",
                &[("msg", msg)],
            )),
            Self::ParseError(msg) => f.write_str(&trf(
                "Erro ao interpretar arquivo de tema: {msg}",
                &[("msg", msg)],
            )),
            Self::InvalidColor { field, value } => f.write_str(&trf(
                "Cor inválida em '{field}': '{value}'",
                &[("field", field), ("value", value)],
            )),
            Self::MissingColors(msg) => {
                f.write_str(&trf("Cores obrigatórias ausentes: {msg}", &[("msg", msg)]))
            }
            Self::Io(msg) => f.write_str(&trf("Erro ao ler arquivo: {msg}", &[("msg", msg)])),
        }
    }
}

impl std::error::Error for ThemeImportError {}

/// Import one or more themes from a file on disk, deriving the fallback theme name from the file stem.
pub fn import_themes_from_path(path: &Path) -> Result<ThemeImportResult, ThemeImportError> {
    let raw = std::fs::read_to_string(path).map_err(|err| ThemeImportError::Io(err.to_string()))?;
    let name_hint = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    import_themes_from_str(&raw, name_hint)
}

/// Auto-detect format and convert raw text into one or more Orbit [`ThemeFile`] definitions.
pub fn import_themes_from_str(
    raw: &str,
    name_hint: Option<&str>,
) -> Result<ThemeImportResult, ThemeImportError> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(ThemeImportError::EmptyInput);
    }

    let fallback_name = name_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Tema Importado");

    // 1. XML plist (.itermcolors)
    if trimmed.starts_with('<') {
        let theme = parse_iterm2_plist(trimmed, fallback_name)?;
        return Ok(ThemeImportResult {
            format: ThemeImportFormat::ITerm2,
            themes: vec![theme],
        });
    }

    // 2. JSON / JSONC (Windows Terminal or VS Code)
    // Note: TOML files can also start with `[section]`, so if JSON parsing fails we fall through
    // to TOML before reporting a JSON syntax error.
    let stripped_json = strip_jsonc(trimmed);
    let json_candidate = stripped_json.trim();
    let mut json_parse_err: Option<String> = None;
    if json_candidate.starts_with('{') || json_candidate.starts_with('[') {
        match serde_json::from_str::<JsonValue>(json_candidate) {
            Ok(value) => return parse_json_theme(&value, fallback_name),
            Err(err) => {
                json_parse_err = Some(trf("JSON inválido: {err}", &[("err", &err)]));
            }
        }
    }

    // 3. TOML (Alacritty or Orbit)
    if let Ok(toml_val) = toml::from_str::<toml::Value>(trimmed) {
        if is_alacritty_toml(&toml_val) {
            let theme = parse_alacritty_toml(&toml_val, fallback_name)?;
            return Ok(ThemeImportResult {
                format: ThemeImportFormat::Alacritty,
                themes: vec![theme],
            });
        }
        if let Ok(orbit_theme) = ThemeFile::from_toml_str(trimmed) {
            return Ok(ThemeImportResult {
                format: ThemeImportFormat::OrbitToml,
                themes: vec![orbit_theme],
            });
        }
        return Err(ThemeImportError::UnsupportedFormat(
            tr("TOML não corresponde ao formato Alacritty ([colors.primary]/[colors.normal]) nem Orbit.")
                .to_string(),
        ));
    }

    if let Some(err) = json_parse_err {
        return Err(ThemeImportError::ParseError(err));
    }

    Err(ThemeImportError::UnsupportedFormat(
        "Suportados: Windows Terminal (JSON), iTerm2 (.itermcolors), VS Code (JSON), Alacritty (TOML) e Orbit (TOML)."
            .to_string(),
    ))
}

/// Export an Orbit [`ThemeFile`] to the requested format.
pub fn export_theme(theme: &ThemeFile, format: ThemeExportFormat) -> Result<String, String> {
    match format {
        ThemeExportFormat::OrbitToml => theme.to_documented_toml(),
        ThemeExportFormat::WindowsTerminalJson => export_windows_terminal_json(theme),
        ThemeExportFormat::AlacrittyToml => export_alacritty_toml(theme),
    }
}

/// Export a [`ThemeFile`] as a Windows Terminal color scheme JSON object.
pub fn export_windows_terminal_json(theme: &ThemeFile) -> Result<String, String> {
    let resolved = theme.resolve("export".to_string(), false, None);
    let term_bg = opaque_color(resolved.terminal_bg);
    let term_fg = opaque_color(resolved.terminal_fg);
    let cursor = opaque_color(resolved.terminal_cursor);
    let selection = composite_over(resolved.terminal_selection_bg, term_bg);

    let mut obj = JsonMap::new();
    obj.insert("name".into(), JsonValue::String(theme.name.clone()));
    obj.insert("background".into(), JsonValue::String(term_bg.to_hex()));
    obj.insert("foreground".into(), JsonValue::String(term_fg.to_hex()));
    obj.insert("cursorColor".into(), JsonValue::String(cursor.to_hex()));
    obj.insert(
        "selectionBackground".into(),
        JsonValue::String(selection.to_hex()),
    );

    let ansi = resolved.ansi_16;
    let keys = [
        ("black", ansi[0]),
        ("red", ansi[1]),
        ("green", ansi[2]),
        ("yellow", ansi[3]),
        ("blue", ansi[4]),
        ("purple", ansi[5]),
        ("cyan", ansi[6]),
        ("white", ansi[7]),
        ("brightBlack", ansi[8]),
        ("brightRed", ansi[9]),
        ("brightGreen", ansi[10]),
        ("brightYellow", ansi[11]),
        ("brightBlue", ansi[12]),
        ("brightPurple", ansi[13]),
        ("brightCyan", ansi[14]),
        ("brightWhite", ansi[15]),
    ];
    for (k, c) in keys {
        obj.insert(k.into(), JsonValue::String(opaque_color(c).to_hex()));
    }

    serde_json::to_string_pretty(&JsonValue::Object(obj)).map_err(|err| err.to_string())
}

/// Export a [`ThemeFile`] as an Alacritty TOML color scheme.
pub fn export_alacritty_toml(theme: &ThemeFile) -> Result<String, String> {
    let resolved = theme.resolve("export".to_string(), false, None);
    let term_bg = opaque_color(resolved.terminal_bg);
    let term_fg = opaque_color(resolved.terminal_fg);
    let cursor = opaque_color(resolved.terminal_cursor);
    let cursor_text = cursor.best_on_color(term_bg);
    let selection_bg = composite_over(resolved.terminal_selection_bg, term_bg);
    let ansi = resolved.ansi_16;

    let clean_name = theme.name.replace(['\r', '\n'], " ");
    Ok(format!(
        "# Alacritty color scheme exported from Orbit: {clean_name}\n\
         \n\
         [colors.primary]\n\
         background = \"{}\"\n\
         foreground = \"{}\"\n\
         \n\
         [colors.cursor]\n\
         text = \"{}\"\n\
         cursor = \"{}\"\n\
         \n\
         [colors.selection]\n\
         text = \"{}\"\n\
         background = \"{}\"\n\
         \n\
         [colors.normal]\n\
         black = \"{}\"\n\
         red = \"{}\"\n\
         green = \"{}\"\n\
         yellow = \"{}\"\n\
         blue = \"{}\"\n\
         magenta = \"{}\"\n\
         cyan = \"{}\"\n\
         white = \"{}\"\n\
         \n\
         [colors.bright]\n\
         black = \"{}\"\n\
         red = \"{}\"\n\
         green = \"{}\"\n\
         yellow = \"{}\"\n\
         blue = \"{}\"\n\
         magenta = \"{}\"\n\
         cyan = \"{}\"\n\
         white = \"{}\"\n",
        term_bg.to_hex(),
        term_fg.to_hex(),
        cursor_text.to_hex(),
        cursor.to_hex(),
        term_fg.to_hex(),
        selection_bg.to_hex(),
        opaque_color(ansi[0]).to_hex(),
        opaque_color(ansi[1]).to_hex(),
        opaque_color(ansi[2]).to_hex(),
        opaque_color(ansi[3]).to_hex(),
        opaque_color(ansi[4]).to_hex(),
        opaque_color(ansi[5]).to_hex(),
        opaque_color(ansi[6]).to_hex(),
        opaque_color(ansi[7]).to_hex(),
        opaque_color(ansi[8]).to_hex(),
        opaque_color(ansi[9]).to_hex(),
        opaque_color(ansi[10]).to_hex(),
        opaque_color(ansi[11]).to_hex(),
        opaque_color(ansi[12]).to_hex(),
        opaque_color(ansi[13]).to_hex(),
        opaque_color(ansi[14]).to_hex(),
        opaque_color(ansi[15]).to_hex(),
    ))
}

// ---------------------------------------------------------------------------
// Shared intermediate builder & UI token derivation
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ImportedColorInputs {
    name: String,
    appearance_hint: Option<ThemeAppearance>,
    term_bg: Option<HexColor>,
    term_fg: Option<HexColor>,
    term_cursor: Option<HexColor>,
    term_selection: Option<HexColor>,
    ansi: [Option<HexColor>; 16],
    // Optional explicit UI tokens (e.g. from VS Code themes)
    ui_bg: Option<HexColor>,
    ui_sidebar: Option<HexColor>,
    ui_surface: Option<HexColor>,
    ui_input: Option<HexColor>,
    ui_border: Option<HexColor>,
    ui_text_primary: Option<HexColor>,
    ui_text_secondary: Option<HexColor>,
    ui_accent: Option<HexColor>,
}

impl ImportedColorInputs {
    fn has_any_color(&self) -> bool {
        self.term_bg.is_some()
            || self.term_fg.is_some()
            || self.term_cursor.is_some()
            || self.term_selection.is_some()
            || self.ui_bg.is_some()
            || self.ui_accent.is_some()
            || self.ansi.iter().any(Option::is_some)
    }

    fn build_theme_file(self) -> Result<ThemeFile, ThemeImportError> {
        if !self.has_any_color() {
            return Err(ThemeImportError::MissingColors(
                tr("nenhuma cor de terminal ou interface encontrada").to_string(),
            ));
        }

        let probe_bg = self.term_bg.or(self.ui_bg);
        let is_light = match (probe_bg, self.appearance_hint) {
            (Some(bg), _) => bg.luma() > 0.5,
            (None, Some(ThemeAppearance::Light)) => true,
            (None, Some(ThemeAppearance::Dark)) => false,
            (None, None) => false,
        };

        let base_builtin = builtin_theme_file(if is_light {
            LIGHT_THEME_ID
        } else {
            DEFAULT_THEME_ID
        })
        .expect("built-in default themes always exist");
        let base_ansi = base_builtin.ansi.as_array();

        let term_bg = opaque_color(
            self.term_bg
                .or(self.ui_bg)
                .unwrap_or(base_builtin.colors.bg),
        );
        let term_fg = opaque_color(
            self.term_fg
                .or(self.ui_text_primary)
                .unwrap_or(base_builtin.text.primary),
        );

        let ansi_arr: [HexColor; 16] =
            std::array::from_fn(|i| opaque_color(self.ansi[i].unwrap_or(base_ansi[i])));

        let term_cursor = opaque_color(self.term_cursor.unwrap_or(term_fg));

        // Derive UI background & surfaces from terminal background when not explicitly provided.
        let ui_bg = opaque_color(self.ui_bg.unwrap_or(term_bg));
        let white = HexColor::rgb(255, 255, 255);
        let black = HexColor::rgb(0, 0, 0);

        let ui_sidebar = opaque_color(self.ui_sidebar.unwrap_or_else(|| {
            if is_light {
                ui_bg.blend(black, 0.04)
            } else if ui_bg.luma() < 0.03 {
                ui_bg.blend(white, 0.03)
            } else {
                ui_bg.blend(black, 0.22)
            }
        }));

        let ui_surface = opaque_color(self.ui_surface.unwrap_or_else(|| {
            if is_light {
                if ui_bg.luma() > 0.96 {
                    ui_bg.blend(black, 0.03)
                } else {
                    ui_bg.blend(white, 0.60)
                }
            } else {
                ui_bg.blend(term_fg, 0.06)
            }
        }));

        let ui_surface_alt = if is_light {
            ui_bg.blend(black, 0.07)
        } else {
            ui_surface.blend(term_fg, 0.07)
        };

        let ui_input = opaque_color(self.ui_input.unwrap_or_else(|| {
            if is_light {
                ui_bg.blend(white, 0.70)
            } else {
                ui_bg.blend(black, 0.14)
            }
        }));

        // Accent: explicit UI accent (VS Code) > ANSI blue (if distinguishable) > cursor > bright blue > fallback
        let accent_base = opaque_color(self.ui_accent.unwrap_or_else(|| {
            let ansi_blue = ansi_arr[4];
            if ansi_blue.contrast_ratio(ui_bg) >= 2.2 {
                ansi_blue
            } else if term_cursor.contrast_ratio(ui_bg) >= 2.2 && term_cursor != term_fg {
                term_cursor
            } else if ansi_arr[12].contrast_ratio(ui_bg) >= 2.2 {
                ansi_arr[12]
            } else {
                base_builtin.accent.base
            }
        }));

        let accent_hover = if is_light {
            accent_base.blend(black, 0.12)
        } else {
            accent_base.blend(white, 0.14)
        };
        let accent_pressed = accent_base.blend(black, if is_light { 0.22 } else { 0.18 });

        // Preserve WCAG AA contrast (>= 4.5:1) for UI primary and secondary text.
        let raw_text_primary = opaque_color(self.ui_text_primary.unwrap_or(term_fg));
        let text_primary = ensure_contrast(
            ensure_contrast(raw_text_primary, ui_bg, WCAG_AA_MIN_CONTRAST),
            ui_surface,
            WCAG_AA_MIN_CONTRAST,
        );

        let raw_text_secondary = opaque_color(
            self.ui_text_secondary
                .unwrap_or_else(|| text_primary.blend(ui_bg, 0.24)),
        );
        let text_secondary = ensure_contrast(raw_text_secondary, ui_bg, WCAG_AA_MIN_CONTRAST);
        let text_muted = text_primary.blend(ui_bg, 0.45);

        let term_selection = self
            .term_selection
            .unwrap_or_else(|| accent_base.with_alpha(0.30));

        let border_subtle = self.ui_border.map(opaque_color);

        let clean_name = if self.name.trim().is_empty() {
            "Tema Importado".to_string()
        } else {
            self.name.trim().to_string()
        };

        Ok(ThemeFile {
            name: clean_name,
            appearance: Some(if is_light {
                ThemeAppearance::Light
            } else {
                ThemeAppearance::Dark
            }),
            ui: ThemeUiConfig::default(),
            colors: ThemeColorsConfig {
                bg: ui_bg,
                chrome: None,
                sidebar: ui_sidebar,
                surface: ui_surface,
                surface_alt: ui_surface_alt,
                input: ui_input,
                surface_pressed: None,
                divider: border_subtle.map(|b| ui_bg.blend(b, 0.72)),
                border_subtle,
                border_strong: border_subtle.map(|b| b.blend(text_primary, 0.20)),
                border_active: Some(accent_base),
                backdrop: None,
                shadow: None,
            },
            text: ThemeTextConfig {
                primary: text_primary,
                secondary: text_secondary,
                muted: text_muted,
            },
            accent: ThemeAccentConfig {
                base: accent_base,
                hover: accent_hover,
                pressed: accent_pressed,
                soft: None,
                on_accent: None,
            },
            semantic: ThemeSemanticConfig {
                success: Some(ansi_arr[2]),
                danger: Some(ansi_arr[1]),
                warning: Some(ansi_arr[3]),
                warning_hover: None,
                warning_pressed: None,
                on_warning: None,
            },
            terminal: ThemeTerminalConfig {
                bg: Some(term_bg),
                fg: Some(term_fg),
                cursor: Some(term_cursor),
                selection_bg: Some(term_selection),
            },
            ansi: ThemeAnsiConfig {
                black: ansi_arr[0],
                red: ansi_arr[1],
                green: ansi_arr[2],
                yellow: ansi_arr[3],
                blue: ansi_arr[4],
                magenta: ansi_arr[5],
                cyan: ansi_arr[6],
                white: ansi_arr[7],
                bright_black: ansi_arr[8],
                bright_red: ansi_arr[9],
                bright_green: ansi_arr[10],
                bright_yellow: ansi_arr[11],
                bright_blue: ansi_arr[12],
                bright_magenta: ansi_arr[13],
                bright_cyan: ansi_arr[14],
                bright_white: ansi_arr[15],
            },
        })
    }
}

fn opaque_color(c: HexColor) -> HexColor {
    HexColor::rgb(c.r, c.g, c.b)
}

fn composite_over(fg: HexColor, bg: HexColor) -> HexColor {
    if fg.a == 255 {
        return fg;
    }
    let alpha = f32::from(fg.a) / 255.0;
    bg.blend(opaque_color(fg), alpha)
}

fn ensure_contrast(fg: HexColor, bg: HexColor, min_ratio: f32) -> HexColor {
    if fg.contrast_ratio(bg) >= min_ratio {
        return fg;
    }
    let target = if bg.luma() <= 0.5 {
        HexColor::rgb(255, 255, 255)
    } else {
        HexColor::rgb(17, 19, 24)
    };
    for step in 1..=20 {
        let t = (step as f32) * 0.05;
        let candidate = fg.blend(target, t);
        if candidate.contrast_ratio(bg) >= min_ratio {
            return candidate;
        }
    }
    target
}

fn parse_import_color(field: &str, raw: &str) -> Result<HexColor, ThemeImportError> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        let normalized = format!("#{rest}");
        return HexColor::parse_hex(&normalized).map_err(|_| ThemeImportError::InvalidColor {
            field: field.to_string(),
            value: raw.to_string(),
        });
    }
    HexColor::parse_hex(trimmed).map_err(|_| ThemeImportError::InvalidColor {
        field: field.to_string(),
        value: raw.to_string(),
    })
}

// ---------------------------------------------------------------------------
// JSON / JSONC (Windows Terminal & VS Code)
// ---------------------------------------------------------------------------

/// Strip `//` line comments, `/* ... */` block comments, and trailing commas from JSONC text.
pub fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut no_comments = String::with_capacity(len);
    let mut i = 0;
    let mut in_string = false;

    while i < len {
        let ch = bytes[i];
        if in_string {
            no_comments.push(ch as char);
            if ch == b'\\' && i + 1 < len {
                i += 1;
                no_comments.push(bytes[i] as char);
            } else if ch == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if ch == b'"' {
            in_string = true;
            no_comments.push('"');
            i += 1;
        } else if ch == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
        } else if ch == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    no_comments.push('\n');
                }
                i += 1;
            }
            if i + 1 < len {
                i += 2;
            } else {
                i = len;
            }
        } else {
            // Preserve UTF-8 characters intact
            let s = &input[i..];
            let c = s.chars().next().unwrap();
            no_comments.push(c);
            i += c.len_utf8();
        }
    }

    // Remove trailing commas before '}' or ']' outside string literals.
    let chars: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(no_comments.len());
    let mut idx = 0;
    let mut in_str = false;
    while idx < chars.len() {
        let c = chars[idx];
        if in_str {
            out.push(c);
            if c == '\\' && idx + 1 < chars.len() {
                idx += 1;
                out.push(chars[idx]);
            } else if c == '"' {
                in_str = false;
            }
            idx += 1;
            continue;
        }

        if c == '"' {
            in_str = true;
            out.push(c);
            idx += 1;
        } else if c == ',' {
            let mut look = idx + 1;
            while look < chars.len() && chars[look].is_whitespace() {
                look += 1;
            }
            if look < chars.len() && matches!(chars[look], '}' | ']') {
                // Skip trailing comma
                idx += 1;
            } else {
                out.push(c);
                idx += 1;
            }
        } else {
            out.push(c);
            idx += 1;
        }
    }

    out
}

fn parse_json_theme(
    value: &JsonValue,
    fallback_name: &str,
) -> Result<ThemeImportResult, ThemeImportError> {
    if let Some(arr) = value.as_array() {
        let themes = parse_wt_scheme_array(arr, fallback_name)?;
        return Ok(ThemeImportResult {
            format: ThemeImportFormat::WindowsTerminal,
            themes,
        });
    }

    let obj = value.as_object().ok_or_else(|| {
        ThemeImportError::UnsupportedFormat(
            tr("JSON precisa ser um objeto ou lista de esquemas.").into(),
        )
    })?;

    // Windows Terminal settings.json with "schemes": [...]
    if let Some(schemes_val) = obj.get("schemes") {
        let arr = schemes_val.as_array().ok_or_else(|| {
            ThemeImportError::ParseError(tr("Campo 'schemes' deve ser um array.").into())
        })?;
        let themes = parse_wt_scheme_array(arr, fallback_name)?;
        return Ok(ThemeImportResult {
            format: ThemeImportFormat::WindowsTerminal,
            themes,
        });
    }

    // VS Code theme with "colors": { ... }
    if obj.get("colors").and_then(JsonValue::as_object).is_some() {
        let theme = parse_vscode_theme(obj, fallback_name)?;
        return Ok(ThemeImportResult {
            format: ThemeImportFormat::VsCode,
            themes: vec![theme],
        });
    }

    // Standalone Windows Terminal scheme object
    if looks_like_wt_scheme(obj) {
        let theme = parse_wt_scheme_object(obj, fallback_name)?;
        return Ok(ThemeImportResult {
            format: ThemeImportFormat::WindowsTerminal,
            themes: vec![theme],
        });
    }

    Err(ThemeImportError::UnsupportedFormat(
        tr("JSON não parece um esquema do Windows Terminal nem um tema do VS Code.").to_string(),
    ))
}

fn looks_like_wt_scheme(obj: &JsonMap<String, JsonValue>) -> bool {
    const WT_KEYS: &[&str] = &[
        "background",
        "foreground",
        "cursorColor",
        "selectionBackground",
        "black",
        "purple",
        "brightBlack",
        "brightPurple",
    ];
    WT_KEYS.iter().any(|k| obj.contains_key(*k))
}

fn parse_wt_scheme_array(
    arr: &[JsonValue],
    fallback_name: &str,
) -> Result<Vec<ThemeFile>, ThemeImportError> {
    if arr.is_empty() {
        return Err(ThemeImportError::MissingColors(
            tr("lista 'schemes' está vazia").to_string(),
        ));
    }
    let mut themes = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            ThemeImportError::ParseError(trf(
                "esquema #{idx} em 'schemes' não é um objeto",
                &[("idx", &idx)],
            ))
        })?;
        let item_fallback = if arr.len() == 1 {
            fallback_name.to_string()
        } else {
            format!("{fallback_name} {}", idx + 1)
        };
        themes.push(parse_wt_scheme_object(obj, &item_fallback)?);
    }
    Ok(themes)
}

fn parse_wt_scheme_object(
    obj: &JsonMap<String, JsonValue>,
    fallback_name: &str,
) -> Result<ThemeFile, ThemeImportError> {
    let mut inputs = ImportedColorInputs {
        name: obj
            .get("name")
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_name)
            .to_string(),
        ..Default::default()
    };

    inputs.term_bg = json_opt_color(obj, "background")?;
    inputs.term_fg = json_opt_color(obj, "foreground")?;
    inputs.term_cursor = json_opt_color(obj, "cursorColor")?;
    inputs.term_selection = json_opt_color(obj, "selectionBackground")?;

    let ansi_keys: [(&str, Option<&str>); 16] = [
        ("black", None),
        ("red", None),
        ("green", None),
        ("yellow", None),
        ("blue", None),
        ("purple", Some("magenta")),
        ("cyan", None),
        ("white", None),
        ("brightBlack", None),
        ("brightRed", None),
        ("brightGreen", None),
        ("brightYellow", None),
        ("brightBlue", None),
        ("brightPurple", Some("brightMagenta")),
        ("brightCyan", None),
        ("brightWhite", None),
    ];

    for (idx, (primary, alias)) in ansi_keys.into_iter().enumerate() {
        let c = if obj.contains_key(primary) {
            json_opt_color(obj, primary)?
        } else if let Some(alt) = alias {
            json_opt_color(obj, alt)?
        } else {
            None
        };
        inputs.ansi[idx] = c;
    }

    inputs.build_theme_file()
}

fn parse_vscode_theme(
    obj: &JsonMap<String, JsonValue>,
    fallback_name: &str,
) -> Result<ThemeFile, ThemeImportError> {
    let colors = obj
        .get("colors")
        .and_then(JsonValue::as_object)
        .ok_or_else(|| ThemeImportError::MissingColors("objeto 'colors' ausente".into()))?;

    let appearance_hint = obj
        .get("type")
        .and_then(JsonValue::as_str)
        .map(|s| s.to_ascii_lowercase())
        .and_then(|t| {
            if t.contains("light") {
                Some(ThemeAppearance::Light)
            } else if t.contains("dark") {
                Some(ThemeAppearance::Dark)
            } else {
                None
            }
        });

    let mut inputs = ImportedColorInputs {
        name: obj
            .get("name")
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_name)
            .to_string(),
        appearance_hint,
        ..Default::default()
    };

    let editor_bg = json_opt_color(colors, "editor.background")?;
    let editor_fg =
        json_opt_color(colors, "editor.foreground")?.or(json_opt_color(colors, "foreground")?);

    inputs.ui_bg = editor_bg;
    inputs.ui_text_primary = editor_fg;
    inputs.ui_text_secondary = json_opt_color(colors, "descriptionForeground")?;
    inputs.ui_sidebar = json_opt_color(colors, "sideBar.background")?;
    inputs.ui_surface = json_opt_color(colors, "panel.background")?
        .or(json_opt_color(colors, "editorWidget.background")?)
        .or(json_opt_color(colors, "titleBar.activeBackground")?);
    inputs.ui_input = json_opt_color(colors, "input.background")?;
    inputs.ui_border = json_opt_color(colors, "sideBar.border")?
        .or(json_opt_color(colors, "panel.border")?)
        .or(json_opt_color(colors, "editorGroup.border")?);
    inputs.ui_accent =
        json_opt_color(colors, "focusBorder")?.or(json_opt_color(colors, "button.background")?);

    inputs.term_bg = json_opt_color(colors, "terminal.background")?.or(editor_bg);
    inputs.term_fg = json_opt_color(colors, "terminal.foreground")?.or(editor_fg);
    inputs.term_cursor = json_opt_color(colors, "terminalCursor.foreground")?;
    inputs.term_selection = json_opt_color(colors, "terminal.selectionBackground")?;

    const VSCODE_ANSI_KEYS: [&str; 16] = [
        "terminal.ansiBlack",
        "terminal.ansiRed",
        "terminal.ansiGreen",
        "terminal.ansiYellow",
        "terminal.ansiBlue",
        "terminal.ansiMagenta",
        "terminal.ansiCyan",
        "terminal.ansiWhite",
        "terminal.ansiBrightBlack",
        "terminal.ansiBrightRed",
        "terminal.ansiBrightGreen",
        "terminal.ansiBrightYellow",
        "terminal.ansiBrightBlue",
        "terminal.ansiBrightMagenta",
        "terminal.ansiBrightCyan",
        "terminal.ansiBrightWhite",
    ];

    for (idx, key) in VSCODE_ANSI_KEYS.into_iter().enumerate() {
        inputs.ansi[idx] = json_opt_color(colors, key)?;
    }

    inputs.build_theme_file()
}

fn json_opt_color(
    obj: &JsonMap<String, JsonValue>,
    key: &str,
) -> Result<Option<HexColor>, ThemeImportError> {
    let Some(val) = obj.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(raw) = val.as_str() else {
        return Err(ThemeImportError::InvalidColor {
            field: key.to_string(),
            value: val.to_string(),
        });
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    parse_import_color(key, trimmed).map(Some)
}

// ---------------------------------------------------------------------------
// Alacritty TOML
// ---------------------------------------------------------------------------

fn is_alacritty_toml(val: &toml::Value) -> bool {
    let Some(colors) = val.get("colors").and_then(toml::Value::as_table) else {
        return false;
    };
    ["primary", "normal", "bright", "cursor", "selection"]
        .iter()
        .any(|sec| colors.get(*sec).and_then(toml::Value::as_table).is_some())
}

fn parse_alacritty_toml(
    val: &toml::Value,
    fallback_name: &str,
) -> Result<ThemeFile, ThemeImportError> {
    let colors = val
        .get("colors")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| ThemeImportError::MissingColors(tr("seção [colors] ausente").into()))?;

    let mut inputs = ImportedColorInputs {
        name: fallback_name.to_string(),
        ..Default::default()
    };

    if let Some(primary) = colors.get("primary").and_then(toml::Value::as_table) {
        inputs.term_bg = toml_opt_color(primary, "background", "colors.primary.background")?;
        inputs.term_fg = toml_opt_color(primary, "foreground", "colors.primary.foreground")?;
    }

    if let Some(cursor) = colors.get("cursor").and_then(toml::Value::as_table) {
        inputs.term_cursor =
            toml_opt_alacritty_special_color(cursor, "cursor", "colors.cursor.cursor")?;
    }

    if let Some(selection) = colors.get("selection").and_then(toml::Value::as_table) {
        inputs.term_selection = toml_opt_alacritty_special_color(
            selection,
            "background",
            "colors.selection.background",
        )?;
    }

    const ANSI_NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];

    if let Some(normal) = colors.get("normal").and_then(toml::Value::as_table) {
        for (i, key) in ANSI_NAMES.into_iter().enumerate() {
            inputs.ansi[i] = toml_opt_color(normal, key, &format!("colors.normal.{key}"))?;
        }
    }

    if let Some(bright) = colors.get("bright").and_then(toml::Value::as_table) {
        for (i, key) in ANSI_NAMES.into_iter().enumerate() {
            inputs.ansi[8 + i] = toml_opt_color(bright, key, &format!("colors.bright.{key}"))?;
        }
    }

    inputs.build_theme_file()
}

fn toml_opt_color(
    table: &toml::map::Map<String, toml::Value>,
    key: &str,
    field_label: &str,
) -> Result<Option<HexColor>, ThemeImportError> {
    let Some(val) = table.get(key) else {
        return Ok(None);
    };
    let Some(raw) = val.as_str() else {
        return Err(ThemeImportError::InvalidColor {
            field: field_label.to_string(),
            value: val.to_string(),
        });
    };
    parse_import_color(field_label, raw).map(Some)
}

fn toml_opt_alacritty_special_color(
    table: &toml::map::Map<String, toml::Value>,
    key: &str,
    field_label: &str,
) -> Result<Option<HexColor>, ThemeImportError> {
    let Some(val) = table.get(key) else {
        return Ok(None);
    };
    let Some(raw) = val.as_str() else {
        return Err(ThemeImportError::InvalidColor {
            field: field_label.to_string(),
            value: val.to_string(),
        });
    };
    if raw.eq_ignore_ascii_case("CellBackground") || raw.eq_ignore_ascii_case("CellForeground") {
        return Ok(None);
    }
    parse_import_color(field_label, raw).map(Some)
}

// ---------------------------------------------------------------------------
// iTerm2 (.itermcolors XML plist)
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum PlistValue {
    Dict(BTreeMap<String, PlistValue>),
    Real(f64),
    Integer(i64),
    String(String),
    Other,
}

fn parse_iterm2_plist(xml: &str, fallback_name: &str) -> Result<ThemeFile, ThemeImportError> {
    let mut parser = PlistXmlParser::new(xml);
    let root = parser.parse_root_dict()?;

    let mut inputs = ImportedColorInputs {
        name: fallback_name.to_string(),
        ..Default::default()
    };

    inputs.term_bg = plist_opt_color(&root, "Background Color")?;
    inputs.term_fg = plist_opt_color(&root, "Foreground Color")?;
    inputs.term_cursor = plist_opt_color(&root, "Cursor Color")?;
    inputs.term_selection = plist_opt_color(&root, "Selection Color")?;

    for (idx, slot) in inputs.ansi.iter_mut().enumerate() {
        let key = format!("Ansi {idx} Color");
        *slot = plist_opt_color(&root, &key)?;
    }

    inputs.build_theme_file()
}

fn plist_opt_color(
    root: &BTreeMap<String, PlistValue>,
    key: &str,
) -> Result<Option<HexColor>, ThemeImportError> {
    let Some(entry) = root.get(key) else {
        return Ok(None);
    };
    let PlistValue::Dict(map) = entry else {
        return Err(ThemeImportError::InvalidColor {
            field: key.to_string(),
            value: tr("esperado <dict> de componentes RGB").to_string(),
        });
    };

    let r = plist_component(map, "Red Component", key)?;
    let g = plist_component(map, "Green Component", key)?;
    let b = plist_component(map, "Blue Component", key)?;
    let a = if map.contains_key("Alpha Component") {
        plist_component(map, "Alpha Component", key)?
    } else {
        255
    };

    Ok(Some(HexColor::rgba(r, g, b, a)))
}

fn plist_component(
    map: &BTreeMap<String, PlistValue>,
    comp_key: &str,
    color_key: &str,
) -> Result<u8, ThemeImportError> {
    let val = map
        .get(comp_key)
        .ok_or_else(|| ThemeImportError::InvalidColor {
            field: format!("{color_key}.{comp_key}"),
            value: "ausente".to_string(),
        })?;

    let f = match val {
        PlistValue::Real(v) => *v,
        PlistValue::Integer(i) => *i as f64,
        PlistValue::String(s) => {
            s.trim()
                .parse::<f64>()
                .map_err(|_| ThemeImportError::InvalidColor {
                    field: format!("{color_key}.{comp_key}"),
                    value: s.clone(),
                })?
        }
        _ => {
            return Err(ThemeImportError::InvalidColor {
                field: format!("{color_key}.{comp_key}"),
                value: "tipo inesperado".to_string(),
            });
        }
    };

    if !f.is_finite() || !(0.0..=1.0).contains(&f) {
        return Err(ThemeImportError::InvalidColor {
            field: format!("{color_key}.{comp_key}"),
            value: format!("{f} (esperado 0.0..=1.0)"),
        });
    }

    Ok((f * 255.0).round() as u8)
}

struct PlistXmlParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> PlistXmlParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            let trimmed_len = self.rest().len() - self.rest().trim_start().len();
            self.pos += trimmed_len;
            if self.rest().starts_with("<!--") {
                if let Some(end) = self.rest().find("-->") {
                    self.pos += end + 3;
                    continue;
                }
            }
            if self.rest().starts_with("<?") {
                if let Some(end) = self.rest().find("?>") {
                    self.pos += end + 2;
                    continue;
                }
            }
            if self.rest().starts_with("<!") {
                if let Some(end) = self.rest().find('>') {
                    self.pos += end + 1;
                    continue;
                }
            }
            break;
        }
    }

    fn parse_root_dict(&mut self) -> Result<BTreeMap<String, PlistValue>, ThemeImportError> {
        self.skip_ws_and_comments();
        if self.rest().starts_with("<plist") {
            let close = self.rest().find('>').ok_or_else(|| {
                ThemeImportError::ParseError(tr("tag <plist> não fechada").into())
            })?;
            self.pos += close + 1;
            self.skip_ws_and_comments();
        }
        match self.parse_value()? {
            PlistValue::Dict(map) => Ok(map),
            _ => Err(ThemeImportError::ParseError(
                tr("plist .itermcolors deve conter um <dict> raiz").into(),
            )),
        }
    }

    fn read_tag(&mut self) -> Result<(String, bool, bool), ThemeImportError> {
        self.skip_ws_and_comments();
        if !self.rest().starts_with('<') {
            return Err(ThemeImportError::ParseError(
                tr("esperada tag XML em .itermcolors").into(),
            ));
        }
        let close = self
            .rest()
            .find('>')
            .ok_or_else(|| ThemeImportError::ParseError(tr("tag XML não fechada").into()))?;
        let raw_inner = self.rest()[1..close].trim();
        self.pos += close + 1;

        let is_closing = raw_inner.starts_with('/');
        let is_self_closing = raw_inner.ends_with('/');
        let clean = raw_inner
            .trim_start_matches('/')
            .trim_end_matches('/')
            .trim();
        let name = clean.split_whitespace().next().unwrap_or("").to_string();
        Ok((name, is_closing, is_self_closing))
    }

    fn read_text_until_close(&mut self, expected_tag: &str) -> Result<String, ThemeImportError> {
        let close_marker = format!("</{expected_tag}>");
        let end = self.rest().find(&close_marker).ok_or_else(|| {
            ThemeImportError::ParseError(trf(
                "tag de fechamento </{tag}> ausente",
                &[("tag", &expected_tag)],
            ))
        })?;
        let raw_text = &self.rest()[..end];
        self.pos += end + close_marker.len();
        Ok(unescape_xml(raw_text))
    }

    fn parse_value(&mut self) -> Result<PlistValue, ThemeImportError> {
        let (tag, is_closing, is_self_closing) = self.read_tag()?;
        if is_closing {
            return Err(ThemeImportError::ParseError(trf(
                "tag de fechamento inesperada </{tag}>",
                &[("tag", &tag)],
            )));
        }

        match tag.as_str() {
            "dict" => {
                let mut map = BTreeMap::new();
                if is_self_closing {
                    return Ok(PlistValue::Dict(map));
                }
                loop {
                    self.skip_ws_and_comments();
                    if self.rest().starts_with("</dict>") {
                        self.pos += "</dict>".len();
                        break;
                    }
                    let (ktag, kclose, kself) = self.read_tag()?;
                    if ktag != "key" || kclose || kself {
                        return Err(ThemeImportError::ParseError(trf(
                            "esperada tag <key> dentro de <dict>, encontrado <{tag}>",
                            &[("tag", &ktag)],
                        )));
                    }
                    let key_name = self.read_text_until_close("key")?;
                    let value = self.parse_value()?;
                    map.insert(key_name, value);
                }
                Ok(PlistValue::Dict(map))
            }
            "real" => {
                if is_self_closing {
                    return Err(ThemeImportError::ParseError(tr("tag <real/> vazia").into()));
                }
                let text = self.read_text_until_close("real")?;
                let num =
                    text.trim()
                        .parse::<f64>()
                        .map_err(|_| ThemeImportError::InvalidColor {
                            field: "real".into(),
                            value: text,
                        })?;
                Ok(PlistValue::Real(num))
            }
            "integer" => {
                if is_self_closing {
                    return Err(ThemeImportError::ParseError(
                        tr("tag <integer/> vazia").into(),
                    ));
                }
                let text = self.read_text_until_close("integer")?;
                let num =
                    text.trim()
                        .parse::<i64>()
                        .map_err(|_| ThemeImportError::InvalidColor {
                            field: "integer".into(),
                            value: text,
                        })?;
                Ok(PlistValue::Integer(num))
            }
            "string" => {
                if is_self_closing {
                    return Ok(PlistValue::String(String::new()));
                }
                let text = self.read_text_until_close("string")?;
                Ok(PlistValue::String(text))
            }
            "true" | "false" => {
                if !is_self_closing {
                    let _ = self.read_text_until_close(&tag)?;
                }
                Ok(PlistValue::Other)
            }
            "array" => {
                if !is_self_closing {
                    loop {
                        self.skip_ws_and_comments();
                        if self.rest().starts_with("</array>") {
                            self.pos += "</array>".len();
                            break;
                        }
                        let _ = self.parse_value()?;
                    }
                }
                Ok(PlistValue::Other)
            }
            other => {
                if !is_self_closing {
                    let _ = self.read_text_until_close(other)?;
                }
                Ok(PlistValue::Other)
            }
        }
    }
}

fn unescape_xml(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;

    const WT_SINGLE_FIXTURE: &str = r##"{
        "name": "Campbell Custom",
        "background": "#0c0c0c",
        "foreground": "#cccccc",
        "cursorColor": "#ffffff",
        "selectionBackground": "#264f78",
        "black": "#0c0c0c",
        "red": "#c50f1f",
        "green": "#13a10e",
        "yellow": "#c19c00",
        "blue": "#0037da",
        "purple": "#881798",
        "cyan": "#3a96dd",
        "white": "#cccccc",
        "brightBlack": "#767676",
        "brightRed": "#e74856",
        "brightGreen": "#16c60c",
        "brightYellow": "#f9f1a5",
        "brightBlue": "#3b78ff",
        "brightPurple": "#b4009e",
        "brightCyan": "#61d6d6",
        "brightWhite": "#f2f2f2"
    }"##;

    const WT_MULTI_FIXTURE: &str = r##"{
        // Windows Terminal settings.json excerpt
        "schemes": [
            {
                "name": "Scheme One",
                "background": "#10141a",
                "foreground": "#e6edf3",
                "blue": "#58a6ff",
                "red": "#ff7b72",
            },
            {
                "name": "Scheme Light",
                "background": "#fafafa",
                "foreground": "#1f2328",
                "blue": "#0969da",
                "green": "#1a7f37",
            },
        ]
    }"##;

    const ITERM2_FIXTURE: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Ansi 0 Color</key>
    <dict>
        <key>Red Component</key><real>0.0</real>
        <key>Green Component</key><real>0.0</real>
        <key>Blue Component</key><real>0.0</real>
    </dict>
    <key>Ansi 1 Color</key>
    <dict>
        <key>Red Component</key><real>0.8</real>
        <key>Green Component</key><real>0.2</real>
        <key>Blue Component</key><real>0.2</real>
    </dict>
    <key>Ansi 4 Color</key>
    <dict>
        <key>Red Component</key><real>0.2</real>
        <key>Green Component</key><real>0.5</real>
        <key>Blue Component</key><real>0.9</real>
    </dict>
    <key>Background Color</key>
    <dict>
        <key>Red Component</key><real>0.0705882353</real>
        <key>Green Component</key><real>0.0823529412</real>
        <key>Blue Component</key><real>0.1098039216</real>
    </dict>
    <key>Foreground Color</key>
    <dict>
        <key>Red Component</key><real>0.9</real>
        <key>Green Component</key><real>0.92</real>
        <key>Blue Component</key><real>0.95</real>
    </dict>
    <key>Cursor Color</key>
    <dict>
        <key>Red Component</key><real>0.3</real>
        <key>Green Component</key><real>0.6</real>
        <key>Blue Component</key><real>1.0</real>
    </dict>
    <key>Selection Color</key>
    <dict>
        <key>Red Component</key><real>0.15</real>
        <key>Green Component</key><real>0.31</real>
        <key>Blue Component</key><real>0.47</real>
        <key>Alpha Component</key><real>0.5</real>
    </dict>
</dict>
</plist>"##;

    const VSCODE_FIXTURE: &str = r##"{
        // VS Code JSONC theme with comments and trailing commas
        "name": "Tokyo Night Mini",
        "type": "dark",
        "colors": {
            "editor.background": "#1a1b26",
            "editor.foreground": "#c0caf5",
            "sideBar.background": "#16161e",
            "focusBorder": "#7aa2f7",
            "button.background": "#3d59a1",
            "terminal.background": "#15161e",
            "terminal.foreground": "#a9b1d6",
            "terminalCursor.foreground": "#c0caf5",
            "terminal.selectionBackground": "#28345780",
            "terminal.ansiBlack": "#15161e",
            "terminal.ansiRed": "#f7768e",
            "terminal.ansiGreen": "#9ece6a",
            "terminal.ansiYellow": "#e0af68",
            "terminal.ansiBlue": "#7aa2f7",
            "terminal.ansiMagenta": "#bb9af7",
            "terminal.ansiCyan": "#7dcfff",
            "terminal.ansiWhite": "#a9b1d6",
            "terminal.ansiBrightBlack": "#414868",
            "terminal.ansiBrightBlue": "#7aa2f7", // trailing comma next
        },
    }"##;

    const ALACRITTY_FIXTURE: &str = r##"
[colors.primary]
background = "#1d2021"
foreground = "#ebdbb2"

[colors.cursor]
text = "CellBackground"
cursor = "#fabd2f"

[colors.selection]
text = "CellForeground"
background = "#504945"

[colors.normal]
black = "0x282828"
red = "#cc241d"
green = "#98971a"
yellow = "#d79921"
blue = "#458588"
magenta = "#b16286"
cyan = "#689d6a"
white = "#a89984"

[colors.bright]
black = "#928374"
red = "#fb4934"
green = "#b8bb26"
yellow = "#fabd2f"
blue = "#83a598"
magenta = "#d3869b"
cyan = "#8ec07c"
white = "#ebdbb2"
"##;

    #[test]
    fn imports_windows_terminal_single_scheme_and_derives_ui_contrast() {
        let res = import_themes_from_str(WT_SINGLE_FIXTURE, None).unwrap();
        assert_eq!(res.format, ThemeImportFormat::WindowsTerminal);
        assert_eq!(res.themes.len(), 1);
        let t = &res.themes[0];
        assert_eq!(t.name, "Campbell Custom");
        assert_eq!(t.terminal.bg, Some(HexColor::rgb(0x0c, 0x0c, 0x0c)));
        assert_eq!(t.terminal.fg, Some(HexColor::rgb(0xcc, 0xcc, 0xcc)));
        assert_eq!(t.ansi.magenta, HexColor::rgb(0x88, 0x17, 0x98));
        assert_eq!(t.ansi.bright_blue, HexColor::rgb(0x3b, 0x78, 0xff));
        // UI tokens derived with readable contrast
        assert!(t.text.primary.contrast_ratio(t.colors.bg) >= WCAG_AA_MIN_CONTRAST);
        assert!(t.text.secondary.contrast_ratio(t.colors.bg) >= WCAG_AA_MIN_CONTRAST);
    }

    #[test]
    fn imports_windows_terminal_multiple_schemes() {
        let res = import_themes_from_str(WT_MULTI_FIXTURE, Some("settings")).unwrap();
        assert_eq!(res.format, ThemeImportFormat::WindowsTerminal);
        assert_eq!(res.themes.len(), 2);
        assert_eq!(res.themes[0].name, "Scheme One");
        assert_eq!(res.themes[0].appearance, Some(ThemeAppearance::Dark));
        assert_eq!(res.themes[1].name, "Scheme Light");
        assert_eq!(res.themes[1].appearance, Some(ThemeAppearance::Light));
    }

    #[test]
    fn imports_iterm2_plist_colors() {
        let res = import_themes_from_str(ITERM2_FIXTURE, Some("Dracula")).unwrap();
        assert_eq!(res.format, ThemeImportFormat::ITerm2);
        assert_eq!(res.themes.len(), 1);
        let t = &res.themes[0];
        assert_eq!(t.name, "Dracula");
        assert_eq!(t.terminal.bg, Some(HexColor::rgb(18, 21, 28)));
        assert_eq!(t.ansi.black, HexColor::rgb(0, 0, 0));
        assert_eq!(t.ansi.red, HexColor::rgb(204, 51, 51));
        assert_eq!(t.ansi.blue, HexColor::rgb(51, 128, 230));
        assert_eq!(t.accent.base, HexColor::rgb(51, 128, 230));
        assert_eq!(t.terminal.selection_bg.unwrap().a, 128);
    }

    #[test]
    fn imports_vscode_jsonc_theme_with_comments_and_trailing_commas() {
        let res = import_themes_from_str(VSCODE_FIXTURE, None).unwrap();
        assert_eq!(res.format, ThemeImportFormat::VsCode);
        assert_eq!(res.themes.len(), 1);
        let t = &res.themes[0];
        assert_eq!(t.name, "Tokyo Night Mini");
        assert_eq!(t.colors.bg, HexColor::rgb(0x1a, 0x1b, 0x26));
        assert_eq!(t.colors.sidebar, HexColor::rgb(0x16, 0x16, 0x1e));
        assert_eq!(t.accent.base, HexColor::rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(t.terminal.bg, Some(HexColor::rgb(0x15, 0x16, 0x1e)));
        assert_eq!(t.ansi.red, HexColor::rgb(0xf7, 0x76, 0x8e));
        assert_eq!(
            t.terminal.selection_bg,
            Some(HexColor::rgba(0x28, 0x34, 0x57, 0x80))
        );
    }

    #[test]
    fn imports_alacritty_toml_including_0x_hex_and_cell_keywords() {
        let res = import_themes_from_str(ALACRITTY_FIXTURE, Some("Gruvbox")).unwrap();
        assert_eq!(res.format, ThemeImportFormat::Alacritty);
        assert_eq!(res.themes.len(), 1);
        let t = &res.themes[0];
        assert_eq!(t.name, "Gruvbox");
        assert_eq!(t.terminal.bg, Some(HexColor::rgb(0x1d, 0x20, 0x21)));
        assert_eq!(t.terminal.fg, Some(HexColor::rgb(0xeb, 0xdb, 0xb2)));
        assert_eq!(t.terminal.cursor, Some(HexColor::rgb(0xfa, 0xbd, 0x2f)));
        assert_eq!(t.ansi.black, HexColor::rgb(0x28, 0x28, 0x28));
        assert_eq!(t.ansi.bright_yellow, HexColor::rgb(0xfa, 0xbd, 0x2f));
    }

    #[test]
    fn rejects_invalid_inputs_and_malformed_colors() {
        assert_eq!(
            import_themes_from_str("   \n\t ", None),
            Err(ThemeImportError::EmptyInput)
        );
        assert!(matches!(
            import_themes_from_str("not valid anything :::", None),
            Err(ThemeImportError::UnsupportedFormat(_))
        ));
        assert!(matches!(
            import_themes_from_str(r#"{"background": "not-a-hex"}"#, None),
            Err(ThemeImportError::InvalidColor { .. })
        ));
        assert!(matches!(
            import_themes_from_str(
                r#"<plist><dict><key>Background Color</key><dict>
                    <key>Red Component</key><real>1.5</real>
                    <key>Green Component</key><real>0.2</real>
                    <key>Blue Component</key><real>0.2</real>
                </dict></dict></plist>"#,
                None
            ),
            Err(ThemeImportError::InvalidColor { .. })
        ));
        assert!(matches!(
            import_themes_from_str("[colors.primary]\nbackground = \"#12345\"\n", None),
            Err(ThemeImportError::InvalidColor { .. })
        ));
    }

    #[test]
    fn roundtrip_export_then_import_all_formats() {
        let original = builtin_theme_file(DEFAULT_THEME_ID).unwrap();

        // 1. Orbit TOML roundtrip
        let toml_out = export_theme(&original, ThemeExportFormat::OrbitToml).unwrap();
        let re_orbit = import_themes_from_str(&toml_out, None).unwrap();
        assert_eq!(re_orbit.format, ThemeImportFormat::OrbitToml);
        assert_eq!(re_orbit.themes[0], original);

        // 2. Windows Terminal JSON roundtrip
        let wt_out = export_theme(&original, ThemeExportFormat::WindowsTerminalJson).unwrap();
        let re_wt = import_themes_from_str(&wt_out, None).unwrap();
        assert_eq!(re_wt.format, ThemeImportFormat::WindowsTerminal);
        let wt_theme = &re_wt.themes[0];
        assert_eq!(wt_theme.name, original.name);
        assert_eq!(wt_theme.ansi, original.ansi);
        assert_eq!(
            wt_theme.terminal.bg.unwrap(),
            original.terminal.bg.unwrap_or(original.colors.bg)
        );
        assert_eq!(
            wt_theme.terminal.fg.unwrap(),
            original.terminal.fg.unwrap_or(original.text.primary)
        );

        // 3. Alacritty TOML roundtrip
        let ala_out = export_theme(&original, ThemeExportFormat::AlacrittyToml).unwrap();
        let re_ala = import_themes_from_str(&ala_out, Some(&original.name)).unwrap();
        assert_eq!(re_ala.format, ThemeImportFormat::Alacritty);
        let ala_theme = &re_ala.themes[0];
        assert_eq!(ala_theme.name, original.name);
        assert_eq!(ala_theme.ansi, original.ansi);
        assert_eq!(
            ala_theme.terminal.bg.unwrap(),
            original.terminal.bg.unwrap_or(original.colors.bg)
        );
        assert_eq!(
            ala_theme.terminal.fg.unwrap(),
            original.terminal.fg.unwrap_or(original.text.primary)
        );
    }

    #[test]
    fn strip_jsonc_preserves_urls_inside_strings() {
        let raw = r#"{ "url": "https://example.com//path", /* comment */ "a": 1, }"#;
        let cleaned = strip_jsonc(raw);
        let parsed: JsonValue = serde_json::from_str(&cleaned).unwrap();
        assert_eq!(parsed["url"], "https://example.com//path");
        assert_eq!(parsed["a"], 1);
    }
}
