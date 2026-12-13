use vte::{Params, Parser, Perform};

/// Parsed terminal output and OSC 133 / 633 / 7 semantic shell integration markers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Osc133Event {
    /// `OSC 133 ; A` / `OSC 633 ; A` - Start of shell prompt.
    PromptStart,
    /// `OSC 133 ; B` / `OSC 633 ; B` - End of prompt / start of user command input.
    CommandStart,
    /// `OSC 133 ; E ; <cmd>` / `OSC 633 ; E ; <cmd>` - Explicit command line text.
    CommandLine(String),
    /// `OSC 133 ; C [; <cmd>]` / `OSC 633 ; C` - Command submitted / start of command output.
    CommandExecuted { command: Option<String> },
    /// `OSC 133 ; D [; exit_code] [; dur_us=<micros>]` - End of command output.
    CommandFinished {
        exit_code: Option<i32>,
        duration_us: Option<u64>,
    },
    /// `OSC 7 ; file://host/path` or `OSC 633 ; P ; Cwd=<path>` - Current working directory update.
    CwdChanged(String),
    /// `OSC 9 ; 4 ; <state> [; <percent>]` (ConEmu / Windows Terminal / iTerm2) - Command progress.
    Progress {
        state: ProgressState,
        percent: Option<u8>,
    },
    /// `OSC 9 ; <msg>` (iTerm2) or `OSC 777 ; notify ; <title> ; <body>` (urxvt) - Desktop
    /// notification requested by the program. Text is already sanitized and bounded.
    Notify { title: Option<String>, body: String },
    /// Plain text output stripped of ANSI CSI escape codes.
    Text(String),
}

/// Payloads above this size (title + body, in bytes) are ignored instead of truncated.
pub const MAX_NOTIFY_PAYLOAD: usize = 512;

/// Parse `OSC 9 ; <msg>` as a notification. ConEmu sub-commands (`9;1`, `9;4;...`) start with
/// a number and are not notifications.
fn parse_osc9_notification(rest: &[&[u8]]) -> Option<Osc133Event> {
    let first = rest.first()?;
    if !first.is_empty() && first.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let raw = rest.join(&b';');
    notify_event(None, &raw)
}

/// Parse `OSC 777 ; notify ; <title> ; <body>`.
fn parse_osc777_notification(rest: &[&[u8]]) -> Option<Osc133Event> {
    if rest.first().copied()? != b"notify" {
        return None;
    }
    let title = rest.get(1).copied().unwrap_or_default();
    let body = rest.get(2..).map(|r| r.join(&b';')).unwrap_or_default();
    if title.len() + body.len() > MAX_NOTIFY_PAYLOAD {
        return None;
    }
    let title = clean_notify_text(title);
    notify_event((!title.is_empty()).then_some(title), &body)
}

fn notify_event(title: Option<String>, body: &[u8]) -> Option<Osc133Event> {
    let extra = title.as_ref().map_or(0, String::len);
    if body.len() + extra > MAX_NOTIFY_PAYLOAD {
        return None;
    }
    let body = clean_notify_text(body);
    if body.is_empty() && title.is_none() {
        return None;
    }
    Some(Osc133Event::Notify { title, body })
}

/// Lossy UTF-8, control characters dropped, whitespace collapsed.
fn clean_notify_text(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// State of an `OSC 9 ; 4` progress report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressState {
    /// `0` - hide / clear the indicator.
    Hidden,
    /// `1` - normal progress with a percentage.
    Normal,
    /// `2` - error.
    Error,
    /// `3` - indeterminate (no percentage).
    Indeterminate,
    /// `4` - paused / warning.
    Paused,
}

impl ProgressState {
    fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Hidden),
            1 => Some(Self::Normal),
            2 => Some(Self::Error),
            3 => Some(Self::Indeterminate),
            4 => Some(Self::Paused),
            _ => None,
        }
    }
}

