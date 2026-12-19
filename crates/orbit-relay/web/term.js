// Small terminal emulator for the phone (no DOM access, covered by tests/term.test.mjs).
//
// The desktop streams raw PTY bytes. Agent TUIs such as Claude Code redraw in place with
// cursor moves, erase-line and cursor-forward used as spaces, so the stream only reads right
// once it is laid out on a grid as wide as the desktop terminal. The desktop says that width
// with xterm's size report (CSI 8 ; rows ; cols t) and sends the current screen first.
// Colors and text styles are dropped: the phone shows plain text.

const TAB = 8;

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
    this.parser = { state: "ground", params: "", prefix: "", inter: "" };
    this.resetScreen();
  }

  resetScreen() {
    this.main = this.makeGrid();
    this.alt = this.makeGrid();
    this.grid = this.main;
    this.altActive = false;
    this.x = 0;
    this.y = 0;
    this.pendingWrap = false;
    this.autowrap = true;
    this.top = 0;
    this.bottom = this.rows - 1;
    this.saved = null;
    this.savedMain = null;
    this.last = null;
  }

  makeGrid() {
    return Array.from({ length: this.rows }, () => blankRow(this.cols));
  }

  // Forgets the scrollback; the screen itself stays, so later redraws still line up.
  clearHistory() {
    this.history = [];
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
    const fitGrid = (grid, active) => {
      const removed = active ? grid.slice(0, drop) : [];
      const kept = grid.slice(removed.length, removed.length + rows).map(fitRow);
      while (kept.length < rows) kept.push(blankRow(cols));
      return { kept, removed: removed.map(fitRow) };
    };
    const main = fitGrid(this.main, !this.altActive);
    const alt = fitGrid(this.alt, this.altActive);
    this.history = this.history.map(fitRow);
    this.cols = cols;
    this.rows = rows;
    this.main = main.kept;
    this.alt = alt.kept;
    this.grid = this.altActive ? this.alt : this.main;
    this.pushHistory(main.removed);
    this.top = 0;
    this.bottom = rows - 1;
    this.x = Math.min(this.x, cols - 1);
    this.y = Math.max(0, Math.min(this.y - drop, rows - 1));
    this.pendingWrap = false;
  }

  pushHistory(rows) {
    if (!rows.length) return;
    this.history.push(...rows);
    if (this.history.length > this.scrollback) {
      this.history.splice(0, this.history.length - this.scrollback);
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
        this.x = 0;
        this.lineFeed();
      } else {
        return;
      }
    }
    const row = this.grid[this.y];
    this.clearWide(row, this.x);
    row[this.x] = ch;
    if (width === 2 && this.x + 1 < this.cols) {
      this.clearWide(row, this.x + 1);
      row[this.x + 1] = null;
    }
    this.last = ch;
    this.x += width;
    if (this.x >= this.cols) {
      this.x = this.cols - 1;
      this.pendingWrap = true;
    }
  }

  // Overwriting either half of a wide character blanks the other half.
  clearWide(row, x) {
    if (row[x] === null && x > 0) row[x - 1] = " ";
    if (row[x] !== null && x + 1 < this.cols && row[x + 1] === null) row[x + 1] = " ";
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
    if (this.top === 0 && this.grid === this.main) this.pushHistory(removed);
    const fresh = Array.from({ length: n }, () => blankRow(this.cols));
    this.grid.splice(this.bottom - n + 1, 0, ...fresh);
  }

  scrollDown(n) {
    n = Math.min(n, this.bottom - this.top + 1);
    this.grid.splice(this.bottom - n + 1, n);
    const fresh = Array.from({ length: n }, () => blankRow(this.cols));
    this.grid.splice(this.top, 0, ...fresh);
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
      this.grid = this.alt;
      this.altActive = true;
    } else {
      this.grid = this.main;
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
    from = Math.max(0, from);
    to = Math.min(to, this.cols);
    if (from >= to) return;
    // A wide character cut in half by the erase loses its other half too.
    if (from > 0 && row[from] === null) row[from - 1] = " ";
    if (to < this.cols && row[to] === null) row[to] = " ";
    for (let x = from; x < to; x += 1) row[x] = " ";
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
        row.splice(this.x, Math.min(n, this.cols - this.x));
        while (row.length < this.cols) row.push(" ");
        row.fill(" ", Math.max(0, this.cols - n));
        break;
      }
      case "@": {
        const row = this.grid[this.y];
        row.splice(this.x, 0, ...Array(Math.min(n, this.cols - this.x)).fill(" "));
        row.length = this.cols;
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
      return;
    }
    if (mode === 2) {
      if (this.grid === this.main) {
        // The desktop (alacritty) keeps a cleared screen in the scrollback.
        let used = this.rows;
        while (used > 0 && rowText(this.grid[used - 1]) === "") used -= 1;
        this.pushHistory(this.grid.slice(0, used));
      }
      for (let y = 0; y < this.rows; y += 1) this.grid[y] = blankRow(this.cols);
      return;
    }
    if (mode === 0) {
      this.eraseLine(0);
      for (let y = this.y + 1; y < this.rows; y += 1) this.grid[y] = blankRow(this.cols);
    } else if (mode === 1) {
      this.eraseLine(1);
      // Same as the desktop (alacritty): rows above are cleared only from the third row on.
      if (this.y > 1) for (let y = 0; y < this.y; y += 1) this.grid[y] = blankRow(this.cols);
    }
  }

  eraseLine(mode) {
    if (mode === 0) this.eraseCells(this.y, this.x, this.cols);
    else if (mode === 1) this.eraseCells(this.y, 0, this.x + 1);
    else if (mode === 2) this.grid[this.y] = blankRow(this.cols);
  }
}
