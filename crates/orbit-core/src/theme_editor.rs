use crate::i18n::{tr, trf};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::storage::atomic_write;
use crate::theme::{
    builtin_theme_file, is_builtin_theme_id, normalize_theme_id, HexColor, ResolvedTheme,
    ThemeAppearance, ThemeFile, BUILTIN_THEME_IDS, DEFAULT_THEME_ID,
};

/// WCAG 2.1 AA minimum contrast ratio for normal body text.
pub const WCAG_AA_MIN_CONTRAST: f32 = 4.5;

/// Logical section grouping for editable color tokens in the theme editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemeTokenGroup {
    Interface,
    Terminal,
    Ansi,
}

/// Editable color token exposed by the in-app theme editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThemeColorToken {
    // Interface (8 tokens)
    UiBackground,
    UiSidebar,
    UiSurface,
    UiSurfaceAlt,
    UiTextPrimary,
    UiTextSecondary,
    UiAccent,
    UiBorder,
    // Terminal (4 tokens)
    TerminalBg,
    TerminalFg,
    TerminalCursor,
    TerminalSelection,
    // ANSI 16 palette (8 normal + 8 bright)
    AnsiBlack,
    AnsiRed,
    AnsiGreen,
    AnsiYellow,
    AnsiBlue,
    AnsiMagenta,
    AnsiCyan,
    AnsiWhite,
    AnsiBrightBlack,
    AnsiBrightRed,
    AnsiBrightGreen,
    AnsiBrightYellow,
    AnsiBrightBlue,
    AnsiBrightMagenta,
    AnsiBrightCyan,
    AnsiBrightWhite,
}

pub const INTERFACE_TOKENS: &[ThemeColorToken] = &[
    ThemeColorToken::UiBackground,
    ThemeColorToken::UiSidebar,
    ThemeColorToken::UiSurface,
    ThemeColorToken::UiSurfaceAlt,
    ThemeColorToken::UiTextPrimary,
    ThemeColorToken::UiTextSecondary,
    ThemeColorToken::UiAccent,
    ThemeColorToken::UiBorder,
];

pub const TERMINAL_TOKENS: &[ThemeColorToken] = &[
    ThemeColorToken::TerminalBg,
    ThemeColorToken::TerminalFg,
    ThemeColorToken::TerminalCursor,
    ThemeColorToken::TerminalSelection,
];

pub const ANSI_NORMAL_TOKENS: &[ThemeColorToken] = &[
    ThemeColorToken::AnsiBlack,
    ThemeColorToken::AnsiRed,
    ThemeColorToken::AnsiGreen,
    ThemeColorToken::AnsiYellow,
    ThemeColorToken::AnsiBlue,
    ThemeColorToken::AnsiMagenta,
    ThemeColorToken::AnsiCyan,
    ThemeColorToken::AnsiWhite,
];

pub const ANSI_BRIGHT_TOKENS: &[ThemeColorToken] = &[
    ThemeColorToken::AnsiBrightBlack,
    ThemeColorToken::AnsiBrightRed,
    ThemeColorToken::AnsiBrightGreen,
    ThemeColorToken::AnsiBrightYellow,
    ThemeColorToken::AnsiBrightBlue,
    ThemeColorToken::AnsiBrightMagenta,
    ThemeColorToken::AnsiBrightCyan,
    ThemeColorToken::AnsiBrightWhite,
];

pub const ALL_THEME_COLOR_TOKENS: &[ThemeColorToken] = &[
    ThemeColorToken::UiBackground,
    ThemeColorToken::UiSidebar,
    ThemeColorToken::UiSurface,
    ThemeColorToken::UiSurfaceAlt,
    ThemeColorToken::UiTextPrimary,
    ThemeColorToken::UiTextSecondary,
    ThemeColorToken::UiAccent,
    ThemeColorToken::UiBorder,
    ThemeColorToken::TerminalBg,
    ThemeColorToken::TerminalFg,
    ThemeColorToken::TerminalCursor,
    ThemeColorToken::TerminalSelection,
    ThemeColorToken::AnsiBlack,
    ThemeColorToken::AnsiRed,
    ThemeColorToken::AnsiGreen,
    ThemeColorToken::AnsiYellow,
    ThemeColorToken::AnsiBlue,
    ThemeColorToken::AnsiMagenta,
    ThemeColorToken::AnsiCyan,
    ThemeColorToken::AnsiWhite,
    ThemeColorToken::AnsiBrightBlack,
    ThemeColorToken::AnsiBrightRed,
    ThemeColorToken::AnsiBrightGreen,
    ThemeColorToken::AnsiBrightYellow,
    ThemeColorToken::AnsiBrightBlue,
    ThemeColorToken::AnsiBrightMagenta,
    ThemeColorToken::AnsiBrightCyan,
    ThemeColorToken::AnsiBrightWhite,
];

