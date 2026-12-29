//! Reads a note line by line and says how each one looks: which characters are markup to hide,
//! which are shown and in what style.
//!
//! Every piece knows the bytes of the line it came from, so a click on the formatted text finds
//! its place in the source. Markup is hidden, never removed: the text of the note does not change
//! here. The markup of an element shows while the cursor touches it, as in Obsidian.

use std::ops::Range;

use orbit_core::parse_wikilink_inner;

use super::buffer::list_prefix;
use crate::i18n::tr;
use crate::note_cells::{is_closing_fence, opening_fence};

/// Columns of a tab.
const TAB: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Block {
    Text,
    /// First or last line of a code block, or a line inside it (`index` counts from 0).
    Fence {
        open: bool,
        lang: String,
        block: Range<usize>,
        body: Range<usize>,
    },
    Code {
        block: Range<usize>,
        body: Range<usize>,
        lang: String,
        index: usize,
    },
    /// YAML at the top of the note.
    Properties {
        block: Range<usize>,
        first: bool,
    },
    Table {
        block: Range<usize>,
        /// Characters of the widest cell of each column, as shown.
        widths: Vec<usize>,
        header: bool,
        separator: bool,
    },
}

impl Block {
    /// Lines that show or hide their markup together.
    pub fn range(&self) -> Option<&Range<usize>> {
        match self {
            Self::Text => None,
            Self::Fence { block, .. }
            | Self::Code { block, .. }
            | Self::Properties { block, .. }
            | Self::Table { block, .. } => Some(block),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Bytes in the note, without the line ending.
    pub range: Range<usize>,
    pub block: Block,
}

/// The lines of the note and the block each one is in.
pub fn lines(text: &str) -> Vec<Line> {
    let origin = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut ranges = Vec::new();
    let mut at = origin;
    loop {
        let end = text[at..].find('\n').map(|i| at + i);
        let stop = end.unwrap_or(text.len());
        let line = &text[at..stop];
        ranges.push(at..at + line.strip_suffix('\r').unwrap_or(line).len());
        match end {
            Some(end) => at = end + 1,
            None => break,
        }
    }
    let line = |i: usize| ranges.get(i).map(|r: &Range<usize>| &text[r.clone()]);
    let mut out: Vec<Line> = Vec::with_capacity(ranges.len());
    let mut push = |i: usize, block: Block| {
        out.push(Line {
            range: ranges[i].clone(),
            block,
        });
    };

    let mut i = 0;
    if line(0) == Some("---") {
        let close =
            (1..ranges.len()).find(|i| matches!(line(*i).map(str::trim), Some("---" | "...")));
        if let Some(close) = close {
            let block = ranges[0].start..ranges[close].end;
            for n in 0..=close {
                push(
                    n,
                    Block::Properties {
                        block: block.clone(),
                        first: n == 0,
                    },
                );
            }
            i = close + 1;
        }
    }
    while let Some(source) = line(i) {
        if let Some((fence, info)) = opening_fence(source) {
            let close =
                (i + 1..ranges.len()).find(|n| is_closing_fence(&text[ranges[*n].clone()], &fence));
            let last = close.unwrap_or(ranges.len() - 1);
            let block = ranges[i].start..ranges[last].end;
            let body = match close {
                Some(close) if close > i + 1 => ranges[i + 1].start..ranges[close - 1].end,
                None if last > i => ranges[i + 1].start..ranges[last].end,
                _ => ranges[i].end..ranges[i].end,
            };
            let lang = info.split_whitespace().next().unwrap_or("").to_string();
            for n in i..=last {
                push(
                    n,
                    if n == i || Some(n) == close {
                        Block::Fence {
                            open: n == i,
                            lang: lang.clone(),
                            block: block.clone(),
                            body: body.clone(),
                        }
                    } else {
                        Block::Code {
                            block: block.clone(),
                            body: body.clone(),
                            lang: lang.clone(),
                            index: n - i - 1,
                        }
                    },
                );
            }
            i = last + 1;
        } else if source.contains('|') && line(i + 1).is_some_and(is_table_separator) {
            let end = (i + 2..ranges.len())
                .find(|n| !text[ranges[*n].clone()].contains('|'))
                .unwrap_or(ranges.len());
            let block = ranges[i].start..ranges[end - 1].end;
            let mut widths = Vec::new();
            for n in (i..end).filter(|n| *n != i + 1) {
                let source = &text[ranges[n].clone()];
                for (column, cell) in cells(source).into_iter().enumerate() {
                    let width = Inline::new(source, None).of(cell).text.chars().count();
                    if column == widths.len() {
                        widths.push(0);
                    }
                    widths[column] = widths[column].max(width);
                }
            }
            for n in i..end {
                push(
                    n,
                    Block::Table {
                        block: block.clone(),
                        widths: widths.clone(),
                        header: n == i,
                        separator: n == i + 1,
                    },
                );
            }
            i = end;
        } else {
            push(i, Block::Text);
            i += 1;
        }
    }
    out
}

fn is_table_separator(line: &str) -> bool {
    line.contains('-')
        && line.contains('|')
        && line
            .chars()
            .all(|c| matches!(c, '-' | '|' | ':' | ' ' | '\t'))
}

/// The cells of a table row, without the spaces around them.
fn cells(line: &str) -> Vec<Range<usize>> {
    let mut bars = Vec::new();
    let mut escaped = false;
    for (i, b) in line.bytes().enumerate() {
        if b == b'|' && !escaped {
            bars.push(i);
        }
        escaped = b == b'\\' && !escaped;
    }
    let mut out = Vec::new();
    let mut start = 0;
    for end in bars.into_iter().chain([line.len()]) {
        let cell = &line[start..end];
        let edge = start == 0 || end == line.len();
        if !(edge && cell.trim().is_empty()) {
            let left = start + cell.len() - cell.trim_start().len();
            out.push(left.min(end)..left.min(end) + cell.trim().len());
        }
        start = end + 1;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// `==marked==`
    pub mark: bool,
    /// Markup on show, comments and the like.
    pub faint: bool,
    pub link: bool,
}

/// Where a link goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// `[[note#heading]]`, without the alias.
    Note(String),
    Url(String),
    Tag(String),
}

/// A stretch of one style. The pieces of a line cover its source from end to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// Bytes of the line this stands for.
    pub src: Range<usize>,
    /// Bytes of [`View::text`]. Empty when the source is hidden.
    pub out: Range<usize>,
    pub style: Style,
    pub link: Option<usize>,
}

impl Piece {
    fn verbatim(&self) -> bool {
        self.src.len() == self.out.len()
    }
}

/// What goes at the left of the text, in place of the markup.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Marker {
    #[default]
    None,
    Bullet,
    Number(String),
    Task {
        done: bool,
    },
    Rule,
}

