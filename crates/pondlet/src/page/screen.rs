//! A terminal's screen as rows for the page (design 6.6): the daemon
//! interprets the terminal's output with its own screen model
//! ([`pondlet_term::screen::Screen`]) and sends what is on the screen, so the
//! page needs no terminal emulator and cannot disagree with `peek`.
//!
//! # Rows on the wire
//!
//! A frame ([`ServerFrame::Screen`]) carries the terminal's size, the
//! cursor (absent while the program hides it) and rows, each as runs of
//! text drawn alike ([`Run`]: the colours as indexes or `#rrggbb`, the
//! attribute bits, and `WIDE` for a run of characters two cells wide). The
//! first frame, a frame after a new size and a frame after falling behind
//! are `full`: every row. Any other carries only the rows whose runs differ
//! from what this client was last sent - the diff is against what was
//! *sent*, not against the previous state, so a client that was sent
//! nothing for a while gets one frame with everything that changed meanwhile
//! and never a backlog.
//!
//! # Coalescing
//!
//! [`ScreenModel::frame`] is called by whoever is about to write: the page's
//! writer composes a frame only when it can send one (and at most one per
//! [`FRAME_INTERVAL`] per stream), so output that arrives faster than a page
//! reads is folded into the next frame - the latest screen wins.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pondlet_core::{BackendEvent, Change, RecvError};
use pondlet_term::screen::{self, Color, Screen, Style};

use crate::protocol::{Run, RunColor, ScreenLine, ServerFrame, run_flags};

use super::{Host, Terminal};

/// At most one frame per stream in this long: a display's frame.
pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// How long a screen stream waits for output before it looks whether its
/// client is still there (as `preview`): an idle terminal on show costs the
/// daemon one wake per this.
pub const IDLE_CHECK: Duration = Duration::from_secs(30);

/// What was last sent to one client.
struct Sent {
    cols: u16,
    rows: u16,
    lines: Vec<Vec<Run>>,
    cursor: Option<[u16; 2]>,
}

/// One client's view of one terminal.
pub struct ScreenModel {
    screen: Screen,
    sent: Option<Sent>,
    /// Output arrived since the last frame was composed.
    changed: bool,
}

fn color(color: Color) -> Option<RunColor> {
    match color {
        Color::Default => None,
        Color::Indexed(index) => Some(RunColor::Index(index)),
        Color::Rgb(r, g, b) => Some(RunColor::Rgb(r, g, b)),
    }
}

fn flags(style: &Style, wide: bool) -> u8 {
    let mut out = 0;
    for (bit, flag) in [
        (screen::BOLD, run_flags::BOLD),
        (screen::DIM, run_flags::DIM),
        (screen::ITALIC, run_flags::ITALIC),
        (screen::UNDERLINE, run_flags::UNDERLINE),
        (screen::INVERSE, run_flags::INVERSE),
        (screen::STRIKE, run_flags::STRIKE),
    ] {
        if style.flags & bit != 0 {
            out |= flag;
        }
    }
    if wide {
        out |= run_flags::WIDE;
    }
    out
}

/// One row of `screen` as wire runs.
pub fn row_runs(screen: &Screen, row: usize) -> Vec<Run> {
    screen
        .runs(row)
        .into_iter()
        .map(|run| Run {
            fg: color(run.style.fg),
            bg: color(run.style.bg),
            flags: flags(&run.style, run.wide),
            text: run.text,
        })
        .collect()
}

/// The most cells [`output_rows`] gives the screen model: a bound on the
/// memory one panel's output can take (1 MiB of output at 1,000 columns).
const OUTPUT_CELLS: usize = 1_000_000;