impl ThemeColorToken {
    pub fn group(self) -> ThemeTokenGroup {
        match self {
            Self::UiBackground
            | Self::UiSidebar
            | Self::UiSurface
            | Self::UiSurfaceAlt
            | Self::UiTextPrimary
            | Self::UiTextSecondary
            | Self::UiAccent
            | Self::UiBorder => ThemeTokenGroup::Interface,
            Self::TerminalBg
            | Self::TerminalFg
            | Self::TerminalCursor
            | Self::TerminalSelection => ThemeTokenGroup::Terminal,
            Self::AnsiBlack
            | Self::AnsiRed
            | Self::AnsiGreen
            | Self::AnsiYellow
            | Self::AnsiBlue
            | Self::AnsiMagenta
            | Self::AnsiCyan
            | Self::AnsiWhite
            | Self::AnsiBrightBlack
            | Self::AnsiBrightRed
            | Self::AnsiBrightGreen
            | Self::AnsiBrightYellow
            | Self::AnsiBrightBlue
            | Self::AnsiBrightMagenta
            | Self::AnsiBrightCyan
            | Self::AnsiBrightWhite => ThemeTokenGroup::Ansi,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::UiBackground => "Fundo",
            Self::UiSidebar => "Barra lateral",
            Self::UiSurface => "Superfície",
            Self::UiSurfaceAlt => "Superfície alt.",
            Self::UiTextPrimary => "Texto",
            Self::UiTextSecondary => "Texto secundário",
            Self::UiAccent => "Acento",
            Self::UiBorder => "Borda",
            Self::TerminalBg => "Fundo",
            Self::TerminalFg => "Texto",
            Self::TerminalCursor => "Cursor",
            Self::TerminalSelection => "Seleção",
            Self::AnsiBlack => "Preto",
            Self::AnsiRed => "Vermelho",
            Self::AnsiGreen => "Verde",
            Self::AnsiYellow => "Amarelo",
            Self::AnsiBlue => "Azul",
            Self::AnsiMagenta => "Magenta",
            Self::AnsiCyan => "Ciano",
            Self::AnsiWhite => "Branco",
            Self::AnsiBrightBlack => "Cinza (Preto+)",
            Self::AnsiBrightRed => "Vermelho+",
            Self::AnsiBrightGreen => "Verde+",
            Self::AnsiBrightYellow => "Amarelo+",
            Self::AnsiBrightBlue => "Azul+",
            Self::AnsiBrightMagenta => "Magenta+",
            Self::AnsiBrightCyan => "Ciano+",
            Self::AnsiBrightWhite => "Branco+",
        }
    }

    /// Compact label for tight 8x2 ANSI swatches.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::AnsiBlack => "Preto",
            Self::AnsiRed => "Verm.",
            Self::AnsiGreen => "Verde",
            Self::AnsiYellow => "Amar.",
            Self::AnsiBlue => "Azul",
            Self::AnsiMagenta => "Mag.",
            Self::AnsiCyan => "Ciano",
            Self::AnsiWhite => "Branco",
            Self::AnsiBrightBlack => "+Preto",
            Self::AnsiBrightRed => "+Verm.",
            Self::AnsiBrightGreen => "+Verde",
            Self::AnsiBrightYellow => "+Amar.",
            Self::AnsiBrightBlue => "+Azul",
            Self::AnsiBrightMagenta => "+Mag.",
            Self::AnsiBrightCyan => "+Ciano",
            Self::AnsiBrightWhite => "+Branco",
            _ => self.label(),
        }
    }

    /// ANSI index (`0..=15`) when this token belongs to the 16-color palette.
    pub fn ansi_index(self) -> Option<usize> {
        match self {
            Self::AnsiBlack => Some(0),
            Self::AnsiRed => Some(1),
            Self::AnsiGreen => Some(2),
            Self::AnsiYellow => Some(3),
            Self::AnsiBlue => Some(4),
            Self::AnsiMagenta => Some(5),
            Self::AnsiCyan => Some(6),
            Self::AnsiWhite => Some(7),
            Self::AnsiBrightBlack => Some(8),
            Self::AnsiBrightRed => Some(9),
            Self::AnsiBrightGreen => Some(10),
            Self::AnsiBrightYellow => Some(11),
            Self::AnsiBrightBlue => Some(12),
            Self::AnsiBrightMagenta => Some(13),
            Self::AnsiBrightCyan => Some(14),
            Self::AnsiBrightWhite => Some(15),
            _ => None,
        }
    }
}

/// Low-contrast warning reported when a foreground/background pair falls below 4.5:1.
#[derive(Debug, Clone, PartialEq)]
pub struct ContrastWarning {
    pub pair_label: &'static str,
    pub ratio: f32,
}

/// Result returned when a user theme is created, saved, duplicated, or renamed on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedTheme {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
}

/// Errors produced by user-theme file management operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeOperationError {
    EmptyName,
    BuiltinReadOnly(String),
    NotFound(String),
    InvalidTheme(String),
    Io(String),
}

impl fmt::Display for ThemeOperationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyName => f.write_str(tr("Informe um nome para o tema.")),
            Self::BuiltinReadOnly(id) => f.write_str(&trf(
                "O tema integrado '{id}' é somente leitura. Salve como novo tema.",
                &[("id", id)],
            )),
            Self::NotFound(id) => f.write_str(&trf(
                "Tema '{id}' não encontrado em themes/.",
                &[("id", id)],
            )),
            Self::InvalidTheme(msg) => f.write_str(&trf("Tema inválido: {msg}", &[("msg", msg)])),
            Self::Io(msg) => f.write_str(&trf(
                "Erro ao acessar arquivo de tema: {msg}",
                &[("msg", msg)],
            )),
        }
    }
}