/// Parse the params of `OSC 9 ; 4 ; st [; pr]`. `rest` excludes the leading `9`.
/// Returns `None` for plain OSC 9 notifications (no `4` sub-command) or malformed states.
fn parse_osc9_progress(rest: &[&[u8]]) -> Option<Osc133Event> {
    if rest.first().copied()? != b"4" {
        return None;
    }
    let num = |raw: &[u8]| -> Option<u32> {
        let s = std::str::from_utf8(raw).ok()?.trim();
        // Saturate absurdly long digit runs instead of failing, so they clamp to 100.
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(s.parse::<u32>().unwrap_or(u32::MAX))
    };
    let state = ProgressState::from_code(u8::try_from(num(rest.get(1)?)?).ok()?)?;
    let percent = rest.get(2).and_then(|r| num(r)).map(|p| p.min(100) as u8);
    let percent = match state {
        ProgressState::Hidden => None,
        ProgressState::Indeterminate => None,
        _ => percent,
    };
    Some(Osc133Event::Progress { state, percent })
}

/// An [`Osc133Event`] paired with the inclusive byte index in the fed slice where the
/// marker terminated (used to sample terminal cursor coordinates with exact byte alignment).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Osc133LocatedEvent {
    pub byte_offset: usize,
    pub event: Osc133Event,
}

/// Stateful stream parser that extracts OSC 133 / 633 / 7 markers and clean text from raw PTY bytes.
pub struct Osc133Parser {
    parser: Parser,
}

impl Default for Osc133Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Osc133Parser {
    pub fn new() -> Self {
        Self {
            parser: Parser::new(),
        }
    }

    /// Feed a chunk of raw bytes from the PTY and collect parsed events in order.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Osc133Event> {
        let mut collector = EventCollector::new(true);
        for (idx, &byte) in bytes.iter().enumerate() {
            collector.current_offset = idx;
            self.parser.advance(&mut collector, byte);
        }
        collector
            .finish()
            .into_iter()
            .map(|loc| loc.event)
            .collect()
    }

    /// Feed raw bytes and return only semantic OSC markers (no plain text) with exact
    /// terminating byte offsets within `bytes`.
    pub fn feed_markers_with_offsets(&mut self, bytes: &[u8]) -> Vec<Osc133LocatedEvent> {
        let mut collector = EventCollector::new(false);
        for (idx, &byte) in bytes.iter().enumerate() {
            collector.current_offset = idx;
            self.parser.advance(&mut collector, byte);
        }
        collector.finish()
    }
}

struct EventCollector {
    collect_text: bool,
    current_offset: usize,
    events: Vec<Osc133LocatedEvent>,
    text_buf: String,
}

impl EventCollector {
    fn new(collect_text: bool) -> Self {
        Self {
            collect_text,
            current_offset: 0,
            events: Vec::new(),
            text_buf: String::new(),
        }
    }

    fn flush_text(&mut self) {
        if self.collect_text && !self.text_buf.is_empty() {
            let chunk = std::mem::take(&mut self.text_buf);
            self.events.push(Osc133LocatedEvent {
                byte_offset: self.current_offset,
                event: Osc133Event::Text(chunk),
            });
        }
    }

    fn finish(mut self) -> Vec<Osc133LocatedEvent> {
        self.flush_text();
        self.events
    }
}

impl Perform for EventCollector {
    fn print(&mut self, c: char) {
        if self.collect_text {
            self.text_buf.push(c);
        }
    }

    fn execute(&mut self, byte: u8) {
        if !self.collect_text {
            return;
        }
        match byte {
            b'\n' => self.text_buf.push('\n'),
            b'\t' => self.text_buf.push('\t'),
            0x08 => {
                self.text_buf.pop();
            }
            _ => {}
        }
    }

    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn put(&mut self, _byte: u8) {}
    fn unhook(&mut self) {}

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if params.len() < 2 {
            return;
        }

