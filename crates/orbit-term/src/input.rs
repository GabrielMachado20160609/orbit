use alacritty_terminal::term::TermMode;

/// Platform-independent key abstraction for terminal byte encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermKey {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Space,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

/// Active keyboard modifiers for a key press.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TermModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub super_key: bool,
}

impl TermModifiers {
    pub const NONE: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
        super_key: false,
    };

    /// Standard xterm modifier parameter (`1 + shift + 2*alt + 4*ctrl`), or `None` if unmodified.
    pub fn xterm_param(self) -> Option<u8> {
        let mut code = 1u8;
        if self.shift {
            code += 1;
        }
        if self.alt {
            code += 2;
        }
        if self.ctrl {
            code += 4;
        }
        (code > 1).then_some(code)
    }
}

/// Encode a key press into PTY byte sequences respecting terminal modes (DECCKM, LNM, etc.).
pub fn encode_key(
    key: &TermKey,
    modifiers: TermModifiers,
    text: Option<&str>,
    mode: TermMode,
) -> Option<Vec<u8>> {
    // Ignore Super/Meta-only chords so OS shortcuts don't leak garbage into the PTY.
    if modifiers.super_key {
        return None;
    }

    // Handle AltGr (reported as Ctrl+Alt on Windows and many Linux layouts):
    // if the layout produced printable text, send that text directly instead of a control byte.
    if modifiers.ctrl && modifiers.alt {
        if let Some(t) = text {
            if !t.is_empty() && t.chars().all(|c| !c.is_control()) {
                return Some(t.as_bytes().to_vec());
            }
        }
    }

    // Kitty keyboard protocol: only when the program asked for it (`CSI > flags u`).
    let all_keys = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    if all_keys || mode.contains(TermMode::DISAMBIGUATE_ESC_CODES) {
        if let Some(bytes) = encode_kitty_key(key, modifiers, text, all_keys) {
            return Some(bytes);
        }
    }

    let app_cursor = mode.contains(TermMode::APP_CURSOR);

    match *key {
        TermKey::ArrowUp => Some(encode_cursor_key(b'A', modifiers, app_cursor)),
        TermKey::ArrowDown => Some(encode_cursor_key(b'B', modifiers, app_cursor)),
        TermKey::ArrowRight => Some(encode_cursor_key(b'C', modifiers, app_cursor)),
        TermKey::ArrowLeft => Some(encode_cursor_key(b'D', modifiers, app_cursor)),
        TermKey::Home => Some(encode_cursor_key(b'H', modifiers, app_cursor)),
        TermKey::End => Some(encode_cursor_key(b'F', modifiers, app_cursor)),

        TermKey::Insert => Some(encode_tilde_key(2, modifiers)),
        TermKey::Delete => Some(encode_tilde_key(3, modifiers)),
        TermKey::PageUp => Some(encode_tilde_key(5, modifiers)),
        TermKey::PageDown => Some(encode_tilde_key(6, modifiers)),

        TermKey::F(n) => encode_function_key(n, modifiers),

        TermKey::Tab => {
            if modifiers.shift && !modifiers.ctrl && !modifiers.alt {
                Some(b"\x1b[Z".to_vec())
            } else if modifiers.alt {
                Some(b"\x1b\t".to_vec())
            } else {
                Some(b"\t".to_vec())
            }
        }

        TermKey::Enter => {
            let mut bytes = Vec::with_capacity(3);
            if modifiers.alt {
                bytes.push(0x1b);
            }
            if mode.contains(TermMode::LINE_FEED_NEW_LINE) {
                bytes.extend_from_slice(b"\r\n");
            } else {
                bytes.push(b'\r');
            }
            Some(bytes)
        }

        TermKey::Backspace => {
            let base = if modifiers.ctrl { 0x08 } else { 0x7f };
            if modifiers.alt {
                Some(vec![0x1b, base])
            } else {
                Some(vec![base])
            }
        }

        TermKey::Escape => {
            if modifiers.alt {
                Some(vec![0x1b, 0x1b])
            } else {
                Some(vec![0x1b])
            }
        }

        TermKey::Space => {
            let base = if modifiers.ctrl { 0x00 } else { b' ' };
            if modifiers.alt {
                Some(vec![0x1b, base])
            } else {
                Some(vec![base])
            }
        }

        TermKey::Char(c) => encode_char_key(c, modifiers, text),
    }
}

