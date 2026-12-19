import assert from "node:assert/strict";
import test from "node:test";

import { TerminalScreen, charWidth } from "../term.js";

const screen = (text, size = { cols: 40, rows: 6 }) => {
  const term = new TerminalScreen(size);
  term.feed(text);
  return term;
};

test("plain lines and CRLF read back as text", () => {
  assert.equal(screen("hello\r\nworld\r\n").text(), "hello\nworld");
});

test("cursor-forward is a gap, not nothing", () => {
  // Claude Code draws the spaces of a reply as cursor-forward.
  assert.equal(screen("Oi!\x1b[1CEm\x1b[1Cque\x1b[1Cposso").text(), "Oi! Em que posso");
});

test("charset and other escapes leave no stray bytes", () => {
  const term = screen("\x1b(B\x1b)0\x1b[?2004h\x1b]0;título\x07\x1b[38;2;1;2;3mok\x1b[0m\x1bP+q\x1b\\");
  assert.equal(term.text(), "ok");
});

test("a spinner redrawn in place shows only its last frame", () => {
  let out = "> oi\r\n";
  for (const frame of ["✻ Juliening…", "✶ Juliening…", "✳ Thinking…"]) {
    out += `\r\x1b[2K${frame}`;
  }
  assert.equal(screen(out).text(), "> oi\n✳ Thinking…");
});

test("an Ink-style redraw moves up, erases and rewrites the block", () => {
  const first = "✻ Baking…\r\n> \r\n";
  const redraw = "\x1b[2K\x1b[1A\x1b[2K\x1b[1A\x1b[2K\x1b[G● Oi! Em que posso ajudar?\r\n\r\n✻ Baked for 1s\r\n> \r\n";
  assert.equal(screen(first + redraw).text(), "● Oi! Em que posso ajudar?\n\n✻ Baked for 1s\n>");
});

test("long lines wrap at the desktop width and wrap is deferred at the edge", () => {
  const term = screen("\x1b[8;4;10t0123456789\r\nabc");
  assert.equal(term.text(), "0123456789\nabc");
  assert.equal(screen("\x1b[8;4;10t0123456789xy").text(), "0123456789\nxy");
});

test("the size report resizes the grid", () => {
  const term = new TerminalScreen({ cols: 80, rows: 24 });
  term.feed("\x1b[8;30;120t");
  assert.equal(term.cols, 120);
  assert.equal(term.rows, 30);
  term.feed("x".repeat(121));
  assert.equal(term.text(), `${"x".repeat(120)}\nx`);
});

test("shrinking rows keeps the cursor line and moves older lines to the scrollback", () => {
  const term = screen("a\r\nb\r\nc\r\nd\r\ne", { cols: 10, rows: 5 });
  term.feed("\x1b[8;2;10t");
  assert.equal(term.text(), "a\nb\nc\nd\ne");
  term.feed("\r\x1b[2Kz");
  assert.equal(term.text(), "a\nb\nc\nd\nz");
});

test("lines scrolled off the top stay readable, up to the scrollback limit", () => {
  const term = new TerminalScreen({ cols: 10, rows: 2, scrollback: 3 });
  term.feed("1\r\n2\r\n3\r\n4\r\n5\r\n6");
  assert.equal(term.text(), "2\n3\n4\n5\n6");
});

test("absolute positioning and erase below", () => {
  const term = screen("linha 1\r\nlinha 2\r\nlinha 3\x1b[2;1H\x1b[J\x1b[1;7Hx");
  assert.equal(term.text(), "linha x");
});

test("the alternate screen shows on its own and the main screen comes back", () => {
  const term = screen("shell$ vim\r\n");
  term.feed("\x1b[?1049h\x1b[H\x1b[2Jeditor");
  assert.equal(term.text(), "editor");
  term.feed("\x1b[?1049l");
  assert.equal(term.text(), "shell$ vim");
});

test("wide characters take two cells", () => {
  assert.equal(charWidth("日".codePointAt(0)), 2);
  assert.equal(charWidth("🙂".codePointAt(0)), 2);
  assert.equal(charWidth("✻".codePointAt(0)), 1);
  assert.equal(charWidth(0x301), 0);
  const term = screen("\x1b[8;3;4t日本x");
  assert.equal(term.text(), "日本\nx");
  assert.equal(screen("ab日\x1b[3G\x1b[Kc").text(), "abc");
});

test("insert, delete and erase characters edit in place", () => {
  assert.equal(screen("abcdef\x1b[3G\x1b[2P").text(), "abef");
  assert.equal(screen("abcdef\x1b[3G\x1b[2@").text(), "ab  cdef");
  assert.equal(screen("abcdef\x1b[3G\x1b[2X").text(), "ab  ef");
});

test("scroll regions keep lines outside them", () => {
  const term = screen("top\r\n1\r\n2\r\n3\r\nbottom", { cols: 10, rows: 5 });
  term.feed("\x1b[2;4r\x1b[4;1H\nnew");
  assert.equal(term.text(), "top\n2\n3\nnew\nbottom");
});

test("escapes split across chunks still parse", () => {
  const term = new TerminalScreen({ cols: 20, rows: 4 });
  for (const part of ["ab\x1b", "[", "1C", "c\x1b]0;t", "itle\x07d"]) term.feed(part);
  assert.equal(term.text(), "ab cd");
});

test("blank runs collapse to one line", () => {
  assert.equal(screen("a\r\n\r\n\r\n\r\nb").text(), "a\n\nb");
});

test("clearing the scrollback keeps the screen in step", () => {
  const term = new TerminalScreen({ cols: 10, rows: 2 });
  term.feed("1\r\n2\r\n3");
  term.clearHistory();
  term.feed("\x1b[1A\r\x1b[2Kx");
  assert.equal(term.text(), "x\n3");
});
