//! Note editor that shows the text already formatted, as Obsidian's live preview does.
//!
//! [`buffer::Buffer`] holds the text exactly as it is in the file; [`markdown`] says how each
//! line looks; this widget lays the lines out, draws them and turns keys and clicks into
//! [`Action`]s. The markup of what the cursor touches shows, so it can be edited.

pub mod buffer;
pub mod file;
pub mod markdown;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::text::highlighter::Highlighter as _;
use iced::advanced::text::{
    self, Difference, LineHeight, Paragraph as _, Renderer as _, Shaping, Span, Text, Wrapping,
};
pub use iced::advanced::widget::Id;
use iced::advanced::widget::{operation, tree, Operation, Tree, Widget};
use iced::advanced::{clipboard, mouse, renderer, Clipboard, Renderer as _, Shell};
use iced::event::{self, Event};
use iced::keyboard::{self, key::Named, Key};
use iced::{
    alignment, font, window, Background, Border, Color, Element, Font, Length, Pixels, Point,
    Rectangle, Renderer, Size, Theme, Vector,
};

use self::buffer::{Buffer, Motion};
use self::markdown::{Block, Line, Marker, Style, Target, Touch, View};
use crate::code_highlight::{self, Highlighter, Settings};
use crate::i18n::tr;
use crate::terminal::FONT_REGULAR;
use crate::theme::{with_alpha, ThemeTokens};

type Paragraph = <Renderer as text::Renderer>::Paragraph;

const BODY: f32 = 14.0;
const MONO: f32 = 13.0;
const CAPTION: f32 = 11.0;
const HEADINGS: [f32; 6] = [24.0, 20.0, 17.0, 15.0, 14.0, 14.0];
/// Space at the left of the text, and at the right.
const SIDE: f32 = 6.0;
/// Space around the text of a code block.
const CODE_PAD: f32 = 12.0;
/// Pixels of a column of indentation.
const COLUMN: f32 = 7.0;
const QUOTE: f32 = 16.0;
const MARKER: f32 = 24.0;
const CHECKBOX: f32 = 15.0;
const BUTTON_HEIGHT: f32 = 20.0;
const RUN_WIDTH: f32 = 56.0;
const INSERT_WIDTH: f32 = 116.0;
const BUTTON_GAP: f32 = 6.0;
const BLINK: Duration = Duration::from_millis(500);
/// Step of the scroll while a selection is dragged past the edge.
const DRAG_TICK: Duration = Duration::from_millis(30);

/// What the person did. The app applies it to the buffer.
#[derive(Debug, Clone)]
pub enum Action {
    Focus(bool),
    MoveTo {
        at: usize,
        select: bool,
    },
    SelectWord(usize),
    SelectLine(usize),
    SelectAll,
    Step(Motion, bool),
    Insert(String),
    Paste(String),
    Backspace {
        word: bool,
    },
    Delete {
        word: bool,
    },
    Enter,
    Indent,
    Outdent,
    Undo,
    Redo,
    /// Check or uncheck the task on the line at this byte.
    ToggleTask(usize),
    Open(Target),
    /// Text of a shell block, to run or only to put at the prompt.
    Command {
        code: String,
        lang: String,
        run: bool,
    },
    /// Bring the cursor into view.
    ScrollBy(f32),
}

impl Action {
    /// Apply what changes the text or the selection. `false` when it is up to the app.
    pub fn apply(&self, buffer: &mut Buffer) -> bool {
        match self {
            Self::MoveTo { at, select } => buffer.move_to(*at, *select),
            Self::SelectWord(at) => buffer.select_word(*at),
            Self::SelectLine(at) => buffer.select_line(*at),
            Self::SelectAll => buffer.select_all(),
            Self::Step(motion, select) => buffer.step(*motion, *select),
            Self::Insert(text) => buffer.insert(text),
            Self::Paste(text) => buffer.paste(text),
            Self::Backspace { word } => buffer.backspace(*word),
            Self::Delete { word } => buffer.delete(*word),
            Self::Enter => buffer.enter(),
            Self::Indent => buffer.indent(),
            Self::Outdent => buffer.outdent(),
            Self::Undo => {
                buffer.undo();
            }
            Self::Redo => {
                buffer.redo();
            }
            Self::ToggleTask(at) => buffer.toggle_task(*at),
            Self::Focus(_) | Self::Open(_) | Self::Command { .. } | Self::ScrollBy(_) => {
                return false
            }
        }
        true
    }
}

pub struct LiveNote<'a, Message> {
    buffer: &'a Buffer,
    id: Id,
    tokens: ThemeTokens,
    mono: Font,
    blink: bool,
    /// Goes up each time a note opens: the view then starts at the cursor.
    opened: u64,
    /// Goes up with each action of the person: the cursor then has to be in view. A change
    /// that came from the file moves nothing.
    moves: u64,
    /// Something over the note has the keyboard.
    covered: bool,
    on_action: Box<dyn Fn(Action) -> Message + 'a>,
}

pub fn live_note<'a, Message>(
    buffer: &'a Buffer,
    id: Id,
    tokens: ThemeTokens,
    mono: Font,
    on_action: impl Fn(Action) -> Message + 'a,
) -> LiveNote<'a, Message> {
    LiveNote {
        buffer,
        id,
        tokens,
        mono,
        blink: true,
        opened: 0,
        moves: 0,
        covered: false,
        on_action: Box::new(on_action),
    }
}

/// Give the keyboard to the editor with this id.
pub fn focus<T: Send + 'static>(id: Id) -> iced::Task<T> {
    iced::advanced::widget::operate(operation::focusable::focus(id))
}

/// One line laid out. Reused while the line, its colors and the width stay the same.
struct Shape {
    view: View,
    paragraph: Paragraph,
    /// Where the text starts, from the corner of the row.
    text: Point,
    height: f32,
}

struct Row {
    key: u64,
    /// Bytes in the note, without the line ending.
    src: Range<usize>,
    y: f32,
    shape: Rc<Shape>,
    /// Background of a code block, and whether it starts or ends here.
    code: Option<(bool, bool)>,
    /// Shell code this line can run.
    command: Option<(Range<usize>, String)>,
}

