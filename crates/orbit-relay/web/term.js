// Small terminal emulator for the phone (no DOM access, covered by tests/term.test.mjs).
//
// The desktop streams raw PTY bytes. Agent TUIs such as Claude Code redraw in place with
// cursor moves, erase-line and cursor-forward used as spaces, so the stream only reads right
// once it is laid out on a grid as wide as the desktop terminal. The desktop says that width
// with xterm's size report (CSI 8 ; rows ; cols t) and sends the current screen first.
// Colors and text styles (ANSI 16, 256-color, 24-bit TrueColor, SGR flags) are tracked per cell
// in a parallel interned style table so the phone renders TUI output in full color via `html()`.

const TAB = 8;

const SGR_BOLD = 1;
const SGR_DIM = 2;
const SGR_ITALIC = 4;
const SGR_UNDERLINE = 8;
const SGR_INVERSE = 16;
const SGR_HIDDEN = 32;
const SGR_STRIKE = 64;

const DEFAULT_STYLE = Object.freeze({ fg: null, bg: null, flags: 0 });
const CUBE_LEVELS = [0, 95, 135, 175, 215, 255];

function clampByte(n) {
  const v = Number(n);
  if (!Number.isFinite(v)) return 0;
  return Math.max(0, Math.min(255, Math.round(v)));
}

