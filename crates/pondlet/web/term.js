// A terminal panel's screen, as the daemon sends it (`screen` frames,
// docs/ipc.md): rows of runs with colours and attributes. The page keeps
// the rows and draws them; it interprets no escape sequence - the daemon's
// screen model did that, so the page cannot disagree with `peek`.
//
// The pure half (frames in, rows out; colours) is tested with node; the
// view (`TermView`) draws rows as text spans, never as markup.

export const BOLD = 1;
export const DIM = 2;
export const ITALIC = 4;
export const UNDERLINE = 8;
export const INVERSE = 16;
export const STRIKE = 32;
export const WIDE = 64;

/** A run off the wire: ["text", fg?, bg?, flags?]. */
export function decodeRun(parts) {
  return {
    text: String(parts[0] ?? ''),
    fg: parts.length > 1 ? parts[1] : null,
    bg: parts.length > 2 ? parts[2] : null,
    flags: parts.length > 3 ? Number(parts[3]) || 0 : 0,
  };
}

export function newScreen() {
  return { cols: 0, rows: 0, lines: [], cursor: null };
}

/**
 * Applies one `screen` frame. A `full` frame (or one of another size)
 * replaces every row; any other replaces only the rows it carries. Returns
 * the indexes of the rows that changed.
 */
export function applyFrame(screen, frame) {
  const changed = new Set();
  const resized = frame.cols !== screen.cols || frame.rows !== screen.rows;
  if (frame.full || resized) {
    screen.cols = frame.cols;
    screen.rows = frame.rows;
    screen.lines = Array.from({ length: frame.rows }, () => []);
    for (let row = 0; row < frame.rows; row += 1) changed.add(row);
  }
  for (const [index, runs] of frame.lines || []) {
    if (index < 0 || index >= screen.rows) continue;
    screen.lines[index] = runs.map(decodeRun);
    changed.add(index);
  }
  screen.cursor = Array.isArray(frame.cursor) ? [frame.cursor[0], frame.cursor[1]] : null;
  return changed;
}

/** A row as plain text (wide characters once each). */
export function rowText(runs) {
  return runs.map((run) => run.text).join('');
}

/** How many cells a row's runs take. */
export function rowCells(runs) {
  let cells = 0;
  for (const run of runs) {
    const count = [...run.text].length;
    cells += run.flags & WIDE ? count * 2 : count;
  }
  return cells;
}

/** The xterm 256-colour palette beyond the 16 named ones: '#rrggbb'. */
export function color256(index) {
  if (index < 16) return null;
  if (index >= 232) {
    const level = 8 + (index - 232) * 10;
    const hex = level.toString(16).padStart(2, '0');
    return `#${hex}${hex}${hex}`;
  }
  const cube = index - 16;
  const steps = [0, 95, 135, 175, 215, 255];
  const r = steps[Math.floor(cube / 36)];
  const g = steps[Math.floor(cube / 6) % 6];
  const b = steps[cube % 6];
  return `#${[r, g, b].map((value) => value.toString(16).padStart(2, '0')).join('')}`;
}

/**
 * How a run is drawn: classes (the 16 named colours come from the theme,
 * so they suit light and dark) and colours to set directly (indexed beyond
 * 16, true colour). Inverse swaps them; the default colours swap as
 * classes (`inv`).
 */
export function runLook(run) {
  const classes = [];
  let fg = run.fg;
  let bg = run.bg;
  if (run.flags & INVERSE) {
    [fg, bg] = [bg, fg];
    if (fg == null) classes.push('fg-inv');
    if (bg == null) classes.push('bg-inv');
  }
  const style = {};
  const paint = (value, kind) => {
    if (value == null) return;
    // Only a palette index or `#rrggbb` is a colour: nothing else off the
    // wire becomes a class name or a style (a mod's `ansi` runs come here).
    if (typeof value === 'number') {
      if (!Number.isInteger(value) || value < 0 || value > 255) return;
      if (value < 16) {
        // Bold brightens the eight normal colours, as terminals do.
        const index = kind === 'f' && run.flags & BOLD && value < 8 ? value + 8 : value;
        classes.push(`${kind}${index}`);
      } else {
        style[kind === 'f' ? 'color' : 'backgroundColor'] = color256(value);
      }
    } else if (typeof value === 'string' && /^#[0-9a-f]{6}$/i.test(value)) {
      style[kind === 'f' ? 'color' : 'backgroundColor'] = value;
    }
  };
  paint(fg, 'f');
  paint(bg, 'b');
  if (run.flags & BOLD) classes.push('t-b');
  if (run.flags & DIM) classes.push('t-d');
  if (run.flags & ITALIC) classes.push('t-i');
  if (run.flags & UNDERLINE) classes.push('t-u');
  if (run.flags & STRIKE) classes.push('t-s');
  if (run.flags & WIDE) classes.push('t-w');
  return { classes, style };
}

/**
 * The scale and scroll rule: the terminal is drawn at its own size; when
 * the panel is narrower it is scaled down to fit, but never below
 * `minScale` (past that the panel scrolls). *(step 13)* When the panel is
 * larger it is scaled up to fill it, but never above `maxScale` (1, the
 * default, never scales up).
 */
export function fitScale(cols, rows, cellW, cellH, width, height, minScale = 0.6, maxScale = 1) {
  if (!cols || !rows || !cellW || !cellH) return 1;
  const wantW = cols * cellW;
  const wantH = rows * cellH;
  const scale = Math.min(Math.max(1, maxScale), width / wantW, height / wantH);
  return Math.max(minScale, scale);
}