impl std::error::Error for ThemeOperationError {}

/// Load the [`ThemeFile`] backing a [`ResolvedTheme`], preferring the TOML file on disk when
/// present so optional fields (radius, font, semantic overrides) are preserved during editing.
pub fn load_theme_file(resolved: &ResolvedTheme) -> ThemeFile {
    if let Some(ref path) = resolved.source_path {
        if let Ok(raw) = fs::read_to_string(path) {
            if let Ok(parsed) = ThemeFile::from_toml_str(&raw) {
                return parsed;
            }
        }
    }

    if let Some(builtin) = builtin_theme_file(&resolved.id) {
        return builtin;
    }

    ThemeFile::from_resolved(resolved)
}

/// Generate a collision-free user theme ID slug from `requested_name`.
///
/// Always avoids colliding with [`BUILTIN_THEME_IDS`] and any ID in `existing_ids`.
pub fn resolve_unique_theme_id(requested_name: &str, existing_ids: &HashSet<String>) -> String {
    let base = normalize_theme_id(requested_name);
    let is_taken = |candidate: &str| {
        BUILTIN_THEME_IDS.contains(&candidate) || existing_ids.contains(candidate)
    };

    if !is_taken(&base) {
        return base;
    }

    for suffix in 2u32.. {
        let candidate = format!("{base}-{suffix}");
        if !is_taken(&candidate) {
            return candidate;
        }
    }

    unreachable!("u32 suffix space exhausted")
}

/// Collect all normalized theme IDs currently present as `.toml` files in `themes_dir`.
pub fn collect_disk_theme_ids(themes_dir: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();
    let Ok(entries) = fs::read_dir(themes_dir) else {
        return ids;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_toml = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"));
        if !is_toml {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            ids.insert(normalize_theme_id(stem));
        }
    }
    ids
}

/// Generate a collision-free user theme ID against both built-ins and files in `themes_dir`.
///
/// `ignore_id` can be passed during rename so a theme doesn't collide with its own current ID.
pub fn resolve_unique_theme_id_in_dir(
    themes_dir: &Path,
    requested_name: &str,
    ignore_id: Option<&str>,
) -> String {
    let mut existing = collect_disk_theme_ids(themes_dir);
    if let Some(ignore) = ignore_id {
        existing.remove(&normalize_theme_id(ignore));
    }
    resolve_unique_theme_id(requested_name, &existing)
}

/// Build a friendly default name for a duplicated theme (e.g. `"Orbit Dark (Cópia)"`).
pub fn suggested_copy_name(source_name: &str, existing_names: &HashSet<String>) -> String {
    let base = source_name.trim();
    let base = if base.is_empty() { "Tema" } else { base };
    let first = format!("{base} (Cópia)");
    if !existing_names
        .iter()
        .any(|name| name.eq_ignore_ascii_case(&first))
    {
        return first;
    }

    for idx in 2u32.. {
        let candidate = format!("{base} (Cópia {idx})");
        if !existing_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
    }

    unreachable!("u32 suffix space exhausted")
}

/// Save changes over an existing **user** theme in `themes_dir`.
///
/// Built-in themes are read-only and return [`ThemeOperationError::BuiltinReadOnly`].
pub fn save_user_theme(
    themes_dir: &Path,
    theme_id: &str,
    file: &ThemeFile,
) -> Result<SavedTheme, ThemeOperationError> {
    let normalized_id = normalize_theme_id(theme_id);
    if is_builtin_theme_id(&normalized_id) {
        return Err(ThemeOperationError::BuiltinReadOnly(normalized_id));
    }

    let trimmed_name = file.name.trim();
    if trimmed_name.is_empty() {
        return Err(ThemeOperationError::EmptyName);
    }

    let mut clean = file.clone();
    clean.name = trimmed_name.to_string();

    fs::create_dir_all(themes_dir).map_err(|err| ThemeOperationError::Io(err.to_string()))?;
    let toml_text = clean
        .to_documented_toml()
        .map_err(ThemeOperationError::InvalidTheme)?;
    let path = themes_dir.join(format!("{normalized_id}.toml"));
    atomic_write(&path, toml_text.as_bytes())
        .map_err(|err| ThemeOperationError::Io(err.to_string()))?;

    Ok(SavedTheme {
        id: normalized_id,
        name: clean.name,
        path,
    })
}