impl Row {
    fn bottom(&self) -> f32 {
        self.y + self.shape.height
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    Select,
    /// On a link: opens on release, or becomes a selection if the pointer moves.
    Link {
        row: usize,
        out: usize,
        at: usize,
    },
}

struct State {
    focused: bool,
    /// What the app knows of `focused`.
    reported: Option<bool>,
    covered: bool,
    blink_from: Instant,
    now: Instant,
    rows: Vec<Row>,
    key: Option<u64>,
    /// Colors of each code block by line, by the hash of its text.
    code: HashMap<u64, CodeColors>,
    /// Only tells when the fonts changed.
    probe: Paragraph,
    press: Option<Press>,
    pressed_at: Point,
    last_click: Option<mouse::Click>,
    goal_x: Option<f32>,
    modifiers: keyboard::Modifiers,
    /// From window coordinates to the ones inside the scrolled content.
    offset: Vector,
    /// Top of the view in the window, which tells the offset after a scroll.
    top: f32,
    pointer: Point,
    /// `moves` when the cursor was last brought into view.
    seen: Option<u64>,
    /// The last move came from the pointer, so it is already in view.
    by_pointer: bool,
    opened: u64,
    /// The note this layout is of. Another one opens to be read, with no cursor in it.
    laid_out: u64,
}

type CodeColors = Rc<Vec<Vec<(Range<usize>, Option<Color>)>>>;

impl State {
    fn new() -> Self {
        Self {
            focused: false,
            reported: None,
            covered: false,
            blink_from: Instant::now(),
            now: Instant::now(),
            rows: Vec::new(),
            key: None,
            code: HashMap::new(),
            probe: Paragraph::with_text(probe()),
            press: None,
            pressed_at: Point::ORIGIN,
            last_click: None,
            goal_x: None,
            modifiers: keyboard::Modifiers::empty(),
            offset: Vector::ZERO,
            top: 0.0,
            pointer: Point::ORIGIN,
            seen: None,
            by_pointer: false,
            opened: 0,
            laid_out: 0,
        }
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        let after = self.rows.partition_point(|row| row.bottom() <= y);
        // Rows of no height share the y of the next one.
        let index = after.min(self.rows.len().checked_sub(1)?);
        Some(index)
    }

    /// Row and place in its text of the cursor at `at`.
    fn row_of(&self, at: usize) -> Option<(usize, usize)> {
        let index = self
            .rows
            .partition_point(|row| row.src.start <= at)
            .checked_sub(1)?;
        let row = &self.rows[index];
        let inside = at.min(row.src.end) - row.src.start;
        Some((index, row.shape.view.shown_at(inside)))
    }

    /// Cursor of the row, in widget coordinates.
    fn caret(&self, at: usize) -> Option<Rectangle> {
        let (index, out) = self.row_of(at)?;
        let row = &self.rows[index];
        let caret = caret(&row.shape.paragraph, out);
        Some(Rectangle {
            x: row.shape.text.x + caret.x,
            y: row.y + row.shape.text.y + caret.y,
            ..caret
        })
    }

    /// Byte of the note nearest to a point.
    fn hit(&self, point: Point) -> Option<usize> {
        let index = self.row_at(point.y)?;
        let row = &self.rows[index];
        let shape = &row.shape;
        let inside = Point::new(
            (point.x - shape.text.x).max(0.0),
            (point.y - row.y - shape.text.y)
                .clamp(0.0, (shape.paragraph.min_bounds().height - 1.0).max(0.0)),
        );
        let out = match shape.paragraph.hit_test(inside) {
            Some(text::Hit::CharOffset(out)) => out,
            None => 0,
        };
        Some(row.src.start + shape.view.source_at(out, row.src.len()))
    }

    fn link_under(&self, point: Point) -> Option<(usize, usize)> {
        let index = self.row_at(point.y)?;
        let row = &self.rows[index];
        let at = point - Vector::new(row.shape.text.x, row.y + row.shape.text.y);
        let out = glyph_under(&row.shape.paragraph, at)?;
        row.shape.view.link_at(out).map(|_| (index, out))
    }

    fn task_under(&self, point: Point) -> Option<usize> {
        let row = &self.rows[self.row_at(point.y)?];
        let is_task = matches!(row.shape.view.marker, Marker::Task { .. });
        (is_task && checkbox(row).expand(3.0).contains(point)).then_some(row.src.start)
    }

    fn command_under(&self, point: Point, width: f32) -> Option<(&Range<usize>, &str, bool)> {
        let row = &self.rows[self.row_at(point.y)?];
        let (body, lang) = row.command.as_ref()?;
        let [insert, run] = buttons(row, width);
        if run.contains(point) {
            Some((body, lang, true))
        } else {
            insert.contains(point).then_some((body, lang, false))
        }
    }

    fn clickable(&self, point: Point, width: f32) -> bool {
        self.link_under(point).is_some()
            || self.task_under(point).is_some()
            || self.command_under(point, width).is_some()
    }
}

impl operation::Focusable for State {
    fn is_focused(&self) -> bool {
        self.focused
    }

    fn focus(&mut self) {
        self.focused = true;
        self.blink_from = Instant::now();
        // Whoever gives the focus wants to write here: show the cursor.
        self.seen = None;
    }

