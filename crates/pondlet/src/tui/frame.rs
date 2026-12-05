//! A frame: a grid of cells, each a character and a style, and the places
//! on it a mouse click means something. Everything the TUI shows is drawn
//! into one of these and only then written out ([`super::diff`]), so no
//! text reaches the terminal except through [`Frame::put`] - which turns
//! every control character into a visible `?`. That is the last line of
//! "text from agents is shown escaped": callers escape first
//! ([`crate::util::escape_for_terminal`]), and even a caller that forgot
//! cannot write an escape sequence.

use super::glyphs::Glyphs;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Default,
    /// One of the 16 ANSI colours.
    Ansi(u8),
    /// One of the 256 indexed colours.
    Idx(u8),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub reverse: bool,
    pub underline: bool,
}

impl Style {
    pub const PLAIN: Style = Style {
        fg: Color::Default,
        bg: Color::Default,
        bold: false,
        dim: false,
        reverse: false,
        underline: false,
    };

    pub const fn fg(color: Color) -> Style {
        Style {
            fg: color,
            ..Style::PLAIN
        }
    }

    pub const fn bold(self) -> Style {
        Style { bold: true, ..self }
    }

    pub const fn dim(self) -> Style {
        Style { dim: true, ..self }
    }

    pub const fn on(self, bg: Color) -> Style {
        Style { bg, ..self }
    }
}

/// One cell. `ch` is `'\0'` for the right half of a wide character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Cell {
    pub const BLANK: Cell = Cell {
        ch: ' ',
        style: Style::PLAIN,
    };
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, x: u16, y: u16) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn right(&self) -> u16 {
        self.x + self.w
    }

    pub fn bottom(&self) -> u16 {
        self.y + self.h
    }

    /// The inside of a box drawn on this rect.
    pub fn inner(&self) -> Rect {
        Rect::new(
            self.x + 1,
            self.y + 1,
            self.w.saturating_sub(2),
            self.h.saturating_sub(2),
        )
    }
}

/// A clickable range of one row, and what a click there does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit<A> {
    pub y: u16,
    pub x0: u16,
    pub x1: u16,
    pub action: A,
}

/// A region the wheel scrolls and a click focuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    pub rect: Rect,
    pub pane: usize,
}

/// A frame of `w` × `h` cells.
#[derive(Debug, Clone)]
pub struct Frame<A> {
    pub w: u16,
    pub h: u16,
    cells: Vec<Cell>,
    pub hits: Vec<Hit<A>>,
    pub areas: Vec<Area>,
    pub glyphs: Glyphs,
}

impl<A> Frame<A> {
    pub fn new(w: u16, h: u16, glyphs: Glyphs) -> Self {
        Self {
            w,
            h,
            cells: vec![Cell::BLANK; usize::from(w) * usize::from(h)],
            hits: Vec::new(),
            areas: Vec::new(),
            glyphs,
        }
    }

    pub fn cell(&self, x: u16, y: u16) -> Cell {
        if x < self.w && y < self.h {
            self.cells[usize::from(y) * usize::from(self.w) + usize::from(x)]
        } else {
            Cell::BLANK
        }
    }

    fn set(&mut self, x: u16, y: u16, cell: Cell) {
        if x < self.w && y < self.h {
            let index = usize::from(y) * usize::from(self.w) + usize::from(x);
            // Overwriting half of a wide character blanks the other half.
            let old = self.cells[index];
            if old.ch == '\0' && x > 0 && cell.ch != '\0' {
                self.cells[index - 1].ch = ' ';
            }
            if old.ch != '\0'
                && x + 1 < self.w
                && self.cells[index + 1].ch == '\0'
                && cell.ch != '\0'
            {
                self.cells[index + 1].ch = ' ';
            }
            self.cells[index] = cell;
        }
    }

    /// Writes `text` from (x, y), never past `limit` (exclusive), and
    /// returns the column after it. Control characters become `?`; a wide
    /// character that would cross the limit becomes a space.
    pub fn put(&mut self, x: u16, y: u16, text: &str, style: Style, limit: u16) -> u16 {
        let limit = limit.min(self.w);
        let mut col = x;
        for c in text.chars() {
            if col >= limit {
                break;
            }
            let c = if c.is_control() { '?' } else { c };
            let cells = self.glyphs.cells(c);
            match cells {
                0 => {}
                1 => {
                    self.set(col, y, Cell { ch: c, style });
                    col += 1;
                }
                _ => {
                    if col + 1 >= limit {
                        self.set(col, y, Cell { ch: ' ', style });
                        col += 1;
                    } else {
                        self.set(col, y, Cell { ch: c, style });
                        self.set(col + 1, y, Cell { ch: '\0', style });
                        col += 2;
                    }
                }
            }
        }
        col
    }