/// Save a theme definition as a brand-new user theme in `themes_dir`, automatically avoiding
/// ID collisions with built-in and existing user themes.
pub fn save_as_new_theme(
    themes_dir: &Path,
    base: &ThemeFile,
    requested_name: &str,
) -> Result<SavedTheme, ThemeOperationError> {
    let trimmed = requested_name.trim();
    if trimmed.is_empty() {
        return Err(ThemeOperationError::EmptyName);
    }

    fs::create_dir_all(themes_dir).map_err(|err| ThemeOperationError::Io(err.to_string()))?;
    let id = resolve_unique_theme_id_in_dir(themes_dir, trimmed, None);

    let mut next = base.clone();
    next.name = trimmed.to_string();

    let toml_text = next
        .to_documented_toml()
        .map_err(ThemeOperationError::InvalidTheme)?;
    let path = themes_dir.join(format!("{id}.toml"));
    atomic_write(&path, toml_text.as_bytes())
        .map_err(|err| ThemeOperationError::Io(err.to_string()))?;

    Ok(SavedTheme {
        id,
        name: next.name,
        path,
    })
}

/// Duplicate any theme (built-in or user) into a new user theme `.toml` file.
pub fn duplicate_theme(
    themes_dir: &Path,
    source: &ThemeFile,
    custom_name: Option<&str>,
    existing_names: &HashSet<String>,
) -> Result<SavedTheme, ThemeOperationError> {
    let target_name = match custom_name {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ThemeOperationError::EmptyName);
            }
            trimmed.to_string()
        }
        None => suggested_copy_name(&source.name, existing_names),
    };
    save_as_new_theme(themes_dir, source, &target_name)
}

/// Rename an existing **user** theme, updating its `name` field and moving its `.toml` file to a
/// collision-free normalized slug when the slug changes.
///
/// Built-in themes are read-only and return [`ThemeOperationError::BuiltinReadOnly`].
pub fn rename_user_theme(
    themes_dir: &Path,
    current_id: &str,
    current_file: &ThemeFile,
    new_name: &str,
) -> Result<SavedTheme, ThemeOperationError> {
    let normalized_current = normalize_theme_id(current_id);
    if is_builtin_theme_id(&normalized_current) {
        return Err(ThemeOperationError::BuiltinReadOnly(normalized_current));
    }

    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err(ThemeOperationError::EmptyName);
    }

    let old_path = themes_dir.join(format!("{normalized_current}.toml"));
    if !old_path.is_file() {
        return Err(ThemeOperationError::NotFound(normalized_current));
    }

    let desired_slug = normalize_theme_id(trimmed);
    let target_id = if desired_slug == normalized_current {
        normalized_current.clone()
    } else {
        resolve_unique_theme_id_in_dir(themes_dir, trimmed, Some(&normalized_current))
    };

    let mut updated = current_file.clone();
    updated.name = trimmed.to_string();
    let toml_text = updated
        .to_documented_toml()
        .map_err(ThemeOperationError::InvalidTheme)?;

    let new_path = themes_dir.join(format!("{target_id}.toml"));
    atomic_write(&new_path, toml_text.as_bytes())
        .map_err(|err| ThemeOperationError::Io(err.to_string()))?;

    if target_id != normalized_current && old_path.is_file() {
        let _ = fs::remove_file(&old_path);
    }

    Ok(SavedTheme {
        id: target_id,
        name: updated.name,
        path: new_path,
    })
}

/// Permanently delete a **user** theme `.toml` file from `themes_dir`.
///
/// Built-in themes cannot be deleted and return [`ThemeOperationError::BuiltinReadOnly`].
pub fn delete_user_theme(themes_dir: &Path, theme_id: &str) -> Result<(), ThemeOperationError> {
    let normalized = normalize_theme_id(theme_id);
    if is_builtin_theme_id(&normalized) {
        return Err(ThemeOperationError::BuiltinReadOnly(normalized));
    }

    let path = themes_dir.join(format!("{normalized}.toml"));
    if !path.is_file() {
        return Err(ThemeOperationError::NotFound(normalized));
    }

    fs::remove_file(&path).map_err(|err| ThemeOperationError::Io(err.to_string()))
}

/// Editable in-memory theme draft supporting live preview, per-token hex validation, discard,
/// reset to default, and WCAG contrast checking.
#[derive(Debug, Clone)]
pub struct ThemeDraft {
    source_id: String,
    source_is_builtin: bool,
    is_imported: bool,
    original: ThemeFile,
    working: ThemeFile,
    hex_inputs: BTreeMap<ThemeColorToken, String>,
    hex_errors: BTreeMap<ThemeColorToken, String>,
}

impl ThemeDraft {
    /// Start an editing draft from any resolved theme in the catalog.
    pub fn from_theme(resolved: &ResolvedTheme) -> Self {
        let file = load_theme_file(resolved);
        let source_is_builtin = resolved.is_builtin || is_builtin_theme_id(&resolved.id);
        let mut draft = Self {
            source_id: resolved.id.clone(),
            source_is_builtin,
            is_imported: false,
            original: file.clone(),
            working: file,
            hex_inputs: BTreeMap::new(),
            hex_errors: BTreeMap::new(),
        };
        draft.sync_all_hex_inputs();
        draft
    }

    pub fn source_id(&self) -> &str {
        &self.source_id
    }

    pub fn source_is_builtin(&self) -> bool {
        self.source_is_builtin
    }

    pub fn is_imported(&self) -> bool {
        self.is_imported
    }

