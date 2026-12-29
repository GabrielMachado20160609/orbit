//! Text of an open note, with cursor, selection and undo.
//!
//! The text is kept byte for byte as it is in the file, line endings and byte order mark
//! included, and every edit replaces one range. What the person does not touch is saved exactly
//! as it was read.

use std::ops::Range;

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

const MAX_STEPS: usize = 1000;
const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    /// Cursor and anchor before and after the edit.
    before: (usize, usize),
    after: (usize, usize),
    /// Came from a key: keys in a row become one step, one word at a time.
    typed: bool,
}

/// Cursor movements that do not depend on how the text is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
}

#[derive(Debug, Default)]
pub struct Buffer {
    text: String,
    cursor: usize,
    anchor: usize,
    /// Line ending for new lines: the one the file already uses.
    newline: &'static str,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The next step does not join the previous one.
    sealed: bool,
    revision: u64,
}

impl Buffer {
    pub fn new(text: String) -> Self {
        let crlf = text.find('\n').is_some_and(|at| text[..at].ends_with('\r'));
        let mut buffer = Self {
            text,
            newline: if crlf { "\r\n" } else { "\n" },
            ..Self::default()
        };
        buffer.cursor = buffer.origin();
        buffer.anchor = buffer.cursor;
        buffer
    }

    /// Where the text starts, after the byte order mark some Windows editors write.
    fn origin(&self) -> usize {
        if self.text.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Changes with the text, not with the cursor.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Selected range, empty at the cursor when nothing is selected.
    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    /// Nearest place at or before `at` where the cursor can be.
    fn valid(&self, at: usize) -> usize {
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        let whole = GraphemeCursor::new(at, self.text.len(), true)
            .is_boundary(&self.text, 0)
            .unwrap_or(true);
        let at = if whole { at } else { self.previous(at) };
        at.max(self.origin())
    }

    /// Range of the line at `at`, without its line ending.
    pub fn line_at(&self, at: usize) -> Range<usize> {
        let start = self.text[..at].rfind('\n').map_or(self.origin(), |i| i + 1);
        let end = self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |i| at + i);
        let end = if end > start && self.text[..end].ends_with('\r') {
            end - 1
        } else {
            end
        };
        start..end.max(start)
    }

    fn previous(&self, at: usize) -> usize {
        GraphemeCursor::new(at, self.text.len(), true)
            .prev_boundary(&self.text, 0)
            .ok()
            .flatten()
            .unwrap_or(0)
    }

    fn next(&self, at: usize) -> usize {
        GraphemeCursor::new(at, self.text.len(), true)
            .next_boundary(&self.text, 0)
            .ok()
            .flatten()
            .unwrap_or(self.text.len())
    }

