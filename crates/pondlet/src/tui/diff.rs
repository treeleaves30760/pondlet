//! Writing frames: the first one whole, every later one as the cells that
//! changed, inside synchronized output (`ESC [ ? 2026 h` … `l`), so a
//! terminal that supports it shows the update at once and one that does
//! not ignores the mode. A one-cell change writes one cursor move, one
//! style and one character - not the frame.
//!
//! The frame may be larger than the terminal (it is laid out for at least
//! 40 × 10); only the cells inside the terminal are written, and autowrap
//! is off, so nothing scrolls.

use std::fmt::Write as _;

use super::frame::{Cell, Color, Frame, Style};

pub const SYNC_BEGIN: &str = "\x1b[?2026h";
pub const SYNC_END: &str = "\x1b[?2026l";

/// The SGR sequence for `style`, from a reset.
pub fn sgr(style: Style, color: bool) -> String {
    let mut out = String::from("\x1b[0");
    if style.bold {
        out.push_str(";1");
    }
    if style.dim {
        out.push_str(";2");
    }
    if style.underline {
        out.push_str(";4");
    }
    if style.reverse {
        out.push_str(";7");
    }
    if color {
        match style.fg {
            Color::Default => {}
            Color::Ansi(n) if n < 8 => {
                let _ = write!(out, ";{}", 30 + u16::from(n));
            }
            Color::Ansi(n) => {
                let _ = write!(out, ";{}", 90 + u16::from(n.min(15) - 8));
            }
            Color::Idx(n) => {
                let _ = write!(out, ";38;5;{n}");
            }
        }
        match style.bg {
            Color::Default => {}
            Color::Ansi(n) if n < 8 => {
                let _ = write!(out, ";{}", 40 + u16::from(n));
            }
            Color::Ansi(n) => {
                let _ = write!(out, ";{}", 100 + u16::from(n.min(15) - 8));
            }
            Color::Idx(n) => {
                let _ = write!(out, ";48;5;{n}");
            }
        }
    }
    out.push('m');
    out
}

/// What to write to turn `prev` into `next` on a terminal of `cols` ×
/// `rows`. `prev` of another size (or none) repaints everything. Empty when
/// nothing changed.
pub fn paint<A>(
    prev: Option<&Frame<A>>,
    next: &Frame<A>,
    cols: u16,
    rows: u16,
    color: bool,
) -> String {
    let cols = cols.min(next.w);
    let rows = rows.min(next.h);
    let full = prev.is_none_or(|prev| prev.w != next.w || prev.h != next.h);
    let mut out = String::new();
    // The cursor and style as the terminal has them; None: unknown.
    let mut cursor: Option<(u16, u16)> = None;
    let mut current: Option<Style> = None;
    if full {
        out.push_str("\x1b[0m\x1b[2J");
        current = Some(Style::PLAIN);
    }
    let differs =
        |x: u16, y: u16| full || prev.is_none_or(|prev| prev.cell(x, y) != next.cell(x, y));
    for y in 0..rows {
        let mut x = 0;
        while x < cols {
            if !differs(x, y) {
                x += 1;
                continue;
            }
            // A changed right half is written from its left half.
            let mut start = x;
            if next.cell(start, y).ch == '\0' && start > 0 {
                start -= 1;
            }
            // The run: changed cells, and gaps of up to three unchanged
            // ones (cheaper to rewrite than to move the cursor over).
            let mut end = x + 1;
            let mut gap = 0;
            let mut scan = end;
            while scan < cols {
                if differs(scan, y) {
                    end = scan + 1;
                    gap = 0;
                } else {
                    gap += 1;
                    if gap > 3 {
                        break;
                    }
                }
                scan += 1;
            }
            // Never end on the left half of a wide character.
            if end < cols && next.cell(end, y).ch == '\0' {
                end += 1;
            }
            if cursor != Some((start, y)) {
                let _ = write!(out, "\x1b[{};{}H", y + 1, start + 1);
            }
            let mut col = start;
            while col < end {
                let cell: Cell = next.cell(col, y);
                if current != Some(cell.style) {
                    out.push_str(&sgr(cell.style, color));
                    current = Some(cell.style);
                }
                if cell.ch == '\0' {
                    // An orphaned right half (its left half is outside the
                    // run): a space keeps the columns.
                    out.push(' ');
                    col += 1;
                    continue;
                }
                let width = next.glyphs.cells(cell.ch).max(1) as u16;
                if col + width > cols {
                    // A wide character cut by the terminal's edge.
                    out.push(' ');
                    col += 1;
                    continue;
                }
                out.push(cell.ch);
                col += width;
            }
            cursor = Some((col, y));
            x = end.max(col);
        }
    }
    if out.is_empty() {
        return out;
    }
    if current != Some(Style::PLAIN) {
        out.push_str("\x1b[0m");
    }
    format!("{SYNC_BEGIN}{out}{SYNC_END}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::glyphs::Glyphs;

    fn frame(rows: &[&str]) -> Frame<()> {
        let w = rows
            .iter()
            .map(|row| row.chars().count())
            .max()
            .unwrap_or(0) as u16;
        let mut frame = Frame::new(w, rows.len() as u16, Glyphs::unicode());
        for (y, row) in rows.iter().enumerate() {
            frame.put(0, y as u16, row, Style::PLAIN, w);
        }
        frame
    }

    #[test]
    fn nothing_changed_writes_nothing() {
        let a = frame(&["hello", "world"]);
        assert_eq!(paint(Some(&a), &a, 5, 2, true), "");
    }

    #[test]
    fn a_one_cell_change_writes_one_cell() {
        let a = frame(&["hello", "world", "again"]);
        let mut b = a.clone();
        b.put(2, 1, "R", Style::PLAIN, 5);
        let out = paint(Some(&a), &b, 5, 3, true);
        assert_eq!(out, "\x1b[?2026h\x1b[2;3H\x1b[0mR\x1b[?2026l");
        assert!(out.len() < 32, "{} bytes", out.len());
    }

    #[test]
    fn the_first_frame_is_whole_and_clipped_to_the_terminal() {
        let b = frame(&["abcdef", "ghijkl", "mnopqr"]);
        let out = paint(None, &b, 4, 2, true);
        assert!(out.starts_with("\x1b[?2026h\x1b[0m\x1b[2J"), "{out:?}");
        assert!(out.contains("abcd") && out.contains("ghij"), "{out:?}");
        assert!(!out.contains("ef") && !out.contains("mn"), "{out:?}");
    }

    #[test]
    fn styles_are_written_once_per_change_and_colour_can_be_off() {
        let a = frame(&["....."]);
        let mut b = a.clone();
        let red = Style::fg(Color::Ansi(1)).bold();
        b.put(0, 0, "ab", red, 5);
        let out = paint(Some(&a), &b, 5, 1, true);
        assert_eq!(out.matches("\x1b[0;1;31m").count(), 1, "{out:?}");
        let plain = paint(Some(&a), &b, 5, 1, false);
        assert!(
            plain.contains("\x1b[0;1m") && !plain.contains("31"),
            "{plain:?}"
        );
    }

    #[test]
    fn a_changed_wide_character_is_written_whole() {
        let a = frame(&["試験ab"]);
        let mut b = a.clone();
        b.put(2, 0, "完", Style::PLAIN, 6);
        let out = paint(Some(&a), &b, 6, 1, true);
        assert!(out.contains("\x1b[1;3H\x1b[0m完"), "{out:?}");
        // A wide character cut by the edge becomes a space.
        let out = paint(None, &a, 3, 1, true);
        assert!(out.contains("試 "), "{out:?}");
    }
}