    /// Fills a rect with spaces of `style`.
    pub fn fill(&mut self, rect: Rect, style: Style) {
        for y in rect.y..rect.bottom().min(self.h) {
            for x in rect.x..rect.right().min(self.w) {
                self.set(x, y, Cell { ch: ' ', style });
            }
        }
    }

    /// Restyles a rect (the selected row's highlight), keeping its text.
    pub fn restyle(&mut self, rect: Rect, change: impl Fn(Style) -> Style) {
        for y in rect.y..rect.bottom().min(self.h) {
            for x in rect.x..rect.right().min(self.w) {
                let index = usize::from(y) * usize::from(self.w) + usize::from(x);
                self.cells[index].style = change(self.cells[index].style);
            }
        }
    }

    pub fn hit(&mut self, y: u16, x0: u16, x1: u16, action: A) {
        if x1 > x0 {
            self.hits.push(Hit { y, x0, x1, action });
        }
    }

    /// The row as plain text, wide characters once, trailing spaces kept.
    pub fn row_text(&self, y: u16) -> String {
        (0..self.w)
            .map(|x| self.cell(x, y).ch)
            .filter(|c| *c != '\0')
            .collect()
    }

    /// The frame as plain text, cut to `w` × `h` (a terminal smaller than
    /// the frame shows its top-left corner), trailing spaces trimmed.
    pub fn text(&self, w: u16, h: u16) -> String {
        let mut out = String::new();
        for y in 0..h.min(self.h) {
            let mut line = String::new();
            let mut col = 0;
            for x in 0..w.min(self.w) {
                let cell = self.cell(x, y);
                if cell.ch == '\0' {
                    continue;
                }
                let cells = self.glyphs.cells(cell.ch).max(1) as u16;
                if col + cells > w {
                    line.push(' ');
                } else {
                    line.push(cell.ch);
                }
                col += cells;
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }
}

/// `text` cut to at most `cells`, ending in `ellipsis` when it was cut.
pub fn clip(glyphs: &Glyphs, text: &str, cells: usize, ellipsis: &str) -> String {
    if glyphs.width(text) <= cells {
        return text.to_owned();
    }
    if cells == 0 {
        return String::new();
    }
    let room = cells.saturating_sub(glyphs.width(ellipsis));
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let width = glyphs.cells(c);
        if used + width > room {
            break;
        }
        out.push(c);
        used += width;
    }
    out.push_str(ellipsis);
    out
}

/// `text` padded with spaces (or cut) to exactly `cells`.
pub fn pad(glyphs: &Glyphs, text: &str, cells: usize, ellipsis: &str) -> String {
    let mut out = clip(glyphs, text, cells, ellipsis);
    let used = glyphs.width(&out);
    out.extend(std::iter::repeat_n(' ', cells.saturating_sub(used)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_never_reach_a_cell() {
        let mut frame: Frame<()> = Frame::new(20, 1, Glyphs::unicode());
        frame.put(0, 0, "a\x1b[31mb\x07", Style::PLAIN, 20);
        assert_eq!(frame.row_text(0).trim_end(), "a?[31mb?");
    }

    #[test]
    fn wide_characters_take_two_cells_and_never_cross_the_limit() {
        let mut frame: Frame<()> = Frame::new(6, 1, Glyphs::unicode());
        let after = frame.put(0, 0, "試験x", Style::PLAIN, 4);
        assert_eq!(after, 4);
        assert_eq!(frame.row_text(0), "試験  ");
        let mut frame: Frame<()> = Frame::new(6, 1, Glyphs::unicode());
        frame.put(0, 0, "a試", Style::PLAIN, 2);
        assert_eq!(frame.row_text(0), "a     ");
        // Overwriting half of a wide character blanks the rest of it.
        let mut frame: Frame<()> = Frame::new(4, 1, Glyphs::unicode());
        frame.put(0, 0, "試", Style::PLAIN, 4);
        frame.put(1, 0, "x", Style::PLAIN, 4);
        assert_eq!(frame.row_text(0), " x  ");
    }

    #[test]
    fn clipping_counts_cells() {
        let glyphs = Glyphs::unicode();
        assert_eq!(clip(&glyphs, "abcdef", 4, "…"), "abc…");
        assert_eq!(clip(&glyphs, "日本語です", 5, "…"), "日本…");
        assert_eq!(pad(&glyphs, "ab", 4, "…"), "ab  ");
    }
}