/// How one line looks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct View {
    pub text: String,
    pub pieces: Vec<Piece>,
    pub links: Vec<Target>,
    /// 1 to 6 on a heading.
    pub heading: u8,
    /// Columns of indentation taken out of the text.
    pub indent: usize,
    pub marker: Marker,
    pub quote: usize,
    /// Monospaced, whatever the pieces say.
    pub mono: bool,
    /// Small and faint: the language of a code block, the closed properties.
    pub caption: bool,
    /// Takes no space: a line of the closed properties.
    pub gone: bool,
}

impl View {
    fn push(&mut self, src: Range<usize>, shown: &str, style: Style, link: Option<usize>) {
        let start = self.text.len();
        self.text.push_str(shown);
        let out = start..self.text.len();
        if let Some(last) = self.pieces.last_mut() {
            if last.style == style
                && last.link == link
                && last.src.end == src.start
                && last.verbatim()
                && src.len() == out.len()
                && last.out.is_empty() == out.is_empty()
            {
                last.src.end = src.end;
                last.out.end = out.end;
                return;
            }
        }
        self.pieces.push(Piece {
            src,
            out,
            style,
            link,
        });
    }

    fn hide(&mut self, src: Range<usize>) {
        if !src.is_empty() {
            self.push(src, "", Style::default(), None);
        }
    }

    /// Place in [`View::text`] of a byte of the source line.
    pub fn shown_at(&self, src: usize) -> usize {
        self.pieces
            .iter()
            .find(|p| p.src.start <= src && src < p.src.end)
            .map_or(self.text.len(), |p| {
                if p.verbatim() {
                    p.out.start + src - p.src.start
                } else {
                    p.out.start
                }
            })
    }

    /// Byte of the source line, of `len` bytes, behind a place in [`View::text`].
    pub fn source_at(&self, out: usize, len: usize) -> usize {
        self.pieces
            .iter()
            .find(|p| p.out.start <= out && out < p.out.end)
            .map_or(len, |p| {
                if p.verbatim() {
                    p.src.start + out - p.out.start
                } else {
                    p.src.start
                }
            })
    }

    pub fn link_at(&self, out: usize) -> Option<&Target> {
        let piece = self
            .pieces
            .iter()
            .find(|p| p.out.start <= out && out < p.out.end)?;
        self.links.get(piece.link?)
    }
}

/// What the cursor or the selection touches, which then shows its markup.
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
pub struct Touch {
    /// Part of this line, `None` when the selection is elsewhere.
    pub line: Option<Range<usize>>,
    /// The block the line is in is touched at some line.
    pub block: bool,
}