    fn unfocus(&mut self) {
        self.focused = false;
        self.press = None;
    }
}

fn probe<T: Default>() -> Text<T, Font> {
    label(T::default(), 10.0, Font::DEFAULT)
}

fn label<T>(content: T, size: f32, font: Font) -> Text<T, Font> {
    Text {
        content,
        bounds: Size::INFINITY,
        size: Pixels(size),
        line_height: LineHeight::Relative(1.5),
        font,
        horizontal_alignment: alignment::Horizontal::Left,
        vertical_alignment: alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::Word,
    }
}

/// Where the cursor goes for a place in the text of a paragraph.
fn caret(paragraph: &Paragraph, out: usize) -> Rectangle {
    let mut found = Rectangle {
        x: 0.0,
        y: 0.0,
        width: 1.5,
        height: paragraph.min_bounds().height,
    };
    for run in paragraph.buffer().layout_runs() {
        let (Some(first), Some(last)) = (run.glyphs.first(), run.glyphs.last()) else {
            found.y = run.line_top;
            found.height = run.line_height;
            continue;
        };
        let start = first.start.min(last.start);
        if out < start {
            break;
        }
        found.y = run.line_top;
        found.height = run.line_height;
        found.x = last.x + last.w;
        if let Some(glyph) = run.glyphs.iter().find(|g| g.start <= out && out < g.end) {
            // Inside a cluster drawn as one glyph, share its width.
            let part = (out - glyph.start) as f32 / (glyph.end - glyph.start).max(1) as f32;
            found.x = glyph.x + glyph.w * part;
            break;
        }
    }
    found
}

/// Start of the character drawn at a point, if there is one there.
fn glyph_under(paragraph: &Paragraph, at: Point) -> Option<usize> {
    let run = paragraph
        .buffer()
        .layout_runs()
        .find(|run| (run.line_top..run.line_top + run.line_height).contains(&at.y))?;
    run.glyphs
        .iter()
        .find(|g| (g.x..g.x + g.w).contains(&at.x))
        .map(|g| g.start)
}

/// Rectangles behind a stretch of the text, one per visual line.
fn stretch(paragraph: &Paragraph, range: Range<usize>) -> Vec<Rectangle> {
    let mut out = Vec::new();
    for run in paragraph.buffer().layout_runs() {
        let mut edges: Option<(f32, f32)> = None;
        for glyph in run.glyphs.iter() {
            if glyph.start < range.end && glyph.end > range.start {
                let (left, right) = edges.unwrap_or((f32::MAX, f32::MIN));
                edges = Some((left.min(glyph.x), right.max(glyph.x + glyph.w)));
            }
        }
        if let Some((left, right)) = edges {
            out.push(Rectangle {
                x: left,
                y: run.line_top,
                width: right - left,
                height: run.line_height,
            });
        }
    }
    out
}

fn checkbox(row: &Row) -> Rectangle {
    let line = BODY * 1.5;
    Rectangle {
        x: row.shape.text.x - MARKER + 2.0,
        y: row.y + row.shape.text.y + (line - CHECKBOX) / 2.0,
        width: CHECKBOX,
        height: CHECKBOX,
    }
}

/// "Insert" and "Run" at the right of the first line of a shell block.
fn buttons(row: &Row, width: f32) -> [Rectangle; 2] {
    let y = row.y + (row.shape.height - BUTTON_HEIGHT) / 2.0 + 2.0;
    let run = Rectangle {
        x: width - SIDE - BUTTON_GAP - RUN_WIDTH,
        y,
        width: RUN_WIDTH,
        height: BUTTON_HEIGHT,
    };
    let insert = Rectangle {
        x: run.x - BUTTON_GAP - INSERT_WIDTH,
        width: INSERT_WIDTH,
        ..run
    };
    [insert, run]
}

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl<Message> LiveNote<'_, Message> {
    pub fn blink(mut self, blink: bool) -> Self {
        self.blink = blink;
        self
    }

    pub fn opened(mut self, opened: u64, moves: u64) -> Self {
        self.opened = opened;
        self.moves = moves;
        self
    }

    pub fn covered(mut self, covered: bool) -> Self {
        self.covered = covered;
        self
    }

    fn colors(&self) -> [u32; 5] {
        let t = &self.tokens;
        [
            t.text_muted,
            t.accent,
            t.syntax_string,
            t.syntax_number,
            t.text_primary,
        ]
        .map(|c| u32::from_be_bytes(c.into_rgba8()))
    }

    fn selection(&self, state: &State) -> Option<Range<usize>> {
        state.focused.then(|| self.buffer.selection())
    }

    fn arrange(&self, state: &mut State, width: f32) {
        if state.probe.compare(probe()) == Difference::Shape {
            state.probe = Paragraph::with_text(probe());
            state.rows.clear();
            state.key = None;
        }
        let look = hash((
            width.to_bits(),
            self.colors(),
            self.mono,
            self.tokens.font_regular(),
        ));
        let selection = self.selection(state);
        let key = hash((look, self.opened, self.buffer.revision(), &selection));
        if state.key == Some(key) {
            return;
        }
        state.key = Some(key);

        let text = self.buffer.text();
        let mut old: HashMap<u64, Rc<Shape>> = state
            .rows
            .drain(..)
            .map(|row| (row.key, row.shape))
            .collect();
        let mut code = HashMap::new();
        let mut y = 0.0;
        for line in markdown::lines(text) {
            let source = &text[line.range.clone()];
            let mut touch = Touch::new(selection.as_ref(), &line);
            if self.table_overflows(&line.block, width) {
                touch.block = true;
            }
            let colors = self.code_colors(&line.block, text, &mut state.code, &mut code);
            let row_key = hash((look, source, block_key(&line.block, text), &touch));
            let shape = old
                .get(&row_key)
                .cloned()
                .unwrap_or_else(|| Rc::new(self.shape(source, &line.block, &touch, colors, width)));
            old.entry(row_key).or_insert_with(|| shape.clone());
            let (block_code, command) = match &line.block {
                Block::Code { .. } => (Some((false, false)), None),
                Block::Fence {
                    open,
                    lang,
                    block,
                    body,
                } => {
                    // A block with no closing fence takes the rest of the note: it does not run.
                    let runs = *open
                        && body.end < block.end
                        && !text[body.clone()].trim().is_empty()
                        && crate::note_cells::is_shell(lang);
                    (
                        Some((*open, !*open || block.end == line.range.end)),
                        runs.then(|| (body.clone(), lang.clone())),
                    )
                }
                Block::Properties { block, first } if touch.block => {
                    (Some((*first, block.end == line.range.end)), None)
                }
                _ => (None, None),
            };
            let height = shape.height;
            state.rows.push(Row {
                key: row_key,
                src: line.range,
                y,
                shape,
                code: block_code,
                command,
            });
            y += height;
        }
        state.code = code;
    }

    /// Whether the columns do not fit side by side. The table is then shown as it was written,
    /// which wraps.
    fn table_overflows(&self, block: &Block, width: f32) -> bool {
        let Block::Table { widths, .. } = block else {
            return false;
        };
        let gaps = 5 * widths.len().saturating_sub(1);
        let columns = widths.iter().sum::<usize>() + gaps;
        columns as f32 * MONO * 0.6 > width - 2.0 * SIDE
    }

    fn code_colors(
        &self,
        block: &Block,
        text: &str,
        known: &mut HashMap<u64, CodeColors>,
        used: &mut HashMap<u64, CodeColors>,
    ) -> Option<Vec<(Range<usize>, Option<Color>)>> {
        let Block::Code {
            body, lang, index, ..
        } = block
        else {
            return None;
        };
        if !code_highlight::knows(lang) {
            return None;
        }
        let body = &text[body.clone()];
        let key = hash((self.colors(), body, lang));
        let colors = used.entry(key).or_insert_with(|| {
            known.remove(&key).unwrap_or_else(|| {
                let mut highlighter = Highlighter::new(&Settings::new(lang, &self.tokens));
                Rc::new(
                    body.lines()
                        .map(|line| {
                            highlighter
                                .highlight_line(line)
                                .map(|(range, color)| (range, color.color()))
                                .collect()
                        })
                        .collect(),
                )
            })
        });
        colors.get(*index).cloned()
    }

