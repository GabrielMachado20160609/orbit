//! Teclas por nome (`ctrl+c`, `up`, `f5`) para bytes de terminal.

/// Bytes da tecla `name`, ou `None` se o nome não existe.
pub fn key_bytes(name: &str) -> Option<Vec<u8>> {
    let name = name.trim().to_ascii_lowercase().replace(' ', "");
    if let Some(rest) = name.strip_prefix("ctrl+").or(name.strip_prefix("c-")) {
        let mut chars = rest.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        return match c {
            'a'..='z' => Some(vec![c as u8 - b'a' + 1]),
            '[' => Some(vec![0x1b]),
            '\\' => Some(vec![0x1c]),
            ']' => Some(vec![0x1d]),
            _ => None,
        };
    }
    if let Some(rest) = name.strip_prefix("alt+") {
        let mut bytes = vec![0x1b];
        let mut chars = rest.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_graphic() => bytes.push(c as u8),
            _ => bytes.extend(key_bytes(rest)?),
        }
        return Some(bytes);
    }
    let seq: &[u8] = match name.as_str() {
        "enter" | "return" => b"\r",
        "tab" => b"\t",
        "shift+tab" | "backtab" => b"\x1b[Z",
        "esc" | "escape" => b"\x1b",
        "space" => b" ",
        "backspace" => b"\x7f",
        "delete" | "del" => b"\x1b[3~",
        "insert" => b"\x1b[2~",
        "up" => b"\x1b[A",
        "down" => b"\x1b[B",
        "right" => b"\x1b[C",
        "left" => b"\x1b[D",
        "home" => b"\x1b[H",
        "end" => b"\x1b[F",
        "pageup" => b"\x1b[5~",
        "pagedown" => b"\x1b[6~",
        "f1" => b"\x1bOP",
        "f2" => b"\x1bOQ",
        "f3" => b"\x1bOR",
        "f4" => b"\x1bOS",
        "f5" => b"\x1b[15~",
        "f6" => b"\x1b[17~",
        "f7" => b"\x1b[18~",
        "f8" => b"\x1b[19~",
        "f9" => b"\x1b[20~",
        "f10" => b"\x1b[21~",
        "f11" => b"\x1b[23~",
        "f12" => b"\x1b[24~",
        _ => return None,
    };
    Some(seq.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_map_to_terminal_bytes() {
        assert_eq!(key_bytes("Ctrl+C"), Some(vec![3]));
        assert_eq!(key_bytes("ctrl + d"), Some(vec![4]));
        assert_eq!(key_bytes("Enter"), Some(b"\r".to_vec()));
        assert_eq!(key_bytes("alt+b"), Some(b"\x1bb".to_vec()));
        assert_eq!(key_bytes("alt+enter"), Some(b"\x1b\r".to_vec()));
        assert_eq!(key_bytes("shift+tab"), Some(b"\x1b[Z".to_vec()));
        assert_eq!(key_bytes("ctrl+up"), None);
        assert_eq!(key_bytes("hiper"), None);
    }
}
