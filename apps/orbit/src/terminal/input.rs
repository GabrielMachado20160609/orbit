use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};
use orbit_term::{encode_key, Scroll, TermKey, TermMode, TermModifiers};

/// High-level action produced by translating an Iced keyboard event.
#[derive(Debug, Clone)]
pub enum KeyAction {
    Copy,
    Paste,
    Scroll(Scroll),
    SendBytes(Vec<u8>),
}

impl PartialEq for KeyAction {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Copy, Self::Copy) | (Self::Paste, Self::Paste) => true,
            (Self::SendBytes(a), Self::SendBytes(b)) => a == b,
            (Self::Scroll(a), Self::Scroll(b)) => {
                matches!(
                    (a, b),
                    (Scroll::PageUp, Scroll::PageUp)
                        | (Scroll::PageDown, Scroll::PageDown)
                        | (Scroll::Top, Scroll::Top)
                        | (Scroll::Bottom, Scroll::Bottom)
                ) || matches!((a, b), (Scroll::Delta(x), Scroll::Delta(y)) if x == y)
            }
            _ => false,
        }
    }
}

impl Eq for KeyAction {}

/// Translate an Iced keyboard press into either a terminal UI shortcut or raw PTY bytes.
pub fn map_iced_key(
    key: &Key,
    modified_key: &Key,
    modifiers: Modifiers,
    text: Option<&str>,
    mode: TermMode,
) -> Option<KeyAction> {
    let ctrl = modifiers.control();
    let shift = modifiers.shift();
    let alt = modifiers.alt();
    let logo = modifiers.logo();

    // Clipboard shortcuts: Ctrl+Shift+C / Ctrl+Shift+V (and Ctrl+Insert / Shift+Insert)
    if ctrl && shift && !alt && !logo {
        if is_char_key(key, modified_key, 'c') {
            return Some(KeyAction::Copy);
        }
        if is_char_key(key, modified_key, 'v') {
            return Some(KeyAction::Paste);
        }
    }

    if !alt && !logo {
        if ctrl && !shift && matches!(key, Key::Named(Named::Insert)) {
            return Some(KeyAction::Copy);
        }
        if shift && !ctrl && matches!(key, Key::Named(Named::Insert)) {
            return Some(KeyAction::Paste);
        }
    }

    // Scrollback navigation shortcuts when on the primary screen
    if shift && !ctrl && !alt && !logo && !mode.contains(TermMode::ALT_SCREEN) {
        match key {
            Key::Named(Named::PageUp) => return Some(KeyAction::Scroll(Scroll::PageUp)),
            Key::Named(Named::PageDown) => return Some(KeyAction::Scroll(Scroll::PageDown)),
            Key::Named(Named::Home) => return Some(KeyAction::Scroll(Scroll::Top)),
            Key::Named(Named::End) => return Some(KeyAction::Scroll(Scroll::Bottom)),
            _ => {}
        }
    }

    // Tecla morta (`~`, `´`, `^`): o Windows informa a tecla sem texto e sem caractere. O
    // acento sai junto com a próxima letra, então nada vai para o terminal agora.
    let dead_key = matches!(key, Key::Character(_))
        && matches!(modified_key, Key::Unidentified)
        && text.is_none_or(str::is_empty);
    if dead_key && ctrl == alt && !logo {
        return None;
    }

    // Texto que a tecla morta mudou: `~` + espaço vira `~`, e `~` + `x` vira `~x`.
    if !ctrl && !alt && !logo {
        if let Some(t) = text.filter(|t| !t.chars().any(char::is_control)) {
            let from_space = matches!(key, Key::Named(Named::Space)) && !t.is_empty() && t != " ";
            if from_space || t.chars().count() > 1 {
                return Some(KeyAction::SendBytes(t.as_bytes().to_vec()));
            }
        }
    }

    let term_mods = TermModifiers {
        shift,
        ctrl,
        alt,
        super_key: logo,
    };

    if let Some(term_key) = to_term_key(key, modified_key, term_mods) {
        return encode_key(&term_key, term_mods, text, mode).map(KeyAction::SendBytes);
    }

    // Fallback for composed / dead-key / IME text when no modifier chord is active
    if !ctrl && !alt && !logo {
        if let Some(t) = text {
            if !t.is_empty() && t.chars().all(|c| !c.is_control()) {
                return Some(KeyAction::SendBytes(t.as_bytes().to_vec()));
            }
        }
    }

    None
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

fn to_term_key(key: &Key, modified_key: &Key, modifiers: TermModifiers) -> Option<TermKey> {
    if let Key::Named(named) = key {
        return named_to_term_key(*named);
    }
    if let Key::Named(named) = modified_key {
        return named_to_term_key(*named);
    }

    // For Ctrl chords, prefer the unmodified base key (e.g. Ctrl+Shift+- -> '-' or '_'),
    // whereas for plain/Alt typing prefer `modified_key` so shifted characters work cleanly.
    let preferred = if modifiers.ctrl && !modifiers.alt {
        key
    } else {
        modified_key
    };

    for candidate in [preferred, key, modified_key] {
        if let Key::Character(s) = candidate {
            let mut chars = s.chars();
            if let Some(c) = chars.next() {
                if chars.next().is_none() {
                    return Some(TermKey::Char(c));
                }
            }
        }
    }

    None
}

fn named_to_term_key(named: Named) -> Option<TermKey> {
    match named {
        Named::Enter => Some(TermKey::Enter),
        Named::Tab => Some(TermKey::Tab),
        Named::Backspace => Some(TermKey::Backspace),
        Named::Escape => Some(TermKey::Escape),
        Named::Space => Some(TermKey::Space),
        Named::ArrowUp => Some(TermKey::ArrowUp),
        Named::ArrowDown => Some(TermKey::ArrowDown),
        Named::ArrowLeft => Some(TermKey::ArrowLeft),
        Named::ArrowRight => Some(TermKey::ArrowRight),
        Named::Home => Some(TermKey::Home),
        Named::End => Some(TermKey::End),
        Named::PageUp => Some(TermKey::PageUp),
        Named::PageDown => Some(TermKey::PageDown),
        Named::Insert => Some(TermKey::Insert),
        Named::Delete => Some(TermKey::Delete),
        Named::F1 => Some(TermKey::F(1)),
        Named::F2 => Some(TermKey::F(2)),
        Named::F3 => Some(TermKey::F(3)),
        Named::F4 => Some(TermKey::F(4)),
        Named::F5 => Some(TermKey::F(5)),
        Named::F6 => Some(TermKey::F(6)),
        Named::F7 => Some(TermKey::F(7)),
        Named::F8 => Some(TermKey::F(8)),
        Named::F9 => Some(TermKey::F(9)),
        Named::F10 => Some(TermKey::F(10)),
        Named::F11 => Some(TermKey::F(11)),
        Named::F12 => Some(TermKey::F(12)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_clipboard_and_scroll_shortcuts() {
        let mode = TermMode::default();
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;

        assert_eq!(
            map_iced_key(
                &Key::Character("c".into()),
                &Key::Character("C".into()),
                ctrl_shift,
                None,
                mode,
            ),
            Some(KeyAction::Copy)
        );
        assert_eq!(
            map_iced_key(
                &Key::Character("v".into()),
                &Key::Character("V".into()),
                ctrl_shift,
                None,
                mode,
            ),
            Some(KeyAction::Paste)
        );
        assert_eq!(
            map_iced_key(
                &Key::Named(Named::PageUp),
                &Key::Named(Named::PageUp),
                Modifiers::SHIFT,
                None,
                mode,
            ),
            Some(KeyAction::Scroll(Scroll::PageUp))
        );
        // In alt-screen (vim/htop), Shift+PageUp goes to the PTY instead of scrollback
        assert_eq!(
            map_iced_key(
                &Key::Named(Named::PageUp),
                &Key::Named(Named::PageUp),
                Modifiers::SHIFT,
                None,
                mode | TermMode::ALT_SCREEN,
            ),
            Some(KeyAction::SendBytes(b"\x1b[5;2~".to_vec()))
        );
    }

    #[test]
    fn maps_ctrl_c_decckm_arrows_fkeys_and_alt_prefix() {
        let normal = TermMode::default();
        let app_cursor = normal | TermMode::APP_CURSOR;

        assert_eq!(
            map_iced_key(
                &Key::Character("c".into()),
                &Key::Character("c".into()),
                Modifiers::CTRL,
                None,
                normal,
            ),
            Some(KeyAction::SendBytes(vec![0x03]))
        );
        assert_eq!(
            map_iced_key(
                &Key::Named(Named::ArrowUp),
                &Key::Named(Named::ArrowUp),
                Modifiers::empty(),
                None,
                normal,
            ),
            Some(KeyAction::SendBytes(b"\x1b[A".to_vec()))
        );
        assert_eq!(
            map_iced_key(
                &Key::Named(Named::ArrowUp),
                &Key::Named(Named::ArrowUp),
                Modifiers::empty(),
                None,
                app_cursor,
            ),
            Some(KeyAction::SendBytes(b"\x1bOA".to_vec()))
        );
        assert_eq!(
            map_iced_key(
                &Key::Named(Named::F10),
                &Key::Named(Named::F10),
                Modifiers::empty(),
                None,
                normal,
            ),
            Some(KeyAction::SendBytes(b"\x1b[21~".to_vec()))
        );
        assert_eq!(
            map_iced_key(
                &Key::Character("f".into()),
                &Key::Character("f".into()),
                Modifiers::ALT,
                None,
                normal,
            ),
            Some(KeyAction::SendBytes(b"\x1bf".to_vec()))
        );
    }

    #[test]
    fn kitty_mode_maps_iced_chords_to_csi_u_and_keeps_layout_text() {
        let kitty = TermMode::DISAMBIGUATE_ESC_CODES;
        let send = |b: &str| Some(KeyAction::SendBytes(b.as_bytes().to_vec()));
        let enter = Key::Named(Named::Enter);
        assert_eq!(
            map_iced_key(&enter, &enter, Modifiers::SHIFT, None, kitty),
            send("\x1b[13;2u")
        );
        assert_eq!(
            map_iced_key(&enter, &enter, Modifiers::empty(), Some("\r"), kitty),
            send("\r")
        );
        let i = Key::Character("i".into());
        assert_eq!(
            map_iced_key(&i, &i, Modifiers::CTRL, None, kitty),
            send("\x1b[105;5u")
        );
        // Ctrl+Shift+C stays the copy shortcut.
        let c = Key::Character("c".into());
        assert_eq!(
            map_iced_key(&c, &c, Modifiers::CTRL | Modifiers::SHIFT, None, kitty),
            Some(KeyAction::Copy)
        );
        // AltGr on ABNT2 and dead-key accents still type the character.
        let q = Key::Character("q".into());
        assert_eq!(
            map_iced_key(&q, &q, Modifiers::CTRL | Modifiers::ALT, Some("/"), kitty),
            send("/")
        );
        let e = Key::Character("e".into());
        assert_eq!(
            map_iced_key(&e, &e, Modifiers::empty(), Some("é"), kitty),
            send("é")
        );
    }

    #[test]
    fn dead_key_waits_for_the_next_letter() {
        let mode = TermMode::default();
        let none = Modifiers::empty();
        let send = |s: &str| Some(KeyAction::SendBytes(s.as_bytes().to_vec()));
        let tilde = Key::Character("~".into());
        assert_eq!(
            map_iced_key(&tilde, &Key::Unidentified, none, None, mode),
            None
        );
        let a = Key::Character("a".into());
        let composed = Key::Character("ã".into());
        assert_eq!(
            map_iced_key(&a, &composed, none, Some("ã"), mode),
            send("ã")
        );
        let space = Key::Named(Named::Space);
        assert_eq!(
            map_iced_key(&space, &tilde, none, Some("~"), mode),
            send("~")
        );
        assert_eq!(
            map_iced_key(&space, &space, none, Some(" "), mode),
            send(" ")
        );
        let x = Key::Character("x".into());
        assert_eq!(map_iced_key(&x, &x, none, Some("~x"), mode), send("~x"));
        // Sem tecla morta o til continua saindo na hora.
        assert_eq!(
            map_iced_key(&tilde, &tilde, none, Some("~"), mode),
            send("~")
        );
    }

    #[test]
    fn ignores_bare_modifier_keys_and_forwards_composed_utf8() {
        let mode = TermMode::default();
        assert_eq!(
            map_iced_key(
                &Key::Named(Named::Shift),
                &Key::Named(Named::Shift),
                Modifiers::SHIFT,
                None,
                mode,
            ),
            None
        );
        assert_eq!(
            map_iced_key(
                &Key::Unidentified,
                &Key::Unidentified,
                Modifiers::empty(),
                Some("ã"),
                mode,
            ),
            Some(KeyAction::SendBytes("ã".as_bytes().to_vec()))
        );
    }
}