impl Touch {
    pub fn new(selection: Option<&Range<usize>>, line: &Line) -> Self {
        let Some(selection) = selection else {
            return Self::default();
        };
        let touches = |r: &Range<usize>| selection.start <= r.end && selection.end >= r.start;
        Self {
            line: touches(&line.range).then(|| {
                let place =
                    |at: usize| at.clamp(line.range.start, line.range.end) - line.range.start;
                place(selection.start)..place(selection.end)
            }),
            block: line.block.range().is_some_and(touches),
        }
    }
}

pub fn view(source: &str, block: &Block, touch: &Touch) -> View {
    let raw = |style: Style| {
        let mut view = View {
            mono: true,
            ..View::default()
        };
        verbatim(&mut view, source, 0..source.len(), style, None);
        view
    };
    let code = Style {
        code: true,
        ..Style::default()
    };
    let faint = Style {
        faint: true,
        code: true,
        ..Style::default()
    };
    let caption = |label: &str| {
        let mut view = View {
            caption: true,
            ..View::default()
        };
        view.push(0..source.len(), label, Style::default(), None);
        view
    };
    match block {
        Block::Code { .. } => raw(code),
        Block::Fence { .. } | Block::Properties { .. } if touch.block => raw(faint),
        Block::Fence { open, lang, .. } => caption(if *open { lang } else { "" }),
        Block::Properties { first: true, .. } => caption(tr("Propriedades")),
        Block::Properties { .. } => View {
            gone: true,
            ..caption("")
        },
        Block::Table { separator, .. } if touch.block => raw(if *separator { faint } else { code }),
        Block::Table {
            separator: true, ..
        } => View {
            marker: Marker::Rule,
            ..caption("")
        },
        Block::Table { widths, header, .. } => table_row(source, widths, *header),
        Block::Text => text(source, touch.line.clone()),
    }
}

fn table_row(source: &str, widths: &[usize], header: bool) -> View {
    let mut inline = Inline::new(source, None);
    inline.view.mono = true;
    let mut at = 0;
    let faint = Style {
        faint: true,
        ..Style::default()
    };
    let bold = Style {
        bold: header,
        ..Style::default()
    };
    for (column, cell) in cells(source).into_iter().enumerate() {
        let gap = if column == 0 { "" } else { "  │  " };
        // The source between two cells stands for the gap, whatever its length.
        inline.view.push(at..cell.start, gap, faint, None);
        let before = inline.view.text.chars().count();
        inline.run(cell.clone(), bold, None);
        let width = inline.view.text.chars().count() - before;
        let pad = widths.get(column).map_or(0, |w| w.saturating_sub(width));
        inline
            .view
            .push(cell.end..cell.end, &" ".repeat(pad), Style::default(), None);
        at = cell.end;
    }
    inline.view.hide(at..source.len());
    inline.view
}

fn is_rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else {
        return false;
    };
    line.starts_with(first) && marks.clone().count() >= 2 && marks.all(|c| c == first)
}

fn text(source: &str, touched: Option<Range<usize>>) -> View {
    if is_rule(source) {
        if touched.is_none() {
            let mut view = View {
                marker: Marker::Rule,
                ..View::default()
            };
            view.hide(0..source.len());
            return view;
        }
        let mut view = View::default();
        let faint = Style {
            faint: true,
            ..Style::default()
        };
        view.push(0..source.len(), source, faint, None);
        return view;
    }

    let mut inline = Inline::new(source, touched.clone());
    let hashes = source.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) && matches!(source[hashes..].chars().next(), None | Some(' ')) {
        let title = source.len() - source[hashes..].trim_start().len();
        inline.view.heading = hashes as u8;
        inline.markup(0..title, touched.is_some());
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        inline.run(title..source.len(), bold, None);
        return inline.view;
    }

    let blank = source.len() - source.trim_start_matches([' ', '\t']).len();
    let prefix = list_prefix(source);
    let len = prefix.as_ref().map_or(blank, |p| p.len);
    if len == 0 || (prefix.is_none() && blank == source.len()) {
        inline.run(0..source.len(), Style::default(), None);
        return inline.view;
    }
    // The cursor before the text of the item is on its marker.
    let open = touched.is_some_and(|t| t.start < len);
    let quote = source[blank..].starts_with('>');
    if quote {
        inline.view.quote = source[..len].matches('>').count();
    }
    if open {
        inline.markup(0..len, true);
    } else {
        inline.view.hide(0..len);
        inline.view.indent = source[..blank]
            .chars()
            .map(|c| if c == '\t' { TAB } else { 1 })
            .sum();
        if let Some(prefix) = prefix.filter(|_| !quote) {
            let task = prefix.task.map(|at| Marker::Task {
                done: !source[at..].starts_with(' '),
            });
            let number = prefix.number.map(|n| Marker::Number(source[n].to_string()));
            inline.view.marker = task.or(number).unwrap_or(Marker::Bullet);
        }
    }
    let mut at = len;
    let mut style = Style::default();
    if let Some(end) = source[len..].strip_prefix("[!").and_then(|r| r.find(']')) {
        // Callout: `> [!note] Title`.
        if quote {
            let end = len + 2 + end + 1;
            let gap = source[end..].len() - source[end..].trim_start_matches(['+', '-', ' ']).len();
            if source[end + gap..].is_empty() {
                // Without a title, the kind of callout is the title.
                inline.markup(len..len + 2, inline.touches(&(len..end)));
                let bold = Style {
                    bold: true,
                    ..Style::default()
                };
                inline.run(len + 2..end - 1, bold, None);
                inline.markup(end - 1..source.len(), inline.touches(&(len..end)));
                return inline.view;
            }
            inline.markup(len..end + gap, inline.touches(&(len..end)));
            at = end + gap;
            style.bold = true;
        }
    }
    inline.run(at..source.len(), style, None);
    inline.view
}