/// *(step 12)* A program's output (a mod's `ansi` panel) as the screen
/// model reads it at `cols` columns: rows of styled runs, as a `screen`
/// frame carries them, with the trailing blank rows left out. A lone `\n`
/// is a new line (a program's output, not a terminal's). Rows that scroll
/// off a screen as tall as the output can wrap to are the oldest, as in a
/// terminal; the screen is at most [`OUTPUT_CELLS`] cells.
pub fn output_rows(text: &str, cols: u16) -> Vec<Vec<Run>> {
    let cols = cols.clamp(10, 1000);
    let mut bytes = Vec::with_capacity(text.len() + 64);
    let mut previous = 0u8;
    for &byte in text.as_bytes() {
        if byte == b'\n' && previous != b'\r' {
            bytes.push(b'\r');
        }
        bytes.push(byte);
        previous = byte;
    }
    // Room for every line, and for every line wrapping (escape sequences
    // count as printed text here: an over-estimate, never short).
    let lines = text.matches('\n').count() + 1;
    let wraps = text.len() / usize::from(cols);
    let most = (OUTPUT_CELLS / usize::from(cols)).max(1);
    let rows = (lines + wraps + 1).min(most).min(usize::from(u16::MAX));
    let mut screen = Screen::new(cols, u16::try_from(rows).unwrap_or(u16::MAX));
    screen.feed(&bytes);
    let mut out: Vec<Vec<Run>> = (0..rows).map(|row| row_runs(&screen, row)).collect();
    while out.last().is_some_and(|runs| {
        runs.iter()
            .all(|run| run.text.trim().is_empty() && run.bg.is_none())
    }) {
        out.pop();
    }
    out
}

impl ScreenModel {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            screen: Screen::new(cols, rows),
            sent: None,
            changed: true,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.screen.feed(bytes);
        self.changed = true;
    }

    /// A new size: the screen is resized the way a terminal resizes, its
    /// content kept ([`Screen::resize`]); the next frame is full.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.screen.resize(cols, rows);
        self.changed = true;
    }

    /// Output that cannot be followed (the client fell behind): start
    /// afresh; the next frame is full.
    pub fn reset(&mut self, cols: u16, rows: u16) {
        self.screen = Screen::new(cols, rows);
        self.sent = None;
        self.changed = true;
    }

    pub fn size(&self) -> (u16, u16) {
        self.screen.size()
    }

    /// Whether a frame may be due (output arrived, or nothing was sent).
    pub fn pending(&self) -> bool {
        self.changed || self.sent.is_none()
    }

    /// The frame that brings this client from what it was sent to what is
    /// on the screen now, or `None` when nothing it can see changed.
    pub fn frame(&mut self) -> Option<ServerFrame> {
        if !self.pending() {
            return None;
        }
        self.changed = false;
        let (cols, rows) = self.screen.size();
        let lines: Vec<Vec<Run>> = (0..usize::from(rows))
            .map(|row| row_runs(&self.screen, row))
            .collect();
        let cursor = self.screen.cursor_visible().then(|| {
            let (row, col) = self.screen.cursor();
            [
                u16::try_from(row).unwrap_or(u16::MAX),
                u16::try_from(col).unwrap_or(u16::MAX),
            ]
        });
        let full = self
            .sent
            .as_ref()
            .is_none_or(|sent| sent.cols != cols || sent.rows != rows);
        let changed: Vec<ScreenLine> = match &self.sent {
            Some(sent) if !full => lines
                .iter()
                .enumerate()
                .filter(|(index, runs)| sent.lines.get(*index) != Some(runs))
                .map(|(index, runs)| (index as u16, runs.clone()))
                .collect(),
            _ => lines
                .iter()
                .enumerate()
                .map(|(index, runs)| (index as u16, runs.clone()))
                .collect(),
        };
        let cursor_moved = self.sent.as_ref().is_none_or(|sent| sent.cursor != cursor);
        if !full && changed.is_empty() && !cursor_moved {
            return None;
        }
        self.sent = Some(Sent {
            cols,
            rows,
            lines,
            cursor,
        });
        Some(ServerFrame::Screen {
            cols,
            rows,
            full,
            cursor,
            lines: changed,
        })
    }
}

/// How following a terminal ended.
pub enum Ended {
    /// The program ended.
    Exit,
    /// The client went away, or the daemon or the page is stopping.
    Stopped,
    /// The terminal could not be followed again after falling behind.
    Failed(String),
}

