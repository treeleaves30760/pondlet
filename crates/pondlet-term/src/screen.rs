//! A small terminal screen, for `peek`: what a person would read on an
//! agent's terminal, as plain text.
//!
//! Stripping escape sequences out of the raw output is not enough: agent
//! CLIs draw with the cursor - they move it, rewrite a line in place, clear
//! the rest of the screen, switch to the alternate screen - and ConPTY
//! re-renders even a line-oriented program's output that way. Stripped,
//! that is every frame ever drawn run together. So the output is
//! *interpreted*: [`Screen`] keeps a grid of cells and the cursor, and
//! applies the printable text, the C0 controls and the cursor, erase,
//! insert/delete, scroll-region and alternate-screen sequences that
//! terminals and these programs use. OSC, DCS and the other string
//! sequences are skipped whole. Lines that scroll off the top of the main
//! screen are kept as scrollback (as plain text), so a line-oriented
//! program's earlier output can be read too.
//!
//! *(step 7)* Each cell also keeps its [`Style`] - the foreground and
//! background colour (the 16 named ones, the 256 indexed ones, or true
//! colour) and bold, dim, italic, underline, inverse and strikethrough - set
//! by SGR (`CSI … m`) in both its `;` and its `:` forms. The page draws a
//! terminal from these ([`Screen::runs`]); `peek` and the TUI's preview read
//! the text alone ([`Screen::lines`]), exactly as before. Erasing fills with
//! the current background, as xterm does; saving the cursor saves the pen.
//! Whether the cursor is shown (`?25`) is kept too.
//!
//! It is fed from the backend's bounded replay, which may begin in the
//! middle of a frame; the screen is then as right as the replay allows (a
//! full-screen program's next redraw fixes it).

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar;

/// The most scrollback lines kept.
pub const MAX_SCROLLBACK: usize = 2_000;
/// The longest CSI parameter string kept; longer ones are ignored.
const MAX_PARAMS: usize = 64;
/// The widest screen kept: a wider size is narrowed to this. The page's
/// terminals are at most 1000 columns.
pub const MAX_COLS: usize = 1_000;
/// The most cells a screen keeps: a taller size is shortened so that
/// columns times rows stays within it. The page's terminals are at most
/// 1000 x 500; the page's rendering of a run's output is at most a million
/// cells. Whatever a caller asks for, a screen never allocates more.
pub const MAX_CELLS: usize = 1_000_000;

/// A cell that is the right half of a wide character.
const CONTINUATION: char = '\0';

/// A colour: the terminal's own default, one of the 256 indexed colours
/// (0-7 the normal and 8-15 the bright named ones), or true colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// [`Style::flags`]: bold.
pub const BOLD: u8 = 1;
pub const DIM: u8 = 2;
pub const ITALIC: u8 = 4;
pub const UNDERLINE: u8 = 8;
pub const INVERSE: u8 = 16;
pub const STRIKE: u8 = 32;

/// How a cell is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    /// [`BOLD`] | [`DIM`] | [`ITALIC`] | [`UNDERLINE`] | [`INVERSE`] |
    /// [`STRIKE`].
    pub flags: u8,
}

impl Style {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

/// One cell of the screen. The right half of a wide character holds
/// `'\0'` and the character's style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Cell {
    const BLANK: Cell = Cell {
        ch: ' ',
        style: Style {
            fg: Color::Default,
            bg: Color::Default,
            flags: 0,
        },
    };
}

/// A stretch of one row drawn alike: [`Screen::runs`]. A `wide` run holds
/// only characters two cells wide, each taking two cells; any other run
/// takes one cell per character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub style: Style,
    pub wide: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Ground,
    Escape,
    /// `ESC` followed by an intermediate byte (`ESC ( B`): one more byte.
    EscapeIntermediate,
    Csi,
    /// OSC, DCS, SOS, PM, APC: skipped to BEL or ST.
    String,
    /// `ESC` inside a string: `\` ends it.
    StringEscape,
}

#[derive(Debug, Clone)]
struct Grid {
    cells: Vec<Vec<Cell>>,
}

impl Grid {
    fn new(cols: usize, rows: usize) -> Self {
        Self {
            cells: vec![vec![Cell::BLANK; cols]; rows],
        }
    }
}

/// The screen.
#[derive(Debug, Clone)]
pub struct Screen {
    cols: usize,
    rows: usize,
    grid: Grid,
    /// The main screen while the alternate one is shown, with its cursor.
    saved_main: Option<(Grid, usize, usize)>,
    scrollback: VecDeque<String>,
    row: usize,
    col: usize,
    /// The last column was written: the next character wraps first.
    wrap_pending: bool,
    /// The cursor and the pen, saved by `ESC 7` / `CSI s`.
    saved_cursor: (usize, usize, Style),
    /// What printed characters are drawn with (SGR).
    pen: Style,
    /// `?25`: the program shows the cursor.
    cursor_visible: bool,
    /// The scroll region, inclusive.
    top: usize,
    bottom: usize,
    phase: Phase,
    params: Vec<u8>,
    private: bool,
    intermediate: bool,
    utf8: Vec<u8>,
}

impl Screen {
    /// A blank screen of `cols` x `rows`, each at least 1, at most
    /// [`MAX_COLS`] columns and [`MAX_CELLS`] cells ([`Screen::size`] says
    /// what was kept).
    pub fn new(cols: u16, rows: u16) -> Self {
        Self::sized(usize::from(cols), usize::from(rows))
    }

    fn sized(cols: usize, rows: usize) -> Self {
        let cols = cols.clamp(1, MAX_COLS);
        let rows = rows.clamp(1, MAX_CELLS / cols);
        Self {
            cols,
            rows,
            grid: Grid::new(cols, rows),
            saved_main: None,
            scrollback: VecDeque::new(),
            row: 0,
            col: 0,
            wrap_pending: false,
            saved_cursor: (0, 0, Style::default()),
            pen: Style::default(),
            cursor_visible: true,
            top: 0,
            bottom: rows - 1,
            phase: Phase::Ground,
            params: Vec::new(),
            private: false,
            intermediate: false,
            utf8: Vec::new(),
        }
    }

