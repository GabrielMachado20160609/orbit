use crate::tabs::PaneResize;
use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};

/// Global application shortcuts that take precedence over terminal PTY input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppShortcut {
    NewTab,
    /// Ctrl+Shift+T: reabre a última aba ou painel fechado.
    ReopenClosed,
    ClosePane,
    SplitVertical,
    SplitHorizontal,
    NextTab,
    PrevTab,
    /// Switch to the tab at the given 0-based index (`Ctrl+1` => `0` .. `Ctrl+9` => `8`).
    SelectTab(usize),
    /// Ctrl+Shift+setas (passos de 5%) e Ctrl+Shift+Home/End (minimo/maximo): divisoria do
    /// split focado.
    ResizePane(crate::tabs::PaneResize),
    /// F2: renomear a aba em foco.
    RenameTab,
    ToggleCommandPalette,
    ToggleSidebar,
    ToggleInspector,
    ToggleSettings,
    OpenAgentPicker,
    ToggleBlocksMode,
    SelectPrevBlock,
    SelectNextBlock,
    QuickOpenFile,
    OpenFileDialog,
    SaveFile,
    FindInFile,
    /// Ctrl+Shift+F: busca global no workspace; na tela alternativa (vim, less) continua
    /// sendo a busca no scrollback do terminal.
    FindInTerminal,
    ToggleNotes,
    ToggleBrowser,
    /// Ctrl+Shift+I: compositor de prompt multilinha no terminal focado.
    ToggleComposer,
    /// Ctrl+Shift+P: painel de processos das sessoes.
    ToggleProcesses,
    /// Ctrl+Shift+G: painel Git (status e diff).
    ToggleGit,
    /// Ctrl+Shift+L: painel do fluxo ao vivo ao lado da aba do Claude.
    ToggleAgentFlow,
    /// Ctrl+R: historico de comandos do workspace (so com blocos; sem eles vai ao shell).
    HistorySearch,
    /// Ctrl+Shift+Space: rotulos sobre hashes, caminhos, URLs e IDs visiveis no terminal.
    QuickSelect,
    /// Ctrl+Shift+M: voz do agente da aba ativa (segurar repete, como segurar Espaço no Claude).
    AgentVoice,
    /// Ctrl+Shift+J: aba do próximo agente que precisa de você ou que terminou.
    NextWaitingAgent,
    /// Ctrl+Shift+Y: Órbita, os agentes de todos os projetos.
    OpenAgentMap,
}

impl AppShortcut {
    /// Returns `true` for shortcuts that work on command blocks (`Ctrl+Up` / `Ctrl+Down`, and
    /// `Ctrl+R` for the block history).
    ///
    /// When the active terminal is in raw mode or alt-screen (e.g. `vim`/`htop`), these
    /// chords pass through to the PTY instead of being consumed by the app, so `Ctrl+R` stays
    /// the shell's own reverse search there.
    pub fn is_block_navigation(self) -> bool {
        matches!(
            self,
            Self::SelectPrevBlock | Self::SelectNextBlock | Self::HistorySearch
        )
    }

    /// Atalhos que tambem sao teclas de edicao (Ctrl+Shift+setas seleciona palavras, F2 em
    /// campos de texto): um campo de texto focado fica com a tecla, e o app so age quando
    /// ninguem a consumiu.
    pub fn is_text_editing_conflict(self) -> bool {
        matches!(self, Self::ResizePane(_) | Self::RenameTab)
    }

    /// Returns `true` for shortcuts that must pass through when a terminal has focus.
    pub fn is_terminal_passthrough(self) -> bool {
        matches!(
            self,
            Self::SaveFile | Self::FindInFile | Self::ToggleSidebar | Self::ToggleInspector
        )
    }
}

/// Match a keyboard press against Orbit's global application shortcuts.
///
/// Any shortcut matched here is handled by the application instead of being
/// forwarded to the active terminal PTY.
pub fn match_shortcut(key: &Key, modified_key: &Key, modifiers: Modifiers) -> Option<AppShortcut> {
    let default = match_default_shortcut(key, modified_key, modifiers);
    let overrides = read_overrides();
    if overrides.is_empty() {
        return default;
    }
    let chord = Chord::from_event(key, modified_key, modifiers);
    apply_overrides(default, chord, &overrides)
}