/// `CSI <code>u`, or `CSI <code>;<mods>u` when a modifier is held.
fn csi_u(code: u32, modifiers: TermModifiers) -> Vec<u8> {
    match modifiers.xterm_param() {
        Some(m) => format!("\x1b[{code};{m}u"),
        None => format!("\x1b[{code}u"),
    }
    .into_bytes()
}

/// Codificação do protocolo de teclado Kitty para as teclas que ele torna inequívocas.
///
/// `None` devolve a tecla para a codificação tradicional: setas, Home/End, PgUp/PgDn
/// e F1–F12 já são inequívocas, e a digitação comum (com ou sem Shift) continua
/// enviando o texto enquanto o programa não pede todas as teclas como escape.
fn encode_kitty_key(
    key: &TermKey,
    modifiers: TermModifiers,
    text: Option<&str>,
    all_keys: bool,
) -> Option<Vec<u8>> {
    let modified = modifiers.shift || modifiers.ctrl || modifiers.alt;
    // Enter, Tab e Backspace sem modificador mantêm os bytes de sempre (o shell depende deles).
    let functional = |code: u32| (modified || all_keys).then(|| csi_u(code, modifiers));
    match *key {
        TermKey::Escape => Some(csi_u(27, modifiers)),
        TermKey::Enter => functional(13),
        TermKey::Tab => functional(9),
        TermKey::Backspace => functional(127),
        TermKey::Space => encode_kitty_text_key(' ', modifiers, text, all_keys),
        TermKey::Char(c) => encode_kitty_text_key(c, modifiers, text, all_keys),
        _ => None,
    }
}

fn encode_kitty_text_key(
    c: char,
    modifiers: TermModifiers,
    text: Option<&str>,
    all_keys: bool,
) -> Option<Vec<u8>> {
    let typing = !modifiers.ctrl && !modifiers.alt;
    if typing && !all_keys {
        return None;
    }
    let key_code = kitty_base_char(c);
    if typing {
        // Texto composto pelo layout (tecla morta, AltGr, IME) sai como foi digitado,
        // para não trocar "é" pelo código da tecla "e".
        if let Some(t) = text.filter(|t| !t.is_empty() && t.chars().all(|ch| !ch.is_control())) {
            let mut chars = t.chars();
            let single = chars.next().filter(|_| chars.next().is_none());
            if single.map(kitty_base_char) != Some(key_code) {
                return Some(t.as_bytes().to_vec());
            }
        }
    }
    Some(csi_u(key_code as u32, modifiers))
}