function rgbToHex(r, g, b) {
  const toHex = (v) => clampByte(v).toString(16).padStart(2, "0");
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

function color256(index) {
  const n = Math.max(0, Math.min(255, index | 0));
  if (n < 16) return { t: "ansi", v: n };
  if (n < 232) {
    const c = n - 16;
    const r = CUBE_LEVELS[Math.floor(c / 36)];
    const g = CUBE_LEVELS[Math.floor((c % 36) / 6)];
    const b = CUBE_LEVELS[c % 6];
    return { t: "hex", v: rgbToHex(r, g, b) };
  }
  const gray = 8 + (n - 232) * 10;
  return { t: "hex", v: rgbToHex(gray, gray, gray) };
}

function colorKey(color) {
  return color ? `${color.t}:${color.v}` : "";
}

function colorCss(color) {
  if (!color) return "";
  return color.t === "ansi" ? `var(--ansi-${color.v})` : color.v;
}

function escapeHtml(text) {
  return String(text).replace(/[&<>"']/g, (ch) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  })[ch]);
}

function parseSgrTokens(raw) {
  if (!raw) return [[0]];
  return raw.split(";").map((group) => {
    if (!group) return [0];
    return group.split(":").map((part) => {
      if (part === "") return null;
      const value = parseInt(part, 10);
      return Number.isFinite(value) ? value : 0;
    });
  });
}

/**
 * Streaming decoder for the terminal bytes. Invalid bytes (a binary file shown with `cat`)
 * become U+FFFD like in any terminal: refusing them would stop the output for good.
 */
export function outputDecoder() {
  return new TextDecoder("utf-8");
}

const ZERO_WIDTH = [
  [0x0300, 0x036f], [0x0483, 0x0489], [0x0591, 0x05bd], [0x0610, 0x061a], [0x064b, 0x065f],
  [0x0e31, 0x0e31], [0x0e34, 0x0e3a], [0x0e47, 0x0e4e], [0x1ab0, 0x1aff], [0x1dc0, 0x1dff],
  [0x200b, 0x200f], [0x2028, 0x202e], [0x2060, 0x2064], [0x20d0, 0x20ff], [0xfe00, 0xfe0f],
  [0xfe20, 0xfe2f], [0xfeff, 0xfeff], [0xe0100, 0xe01ef],
];

const WIDE = [
  [0x1100, 0x115f], [0x231a, 0x231b], [0x2329, 0x232a], [0x23e9, 0x23ec], [0x23f0, 0x23f0],
  [0x23f3, 0x23f3], [0x25fd, 0x25fe], [0x2614, 0x2615], [0x2648, 0x2653], [0x267f, 0x267f],
  [0x2693, 0x2693], [0x26a1, 0x26a1], [0x26aa, 0x26ab], [0x26bd, 0x26be], [0x26c4, 0x26c5],
  [0x26ce, 0x26ce], [0x26d4, 0x26d4], [0x26ea, 0x26ea], [0x26f2, 0x26f3], [0x26f5, 0x26f5],
  [0x26fa, 0x26fa], [0x26fd, 0x26fd], [0x2705, 0x2705], [0x270a, 0x270b], [0x2728, 0x2728],
  [0x274c, 0x274c], [0x274e, 0x274e], [0x2753, 0x2755], [0x2757, 0x2757], [0x2795, 0x2797],
  [0x27b0, 0x27b0], [0x27bf, 0x27bf], [0x2b1b, 0x2b1c], [0x2b50, 0x2b50], [0x2b55, 0x2b55],
  [0x2e80, 0x303e], [0x3041, 0x33ff], [0x3400, 0x4dbf], [0x4e00, 0x9fff], [0xa000, 0xa4cf],
  [0xa960, 0xa97f], [0xac00, 0xd7a3], [0xf900, 0xfaff], [0xfe10, 0xfe19], [0xfe30, 0xfe6f],
  [0xff00, 0xff60], [0xffe0, 0xffe6], [0x16fe0, 0x16fe4], [0x17000, 0x18cff], [0x1b000, 0x1b2ff],
  [0x1f004, 0x1f004], [0x1f0cf, 0x1f0cf], [0x1f18e, 0x1f18e], [0x1f191, 0x1f19a],
  [0x1f200, 0x1f251], [0x1f300, 0x1f320], [0x1f32d, 0x1f335], [0x1f337, 0x1f37c],
  [0x1f37e, 0x1f393], [0x1f3a0, 0x1f3ca], [0x1f3cf, 0x1f3d3], [0x1f3e0, 0x1f3f0],
  [0x1f3f4, 0x1f3f4], [0x1f3f8, 0x1f43e], [0x1f440, 0x1f440], [0x1f442, 0x1f4fc],
  [0x1f4ff, 0x1f53d], [0x1f54b, 0x1f54e], [0x1f550, 0x1f567], [0x1f57a, 0x1f57a],
  [0x1f595, 0x1f596], [0x1f5a4, 0x1f5a4], [0x1f5fb, 0x1f64f], [0x1f680, 0x1f6c5],
  [0x1f6cc, 0x1f6cc], [0x1f6d0, 0x1f6d2], [0x1f6d5, 0x1f6d7], [0x1f6eb, 0x1f6ec],
  [0x1f6f4, 0x1f6fc], [0x1f7e0, 0x1f7eb], [0x1f90c, 0x1f93a], [0x1f93c, 0x1f945],
  [0x1f947, 0x1f9ff], [0x1fa70, 0x1faff], [0x20000, 0x2fffd], [0x30000, 0x3fffd],
];

function inRanges(cp, ranges) {
  let lo = 0;
  let hi = ranges.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (cp < ranges[mid][0]) hi = mid - 1;
    else if (cp > ranges[mid][1]) lo = mid + 1;
    else return true;
  }
  return false;
}

// Columns a code point takes on the terminal grid: 0, 1 or 2.
export function charWidth(cp) {
  if (cp === 0x200d || inRanges(cp, ZERO_WIDTH)) return 0;
  return inRanges(cp, WIDE) ? 2 : 1;
}

const blankRow = (cols) => Array(cols).fill(" ");
const blankStyleRow = (cols) => Array(cols).fill(0);

// A cell holds its text (" " when blank) or null for the right half of a wide character.
function rowText(row) {
  return row.filter((cell) => cell !== null).join("").replace(/ +$/, "");
}

export class TerminalScreen {
  constructor({ cols = 80, rows = 24, scrollback = 3000 } = {}) {
    this.scrollback = scrollback;
    this.cols = Math.max(1, cols);
    this.rows = Math.max(1, rows);
    this.history = [];
    this.historyStyles = [];
    this.styles = [DEFAULT_STYLE];
    this.styleMap = new Map([["||0", 0]]);
    this.parser = { state: "ground", params: "", prefix: "", inter: "" };
    this.resetScreen();
  }

  resetScreen() {
    this.main = this.makeGrid();
    this.mainStyles = this.makeStyleGrid();
    this.alt = this.makeGrid();
    this.altStyles = this.makeStyleGrid();
    this.grid = this.main;
    this.styleGrid = this.mainStyles;
    this.altActive = false;
    this.x = 0;
    this.y = 0;
    this.pendingWrap = false;
    this.autowrap = true;
    this.cursorVisible = true;
    this.top = 0;
    this.bottom = this.rows - 1;
    this.saved = null;
    this.savedMain = null;
    this.last = null;
    this.pen = { fg: null, bg: null, flags: 0 };
    this.penId = 0;
  }

  makeGrid() {
    return Array.from({ length: this.rows }, () => blankRow(this.cols));
  }

  makeStyleGrid() {
    return Array.from({ length: this.rows }, () => blankStyleRow(this.cols));
  }

  internStyle(style) {
    const key = `${colorKey(style.fg)}|${colorKey(style.bg)}|${style.flags}`;
    const existing = this.styleMap.get(key);
    if (existing !== undefined) return existing;
    const id = this.styles.length;
    const entry = {
      fg: style.fg ? { ...style.fg } : null,
      bg: style.bg ? { ...style.bg } : null,
      flags: style.flags,
    };
    this.styles.push(entry);
    this.styleMap.set(key, id);
    return id;
  }

  hasVisibleBg(styleId) {
    if (!styleId) return false;
    const style = this.styles[styleId];
    return Boolean(style && (style.bg || (style.flags & SGR_INVERSE)));
  }

  rowIsBlankStyled(row, styleRow) {
    for (let x = 0; x < row.length; x += 1) {
      const cell = row[x];
      if (cell === null) continue;
      if (cell !== " " || this.hasVisibleBg(styleRow[x])) return false;
    }
    return true;
  }

  styleSpanAttrs(styleId) {
    const style = this.styles[styleId];
    if (!style) return "";
    const classes = [];
    if (style.flags & SGR_BOLD) classes.push("t-b");
    if (style.flags & SGR_DIM) classes.push("t-d");
    if (style.flags & SGR_ITALIC) classes.push("t-i");
    if (style.flags & SGR_UNDERLINE) classes.push("t-u");
    if (style.flags & SGR_STRIKE) classes.push("t-s");
    if (style.flags & SGR_HIDDEN) classes.push("t-h");
    const inv = Boolean(style.flags & SGR_INVERSE);
    const fg = inv ? (style.bg ? colorCss(style.bg) : "var(--term-bg)") : (style.fg ? colorCss(style.fg) : "");
    const bg = inv ? (style.fg ? colorCss(style.fg) : "var(--term-fg)") : (style.bg ? colorCss(style.bg) : "");
    const css = [];
    if (fg) css.push(`color:${fg}`);
    if (bg) css.push(`background:${bg}`);
    let attrs = "";
    if (classes.length) attrs += ` class="${classes.join(" ")}"`;
    if (css.length) attrs += ` style="${css.join(";")}"`;
    return attrs;
  }

  // Forgets the scrollback; the screen itself stays, so later redraws still line up.
  clearHistory() {
    this.history = [];
    this.historyStyles = [];
  }

  // Plain text of the scrollback and the screen (just the screen in full-screen apps),
  // trailing spaces and blank lines dropped, runs of blank lines kept to one.
  text() {
    const rows = this.altActive ? this.grid : [...this.history, ...this.main];
    const lines = [];
    for (const row of rows) {
      const line = rowText(row);
      if (line === "" && (lines.length === 0 || lines[lines.length - 1] === "")) continue;
      lines.push(line);
    }
    while (lines.length && lines[lines.length - 1] === "") lines.pop();
    return lines.join("\n");
  }

  // Styled HTML of the scrollback and the screen (just the screen in full-screen apps),
  // matching `text()` blank-line trimming while preserving ANSI colors and text styles.
  html() {
    const rows = this.altActive ? this.grid : [...this.history, ...this.main];
    const styleRows = this.altActive ? this.styleGrid : [...this.historyStyles, ...this.mainStyles];
    const selected = [];
    for (let i = 0; i < rows.length; i += 1) {
      const row = rows[i];
      const sRow = styleRows[i];
      const blank = this.rowIsBlankStyled(row, sRow);
      if (blank && (selected.length === 0 || selected[selected.length - 1].blank)) continue;
      selected.push({ row, sRow, blank });
    }
    while (selected.length && selected[selected.length - 1].blank) selected.pop();
    const lines = [];
    for (const { row, sRow, blank } of selected) {
      if (blank) {
        lines.push("");
        continue;
      }
      let end = row.length;
      while (end > 0) {
        const cell = row[end - 1];
        if (cell === null) {
          end -= 1;
          continue;
        }
        if (cell === " " && !this.hasVisibleBg(sRow[end - 1])) {
          end -= 1;
          continue;
        }
        break;
      }
      let line = "";
      let curStyle = -1;
      let buf = "";
      const flush = () => {
        if (!buf) return;
        const escaped = escapeHtml(buf);
        if (!curStyle) {
          line += escaped;
        } else {
          const attrs = this.styleSpanAttrs(curStyle);
          line += attrs ? `<span${attrs}>${escaped}</span>` : escaped;
        }
        buf = "";
      };
      for (let x = 0; x < end; x += 1) {
        const cell = row[x];
        if (cell === null) continue;
        const sid = sRow[x] || 0;
        if (sid !== curStyle) {
          flush();
          curStyle = sid;
        }
        buf += cell;
      }
      flush();
      lines.push(line);
    }
    return lines.join("\n");
  }

  resize(cols, rows) {
    cols = Math.max(1, Math.min(1000, cols | 0 || this.cols));
    rows = Math.max(1, Math.min(500, rows | 0 || this.rows));
    if (cols === this.cols && rows === this.rows) return;
    // Keep the cursor on screen: when rows shrink, lines above it leave first.
    const drop = rows < this.rows ? Math.max(0, this.y - rows + 1) : 0;
    const fitRow = (row) => {
      const next = row.slice(0, cols);
      if (cols < row.length && row[cols] === null) next[cols - 1] = " ";
      while (next.length < cols) next.push(" ");
      return next;
    };
    const fitStyleRow = (row) => {
      const next = row.slice(0, cols);
      while (next.length < cols) next.push(0);
      return next;
    };
    const fitGrid = (grid, sGrid, active) => {
      const removed = active ? grid.slice(0, drop) : [];
      const removedStyles = active ? sGrid.slice(0, drop) : [];
      const kept = grid.slice(removed.length, removed.length + rows).map(fitRow);
      const keptStyles = sGrid.slice(removed.length, removed.length + rows).map(fitStyleRow);
      while (kept.length < rows) {
        kept.push(blankRow(cols));
        keptStyles.push(blankStyleRow(cols));
      }
      return {
        kept,
        keptStyles,
        removed: removed.map(fitRow),
        removedStyles: removedStyles.map(fitStyleRow),
      };
    };
    const main = fitGrid(this.main, this.mainStyles, !this.altActive);
    const alt = fitGrid(this.alt, this.altStyles, this.altActive);
    this.history = this.history.map(fitRow);
    this.historyStyles = this.historyStyles.map(fitStyleRow);
    this.cols = cols;
    this.rows = rows;
    this.main = main.kept;
    this.mainStyles = main.keptStyles;
    this.alt = alt.kept;
    this.altStyles = alt.keptStyles;
    this.grid = this.altActive ? this.alt : this.main;
    this.styleGrid = this.altActive ? this.altStyles : this.mainStyles;
    this.pushHistory(main.removed, main.removedStyles);
    this.top = 0;
    this.bottom = rows - 1;
    this.x = Math.min(this.x, cols - 1);
    this.y = Math.max(0, Math.min(this.y - drop, rows - 1));
    this.pendingWrap = false;
  }

  pushHistory(rows, styleRows) {
    if (!rows.length) return;
    this.history.push(...rows);
    this.historyStyles.push(...styleRows);
    if (this.history.length > this.scrollback) {
      const excess = this.history.length - this.scrollback;
      this.history.splice(0, excess);
      this.historyStyles.splice(0, excess);
    }
  }

  feed(text) {
    for (const ch of String(text)) this.step(ch);
  }

  step(ch) {
    const p = this.parser;
    const code = ch.codePointAt(0);
    switch (p.state) {
      case "esc":
        this.escape(ch);
        return;
      case "charset":
        p.state = "ground";
        return;
      case "csi":
        if (code >= 0x30 && code <= 0x3f) {
          if (p.params === "" && "?<=>".includes(ch)) p.prefix = ch;
          else p.params += ch;
        } else if (code >= 0x20 && code <= 0x2f) {
          p.inter += ch;
        } else if (code >= 0x40 && code <= 0x7e) {
          p.state = "ground";
          this.csi(ch, p.prefix, p.params, p.inter);
        } else if (code === 0x1b) {
          p.state = "esc";
        } else if (code < 0x20) {
          this.control(ch);
        } else {
          p.state = "ground";
        }
        return;
      case "string":
        // OSC, DCS, SOS, PM and APC: skipped until BEL or ESC \.
        if (code === 0x07) p.state = "ground";
        else if (code === 0x1b) p.state = "string-esc";
        return;
      case "string-esc":
        p.state = ch === "\\" ? "ground" : "string";
        return;
      default:
        break;
    }
    if (code === 0x1b) {
      p.state = "esc";
    } else if (code < 0x20 || code === 0x7f) {
      this.control(ch);
    } else if (code >= 0x80 && code < 0xa0) {
      // C1 controls: ignored.
    } else {
      this.print(ch, code);
    }
  }

  control(ch) {
    switch (ch) {
      case "\r":
        this.x = 0;
        this.pendingWrap = false;
        break;
      case "\n":
      case "\v":
      case "\f":
        this.lineFeed();
        break;
      case "\b":
        this.x = Math.max(0, Math.min(this.x, this.cols - 1) - 1);
        this.pendingWrap = false;
        break;
      case "\t":
        // At the right edge waiting to wrap, a tab wraps (as on the desktop).
        if (this.pendingWrap) {
          this.pendingWrap = false;
          if (this.autowrap) {
            this.x = 0;
            this.lineFeed();
          }
          break;
        }
        this.x = Math.min(this.cols - 1, (Math.floor(this.x / TAB) + 1) * TAB);
        this.pendingWrap = false;
        break;
      default:
        break;
    }
  }

  escape(ch) {
    const p = this.parser;
    p.state = "ground";
    switch (ch) {
      case "[":
        Object.assign(p, { state: "csi", params: "", prefix: "", inter: "" });
        break;
      case "]":
      case "P":
      case "X":
      case "^":
      case "_":
        p.state = "string";
        break;
      case "(":
      case ")":
      case "*":
      case "+":
      case "-":
      case ".":
      case "/":
      case "#":
      case "%":
        p.state = "charset";
        break;
      case "7":
        this.saveCursor();
        break;
      case "8":
        this.restoreCursor();
        break;
      case "D":
        this.lineFeed();
        break;
      case "E":
        this.x = 0;
        this.lineFeed();
        break;
      case "M":
        this.reverseIndex();
        break;
      case "c":
        this.history = [];
        this.historyStyles = [];
        this.resetScreen();
        break;
      default:
        break;
    }
  }

  print(ch, code) {
    const width = charWidth(code);
    if (width === 0) {
      const x = this.pendingWrap ? this.x : this.x - 1;
      const row = this.grid[this.y];
      let at = Math.min(Math.max(0, x), this.cols - 1);
      while (at > 0 && row[at] === null) at -= 1;
      if (row[at] !== null) row[at] += ch;
      return;
    }
    if (this.pendingWrap) {
      this.pendingWrap = false;
      if (this.autowrap) {
        this.x = 0;
        this.lineFeed();
      }
    }
    if (width === 2 && this.x === this.cols - 1) {
      if (this.autowrap && this.cols > 1) {
        this.grid[this.y][this.x] = " ";
        this.styleGrid[this.y][this.x] = this.penId;
        this.x = 0;
        this.lineFeed();
      } else {
        return;
      }
    }
    const row = this.grid[this.y];
    const sRow = this.styleGrid[this.y];
    this.clearWide(row, sRow, this.x);
    row[this.x] = ch;
    sRow[this.x] = this.penId;
    if (width === 2 && this.x + 1 < this.cols) {
      this.clearWide(row, sRow, this.x + 1);
      row[this.x + 1] = null;
      sRow[this.x + 1] = this.penId;
    }
    this.last = ch;
    this.x += width;
    if (this.x >= this.cols) {
      this.x = this.cols - 1;
      this.pendingWrap = true;
    }
  }

  // Overwriting either half of a wide character blanks the other half.
  clearWide(row, sRow, x) {
    if (row[x] === null && x > 0) {
      row[x - 1] = " ";
      sRow[x - 1] = 0;
    }
    if (row[x] !== null && x + 1 < this.cols && row[x + 1] === null) {
      row[x + 1] = " ";
      sRow[x + 1] = 0;
    }
  }

  lineFeed() {
    this.pendingWrap = false;
    if (this.y === this.bottom) this.scrollUp(1);
    else if (this.y < this.rows - 1) this.y += 1;
  }

  reverseIndex() {
    if (this.y === this.top) this.scrollDown(1);
    else if (this.y > 0) this.y -= 1;
  }

  scrollUp(n) {
    n = Math.min(n, this.bottom - this.top + 1);
    const removed = this.grid.splice(this.top, n);
    const removedStyles = this.styleGrid.splice(this.top, n);
    if (this.top === 0 && this.grid === this.main) this.pushHistory(removed, removedStyles);
    const fresh = Array.from({ length: n }, () => blankRow(this.cols));
    const freshStyles = Array.from({ length: n }, () => blankStyleRow(this.cols));
    this.grid.splice(this.bottom - n + 1, 0, ...fresh);
    this.styleGrid.splice(this.bottom - n + 1, 0, ...freshStyles);
  }

  scrollDown(n) {
    n = Math.min(n, this.bottom - this.top + 1);
    this.grid.splice(this.bottom - n + 1, n);
    this.styleGrid.splice(this.bottom - n + 1, n);
    const fresh = Array.from({ length: n }, () => blankRow(this.cols));
    const freshStyles = Array.from({ length: n }, () => blankStyleRow(this.cols));
    this.grid.splice(this.top, 0, ...fresh);
    this.styleGrid.splice(this.top, 0, ...freshStyles);
  }

  saveCursor() {
    this.saved = { x: this.x, y: this.y, pendingWrap: this.pendingWrap };
  }

  restoreCursor() {
    const saved = this.saved ?? { x: 0, y: 0, pendingWrap: false };
    this.x = Math.min(saved.x, this.cols - 1);
    this.y = Math.min(saved.y, this.rows - 1);
    this.pendingWrap = saved.pendingWrap;
  }

  setAlt(on) {
    if (on === this.altActive) return;
    if (on) {
      this.savedMain = { x: this.x, y: this.y };
      this.alt = this.makeGrid();
      this.altStyles = this.makeStyleGrid();
      this.grid = this.alt;
      this.styleGrid = this.altStyles;
      this.altActive = true;
    } else {
      this.grid = this.main;
      this.styleGrid = this.mainStyles;
      this.altActive = false;
      const saved = this.savedMain ?? { x: 0, y: 0 };
      this.x = Math.min(saved.x, this.cols - 1);
      this.y = Math.min(saved.y, this.rows - 1);
    }
    this.top = 0;
    this.bottom = this.rows - 1;
    this.pendingWrap = false;
  }

  eraseCells(y, from, to) {
    const row = this.grid[y];
    const sRow = this.styleGrid[y];
    from = Math.max(0, from);
    to = Math.min(to, this.cols);
    if (from >= to) return;
    // A wide character cut in half by the erase loses its other half too.
    if (from > 0 && row[from] === null) {
      row[from - 1] = " ";
      sRow[from - 1] = 0;
    }
    if (to < this.cols && row[to] === null) {
      row[to] = " ";
      sRow[to] = 0;
    }
    for (let x = from; x < to; x += 1) {
      row[x] = " ";
      sRow[x] = 0;
    }
  }

  sgr(raw) {
    const groups = parseSgrTokens(raw);
    const pen = this.pen;
    for (let i = 0; i < groups.length; i += 1) {
      const sub = groups[i];
      const code = sub[0] ?? 0;
      if (code === 0) {
        pen.fg = null;
        pen.bg = null;
        pen.flags = 0;
      } else if (code === 1) {
        pen.flags |= SGR_BOLD;
      } else if (code === 2) {
        pen.flags |= SGR_DIM;
      } else if (code === 3) {
        pen.flags |= SGR_ITALIC;
      } else if (code === 4) {
        pen.flags |= SGR_UNDERLINE;
      } else if (code === 7) {
        pen.flags |= SGR_INVERSE;
      } else if (code === 8) {
        pen.flags |= SGR_HIDDEN;
      } else if (code === 9) {
        pen.flags |= SGR_STRIKE;
      } else if (code === 21 || code === 22) {
        pen.flags &= ~(SGR_BOLD | SGR_DIM);
      } else if (code === 23) {
        pen.flags &= ~SGR_ITALIC;
      } else if (code === 24) {
        pen.flags &= ~SGR_UNDERLINE;
      } else if (code === 27) {
        pen.flags &= ~SGR_INVERSE;
      } else if (code === 28) {
        pen.flags &= ~SGR_HIDDEN;
      } else if (code === 29) {
        pen.flags &= ~SGR_STRIKE;
      } else if (code >= 30 && code <= 37) {
        pen.fg = { t: "ansi", v: code - 30 };
      } else if (code === 39) {
        pen.fg = null;
      } else if (code >= 40 && code <= 47) {
        pen.bg = { t: "ansi", v: code - 40 };
      } else if (code === 49) {
        pen.bg = null;
      } else if (code >= 90 && code <= 97) {
        pen.fg = { t: "ansi", v: code - 90 + 8 };
      } else if (code >= 100 && code <= 107) {
        pen.bg = { t: "ansi", v: code - 100 + 8 };
      } else if (code === 38 || code === 48) {
        const target = code === 38 ? "fg" : "bg";
        if (sub.length > 1) {
          const mode = sub[1];
          if (mode === 5 && sub.length >= 3) {
            pen[target] = color256(sub[2] ?? 0);
          } else if (mode === 2) {
            if (sub.length >= 6) {
              pen[target] = { t: "hex", v: rgbToHex(sub[3] ?? 0, sub[4] ?? 0, sub[5] ?? 0) };
            } else if (sub.length >= 5) {
              pen[target] = { t: "hex", v: rgbToHex(sub[2] ?? 0, sub[3] ?? 0, sub[4] ?? 0) };
            }
          }
        } else {
          const mode = groups[i + 1]?.[0];
          if (mode === 5 && i + 2 < groups.length) {
            pen[target] = color256(groups[i + 2][0] ?? 0);
            i += 2;
          } else if (mode === 2 && i + 4 < groups.length) {
            pen[target] = {
              t: "hex",
              v: rgbToHex(groups[i + 2][0] ?? 0, groups[i + 3][0] ?? 0, groups[i + 4][0] ?? 0),
            };
            i += 4;
          }
        }
      }
    }
    this.penId = this.internStyle(pen);
  }

  csi(final, prefix, raw, inter) {
    const params = raw.split(";").map((part) => {
      const value = parseInt(part.split(":")[0], 10);
      return Number.isFinite(value) ? value : 0;
    });
    const n = Math.max(1, params[0] || 0);
    const at = (index, fallback) => params[index] || fallback;
    // Like the desktop (alacritty), only cursor moves end a pending wrap at the right edge;
    // erase-right there is ignored, so the last character stays.
    const atEdge = this.pendingWrap;
    if (!prefix && "ABCDEFGHadef`r".includes(final)) this.pendingWrap = false;
    if (inter) return;
    if (prefix === "?") {
      if (final === "h" || final === "l") {
        for (const mode of params) {
          if (mode === 1049 || mode === 1047 || mode === 47) {
            if (mode === 1049 && final === "h") this.saveCursor();
            this.setAlt(final === "h");
            if (mode === 1049 && final === "l") this.restoreCursor();
          } else if (mode === 7) {
            this.autowrap = final === "h";
          } else if (mode === 25) {
            this.cursorVisible = final === "h";
          }
        }
      } else if (final === "J") {
        this.eraseDisplay(params[0] || 0);
      } else if (final === "K") {
        this.eraseLine(params[0] || 0);
      }
      return;
    }
    if (prefix) return;
    switch (final) {
      case "m":
        this.sgr(raw);
        break;
      case "A":
        this.y = Math.max(this.y >= this.top ? this.top : 0, this.y - n);
        break;
      case "B":
      case "e":
        this.y = Math.min(this.y <= this.bottom ? this.bottom : this.rows - 1, this.y + n);
        break;
      case "C":
      case "a":
        this.x = Math.min(this.cols - 1, this.x + n);
        break;
      case "D":
        this.x = Math.max(0, Math.min(this.x, this.cols - 1) - n);
        break;
      case "E":
        this.y = Math.min(this.rows - 1, this.y + n);
        this.x = 0;
        break;
      case "F":
        this.y = Math.max(0, this.y - n);
        this.x = 0;
        break;
      case "G":
      case "`":
        this.x = Math.min(this.cols - 1, n - 1);
        break;
      case "d":
        this.y = Math.min(this.rows - 1, n - 1);
        break;
      case "H":
      case "f":
        this.y = Math.min(this.rows - 1, at(0, 1) - 1);
        this.x = Math.min(this.cols - 1, at(1, 1) - 1);
        break;
      case "J":
        this.eraseDisplay(params[0] || 0);
        break;
      case "K":
        if (atEdge && !params[0]) break;
        this.eraseLine(params[0] || 0);
        break;
      case "X":
        this.eraseCells(this.y, this.x, this.x + n);
        break;
      case "P": {
        // Like the desktop (alacritty): the last n cells always end blank.
        const row = this.grid[this.y];
        const sRow = this.styleGrid[this.y];
        row.splice(this.x, Math.min(n, this.cols - this.x));
        sRow.splice(this.x, Math.min(n, this.cols - this.x));
        while (row.length < this.cols) {
          row.push(" ");
          sRow.push(0);
        }
        row.fill(" ", Math.max(0, this.cols - n));
        sRow.fill(0, Math.max(0, this.cols - n));
        break;
      }
      case "@": {
        const row = this.grid[this.y];
        const sRow = this.styleGrid[this.y];
        const count = Math.min(n, this.cols - this.x);
        row.splice(this.x, 0, ...Array(count).fill(" "));
        sRow.splice(this.x, 0, ...Array(count).fill(0));
        row.length = this.cols;
        sRow.length = this.cols;
        break;
      }
      case "L":
        if (this.y >= this.top && this.y <= this.bottom) {
          const top = this.top;
          this.top = this.y;
          this.scrollDown(n);
          this.top = top;
        }
        break;
      case "M":
        if (this.y >= this.top && this.y <= this.bottom) {
          const top = this.top;
          this.top = this.y;
          this.scrollUp(n);
          this.top = top;
        }
        break;
      case "S":
        this.scrollUp(n);
        break;
      case "T":
        this.scrollDown(n);
        break;
      case "b":
        if (this.last) for (let i = 0; i < Math.min(n, 4096); i += 1) this.print(this.last, this.last.codePointAt(0));
        break;
      case "r": {
        const top = at(0, 1) - 1;
        const bottom = Math.min(this.rows, at(1, this.rows)) - 1;
        if (top < bottom) {
          this.top = top;
          this.bottom = bottom;
          this.x = 0;
          this.y = 0;
        }
        break;
      }
      case "s":
        this.saveCursor();
        break;
      case "u":
        this.restoreCursor();
        break;
      case "t":
        if (params[0] === 8) this.resize(params[2], params[1]);
        break;
      default:
        break;
    }
  }

  eraseDisplay(mode) {
    if (mode === 3) {
      this.history = [];
      this.historyStyles = [];
      return;
    }
    if (mode === 2) {
      if (this.grid === this.main) {
        // The desktop (alacritty) keeps a cleared screen in the scrollback.
        let used = this.rows;
        while (used > 0 && rowText(this.grid[used - 1]) === "") used -= 1;
        this.pushHistory(this.grid.slice(0, used), this.styleGrid.slice(0, used));
      }
      for (let y = 0; y < this.rows; y += 1) {
        this.grid[y] = blankRow(this.cols);
        this.styleGrid[y] = blankStyleRow(this.cols);
      }
      return;
    }
    if (mode === 0) {
      this.eraseLine(0);
      for (let y = this.y + 1; y < this.rows; y += 1) {
        this.grid[y] = blankRow(this.cols);
        this.styleGrid[y] = blankStyleRow(this.cols);
      }
    } else if (mode === 1) {
      this.eraseLine(1);
      // Same as the desktop (alacritty): rows above are cleared only from the third row on.
      if (this.y > 1) {
        for (let y = 0; y < this.y; y += 1) {
          this.grid[y] = blankRow(this.cols);
          this.styleGrid[y] = blankStyleRow(this.cols);
        }
      }
    }
  }

  eraseLine(mode) {
    if (mode === 0) this.eraseCells(this.y, this.x, this.cols);
    else if (mode === 1) this.eraseCells(this.y, 0, this.x + 1);
    else if (mode === 2) {
      this.grid[this.y] = blankRow(this.cols);
      this.styleGrid[this.y] = blankStyleRow(this.cols);
    }
  }
}