/// Source text as it is, with tabs opened into spaces.
fn verbatim(view: &mut View, line: &str, range: Range<usize>, style: Style, link: Option<usize>) {
    let mut at = range.start;
    for piece in line[range].split_inclusive('\t') {
        let text = piece.strip_suffix('\t').unwrap_or(piece);
        if !text.is_empty() {
            view.push(at..at + text.len(), text, style, link);
        }
        if text.len() < piece.len() {
            view.push(at + text.len()..at + piece.len(), "    ", style, link);
        }
        at += piece.len();
    }
}

/// Reader of the markup inside a line.
struct Inline<'a> {
    line: &'a str,
    touched: Option<Range<usize>>,
    view: View,
}

impl<'a> Inline<'a> {
    fn new(line: &'a str, touched: Option<Range<usize>>) -> Self {
        Self {
            line,
            touched,
            view: View::default(),
        }
    }

    fn of(mut self, range: Range<usize>) -> View {
        self.run(range, Style::default(), None);
        self.view
    }

    fn touches(&self, range: &Range<usize>) -> bool {
        self.touched
            .as_ref()
            .is_some_and(|t| t.start <= range.end && t.end >= range.start)
    }

    fn source(&mut self, range: Range<usize>, style: Style, link: Option<usize>) {
        verbatim(&mut self.view, self.line, range, style, link);
    }

    fn markup(&mut self, range: Range<usize>, show: bool) {
        if show {
            let faint = Style {
                faint: true,
                ..Style::default()
            };
            self.source(range, faint, None);
        } else {
            self.view.hide(range);
        }
    }

    fn target(&mut self, target: Target) -> Option<usize> {
        self.view.links.push(target);
        Some(self.view.links.len() - 1)
    }

    fn before(&self, at: usize) -> Option<char> {
        self.line[..at].chars().next_back()
    }

    fn run(&mut self, range: Range<usize>, style: Style, link: Option<usize>) {
        let bytes = self.line.as_bytes();
        let mut plain = range.start;
        let mut at = range.start;
        while at < range.end {
            let rest = &self.line[..range.end];
            let taken = match bytes[at] {
                b'\\' if at + 1 < range.end && bytes[at + 1].is_ascii_punctuation() => {
                    Some(Element::Escape(at..at + 2))
                }
                b'`' => code_span(rest, at),
                b'%' if rest[at..].starts_with("%%") => rest[at + 2..]
                    .find("%%")
                    .map(|n| Element::Comment(at..at + n + 4)),
                b'!' if link.is_none() && rest[at + 1..].starts_with('[') => {
                    link_element(rest, at + 1, at)
                }
                b'[' if link.is_none() => link_element(rest, at, at),
                b'<' if link.is_none() => rest[at + 1..]
                    .find('>')
                    .map(|n| at + 1..at + 1 + n)
                    .filter(|r| is_url(&rest[r.clone()]) && !rest[r.clone()].contains(' '))
                    .map(Element::Bracketed),
                b'h' if link.is_none() && !self.before(at).is_some_and(char::is_alphanumeric) => {
                    bare_url(rest, at)
                }
                b'#' if link.is_none() && self.before(at).is_none_or(char::is_whitespace) => {
                    tag(rest, at)
                }
                b'*' | b'_' | b'~' | b'=' => emphasis(rest, at),
                _ => None,
            };
            let Some(element) = taken else {
                // A run of the same mark that opens nothing is text as a whole.
                let same = bytes[at..range.end]
                    .iter()
                    .take_while(|b| **b == bytes[at])
                    .count();
                at += if matches!(bytes[at], b'*' | b'_' | b'~' | b'=' | b'`' | b'#') {
                    same
                } else {
                    1
                };
                continue;
            };
            self.source(plain..at, style, link);
            at = self.element(element, style, link);
            plain = at;
        }
        self.source(plain..range.end, style, link);
    }

