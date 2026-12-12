use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};

/// Global application shortcuts that take precedence over terminal PTY input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppShortcut {
    NewTab,
    ClosePane,
    SplitVertical,
    SplitHorizontal,
    NextTab,
    PrevTab,
    /// Switch to the tab at the given 0-based index (`Ctrl+1` => `0` .. `Ctrl+9` => `8`).
    SelectTab(usize),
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
    /// Ctrl+R: historico de comandos do workspace (so com blocos; sem eles vai ao shell).
    HistorySearch,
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
    let ctrl = modifiers.control();
    let shift = modifiers.shift();
    let alt = modifiers.alt();
    let logo = modifiers.logo();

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
        if is_char_key(key, modified_key, 'g') {
            return Some(AppShortcut::ToggleGit);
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
        for unmapped in ["t", "w", "k", "x", "z"] {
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
}