/// The protocol reports a letter key by its unshifted (lowercase) code point.
fn kitty_base_char(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

fn encode_cursor_key(letter: u8, modifiers: TermModifiers, app_cursor: bool) -> Vec<u8> {
    if let Some(m) = modifiers.xterm_param() {
        format!("\x1b[1;{m}{}", letter as char).into_bytes()
    } else if app_cursor {
        vec![0x1b, b'O', letter]
    } else {
        vec![0x1b, b'[', letter]
    }
}

fn encode_tilde_key(code: u8, modifiers: TermModifiers) -> Vec<u8> {
    if let Some(m) = modifiers.xterm_param() {
        format!("\x1b[{code};{m}~").into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

fn encode_function_key(n: u8, modifiers: TermModifiers) -> Option<Vec<u8>> {
    match n {
        1..=4 => {
            let letter = match n {
                1 => 'P',
                2 => 'Q',
                3 => 'R',
                4 => 'S',
                _ => unreachable!(),
            };
            if let Some(m) = modifiers.xterm_param() {
                Some(format!("\x1b[1;{m}{letter}").into_bytes())
            } else {
                Some(format!("\x1bO{letter}").into_bytes())
            }
        }
        5 => Some(encode_tilde_key(15, modifiers)),
        6 => Some(encode_tilde_key(17, modifiers)),
        7 => Some(encode_tilde_key(18, modifiers)),
        8 => Some(encode_tilde_key(19, modifiers)),
        9 => Some(encode_tilde_key(20, modifiers)),
        10 => Some(encode_tilde_key(21, modifiers)),
        11 => Some(encode_tilde_key(23, modifiers)),
        12 => Some(encode_tilde_key(24, modifiers)),
        _ => None,
    }
}

fn encode_char_key(c: char, modifiers: TermModifiers, text: Option<&str>) -> Option<Vec<u8>> {
    if modifiers.ctrl {
        let ctrl_byte = match c {
            'a'..='z' => Some((c as u8 - b'a') + 1),
            'A'..='Z' => Some((c as u8 - b'A') + 1),
            '@' | '2' | ' ' => Some(0x00),
            '[' | '3' => Some(0x1b),
            '\\' | '4' => Some(0x1c),
            ']' | '5' => Some(0x1d),
            '^' | '6' => Some(0x1e),
            '_' | '-' | '7' | '/' => Some(0x1f),
            '8' | '?' => Some(0x7f),
            _ => None,
        }?;

        if modifiers.alt {
            return Some(vec![0x1b, ctrl_byte]);
        }
        return Some(vec![ctrl_byte]);
    }

    if modifiers.alt {
        let mut out = vec![0x1b];
        if let Some(t) = text.filter(|s| !s.is_empty() && s.chars().all(|ch| !ch.is_control())) {
            out.extend_from_slice(t.as_bytes());
        } else {
            let mut buf = [0u8; 4];
            let ch = if modifiers.shift && c.is_ascii_lowercase() {
                c.to_ascii_uppercase()
            } else {
                c
            };
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
        return Some(out);
    }

    if let Some(t) = text.filter(|s| !s.is_empty()) {
        return Some(t.as_bytes().to_vec());
    }

    let mut buf = [0u8; 4];
    Some(c.encode_utf8(&mut buf).as_bytes().to_vec())
}

/// True for control characters a paste must never carry to the PTY: C0 controls other than
/// tab, line feed and carriage return (ESC included), DEL and the 8-bit C1 controls.
pub fn is_unsafe_paste_char(c: char) -> bool {
    match c {
        '\t' | '\n' | '\r' => false,
        c => c.is_control(),
    }
}

/// Remove escape sequences and stray control characters from pasted text, keeping tabs and
/// line breaks. Whole bracketed-paste markers go first so no `[201~` residue is left behind.
pub fn sanitize_paste(text: &str) -> String {
    let without_markers = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
    without_markers
        .chars()
        .filter(|&c| !is_unsafe_paste_char(c))
        .collect()
}

/// Encode clipboard text for pasting into the PTY, honoring bracketed paste mode.
pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    // Escapes and other controls never reach the PTY from a paste: inside the bracketed
    // delimiter they could end it early, outside it they act as keystrokes.
    let safe = sanitize_paste(text);
    // Normalize CRLF and LF to CR as expected by interactive PTYs and shells.
    let normalized = safe.replace("\r\n", "\r").replace('\n', "\r");

    if mode.contains(TermMode::BRACKETED_PASTE) {
        let mut out = Vec::with_capacity(normalized.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(normalized.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        normalized.into_bytes()
    }
}

/// Wheel turned over a program that asked for mouse reports (DECSET 1000/1002/1003), such as
/// a full-screen TUI that scrolls its own content. `reports` is the number of wheel steps,
/// positive up; `col`/`row` are the 0-based cell under the pointer. Uses SGR (1006) when the
/// program asked for it, UTF-8 (1005) or the legacy X10 bytes otherwise. Empty when the
/// program did not ask for mouse reports.
pub fn encode_mouse_wheel_report(reports: i32, col: usize, row: usize, mode: TermMode) -> Vec<u8> {
    if reports == 0 || !mode.intersects(TermMode::MOUSE_MODE) {
        return Vec::new();
    }
    let button: u32 = if reports > 0 { 64 } else { 65 };
    let x = col as u32 + 1;
    let y = row as u32 + 1;
    let one: Vec<u8> = if mode.contains(TermMode::SGR_MOUSE) {
        format!("\x1b[<{button};{x};{y}M").into_bytes()
    } else {
        let mut seq = b"\x1b[M".to_vec();
        for value in [button, x, y] {
            let code = 32 + value;
            if mode.contains(TermMode::UTF8_MOUSE) {
                let ch = char::from_u32(code.min(2047)).unwrap_or(' ');
                let mut buf = [0u8; 4];
                seq.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            } else {
                seq.push(code.min(255) as u8);
            }
        }
        seq
    };
    let count = reports.unsigned_abs().min(32) as usize;
    one.repeat(count)
}

/// Encode mouse wheel lines into arrow key sequences when in alternate screen with
/// `ALTERNATE_SCROLL` enabled (e.g., `less`, `vim`, `man`).
pub fn encode_mouse_wheel_alt_scroll(delta_lines: i32, mode: TermMode) -> Vec<u8> {
    if delta_lines == 0 {
        return Vec::new();
    }
    let key = if delta_lines > 0 {
        TermKey::ArrowUp
    } else {
        TermKey::ArrowDown
    };
    let seq = encode_key(&key, TermModifiers::NONE, None, mode).unwrap_or_default();
    let count = delta_lines.unsigned_abs().min(32) as usize;
    let mut out = Vec::with_capacity(seq.len() * count);
    for _ in 0..count {
        out.extend_from_slice(&seq);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctrl() -> TermModifiers {
        TermModifiers {
            ctrl: true,
            ..Default::default()
        }
    }

    fn alt() -> TermModifiers {
        TermModifiers {
            alt: true,
            ..Default::default()
        }
    }

    fn shift() -> TermModifiers {
        TermModifiers {
            shift: true,
            ..Default::default()
        }
    }

    #[test]
    fn encodes_ctrl_letters_and_special_ctrl_chords() {
        let mode = TermMode::default();
        assert_eq!(
            encode_key(&TermKey::Char('c'), ctrl(), None, mode),
            Some(vec![0x03])
        );
        assert_eq!(
            encode_key(&TermKey::Char('C'), ctrl(), None, mode),
            Some(vec![0x03])
        );
        assert_eq!(
            encode_key(&TermKey::Char('d'), ctrl(), None, mode),
            Some(vec![0x04])
        );
        assert_eq!(
            encode_key(&TermKey::Char('l'), ctrl(), None, mode),
            Some(vec![0x0c])
        );
        assert_eq!(
            encode_key(&TermKey::Char('a'), ctrl(), None, mode),
            Some(vec![0x01])
        );
        assert_eq!(
            encode_key(&TermKey::Char('z'), ctrl(), None, mode),
            Some(vec![0x1a])
        );
        assert_eq!(
            encode_key(&TermKey::Space, ctrl(), None, mode),
            Some(vec![0x00])
        );
        assert_eq!(
            encode_key(&TermKey::Char('['), ctrl(), None, mode),
            Some(vec![0x1b])
        );
    }

    #[test]
    fn encodes_arrows_and_home_end_for_normal_and_decckm_app_cursor() {
        let normal = TermMode::default();
        let app = TermMode::default() | TermMode::APP_CURSOR;

        assert_eq!(
            encode_key(&TermKey::ArrowUp, TermModifiers::NONE, None, normal),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::ArrowDown, TermModifiers::NONE, None, normal),
            Some(b"\x1b[B".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::ArrowRight, TermModifiers::NONE, None, normal),
            Some(b"\x1b[C".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::ArrowLeft, TermModifiers::NONE, None, normal),
            Some(b"\x1b[D".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Home, TermModifiers::NONE, None, normal),
            Some(b"\x1b[H".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::End, TermModifiers::NONE, None, normal),
            Some(b"\x1b[F".to_vec())
        );

        // DECCKM (Application Cursor Keys)
        assert_eq!(
            encode_key(&TermKey::ArrowUp, TermModifiers::NONE, None, app),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::ArrowDown, TermModifiers::NONE, None, app),
            Some(b"\x1bOB".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::ArrowRight, TermModifiers::NONE, None, app),
            Some(b"\x1bOC".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::ArrowLeft, TermModifiers::NONE, None, app),
            Some(b"\x1bOD".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Home, TermModifiers::NONE, None, app),
            Some(b"\x1bOH".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::End, TermModifiers::NONE, None, app),
            Some(b"\x1bOF".to_vec())
        );

        // Modified arrows always use CSI 1;<mod>X
        assert_eq!(
            encode_key(&TermKey::ArrowRight, ctrl(), None, app),
            Some(b"\x1b[1;5C".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::ArrowLeft, alt(), None, normal),
            Some(b"\x1b[1;3D".to_vec())
        );
    }

    fn mods(shift: bool, ctrl: bool, alt: bool) -> TermModifiers {
        TermModifiers {
            shift,
            ctrl,
            alt,
            super_key: false,
        }
    }

    fn kitty(key: TermKey, m: TermModifiers, text: Option<&str>) -> Option<String> {
        encode_key(&key, m, text, TermMode::DISAMBIGUATE_ESC_CODES)
            .map(|b| String::from_utf8(b).expect("utf8"))
    }

    fn kitty_all(key: TermKey, m: TermModifiers, text: Option<&str>) -> Option<String> {
        let mode = TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC;
        encode_key(&key, m, text, mode).map(|b| String::from_utf8(b).expect("utf8"))
    }

    #[test]
    fn kitty_disambiguate_encodes_modified_keys_as_csi_u() {
        let none = TermModifiers::NONE;
        assert_eq!(
            kitty(TermKey::Enter, shift(), None).as_deref(),
            Some("\x1b[13;2u")
        );
        assert_eq!(
            kitty(TermKey::Enter, ctrl(), None).as_deref(),
            Some("\x1b[13;5u")
        );
        assert_eq!(
            kitty(TermKey::Char('i'), ctrl(), None).as_deref(),
            Some("\x1b[105;5u")
        );
        assert_eq!(kitty(TermKey::Tab, none, None).as_deref(), Some("\t"));
        assert_eq!(
            kitty(TermKey::Tab, shift(), None).as_deref(),
            Some("\x1b[9;2u")
        );
        assert_eq!(
            kitty(TermKey::Backspace, ctrl(), None).as_deref(),
            Some("\x1b[127;5u")
        );
        assert_eq!(
            kitty(TermKey::Escape, none, None).as_deref(),
            Some("\x1b[27u")
        );
        assert_eq!(
            kitty(TermKey::Space, ctrl(), None).as_deref(),
            Some("\x1b[32;5u")
        );
        assert_eq!(
            kitty(TermKey::Char('a'), alt(), Some("a")).as_deref(),
            Some("\x1b[97;3u")
        );
        // Ctrl+Shift+A reports the unshifted letter with both modifiers.
        assert_eq!(
            kitty(TermKey::Char('A'), mods(true, true, false), None).as_deref(),
            Some("\x1b[97;6u")
        );
        // Keys without a legacy control byte become reachable.
        assert_eq!(
            kitty(TermKey::Char('.'), ctrl(), None).as_deref(),
            Some("\x1b[46;5u")
        );
    }

    #[test]
    fn kitty_disambiguate_keeps_plain_typing_and_unmodified_keys() {
        let none = TermModifiers::NONE;
        assert_eq!(kitty(TermKey::Enter, none, None).as_deref(), Some("\r"));
        assert_eq!(
            kitty(TermKey::Backspace, none, None).as_deref(),
            Some("\x7f")
        );
        assert_eq!(kitty(TermKey::Space, none, Some(" ")).as_deref(), Some(" "));
        assert_eq!(
            kitty(TermKey::Char('a'), none, Some("a")).as_deref(),
            Some("a")
        );
        assert_eq!(
            kitty(TermKey::Char('A'), shift(), Some("A")).as_deref(),
            Some("A")
        );
        // ABNT2 keys and dead-key compositions go out as typed.
        assert_eq!(
            kitty(TermKey::Char('ç'), none, Some("ç")).as_deref(),
            Some("ç")
        );
        assert_eq!(
            kitty(TermKey::Char('e'), none, Some("é")).as_deref(),
            Some("é")
        );
        // AltGr (Ctrl+Alt with printable text) still types the character.
        assert_eq!(
            kitty(TermKey::Char('q'), mods(false, true, true), Some("@")).as_deref(),
            Some("@")
        );
        assert_eq!(
            kitty(TermKey::Char('e'), mods(false, true, true), Some("€")).as_deref(),
            Some("€")
        );
        // Navigation keys are already unambiguous and keep their sequences.
        assert_eq!(
            kitty(TermKey::ArrowUp, ctrl(), None).as_deref(),
            Some("\x1b[1;5A")
        );
        assert_eq!(
            kitty(TermKey::F(5), none, None).as_deref(),
            Some("\x1b[15~")
        );
        // Super chords stay with the OS.
        let sup = TermModifiers {
            super_key: true,
            ..TermModifiers::NONE
        };
        assert_eq!(kitty(TermKey::Char('c'), sup, None), None);
    }

    #[test]
    fn kitty_report_all_keys_encodes_typing_but_keeps_composed_text() {
        let none = TermModifiers::NONE;
        assert_eq!(
            kitty_all(TermKey::Char('a'), none, Some("a")).as_deref(),
            Some("\x1b[97u")
        );
        assert_eq!(
            kitty_all(TermKey::Char('A'), shift(), Some("A")).as_deref(),
            Some("\x1b[97;2u")
        );
        assert_eq!(
            kitty_all(TermKey::Enter, none, None).as_deref(),
            Some("\x1b[13u")
        );
        assert_eq!(
            kitty_all(TermKey::Tab, none, None).as_deref(),
            Some("\x1b[9u")
        );
        assert_eq!(
            kitty_all(TermKey::Backspace, none, None).as_deref(),
            Some("\x1b[127u")
        );
        assert_eq!(
            kitty_all(TermKey::Char('ç'), none, Some("ç")).as_deref(),
            Some("\x1b[231u")
        );
        assert_eq!(
            kitty_all(TermKey::Char('e'), none, Some("é")).as_deref(),
            Some("é")
        );
        assert_eq!(
            kitty_all(TermKey::Char('2'), mods(false, true, true), Some("²")).as_deref(),
            Some("²")
        );
    }

    #[test]
    fn without_kitty_flags_keys_keep_the_legacy_encoding() {
        let mode = TermMode::default();
        assert_eq!(
            encode_key(&TermKey::Enter, shift(), None, mode),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Char('i'), ctrl(), None, mode),
            Some(b"\t".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Escape, TermModifiers::NONE, None, mode),
            Some(b"\x1b".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Backspace, ctrl(), None, mode),
            Some(vec![0x08])
        );
    }

    #[test]
    fn encodes_navigation_editing_and_function_keys() {
        let mode = TermMode::default();
        assert_eq!(
            encode_key(&TermKey::PageUp, TermModifiers::NONE, None, mode),
            Some(b"\x1b[5~".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::PageDown, TermModifiers::NONE, None, mode),
            Some(b"\x1b[6~".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Insert, TermModifiers::NONE, None, mode),
            Some(b"\x1b[2~".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Delete, TermModifiers::NONE, None, mode),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Tab, TermModifiers::NONE, None, mode),
            Some(b"\t".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Tab, shift(), None, mode),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Enter, TermModifiers::NONE, None, mode),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Backspace, TermModifiers::NONE, None, mode),
            Some(vec![0x7f])
        );
        assert_eq!(
            encode_key(&TermKey::Backspace, ctrl(), None, mode),
            Some(vec![0x08])
        );
        assert_eq!(
            encode_key(&TermKey::Escape, TermModifiers::NONE, None, mode),
            Some(vec![0x1b])
        );

        // F1..F12
        assert_eq!(
            encode_key(&TermKey::F(1), TermModifiers::NONE, None, mode),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::F(4), TermModifiers::NONE, None, mode),
            Some(b"\x1bOS".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::F(5), TermModifiers::NONE, None, mode),
            Some(b"\x1b[15~".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::F(12), TermModifiers::NONE, None, mode),
            Some(b"\x1b[24~".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::F(1), shift(), None, mode),
            Some(b"\x1b[1;2P".to_vec())
        );
    }

    #[test]
    fn encodes_alt_prefix_and_preserves_altgr_printable_text() {
        let mode = TermMode::default();
        assert_eq!(
            encode_key(&TermKey::Char('b'), alt(), None, mode),
            Some(b"\x1bb".to_vec())
        );
        assert_eq!(
            encode_key(&TermKey::Backspace, alt(), None, mode),
            Some(vec![0x1b, 0x7f])
        );
        assert_eq!(
            encode_key(&TermKey::Enter, alt(), None, mode),
            Some(b"\x1b\r".to_vec())
        );

        // AltGr (Ctrl+Alt producing printable char like '/' or '@' on ABNT2)
        let altgr = TermModifiers {
            ctrl: true,
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            encode_key(&TermKey::Char('q'), altgr, Some("/"), mode),
            Some(b"/".to_vec())
        );
        // Ctrl+Alt without printable text still sends ESC + Ctrl byte
        assert_eq!(
            encode_key(&TermKey::Char('a'), altgr, None, mode),
            Some(vec![0x1b, 0x01])
        );
    }

    #[test]
    fn encodes_paste_with_and_without_bracketed_mode() {
        let plain = encode_paste("echo hi\r\nls\n", TermMode::default());
        assert_eq!(plain, b"echo hi\rls\r");

        let bracketed = encode_paste(
            "line1\n\x1b[201~injected",
            TermMode::default() | TermMode::BRACKETED_PASTE,
        );
        assert_eq!(bracketed, b"\x1b[200~line1\rinjected\x1b[201~");
    }

    #[test]
    fn paste_strips_escapes_outside_bracketed_mode() {
        let plain = encode_paste("ls\x1b[2J\x1b]0;x\x07 -la\x03\x7f", TermMode::default());
        assert_eq!(plain, b"ls[2J]0;x -la");
        let bracketed = encode_paste(
            "a\x1b[200~b\x1b[201~c\x1bd",
            TermMode::default() | TermMode::BRACKETED_PASTE,
        );
        assert_eq!(bracketed, b"\x1b[200~abcd\x1b[201~");
    }

    #[test]
    fn sanitize_keeps_text_tabs_and_line_breaks() {
        assert_eq!(sanitize_paste("a\tb\r\nção\n"), "a\tb\r\nção\n");
        assert_eq!(sanitize_paste("x\u{9b}31my"), "x31my");
        assert_eq!(sanitize_paste(""), "");
        assert!(is_unsafe_paste_char('\x1b'));
        assert!(!is_unsafe_paste_char('\t'));
    }

    #[test]
    fn wheel_reports_use_sgr_when_requested() {
        let mode = TermMode::default()
            | TermMode::ALT_SCREEN
            | TermMode::MOUSE_REPORT_CLICK
            | TermMode::SGR_MOUSE;
        assert_eq!(encode_mouse_wheel_report(1, 4, 9, mode), b"\x1b[<64;5;10M");
        assert_eq!(
            encode_mouse_wheel_report(-2, 0, 0, mode),
            b"\x1b[<65;1;1M\x1b[<65;1;1M"
        );
    }

    #[test]
    fn wheel_reports_fall_back_to_x10_and_utf8() {
        let x10 = TermMode::default() | TermMode::MOUSE_DRAG;
        assert_eq!(
            encode_mouse_wheel_report(1, 0, 2, x10),
            vec![0x1b, b'[', b'M', 32 + 64, 32 + 1, 32 + 3]
        );
        let utf8 = TermMode::default() | TermMode::MOUSE_REPORT_CLICK | TermMode::UTF8_MOUSE;
        let seq = encode_mouse_wheel_report(-1, 299, 0, utf8);
        assert_eq!(&seq[..4], &[0x1b, b'[', b'M', 32 + 65]);
        assert_eq!(std::str::from_utf8(&seq[4..]).unwrap(), "\u{14c}!");
    }

    #[test]
    fn wheel_reports_need_mouse_mode() {
        let mode = TermMode::default() | TermMode::ALT_SCREEN | TermMode::SGR_MOUSE;
        assert!(encode_mouse_wheel_report(3, 1, 1, mode).is_empty());
        let on = mode | TermMode::MOUSE_REPORT_CLICK;
        assert!(encode_mouse_wheel_report(0, 1, 1, on).is_empty());
    }

    #[test]
    fn encodes_alt_scroll_wheel_respecting_decckm() {
        let app = TermMode::default() | TermMode::ALT_SCREEN | TermMode::APP_CURSOR;
        assert_eq!(encode_mouse_wheel_alt_scroll(2, app), b"\x1bOA\x1bOA");
        assert_eq!(
            encode_mouse_wheel_alt_scroll(-3, app),
            b"\x1bOB\x1bOB\x1bOB"
        );
    }
}