    fn font(&self, style: Style, mono: bool) -> Font {
        let base = if mono || style.code {
            self.mono
        } else if style.bold {
            self.tokens.font_semibold()
        } else {
            self.tokens.font_regular()
        };
        Font {
            weight: if style.bold && (mono || style.code) {
                font::Weight::Bold
            } else {
                base.weight
            },
            style: if style.italic {
                font::Style::Italic
            } else {
                base.style
            },
            ..base
        }
    }

    fn shape(
        &self,
        source: &str,
        block: &Block,
        touch: &Touch,
        colors: Option<Vec<(Range<usize>, Option<Color>)>>,
        width: f32,
    ) -> Shape {
        let view = markdown::view(source, block, touch);
        let size = match view.heading {
            0 if view.caption => CAPTION,
            0 if view.mono => MONO,
            0 => BODY,
            level => HEADINGS[usize::from(level) - 1],
        };
        let line_height = if view.heading > 0 { 1.35 } else { 1.5 };
        let in_code = matches!(block, Block::Code { .. } | Block::Fence { .. })
            || matches!(block, Block::Properties { .. }) && touch.block;
        let marker = match &view.marker {
            Marker::None | Marker::Rule => 0.0,
            Marker::Bullet | Marker::Task { .. } => MARKER,
            Marker::Number(number) => (number.len() as f32 * 8.0 + 8.0).max(MARKER),
        };
        let left = SIDE
            + if in_code { CODE_PAD } else { 0.0 }
            + view.indent as f32 * COLUMN
            + view.quote as f32 * QUOTE
            + marker;
        let right = SIDE + if in_code { CODE_PAD } else { 0.0 };

        let mut spans: Vec<Span<'_, (), Font>> = Vec::new();
        for piece in view.pieces.iter().filter(|p| !p.out.is_empty()) {
            let style = piece.style;
            let color = if style.faint {
                Some(self.tokens.text_muted)
            } else if style.link {
                Some(self.tokens.accent)
            } else {
                None
            };
            let mut span = |out: Range<usize>, color: Option<Color>| {
                let mut span = Span::new(&view.text[out]).font(self.font(style, view.mono));
                if style.code && !view.mono {
                    span = span.size(Pixels(size * 0.92));
                }
                span.color = color;
                spans.push(span);
            };
            match &colors {
                // Colors come by byte of the source; opened tabs have none.
                Some(colors) if piece.src.len() == piece.out.len() => {
                    let mut at = piece.src.start;
                    let out = |src: usize| piece.out.start + src - piece.src.start;
                    for (range, color) in colors {
                        let start = range.start.max(at);
                        let end = range.end.min(piece.src.end);
                        if start >= end {
                            continue;
                        }
                        if start > at {
                            span(out(at)..out(start), None);
                        }
                        span(out(start)..out(end), *color);
                        at = end;
                    }
                    if at < piece.src.end {
                        span(out(at)..piece.out.end, None);
                    }
                }
                _ => span(piece.out.clone(), color),
            }
        }
        let font = self.font(Style::default(), view.mono);
        let mut content = label(spans.as_slice(), size, font);
        content.line_height = LineHeight::Relative(line_height);
        content.bounds = Size::new((width - left - right).max(40.0), f32::INFINITY);
        // "Glyph" alone would cut words that fit in the next line.
        content.wrapping = Wrapping::WordOrGlyph;
        let paragraph = Paragraph::with_spans(content);

        let (above, below) = match (block, view.heading) {
            (Block::Fence { open: true, .. }, _) => (6.0, 4.0),
            (Block::Fence { .. }, _) if view.text.is_empty() => (0.0, 0.0),
            (Block::Fence { .. }, _) => (2.0, 6.0),
            (_, 1 | 2) => (14.0, 6.0),
            (_, 3..) => (10.0, 4.0),
            (Block::Code { .. }, _) => (0.0, 0.0),
            _ => (2.0, 2.0),
        };
        let text_height = match (&view.marker, block) {
            (_, Block::Fence { open: false, .. }) if view.text.is_empty() => 10.0,
            (Marker::Rule, Block::Table { .. }) => 7.0,
            _ => paragraph.min_bounds().height,
        };
        let height = if view.gone {
            0.0
        } else {
            above + text_height + below
        };
        Shape {
            view,
            paragraph,
            text: Point::new(left, above),
            height,
        }
    }
}

/// What tells two lines of the same text apart, whatever their place in the note.
fn block_key(block: &Block, text: &str) -> u64 {
    match block {
        Block::Text => 0,
        Block::Fence { open, lang, .. } => hash((1, open, lang)),
        Block::Code {
            body, lang, index, ..
        } => {
            // The colors of a line depend on the ones above it.
            let colored = code_highlight::knows(lang).then(|| (&text[body.clone()], index));
            hash((2, lang, colored))
        }
        Block::Properties { first, .. } => hash((3, first)),
        Block::Table {
            widths,
            header,
            separator,
            ..
        } => hash((4, widths, header, separator)),
    }
}