/** *(step 13)* The largest a terminal's text is drawn: 1.5 times the 13 px it is on a laptop. */
export const TERM_MAX_PX = 19.5;

/** How far a terminal drawn in `fontPx` text may be scaled up: to TERM_MAX_PX, never below 1. */
export function maxScaleFor(fontPx) {
  if (!(fontPx > 0)) return 1;
  return Math.max(1, TERM_MAX_PX / fontPx);
}

/**
 * *(step 13)* The room a terminal has in its box, in whole px: the box's
 * border box (`width` x `height`, scroll bars included - so a scroll bar
 * coming or going does not change it) less its borders and padding, as the
 * browser computed them (`look`: the box's computed style, or numbers).
 */
export function termRoom(width, height, look) {
  const px = (name) => parseFloat(look[name]) || 0;
  const w = width - px('borderLeftWidth') - px('borderRightWidth') - px('paddingLeft') - px('paddingRight');
  const h = height - px('borderTopWidth') - px('borderBottomWidth') - px('paddingTop') - px('paddingBottom');
  return { width: Math.max(0, Math.floor(w + 1e-6)), height: Math.max(0, Math.floor(h + 1e-6)) };
}

/**
 * *(step 13)* A terminal in its room: the scale (fitScale's rule) and the
 * size of the box it is drawn in, whole px. An axis the scaled terminal
 * fits is never a pixel larger than the room (no scroll bar from rounding);
 * only an axis that does not fit even at the floor is larger, and scrolls.
 */
export function termLayout(cols, rows, cellW, cellH, room, minScale = 0.6, maxScale = 1) {
  const scale = fitScale(cols, rows, cellW, cellH, room.width, room.height, minScale, maxScale);
  const axis = (want, space) => (want <= space + 1e-6 ? Math.min(Math.ceil(want - 1e-6), space) : Math.ceil(want));
  return { scale, width: axis(cols * cellW * scale, room.width), height: axis(rows * cellH * scale, room.height) };
}

/** The size "fit" asks for: the panel's room in whole cells. */
export function fitSize(cellW, cellH, width, height) {
  return {
    cols: Math.max(20, Math.min(1000, Math.floor(width / cellW))),
    rows: Math.max(5, Math.min(500, Math.floor(height / cellH))),
  };
}

/** Draws a screen into an element: one div per row, spans per run. */
export class TermView {
  constructor(doc, host) {
    this.doc = doc;
    this.host = host;
    this.grid = doc.createElement('div');
    this.grid.className = 'term-grid';
    this.cursorEl = doc.createElement('div');
    this.cursorEl.className = 'term-cursor';
    this.cursorEl.setAttribute('aria-hidden', 'true');
    host.append(this.grid, this.cursorEl);
    this.rowsEl = [];
    this.cell = { w: 0, h: 0 };
  }

  measure() {
    const probe = this.doc.createElement('span');
    probe.className = 'term-probe';
    // A hundred cells: the width of one to a hundredth of a pixel.
    probe.textContent = 'M'.repeat(100);
    // A row is as tall as the line height, which an inline span is not.
    const row = this.doc.createElement('div');
    row.className = 'term-row';
    row.append(probe);
    this.grid.append(row);
    const box = probe.getBoundingClientRect();
    const height = row.getBoundingClientRect().height;
    row.remove();
    const fontPx = parseFloat(this.doc.defaultView.getComputedStyle(probe).fontSize) || 13;
    this.cell = { w: box.width / 100 || 8, h: height || 17, fontPx };
    return this.cell;
  }

  draw(screen, changed) {
    const { doc } = this;
    while (this.rowsEl.length < screen.rows) {
      const row = doc.createElement('div');
      row.className = 'term-row';
      this.grid.append(row);
      this.rowsEl.push(row);
    }
    while (this.rowsEl.length > screen.rows) this.rowsEl.pop().remove();
    for (const index of changed) {
      const row = this.rowsEl[index];
      if (!row) continue;
      const spans = [];
      for (const run of screen.lines[index] || []) {
        const look = runLook(run);
        if (run.flags & WIDE) {
          // Each wide character in a box two cells wide, so the columns
          // after it stay where the terminal has them.
          for (const character of run.text) {
            const span = doc.createElement('span');
            span.className = look.classes.join(' ');
            Object.assign(span.style, look.style);
            span.textContent = character;
            spans.push(span);
          }
        } else {
          const span = doc.createElement('span');
          if (look.classes.length) span.className = look.classes.join(' ');
          Object.assign(span.style, look.style);
          span.textContent = run.text;
          spans.push(span);
        }
      }
      row.replaceChildren(...spans);
    }
    this.placeCursor(screen);
  }

  placeCursor(screen, hidden = false) {
    const cursor = screen.cursor;
    if (!cursor || hidden) {
      this.cursorEl.hidden = true;
      return;
    }
    this.cursorEl.hidden = false;
    this.cursorEl.style.transform = `translate(${cursor[1] * this.cell.w}px, ${cursor[0] * this.cell.h}px)`;
    this.cursorEl.style.width = `${this.cell.w}px`;
    this.cursorEl.style.height = `${this.cell.h}px`;
  }

  clear() {
    for (const row of this.rowsEl) row.remove();
    this.rowsEl = [];
    this.cursorEl.hidden = true;
  }
}
