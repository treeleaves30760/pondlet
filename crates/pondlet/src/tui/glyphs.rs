//! The glyphs the TUI's own chrome draws, and how wide this terminal draws
//! them.
//!
//! Most of them (`● ◆ ○ ✓ ─ │ ╭ … ▌`) are East Asian *Ambiguous*: one cell
//! in most terminals, two in one set up for CJK. A box drawn with two-cell
//! corners is out of line and every click lands in the wrong place, so at
//! start the TUI asks the terminal: it prints each glyph at column 1 of row
//! 2 and asks where the cursor went (`ESC [ 6 n`, answered `ESC [ 2 ; col
//! R`), all in one write with one 200 ms timeout. Row 2, because a report
//! for row 1 (`ESC [ 1 ; 2 R`) is also Shift-F3. A glyph measured two cells
//! wide is drawn as its ASCII stand-in - every glyph has one. A terminal
//! that does not answer keeps the usual glyphs.
//!
//! `PONDLET_TUI_GLYPHS` overrides the probe: `unicode` draws the usual
//! glyphs, `ascii` the stand-ins, without asking.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use unicode_width::UnicodeWidthChar;

/// Every non-ASCII glyph the chrome draws. Text from agents is measured,
/// not substituted.
pub const PROBED: &str = "●◆○✓─│╭╮╰╯┐┌┘└├▌▾▸…✉⏎█·—→↑↓✕";

/// The probe's row: see the module documentation.
pub const PROBE_ROW: u16 = 2;
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(200);

/// What the probe learned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Glyphs {
    /// Glyphs this terminal draws two cells wide: drawn as ASCII instead.
    pub wide: BTreeSet<char>,
    /// Every glyph is drawn as ASCII although none was measured wide (the
    /// `ascii` override): an agent's `·` or `→` is still one cell.
    pub stand_ins: bool,
    /// Most ambiguous glyphs came back wide: count every ambiguous
    /// character in content (an agent's text) as two cells too.
    pub ambiguous_wide: bool,
}

impl Glyphs {
    /// The usual glyphs.
    pub fn unicode() -> Self {
        Self::default()
    }

    /// Every glyph as its ASCII stand-in (`PONDLET_TUI_GLYPHS=ascii`, for
    /// a terminal whose font lacks them). Text from agents keeps its usual
    /// widths: a terminal set up for CJK is found by the probe, not by this.
    pub fn ascii() -> Self {
        Self {
            wide: BTreeSet::new(),
            stand_ins: true,
            ambiguous_wide: false,
        }
    }

    /// From measured widths: (glyph, cells).
    pub fn from_widths(widths: &[(char, u16)]) -> Self {
        let wide: BTreeSet<char> = widths
            .iter()
            .filter(|(_, cells)| *cells >= 2)
            .map(|(glyph, _)| *glyph)
            .collect();
        let ambiguous: Vec<bool> = widths
            .iter()
            .filter(|(glyph, _)| is_ambiguous(*glyph))
            .map(|(_, cells)| *cells >= 2)
            .collect();
        let ambiguous_wide = !ambiguous.is_empty()
            && ambiguous.iter().filter(|wide| **wide).count() * 2 > ambiguous.len();
        Self {
            wide,
            stand_ins: false,
            ambiguous_wide,
        }
    }

    /// `glyph`, or `ascii` when any character of `glyph` draws two cells
    /// wide here.
    pub fn g<'a>(&self, glyph: &'a str, ascii: &'a str) -> &'a str {
        if self.stand_ins && !glyph.is_ascii() {
            return ascii;
        }
        if self.wide.is_empty() || !glyph.chars().any(|c| self.wide.contains(&c)) {
            glyph
        } else {
            ascii
        }
    }

    /// How many cells `c` takes in this terminal (0 for a control or a
    /// combining character).
    pub fn cells(&self, c: char) -> usize {
        if self.wide.contains(&c) {
            return 2;
        }
        if self.ambiguous_wide {
            c.width_cjk().unwrap_or(0)
        } else {
            c.width().unwrap_or(0)
        }
    }

    pub fn width(&self, text: &str) -> usize {
        text.chars().map(|c| self.cells(c)).sum()
    }

    /// The setting the environment variable asks for, if any.
    pub fn from_env(value: Option<&str>) -> Option<Self> {
        match value.map(str::trim) {
            Some("unicode") => Some(Self::unicode()),
            Some("ascii") => Some(Self::ascii()),
            _ => None,
        }
    }
}

/// Whether `c` is East Asian Ambiguous (narrow, but wide in CJK setups).
pub fn is_ambiguous(c: char) -> bool {
    c.width() != c.width_cjk()
}

/// The bytes that ask: each glyph at column 1 of the probe row, followed by
/// a cursor position request; then the row is cleared.
pub fn probe_request() -> String {
    let mut out = format!("\x1b[{PROBE_ROW};1H");
    for glyph in PROBED.chars() {
        out.push('\r');
        out.push(glyph);
        out.push_str("\x1b[6n");
    }
    out.push_str("\r\x1b[2K");
    out
}