fn match_default_shortcut(
    key: &Key,
    modified_key: &Key,
    modifiers: Modifiers,
) -> Option<AppShortcut> {
    let ctrl = modifiers.control();
    let shift = modifiers.shift();
    let alt = modifiers.alt();
    let logo = modifiers.logo();

    // F2 sozinho: renomear a aba em foco.
    if !ctrl && !shift && !alt && !logo && is_named_key(key, modified_key, Named::F2) {
        return Some(AppShortcut::RenameTab);
    }

    if !ctrl || alt || logo {
        return None;
    }

    // Tab navigation: Ctrl+Tab / Ctrl+Shift+Tab
    if is_named_key(key, modified_key, Named::Tab) {
        return Some(if shift {
            AppShortcut::PrevTab
        } else {
            AppShortcut::NextTab
        });
    }

    // Split, agent & mode shortcuts:
    // Ctrl+Shift+A (new agent), Ctrl+Shift+D (vertical), Ctrl+Shift+E (horizontal), Ctrl+Shift+B (blocks mode)
    if shift {
        for (named, step) in [
            (Named::ArrowLeft, PaneResize::Left),
            (Named::ArrowRight, PaneResize::Right),
            (Named::ArrowUp, PaneResize::Up),
            (Named::ArrowDown, PaneResize::Down),
            (Named::Home, PaneResize::Min),
            (Named::End, PaneResize::Max),
        ] {
            if is_named_key(key, modified_key, named) {
                return Some(AppShortcut::ResizePane(step));
            }
        }
        if is_char_key(key, modified_key, 't') {
            return Some(AppShortcut::ReopenClosed);
        }
        if is_char_key(key, modified_key, 'a') {
            return Some(AppShortcut::OpenAgentPicker);
        }
        if is_char_key(key, modified_key, 'f') {
            return Some(AppShortcut::FindInTerminal);
        }
        if is_char_key(key, modified_key, 'd') {
            return Some(AppShortcut::SplitVertical);
        }
        if is_char_key(key, modified_key, 'e') {
            return Some(AppShortcut::SplitHorizontal);
        }
        if is_char_key(key, modified_key, 'b') {
            return Some(AppShortcut::ToggleBlocksMode);
        }
        if is_char_key(key, modified_key, 'n') {
            return Some(AppShortcut::ToggleNotes);
        }
        if is_char_key(key, modified_key, 'o') {
            return Some(AppShortcut::ToggleBrowser);
        }
        if is_char_key(key, modified_key, 'i') {
            return Some(AppShortcut::ToggleComposer);
        }
        if is_char_key(key, modified_key, 'p') {
            return Some(AppShortcut::ToggleProcesses);
        }
        if is_char_key(key, modified_key, 'l') {
            return Some(AppShortcut::ToggleAgentFlow);
        }
        if is_char_key(key, modified_key, 'g') {
            return Some(AppShortcut::ToggleGit);
        }
        if is_char_key(key, modified_key, 'm') {
            return Some(AppShortcut::AgentVoice);
        }
        if is_char_key(key, modified_key, 'j') {
            return Some(AppShortcut::NextWaitingAgent);
        }
        if is_char_key(key, modified_key, 'y') {
            return Some(AppShortcut::OpenAgentMap);
        }
        if is_space_key(key, modified_key) {
            return Some(AppShortcut::QuickSelect);
        }
        return None;
    }

    // Block navigation: Ctrl+Up / Ctrl+Down
    if is_named_key(key, modified_key, Named::ArrowUp) {
        return Some(AppShortcut::SelectPrevBlock);
    }
    if is_named_key(key, modified_key, Named::ArrowDown) {
        return Some(AppShortcut::SelectNextBlock);
    }

    // Plain Ctrl shortcuts (no Shift)
    if is_char_key(key, modified_key, 't') {
        return Some(AppShortcut::NewTab);
    }
    if is_char_key(key, modified_key, 'w') {
        return Some(AppShortcut::ClosePane);
    }
    if is_char_key(key, modified_key, 'k') {
        return Some(AppShortcut::ToggleCommandPalette);
    }
    if is_char_key(key, modified_key, 'p') {
        return Some(AppShortcut::QuickOpenFile);
    }
    if is_char_key(key, modified_key, 'o') {
        return Some(AppShortcut::OpenFileDialog);
    }
    if is_char_key(key, modified_key, 's') {
        return Some(AppShortcut::SaveFile);
    }
    if is_char_key(key, modified_key, 'f') {
        return Some(AppShortcut::FindInFile);
    }
    if is_char_key(key, modified_key, 'b') {
        return Some(AppShortcut::ToggleSidebar);
    }
    if is_char_key(key, modified_key, 'i') {
        return Some(AppShortcut::ToggleInspector);
    }
    if is_char_key(key, modified_key, ',') {
        return Some(AppShortcut::ToggleSettings);
    }
    if is_char_key(key, modified_key, 'r') {
        return Some(AppShortcut::HistorySearch);
    }

    // Direct tab switching: Ctrl+1 .. Ctrl+9
    if let Some(digit) = extract_tab_digit(key, modified_key) {
        return Some(AppShortcut::SelectTab((digit - 1) as usize));
    }

    None
}

fn is_named_key(key: &Key, modified_key: &Key, target: Named) -> bool {
    matches!(key, Key::Named(n) if *n == target)
        || matches!(modified_key, Key::Named(n) if *n == target)
}

fn is_space_key(key: &Key, modified_key: &Key) -> bool {
    [key, modified_key].into_iter().any(|k| match k {
        Key::Named(Named::Space) => true,
        Key::Character(s) => s.as_str() == " ",
        _ => false,
    })
}

fn is_char_key(key: &Key, modified_key: &Key, target: char) -> bool {
    let matches_key = |k: &Key| match k {
        Key::Character(s) => {
            let mut chars = s.chars();
            matches!(chars.next(), Some(c) if c.eq_ignore_ascii_case(&target))
                && chars.next().is_none()
        }
        _ => false,
    };
    matches_key(key) || matches_key(modified_key)
}