    /// Interprets the next piece of output.
    pub fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.step(byte);
        }
    }

    /// The last `count` lines a person would read: scrollback (main screen
    /// only) then the screen, without the empty lines below the last line
    /// with text, trailing spaces trimmed.
    pub fn lines(&self, count: usize) -> Vec<String> {
        let mut all: Vec<String> = if self.saved_main.is_none() {
            self.scrollback.iter().cloned().collect()
        } else {
            Vec::new()
        };
        all.extend(self.grid.cells.iter().map(|row| line_text(row)));
        while all.last().is_some_and(String::is_empty) {
            all.pop();
        }
        let skip = all.len().saturating_sub(count);
        all.split_off(skip)
    }

    /// The visible screen, every row (for tests).
    pub fn rows(&self) -> Vec<String> {
        self.grid.cells.iter().map(|row| line_text(row)).collect()
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    /// *(step 7)* Whether the program shows its cursor (`?25`).
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    /// *(step 7)* (columns, rows).
    pub fn size(&self) -> (u16, u16) {
        (
            u16::try_from(self.cols).unwrap_or(u16::MAX),
            u16::try_from(self.rows).unwrap_or(u16::MAX),
        )
    }

    /// A new size, the content kept as a terminal keeps it (xterm's way, no
    /// reflow): each row cut or padded at its right (a wide character cut
    /// in half becomes a blank); rows go off the top - into the scrollback
    /// on the main screen - when the cursor would fall below the new
    /// bottom, else off the bottom; new rows come blank at the bottom. The
    /// cursor stays on the same text, held on the screen; the scroll region
    /// becomes the whole screen. Limited as [`Screen::new`] is.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = usize::from(cols).clamp(1, MAX_COLS);
        let rows = usize::from(rows).clamp(1, MAX_CELLS / cols);
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        let shift = (self.row + 1).saturating_sub(rows);
        let gone = fit_grid(&mut self.grid, cols, rows, shift);
        if self.saved_main.is_none() {
            for line in gone {
                self.scrollback.push_back(line);
                if self.scrollback.len() > MAX_SCROLLBACK {
                    self.scrollback.pop_front();
                }
            }
        }
        if let Some((main, row, col)) = &mut self.saved_main {
            let main_shift = (*row + 1).saturating_sub(rows);
            fit_grid(main, cols, rows, main_shift);
            *row -= main_shift;
            *col = (*col).min(cols - 1);
        }
        self.row -= shift;
        self.col = self.col.min(cols - 1);
        let (saved_row, saved_col, pen) = self.saved_cursor;
        self.saved_cursor = (saved_row.min(rows - 1), saved_col.min(cols - 1), pen);
        self.wrap_pending = false;
        self.cols = cols;
        self.rows = rows;
        self.top = 0;
        self.bottom = rows - 1;
    }

    /// *(step 7)* One visible row's cells (the right half of a wide
    /// character is `'\0'`). An index past the bottom is an empty slice.
    pub fn row_cells(&self, row: usize) -> &[Cell] {
        self.grid.cells.get(row).map_or(&[], Vec::as_slice)
    }

    /// *(step 7)* One visible row as runs of cells drawn alike, left to
    /// right, without the blank default-styled cells at its end (a blank
    /// row is no runs). Wide characters are runs of their own (`wide`), so a
    /// reader can give each two cells without knowing character widths.
    pub fn runs(&self, row: usize) -> Vec<Run> {
        let cells = self.row_cells(row);
        let end = cells
            .iter()
            .rposition(|cell| *cell != Cell::BLANK)
            .map_or(0, |last| last + 1);
        let mut runs: Vec<Run> = Vec::new();
        let mut index = 0;
        while index < end {
            let cell = cells[index];
            if cell.ch == CONTINUATION {
                index += 1;
                continue;
            }
            let wide = cells
                .get(index + 1)
                .is_some_and(|next| next.ch == CONTINUATION);
            match runs.last_mut() {
                Some(run) if run.style == cell.style && run.wide == wide => run.text.push(cell.ch),
                _ => runs.push(Run {
                    text: cell.ch.to_string(),
                    style: cell.style,
                    wide,
                }),
            }
            index += if wide { 2 } else { 1 };
        }
        runs
    }

    fn step(&mut self, byte: u8) {
        match self.phase {
            Phase::Ground => self.ground(byte),
            Phase::Escape => self.escape(byte),
            Phase::EscapeIntermediate => self.phase = Phase::Ground,
            Phase::Csi => self.csi_byte(byte),
            Phase::String => match byte {
                0x07 => self.phase = Phase::Ground,
                0x1b => self.phase = Phase::StringEscape,
                _ => {}
            },
            Phase::StringEscape => {
                self.phase = if byte == b'\\' {
                    Phase::Ground
                } else {
                    Phase::String
                };
            }
        }
    }

    fn ground(&mut self, byte: u8) {
        if !self.utf8.is_empty() || byte >= 0x80 {
            self.utf8_byte(byte);
            return;
        }
        match byte {
            0x1b => self.phase = Phase::Escape,
            b'\r' => {
                self.col = 0;
                self.wrap_pending = false;
            }
            b'\n' | 0x0b | 0x0c => self.line_feed(),
            0x08 => {
                self.col = self.col.saturating_sub(1);
                self.wrap_pending = false;
            }
            b'\t' => {
                self.col = ((self.col / 8) + 1) * 8;
                if self.col >= self.cols {
                    self.col = self.cols - 1;
                }
                self.wrap_pending = false;
            }
            0x00..=0x1f | 0x7f => {}
            _ => self.print(char::from(byte)),
        }
    }

    fn utf8_byte(&mut self, byte: u8) {
        if self.utf8.is_empty() {
            let expected = match byte {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => {
                    self.print('\u{fffd}');
                    return;
                }
            };
            self.utf8.push(byte);
            self.utf8.reserve(expected);
            return;
        }
        if byte & 0xc0 != 0x80 {
            // A broken sequence: show it as one replacement, then take this
            // byte afresh.
            self.utf8.clear();
            self.print('\u{fffd}');
            self.ground(byte);
            return;
        }
        self.utf8.push(byte);
        let expected = match self.utf8[0] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            _ => 4,
        };
        if self.utf8.len() == expected {
            let character = std::str::from_utf8(&self.utf8)
                .ok()
                .and_then(|text| text.chars().next())
                .unwrap_or('\u{fffd}');
            self.utf8.clear();
            self.print(character);
        }
    }

    fn print(&mut self, character: char) {
        // Printable ASCII is one cell: no table lookup for most output.
        let width = if (' '..='~').contains(&character) {
            1
        } else {
            character.width().unwrap_or(0)
        };
        if width == 0 {
            return;
        }
        if self.wrap_pending {
            self.col = 0;
            self.line_feed();
            self.wrap_pending = false;
        }
        if width == 2 && self.col + 1 >= self.cols {
            if self.cols < 2 {
                return;
            }
            self.col = 0;
            self.line_feed();
        }
        let style = self.pen;
        let row = &mut self.grid.cells[self.row];
        row[self.col] = Cell {
            ch: character,
            style,
        };
        if width == 2 {
            row[self.col + 1] = Cell {
                ch: CONTINUATION,
                style,
            };
        }
        let next = self.col + width;
        if next >= self.cols {
            self.col = self.cols - 1;
            self.wrap_pending = true;
        } else {
            self.col = next;
        }
    }

    fn line_feed(&mut self) {
        if self.row == self.bottom {
            self.scroll_up(1);
        } else if self.row + 1 < self.rows {
            self.row += 1;
        }
    }

    /// What erasing leaves: a space with the pen's background (xterm's
    /// "background colour erase").
    fn blank_cell(&self) -> Cell {
        Cell {
            ch: ' ',
            style: Style {
                bg: self.pen.bg,
                ..Style::default()
            },
        }
    }

    /// Scrolls the region up: its top line leaves (into the scrollback when
    /// the region is the whole main screen).
    fn scroll_up(&mut self, count: usize) {
        let blank = self.blank_cell();
        for _ in 0..count.min(self.bottom - self.top + 1) {
            let mut gone = self.grid.cells.remove(self.top);
            if self.top == 0 && self.saved_main.is_none() {
                self.scrollback.push_back(line_text(&gone));
                if self.scrollback.len() > MAX_SCROLLBACK {
                    self.scrollback.pop_front();
                }
            }
            // The row that left comes back blank at the bottom: no
            // allocation per scrolled line.
            gone.fill(blank);
            self.grid.cells.insert(self.bottom, gone);
        }
    }

    fn scroll_down(&mut self, count: usize) {
        let blank = self.blank_cell();
        for _ in 0..count.min(self.bottom - self.top + 1) {
            let mut gone = self.grid.cells.remove(self.bottom);
            gone.fill(blank);
            self.grid.cells.insert(self.top, gone);
        }
    }

    fn escape(&mut self, byte: u8) {
        self.phase = Phase::Ground;
        match byte {
            b'[' => {
                self.params.clear();
                self.private = false;
                self.intermediate = false;
                self.phase = Phase::Csi;
            }
            b']' | b'P' | b'X' | b'^' | b'_' => self.phase = Phase::String,
            b'7' => self.saved_cursor = (self.row, self.col, self.pen),
            b'8' => self.restore_cursor(),
            b'D' => self.line_feed(),
            b'E' => {
                self.col = 0;
                self.line_feed();
            }
            b'M' => {
                if self.row == self.top {
                    self.scroll_down(1);
                } else {
                    self.row = self.row.saturating_sub(1);
                }
            }
            b'c' => *self = Self::sized(self.cols, self.rows),
            0x20..=0x2f => self.phase = Phase::EscapeIntermediate,
            0x1b => self.phase = Phase::Escape,
            _ => {}
        }
    }

    fn restore_cursor(&mut self) {
        let (row, col, pen) = self.saved_cursor;
        self.pen = pen;
        self.row = row.min(self.rows - 1);
        self.col = col.min(self.cols - 1);
        self.wrap_pending = false;
    }

    fn csi_byte(&mut self, byte: u8) {
        match byte {
            0x1b => self.phase = Phase::Escape,
            0x18 | 0x1a => self.phase = Phase::Ground,
            b'?' | b'>' | b'<' | b'=' if self.params.is_empty() => self.private = true,
            0x30..=0x3f => {
                if self.params.len() < MAX_PARAMS {
                    self.params.push(byte);
                } else {
                    self.intermediate = true;
                }
            }
            0x20..=0x2f => self.intermediate = true,
            0x40..=0x7e => {
                self.phase = Phase::Ground;
                if !self.intermediate {
                    self.csi(byte);
                }
            }
            _ => {}
        }
    }

    /// The `;`-separated numbers (the first `:` part of each; anything not
    /// a number is 0). Read into a fixed array: no allocation per sequence.
    fn params(&self) -> Params {
        let mut params = Params {
            values: [0; MAX_NUMBERS],
            len: 1,
        };
        let mut value: usize = 0;
        let mut in_subpart = false;
        let mut bad = false;
        for &byte in &self.params {
            match byte {
                b';' => {
                    params.values[params.len - 1] = if bad { 0 } else { value };
                    if params.len == MAX_NUMBERS {
                        return params;
                    }
                    params.len += 1;
                    value = 0;
                    in_subpart = false;
                    bad = false;
                }
                _ if in_subpart => {}
                b':' => in_subpart = true,
                b'0'..=b'9' => {
                    value = value
                        .saturating_mul(10)
                        .saturating_add(usize::from(byte - b'0'));
                }
                _ => bad = true,
            }
        }
        params.values[params.len - 1] = if bad { 0 } else { value };
        params
    }

    fn csi(&mut self, last: u8) {
        if last == b'm' && !self.private {
            self.sgr();
            return;
        }
        let params = self.params();
        let first = params.first().unwrap_or(0);
        let count = first.max(1);
        if self.private {
            if matches!(last, b'h' | b'l') {
                for &mode in params.all() {
                    if matches!(mode, 47 | 1047 | 1049) {
                        self.alternate(last == b'h', mode == 1049);
                    }
                    if mode == 25 {
                        self.cursor_visible = last == b'h';
                    }
                }
            }
            return;
        }
        self.wrap_pending = false;
        match last {
            b'A' => self.row = self.row.saturating_sub(count).max(self.top.min(self.row)),
            // Every count is a number the program chose, up to
            // `usize::MAX`: sums saturate before they are clamped.
            b'B' | b'e' => self.row = self.row.saturating_add(count).min(self.rows - 1),
            b'C' | b'a' => self.col = self.col.saturating_add(count).min(self.cols - 1),
            b'D' => self.col = self.col.saturating_sub(count),
            b'E' => {
                self.row = self.row.saturating_add(count).min(self.rows - 1);
                self.col = 0;
            }
            b'F' => {
                self.row = self.row.saturating_sub(count);
                self.col = 0;
            }
            b'G' | b'`' => self.col = (count - 1).min(self.cols - 1),
            b'd' => self.row = (count - 1).min(self.rows - 1),
            b'H' | b'f' => {
                let row = params.first().unwrap_or(0).max(1);
                let col = params.get(1).unwrap_or(0).max(1);
                self.row = (row - 1).min(self.rows - 1);
                self.col = (col - 1).min(self.cols - 1);
            }
            b'J' => self.erase_display(first),
            b'K' => self.erase_line(first),
            b'X' => {
                let end = self.col.saturating_add(count).min(self.cols);
                let blank = self.blank_cell();
                for cell in &mut self.grid.cells[self.row][self.col..end] {
                    *cell = blank;
                }
            }
            b'@' => {
                let blank = self.blank_cell();
                let row = &mut self.grid.cells[self.row];
                for _ in 0..count.min(self.cols - self.col) {
                    row.insert(self.col, blank);
                    row.pop();
                }
            }
            b'P' => {
                let blank = self.blank_cell();
                let row = &mut self.grid.cells[self.row];
                for _ in 0..count.min(self.cols - self.col) {
                    row.remove(self.col);
                    row.push(blank);
                }
            }
            b'L' | b'M' if (self.top..=self.bottom).contains(&self.row) => {
                let (top, bottom) = (self.top, self.bottom);
                self.top = self.row;
                if last == b'L' {
                    self.scroll_down(count);
                } else {
                    // Deleted lines never go to the scrollback.
                    let blank = self.blank_cell();
                    for _ in 0..count.min(self.bottom - self.top + 1) {
                        let mut gone = self.grid.cells.remove(self.top);
                        gone.fill(blank);
                        self.grid.cells.insert(self.bottom, gone);
                    }
                }
                self.top = top;
                self.bottom = bottom;
            }
            b'S' => self.scroll_up(count),
            b'T' => self.scroll_down(count),
            b'r' => {
                let top = params.first().unwrap_or(0).max(1) - 1;
                let bottom = match params.get(1).unwrap_or(0) {
                    0 => self.rows,
                    bottom => bottom.min(self.rows),
                } - 1;
                if top < bottom {
                    self.top = top;
                    self.bottom = bottom;
                    self.row = 0;
                    self.col = 0;
                }
            }
            b's' => self.saved_cursor = (self.row, self.col, self.pen),
            b'u' => self.restore_cursor(),
            _ => {}
        }
    }

    fn erase_display(&mut self, mode: usize) {
        let blank = self.blank_cell();
        match mode {
            0 => {
                self.erase_line(0);
                for row in &mut self.grid.cells[self.row + 1..] {
                    row.fill(blank);
                }
            }
            1 => {
                self.erase_line(1);
                for row in &mut self.grid.cells[..self.row] {
                    row.fill(blank);
                }
            }
            _ => {
                for row in &mut self.grid.cells {
                    row.fill(blank);
                }
                if mode == 3 {
                    self.scrollback.clear();
                }
            }
        }
    }

    fn erase_line(&mut self, mode: usize) {
        let blank = self.blank_cell();
        let row = &mut self.grid.cells[self.row];
        let range = match mode {
            0 => self.col..self.cols,
            1 => 0..(self.col + 1).min(self.cols),
            _ => 0..self.cols,
        };
        for cell in &mut row[range] {
            *cell = blank;
        }
    }

    /// *(step 7)* `CSI … m`: the pen. Parameters are `;`-separated groups,
    /// a group's parts `:`-separated (`38:2::r:g:b`); `38;5;n` and
    /// `38;2;r;g;b` take the groups after them. Anything not understood is
    /// skipped, never misread as a later parameter's start.
    fn sgr(&mut self) {
        // Parsed in place - no allocation - since a program sets its pen
        // between almost every word it colours.
        let mut groups = [[ABSENT; MAX_PARTS]; MAX_GROUPS];
        let mut lens = [0_u8; MAX_GROUPS];
        let mut count = 1;
        let mut value: Option<u32> = None;
        let push = |groups: &mut [[u32; MAX_PARTS]; MAX_GROUPS],
                    lens: &mut [u8; MAX_GROUPS],
                    group: usize,
                    value: Option<u32>| {
            let len = usize::from(lens[group]);
            if len < MAX_PARTS {
                groups[group][len] = value.unwrap_or(ABSENT);
                lens[group] += 1;
            }
        };
        for &byte in &self.params {
            match byte {
                b'0'..=b'9' => {
                    let digit = u32::from(byte - b'0');
                    value = Some(value.unwrap_or(0).saturating_mul(10).saturating_add(digit));
                }
                b':' => push(&mut groups, &mut lens, count - 1, value.take()),
                b';' => {
                    push(&mut groups, &mut lens, count - 1, value.take());
                    if count == MAX_GROUPS {
                        break;
                    }
                    count += 1;
                }
                _ => {}
            }
        }
        push(&mut groups, &mut lens, count - 1, value.take());
        let part = |group: usize, part: usize| -> Option<u32> {
            (part < usize::from(lens[group]) && groups[group][part] != ABSENT)
                .then(|| groups[group][part])
        };
        let mut index = 0;
        while index < count {
            let code = part(index, 0).unwrap_or(0);
            let subparts = usize::from(lens[index]);
            let group = index;
            index += 1;
            let pen = &mut self.pen;
            match code {
                0 => *pen = Style::default(),
                1 => pen.flags |= BOLD,
                2 => pen.flags |= DIM,
                3 => pen.flags |= ITALIC,
                4 => {
                    // `4:0` is "no underline"; every other style is one.
                    if part(group, 1) == Some(0) {
                        pen.flags &= !UNDERLINE;
                    } else {
                        pen.flags |= UNDERLINE;
                    }
                }
                7 => pen.flags |= INVERSE,
                9 => pen.flags |= STRIKE,
                21 => pen.flags |= UNDERLINE,
                22 => pen.flags &= !(BOLD | DIM),
                23 => pen.flags &= !ITALIC,
                24 => pen.flags &= !UNDERLINE,
                27 => pen.flags &= !INVERSE,
                29 => pen.flags &= !STRIKE,
                30..=37 => pen.fg = Color::Indexed((code - 30) as u8),
                39 => pen.fg = Color::Default,
                40..=47 => pen.bg = Color::Indexed((code - 40) as u8),
                49 => pen.bg = Color::Default,
                90..=97 => pen.fg = Color::Indexed((code - 90 + 8) as u8),
                100..=107 => pen.bg = Color::Indexed((code - 100 + 8) as u8),
                38 | 48 | 58 => {
                    let byte = |value: Option<u32>| u8::try_from(value.unwrap_or(0)).ok();
                    let color = if subparts > 1 {
                        // `38:5:n`, `38:2:r:g:b` or `38:2:<space>:r:g:b`.
                        match part(group, 1) {
                            Some(5) => byte(part(group, 2)).map(Color::Indexed),
                            Some(2) => {
                                let first = if subparts >= 6 { 3 } else { 2 };
                                match (
                                    byte(part(group, first)),
                                    byte(part(group, first + 1)),
                                    byte(part(group, first + 2)),
                                ) {
                                    (Some(r), Some(g), Some(b)) => Some(Color::Rgb(r, g, b)),
                                    _ => None,
                                }
                            }
                            _ => None,
                        }
                    } else {
                        // The `;` form: the arguments are the next groups.
                        let next = |offset: usize| {
                            (index + offset < count)
                                .then(|| part(index + offset, 0))
                                .flatten()
                        };
                        match next(0) {
                            Some(5) if index + 1 < count => {
                                let color = byte(next(1)).map(Color::Indexed);
                                index += 2;
                                color
                            }
                            Some(2) if index + 3 < count => {
                                let color = match (byte(next(1)), byte(next(2)), byte(next(3))) {
                                    (Some(r), Some(g), Some(b)) => Some(Color::Rgb(r, g, b)),
                                    _ => None,
                                };
                                index += 4;
                                color
                            }
                            // Not understood: the rest is skipped, so none
                            // of it is misread as a parameter of its own.
                            _ => {
                                index = count;
                                None
                            }
                        }
                    };
                    if let Some(color) = color {
                        match code {
                            38 => self.pen.fg = color,
                            48 => self.pen.bg = color,
                            // The underline's own colour is not kept.
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn alternate(&mut self, on: bool, save_cursor: bool) {
        match (on, self.saved_main.is_some()) {
            (true, false) => {
                let main = std::mem::replace(&mut self.grid, Grid::new(self.cols, self.rows));
                self.saved_main = Some((main, self.row, self.col));
                if !save_cursor {
                    return;
                }
                self.row = 0;
                self.col = 0;
            }
            (false, true) => {
                if let Some((main, row, col)) = self.saved_main.take() {
                    self.grid = main;
                    if save_cursor {
                        self.row = row;
                        self.col = col;
                    }
                }
            }
            _ => {}
        }
        self.wrap_pending = false;
    }
}

/// The numbers of a CSI sequence ([`Screen::params`]).
struct Params {
    values: [usize; MAX_NUMBERS],
    len: usize,
}

/// The most numbers read from one CSI sequence; it is at most
/// [`MAX_PARAMS`] bytes, so at most 33 can be written.
const MAX_NUMBERS: usize = 33;

impl Params {
    fn first(&self) -> Option<usize> {
        self.get(0)
    }

    fn get(&self, index: usize) -> Option<usize> {
        (index < self.len).then(|| self.values[index])
    }

    fn all(&self) -> &[usize] {
        &self.values[..self.len]
    }
}

/// SGR parsing: a part that was not given (`38:2::1:2:3`).
const ABSENT: u32 = u32::MAX;
/// SGR parsing: `;` groups and `:` parts kept. The parameter string is at
/// most [`MAX_PARAMS`] bytes, so at most 33 groups can be written.
const MAX_GROUPS: usize = 33;
const MAX_PARTS: usize = 6;

/// [`Screen::resize`] for one grid: `shift` rows off the top (their text
/// returned, oldest first), then rows cut or added at the bottom, each row
/// cut or padded at its right.
fn fit_grid(grid: &mut Grid, cols: usize, rows: usize, shift: usize) -> Vec<String> {
    let gone: Vec<String> = grid
        .cells
        .drain(..shift.min(grid.cells.len()))
        .map(|row| line_text(&row))
        .collect();
    grid.cells.truncate(rows);
    for row in &mut grid.cells {
        // The left half of a wide character whose right half is cut off.
        if row.len() > cols && cols > 0 && row[cols].ch == CONTINUATION {
            row[cols - 1] = Cell::BLANK;
        }
        row.resize(cols, Cell::BLANK);
    }
    while grid.cells.len() < rows {
        grid.cells.push(vec![Cell::BLANK; cols]);
    }
    gone
}

fn line_text(row: &[Cell]) -> String {
    // Up to the last cell with text: one allocation, nothing to trim after.
    let end = row
        .iter()
        .rposition(|cell| cell.ch != ' ' && cell.ch != CONTINUATION)
        .map_or(0, |last| last + 1);
    let mut text = String::with_capacity(end);
    text.extend(
        row[..end]
            .iter()
            .filter(|cell| cell.ch != CONTINUATION)
            .map(|cell| cell.ch),
    );
    let trimmed = text.trim_end().len();
    text.truncate(trimmed);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(cols: u16, rows: u16, bytes: &[u8]) -> Screen {
        let mut screen = Screen::new(cols, rows);
        screen.feed(bytes);
        screen
    }

    #[test]
    fn plain_lines_and_scrollback() {
        let screen = screen(20, 3, b"one\r\ntwo\r\nthree\r\nfour\r\n");
        assert_eq!(screen.rows(), ["three", "four", ""]);
        assert_eq!(screen.lines(10), ["one", "two", "three", "four"]);
        assert_eq!(screen.lines(2), ["three", "four"]);
    }

    #[test]
    fn a_line_rewritten_in_place_reads_as_its_last_version() {
        // A spinner and a progress line, redrawn with \r and erase-line.
        let screen = screen(
            30,
            4,
            b"working |\r\x1b[Kworking /\r\x1b[Kworking -\r\x1b[2Kdone: 3 files\r\n",
        );
        assert_eq!(screen.lines(5), ["done: 3 files"]);
    }

    #[test]
    fn cursor_addressing_and_clearing_like_a_tui() {
        let screen = screen(
            20,
            5,
            b"\x1b[2J\x1b[1;1Htitle\x1b[3;5Hmiddle\x1b[5;1H> prompt\x1b[1;1H\x1b[Knew title\x1b[31mred\x1b[0m",
        );
        assert_eq!(
            screen.rows(),
            ["new titlered", "", "    middle", "", "> prompt"]
        );
    }

    #[test]
    fn colours_oscs_and_other_strings_leave_no_trace() {
        let screen = screen(
            40,
            2,
            b"\x1b]0;window title\x07\x1b]7501;state=idle\x1b\\\x1b[1;32mok\x1b[m \x1bP+q\x1b\\fine\x1b(B",
        );
        assert_eq!(screen.lines(2), ["ok fine"]);
    }

    #[test]
    fn the_alternate_screen_hides_and_restores_the_main_one() {
        let mut screen = screen(20, 3, b"shell line\r\n");
        screen.feed(b"\x1b[?1049h\x1b[Hfull screen app");
        assert_eq!(screen.lines(5), ["full screen app"]);
        screen.feed(b"\x1b[?1049l");
        assert_eq!(screen.lines(5), ["shell line"]);
    }

    #[test]
    fn wide_characters_take_two_cells_and_wrap() {
        let screen = screen(6, 3, "完成 ok✓\r\n試験試験".as_bytes());
        assert_eq!(screen.lines(5), ["完成 o", "k✓", "試験試", "験"]);
    }

    #[test]
    fn utf8_split_across_feeds_and_broken_bytes() {
        let bytes = "é✓".as_bytes();
        for cut in 0..=bytes.len() {
            let mut screen = Screen::new(10, 2);
            screen.feed(&bytes[..cut]);
            screen.feed(&bytes[cut..]);
            assert_eq!(screen.lines(1), ["é✓"], "cut at {cut}");
        }
        let screen = screen(10, 2, b"a\xffb\xe2(c");
        assert_eq!(screen.lines(1), ["a\u{fffd}b\u{fffd}(c"]);
    }

    #[test]
    fn scroll_regions_insert_and_delete() {
        let mut lines = screen(10, 4, b"a\r\nb\r\nc\r\nd");
        lines.feed(b"\x1b[2;3r\x1b[2;1H\x1b[M");
        assert_eq!(lines.rows(), ["a", "c", "", "d"]);
        lines.feed(b"\x1b[2;1H\x1b[L");
        assert_eq!(lines.rows(), ["a", "", "c", "d"]);
        lines.feed(b"\x1b[r\x1b[1;1H\x1b[2P");
        assert_eq!(lines.rows()[0], "");
        let inserted = screen(10, 2, b"abcdef\x1b[1;2H\x1b[2@");
        assert_eq!(inserted.rows()[0], "a  bcdef");
    }

    #[test]
    fn a_replay_that_starts_mid_sequence_does_not_derail() {
        let screen = screen(20, 2, b"5;1Hhalf a sequence\r\nnext");
        assert_eq!(screen.lines(2), ["5;1Hhalf a sequence", "next"]);
    }

    // ---------------------------------------------- *(step 7)* attributes

    fn style(screen: &Screen, row: usize, col: usize) -> Style {
        screen.row_cells(row)[col].style
    }

    fn fg(color: Color) -> Style {
        Style {
            fg: color,
            ..Style::default()
        }
    }

    #[test]
    fn the_sixteen_colours_and_their_resets() {
        let screen = screen(
            40,
            2,
            b"\x1b[31mr\x1b[42mg\x1b[39mx\x1b[49my\x1b[91mR\x1b[103mB\x1b[0mz\x1b[35;1mm\x1b[mn",
        );
        assert_eq!(style(&screen, 0, 0), fg(Color::Indexed(1)));
        assert_eq!(
            style(&screen, 0, 1),
            Style {
                fg: Color::Indexed(1),
                bg: Color::Indexed(2),
                flags: 0
            }
        );
        assert_eq!(
            style(&screen, 0, 2),
            Style {
                bg: Color::Indexed(2),
                ..Style::default()
            }
        );
        assert_eq!(style(&screen, 0, 3), Style::default());
        assert_eq!(style(&screen, 0, 4), fg(Color::Indexed(9)));
        assert_eq!(style(&screen, 0, 5).bg, Color::Indexed(11));
        assert_eq!(style(&screen, 0, 6), Style::default());
        assert_eq!(
            style(&screen, 0, 7),
            Style {
                fg: Color::Indexed(5),
                flags: BOLD,
                ..Style::default()
            }
        );
        // `CSI m` with no parameter is a reset.
        assert_eq!(style(&screen, 0, 8), Style::default());
        // The text is what it always was.
        assert_eq!(screen.lines(1), ["rgxyRBzmn"]);
    }

    #[test]
    fn indexed_and_true_colour_in_both_forms() {
        let screen = screen(
            40,
            2,
            b"\x1b[38;5;208ma\x1b[48;5;17mb\x1b[0m\x1b[38;2;10;20;30mc\x1b[48:2::1:2:3md\x1b[0m\x1b[38:5:99me\x1b[38:2:4:5:6mf\x1b[0;1;38;5;3;4mg",
        );
        assert_eq!(style(&screen, 0, 0).fg, Color::Indexed(208));
        assert_eq!(style(&screen, 0, 1).bg, Color::Indexed(17));
        assert_eq!(style(&screen, 0, 2).fg, Color::Rgb(10, 20, 30));
        assert_eq!(
            style(&screen, 0, 3),
            Style {
                fg: Color::Rgb(10, 20, 30),
                bg: Color::Rgb(1, 2, 3),
                flags: 0
            }
        );
        assert_eq!(style(&screen, 0, 4).fg, Color::Indexed(99));
        assert_eq!(style(&screen, 0, 5).fg, Color::Rgb(4, 5, 6));
        // Parameters after an extended colour are still read.
        assert_eq!(
            style(&screen, 0, 6),
            Style {
                fg: Color::Indexed(3),
                bg: Color::Default,
                flags: BOLD | UNDERLINE
            }
        );
        assert_eq!(screen.lines(1), ["abcdefg"]);
    }

    #[test]
    fn bold_dim_italic_underline_inverse_strike_on_and_off() {
        let screen = screen(
            40,
            2,
            b"\x1b[1ma\x1b[2mb\x1b[22mc\x1b[3md\x1b[23m\x1b[4me\x1b[4:0mf\x1b[4:3mg\x1b[24m\x1b[7mh\x1b[27m\x1b[9mi\x1b[29mj",
        );
        let flags: Vec<u8> = (0..10).map(|col| style(&screen, 0, col).flags).collect();
        assert_eq!(
            flags,
            [
                BOLD,
                BOLD | DIM,
                0,
                ITALIC,
                UNDERLINE,
                0,
                UNDERLINE,
                INVERSE,
                STRIKE,
                0
            ]
        );
    }

    #[test]
    fn wide_characters_carry_their_style_and_runs_split_on_width() {
        let screen = screen(20, 2, "\x1b[32mok 完成\x1b[0m end".as_bytes());
        let green = fg(Color::Indexed(2));
        // Both halves of a wide character have its style.
        assert_eq!(style(&screen, 0, 3), green);
        assert_eq!(screen.row_cells(0)[4].ch, '\0');
        assert_eq!(style(&screen, 0, 4), green);
        let runs = screen.runs(0);
        assert_eq!(
            runs,
            [
                Run {
                    text: "ok ".into(),
                    style: green,
                    wide: false
                },
                Run {
                    text: "完成".into(),
                    style: green,
                    wide: true
                },
                Run {
                    text: " end".into(),
                    style: Style::default(),
                    wide: false
                },
            ]
        );
        // A blank row has no runs; trailing default blanks are not sent.
        assert!(screen.runs(1).is_empty());
    }

    #[test]
    fn erasing_fills_with_the_background_and_cursor_saves_keep_the_pen() {
        let mut screen = screen(10, 2, b"\x1b[44mab\x1b[K");
        // Background colour erase: the rest of the row is blue.
        assert_eq!(style(&screen, 0, 9).bg, Color::Indexed(4));
        assert_eq!(style(&screen, 0, 9).fg, Color::Default);
        // A blue-backed blank row end is still sent (it is not plain).
        assert_eq!(screen.runs(0).len(), 1);
        assert_eq!(screen.runs(0)[0].text, "ab        ");
        screen.feed(b"\x1b[0m\x1b[2;1H\x1b[31m\x1b7\x1b[0mx\x1b8y");
        assert_eq!(style(&screen, 1, 0).fg, Color::Indexed(1), "restored pen");
        screen.feed(b"\x1b[?25l");
        assert!(!screen.cursor_visible());
        screen.feed(b"\x1b[?25h");
        assert!(screen.cursor_visible());
        assert_eq!(screen.size(), (10, 2));
    }

    /// What must hold after any input: the cursor and the scroll region on
    /// the screen, every row exactly as wide as the screen, the saved main
    /// screen the same size, the scrollback bounded.
    fn assert_invariants(screen: &Screen, context: &dyn Fn() -> String) {
        let ok = screen.rows >= 1
            && screen.cols >= 1
            && screen.cols <= MAX_COLS
            && screen.cols * screen.rows <= MAX_CELLS
            && screen.row < screen.rows
            && screen.col < screen.cols
            && screen.top <= screen.bottom
            && screen.bottom < screen.rows
            && screen.grid.cells.len() == screen.rows
            && screen.grid.cells.iter().all(|row| row.len() == screen.cols)
            && screen.saved_main.as_ref().is_none_or(|(main, row, col)| {
                main.cells.len() == screen.rows
                    && main.cells.iter().all(|cells| cells.len() == screen.cols)
                    && *row < screen.rows
                    && *col < screen.cols
            })
            && screen.scrollback.len() <= MAX_SCROLLBACK
            && screen.params.len() <= MAX_PARAMS;
        assert!(ok, "invariants broken after {}", context());
    }

    /// xorshift64*: deterministic, no dependency.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }

        fn below(&mut self, bound: usize) -> usize {
            (self.next() % bound as u64) as usize
        }
    }

    /// One generated piece of output: mostly CSI sequences with hostile
    /// parameters (0, 1, the screen size and one past it, digit strings far
    /// past `usize::MAX`, missing and extra ones) and every final byte, mixed
    /// with the other escapes, controls and text a program prints.
    fn generated(rng: &mut Rng, cols: usize, rows: usize, out: &mut Vec<u8>) {
        out.clear();
        let number = |rng: &mut Rng| -> String {
            match rng.below(12) {
                0 => String::new(),
                1 => "0".into(),
                2 => "1".into(),
                3 => cols.to_string(),
                4 => rows.to_string(),
                5 => (cols + 1).to_string(),
                6 => (rows + 1).to_string(),
                7 => "99999999999999999999".into(),
                8 => usize::MAX.to_string(),
                9 => "9".repeat(1 + rng.below(70)),
                10 => format!("{}:{}", rng.below(300), rng.below(300)),
                _ => rng.below(70_000).to_string(),
            }
        };
        match rng.below(10) {
            0..=5 => {
                out.extend_from_slice(b"\x1b[");
                match rng.below(8) {
                    0 => out.push(b'?'),
                    1 => out.push(b'>'),
                    _ => {}
                }
                let count = rng.below(6);
                for index in 0..count {
                    if index > 0 {
                        out.push(b';');
                    }
                    out.extend_from_slice(number(rng).as_bytes());
                }
                if rng.below(10) == 0 {
                    out.extend(std::iter::repeat_n(b';', 1 + rng.below(40)));
                }
                if rng.below(20) == 0 {
                    out.push(b' ');
                }
                out.push(0x40 + rng.below(0x3f) as u8);
            }
            6 => {
                let modes: [&[u8]; 6] = [b"1049", b"47", b"1047", b"25", b"2004", b"1049;25"];
                out.extend_from_slice(b"\x1b[?");
                out.extend_from_slice(modes[rng.below(modes.len())]);
                out.push(if rng.below(2) == 0 { b'h' } else { b'l' });
            }
            7 => {
                let escapes: [&[u8]; 10] = [
                    b"\x1b7",
                    b"\x1b8",
                    b"\x1bD",
                    b"\x1bE",
                    b"\x1bM",
                    b"\x1bc",
                    b"\x1b(B",
                    b"\x1b]0;title\x07",
                    b"\x1b]7501;state=idle\x1b\\",
                    b"\x1bP+q\x1b\\",
                ];
                out.extend_from_slice(escapes[rng.below(escapes.len())]);
            }
            8 => {
                let controls: [&[u8]; 6] = [b"\r", b"\n", b"\t", b"\x08", b"\x0b", b"\x1b"];
                out.extend_from_slice(controls[rng.below(controls.len())]);
            }
            _ => {
                let texts: [&str; 6] = ["x", "hello ", "完成", "é✓", "試験試験試験", "\u{fffd}a"];
                out.extend_from_slice(texts[rng.below(texts.len())].as_bytes());
                if rng.below(4) == 0 {
                    // A broken UTF-8 byte or a lone lead byte.
                    out.push([0xff, 0xe2, 0x80, 0xc3][rng.below(4)]);
                }
            }
        }
    }

    #[test]
    fn hostile_sequences_never_panic_and_keep_the_screen_whole() {
        // The sequence the review found: a column then an erase of
        // `usize::MAX` characters.
        let mut screen = Screen::new(80, 24);
        screen.feed(b"\x1b[5G\x1b[99999999999999999999X");
        screen.feed(b"\x1b[99999999999999999999B\x1b[99999999999999999999C");
        screen.feed(b"\x1b[99999999999999999999E\x1b[99999999999999999999e");
        screen.feed(b"\x1b[99999999999999999999a\x1b[99999999999999999999@");
        assert_invariants(&screen, &|| "the reported sequence".into());
        assert_eq!(screen.cursor(), (23, 79));

        let sizes: [(u16, u16); 8] = [
            (1, 1),
            (1, 5),
            (5, 1),
            (2, 2),
            (3, 7),
            (10, 4),
            (80, 24),
            (132, 50),
        ];
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut piece = Vec::new();
        let mut fed = 0;
        for &(cols, rows) in &sizes {
            for _ in 0..8 {
                let mut screen = Screen::new(cols, rows);
                for step in 0..5_000 {
                    generated(&mut rng, usize::from(cols), usize::from(rows), &mut piece);
                    screen.feed(&piece);
                    fed += 1;
                    if step % 7 == 0 {
                        assert_invariants(&screen, &|| {
                            format!(
                                "{cols}x{rows}, step {step}: {:?}",
                                String::from_utf8_lossy(&piece)
                            )
                        });
                        let _ = screen.lines(10);
                        let _ = screen.runs(screen.cursor().0);
                    }
                }
                assert_invariants(&screen, &|| format!("{cols}x{rows}, end"));
            }
        }
        assert!(fed >= 300_000, "{fed}");
    }

    #[test]
    fn a_resize_keeps_the_screen() {
        // Wider and taller: the text stays where it was, new room is blank.
        let mut wide = screen(10, 3, b"one\r\ntwo\x1b[31mX");
        wide.resize(20, 5);
        assert_eq!(wide.size(), (20, 5));
        assert_eq!(wide.rows(), ["one", "twoX", "", "", ""]);
        assert_eq!(wide.cursor(), (1, 4));
        wide.feed(b"Y");
        assert_eq!(wide.rows()[1], "twoXY");

        // Shorter with the cursor low: the top rows go to the scrollback.
        let mut short = screen(10, 4, b"a\r\nb\r\nc\r\nd");
        short.resize(10, 2);
        assert_eq!(short.rows(), ["c", "d"]);
        assert_eq!(short.cursor(), (1, 1));
        assert_eq!(short.lines(10), ["a", "b", "c", "d"]);

        // Shorter with the cursor high: the bottom rows go.
        let mut top = screen(10, 4, b"a\r\nb\r\nc\x1b[1;1H");
        top.resize(10, 2);
        assert_eq!(top.rows(), ["a", "b"]);
        assert_eq!(top.cursor(), (0, 0));

        // Narrower: rows cut at the right, a wide character cut in half
        // is blank, the cursor held on the screen.
        let mut narrow = screen(10, 2, "abc你\r\nhello".as_bytes());
        narrow.resize(4, 2);
        assert_eq!(narrow.rows(), ["abc", "hell"]);
        assert_eq!(narrow.cursor(), (1, 3));

        // On the alternate screen, the main one is kept at the new size.
        let mut alt = screen(10, 3, b"main\x1b[?1049hfull");
        alt.resize(12, 2);
        assert_eq!(alt.rows()[0], "full");
        alt.feed(b"\x1b[?1049l");
        assert_eq!(alt.rows()[0], "main");
        assert_eq!(alt.size(), (12, 2));
    }

    #[test]
    fn random_resizes_keep_the_invariants() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mut piece = Vec::new();
        let mut screen = Screen::new(80, 24);
        for step in 0..20_000 {
            if step % 50 == 0 {
                let cols = (rng.next() % 140 + 1) as u16;
                let rows = (rng.next() % 60 + 1) as u16;
                screen.resize(cols, rows);
                assert_invariants(&screen, &|| {
                    format!("step {step}: resized to {cols}x{rows}")
                });
            }
            let (cols, rows) = screen.size();
            generated(&mut rng, usize::from(cols), usize::from(rows), &mut piece);
            screen.feed(&piece);
            if step % 7 == 0 {
                assert_invariants(&screen, &|| format!("step {step}"));
            }
        }
    }

    #[test]
    fn a_screen_never_allocates_past_its_limit() {
        let huge = Screen::new(u16::MAX, u16::MAX);
        let (cols, rows) = huge.size();
        assert_eq!(usize::from(cols), MAX_COLS);
        assert!(usize::from(cols) * usize::from(rows) <= MAX_CELLS);
        assert_eq!(huge.grid.cells.len(), usize::from(rows));
        // The page's largest terminal is kept whole.
        assert_eq!(Screen::new(1000, 500).size(), (1000, 500));
        // A tall narrow screen (the page's rendering of a run's output).
        assert_eq!(Screen::new(10, 60_000).size(), (10, 60_000));
        assert_eq!(Screen::new(0, 0).size(), (1, 1));
        // A full reset keeps the clamped size.
        let mut reset = Screen::new(u16::MAX, 3);
        reset.feed(b"\x1bc");
        assert_eq!(reset.size(), (1000, 3));
    }

    #[test]
    fn plain_text_readers_see_no_difference() {
        // `peek` and the TUI read text: colour changes inside a word do not
        // split it, and scrollback is the plain text.
        let mut screen = screen(12, 2, b"\x1b[1;31mre\x1b[32mady\x1b[0m\r\n");
        screen.feed(b"two\r\nthree\r\n");
        assert_eq!(screen.lines(5), ["ready", "two", "three"]);
    }
}