    pub fn can_overwrite_source(&self) -> bool {
        !self.source_is_builtin && !self.is_imported
    }

    pub fn name(&self) -> &str {
        &self.working.name
    }

    pub fn working_file(&self) -> &ThemeFile {
        &self.working
    }

    pub fn is_dirty(&self) -> bool {
        self.is_imported || self.working != self.original
    }

    pub fn has_errors(&self) -> bool {
        !self.hex_errors.is_empty()
    }

    pub fn token_input(&self, token: ThemeColorToken) -> &str {
        self.hex_inputs
            .get(&token)
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn token_error(&self, token: ThemeColorToken) -> Option<&str> {
        self.hex_errors.get(&token).map(String::as_str)
    }

    /// Resolve the active working draft for live app/terminal preview.
    pub fn resolve_preview(&self) -> ResolvedTheme {
        self.working
            .resolve(self.source_id.clone(), self.source_is_builtin, None)
    }

    /// Current effective color for `token` from the working draft.
    pub fn token_color(&self, token: ThemeColorToken) -> HexColor {
        let resolved = self.resolve_preview();
        resolved_token_color(&resolved, token)
    }

    /// Update the raw text field for `token`.
    ///
    /// If `HexColor::parse_hex(&raw)` succeeds, updates the working draft and returns `true`
    /// (live preview should refresh). If invalid, records the error and leaves the working draft
    /// unchanged (returns `false`).
    pub fn set_hex_input(&mut self, token: ThemeColorToken, raw: String) -> bool {
        let parse_result = HexColor::parse_hex(&raw);
        self.hex_inputs.insert(token, raw);
        match parse_result {
            Ok(color) => {
                self.hex_errors.remove(&token);
                self.apply_color_to_working(token, color);
                true
            }
            Err(err) => {
                self.hex_errors.insert(token, err);
                false
            }
        }
    }

    /// Set `token` directly from a structured color (e.g. HSL slider picker), syncing its hex
    /// text field and clearing any validation error on that token.
    pub fn set_token_color(&mut self, token: ThemeColorToken, color: HexColor) {
        self.apply_color_to_working(token, color);
        self.hex_inputs.insert(token, color.to_hex());
        self.hex_errors.remove(&token);
    }

    /// Load an externally imported [`ThemeFile`] as an unsaved live draft.
    ///
    /// Preserves `original` so "Descartar" restores the previously active theme, and prevents
    /// accidental overwrite of the previous theme until saved via "Salvar como novo".
    pub fn load_imported(&mut self, imported: ThemeFile) {
        self.working = imported;
        self.is_imported = true;
        self.sync_all_hex_inputs();
        self.hex_errors.clear();
    }

    /// Discard all unsaved edits and revert to the saved source snapshot.
    pub fn discard(&mut self) {
        self.working = self.original.clone();
        self.is_imported = false;
        self.sync_all_hex_inputs();
        self.hex_errors.clear();
    }

    /// Reset all color/palette tokens in the working draft to Orbit's factory default
    /// (`orbit-dark`). Preserves the custom theme's name when editing a user theme.
    pub fn reset_to_default(&mut self) {
        let mut default_file = builtin_theme_file(DEFAULT_THEME_ID)
            .expect("orbit-dark built-in definition always exists");
        if !self.source_is_builtin && !self.is_imported {
            default_file.name = self.working.name.clone();
        }
        self.working = default_file;
        self.sync_all_hex_inputs();
        self.hex_errors.clear();
    }

    /// Rebase the draft after saving or renaming so `is_dirty()` becomes `false`.
    pub fn mark_saved(&mut self, saved_id: String, saved_name: String, is_builtin: bool) {
        self.source_id = saved_id;
        self.source_is_builtin = is_builtin;
        self.is_imported = false;
        self.working.name = saved_name;
        self.original = self.working.clone();
        self.sync_all_hex_inputs();
        self.hex_errors.clear();
    }

    /// Compute WCAG AA contrast warnings (`< 4.5:1`) for critical text/background pairs.
    pub fn contrast_warnings(&self) -> Vec<ContrastWarning> {
        let resolved = self.resolve_preview();
        let pairs = [
            ("Texto / Fundo", resolved.text_primary, resolved.bg_root),
            (
                "Texto / Superfície",
                resolved.text_primary,
                resolved.bg_surface,
            ),
            (
                "Texto sec. / Fundo",
                resolved.text_secondary,
                resolved.bg_root,
            ),
            (
                "Terminal Texto / Fundo",
                resolved.terminal_fg,
                resolved.terminal_bg,
            ),
        ];

        pairs
            .into_iter()
            .filter_map(|(pair_label, fg, bg)| {
                let ratio = fg.contrast_ratio(bg);
                if ratio < WCAG_AA_MIN_CONTRAST {
                    Some(ContrastWarning { pair_label, ratio })
                } else {
                    None
                }
            })
            .collect()
    }

    fn sync_all_hex_inputs(&mut self) {
        let resolved = self.resolve_preview();
        self.hex_inputs.clear();
        for &token in ALL_THEME_COLOR_TOKENS {
            let color = resolved_token_color(&resolved, token);
            self.hex_inputs.insert(token, color.to_hex());
        }
    }

    fn apply_color_to_working(&mut self, token: ThemeColorToken, color: HexColor) {
        let is_light = self.working.colors.bg.luma() > 0.5;
        match token {
            ThemeColorToken::UiBackground => {
                self.working.colors.bg = color;
                let next_light = color.luma() > 0.5;
                self.working.appearance = Some(if next_light {
                    ThemeAppearance::Light
                } else {
                    ThemeAppearance::Dark
                });
                self.working.colors.input = if next_light {
                    color.blend(HexColor::rgb(255, 255, 255), 0.65)
                } else {
                    color.blend(HexColor::rgb(0, 0, 0), 0.14)
                };
                self.working.colors.surface_pressed = None;
            }
            ThemeColorToken::UiSidebar => {
                self.working.colors.sidebar = color;
            }
            ThemeColorToken::UiSurface => {
                self.working.colors.surface = color;
                self.working.colors.surface_pressed = None;
            }
            ThemeColorToken::UiSurfaceAlt => {
                self.working.colors.surface_alt = color;
                self.working.colors.surface_pressed = None;
            }
            ThemeColorToken::UiTextPrimary => {
                self.working.text.primary = color;
            }
            ThemeColorToken::UiTextSecondary => {
                self.working.text.secondary = color;
                self.working.text.muted = color.blend(self.working.colors.bg, 0.24);
            }
            ThemeColorToken::UiAccent => {
                self.working.accent.base = color;
                self.working.accent.hover = if is_light {
                    color.blend(HexColor::rgb(0, 0, 0), 0.12)
                } else {
                    color.blend(HexColor::rgb(255, 255, 255), 0.14)
                };
                self.working.accent.pressed =
                    color.blend(HexColor::rgb(0, 0, 0), if is_light { 0.22 } else { 0.18 });
                self.working.accent.soft = None;
                self.working.accent.on_accent = None;
                self.working.colors.border_active = Some(color);
            }
            ThemeColorToken::UiBorder => {
                self.working.colors.border_subtle = Some(color);
                self.working.colors.divider = Some(self.working.colors.bg.blend(color, 0.72));
                self.working.colors.border_strong =
                    Some(color.blend(self.working.text.primary, 0.20));
            }
            ThemeColorToken::TerminalBg => {
                self.working.terminal.bg = Some(color);
            }
            ThemeColorToken::TerminalFg => {
                self.working.terminal.fg = Some(color);
            }
            ThemeColorToken::TerminalCursor => {
                self.working.terminal.cursor = Some(color);
            }
            ThemeColorToken::TerminalSelection => {
                self.working.terminal.selection_bg = Some(color);
            }
            ThemeColorToken::AnsiBlack => self.working.ansi.black = color,
            ThemeColorToken::AnsiRed => self.working.ansi.red = color,
            ThemeColorToken::AnsiGreen => self.working.ansi.green = color,
            ThemeColorToken::AnsiYellow => self.working.ansi.yellow = color,
            ThemeColorToken::AnsiBlue => self.working.ansi.blue = color,
            ThemeColorToken::AnsiMagenta => self.working.ansi.magenta = color,
            ThemeColorToken::AnsiCyan => self.working.ansi.cyan = color,
            ThemeColorToken::AnsiWhite => self.working.ansi.white = color,
            ThemeColorToken::AnsiBrightBlack => self.working.ansi.bright_black = color,
            ThemeColorToken::AnsiBrightRed => self.working.ansi.bright_red = color,
            ThemeColorToken::AnsiBrightGreen => self.working.ansi.bright_green = color,
            ThemeColorToken::AnsiBrightYellow => self.working.ansi.bright_yellow = color,
            ThemeColorToken::AnsiBrightBlue => self.working.ansi.bright_blue = color,
            ThemeColorToken::AnsiBrightMagenta => self.working.ansi.bright_magenta = color,
            ThemeColorToken::AnsiBrightCyan => self.working.ansi.bright_cyan = color,
            ThemeColorToken::AnsiBrightWhite => self.working.ansi.bright_white = color,
        }
    }
}

fn resolved_token_color(resolved: &ResolvedTheme, token: ThemeColorToken) -> HexColor {
    match token {
        ThemeColorToken::UiBackground => resolved.bg_root,
        ThemeColorToken::UiSidebar => resolved.bg_sidebar,
        ThemeColorToken::UiSurface => resolved.bg_surface,
        ThemeColorToken::UiSurfaceAlt => resolved.bg_surface_alt,
        ThemeColorToken::UiTextPrimary => resolved.text_primary,
        ThemeColorToken::UiTextSecondary => resolved.text_secondary,
        ThemeColorToken::UiAccent => resolved.accent,
        ThemeColorToken::UiBorder => resolved.border_subtle,
        ThemeColorToken::TerminalBg => resolved.terminal_bg,
        ThemeColorToken::TerminalFg => resolved.terminal_fg,
        ThemeColorToken::TerminalCursor => resolved.terminal_cursor,
        ThemeColorToken::TerminalSelection => resolved.terminal_selection_bg,
        ThemeColorToken::AnsiBlack => resolved.ansi_16[0],
        ThemeColorToken::AnsiRed => resolved.ansi_16[1],
        ThemeColorToken::AnsiGreen => resolved.ansi_16[2],
        ThemeColorToken::AnsiYellow => resolved.ansi_16[3],
        ThemeColorToken::AnsiBlue => resolved.ansi_16[4],
        ThemeColorToken::AnsiMagenta => resolved.ansi_16[5],
        ThemeColorToken::AnsiCyan => resolved.ansi_16[6],
        ThemeColorToken::AnsiWhite => resolved.ansi_16[7],
        ThemeColorToken::AnsiBrightBlack => resolved.ansi_16[8],
        ThemeColorToken::AnsiBrightRed => resolved.ansi_16[9],
        ThemeColorToken::AnsiBrightGreen => resolved.ansi_16[10],
        ThemeColorToken::AnsiBrightYellow => resolved.ansi_16[11],
        ThemeColorToken::AnsiBrightBlue => resolved.ansi_16[12],
        ThemeColorToken::AnsiBrightMagenta => resolved.ansi_16[13],
        ThemeColorToken::AnsiBrightCyan => resolved.ansi_16[14],
        ThemeColorToken::AnsiBrightWhite => resolved.ansi_16[15],
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::theme::{seed_builtin_themes_if_empty, ThemeCatalog};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_themes_dir(label: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "orbit-theme-editor-test-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn unique_theme_id_avoids_builtin_and_existing_collisions() {
        let mut existing = HashSet::new();
        assert_eq!(
            resolve_unique_theme_id("Ocean Breeze", &existing),
            "ocean-breeze"
        );

        // Builtin names and legacy aliases must never collide with builtin IDs
        assert_eq!(
            resolve_unique_theme_id("Orbit Dark", &existing),
            "orbit-dark-2"
        );
        assert_eq!(resolve_unique_theme_id("dark", &existing), "orbit-dark-2");
        assert_eq!(
            resolve_unique_theme_id("Nordic Frost", &existing),
            "nordic-frost-2"
        );

        existing.insert("ocean-breeze".to_string());
        assert_eq!(
            resolve_unique_theme_id("Ocean Breeze", &existing),
            "ocean-breeze-2"
        );

        existing.insert("ocean-breeze-2".to_string());
        assert_eq!(
            resolve_unique_theme_id("Ocean Breeze", &existing),
            "ocean-breeze-3"
        );
    }

    #[test]
    fn save_as_new_save_duplicate_rename_and_delete_user_themes_end_to_end() {
        let dir = temp_themes_dir("crud");
        seed_builtin_themes_if_empty(&dir).unwrap();
        let catalog = ThemeCatalog::load_from_dir(&dir);
        let dark_resolved = catalog.find(DEFAULT_THEME_ID).unwrap();
        let dark_file = load_theme_file(dark_resolved);

        // Builtins cannot be overwritten, renamed, or deleted
        assert!(matches!(
            save_user_theme(&dir, "orbit-dark", &dark_file),
            Err(ThemeOperationError::BuiltinReadOnly(_))
        ));
        assert!(matches!(
            rename_user_theme(&dir, "orbit-dark", &dark_file, "Renamed Dark"),
            Err(ThemeOperationError::BuiltinReadOnly(_))
        ));
        assert!(matches!(
            delete_user_theme(&dir, "orbit-dark"),
            Err(ThemeOperationError::BuiltinReadOnly(_))
        ));

        // Empty name is rejected
        assert_eq!(
            save_as_new_theme(&dir, &dark_file, "   "),
            Err(ThemeOperationError::EmptyName)
        );

        // Save as new avoids colliding with builtin "Orbit Dark"
        let saved_builtin_copy = save_as_new_theme(&dir, &dark_file, "Orbit Dark").unwrap();
        assert_eq!(saved_builtin_copy.id, "orbit-dark-2");
        assert!(saved_builtin_copy.path.is_file());
        let raw_toml = fs::read_to_string(&saved_builtin_copy.path).unwrap();
        assert!(raw_toml.starts_with("# Orbit custom theme definition"));

        // Save as new custom theme and overwrite it via save_user_theme
        let mut custom_file = dark_file.clone();
        custom_file.accent.base = HexColor::rgb(34, 197, 94);
        let created = save_as_new_theme(&dir, &custom_file, "Emerald Night").unwrap();
        assert_eq!(created.id, "emerald-night");
        assert_eq!(created.name, "Emerald Night");

        custom_file.name = "Emerald Night".to_string();
        custom_file.colors.bg = HexColor::rgb(10, 18, 16);
        let updated = save_user_theme(&dir, &created.id, &custom_file).unwrap();
        assert_eq!(updated.id, "emerald-night");
        let reloaded_catalog = ThemeCatalog::load_from_dir(&dir);
        assert!(reloaded_catalog.errors().is_empty());
        let loaded = reloaded_catalog.find("emerald-night").unwrap();
        assert!(!loaded.is_builtin);
        assert_eq!(loaded.bg_root, HexColor::rgb(10, 18, 16));

        // Duplicate theme creates non-colliding copy
        let existing_names: HashSet<String> = reloaded_catalog
            .themes()
            .iter()
            .map(|t| t.name.clone())
            .collect();
        let dup = duplicate_theme(&dir, &custom_file, None, &existing_names).unwrap();
        assert_eq!(dup.name, "Emerald Night (Cópia)");
        assert_ne!(dup.id, created.id);
        assert!(dup.path.is_file());

        // Rename same slug (casing only) keeps same file path
        let renamed_same =
            rename_user_theme(&dir, &created.id, &custom_file, "emerald NIGHT").unwrap();
        assert_eq!(renamed_same.id, "emerald-night");
        assert_eq!(renamed_same.name, "emerald NIGHT");
        assert!(dir.join("emerald-night.toml").is_file());

        // Rename to a new slug writes new file and removes old file
        let renamed_new =
            rename_user_theme(&dir, &created.id, &custom_file, "Forest Mint").unwrap();
        assert_eq!(renamed_new.id, "forest-mint");
        assert_eq!(renamed_new.name, "Forest Mint");
        assert!(dir.join("forest-mint.toml").is_file());
        assert!(!dir.join("emerald-night.toml").exists());

        // Delete removes user theme file and second delete returns NotFound
        delete_user_theme(&dir, &renamed_new.id).unwrap();
        assert!(!dir.join("forest-mint.toml").exists());
        assert!(matches!(
            delete_user_theme(&dir, &renamed_new.id),
            Err(ThemeOperationError::NotFound(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn draft_validates_hex_applies_live_changes_discards_and_warns_low_contrast() {
        let catalog = ThemeCatalog::builtins_only();
        let dark = catalog.find(DEFAULT_THEME_ID).unwrap();
        let mut draft = ThemeDraft::from_theme(dark);

        assert!(!draft.is_dirty());
        assert!(!draft.has_errors());
        assert!(draft.source_is_builtin());
        assert!(!draft.can_overwrite_source());
        assert!(
            draft.contrast_warnings().is_empty(),
            "orbit-dark must have no WCAG contrast warnings"
        );

        let orig_accent = draft.token_color(ThemeColorToken::UiAccent);

        // Invalid hex must report error and NOT mutate working color
        assert!(!draft.set_hex_input(ThemeColorToken::UiAccent, "#12345".to_string()));
        assert!(draft.has_errors());
        assert!(draft.token_error(ThemeColorToken::UiAccent).is_some());
        assert_eq!(draft.token_input(ThemeColorToken::UiAccent), "#12345");
        assert_eq!(draft.token_color(ThemeColorToken::UiAccent), orig_accent);
        assert!(!draft.is_dirty());

        // Valid hex clears error, updates working draft + derived accent tokens, marks dirty
        assert!(draft.set_hex_input(ThemeColorToken::UiAccent, "#22C55E".to_string()));
        assert!(!draft.has_errors());
        assert!(draft.is_dirty());
        let preview = draft.resolve_preview();
        assert_eq!(preview.accent, HexColor::rgb(34, 197, 94));
        assert_eq!(preview.border_active, HexColor::rgb(34, 197, 94));
        assert_ne!(preview.accent_hover, dark.accent_hover);

        // Setting low-contrast text on dark bg must trigger WCAG contrast warnings
        draft.set_token_color(ThemeColorToken::UiTextPrimary, HexColor::rgb(30, 32, 42));
        draft.set_token_color(ThemeColorToken::TerminalFg, HexColor::rgb(28, 30, 38));
        let warnings = draft.contrast_warnings();
        assert!(
            warnings
                .iter()
                .any(|w| w.pair_label == "Texto / Fundo" && w.ratio < 4.5),
            "expected low-contrast warning for UI text/bg, got {warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.pair_label == "Terminal Texto / Fundo" && w.ratio < 4.5),
            "expected low-contrast warning for terminal fg/bg, got {warnings:?}"
        );

        // Discard restores original colors and clears dirty state
        draft.discard();
        assert!(!draft.is_dirty());
        assert!(!draft.has_errors());
        assert_eq!(draft.token_color(ThemeColorToken::UiAccent), orig_accent);
        assert!(draft.contrast_warnings().is_empty());
    }

    #[test]
    fn draft_reset_to_default_restores_orbit_dark_palette_preserving_custom_name() {
        let catalog = ThemeCatalog::builtins_only();
        let mut light = catalog.find("orbit-light").unwrap().clone();
        light.id = "my-custom-light".to_string();
        light.name = "My Custom Light".to_string();
        light.is_builtin = false;
        light.source_path = None;

        let mut draft = ThemeDraft::from_theme(&light);
        assert!(draft.can_overwrite_source());
        assert!(draft.resolve_preview().is_light);

        draft.reset_to_default();
        assert!(draft.is_dirty());
        assert_eq!(draft.name(), "My Custom Light");
        let preview = draft.resolve_preview();
        assert!(!preview.is_light);
        assert_eq!(preview.bg_root, HexColor::rgb(0x11, 0x12, 0x14));
        assert_eq!(preview.accent, HexColor::rgb(0x7B, 0x93, 0xFF));
    }
}