fn extract_tab_digit(key: &Key, modified_key: &Key) -> Option<u8> {
    for candidate in [key, modified_key] {
        if let Key::Character(s) = candidate {
            let mut chars = s.chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                if ('1'..='9').contains(&c) {
                    return Some((c as u8) - b'0');
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// User remapping (Configurações > Atalhos)
// ---------------------------------------------------------------------------

/// Key part of a remappable chord. Every chord also requires Ctrl.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChordKey {
    /// Lowercase ASCII letter, digit or punctuation.
    Char(char),
    Tab,
    Up,
    Down,
    Left,
    Right,
    Space,
}

/// A `Ctrl[+Shift]+key` chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    pub shift: bool,
    pub key: ChordKey,
}

const PUNCTUATION: &str = ",.;/'[]-=`\\";

impl Chord {
    const fn ctrl(c: char) -> Self {
        Self {
            shift: false,
            key: ChordKey::Char(c),
        }
    }

    const fn ctrl_shift(c: char) -> Self {
        Self {
            shift: true,
            key: ChordKey::Char(c),
        }
    }

    const fn named(shift: bool, key: ChordKey) -> Self {
        Self { shift, key }
    }

    /// Builds a chord from a key press. Returns `None` without Ctrl, with Alt/Logo,
    /// or for keys that cannot be bound.
    pub fn from_event(key: &Key, modified_key: &Key, modifiers: Modifiers) -> Option<Self> {
        if !modifiers.control() || modifiers.alt() || modifiers.logo() {
            return None;
        }
        let shift = modifiers.shift();
        for candidate in [key, modified_key] {
            let parsed = match candidate {
                Key::Named(Named::Tab) => Some(ChordKey::Tab),
                Key::Named(Named::ArrowUp) => Some(ChordKey::Up),
                Key::Named(Named::ArrowDown) => Some(ChordKey::Down),
                Key::Named(Named::ArrowLeft) => Some(ChordKey::Left),
                Key::Named(Named::ArrowRight) => Some(ChordKey::Right),
                Key::Named(Named::Space) => Some(ChordKey::Space),
                Key::Character(s) if s.as_str() == " " => Some(ChordKey::Space),
                Key::Character(s) => {
                    let mut chars = s.chars();
                    match (chars.next(), chars.next()) {
                        (Some(c), None) => bindable_char(c).map(ChordKey::Char),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some(key) = parsed {
                return Some(Self { shift, key });
            }
        }
        None
    }

    /// Parses `Ctrl+Shift+G`, `ctrl+tab`, `Ctrl+,` (case-insensitive).
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let lower = text.to_ascii_lowercase();
        let rest = lower.strip_prefix("ctrl+")?;
        let (shift, rest) = match rest.strip_prefix("shift+") {
            Some(r) if !r.is_empty() => (true, r),
            _ => (false, rest),
        };
        let key = match rest {
            "tab" => ChordKey::Tab,
            "up" => ChordKey::Up,
            "down" => ChordKey::Down,
            "left" => ChordKey::Left,
            "right" => ChordKey::Right,
            "space" => ChordKey::Space,
            other => {
                let mut chars = other.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => ChordKey::Char(bindable_char(c)?),
                    _ => return None,
                }
            }
        };
        Some(Self { shift, key })
    }

    /// Ctrl chords the terminal (or the clipboard) needs; they cannot be bound.
    pub fn is_reserved(&self) -> bool {
        match self.key {
            ChordKey::Char(c) if !self.shift => {
                "cdzlaeurvxhjmnqgy".contains(c) || c.is_ascii_digit()
            }
            ChordKey::Char(c) => matches!(c, 'c' | 'v'),
            // Ctrl+Space manda NUL ao shell (marca no Emacs, completar no zsh).
            ChordKey::Space => !self.shift,
            _ => false,
        }
    }
}

impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ctrl+")?;
        if self.shift {
            f.write_str("Shift+")?;
        }
        match self.key {
            ChordKey::Char(c) => write!(f, "{}", c.to_ascii_uppercase()),
            ChordKey::Tab => f.write_str("Tab"),
            ChordKey::Up => f.write_str("Up"),
            ChordKey::Down => f.write_str("Down"),
            ChordKey::Left => f.write_str("Left"),
            ChordKey::Right => f.write_str("Right"),
            ChordKey::Space => f.write_str("Space"),
        }
    }
}

fn bindable_char(c: char) -> Option<char> {
    let c = c.to_ascii_lowercase();
    (c.is_ascii_lowercase() || c.is_ascii_digit() || PUNCTUATION.contains(c)).then_some(c)
}

/// One action the user can rebind.
pub struct Remappable {
    pub action: AppShortcut,
    /// Stable ID saved in `config.json` (`keybindings`).
    pub id: &'static str,
    pub label: &'static str,
    pub default: Chord,
}

const fn entry(
    action: AppShortcut,
    id: &'static str,
    label: &'static str,
    default: Chord,
) -> Remappable {
    Remappable {
        action,
        id,
        label,
        default,
    }
}

/// Every rebindable shortcut, in the order shown in Settings. `SelectTab(n)` stays fixed.
pub const REMAPPABLE: &[Remappable] = &[
    entry(
        AppShortcut::ToggleCommandPalette,
        "command_palette",
        "Paleta de comandos",
        Chord::ctrl('k'),
    ),
    entry(AppShortcut::NewTab, "new_tab", "Nova aba", Chord::ctrl('t')),
    entry(
        AppShortcut::ReopenClosed,
        "reopen_closed",
        "Reabrir aba fechada",
        Chord::ctrl_shift('t'),
    ),
    entry(
        AppShortcut::ClosePane,
        "close_pane",
        "Fechar painel ou aba",
        Chord::ctrl('w'),
    ),
    entry(
        AppShortcut::NextTab,
        "next_tab",
        "Próxima aba",
        Chord::named(false, ChordKey::Tab),
    ),
    entry(
        AppShortcut::PrevTab,
        "prev_tab",
        "Aba anterior",
        Chord::named(true, ChordKey::Tab),
    ),
    entry(
        AppShortcut::SplitVertical,
        "split_vertical",
        "Dividir terminal",
        Chord::ctrl_shift('d'),
    ),
    entry(
        AppShortcut::SplitHorizontal,
        "split_horizontal",
        "Dividir terminal (segundo atalho)",
        Chord::ctrl_shift('e'),
    ),
    entry(
        AppShortcut::OpenAgentPicker,
        "agent_picker",
        "Iniciar agente",
        Chord::ctrl_shift('a'),
    ),
    entry(
        AppShortcut::ToggleBlocksMode,
        "blocks_mode",
        "Alternar modo blocos",
        Chord::ctrl_shift('b'),
    ),
    entry(
        AppShortcut::SelectPrevBlock,
        "prev_block",
        "Bloco anterior",
        Chord::named(false, ChordKey::Up),
    ),
    entry(
        AppShortcut::SelectNextBlock,
        "next_block",
        "Próximo bloco",
        Chord::named(false, ChordKey::Down),
    ),
    entry(
        AppShortcut::FindInTerminal,
        "find_in_terminal",
        "Buscar no terminal",
        Chord::ctrl_shift('f'),
    ),
    entry(
        AppShortcut::QuickSelect,
        "quick_select",
        "Seleção rápida no terminal",
        Chord::named(true, ChordKey::Space),
    ),
    entry(
        AppShortcut::ToggleComposer,
        "composer",
        "Compositor de prompt",
        Chord::ctrl_shift('i'),
    ),
    entry(
        AppShortcut::QuickOpenFile,
        "quick_open",
        "Abrir arquivo rápido",
        Chord::ctrl('p'),
    ),
    entry(
        AppShortcut::OpenFileDialog,
        "open_file",
        "Abrir arquivo",
        Chord::ctrl('o'),
    ),
    entry(
        AppShortcut::SaveFile,
        "save_file",
        "Salvar arquivo",
        Chord::ctrl('s'),
    ),
    entry(
        AppShortcut::FindInFile,
        "find_in_file",
        "Buscar no arquivo",
        Chord::ctrl('f'),
    ),
    entry(
        AppShortcut::ToggleSidebar,
        "sidebar",
        "Barra lateral",
        Chord::ctrl('b'),
    ),
    entry(
        AppShortcut::ToggleInspector,
        "inspector",
        "Inspetor",
        Chord::ctrl('i'),
    ),
    entry(
        AppShortcut::ToggleSettings,
        "settings",
        "Configurações",
        Chord::ctrl(','),
    ),
    entry(
        AppShortcut::ToggleNotes,
        "notes",
        "Notas",
        Chord::ctrl_shift('n'),
    ),
    entry(
        AppShortcut::ToggleBrowser,
        "browser",
        "Navegador",
        Chord::ctrl_shift('o'),
    ),
    entry(
        AppShortcut::ToggleProcesses,
        "processes",
        "Processos",
        Chord::ctrl_shift('p'),
    ),
    entry(
        AppShortcut::ToggleAgentFlow,
        "agent_flow",
        "Fluxo do agente",
        Chord::ctrl_shift('l'),
    ),
    entry(
        AppShortcut::ToggleGit,
        "git",
        "Painel Git",
        Chord::ctrl_shift('g'),
    ),
    entry(
        AppShortcut::AgentVoice,
        "agent_voice",
        "Voz do agente",
        Chord::ctrl_shift('m'),
    ),
    entry(
        AppShortcut::NextWaitingAgent,
        "next_waiting_agent",
        "Próximo agente que espera você",
        Chord::ctrl_shift('j'),
    ),
    entry(
        AppShortcut::OpenAgentMap,
        "agent_map",
        "Órbita",
        Chord::ctrl_shift('y'),
    ),
];

/// Active user overrides, applied by [`set_overrides`].
static OVERRIDES: std::sync::RwLock<Vec<(AppShortcut, Chord)>> = std::sync::RwLock::new(Vec::new());

fn read_overrides() -> Vec<(AppShortcut, Chord)> {
    OVERRIDES.read().map(|g| g.clone()).unwrap_or_default()
}

/// Validated overrides from the `keybindings` config map (action ID to chord).
///
/// Unknown IDs, invalid or reserved chords, chords equal to the default and chords
/// that collide with another action's effective chord are dropped.
pub fn resolve_overrides(
    map: &std::collections::BTreeMap<String, String>,
) -> Vec<(AppShortcut, Chord)> {
    let mut out: Vec<(AppShortcut, Chord)> = Vec::new();
    for (id, text) in map {
        let Some(entry) = REMAPPABLE.iter().find(|e| e.id == id) else {
            continue;
        };
        let Some(chord) = Chord::parse(text) else {
            continue;
        };
        if chord == entry.default || chord.is_reserved() {
            continue;
        }
        out.push((entry.action, chord));
    }
    // Drop overrides that collide with another action's effective chord.
    let effective = |action: AppShortcut, set: &[(AppShortcut, Chord)]| {
        set.iter()
            .find(|(a, _)| *a == action)
            .map(|(_, c)| *c)
            .or_else(|| {
                REMAPPABLE
                    .iter()
                    .find(|e| e.action == action)
                    .map(|e| e.default)
            })
    };
    let snapshot = out.clone();
    out.retain(|(action, chord)| {
        REMAPPABLE
            .iter()
            .filter(|e| e.action != *action)
            .all(|e| effective(e.action, &snapshot) != Some(*chord))
    });
    out
}

/// Installs the user's overrides for [`match_shortcut`] and the shortcut hints.
pub fn set_overrides(map: &std::collections::BTreeMap<String, String>) {
    let resolved = resolve_overrides(map);
    if let Ok(mut guard) = OVERRIDES.write() {
        *guard = resolved;
    }
}

/// The chord currently bound to a remappable action.
pub fn effective_chord(action: AppShortcut) -> Option<Chord> {
    let overrides = read_overrides();
    effective_in(action, &overrides)
}

fn effective_in(action: AppShortcut, overrides: &[(AppShortcut, Chord)]) -> Option<Chord> {
    overrides
        .iter()
        .find(|(a, _)| *a == action)
        .map(|(_, c)| *c)
        .or_else(|| {
            REMAPPABLE
                .iter()
                .find(|e| e.action == action)
                .map(|e| e.default)
        })
}

/// Maps a default hint (`"Ctrl+Shift+G"`) to the label of the chord now bound to that
/// action. Hints that are not remappable defaults are returned unchanged.
pub fn effective_hint(default_hint: &'static str) -> std::borrow::Cow<'static, str> {
    let Some(entry) = REMAPPABLE
        .iter()
        .find(|e| e.default.to_string() == default_hint)
    else {
        return std::borrow::Cow::Borrowed(default_hint);
    };
    match effective_chord(entry.action) {
        Some(chord) if chord != entry.default => std::borrow::Cow::Owned(chord.to_string()),
        _ => std::borrow::Cow::Borrowed(default_hint),
    }
}

fn apply_overrides(
    default: Option<AppShortcut>,
    chord: Option<Chord>,
    overrides: &[(AppShortcut, Chord)],
) -> Option<AppShortcut> {
    if overrides.is_empty() {
        return default;
    }
    if let Some(chord) = chord {
        if let Some((action, _)) = overrides.iter().find(|(_, c)| *c == chord) {
            return Some(*action);
        }
    }
    match default {
        Some(action) if overrides.iter().any(|(a, _)| *a == action) => None,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn char_key(s: &str) -> Key {
        Key::Character(s.into())
    }

    #[test]
    fn maps_core_tab_split_and_palette_shortcuts() {
        let ctrl = Modifiers::CTRL;
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;

        assert_eq!(
            match_shortcut(&char_key("t"), &char_key("t"), ctrl),
            Some(AppShortcut::NewTab)
        );
        assert_eq!(
            match_shortcut(&char_key("w"), &char_key("w"), ctrl),
            Some(AppShortcut::ClosePane)
        );
        assert_eq!(
            match_shortcut(&char_key("k"), &char_key("k"), ctrl),
            Some(AppShortcut::ToggleCommandPalette)
        );
        assert_eq!(
            match_shortcut(&char_key(","), &char_key(","), ctrl),
            Some(AppShortcut::ToggleSettings)
        );
        assert_eq!(
            match_shortcut(&char_key(","), &char_key("<"), ctrl_shift),
            None
        );
        assert_eq!(
            match_shortcut(&char_key("d"), &char_key("D"), ctrl_shift),
            Some(AppShortcut::SplitVertical)
        );
        assert_eq!(
            match_shortcut(&char_key("e"), &char_key("E"), ctrl_shift),
            Some(AppShortcut::SplitHorizontal)
        );
        assert_eq!(
            match_shortcut(&Key::Named(Named::Tab), &Key::Named(Named::Tab), ctrl),
            Some(AppShortcut::NextTab)
        );
        assert_eq!(
            match_shortcut(&Key::Named(Named::Tab), &Key::Named(Named::Tab), ctrl_shift),
            Some(AppShortcut::PrevTab)
        );
        assert_eq!(
            match_shortcut(&char_key("b"), &char_key("B"), ctrl_shift),
            Some(AppShortcut::ToggleBlocksMode)
        );
        assert_eq!(
            match_shortcut(&char_key("n"), &char_key("N"), ctrl_shift),
            Some(AppShortcut::ToggleNotes)
        );
        assert_eq!(
            match_shortcut(&char_key("o"), &char_key("O"), ctrl_shift),
            Some(AppShortcut::ToggleBrowser)
        );
        assert_eq!(
            match_shortcut(&char_key("a"), &char_key("A"), ctrl_shift),
            Some(AppShortcut::OpenAgentPicker)
        );
        assert_eq!(
            match_shortcut(&char_key("i"), &char_key("I"), ctrl_shift),
            Some(AppShortcut::ToggleComposer)
        );
        assert_eq!(
            match_shortcut(&char_key("p"), &char_key("P"), ctrl_shift),
            Some(AppShortcut::ToggleProcesses)
        );
        assert_eq!(
            match_shortcut(&char_key("g"), &char_key("G"), ctrl_shift),
            Some(AppShortcut::ToggleGit)
        );
        assert_eq!(
            match_shortcut(&char_key("i"), &char_key("i"), ctrl),
            Some(AppShortcut::ToggleInspector)
        );
        assert_eq!(
            match_shortcut(
                &Key::Named(Named::ArrowUp),
                &Key::Named(Named::ArrowUp),
                ctrl
            ),
            Some(AppShortcut::SelectPrevBlock)
        );
        assert_eq!(
            match_shortcut(
                &Key::Named(Named::ArrowDown),
                &Key::Named(Named::ArrowDown),
                ctrl
            ),
            Some(AppShortcut::SelectNextBlock)
        );
        assert!(AppShortcut::SelectPrevBlock.is_block_navigation());
        assert!(AppShortcut::SelectNextBlock.is_block_navigation());
        assert_eq!(
            match_shortcut(&char_key("r"), &char_key("r"), ctrl),
            Some(AppShortcut::HistorySearch)
        );
        assert!(AppShortcut::HistorySearch.is_block_navigation());
        assert!(!AppShortcut::ToggleBlocksMode.is_block_navigation());

        // Editor & file shortcuts
        assert_eq!(
            match_shortcut(&char_key("p"), &char_key("p"), ctrl),
            Some(AppShortcut::QuickOpenFile)
        );
        assert_eq!(
            match_shortcut(&char_key("o"), &char_key("o"), ctrl),
            Some(AppShortcut::OpenFileDialog)
        );
        assert_eq!(
            match_shortcut(&char_key("s"), &char_key("s"), ctrl),
            Some(AppShortcut::SaveFile)
        );
        assert_eq!(
            match_shortcut(&char_key("f"), &char_key("f"), ctrl),
            Some(AppShortcut::FindInFile)
        );
        assert_eq!(
            match_shortcut(&char_key("b"), &char_key("b"), ctrl),
            Some(AppShortcut::ToggleSidebar)
        );
        assert_eq!(
            match_shortcut(&char_key("i"), &char_key("i"), ctrl),
            Some(AppShortcut::ToggleInspector)
        );
        assert!(AppShortcut::SaveFile.is_terminal_passthrough());
        assert!(AppShortcut::FindInFile.is_terminal_passthrough());
        assert!(!AppShortcut::QuickOpenFile.is_terminal_passthrough());
        assert!(!AppShortcut::OpenFileDialog.is_terminal_passthrough());
        assert!(AppShortcut::ToggleSidebar.is_terminal_passthrough());
        assert!(AppShortcut::ToggleInspector.is_terminal_passthrough());
    }

    #[test]
    fn maps_ctrl_1_through_9_to_zero_based_tab_indices() {
        let ctrl = Modifiers::CTRL;
        for digit in 1..=9u8 {
            let s = digit.to_string();
            assert_eq!(
                match_shortcut(&char_key(&s), &char_key(&s), ctrl),
                Some(AppShortcut::SelectTab((digit - 1) as usize))
            );
        }
        // Ctrl+0 is not a tab shortcut
        assert_eq!(match_shortcut(&char_key("0"), &char_key("0"), ctrl), None);
        // Ctrl+Shift+1 should not match SelectTab
        assert_eq!(
            match_shortcut(
                &char_key("1"),
                &char_key("!"),
                Modifiers::CTRL | Modifiers::SHIFT
            ),
            None
        );
    }

    #[test]
    fn preserves_terminal_ctrl_sequences_and_clipboard_shortcuts() {
        let ctrl = Modifiers::CTRL;
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;

        // Ctrl+C (SIGINT), Ctrl+D (EOF), Ctrl+E (end-of-line), Ctrl+L (clear) must go to PTY
        for ch in ["c", "d", "e", "l", "a", "z"] {
            assert_eq!(
                match_shortcut(&char_key(ch), &char_key(ch), ctrl),
                None,
                "Ctrl+{ch} should flow to PTY"
            );
        }

        // Ctrl+Shift+C / Ctrl+Shift+V belong to terminal copy/paste
        assert_eq!(
            match_shortcut(&char_key("c"), &char_key("C"), ctrl_shift),
            None
        );
        assert_eq!(
            match_shortcut(&char_key("v"), &char_key("V"), ctrl_shift),
            None
        );

        // Plain keys, Alt combos, and AltGr (Ctrl+Alt) must never trigger app shortcuts
        assert_eq!(
            match_shortcut(&char_key("t"), &char_key("t"), Modifiers::empty()),
            None
        );
        assert_eq!(
            match_shortcut(&char_key("t"), &char_key("t"), Modifiers::ALT),
            None
        );
        assert_eq!(
            match_shortcut(
                &char_key("t"),
                &char_key("t"),
                Modifiers::CTRL | Modifiers::ALT
            ),
            None
        );
    }

    #[test]
    fn rejects_logo_modifier_and_unmapped_ctrl_shift_chords() {
        let ctrl_logo = Modifiers::CTRL | Modifiers::LOGO;
        assert_eq!(
            match_shortcut(&char_key("t"), &char_key("t"), ctrl_logo),
            None
        );
        assert_eq!(
            match_shortcut(&char_key("k"), &char_key("k"), Modifiers::LOGO),
            None
        );

        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        for unmapped in ["w", "k", "x", "z"] {
            assert_eq!(
                match_shortcut(&char_key(unmapped), &char_key(unmapped), ctrl_shift),
                None,
                "Ctrl+Shift+{unmapped} should not map to an app shortcut"
            );
        }
    }

    #[test]
    fn matches_shortcuts_via_modified_key_fallback_and_classifies_block_navigation() {
        let ctrl = Modifiers::CTRL;
        assert_eq!(
            match_shortcut(&Key::Unidentified, &char_key("k"), ctrl),
            Some(AppShortcut::ToggleCommandPalette)
        );
        assert_eq!(
            match_shortcut(&Key::Unidentified, &char_key("3"), ctrl),
            Some(AppShortcut::SelectTab(2))
        );
        assert_eq!(
            match_shortcut(
                &Key::Unidentified,
                &Key::Named(Named::Tab),
                Modifiers::CTRL | Modifiers::SHIFT
            ),
            Some(AppShortcut::PrevTab)
        );

        let non_block_shortcuts = [
            AppShortcut::NewTab,
            AppShortcut::ClosePane,
            AppShortcut::SplitVertical,
            AppShortcut::SplitHorizontal,
            AppShortcut::NextTab,
            AppShortcut::PrevTab,
            AppShortcut::SelectTab(0),
            AppShortcut::ToggleCommandPalette,
            AppShortcut::ToggleSettings,
            AppShortcut::OpenAgentPicker,
            AppShortcut::ToggleBlocksMode,
        ];
        for shortcut in non_block_shortcuts {
            assert!(!shortcut.is_block_navigation());
        }
    }

    #[test]
    fn ctrl_shift_space_opens_quick_select_with_named_or_text_space() {
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let space = Key::Named(Named::Space);
        assert_eq!(
            match_shortcut(&space, &space, ctrl_shift),
            Some(AppShortcut::QuickSelect)
        );
        assert_eq!(
            match_shortcut(&char_key(" "), &char_key(" "), ctrl_shift),
            Some(AppShortcut::QuickSelect)
        );
        // Ctrl+Space sem Shift continua indo ao terminal (NUL).
        assert_eq!(match_shortcut(&space, &space, Modifiers::CTRL), None);
        assert_eq!(
            Chord::from_event(&space, &space, ctrl_shift),
            Chord::parse("Ctrl+Shift+Space")
        );
    }

    #[test]
    fn chord_parse_and_display_round_trip() {
        for text in [
            "Ctrl+Shift+G",
            "Ctrl+T",
            "Ctrl+Tab",
            "Ctrl+Shift+Tab",
            "Ctrl+Up",
            "Ctrl+,",
            "Ctrl+Shift+Space",
        ] {
            let chord = Chord::parse(text).expect(text);
            assert_eq!(chord.to_string(), text);
        }
        assert_eq!(Chord::parse("ctrl+shift+g"), Chord::parse("Ctrl+Shift+G"));
        assert_eq!(Chord::parse("Shift+G"), None);
        assert_eq!(Chord::parse("Ctrl+F5"), None);
        assert_eq!(Chord::parse("Ctrl+"), None);
        assert!(Chord::parse("Ctrl+C").unwrap().is_reserved());
        assert!(Chord::parse("Ctrl+3").unwrap().is_reserved());
        assert!(Chord::parse("Ctrl+Shift+V").unwrap().is_reserved());
        assert!(!Chord::parse("Ctrl+Shift+H").unwrap().is_reserved());
        assert!(Chord::parse("Ctrl+Space").unwrap().is_reserved());
        assert!(!Chord::parse("Ctrl+Shift+Space").unwrap().is_reserved());
        assert_eq!(
            Chord::from_event(
                &char_key("g"),
                &char_key("G"),
                Modifiers::CTRL | Modifiers::SHIFT
            ),
            Chord::parse("Ctrl+Shift+G")
        );
        assert_eq!(
            Chord::from_event(
                &char_key("g"),
                &char_key("g"),
                Modifiers::CTRL | Modifiers::ALT
            ),
            None
        );
    }

    #[test]
    fn defaults_are_unique_and_match_the_built_in_table() {
        for (i, a) in REMAPPABLE.iter().enumerate() {
            assert!(!a.default.is_reserved(), "{} default is reserved", a.id);
            for b in &REMAPPABLE[i + 1..] {
                assert_ne!(a.id, b.id);
                assert_ne!(a.default, b.default, "{} and {}", a.id, b.id);
            }
            let (key, mods) = chord_event(a.default);
            assert_eq!(
                match_default_shortcut(&key, &key, mods),
                Some(a.action),
                "{}",
                a.id
            );
        }
    }

    fn chord_event(chord: Chord) -> (Key, Modifiers) {
        let key = match chord.key {
            ChordKey::Char(c) => Key::Character(c.to_string().into()),
            ChordKey::Tab => Key::Named(Named::Tab),
            ChordKey::Up => Key::Named(Named::ArrowUp),
            ChordKey::Down => Key::Named(Named::ArrowDown),
            ChordKey::Left => Key::Named(Named::ArrowLeft),
            ChordKey::Right => Key::Named(Named::ArrowRight),
            ChordKey::Space => Key::Named(Named::Space),
        };
        let mods = if chord.shift {
            Modifiers::CTRL | Modifiers::SHIFT
        } else {
            Modifiers::CTRL
        };
        (key, mods)
    }

    #[test]
    fn overrides_rebind_and_free_the_old_chord() {
        let mut map = std::collections::BTreeMap::new();
        map.insert("git".to_string(), "Ctrl+Shift+H".to_string());
        map.insert("unknown".to_string(), "Ctrl+Shift+J".to_string());
        map.insert("notes".to_string(), "Ctrl+C".to_string()); // reserved
        map.insert("browser".to_string(), "Ctrl+T".to_string()); // taken by new_tab
        let overrides = resolve_overrides(&map);
        assert_eq!(
            overrides,
            vec![(
                AppShortcut::ToggleGit,
                Chord::parse("Ctrl+Shift+H").unwrap()
            )]
        );

        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let run = |k: &str, mods| {
            let key = char_key(k);
            apply_overrides(
                match_default_shortcut(&key, &key, mods),
                Chord::from_event(&key, &key, mods),
                &overrides,
            )
        };
        assert_eq!(run("h", ctrl_shift), Some(AppShortcut::ToggleGit));
        assert_eq!(run("g", ctrl_shift), None);
        assert_eq!(run("t", Modifiers::CTRL), Some(AppShortcut::NewTab));
        assert_eq!(
            effective_in(AppShortcut::ToggleGit, &overrides).map(|c| c.to_string()),
            Some("Ctrl+Shift+H".to_string())
        );
    }

    #[test]
    fn swapped_overrides_are_both_kept() {
        let mut map = std::collections::BTreeMap::new();
        map.insert("notes".to_string(), "Ctrl+Shift+G".to_string());
        map.insert("git".to_string(), "Ctrl+Shift+N".to_string());
        assert_eq!(resolve_overrides(&map).len(), 2);
    }

    #[test]
    fn keyboard_resize_and_rename_chords() {
        let named = |n: Named| Key::Named(n);
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        for (n, step) in [
            (Named::ArrowLeft, PaneResize::Left),
            (Named::ArrowRight, PaneResize::Right),
            (Named::ArrowUp, PaneResize::Up),
            (Named::ArrowDown, PaneResize::Down),
            (Named::Home, PaneResize::Min),
            (Named::End, PaneResize::Max),
        ] {
            assert_eq!(
                match_default_shortcut(&named(n), &named(n), ctrl_shift),
                Some(AppShortcut::ResizePane(step))
            );
        }
        // Ctrl+setas sem Shift continuam sendo a navegacao de blocos.
        assert_eq!(
            match_default_shortcut(
                &named(Named::ArrowUp),
                &named(Named::ArrowUp),
                Modifiers::CTRL
            ),
            Some(AppShortcut::SelectPrevBlock)
        );
        assert_eq!(
            match_default_shortcut(
                &named(Named::ArrowLeft),
                &named(Named::ArrowLeft),
                Modifiers::CTRL
            ),
            None
        );
        let f2 = named(Named::F2);
        assert_eq!(
            match_default_shortcut(&f2, &f2, Modifiers::empty()),
            Some(AppShortcut::RenameTab)
        );
        assert_eq!(match_default_shortcut(&f2, &f2, Modifiers::SHIFT), None);
        assert_eq!(match_default_shortcut(&f2, &f2, Modifiers::CTRL), None);
        assert!(AppShortcut::RenameTab.is_text_editing_conflict());
        assert!(AppShortcut::ResizePane(PaneResize::Left).is_text_editing_conflict());
        assert!(!AppShortcut::SaveFile.is_text_editing_conflict());
    }
}