/// Follows `source`'s output into `model` until it ends or `stop` is set,
/// calling `changed` after each batch of output (everything already
/// waiting is read first, so a flood is one batch). Waits on the output
/// itself; with none, wakes once per [`IDLE_CHECK`] to look at `stop`.
///
/// A resize wakes it too: the stream is one told of resizes
/// ([`pondlet_core::Backend::subscribe_resizes`]), whose empty chunk follows
/// the `Resized` event, so the model takes the new size - its content kept -
/// and a full frame at that size goes out at once, whether or not the
/// program redraws (ConPTY does; a Unix program that ignores `SIGWINCH`
/// prints nothing).
pub fn follow(
    host: &dyn Host,
    source: Terminal,
    model: &Mutex<ScreenModel>,
    stop: &AtomicBool,
    mut changed: impl FnMut() -> bool,
) -> Ended {
    fn lock(model: &Mutex<ScreenModel>) -> std::sync::MutexGuard<'_, ScreenModel> {
        model
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    let Terminal {
        id,
        mut stream,
        events,
        ..
    } = source;
    if !stream.replay.is_empty() {
        lock(model).feed(&stream.replay);
    }
    if !changed() {
        return Ended::Stopped;
    }
    loop {
        if stop.load(Ordering::SeqCst) || host.stopping() {
            return Ended::Stopped;
        }
        let first = match stream.recv_timeout(IDLE_CHECK) {
            Ok(chunk) => chunk,
            Err(RecvError::Timeout) => continue,
            Err(RecvError::Closed) => return Ended::Exit,
            Err(RecvError::Lagged) => {
                // Too far behind the terminal: follow it afresh, from its
                // replay, and send the whole screen.
                match host.resubscribe(&id) {
                    Ok(fresh) => {
                        stream = fresh;
                        let mut model = lock(model);
                        let (cols, rows) = model.size();
                        model.reset(cols, rows);
                        model.feed(&stream.replay);
                    }
                    Err(error) => return Ended::Failed(error),
                }
                if !changed() {
                    return Ended::Stopped;
                }
                continue;
            }
        };
        {
            let mut model = lock(model);
            // A resize comes before the output that redraws for it (and
            // an empty chunk is only the wake that follows a resize).
            if let Some(events) = &events {
                while let Ok(event) = events.try_recv() {
                    if let BackendEvent::Changed {
                        id: changed_id,
                        change: Change::Resized { size },
                        ..
                    } = event
                        && changed_id == id
                    {
                        model.resize(size.cols, size.rows);
                    }
                }
            }
            model.feed(&first);
            let mut closed = false;
            loop {
                match stream.try_recv() {
                    Ok(more) => model.feed(&more),
                    Err(RecvError::Closed) => {
                        closed = true;
                        break;
                    }
                    Err(_) => break,
                }
            }
            drop(model);
            if !changed() {
                return Ended::Stopped;
            }
            if closed {
                return Ended::Exit;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[ScreenLine]) -> Vec<(u16, String)> {
        lines
            .iter()
            .map(|(index, runs)| (*index, runs.iter().map(|run| run.text.as_str()).collect()))
            .collect()
    }

    #[test]
    fn the_first_frame_is_full_and_later_ones_carry_only_changed_rows() {
        let mut model = ScreenModel::new(20, 4);
        model.feed(b"one\r\ntwo\r\nthree");
        let Some(ServerFrame::Screen {
            full,
            lines,
            cursor,
            cols,
            rows,
        }) = model.frame()
        else {
            panic!()
        };
        assert!(full);
        assert_eq!((cols, rows), (20, 4));
        assert_eq!(
            text(&lines),
            [
                (0, "one".into()),
                (1, "two".into()),
                (2, "three".into()),
                (3, String::new())
            ]
        );
        assert_eq!(cursor, Some([2, 5]));
        // Nothing new: no frame.
        assert!(model.frame().is_none());
        // One row changes: one row is sent.
        model.feed(b"\x1b[2;1H\x1b[31mTWO\x1b[0m");
        let Some(ServerFrame::Screen { full, lines, .. }) = model.frame() else {
            panic!()
        };
        assert!(!full);
        assert_eq!(text(&lines), [(1, "TWO".into())]);
        assert_eq!(lines[0].1[0].fg, Some(RunColor::Index(1)));
        // Output that changes nothing on screen sends nothing but a cursor
        // that moved.
        model.feed(b"\x1b[4;1H");
        let Some(ServerFrame::Screen { lines, cursor, .. }) = model.frame() else {
            panic!()
        };
        assert!(lines.is_empty());
        assert_eq!(cursor, Some([3, 0]));
        model.feed(b"\x1b[?25l");
        let Some(ServerFrame::Screen { cursor, .. }) = model.frame() else {
            panic!()
        };
        assert_eq!(cursor, None, "a hidden cursor is not sent");
    }

    #[test]
    fn a_flood_between_frames_is_one_frame_of_the_latest_screen() {
        let mut model = ScreenModel::new(10, 3);
        model.feed(b"start");
        assert!(model.frame().is_some());
        for count in 0..10_000 {
            model.feed(format!("\r\x1b[Kcount {count}").as_bytes());
        }
        let Some(ServerFrame::Screen { lines, full, .. }) = model.frame() else {
            panic!()
        };
        assert!(!full);
        assert_eq!(text(&lines), [(0, "count 9999".into())]);
        // A reset (new size, or fallen behind) makes the next frame full.
        model.reset(12, 3);
        let Some(ServerFrame::Screen { full, cols, .. }) = model.frame() else {
            panic!()
        };
        assert!(full);
        assert_eq!(cols, 12);
    }

    /// *(step 12)* A mod's `ansi` output as styled rows for the page: its
    /// colours kept, its escape sequences read (never passed on), and an
    /// escape that tries to carry markup or a style left as plain text.
    #[test]
    fn a_mods_ansi_output_becomes_styled_rows_and_nothing_else() {
        let rows = output_rows(
            "\x1b[1;31mred\x1b[0m plain\n\x1b[38;5;208morange\x1b[0m \x1b[48;2;1;2;255mbg\x1b[0m\n\n\n",
            40,
        );
        assert_eq!(rows.len(), 2, "trailing blank rows are left out: {rows:?}");
        assert_eq!(rows[0][0].text, "red");
        assert_eq!(rows[0][0].fg, Some(RunColor::Index(1)));
        assert_eq!(rows[0][0].flags, run_flags::BOLD);
        assert_eq!(rows[0][1].text, " plain");
        assert_eq!(rows[1][0].fg, Some(RunColor::Index(208)));
        assert_eq!(rows[1][2].bg, Some(RunColor::Rgb(1, 2, 255)));
        // Hostile: a hyperlink to a script, a title, markup in the text, a
        // colour "parameter" that is a style string, an unknown CSI.
        let hostile = "\x1b]8;;javascript:alert(1)\x07<img src=x onerror=alert(2)>\x1b]8;;\x07\
                       \x1b]0;<script>alert(3)</script>\x07\
                       \x1b[38;2;red;background:url(x)mA\x1b[0m\x1b[5n\x1bP+q<i>\x1b\\<b>B</b>";
        let rows = output_rows(hostile, 80);
        let text: String = rows.iter().flatten().map(|run| run.text.as_str()).collect();
        assert!(text.contains("<img src=x onerror=alert(2)>"), "{text}");
        assert!(text.contains("<b>B</b>"), "{text}");
        assert!(
            !text.contains("javascript"),
            "an OSC reached the text: {text}"
        );
        assert!(
            !text.contains("<script>"),
            "a title reached the text: {text}"
        );
        assert!(
            !text.chars().any(char::is_control),
            "a control character reached the text: {text:?}"
        );
        for run in rows.iter().flatten() {
            for colour in [run.fg, run.bg].into_iter().flatten() {
                assert!(
                    matches!(colour, RunColor::Index(_) | RunColor::Rgb(..)),
                    "{colour:?}"
                );
            }
        }
        // Wrapped at the width it ran at, nothing lost off the top.
        let long = "x".repeat(95);
        let rows = output_rows(&format!("{long}\nend"), 40);
        let texts: Vec<String> = rows
            .iter()
            .map(|runs| runs.iter().map(|run| run.text.as_str()).collect())
            .collect();
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert_eq!(texts[0].len(), 40);
        assert_eq!(texts[3], "end");
    }

    #[test]
    fn wide_characters_and_attributes_reach_the_wire() {
        let mut model = ScreenModel::new(20, 1);
        model.feed("\x1b[1;4;38;2;255;0;10m完成\x1b[0m ok".as_bytes());
        let Some(ServerFrame::Screen { lines, .. }) = model.frame() else {
            panic!()
        };
        let runs = &lines[0].1;
        assert_eq!(runs[0].text, "完成");
        assert_eq!(runs[0].fg, Some(RunColor::Rgb(255, 0, 10)));
        assert_eq!(
            runs[0].flags,
            run_flags::BOLD | run_flags::UNDERLINE | run_flags::WIDE
        );
        assert_eq!(runs[1].text, " ok");
        assert_eq!(runs[1].flags, 0);
    }
}