    fn word_left(&self, at: usize) -> usize {
        self.text[..at]
            .unicode_word_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn word_right(&self, at: usize) -> usize {
        self.text[at..]
            .unicode_word_indices()
            .next()
            .map_or(self.text.len(), |(i, word)| at + i + word.len())
    }

    fn target(&self, motion: Motion) -> usize {
        match motion {
            Motion::Left => self.previous(self.cursor),
            Motion::Right => self.next(self.cursor),
            Motion::WordLeft => self.word_left(self.cursor),
            Motion::WordRight => self.word_right(self.cursor),
            Motion::Start => 0,
            Motion::End => self.text.len(),
        }
    }

    pub fn step(&mut self, motion: Motion, select: bool) {
        let selection = self.selection();
        let to = match motion {
            // Without Shift, an arrow leaves the selection by the side it points to.
            Motion::Left if !select && !selection.is_empty() => selection.start,
            Motion::Right if !select && !selection.is_empty() => selection.end,
            _ => self.target(motion),
        };
        self.move_to(to, select);
    }

    pub fn move_to(&mut self, at: usize, select: bool) {
        self.cursor = self.valid(at);
        if !select {
            self.anchor = self.cursor;
        }
        self.sealed = true;
    }

    pub fn select(&mut self, range: Range<usize>) {
        self.anchor = self.valid(range.start);
        self.cursor = self.valid(range.end);
        self.sealed = true;
    }

    pub fn select_all(&mut self) {
        self.select(0..self.text.len());
    }

    pub fn select_word(&mut self, at: usize) {
        let line = self.line_at(self.valid(at));
        let word = self.text[line.clone()]
            .split_word_bound_indices()
            .map(|(i, word)| line.start + i..line.start + i + word.len())
            .find(|word| at < word.end)
            .unwrap_or(line.end..line.end);
        self.select(word);
    }

    pub fn select_line(&mut self, at: usize) {
        let line = self.line_at(self.valid(at));
        self.select(line.start..self.next(line.end));
    }

    /// Replace `range`, leaving the cursor after what came in.
    fn replace(&mut self, range: Range<usize>, with: &str, typed: bool) {
        let end = range.start + with.len();
        self.replace_with_cursor(range, with, typed, (end, end));
    }

    fn replace_with_cursor(
        &mut self,
        range: Range<usize>,
        with: &str,
        typed: bool,
        after: (usize, usize),
    ) {
        if self.text[range.clone()] == *with {
            (self.cursor, self.anchor) = after;
            return;
        }
        let step = Step {
            at: range.start,
            removed: self.text[range.clone()].to_string(),
            inserted: with.to_string(),
            before: (self.cursor, self.anchor),
            after,
            typed,
        };
        self.text.replace_range(range, with);
        (self.cursor, self.anchor) = after;
        self.revision += 1;
        self.push(step);
    }

    fn push(&mut self, step: Step) {
        self.redo.clear();
        let sealed = std::mem::take(&mut self.sealed);
        if let Some(last) = self.undo.last_mut().filter(|_| !sealed) {
            if join(last, &step) {
                return;
            }
        }
        self.undo.push(step);
        let size = |s: &Step| s.removed.len() + s.inserted.len();
        let mut bytes: usize = self.undo.iter().map(size).sum();
        while self.undo.len() > 1 && (self.undo.len() > MAX_STEPS || bytes > MAX_BYTES) {
            bytes -= size(&self.undo.remove(0));
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else {
            return false;
        };
        self.text
            .replace_range(step.at..step.at + step.inserted.len(), &step.removed);
        (self.cursor, self.anchor) = step.before;
        self.revision += 1;
        self.sealed = true;
        self.redo.push(step);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        self.text
            .replace_range(step.at..step.at + step.removed.len(), &step.inserted);
        (self.cursor, self.anchor) = step.after;
        self.revision += 1;
        self.sealed = true;
        self.undo.push(step);
        true
    }

    fn own_newlines(&self, text: &str) -> String {
        let plain = text.replace("\r\n", "\n").replace('\r', "\n");
        if self.newline == "\n" {
            plain
        } else {
            plain.replace('\n', self.newline)
        }
    }

    /// Typed text, over the selection if there is one.
    pub fn insert(&mut self, text: &str) {
        let typed = text.chars().nth(1).is_none();
        let text = self.own_newlines(text);
        self.replace(self.selection(), &text, typed);
    }

    /// Text from the clipboard. A URL over a selection becomes a Markdown link.
    pub fn paste(&mut self, clipboard: &str) {
        let link = crate::markdown_paste::link_for_paste(self.selected_text(), clipboard);
        let text = self.own_newlines(link.as_deref().unwrap_or(clipboard));
        self.sealed = true;
        self.replace(self.selection(), &text, false);
        self.sealed = true;
    }

    pub fn backspace(&mut self, word: bool) {
        let mut range = self.selection();
        if range.is_empty() {
            let line = self.line_at(self.cursor);
            let prefix = list_prefix(&self.text[line.clone()]);
            range.start = match prefix {
                // Right after the marker, the whole marker goes and the indentation stays.
                Some(prefix) if self.cursor == line.start + prefix.len && !word => {
                    line.start + prefix.indent
                }
                _ if word => self
                    .word_left(self.cursor)
                    .max(if self.cursor > line.start {
                        line.start
                    } else {
                        0
                    }),
                _ => self.previous(self.cursor),
            };
            range.start = self.valid(range.start);
        }
        self.replace(range, "", true);
    }

    pub fn delete(&mut self, word: bool) {
        let mut range = self.selection();
        if range.is_empty() {
            range.end = if word {
                self.word_right(self.cursor)
            } else {
                self.next(self.cursor)
            };
        }
        self.replace(range, "", true);
    }

    /// Enter: goes on with the list or quote of the line. On an item with no text, ends it.
    pub fn enter(&mut self) {
        let selection = self.selection();
        let line = self.line_at(selection.start);
        let source = &self.text[line.clone()];
        let continued = list_prefix(source)
            .filter(|p| selection.start >= line.start + p.len)
            .map(|p| (p.len, p.next.clone()));
        self.sealed = true;
        match continued {
            Some((len, _)) if source[len..].trim().is_empty() && selection.is_empty() => {
                self.replace(line, "", false);
            }
            Some((_, next)) => {
                let text = format!("{}{next}", self.newline);
                self.replace(selection, &text, false);
            }
            None => {
                let text = self.newline.to_string();
                self.replace(selection, &text, false);
            }
        }
    }

    /// Tab: one more level for the list items of the selection; elsewhere, a tab.
    pub fn indent(&mut self) {
        let selection = self.selection();
        let line = self.line_at(selection.start);
        if selection.is_empty() && list_prefix(&self.text[line]).is_none() {
            self.insert("\t");
        } else {
            self.edit_lines(|line| Some(format!("\t{line}")));
        }
    }

    pub fn outdent(&mut self) {
        self.edit_lines(|line| {
            if let Some(rest) = line.strip_prefix('\t') {
                return Some(rest.to_string());
            }
            let spaces = line.bytes().take(4).take_while(|b| *b == b' ').count();
            (spaces > 0).then(|| line[spaces..].to_string())
        });
    }

    /// Rewrite the lines touched by the selection, in one step.
    fn edit_lines(&mut self, edit: impl Fn(&str) -> Option<String>) {
        let selection = self.selection();
        let block = self.line_at(selection.start).start..self.line_at(selection.end).end;
        let mut out = String::new();
        let mut moved = [selection.start, selection.end];
        for piece in self.text[block.clone()].split_inclusive('\n') {
            let at = block.start + out.len();
            let line = piece.trim_end_matches(['\r', '\n']);
            let new = edit(line);
            let grown = new
                .as_ref()
                .map_or(0, |new| new.len() as isize - line.len() as isize);
            // Both `at` and `place` already count what the lines above gained or lost.
            for place in moved.iter_mut().filter(|place| **place >= at) {
                *place = place.saturating_add_signed(grown).max(at);
            }
            out.push_str(new.as_deref().unwrap_or(line));
            out.push_str(&piece[line.len()..]);
        }
        let after = if self.cursor < self.anchor {
            (moved[0], moved[1])
        } else {
            (moved[1], moved[0])
        };
        self.sealed = true;
        self.replace_with_cursor(block, &out, false, after);
    }

    /// Check or uncheck the task on the line at `at`. The cursor stays where it is.
    pub fn toggle_task(&mut self, at: usize) {
        let line = self.line_at(self.valid(at));
        let Some(mark) = list_prefix(&self.text[line.clone()]).and_then(|p| p.task) else {
            return;
        };
        let at = line.start + mark;
        let Some(old) = self.text[at..].chars().next() else {
            return;
        };
        let new = if old == ' ' { "x" } else { " " };
        let shift = |place: usize| {
            if place > at {
                place + new.len() - old.len_utf8()
            } else {
                place
            }
        };
        let after = (shift(self.cursor), shift(self.anchor));
        self.sealed = true;
        self.replace_with_cursor(at..at + old.len_utf8(), new, false, after);
        self.sealed = true;
    }

    /// Swap the text for `new`, touching only the part that differs, so the cursor stays on the
    /// same words. With `keep_undo`, `Ctrl+Z` brings the previous text back.
    pub fn set_text(&mut self, new: &str, keep_undo: bool) {
        let old = &self.text;
        let mut start = old
            .bytes()
            .zip(new.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
            start -= 1;
        }
        let mut tail = old[start..]
            .bytes()
            .rev()
            .zip(new[start..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        while !old.is_char_boundary(old.len() - tail) || !new.is_char_boundary(new.len() - tail) {
            tail -= 1;
        }
        let range = start..old.len() - tail;
        let with = &new[start..new.len() - tail];
        let map = |place: usize| {
            if place <= range.start {
                place
            } else if place >= range.end {
                place - range.end + range.start + with.len()
            } else {
                range.start + with.len().min(place - range.start)
            }
        };
        let after = (map(self.cursor), map(self.anchor));
        self.sealed = true;
        self.replace_with_cursor(range, with, false, after);
        self.sealed = true;
        self.cursor = self.valid(self.cursor);
        self.anchor = self.valid(self.anchor);
        if let Some(step) = self.undo.last_mut() {
            step.after = (self.cursor, self.anchor);
        }
        if !keep_undo {
            self.undo.clear();
            self.redo.clear();
        }
    }
}

/// Joins `next` to `last` when it goes on with the same word being typed or erased.
fn join(last: &mut Step, next: &Step) -> bool {
    if !last.typed || !next.typed {
        return false;
    }
    if next.removed.is_empty() && !last.inserted.is_empty() {
        let new_word = last.inserted.ends_with(char::is_whitespace)
            && !next.inserted.starts_with(char::is_whitespace);
        if new_word || next.at != last.at + last.inserted.len() {
            return false;
        }
        last.inserted.push_str(&next.inserted);
    } else if next.inserted.is_empty()
        && last.inserted.is_empty()
        && !next.removed.contains('\n')
        && !last.removed.contains('\n')
    {
        if next.at + next.removed.len() == last.at {
            last.removed.insert_str(0, &next.removed);
            last.at = next.at;
        } else if next.at == last.at {
            last.removed.push_str(&next.removed);
        } else {
            return false;
        }
    } else {
        return false;
    }
    last.after = next.after;
    true
}

/// Start of a list item or quote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListPrefix {
    /// Bytes of indentation.
    pub indent: usize,
    /// Bytes up to the text of the item.
    pub len: usize,
    /// Number of an ordered item, as written.
    pub number: Option<Range<usize>>,
    /// Where the character between the brackets of a task is.
    pub task: Option<usize>,
    /// What starts the next item.
    pub next: String,
}

pub fn list_prefix(line: &str) -> Option<ListPrefix> {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = &line[indent..];
    if rest.starts_with('>') {
        let mut len = 0;
        while rest[len..].starts_with('>') {
            len += 1;
            if rest[len..].starts_with(' ') {
                len += 1;
            }
        }
        return Some(ListPrefix {
            indent,
            len: indent + len,
            number: None,
            task: None,
            next: line[..indent + len].to_string(),
        });
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (marker, number, next) = match rest.as_bytes().get(digits)? {
        b'-' | b'*' | b'+' if digits == 0 => (1, None, rest[..1].to_string()),
        b'.' | b')' if (1..=9).contains(&digits) => {
            let value: u64 = rest[..digits].parse().ok()?;
            (
                digits + 1,
                Some(indent..indent + digits + 1),
                format!("{}{}", value + 1, &rest[digits..=digits]),
            )
        }
        _ => return None,
    };
    let space = rest[marker..].chars().next()?;
    if space != ' ' && space != '\t' {
        return None;
    }
    let mut len = indent + marker + 1;
    let mut next = format!("{}{next} ", &line[..indent]);
    let mut task = None;
    let mut inner = line[len..].chars();
    if inner.next() == Some('[') {
        if let Some(mark) = inner.next().filter(|c| !matches!(c, '[' | ']')) {
            let closed = inner.next() == Some(']');
            if closed && matches!(inner.next(), Some(' ' | '\t')) {
                task = Some(len + 1);
                len += 3 + mark.len_utf8();
                next.push_str("[ ] ");
            }
        }
    }
    Some(ListPrefix {
        indent,
        len,
        number,
        task,
        next,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` marks the cursor; a second one, the anchor.
    fn at(text: &str) -> Buffer {
        let cursor = text.find('|').expect("cursor");
        let rest = text.replacen('|', "", 1);
        let anchor = rest.find('|');
        let mut buffer = Buffer::new(rest.replacen('|', "", 1));
        buffer.select(anchor.unwrap_or(cursor)..cursor);
        buffer
    }

    fn shown(buffer: &Buffer) -> String {
        let mut text = buffer.text().to_string();
        let selection = buffer.selection();
        text.insert(selection.end, '|');
        if !selection.is_empty() {
            text.insert(selection.start, '|');
        }
        text
    }

    #[test]
    fn only_the_edited_bytes_change() {
        let file = "\u{feff}# Título\r\n\r\num  \r\ndois\nmisto\r\n\r\n\r\n";
        let mut buffer = Buffer::new(file.to_string());
        assert_eq!(buffer.text(), file);
        let place = file.find("dois").unwrap();
        buffer.move_to(place, false);
        buffer.insert("e ");
        assert_eq!(buffer.text(), file.replacen("dois", "e dois", 1));
        assert!(buffer.undo());
        assert_eq!(buffer.text(), file);
        assert!(!buffer.undo());
        assert!(buffer.redo());
        buffer.backspace(false);
        buffer.backspace(false);
        assert_eq!(buffer.text(), file);
    }

    #[test]
    fn new_lines_use_the_ending_of_the_file() {
        let mut buffer = Buffer::new("a\r\nb".to_string());
        buffer.move_to(1, false);
        buffer.enter();
        buffer.paste("x\ny");
        assert_eq!(buffer.text(), "a\r\nx\r\ny\r\nb");
    }

    #[test]
    fn the_cursor_never_stops_inside_a_character_or_a_line_break() {
        let mut buffer = Buffer::new("é👩‍👩‍👧\r\nz".to_string());
        let end = buffer.text().len();
        let mut places = vec![buffer.cursor()];
        while buffer.cursor() < end {
            buffer.step(Motion::Right, false);
            places.push(buffer.cursor());
        }
        assert_eq!(places.len(), 5);
        for at in 0..=end {
            buffer.move_to(at, false);
            assert!(places.contains(&buffer.cursor()), "{at}");
        }
        while buffer.cursor() > 0 {
            buffer.step(Motion::Left, false);
            assert!(places.contains(&buffer.cursor()));
        }
    }

    #[test]
    fn the_byte_order_mark_is_never_edited() {
        let mut buffer = Buffer::new("\u{feff}ab".to_string());
        buffer.step(Motion::Start, false);
        buffer.backspace(false);
        buffer.select_all();
        buffer.insert("c");
        assert_eq!(buffer.text(), "\u{feff}c");
    }

    #[test]
    fn undo_goes_back_one_word_at_a_time() {
        let mut buffer = Buffer::new(String::new());
        for c in ["u", "m", " ", "d", "o", "i", "s"] {
            buffer.insert(c);
        }
        buffer.undo();
        assert_eq!(buffer.text(), "um ");
        buffer.undo();
        assert_eq!(buffer.text(), "");
        buffer.redo();
        buffer.redo();
        assert_eq!(shown(&buffer), "um dois|");
        buffer.backspace(false);
        buffer.backspace(false);
        buffer.undo();
        assert_eq!(buffer.text(), "um dois");
    }

    #[test]
    fn moving_the_cursor_starts_a_new_undo_step() {
        let mut buffer = Buffer::new(String::new());
        buffer.insert("a");
        buffer.step(Motion::Left, false);
        buffer.step(Motion::Right, false);
        buffer.insert("b");
        buffer.undo();
        assert_eq!(buffer.text(), "a");
    }

    #[test]
    fn enter_goes_on_with_the_list_and_ends_it_on_an_empty_item() {
        for (before, after) in [
            ("- um|", "- um\n- |"),
            ("\t- um|", "\t- um\n\t- |"),
            ("- [x] feito|", "- [x] feito\n- [ ] |"),
            ("9. nove|", "9. nove\n10. |"),
            ("2) dois|", "2) dois\n3) |"),
            ("> citado|", "> citado\n> |"),
            ("- um |dois", "- um \n- |dois"),
            ("- um\n- |", "- um\n|"),
            ("- [ ] |\nfim", "|\nfim"),
            ("texto|", "texto\n|"),
            ("|- um", "\n|- um"),
            ("-sem espaço|", "-sem espaço\n|"),
        ] {
            let mut buffer = at(before);
            buffer.enter();
            assert_eq!(shown(&buffer), after, "{before}");
        }
    }

    #[test]
    fn backspace_right_after_a_marker_removes_the_marker() {
        for (before, after) in [
            ("- [ ] |um", "|um"),
            ("  - |um", "  |um"),
            ("1. |um", "|um"),
            ("- u|m", "- |m"),
            ("um\n|dois", "um|dois"),
        ] {
            let mut buffer = at(before);
            buffer.backspace(false);
            assert_eq!(shown(&buffer), after, "{before}");
        }
    }

    #[test]
    fn deleting_words_stops_at_the_line() {
        let mut buffer = at("um dois três|");
        buffer.backspace(true);
        assert_eq!(shown(&buffer), "um dois |");
        let mut buffer = at("um\n...|");
        buffer.backspace(true);
        assert_eq!(shown(&buffer), "um\n|");
        let mut buffer = at("|um dois");
        buffer.delete(true);
        assert_eq!(shown(&buffer), "| dois");
    }

    #[test]
    fn tab_indents_items_and_shift_tab_takes_it_back() {
        let mut buffer = at("- um|");
        buffer.indent();
        assert_eq!(shown(&buffer), "\t- um|");
        buffer.outdent();
        assert_eq!(shown(&buffer), "- um|");
        let mut buffer = at("a|b");
        buffer.indent();
        assert_eq!(shown(&buffer), "a\t|b");

        let mut buffer = at("x\n- u|m\n- do|is\ny");
        buffer.indent();
        assert_eq!(shown(&buffer), "x\n\t- u|m\n\t- do|is\ny");
        buffer.outdent();
        assert_eq!(shown(&buffer), "x\n- u|m\n- do|is\ny");
        buffer.outdent();
        assert_eq!(shown(&buffer), "x\n- u|m\n- do|is\ny");
        buffer.undo();
        buffer.undo();
        assert_eq!(buffer.text(), "x\n- um\n- dois\ny");
    }

    #[test]
    fn a_task_is_checked_without_moving_the_cursor() {
        let mut buffer = at("- [ ] um\ndois|");
        buffer.toggle_task(3);
        assert_eq!(shown(&buffer), "- [x] um\ndois|");
        buffer.toggle_task(0);
        assert_eq!(shown(&buffer), "- [ ] um\ndois|");
        buffer.toggle_task(buffer.text().len());
        assert_eq!(shown(&buffer), "- [ ] um\ndois|");
    }

    #[test]
    fn new_text_keeps_the_cursor_on_the_same_words() {
        let mut buffer = at("um\ndois\ntr|ês\n");
        buffer.set_text("zero\num\ndois e meio\ntrês\n", true);
        assert_eq!(shown(&buffer), "zero\num\ndois e meio\ntr|ês\n");
        buffer.undo();
        assert_eq!(shown(&buffer), "um\ndois\ntr|ês\n");
        buffer.set_text("é", false);
        assert_eq!(buffer.text(), "é");
        assert!(!buffer.undo());
        // Characters that share bytes are not cut in half.
        buffer.set_text("è", false);
        assert_eq!(buffer.text(), "è");
    }

    #[test]
    fn a_url_over_a_selection_becomes_a_link() {
        let mut buffer = at("veja |isto|");
        buffer.paste("https://example.com/a");
        assert_eq!(buffer.text(), "veja [isto](https://example.com/a)");
        buffer.undo();
        assert_eq!(buffer.text(), "veja isto");
    }

    #[test]
    fn double_and_triple_clicks_select_the_word_and_the_line() {
        let mut buffer = Buffer::new("um dois\ntrês".to_string());
        buffer.select_word(4);
        assert_eq!(buffer.selected_text(), "dois");
        buffer.select_line(4);
        assert_eq!(buffer.selected_text(), "um dois\n");
        buffer.select_word(7);
        assert_eq!(buffer.selected_text(), "");
    }

    /// Random edits, with undo all the way back and redo all the way forward.
    #[test]
    fn any_sequence_of_edits_can_be_undone() {
        let start = "\u{feff}# Ação\r\n- [ ] um 👩‍👩‍👧\n\n> dois\r\n\tfim";
        let mut seed = 7u64;
        let mut random = move |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for _ in 0..60 {
            let mut buffer = Buffer::new(start.to_string());
            for _ in 0..80 {
                let len = buffer.text().len() + 1;
                match random(14) {
                    0 => buffer.insert("ã"),
                    1 => buffer.insert("a"),
                    2 => buffer.enter(),
                    3 => buffer.backspace(false),
                    4 => buffer.backspace(true),
                    5 => buffer.delete(false),
                    6 => buffer.delete(true),
                    7 => buffer.indent(),
                    8 => buffer.outdent(),
                    9 => buffer.toggle_task(random(len)),
                    10 => buffer.paste("x\ny 👍\r\n"),
                    11 => buffer.move_to(random(len), random(2) == 0),
                    12 => buffer.step(Motion::WordLeft, random(2) == 0),
                    _ => {
                        let new = buffer.text().replacen('a', "bé", 1);
                        buffer.set_text(&new, true);
                    }
                }
                assert!(buffer.text().starts_with('\u{feff}'));
                assert_eq!(buffer.valid(buffer.cursor), buffer.cursor);
                assert_eq!(buffer.valid(buffer.anchor), buffer.anchor);
            }
            let end = buffer.text().to_string();
            while buffer.undo() {}
            assert_eq!(buffer.text(), start);
            while buffer.redo() {}
            assert_eq!(buffer.text(), end);
        }
    }
}