    /// Returns the end of the element.
    fn element(&mut self, element: Element, style: Style, link: Option<usize>) -> usize {
        match element {
            Element::Escape(range) => {
                let show = self.touches(&range);
                self.markup(range.start..range.start + 1, show);
                self.source(range.start + 1..range.end, style, link);
                range.end
            }
            Element::Comment(range) => {
                self.markup(range.clone(), true);
                range.end
            }
            Element::Code { outer, inner } => {
                let show = self.touches(&outer);
                self.markup(outer.start..inner.start, show);
                let code = Style {
                    code: true,
                    ..style
                };
                self.source(inner.clone(), code, link);
                self.markup(inner.end..outer.end, show);
                outer.end
            }
            Element::Emphasis {
                outer,
                inner,
                style: add,
            } => {
                let show = self.touches(&outer);
                self.markup(outer.start..inner.start, show);
                let both = Style {
                    bold: style.bold || add.bold,
                    italic: style.italic || add.italic,
                    strike: style.strike || add.strike,
                    mark: style.mark || add.mark,
                    ..style
                };
                self.run(inner.clone(), both, link);
                self.markup(inner.end..outer.end, show);
                outer.end
            }
            Element::Link {
                outer,
                label,
                target,
            } => {
                let show = self.touches(&outer);
                let link = self.target(target);
                self.markup(outer.start..label.start, show);
                let style = Style {
                    link: true,
                    ..style
                };
                self.run(label.clone(), style, link);
                self.markup(label.end..outer.end, show);
                outer.end
            }
            Element::Bracketed(url) => {
                let outer = url.start - 1..url.end + 1;
                let show = self.touches(&outer);
                let link = self.target(Target::Url(self.line[url.clone()].to_string()));
                self.markup(outer.start..url.start, show);
                let style = Style {
                    link: true,
                    ..style
                };
                self.source(url.clone(), style, link);
                self.markup(url.end..outer.end, show);
                outer.end
            }
            Element::Plain(range, target) => {
                let link = self.target(target);
                let style = Style {
                    link: true,
                    ..style
                };
                self.source(range.clone(), style, link);
                range.end
            }
        }
    }
}

enum Element {
    Escape(Range<usize>),
    Comment(Range<usize>),
    Code {
        outer: Range<usize>,
        inner: Range<usize>,
    },
    Emphasis {
        outer: Range<usize>,
        inner: Range<usize>,
        style: Style,
    },
    Link {
        outer: Range<usize>,
        label: Range<usize>,
        target: Target,
    },
    /// `<https://...>`
    Bracketed(Range<usize>),
    /// A link with no markup: a bare address or a tag.
    Plain(Range<usize>, Target),
}

fn is_url(text: &str) -> bool {
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"));
    rest.is_some_and(|r| r.starts_with(|c: char| c.is_alphanumeric() || c == '['))
}

fn code_span(line: &str, at: usize) -> Option<Element> {
    let ticks = |at: usize| line[at..].bytes().take_while(|b| *b == b'`').count();
    let open = ticks(at);
    let mut close = at + open;
    loop {
        close += line[close..].find('`')?;
        let count = ticks(close);
        if count == open {
            return Some(Element::Code {
                outer: at..close + count,
                inner: at + open..close,
            });
        }
        close += count;
    }
}

/// `[[note]]` or `[text](url)` opening at `at`. `outer` also takes the `!` of an embed.
fn link_element(line: &str, at: usize, outer: usize) -> Option<Element> {
    if line[at..].starts_with("[[") {
        let end = at + 2 + line[at + 2..].find("]]")?;
        let inner = &line[at + 2..end];
        if inner.contains(['[', ']']) {
            return None;
        }
        let link = parse_wikilink_inner(inner)?;
        // In a table, the bar before the alias comes escaped.
        let alias = inner.find('|').filter(|_| link.alias.is_some());
        let label = alias.map_or(at + 2, |i| at + 3 + i)..end;
        let target = inner.split('|').next().unwrap_or(inner);
        return Some(Element::Link {
            outer: outer..end + 2,
            label,
            target: Target::Note(target.trim_end_matches('\\').trim().to_string()),
        });
    }
    let bytes = line.as_bytes();
    let mut depth = 0;
    let mut end = at;
    let close = loop {
        match bytes.get(end)? {
            b'\\' => end += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break end;
                }
            }
            _ => {}
        }
        end += 1;
    };
    if close == at + 1 || bytes.get(close + 1) != Some(&b'(') {
        return None;
    }
    let mut depth = 0;
    let mut end = close + 1;
    let last = loop {
        match bytes.get(end)? {
            b'\\' => end += 1,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break end;
                }
            }
            _ => {}
        }
        end += 1;
    };
    let inside = line[close + 2..last].trim();
    let url = match inside.strip_prefix('<').and_then(|r| r.split_once('>')) {
        Some((url, _)) => url,
        None => inside.split_whitespace().next().unwrap_or(""),
    };
    Some(Element::Link {
        outer: outer..last + 1,
        label: at + 1..close,
        target: Target::Url(url.to_string()),
    })
}