impl<Message> Widget<Message, Theme, Renderer> for LiveNote<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::new())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(&self, tree: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let width = limits.max().width;
        if std::mem::replace(&mut state.laid_out, self.opened) != self.opened {
            state.focused = false;
            state.press = None;
        }
        self.arrange(state, width);
        let height = state.rows.last().map_or(0.0, Row::bottom);
        // Room below the last line, to click and to write away from the edge.
        layout::Node::new(limits.resolve(
            Length::Fill,
            Length::Shrink,
            Size::new(width, (height + 40.0).max(220.0)),
        ))
    }

    fn operate(&self, tree: &mut Tree, _: Layout<'_>, _: &Renderer, operation: &mut dyn Operation) {
        operation.focusable(tree.state.downcast_mut::<State>(), Some(&self.id));
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        match cursor.position_in(layout.bounds()) {
            Some(_) if state.press == Some(Press::Select) => mouse::Interaction::Text,
            Some(at) if state.clickable(at, layout.bounds().width) => mouse::Interaction::Pointer,
            Some(_) => mouse::Interaction::Text,
            None => mouse::Interaction::None,
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let origin = Vector::new(bounds.x, bounds.y);
        let tokens = &self.tokens;
        let selection = self.selection(state);
        let selected = with_alpha(tokens.accent, if tokens.is_light { 0.25 } else { 0.34 });
        let pointer = cursor.position_in(bounds);

        for row in &state.rows {
            let shape = &row.shape;
            if shape.height == 0.0 || row.bottom() + bounds.y < clip.y {
                continue;
            }
            if row.y + bounds.y > clip.y + clip.height {
                break;
            }
            let quad = |renderer: &mut Renderer, r: Rectangle, radius: f32, color: Color| {
                fill(renderer, r + origin, radius, color);
            };
            let text_at = Point::new(shape.text.x, row.y + shape.text.y) + origin;

            // Whole pixels, or a line shows between the bands of two rows.
            let top = (row.y + bounds.y).round();
            let band = (row.bottom() + bounds.y).round() - top;
            if let Some((first, last)) = row.code {
                let radius = |on: bool| if on { 6.0 } else { 0.0 };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: bounds.x + SIDE,
                            y: top,
                            width: bounds.width - 2.0 * SIDE,
                            height: band,
                        },
                        border: Border {
                            radius: iced::border::Radius::default()
                                .top(radius(first))
                                .bottom(radius(last)),
                            ..Border::default()
                        },
                        ..renderer::Quad::default()
                    },
                    Background::Color(tokens.bg_surface_alt),
                );
            }
            for depth in 0..shape.view.quote {
                let bar = Rectangle {
                    x: bounds.x + SIDE + depth as f32 * QUOTE + 2.0,
                    y: top,
                    width: 3.0,
                    height: band,
                };
                fill(renderer, bar, 0.0, with_alpha(tokens.accent, 0.45));
            }
            for piece in shape.view.pieces.iter().filter(|p| !p.out.is_empty()) {
                let behind = if piece.style.mark {
                    with_alpha(tokens.warning, 0.28)
                } else if piece.style.code && !shape.view.mono {
                    tokens.bg_surface_alt
                } else {
                    continue;
                };
                for r in stretch(&shape.paragraph, piece.out.clone()) {
                    let r = Rectangle {
                        x: r.x - 2.0,
                        y: r.y + 1.0,
                        width: r.width + 4.0,
                        height: r.height - 2.0,
                    };
                    fill(renderer, r + (text_at - Point::ORIGIN), 3.0, behind);
                }
            }
            if let Some(selection) = selection
                .as_ref()
                .filter(|s| !s.is_empty() && s.start <= row.src.end && s.end >= row.src.start)
            {
                let place = |at: usize| {
                    let inside = at.clamp(row.src.start, row.src.end) - row.src.start;
                    shape.view.shown_at(inside)
                };
                let range = place(selection.start)..place(selection.end);
                for r in stretch(&shape.paragraph, range) {
                    fill(renderer, r + (text_at - Point::ORIGIN), 0.0, selected);
                }
                // The line break is selected too.
                if selection.end > row.src.end {
                    let end = caret(&shape.paragraph, shape.view.text.len());
                    let r = Rectangle { width: 6.0, ..end };
                    fill(renderer, r + (text_at - Point::ORIGIN), 0.0, selected);
                }
            }
            self.draw_marker(renderer, row, bounds, clip);
            renderer.fill_paragraph(
                &shape.paragraph,
                text_at,
                if shape.view.caption {
                    tokens.text_muted
                } else {
                    tokens.text_primary
                },
                clip,
            );
            for piece in shape.view.pieces.iter().filter(|p| p.style.strike) {
                for r in stretch(&shape.paragraph, piece.out.clone()) {
                    let line = Rectangle {
                        y: r.y + r.height * 0.52,
                        height: 1.0,
                        ..r
                    };
                    fill(
                        renderer,
                        line + (text_at - Point::ORIGIN),
                        0.0,
                        tokens.text_secondary,
                    );
                }
            }
            if row.command.is_some() {
                let labels = [
                    (tr("Inserir no prompt"), tokens.text_secondary),
                    (tr("Rodar"), tokens.accent),
                ];
                for (r, (name, color)) in buttons(row, bounds.width).into_iter().zip(labels) {
                    let over = pointer.is_some_and(|p| r.contains(p));
                    let back = if over { tokens.raised } else { tokens.bg_root };
                    quad(renderer, r, 5.0, back);
                    let mut content = label(name.to_string(), CAPTION, tokens.font_medium());
                    content.bounds = r.size();
                    content.horizontal_alignment = alignment::Horizontal::Center;
                    content.vertical_alignment = alignment::Vertical::Center;
                    renderer.fill_text(content, r.center() + origin, color, clip);
                }
            }
        }

        let blank = self.buffer.text().trim_start_matches('\u{feff}').is_empty();
        if blank {
            let hint = tr("Escreva sua nota em Markdown...").to_string();
            let mut content = label(hint, BODY, tokens.font_regular());
            content.bounds = bounds.size();
            renderer.fill_text(
                content,
                Point::new(bounds.x + SIDE, bounds.y + 2.0),
                tokens.text_muted,
                clip,
            );
        }
        let on = !self.blink
            || (state
                .now
                .saturating_duration_since(state.blink_from)
                .as_millis()
                / BLINK.as_millis())
            .is_multiple_of(2);
        if state.focused && on {
            if let Some(caret) = state.caret(self.buffer.cursor()) {
                let caret = caret + origin;
                if clip.y <= caret.y + caret.height && caret.y <= clip.y + clip.height {
                    fill(renderer, caret, 0.0, tokens.accent);
                }
            }
        }
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> event::Status {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        if self.covered && !state.covered {
            state.focused = false;
        }
        state.covered = self.covered;
        let status = match event {
            Event::Mouse(event) => self.on_mouse(state, event, bounds, cursor, viewport, shell),
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = modifiers;
                event::Status::Ignored
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                text,
                ..
            }) if state.focused => {
                state.modifiers = modifiers;
                let actions =
                    self.on_key(state, &key, modifiers, text.as_deref(), clipboard, viewport);
                match actions {
                    Some(actions) => {
                        state.blink_from = Instant::now();
                        for action in actions {
                            shell.publish((self.on_action)(action));
                        }
                        event::Status::Captured
                    }
                    None => event::Status::Ignored,
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                self.on_redraw(state, now, bounds, viewport, shell);
                event::Status::Ignored
            }
            _ => event::Status::Ignored,
        };
        if state.reported != Some(state.focused) {
            state.reported = Some(state.focused);
            shell.publish((self.on_action)(Action::Focus(state.focused)));
        }
        status
    }
}

fn fill(renderer: &mut Renderer, bounds: Rectangle, radius: f32, color: Color) {
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            border: Border {
                radius: radius.into(),
                ..Border::default()
            },
            ..renderer::Quad::default()
        },
        Background::Color(color),
    );
}