/// Pulls every cursor position report for the probe row out of `input`,
/// returning their columns and leaving everything else (keys typed during
/// the probe) in place.
pub fn take_reports(input: &mut Vec<u8>) -> Vec<u16> {
    let mut columns = Vec::new();
    let mut rest = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        if let Some((row, col, length)) = parse_report(&input[index..])
            && row == PROBE_ROW
        {
            columns.push(col);
            index += length;
            continue;
        }
        rest.push(input[index]);
        index += 1;
    }
    *input = rest;
    columns
}

/// `ESC [ row ; col R` at the start of `bytes`: (row, col, length).
fn parse_report(bytes: &[u8]) -> Option<(u16, u16, usize)> {
    if bytes.len() < 6 || bytes[0] != 0x1b || bytes[1] != b'[' {
        return None;
    }
    let mut index = 2;
    let number = |index: &mut usize| -> Option<u16> {
        let start = *index;
        let mut value: u32 = 0;
        while *index < bytes.len() && bytes[*index].is_ascii_digit() && *index - start < 5 {
            value = value * 10 + u32::from(bytes[*index] - b'0');
            *index += 1;
        }
        (*index > start).then(|| u16::try_from(value).unwrap_or(u16::MAX))
    };
    let row = number(&mut index)?;
    if bytes.get(index) != Some(&b';') {
        return None;
    }
    index += 1;
    let col = number(&mut index)?;
    (bytes.get(index) == Some(&b'R')).then_some((row, col, index + 1))
}

/// Runs the probe: writes the request with `write`, reads input with
/// `read` (which waits at most the time it is given) until every glyph is
/// answered or the timeout passes. Returns the glyphs, and the input that
/// was not a reply.
pub fn probe(
    mut write: impl FnMut(&[u8]),
    mut read: impl FnMut(Duration) -> Option<Vec<u8>>,
) -> (Glyphs, Vec<u8>) {
    let glyphs: Vec<char> = PROBED.chars().collect();
    write(probe_request().as_bytes());
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let mut pending = Vec::new();
    let mut columns = Vec::new();
    while columns.len() < glyphs.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match read(left) {
            Some(bytes) => {
                pending.extend_from_slice(&bytes);
                columns.extend(take_reports(&mut pending));
            }
            None => break,
        }
    }
    if columns.len() != glyphs.len() || columns.iter().any(|col| !(2..=3).contains(col)) {
        return (Glyphs::unicode(), pending);
    }
    let widths: Vec<(char, u16)> = glyphs
        .into_iter()
        .zip(columns)
        .map(|(glyph, col)| (glyph, col - 1))
        .collect();
    (Glyphs::from_widths(&widths), pending)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_glyph_gets_its_stand_in_and_others_stay() {
        let glyphs = Glyphs::from_widths(&[('●', 2), ('─', 1)]);
        assert_eq!(glyphs.g("●", "*"), "*");
        assert_eq!(glyphs.g("─", "-"), "─");
        assert_eq!(glyphs.cells('●'), 2);
        let ascii = Glyphs::ascii();
        assert_eq!(ascii.g("╭", "+"), "+");
        // Only the chrome is replaced; an agent's `·` stays one cell.
        assert!(!ascii.ambiguous_wide);
        assert!(
            Glyphs::from_widths(&PROBED.chars().map(|glyph| (glyph, 2)).collect::<Vec<_>>())
                .ambiguous_wide
        );
        // CJK text is two cells either way.
        assert_eq!(Glyphs::unicode().width("試験"), 4);
    }

    #[test]
    fn replies_are_taken_out_and_keys_are_kept() {
        let mut input = b"q\x1b[2;2R\x1b[1;2Rx\x1b[2;3R".to_vec();
        assert_eq!(take_reports(&mut input), [2, 3]);
        // A row-1 report is Shift-F3: a key, left for the key parser.
        assert_eq!(input, b"q\x1b[1;2Rx");
    }

    #[test]
    fn the_probe_measures_each_glyph() {
        let count = PROBED.chars().count();
        let mut replies: Vec<u8> = Vec::new();
        for (index, _) in PROBED.chars().enumerate() {
            // The first glyph is wide, the rest narrow.
            let col = if index == 0 { 3 } else { 2 };
            replies.extend_from_slice(format!("\x1b[2;{col}R").as_bytes());
        }
        replies.extend_from_slice(b"j");
        let mut given = Some(replies);
        let mut written = Vec::new();
        let (glyphs, rest) = probe(|bytes| written.extend_from_slice(bytes), |_| given.take());
        assert_eq!(glyphs.wide.len(), 1, "{count} glyphs");
        assert_eq!(glyphs.g("●", "*"), "*");
        assert_eq!(rest, b"j");
        assert!(String::from_utf8(written).unwrap().contains("\x1b[6n"));
        // No answer: the usual glyphs.
        let (glyphs, _) = probe(|_| {}, |_| None);
        assert_eq!(glyphs, Glyphs::unicode());
        assert_eq!(Glyphs::from_env(Some("ascii")).unwrap().g("◆", "!"), "!");
        assert!(Glyphs::from_env(Some("maybe")).is_none());
    }
}