fn bare_url(line: &str, at: usize) -> Option<Element> {
    let rest = &line[at..];
    if !is_url(rest) {
        return None;
    }
    let len = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '|' | '*'))
        .unwrap_or(rest.len());
    let mut url = &rest[..len];
    // Punctuation that ends the sentence is not part of the address.
    loop {
        let open = url.matches('(').count();
        let shorter = match url.chars().next_back() {
            Some('.' | ',' | ';' | ':' | '!' | '?' | '\'' | ']') => &url[..url.len() - 1],
            Some(')') if url.matches(')').count() > open => &url[..url.len() - 1],
            _ => break,
        };
        url = shorter;
    }
    Some(Element::Plain(
        at..at + url.len(),
        Target::Url(url.to_string()),
    ))
}

fn tag(line: &str, at: usize) -> Option<Element> {
    let rest = &line[at + 1..];
    let len = rest
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '/')))
        .unwrap_or(rest.len());
    let name = &rest[..len];
    if name.is_empty() || name.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(Element::Plain(
        at..at + 1 + len,
        Target::Tag(name.to_lowercase()),
    ))
}

fn emphasis(line: &str, at: usize) -> Option<Element> {
    let mark = line.as_bytes()[at];
    let run = |at: usize| line[at..].bytes().take_while(|b| *b == mark).count();
    let open = match (mark, run(at)) {
        (b'~' | b'=', 2) => 2,
        (b'~' | b'=', _) => return None,
        (_, 1) => 1,
        _ => 2,
    };
    let start = at + open;
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let solid = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace());
    if !solid(line[start..].chars().next()) {
        return None;
    }
    if mark == b'_' && word(line[..at].chars().next_back()) {
        return None;
    }
    let bytes = line.as_bytes();
    let mut i = start;
    while i < line.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => {
                i = match code_span(line, i) {
                    Some(Element::Code { outer, .. }) => outer.end,
                    _ => i + 1,
                }
            }
            b if b == mark => {
                let count = run(i);
                // What is over in a longer run closes what was opened inside.
                let close = match (open, count) {
                    (1, 2) => None,
                    (open, count) if count >= open => Some(i + count - open),
                    _ => None,
                };
                let close = close.filter(|c| {
                    *c > start
                        && solid(line[..i].chars().next_back())
                        && !(mark == b'_' && word(line[c + open..].chars().next()))
                });
                if let Some(close) = close {
                    let mut style = Style::default();
                    match (mark, open) {
                        (b'~', _) => style.strike = true,
                        (b'=', _) => style.mark = true,
                        (_, 1) => style.italic = true,
                        _ => style.bold = true,
                    }
                    return Some(Element::Emphasis {
                        outer: at..close + open,
                        inner: start..close,
                        style,
                    });
                }
                i += count;
            }
            _ => i += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(source: &str, touched: Option<Range<usize>>) -> View {
        view(
            source,
            &Block::Text,
            &Touch {
                line: touched,
                block: false,
            },
        )
    }

    /// Text of a line with the cursor elsewhere.
    fn clean(source: &str) -> String {
        shown(source, None).text
    }

    fn styled(source: &str, pick: fn(&Style) -> bool) -> Vec<String> {
        let view = shown(source, None);
        view.pieces
            .iter()
            .filter(|p| pick(&p.style) && !p.out.is_empty())
            .map(|p| view.text[p.out.clone()].to_string())
            .collect()
    }

    #[test]
    fn markup_is_hidden_away_from_the_cursor() {
        for (source, expected) in [
            ("# Título", "Título"),
            ("###### a", "a"),
            ("#tag não é título", "#tag não é título"),
            ("um **dois** três", "um dois três"),
            ("um *dois* _três_", "um dois três"),
            ("***um***", "um"),
            ("**um *dois***", "um dois"),
            ("*um **dois***", "um dois"),
            ("~~um~~ ==dois== `três`", "um dois três"),
            ("``a ` b``", "a ` b"),
            ("[[Plano]] e [[Plano#Meta|a meta]]", "Plano e a meta"),
            ("![[foto.png]]", "foto.png"),
            ("[site](https://a.com/x_(y)) fim", "site fim"),
            ("[**a** b](<u v> \"t\")", "a b"),
            ("<https://a.com>", "https://a.com"),
            ("a \\* b \\*", "a * b *"),
            ("- item", "item"),
            ("\t- [x] feito", "feito"),
            ("12. doze", "doze"),
            ("> citado", "citado"),
            ("> [!note] Atenção", "Atenção"),
            ("> [!warning]", "warning"),
            ("---", ""),
            ("* * *", ""),
        ] {
            assert_eq!(clean(source), expected, "{source}");
        }
    }

    #[test]
    fn what_is_not_markup_stays() {
        for source in [
            "2 * 3 * 4",
            "nome_de_arquivo_longo",
            "a ** b ** c",
            "**aberto",
            "`aberto",
            "[ ] nada",
            "[nota]",
            "[^1] rodapé",
            "== a ==",
            "x = y == z",
            "a~b~~c",
            "[[]] vazio",
            "-sem espaço",
            "preço R$ 10 #1",
            "%% comentário %%",
            "email@exemplo.com",
        ] {
            assert_eq!(clean(source), source);
        }
    }

    #[test]
    fn styles_follow_the_markup() {
        assert_eq!(styled("a **b *c*** d", |s| s.bold), ["b ", "c"]);
        assert_eq!(styled("a **b *c*** d", |s| s.italic), ["c"]);
        assert_eq!(styled("~~a~~ b", |s| s.strike), ["a"]);
        assert_eq!(
            styled("==a== `**b**`", |s| s.mark || s.code),
            ["a", "**b**"]
        );
        assert_eq!(styled("# a *b*", |s| s.bold), ["a ", "b"]);
    }

    #[test]
    fn links_know_where_they_go() {
        let links = |source: &str| shown(source, None).links;
        assert_eq!(
            links("[[Plano#Meta|x]] [a](https://b.c/d) https://e.f/g. #Um/Dois (http://h.i)"),
            [
                Target::Note("Plano#Meta".into()),
                Target::Url("https://b.c/d".into()),
                Target::Url("https://e.f/g".into()),
                Target::Tag("um/dois".into()),
                Target::Url("http://h.i".into()),
            ]
        );
        assert!(links("`[[a]]` https:// \\[[b]]").is_empty());
        let view = shown("veja [[Plano]] já", None);
        assert_eq!(view.link_at(6), Some(&Target::Note("Plano".into())));
        assert_eq!(view.link_at(2), None);
        assert_eq!(view.link_at(10), None);
    }

    #[test]
    fn only_the_element_under_the_cursor_shows_its_markup() {
        let source = "**um** e **dois**";
        assert_eq!(shown(source, Some(3..3)).text, "**um** e dois");
        assert_eq!(shown(source, Some(6..6)).text, "**um** e dois");
        assert_eq!(shown(source, Some(7..7)).text, "um e dois");
        assert_eq!(shown(source, Some(0..17)).text, source);
        assert_eq!(shown("## a", Some(4..4)).text, "## a");
        // In the text of an item, the bullet stays; before it, the marker shows.
        assert_eq!(shown("- a", Some(2..2)).text, "a");
        assert_eq!(shown("- a", Some(1..1)).text, "- a");
        assert_eq!(shown("---", Some(3..3)).text, "---");
    }

    #[test]
    fn items_and_quotes_say_what_goes_at_the_left() {
        assert_eq!(shown("- a", None).marker, Marker::Bullet);
        assert_eq!(shown("3) a", None).marker, Marker::Number("3)".into()));
        assert_eq!(shown("- [ ] a", None).marker, Marker::Task { done: false });
        assert_eq!(shown("- [X] a", None).marker, Marker::Task { done: true });
        assert_eq!(shown("\t  - a", None).indent, 6);
        assert_eq!(shown("> > a", None).quote, 2);
        assert_eq!(shown("> > a", None).marker, Marker::None);
        assert_eq!(shown("__________", None).marker, Marker::Rule);
        assert_eq!(shown("## a", None).heading, 2);
    }

    #[test]
    fn places_map_to_the_source_and_back() {
        let source = "um **dois** [[A|três]]";
        let view = shown(source, None);
        assert_eq!(view.text, "um dois três");
        assert_eq!(view.source_at(3, source.len()), 5);
        assert_eq!(view.source_at(8, source.len()), 16);
        // The end of the line is after the markup that closes it.
        assert_eq!(view.source_at(view.text.len(), source.len()), source.len());
        assert_eq!(view.shown_at(0), 0);
        assert_eq!(view.shown_at(6), 4);
        assert_eq!(view.shown_at(source.len()), view.text.len());
    }

    fn blocks(text: &str) -> Vec<String> {
        lines(text)
            .iter()
            .map(|l| {
                let kind = match &l.block {
                    Block::Text => "text",
                    Block::Fence { open: true, .. } => "open",
                    Block::Fence { .. } => "close",
                    Block::Code { .. } => "code",
                    Block::Properties { .. } => "props",
                    Block::Table { .. } => "table",
                };
                format!("{kind}:{}", &text[l.range.clone()])
            })
            .collect()
    }

    #[test]
    fn lines_know_their_block() {
        assert_eq!(
            blocks("\u{feff}---\r\ntags: [a]\r\n---\r\n# b\n```sh\nls\n\n```\n| a | b |\n|---|---|\n| 1 | 2 |\nfim\n"),
            [
                "props:---", "props:tags: [a]", "props:---", "text:# b", "open:```sh", "code:ls",
                "code:", "close:```", "table:| a | b |", "table:|---|---|", "table:| 1 | 2 |",
                "text:fim", "text:",
            ]
        );
        assert_eq!(blocks(""), ["text:"]);
        assert_eq!(blocks("---\nsem fim"), ["text:---", "text:sem fim"]);
        assert_eq!(blocks("```\na"), ["open:```", "code:a"]);
        assert_eq!(blocks("```"), ["open:```"]);
        assert_eq!(blocks("a | b\ncomum"), ["text:a | b", "text:comum"]);
    }

    #[test]
    fn the_body_of_a_code_block_is_what_is_between_the_fences() {
        let body = |text: &str| match &lines(text)[0].block {
            Block::Fence { body, .. } => text[body.clone()].to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(body("```sh\nls\npwd\n```\nfim"), "ls\npwd");
        assert_eq!(body("```sh\n```"), "");
        assert_eq!(body("```sh\nls"), "ls");
        assert_eq!(body("```sh"), "");
    }

    fn page(text: &str, selection: Option<Range<usize>>) -> Vec<String> {
        lines(text)
            .iter()
            .map(|l| {
                view(
                    &text[l.range.clone()],
                    &l.block,
                    &Touch::new(selection.as_ref(), l),
                )
            })
            .filter(|v| !v.gone)
            .map(|v| v.text)
            .collect()
    }

    #[test]
    fn a_block_opens_as_a_whole_when_the_cursor_enters_it() {
        let text = "---\na: 1\n---\n```rs\nx\n```\n|a|bb|\n|-|-|\n|ccc|**d**|\nfim";
        assert_eq!(
            page(text, None),
            [
                tr("Propriedades"),
                "rs",
                "x",
                "",
                "a    │  bb",
                "",
                "ccc  │  d ",
                "fim"
            ]
        );
        let code = text.find('x').unwrap();
        assert_eq!(page(text, Some(code..code))[1..4], ["```rs", "x", "```"]);
        assert_eq!(page(text, Some(0..0))[..3], ["---", "a: 1", "---"]);
        let cell = text.find("ccc").unwrap();
        assert_eq!(
            page(text, Some(cell..cell))[4..7],
            ["|a|bb|", "|-|-|", "|ccc|**d**|"]
        );
    }

    /// Whatever the text, nothing is lost: the pieces cover the source and point inside it.
    #[test]
    fn pieces_cover_the_source_of_any_line() {
        let bits = [
            "*",
            "**",
            "_",
            "`",
            "``",
            "[",
            "]",
            "[[",
            "]]",
            "(",
            ")",
            "|",
            "\\",
            "#",
            "#a",
            "- ",
            "[ ] ",
            "> ",
            "1. ",
            "\t",
            " ",
            "é",
            "👍",
            "a",
            "~~",
            "==",
            "%%",
            "<",
            ">",
            "!",
            "https://a.b",
            "[!x]",
            "---",
        ];
        let mut seed = 11u64;
        let mut random = move |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for _ in 0..20_000 {
            let source: String = (0..random(12)).map(|_| bits[random(bits.len())]).collect();
            let touched = (random(2) == 0).then(|| {
                let at = random(source.len() + 1);
                at..source.len()
            });
            let blocks = [
                Block::Text,
                Block::Table {
                    block: 0..source.len(),
                    widths: vec![3, 4],
                    header: true,
                    separator: false,
                },
                Block::Code {
                    block: 0..0,
                    body: 0..0,
                    lang: String::new(),
                    index: 0,
                },
            ];
            for block in &blocks {
                let touch = Touch {
                    line: touched.clone(),
                    block: false,
                };
                let view = view(&source, block, &touch);
                let (mut src, mut out) = (0, 0);
                for piece in &view.pieces {
                    assert_eq!((piece.src.start, piece.out.start), (src, out), "{source:?}");
                    (src, out) = (piece.src.end, piece.out.end);
                    assert!(source.is_char_boundary(src), "{source:?}");
                }
                assert_eq!((src, out), (source.len(), view.text.len()), "{source:?}");
                for (at, _) in view.text.char_indices() {
                    assert!(
                        source.is_char_boundary(view.source_at(at, source.len())),
                        "{source:?}"
                    );
                }
                for (at, _) in source.char_indices() {
                    assert!(view.text.is_char_boundary(view.shown_at(at)), "{source:?}");
                }
            }
            lines(&source);
        }
    }
}