impl<Message> LiveNote<'_, Message> {
    fn draw_marker(&self, renderer: &mut Renderer, row: &Row, bounds: Rectangle, clip: Rectangle) {
        let tokens = &self.tokens;
        let origin = Vector::new(bounds.x, bounds.y);
        let text = Point::new(row.shape.text.x, row.y + row.shape.text.y);
        let line = BODY * 1.5;
        match &row.shape.view.marker {
            Marker::None => {}
            Marker::Rule => {
                let y = row.y + (row.shape.height / 2.0).round();
                let rule = Rectangle {
                    x: SIDE,
                    y,
                    width: bounds.width - 2.0 * SIDE,
                    height: 1.0,
                };
                fill(renderer, rule + origin, 0.0, tokens.border_strong);
            }
            Marker::Bullet => {
                let dot = Rectangle {
                    x: text.x - MARKER + 8.0,
                    y: text.y + line / 2.0 - 2.5,
                    width: 5.0,
                    height: 5.0,
                };
                fill(renderer, dot + origin, 2.5, tokens.text_muted);
            }
            Marker::Number(number) => {
                let mut content = label(number.clone(), BODY, tokens.font_regular());
                content.bounds = Size::new(row.shape.text.x, line);
                content.wrapping = Wrapping::None;
                content.horizontal_alignment = alignment::Horizontal::Right;
                let at = Point::new(text.x - 7.0, text.y) + origin;
                renderer.fill_text(content, at, tokens.text_muted, clip);
            }
            Marker::Task { done } => {
                let r = checkbox(row) + origin;
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: r,
                        border: Border {
                            color: if *done {
                                tokens.accent
                            } else {
                                tokens.text_muted
                            },
                            width: 1.5,
                            radius: 4.0.into(),
                        },
                        ..renderer::Quad::default()
                    },
                    Background::Color(if *done {
                        tokens.accent
                    } else {
                        Color::TRANSPARENT
                    }),
                );
                if *done {
                    let mut content = label("✓".to_string(), 12.0, FONT_REGULAR);
                    content.bounds = r.size();
                    content.horizontal_alignment = alignment::Horizontal::Center;
                    content.vertical_alignment = alignment::Vertical::Center;
                    renderer.fill_text(content, r.center(), tokens.on_accent, clip);
                }
            }
        }
    }

    fn on_mouse(
        &self,
        state: &mut State,
        event: mouse::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        shell: &mut Shell<'_, Message>,
    ) -> event::Status {
        let corner = Vector::new(bounds.x, bounds.y);
        let mut publish = |action: Action| shell.publish((self.on_action)(action));
        match event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let Some(at) = cursor.position_over(bounds).map(|p| p - corner) else {
                    state.focused = false;
                    state.press = None;
                    return event::Status::Ignored;
                };
                if let Some(row) = state.task_under(at) {
                    publish(Action::ToggleTask(row));
                    return event::Status::Captured;
                }
                if let Some((body, lang, run)) = state.command_under(at, bounds.width) {
                    publish(Action::Command {
                        code: self.buffer.text()[body.clone()].to_string(),
                        lang: lang.to_string(),
                        run,
                    });
                    return event::Status::Captured;
                }
                let Some(place) = state.hit(at) else {
                    return event::Status::Ignored;
                };
                state.blink_from = Instant::now();
                state.goal_x = None;
                state.pressed_at = at;
                state.by_pointer = true;
                let click = mouse::Click::new(at, mouse::Button::Left, state.last_click);
                state.last_click = Some(click);
                if let Some((row, out)) = state.link_under(at) {
                    if state.modifiers.command() || !self.touches(state, row, out) {
                        state.press = Some(Press::Link {
                            row,
                            out,
                            at: place,
                        });
                        return event::Status::Captured;
                    }
                }
                state.focused = true;
                state.press = Some(Press::Select);
                publish(match click.kind() {
                    mouse::click::Kind::Single => Action::MoveTo {
                        at: place,
                        select: state.modifiers.shift(),
                    },
                    mouse::click::Kind::Double => Action::SelectWord(place),
                    mouse::click::Kind::Triple => Action::SelectLine(place),
                });
                event::Status::Captured
            }
            mouse::Event::CursorMoved { position } => {
                if let Some(inside) = cursor.position() {
                    state.offset = inside - position;
                    state.top = viewport.y - state.offset.y;
                }
                state.pointer = position;
                let at = position + state.offset - corner;
                match state.press {
                    Some(Press::Link { at: start, .. }) if at.distance(state.pressed_at) > 4.0 => {
                        state.focused = true;
                        state.press = Some(Press::Select);
                        publish(Action::MoveTo {
                            at: start,
                            select: false,
                        });
                    }
                    Some(Press::Select) => {}
                    _ => return event::Status::Ignored,
                }
                let word = state
                    .last_click
                    .is_some_and(|c| !matches!(c.kind(), mouse::click::Kind::Single));
                // After a double click, a small tremor would undo the selected word.
                if word && at.distance(state.pressed_at) <= 4.0 {
                    return event::Status::Captured;
                }
                if let Some(place) = state.hit(at) {
                    state.by_pointer = true;
                    publish(Action::MoveTo {
                        at: place,
                        select: true,
                    });
                }
                event::Status::Captured
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => match state.press.take() {
                Some(Press::Link { row, out, .. }) => {
                    let target = state
                        .rows
                        .get(row)
                        .and_then(|row| row.shape.view.link_at(out));
                    if let Some(target) = target {
                        publish(Action::Open(target.clone()));
                    }
                    event::Status::Captured
                }
                Some(Press::Select) => event::Status::Captured,
                None => event::Status::Ignored,
            },
            _ => event::Status::Ignored,
        }
    }

    /// Whether the cursor is on the link, which then is text being edited.
    fn touches(&self, state: &State, row: usize, out: usize) -> bool {
        /// Brackets around the text of the link.
        const MARKUP: usize = 2;
        let row = &state.rows[row];
        let Some(selection) = self.selection(state) else {
            return false;
        };
        row.shape
            .view
            .pieces
            .iter()
            .find(|p| p.out.contains(&out))
            .is_some_and(|p| {
                selection.start <= row.src.start + p.src.end + MARKUP
                    && selection.end + MARKUP >= row.src.start + p.src.start
            })
    }

    fn on_redraw(
        &self,
        state: &mut State,
        now: Instant,
        bounds: Rectangle,
        viewport: &Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        state.now = now;
        if state.focused && self.blink {
            let since = now.saturating_duration_since(state.blink_from).as_millis();
            let left = BLINK.as_millis() - since % BLINK.as_millis();
            let next = now + Duration::from_millis(left as u64);
            shell.request_redraw(window::RedrawRequest::At(next));
        }
        if state.press == Some(Press::Select) {
            state.offset.y = viewport.y - state.top;
            let y = state.pointer.y + state.offset.y;
            let past = if y < viewport.y {
                y - viewport.y
            } else {
                (y - viewport.y - viewport.height).max(0.0)
            };
            if past != 0.0 {
                shell.publish((self.on_action)(Action::ScrollBy(past.clamp(-40.0, 40.0))));
                let at = state.pointer + state.offset - Vector::new(bounds.x, bounds.y);
                if let Some(at) = state.hit(at) {
                    shell.publish((self.on_action)(Action::MoveTo { at, select: true }));
                }
                shell.request_redraw(window::RedrawRequest::At(now + DRAG_TICK));
            }
            return;
        }
        let opened = std::mem::replace(&mut state.opened, self.opened) != self.opened;
        let moved = state.seen.replace(self.moves) != Some(self.moves);
        let by_pointer = std::mem::take(&mut state.by_pointer);
        if !opened && (!state.focused || !moved || by_pointer) {
            return;
        }
        let at = self.buffer.cursor();
        let Some(caret) = state.caret(at).map(|c| c + Vector::new(bounds.x, bounds.y)) else {
            return;
        };
        const MARGIN: f32 = 12.0;
        let above = caret.y - MARGIN - viewport.y;
        let below = caret.y + caret.height + MARGIN - viewport.y - viewport.height;
        let by = match (opened, at) {
            // What comes before the text shows too.
            (true, 0) => -1.0e6,
            (true, _) => above,
            _ if above < 0.0 => above,
            _ => below.max(0.0),
        };
        if by.abs() >= 1.0 {
            shell.publish((self.on_action)(Action::ScrollBy(by)));
        }
    }

    /// `None` leaves the key to the rest of the app.
    fn on_key(
        &self,
        state: &mut State,
        key: &Key,
        modifiers: keyboard::Modifiers,
        text: Option<&str>,
        clipboard: &mut dyn Clipboard,
        viewport: &Rectangle,
    ) -> Option<Vec<Action>> {
        let select = modifiers.shift();
        let one = |action: Action| Some(vec![action]);
        let mut copy = || {
            let text = self.buffer.selected_text();
            if !text.is_empty() {
                clipboard.write(clipboard::Kind::Standard, text.to_string());
            }
        };
        if let Key::Named(Named::ArrowUp | Named::ArrowDown | Named::PageUp | Named::PageDown) = key
        {
            if modifiers.command() || modifiers.alt() {
                return None;
            }
            let (down, by) = match key {
                Key::Named(Named::ArrowUp) => (false, 0.0),
                Key::Named(Named::ArrowDown) => (true, 0.0),
                Key::Named(Named::PageUp) => (false, viewport.height - 40.0),
                _ => (true, viewport.height - 40.0),
            };
            let at = self.vertical(state, down, by.max(0.0))?;
            return one(Action::MoveTo { at, select });
        }
        state.goal_x = None;
        let typed = text
            .map(|text| text.chars().filter(|c| !c.is_control()).collect::<String>())
            .filter(|text| !text.is_empty());
        match key.as_ref() {
            Key::Named(named) => match named {
                Named::ArrowLeft if modifiers.jump() => one(Action::Step(Motion::WordLeft, select)),
                Named::ArrowRight if modifiers.jump() => {
                    one(Action::Step(Motion::WordRight, select))
                }
                Named::ArrowLeft if modifiers.command() => self.edge(state, false, select),
                Named::ArrowRight if modifiers.command() => self.edge(state, true, select),
                Named::ArrowLeft => one(Action::Step(Motion::Left, select)),
                Named::ArrowRight => one(Action::Step(Motion::Right, select)),
                Named::Home if modifiers.command() => one(Action::Step(Motion::Start, select)),
                Named::End if modifiers.command() => one(Action::Step(Motion::End, select)),
                Named::Home => self.edge(state, false, select),
                Named::End => self.edge(state, true, select),
                Named::Enter if modifiers.command() => None,
                Named::Enter => one(Action::Enter),
                Named::Backspace => one(Action::Backspace {
                    word: modifiers.jump(),
                }),
                Named::Delete if modifiers.shift() => {
                    copy();
                    one(Action::Delete { word: false })
                }
                Named::Delete => one(Action::Delete {
                    word: modifiers.jump(),
                }),
                Named::Insert if modifiers.shift() => clipboard
                    .read(clipboard::Kind::Standard)
                    .map(|text| vec![Action::Paste(text)]),
                Named::Insert if modifiers.command() => {
                    copy();
                    Some(Vec::new())
                }
                Named::Tab if modifiers.command() || modifiers.alt() => None,
                Named::Tab if modifiers.shift() => one(Action::Outdent),
                Named::Tab => one(Action::Indent),
                Named::Space if !modifiers.command() => {
                    // After a dead key, the space writes the accent alone.
                    one(Action::Insert(typed.unwrap_or_else(|| " ".to_string())))
                }
                _ => None,
            },
            Key::Character(c) if modifiers.command() && !modifiers.alt() => {
                match c.to_lowercase().as_str() {
                    "a" if !select => one(Action::SelectAll),
                    "c" if !select => {
                        copy();
                        Some(Vec::new())
                    }
                    "x" if !select => {
                        copy();
                        let empty = self.buffer.selection().is_empty();
                        Some(if empty {
                            Vec::new()
                        } else {
                            vec![Action::Delete { word: false }]
                        })
                    }
                    // With Shift, the plain text.
                    "v" => clipboard.read(clipboard::Kind::Standard).map(|text| {
                        vec![if select {
                            Action::Insert(text)
                        } else {
                            Action::Paste(text)
                        }]
                    }),
                    "z" if select => one(Action::Redo),
                    "z" => one(Action::Undo),
                    "y" if !select => one(Action::Redo),
                    _ => None,
                }
            }
            // Alt alone is a shortcut of the app; on macOS it writes characters.
            _ if modifiers.alt() && !modifiers.control() && !cfg!(target_os = "macos") => None,
            _ => typed.map(|typed| vec![Action::Insert(typed)]),
        }
    }

    /// Start or end of the visual line.
    fn edge(&self, state: &State, end: bool, select: bool) -> Option<Vec<Action>> {
        let (index, out) = state.row_of(self.buffer.cursor())?;
        let row = &state.rows[index];
        let caret = caret(&row.shape.paragraph, out);
        let runs: Vec<Range<usize>> = row
            .shape
            .paragraph
            .buffer()
            .layout_runs()
            .filter(|run| run.line_top <= caret.y + 0.5)
            .map(|run| {
                let start = run.glyphs.iter().map(|g| g.start).min().unwrap_or(0);
                let end = run.glyphs.iter().map(|g| g.end).max().unwrap_or(0);
                start..end
            })
            .collect();
        let run = runs.last()?;
        let text = &row.shape.view.text;
        let out = if !end {
            run.start
        } else if run.end >= text.len() {
            text.len()
        } else {
            // Before the space where the line breaks, or the cursor would show in the next one.
            text[..run.end].trim_end().len()
        };
        let at = row.src.start + row.shape.view.source_at(out, row.src.len());
        Some(vec![Action::MoveTo { at, select }])
    }

    /// The line above or below, in the column where the movement started.
    fn vertical(&self, state: &mut State, down: bool, by: f32) -> Option<usize> {
        let caret = state.caret(self.buffer.cursor())?;
        let x = *state.goal_x.get_or_insert(caret.x);
        let total = state.rows.last().map_or(0.0, Row::bottom);
        let (index, _) = state.row_of(self.buffer.cursor())?;
        let row = &state.rows[index];
        let top = row.y + row.shape.text.y;
        let bottom = top + row.shape.paragraph.min_bounds().height;
        let y = if by > 0.0 {
            let middle = caret.y + caret.height / 2.0;
            if down {
                middle + by
            } else {
                middle - by
            }
        } else if down {
            let next = caret.y + caret.height + 1.0;
            // Out of this line, the space between the two does not count.
            if next < bottom {
                next
            } else {
                row.bottom() + 1.0
            }
        } else if caret.y - 1.0 > top {
            caret.y - 1.0
        } else {
            row.y - 1.0
        };
        if y < 0.0 {
            return Some(0);
        }
        if y >= total {
            return Some(self.buffer.text().len());
        }
        state.hit(Point::new(x, y))
    }
}