        let event = match params[0] {
            b"133" | b"633" => parse_semantic_osc(params[0], &params[1..]),
            b"7" => parse_osc7_cwd(params[1]).map(Osc133Event::CwdChanged),
            b"9" => {
                parse_osc9_progress(&params[1..]).or_else(|| parse_osc9_notification(&params[1..]))
            }
            b"777" => parse_osc777_notification(&params[1..]),
            _ => None,
        };

        if let Some(ev) = event {
            self.flush_text();
            self.events.push(Osc133LocatedEvent {
                byte_offset: self.current_offset,
                event: ev,
            });
        }
    }

    fn csi_dispatch(
        &mut self,
        _params: &Params,
        _intermediates: &[u8],
        _ignore: bool,
        _action: char,
    ) {
        // ANSI SGR / cursor CSI sequences are intentionally stripped for clean block output.
    }

    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, _byte: u8) {}
}

fn parse_semantic_osc(code: &[u8], rest: &[&[u8]]) -> Option<Osc133Event> {
    let marker = *rest.first()?;
    match marker {
        b"A" => Some(Osc133Event::PromptStart),
        b"B" => Some(Osc133Event::CommandStart),
        b"C" => {
            let cmd = if rest.len() >= 2 {
                let raw = join_params(&rest[1..]);
                let decoded = unescape_osc_value(&raw);
                (!decoded.is_empty()).then_some(decoded)
            } else {
                None
            };
            Some(Osc133Event::CommandExecuted { command: cmd })
        }
        b"E" => {
            let raw = if code == b"633" {
                // VS Code 633;E;<cmd>[;<nonce>] places an optional nonce in rest[2]
                rest.get(1)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or_default()
                    .to_string()
            } else if rest.len() >= 2 {
                join_params(&rest[1..])
            } else {
                String::new()
            };
            let decoded = unescape_osc_value(&raw);
            Some(Osc133Event::CommandLine(decoded))
        }
        b"D" => {
            let exit_code = rest
                .get(1)
                .and_then(|raw| std::str::from_utf8(raw).ok())
                .and_then(|s| s.trim().parse::<i32>().ok());
            let duration_us = rest.iter().find_map(|raw| {
                std::str::from_utf8(raw)
                    .ok()?
                    .strip_prefix("dur_us=")?
                    .parse::<u64>()
                    .ok()
            });
            Some(Osc133Event::CommandFinished {
                exit_code,
                duration_us,
            })
        }
        b"P" => {
            for prop in &rest[1..] {
                if let Ok(s) = std::str::from_utf8(prop) {
                    if let Some(raw_cwd) = s.strip_prefix("Cwd=") {
                        let cwd = unescape_osc_value(raw_cwd);
                        if !cwd.is_empty() {
                            return Some(Osc133Event::CwdChanged(cwd));
                        }
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn join_params(slice: &[&[u8]]) -> String {
    let mut out = String::new();
    for (idx, part) in slice.iter().enumerate() {
        if idx > 0 {
            out.push(';');
        }
        if let Ok(s) = std::str::from_utf8(part) {
            out.push_str(s);
        }
    }
    out
}

/// Decode `\xHH` and `\\` escapes emitted by Orbit / VS Code shell integration scripts.
pub fn unescape_osc_value(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'x' if i + 3 < bytes.len() => {
                    if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 2]), hex_val(bytes[i + 3])) {
                        out.push((hi << 4) | lo);
                        i += 4;
                        continue;
                    }
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(bytes[i]);
        i += 1;
    }

    String::from_utf8_lossy(&out).into_owned()
}

/// Parse an `OSC 7` `file://[host]/path` URI into a filesystem path string.
pub fn parse_osc7_cwd(raw: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(raw).ok()?.trim();
    let without_scheme = text
        .strip_prefix("file://")
        .or_else(|| text.strip_prefix("FILE://"))?;

    // Strip optional hostname before the first `/`
    let slash_idx = without_scheme.find('/')?;
    let encoded_path = &without_scheme[slash_idx..];
    let decoded = percent_decode(encoded_path);

    if decoded.is_empty() {
        return None;
    }

    // Normalize Windows drive URIs like `/C:/Users/foo` -> `C:/Users/foo`
    let b = decoded.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        return Some(decoded[1..].to_string());
    }

    Some(decoded)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_osc133_lifecycle_with_bel() {
        let mut parser = Osc133Parser::new();
        let stream = concat!(
            "\x1b]133;A\x07",
            "user@host:~$ ",
            "\x1b]133;B\x07",
            "echo orbit\r\n",
            "\x1b]133;E;echo orbit\x07",
            "\x1b]133;C\x07",
            "orbit\r\n",
            "\x1b]133;D;0\x07",
        );

        let events = parser.feed(stream.as_bytes());
        assert_eq!(
            events,
            vec![
                Osc133Event::PromptStart,
                Osc133Event::Text("user@host:~$ ".to_string()),
                Osc133Event::CommandStart,
                Osc133Event::Text("echo orbit\n".to_string()),
                Osc133Event::CommandLine("echo orbit".to_string()),
                Osc133Event::CommandExecuted { command: None },
                Osc133Event::Text("orbit\n".to_string()),
                Osc133Event::CommandFinished {
                    exit_code: Some(0),
                    duration_us: None,
                },
            ]
        );
    }

    #[test]
    fn parses_osc133_with_st_terminator_inline_command_and_nonzero_exit() {
        let mut parser = Osc133Parser::new();
        let stream = "\x1b]133;C;cat missing.txt\x1b\\error: missing file\n\x1b]133;D;127\x1b\\";

        let events = parser.feed(stream.as_bytes());
        assert_eq!(
            events,
            vec![
                Osc133Event::CommandExecuted {
                    command: Some("cat missing.txt".to_string())
                },
                Osc133Event::Text("error: missing file\n".to_string()),
                Osc133Event::CommandFinished {
                    exit_code: Some(127),
                    duration_us: None,
                },
            ]
        );
    }

    #[test]
    fn unescapes_semicolons_backslashes_and_newlines_in_osc133_and_633() {
        let mut parser = Osc133Parser::new();
        let stream = concat!(
            "\x1b]133;E;echo a\\x3b echo b\\x0aC:\\x5ctmp\x07",
            "\x1b]633;E;ls -la\\x3b pwd;nonce123\x07",
        );

        let events = parser.feed(stream.as_bytes());
        assert_eq!(
            events,
            vec![
                Osc133Event::CommandLine("echo a; echo b\nC:\\tmp".to_string()),
                Osc133Event::CommandLine("ls -la; pwd".to_string()),
            ]
        );
    }

    #[test]
    fn parses_cwd_from_osc7_and_osc633_p() {
        let mut parser = Osc133Parser::new();
        let stream = concat!(
            "\x1b]7;file://myhost/home/caio/my%20repo\x07",
            "\x1b]7;file:///C:/Users/Caio/Projects\x07",
            "\x1b]633;P;Cwd=C:\\x5cUsers\\x5cCaio\\x5corbit\x07",
        );

        let events = parser.feed(stream.as_bytes());
        assert_eq!(
            events,
            vec![
                Osc133Event::CwdChanged("/home/caio/my repo".to_string()),
                Osc133Event::CwdChanged("C:/Users/Caio/Projects".to_string()),
                Osc133Event::CwdChanged(r"C:\Users\Caio\orbit".to_string()),
            ]
        );
    }

    #[test]
    fn parses_command_finished_without_exit_code() {
        let mut parser = Osc133Parser::new();
        let events = parser.feed(b"\x1b]133;D\x07");

        assert_eq!(
            events,
            vec![Osc133Event::CommandFinished {
                exit_code: None,
                duration_us: None,
            }]
        );
    }

    #[test]
    fn strips_ansi_color_codes_and_preserves_text() {
        let mut parser = Osc133Parser::new();
        let events = parser.feed(b"\x1b[32mok\x1b[0m: \x1b[1;34mready\x1b[0m\n");

        assert_eq!(events, vec![Osc133Event::Text("ok: ready\n".to_string())]);
    }

    #[test]
    fn handles_chunked_osc133_bytes_and_reports_exact_offsets() {
        let mut parser = Osc133Parser::new();
        let raw = b"pre\x1b]133;C\x07out\r\n\x1b]133;D;2\x07post";
        let located = parser.feed_markers_with_offsets(raw);

        assert_eq!(located.len(), 2);
        assert_eq!(
            located[0].event,
            Osc133Event::CommandExecuted { command: None }
        );
        assert_eq!(raw[located[0].byte_offset], 0x07);
        assert_eq!(
            located[1].event,
            Osc133Event::CommandFinished {
                exit_code: Some(2),
                duration_us: None,
            }
        );
        assert_eq!(raw[located[1].byte_offset], 0x07);
        assert!(located[0].byte_offset < located[1].byte_offset);
    }

    #[test]
    fn parses_shell_measured_duration_and_preserves_legacy_markers() {
        let mut parser = Osc133Parser::new();
        let events = parser
            .feed(b"\x1b]133;D;0;dur_us=845\x07\x1b]133;D;7\x07\x1b]133;D;0;dur_us=invalid\x07");

        assert_eq!(
            events,
            vec![
                Osc133Event::CommandFinished {
                    exit_code: Some(0),
                    duration_us: Some(845),
                },
                Osc133Event::CommandFinished {
                    exit_code: Some(7),
                    duration_us: None,
                },
                Osc133Event::CommandFinished {
                    exit_code: Some(0),
                    duration_us: None,
                },
            ]
        );
    }

    #[test]
    fn parses_high_resolution_duration_when_start_and_finish_markers_share_one_chunk() {
        let mut parser = Osc133Parser::new();
        let events = parser.feed_markers_with_offsets(b"\x1b]133;C\x07\x1b]133;D;0;dur_us=73\x07");

        assert_eq!(events.len(), 2);
        assert_eq!(
            events[1].event,
            Osc133Event::CommandFinished {
                exit_code: Some(0),
                duration_us: Some(73),
            }
        );
        assert!(events[0].byte_offset < events[1].byte_offset);
    }

    fn progress(bytes: &[u8]) -> Vec<Osc133Event> {
        Osc133Parser::new()
            .feed_markers_with_offsets(bytes)
            .into_iter()
            .map(|l| l.event)
            .filter(|e| matches!(e, Osc133Event::Progress { .. }))
            .collect()
    }

    #[test]
    fn osc94_all_states() {
        use ProgressState::*;
        let cases: [(&[u8], ProgressState, Option<u8>); 5] = [
            (b"\x1b]9;4;0\x07", Hidden, None),
            (b"\x1b]9;4;1;40\x07", Normal, Some(40)),
            (b"\x1b]9;4;2;75\x1b\\", Error, Some(75)),
            (b"\x1b]9;4;3\x07", Indeterminate, None),
            (b"\x1b]9;4;4;10\x07", Paused, Some(10)),
        ];
        for (bytes, state, percent) in cases {
            assert_eq!(
                progress(bytes),
                vec![Osc133Event::Progress { state, percent }]
            );
        }
    }

    #[test]
    fn osc94_clamps_and_tolerates_missing_percent() {
        let n = ProgressState::Normal;
        assert_eq!(
            progress(b"\x1b]9;4;1;250\x07"),
            vec![Osc133Event::Progress {
                state: n,
                percent: Some(100)
            }]
        );
        assert_eq!(
            progress(b"\x1b]9;4;1;99999999999999999999\x07"),
            vec![Osc133Event::Progress {
                state: n,
                percent: Some(100)
            }]
        );
        assert_eq!(
            progress(b"\x1b]9;4;1\x07"),
            vec![Osc133Event::Progress {
                state: n,
                percent: None
            }]
        );
        assert_eq!(
            progress(b"\x1b]9;4;1;\x07"),
            vec![Osc133Event::Progress {
                state: n,
                percent: None
            }]
        );
    }

    #[test]
    fn osc94_split_across_feeds() {
        let mut parser = Osc133Parser::new();
        assert!(parser.feed_markers_with_offsets(b"\x1b]9;4;1;").is_empty());
        let out = parser.feed_markers_with_offsets(b"5");
        assert!(out.is_empty());
        let out = parser.feed_markers_with_offsets(b"5\x07");
        assert_eq!(
            out.into_iter().map(|l| l.event).collect::<Vec<_>>(),
            vec![Osc133Event::Progress {
                state: ProgressState::Normal,
                percent: Some(55)
            }]
        );
    }

    fn notifications(bytes: &[u8]) -> Vec<(Option<String>, String)> {
        Osc133Parser::new()
            .feed_markers_with_offsets(bytes)
            .into_iter()
            .filter_map(|e| match e.event {
                Osc133Event::Notify { title, body } => Some((title, body)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn osc9_and_osc777_become_notifications() {
        assert_eq!(
            notifications(b"\x1b]9;build finished\x07"),
            vec![(None, "build finished".to_string())]
        );
        // Semicolons inside an OSC 9 message are part of the text.
        assert_eq!(
            notifications(b"\x1b]9;a;b c\x1b\\"),
            vec![(None, "a;b c".to_string())]
        );
        assert_eq!(
            notifications(b"\x1b]777;notify;Teste;ok\x07"),
            vec![(Some("Teste".to_string()), "ok".to_string())]
        );
        assert_eq!(
            notifications(b"\x1b]777;notify;Deploy;fase 1; fase 2\x07"),
            vec![(Some("Deploy".to_string()), "fase 1; fase 2".to_string())]
        );
        assert_eq!(
            notifications(b"\x1b]777;notify;So titulo\x07"),
            vec![(Some("So titulo".to_string()), String::new())]
        );
    }

    #[test]
    fn notification_edge_cases_are_ignored_or_cleaned() {
        // ConEmu sub-commands and progress are not notifications.
        assert!(notifications(b"\x1b]9;4;1;50\x07").is_empty());
        assert!(notifications(b"\x1b]9;1;500\x07").is_empty());
        // Other OSC 777 verbs, empty payloads.
        assert!(notifications(b"\x1b]777;precmd\x07").is_empty());
        assert!(notifications(b"\x1b]777;notify;;\x07").is_empty());
        assert!(notifications(b"\x1b]9;   \x07").is_empty());
        // Runs of whitespace collapse, invalid UTF-8 is replaced.
        assert_eq!(
            notifications(b"\x1b]9;  linha    um \x07"),
            vec![(None, "linha um".to_string())]
        );
        assert_eq!(clean_notify_text(b"a\tb\nc\x1bd"), "a b c d");
        assert_eq!(
            notifications(b"\x1b]9;ok\xff\x07"),
            vec![(None, "ok\u{fffd}".to_string())]
        );
    }

    #[test]
    fn notification_payload_over_limit_is_dropped() {
        let at_limit = format!("\x1b]9;{}\x07", "a".repeat(MAX_NOTIFY_PAYLOAD));
        assert_eq!(notifications(at_limit.as_bytes()).len(), 1);
        let over = format!("\x1b]9;{}\x07", "a".repeat(MAX_NOTIFY_PAYLOAD + 1));
        assert!(notifications(over.as_bytes()).is_empty());
        let title = "t".repeat(300);
        let body = "b".repeat(250);
        let over777 = format!("\x1b]777;notify;{title};{body}\x07");
        assert!(notifications(over777.as_bytes()).is_empty());
    }

    #[test]
    fn osc9_notification_and_invalid_are_not_progress() {
        assert!(progress(b"\x1b]9;build finished\x07").is_empty());
        assert!(progress(b"\x1b]9;4\x07").is_empty());
        assert!(progress(b"\x1b]9;4;9;10\x07").is_empty());
        assert!(progress(b"\x1b]9;4;x;10\x07").is_empty());
        assert!(progress(b"\x1b]9;40;1;10\x07").is_empty());
    }
}