impl<'a, Message: 'a> From<LiveNote<'a, Message>> for Element<'a, Message> {
    fn from(note: LiveNote<'a, Message>) -> Self {
        Element::new(note)
    }
}

/// Line of a heading with this text, for links like `[[note#heading]]`.
pub fn find_heading(text: &str, heading: &str) -> Option<usize> {
    let wanted = heading.trim().to_lowercase();
    markdown::lines(text).iter().find_map(|line: &Line| {
        if line.block != Block::Text {
            return None;
        }
        let view = markdown::view(&text[line.range.clone()], &line.block, &Touch::default());
        (view.heading > 0 && view.text.trim().to_lowercase() == wanted).then_some(line.range.start)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "---\ntags: [a]\n---\n# T\u{ed}tulo\n\nUm **negrito**, [[Nota|link]] e `c\u{f3}digo` numa linha comprida que passa da largura e quebra em mais de uma.\n\n- [ ] tarefa\n  - dentro\n1. um\n> cita\u{e7}\u{e3}o\n\n```rust\nfn main() {}\n\n```\n| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n\u{1f44d}\u{1f3fd} fim\n";

    fn note(buffer: &Buffer) -> LiveNote<'_, ()> {
        let tokens = crate::theme::DARK;
        live_note(buffer, Id::new("t"), tokens, FONT_REGULAR, |_| ())
    }

    fn arranged(buffer: &Buffer) -> State {
        let mut state = State::new();
        state.focused = true;
        note(buffer).arrange(&mut state, 320.0);
        state
    }

    #[test]
    fn a_click_on_the_cursor_leaves_it_there() {
        let mut buffer = Buffer::new(NOTE.to_string());
        loop {
            let at = buffer.cursor();
            let state = arranged(&buffer);
            let caret = state.caret(at).expect("a caret");
            let hit = state.hit(caret.center()).expect("a place");
            // At a soft break, the end of a line and the start of the next are one place.
            assert_eq!(state.row_of(hit), state.row_of(at), "at {at}");
            buffer.step(Motion::Right, false);
            if buffer.cursor() == at {
                break;
            }
        }
        assert_eq!(buffer.cursor(), NOTE.len());
    }

    #[test]
    fn arrows_cross_the_whole_note_both_ways() {
        let mut buffer = Buffer::new(NOTE.to_string());
        let mut goal = None;
        let mut lines = Vec::new();
        for down in [true, false] {
            for _ in 0..200 {
                let mut state = arranged(&buffer);
                state.goal_x = goal;
                let at = note(&buffer)
                    .vertical(&mut state, down, 0.0)
                    .expect("a place");
                goal = state.goal_x;
                let before = buffer.cursor();
                if at == before {
                    break;
                }
                assert_eq!(at > before, down, "from {before} to {at}");
                buffer.move_to(at, false);
                if down {
                    lines.push(buffer.line_at(at).start);
                }
            }
            let end = if down { NOTE.len() } else { 0 };
            assert_eq!(buffer.cursor(), end);
        }
        lines.dedup();
        assert_eq!(lines.len(), NOTE.lines().count(), "a line was skipped");
    }

    #[test]
    fn lines_that_did_not_change_are_not_laid_out_again() {
        let mut buffer = Buffer::new(NOTE.to_string());
        buffer.move_to(NOTE.find("tarefa").unwrap(), false);
        let mut state = arranged(&buffer);
        let before: Vec<_> = state.rows.iter().map(|row| row.shape.clone()).collect();
        buffer.insert("x");
        note(&buffer).arrange(&mut state, 320.0);
        let fresh = state
            .rows
            .iter()
            .zip(&before)
            .filter(|(row, old)| !Rc::ptr_eq(&row.shape, old))
            .count();
        assert_eq!(fresh, 1);
    }

    #[test]
    fn only_a_closed_shell_block_can_run() {
        let runs = |text: &str| {
            let state = arranged(&Buffer::new(text.to_string()));
            state.rows.iter().any(|row| row.command.is_some())
        };
        assert!(runs("```bash\nls\n```\n"));
        assert!(runs("```bash\r\nls\r\npwd\r\n```"));
        assert!(!runs("```bash\nrm -rf build\n\nprose\n"));
        assert!(!runs("```bash\n```\n"));
    }

    #[test]
    fn links_name_a_heading() {
        assert_eq!(find_heading(NOTE, "t\u{ed}tulo"), NOTE.find("# T"));
        assert_eq!(find_heading(NOTE, "main"), None);
        assert_eq!(find_heading("```\n# x\n```\n## x\n", "x"), Some(12));
    }
}
