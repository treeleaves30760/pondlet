//! What the CLI prints: colour (or not), tables padded by display width,
//! and errors in the one shape every command uses.
//!
//! # Colour
//!
//! Off when `--no-color` is given, else off when `NO_COLOR` is set to
//! anything non-empty, else on when `CLICOLOR_FORCE` is set (non-empty and
//! not `0`), else on when stdout is a terminal.
//!
//! # Width
//!
//! Tables fit the terminal: `COLUMNS` when set, else the terminal's width
//! when stdout is one, else 80. A table wider than that cuts its last,
//! free-text column with `…`; every cell is padded by its *display* width,
//! so CJK and emoji (two cells each) stay aligned.

use std::io::IsTerminal;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::protocol::ErrorBody;

/// Whether to colour, decided once per command.
pub fn color_enabled(no_color_flag: bool, env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    if no_color_flag || set("NO_COLOR").is_some() {
        return false;
    }
    if set("CLICOLOR_FORCE").is_some_and(|value| value != "0") {
        return true;
    }
    std::io::stdout().is_terminal()
}

/// The width tables fit in.
pub fn terminal_width(env: impl Fn(&str) -> Option<String>) -> usize {
    if let Some(columns) = env("COLUMNS").and_then(|value| value.trim().parse::<usize>().ok())
        && columns >= 20
    {
        return columns;
    }
    if std::io::stdout().is_terminal()
        && let Some((cols, _)) = crate::term::size()
        && cols >= 20
    {
        return usize::from(cols);
    }
    80
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    Plain,
    Bold,
    Dim,
    Red,
    BoldRed,
    Green,
    Yellow,
    BoldYellow,
    Blue,
    Cyan,
}

impl Paint {
    fn code(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Bold => "1",
            Self::Dim => "2",
            Self::Red => "31",
            Self::BoldRed => "1;31",
            Self::Green => "32",
            Self::Yellow => "33",
            Self::BoldYellow => "1;33",
            Self::Blue => "34",
            Self::Cyan => "36",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub color: bool,
}

impl Style {
    pub fn paint(self, paint: Paint, text: &str) -> String {
        if !self.color || paint == Paint::Plain || text.is_empty() {
            text.to_owned()
        } else {
            format!("\x1b[{}m{text}\x1b[0m", paint.code())
        }
    }
}

/// The display width of `text`: how many terminal cells it takes.
pub fn width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// `text` cut to at most `limit` cells, ending in `…` when cut.
pub fn truncate(text: &str, limit: usize) -> String {
    if width(text) <= limit {
        return text.to_owned();
    }
    if limit == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for character in text.chars() {
        let cells = character.width().unwrap_or(0);
        if used + cells + 1 > limit {
            break;
        }
        out.push(character);
        used += cells;
    }
    out.push('…');
    out
}

/// `text` cut to at most `limit` cells after a whole word, ending in `…`,
/// as the TUI cuts text: a fragment of a word says nothing. Only when not
/// even the first word fits is it cut inside that word.
pub fn truncate_words(text: &str, limit: usize) -> String {
    if width(text) <= limit {
        return text.to_owned();
    }
    let budget = limit.saturating_sub(1);
    let mut kept: Option<&str> = None;
    for (at, character) in text.char_indices() {
        if character != ' ' {
            continue;
        }
        let before = text[..at].trim_end_matches([' ', ',', ';', ':', '-', '·', '—']);
        if before.is_empty() {
            continue;
        }
        if width(before) > budget {
            break;
        }
        kept = Some(before);
    }
    match kept {
        Some(words) => format!("{words}…"),
        None => truncate(text, limit),
    }
}

/// `text` without its colour codes (`ESC [ … m`, the only escapes this
/// crate paints; anything a person or an agent wrote is escaped first).
pub fn strip_sgr(text: &str) -> String {
    let mut out = String::new();
    let mut escape = false;
    for character in text.chars() {
        match (escape, character) {
            (false, '\x1b') => escape = true,
            (true, 'm') => escape = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out
}

/// One painted line cut to at most `limit` display cells, after a whole
/// word as [`truncate_words`] cuts, its colour codes kept (and reset after
/// the `…`). A line that fits is returned as it is.
pub fn fit_line(line: &str, limit: usize) -> String {
    let plain = strip_sgr(line);
    if width(&plain) <= limit {
        return line.to_owned();
    }
    let cut = truncate_words(&plain, limit);
    let keep = cut.strip_suffix('…').unwrap_or(&cut).chars().count();
    let mut out = String::new();
    let mut kept = 0;
    let mut escape = false;
    let mut painted = false;
    for character in line.chars() {
        if escape {
            out.push(character);
            escape = character != 'm';
            continue;
        }
        if character == '\x1b' {
            escape = true;
            painted = true;
            out.push(character);
            continue;
        }
        if kept == keep {
            break;
        }
        out.push(character);
        kept += 1;
    }
    if cut.ends_with('…') {
        out.push('…');
    }
    if painted {
        out.push_str("\x1b[0m");
    }
    out
}

/// `text` broken at spaces into lines of at most `limit` cells. A word
/// longer than `limit` (a path, a URL) is broken across lines at the cell
/// boundary, never inside a wide character, so nothing is lost to a cut.
/// The spaces between words are kept as written within a line (`pid 1  t-3`
/// keeps its two), and dropped where a line breaks. Never empty: `""` is
/// one empty line.
pub fn wrap_words(text: &str, limit: usize) -> Vec<String> {
    let limit = limit.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    // Spaces seen since the last word: an empty piece of the split is one
    // more space.
    let mut spaces = 0;
    for word in text.split(' ') {
        if word.is_empty() {
            spaces += 1;
            continue;
        }
        let gap = " ".repeat(spaces + 1);
        spaces = 0;
        if !line.is_empty() && width(&line) + gap.len() + width(word) > limit {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push_str(&gap);
        }
        if width(&line) + width(word) <= limit {
            line.push_str(word);
            continue;
        }
        // Longer than a whole line: in pieces of at most `limit` cells (a
        // piece holds at least one character).
        for character in word.chars() {
            let cells = character.width().unwrap_or(0);
            if !line.is_empty() && width(&line) + cells > limit {
                lines.push(std::mem::take(&mut line));
            }
            line.push(character);
        }
    }
    lines.push(line);
    lines
}

/// A `  name      value` field of a detail view, its value wrapped at
/// words under the value's column so that the field fits `limit` cells:
/// a detail is read whole, where a one-line summary is cut. `paint` is
/// applied to each line of the value.
pub fn field(style: Style, name: &str, value: &str, paint: Paint, limit: usize) -> String {
    field_capped(style, name, value, paint, limit, usize::MAX)
}

/// [`field`], at most `max_lines` lines: a longer value ends in `…` on the
/// last of them.
pub fn field_capped(
    style: Style,
    name: &str,
    value: &str,
    paint: Paint,
    limit: usize,
    max_lines: usize,
) -> String {
    let head = format!("  {name:<9} ");
    let room = limit.saturating_sub(width(&head)).max(1);
    if width(value) <= room {
        // As written, its spacing kept.
        return format!("{head}{}", style.paint(paint, value));
    }
    let indent = " ".repeat(width(&head));
    let mut lines = wrap_words(value, room);
    if lines.len() > max_lines.max(1) {
        lines.truncate(max_lines.max(1));
        let last = lines.pop().unwrap_or_default();
        lines.push(if width(&last) < room {
            format!("{last}…")
        } else {
            // `truncate_words` cuts to `room` with the `…` counted.
            truncate_words(&format!("{last} …"), room)
        });
    }
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            format!(
                "{}{}",
                if index == 0 { &head } else { &indent },
                style.paint(paint, line)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every line of `text` fitted to `limit` cells with [`fit_line`]: what a
/// command prints outside a table (headers, a run's line, the fields of
/// `status` and `run status`) keeps to the width the table rows keep to.
pub fn fit_lines(text: &str, limit: usize) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (body, end) = match line.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (line, ""),
        };
        out.push_str(&fit_line(body, limit));
        out.push_str(end);
    }
    out
}

/// `text` padded with spaces to `cells` display cells.
pub fn pad(text: &str, cells: usize) -> String {
    let used = width(text);
    format!("{text}{}", " ".repeat(cells.saturating_sub(used)))
}

/// A table: a header row and rows of cells, each cell with its paint.
pub struct Table {
    headers: Vec<String>,
    rows: Vec<Vec<(String, Paint)>>,
}

impl Table {
    pub fn new(headers: &[&str]) -> Self {
        Self {
            headers: headers.iter().map(|header| (*header).to_owned()).collect(),
            rows: Vec::new(),
        }
    }

    pub fn row(&mut self, cells: Vec<(String, Paint)>) {
        self.rows.push(cells);
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Renders to fit `max_width` cells. Columns are two spaces apart; the
    /// last column takes what is left and is cut with `…`. No line ends in
    /// spaces.
    pub fn render(&self, style: Style, max_width: usize) -> String {
        let columns = self.headers.len();
        let mut widths: Vec<usize> = self.headers.iter().map(|header| width(header)).collect();
        for row in &self.rows {
            for (index, (text, _)) in row.iter().enumerate().take(columns) {
                widths[index] = widths[index].max(width(text));
            }
        }
        let gaps = 2 * columns.saturating_sub(1);
        let fixed: usize = widths[..columns.saturating_sub(1)].iter().sum::<usize>() + gaps;
        if let Some(last) = widths.last_mut() {
            let room = max_width.saturating_sub(fixed).max(8);
            *last = (*last).min(room);
        }
        let mut out = String::new();
        let line = |cells: Vec<(String, Paint)>, header: bool, out: &mut String| {
            let mut text = String::new();
            for (index, (cell, paint)) in cells.into_iter().enumerate().take(columns) {
                let is_last = index + 1 == columns;
                // The last column is free text: cut after a word.
                let cut = if is_last {
                    truncate_words(&cell, widths[index])
                } else {
                    truncate(&cell, widths[index])
                };
                let shown = if is_last {
                    cut.clone()
                } else {
                    pad(&cut, widths[index])
                };
                let paint = if header { Paint::Dim } else { paint };
                // Paint the text, not the padding, so colour codes never
                // count towards the width.
                let painted = style.paint(paint, &cut);
                text.push_str(&shown.replacen(&cut, &painted, 1));
                if !is_last {
                    text.push_str("  ");
                }
            }
            // When the fixed columns alone are wider than the width (long
            // names in a narrow box), the row is cut after a word like any
            // line: no row is ever wider than `max_width`.
            out.push_str(&fit_line(text.trim_end(), max_width));
            out.push('\n');
        };
        line(
            self.headers
                .iter()
                .map(|header| (header.clone(), Paint::Plain))
                .collect(),
            true,
            &mut out,
        );
        for row in &self.rows {
            line(row.clone(), false, &mut out);
        }
        out
    }
}

/// An error as the user reads it, in the order the design fixes: the code,
/// the message, a hint, the exact next commands.
pub fn render_error(error: &ErrorBody, style: Style) -> String {
    let mut out = format!(
        "{} {}\n",
        style.paint(Paint::BoldRed, &format!("error[{}]:", error.code)),
        error.message
    );
    if let Some(hint) = &error.hint {
        out.push_str(&format!("{} {hint}\n", style.paint(Paint::Bold, "hint:")));
    }
    let next: Vec<&String> = error
        .next
        .iter()
        .filter(|command| error.hint.as_ref() != Some(*command))
        .collect();
    if !next.is_empty() {
        out.push_str(&format!("{}\n", style.paint(Paint::Bold, "next:")));
        for command in next {
            out.push_str(&format!("  {}\n", style.paint(Paint::Cyan, command)));
        }
    }
    out
}

/// An agent state's glyph and paint, as the TUI will show them (design 6.5).
pub fn state_paint(state: pondlet_core::AgentState) -> (&'static str, Paint) {
    use pondlet_core::AgentState::*;
    match state {
        Blocked => ("blocked", Paint::BoldYellow),
        Working => ("working", Paint::Green),
        Done => ("done", Paint::Cyan),
        Idle => ("idle", Paint::Blue),
        Unknown => ("unknown", Paint::Dim),
    }
}

/// "3s", "4m", "2h", "5d" ago.
pub fn ago(at_ms: Option<u64>) -> String {
    ago_at(at_ms, pondlet_core::now_ms())
}

/// [`ago`], counted at `now_ms`.
pub fn ago_at(at_ms: Option<u64>, now_ms: u64) -> String {
    let Some(at) = at_ms else {
        return "-".to_owned();
    };
    let seconds = now_ms.saturating_sub(at) / 1000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Style = Style { color: false };

    #[test]
    fn cjk_and_emoji_cells_stay_aligned() {
        let mut table = Table::new(&["AGENT", "STATE", "NOTE"]);
        table.row(vec![
            ("lead".into(), Paint::Plain),
            ("完成".into(), Paint::Green),
            ("ok".into(), Paint::Plain),
        ]);
        table.row(vec![
            ("開発者".into(), Paint::Plain),
            ("🐸 idle".into(), Paint::Blue),
            ("レビュー待ち".into(), Paint::Plain),
        ]);
        let text = table.render(PLAIN, 80);
        let lines: Vec<&str> = text.lines().collect();
        // The third column starts at the same cell on every line.
        let starts: Vec<usize> = lines
            .iter()
            .zip(["NOTE", "ok", "レビュー待ち"])
            .map(|(line, third)| width(&line[..line.find(third).unwrap()]))
            .collect();
        assert!(starts.windows(2).all(|pair| pair[0] == pair[1]), "{text}");
    }

    #[test]
    fn a_wide_table_fits_80_columns_by_cutting_the_last_column() {
        let mut table = Table::new(&["AGENT", "MESSAGE"]);
        table.row(vec![
            ("lead".into(), Paint::Plain),
            ("说".repeat(100), Paint::Plain),
        ]);
        table.row(vec![
            ("worker".into(), Paint::Plain),
            ("x".repeat(300), Paint::Plain),
        ]);
        for line in table.render(PLAIN, 80).lines() {
            assert!(width(line) <= 80, "{} cells: {line}", width(line));
        }
        assert!(table.render(PLAIN, 80).contains('…'));
    }

    #[test]
    fn colour_never_counts_towards_the_width() {
        let mut table = Table::new(&["A", "B"]);
        table.row(vec![("x".into(), Paint::Red), ("y".into(), Paint::Green)]);
        let coloured = table.render(Style { color: true }, 80);
        let plain = table.render(PLAIN, 80);
        let strip = |text: &str| {
            let mut out = String::new();
            let mut in_escape = false;
            for c in text.chars() {
                match (in_escape, c) {
                    (false, '\x1b') => in_escape = true,
                    (true, 'm') => in_escape = false,
                    (true, _) => {}
                    (false, c) => out.push(c),
                }
            }
            out
        };
        assert_eq!(strip(&coloured), plain);
        assert!(coloured.contains("\x1b[31mx\x1b[0m"));
    }

    #[test]
    fn the_last_column_is_cut_after_a_word() {
        let mut table = Table::new(&["AGENT", "LAST"]);
        table.row(vec![
            ("lead".into(), Paint::Plain),
            (
                "report → user: plan written to docs/plan.md, three steps".into(),
                Paint::Plain,
            ),
        ]);
        let text = table.render(PLAIN, 40);
        let row = text.lines().nth(1).unwrap();
        assert_eq!(row, "lead   report → user: plan written to…");
        assert!(width(row) <= 40);
        // A first word longer than the room is still cut, inside it.
        assert_eq!(truncate_words("abcdefghij klm", 5), "abcd…");
        assert_eq!(truncate_words("short", 10), "short");
        assert_eq!(truncate_words("one two, three", 10), "one two…");
    }

    #[test]
    fn a_painted_line_is_fitted_in_cells_after_a_word() {
        let red = "\x1b[31m";
        let reset = "\x1b[0m";
        let line =
            format!("{red}run-1 (running) waits on you:{reset} lead reported 日本語 and more");
        for limit in [10, 20, 33, 40, 45, 60] {
            let fitted = fit_line(&line, limit);
            let plain = strip_sgr(&fitted);
            assert!(width(&plain) <= limit, "{limit}: {plain:?}");
            assert!(fitted.starts_with(red), "{fitted:?}");
        }
        // After a whole word; the colour reset after the cut.
        assert_eq!(
            fit_line(&line, 45),
            format!("{red}run-1 (running) waits on you:{reset} lead reported…{reset}")
        );
        // A wide character counts two cells.
        assert_eq!(width(&strip_sgr(&fit_line(&line, 52))), 51);
        assert_eq!(fit_line("fits", 4), "fits");
        assert_eq!(fit_lines("a b c\nfit\n", 3), "a…\nfit\n");
    }

    #[test]
    fn a_detail_field_wraps_under_its_value_and_keeps_its_spacing() {
        let short = field(
            PLAIN,
            "process",
            "pid 1  t-3  output 2s ago",
            Paint::Plain,
            80,
        );
        assert_eq!(short, "  process   pid 1  t-3  output 2s ago");
        let long = field(
            PLAIN,
            "hooks",
            "not installed: pondlet has no hooks for 'sh'; set hooks = \"<tool>\"",
            Paint::Plain,
            40,
        );
        assert_eq!(
            long,
            "  hooks     not installed: pondlet has\n            no hooks for 'sh'; set hooks\n            = \"<tool>\""
        );
        assert!(long.lines().all(|line| width(line) <= 40), "{long}");
        // Wrapped, the spacing within a line is still as written.
        let tight = field(
            PLAIN,
            "process",
            "pid 19112  t-2  output 0s ago",
            Paint::Plain,
            40,
        );
        assert_eq!(
            tight,
            "  process   pid 19112  t-2  output 0s\n            ago"
        );
    }

    #[test]
    fn a_word_longer_than_the_room_is_broken_not_cut() {
        let path = "C:\\Users\\someone\\src\\review-team\\notes\\plan.md";
        let note = format!("see {path} now");
        let wrapped = field(PLAIN, "note", &note, Paint::Plain, 30);
        for line in wrapped.lines() {
            assert!(width(line) <= 30, "{wrapped}");
        }
        // Nothing lost: the value's lines, joined, are the value.
        let value: String = wrapped.lines().map(|line| &line[12..]).collect();
        assert_eq!(value.replace(' ', ""), note.replace(' ', ""), "{wrapped}");
        assert!(wrapped.contains("plan.md"), "{wrapped}");
        // A wide character is never split: pieces end where a whole one fits.
        let lines = wrap_words("日本語日本語日本語", 5);
        assert_eq!(lines, ["日本", "語日", "本語", "日本", "語"]);
        assert!(lines.iter().all(|line| width(line) <= 5));
    }

    #[test]
    fn a_capped_field_stops_after_its_lines_with_an_ellipsis() {
        let long = "word ".repeat(100);
        let capped = field_capped(PLAIN, "report", long.trim(), Paint::Plain, 40, 6);
        let lines: Vec<&str> = capped.lines().collect();
        assert_eq!(lines.len(), 6, "{capped}");
        assert!(lines[5].ends_with('…'), "{capped}");
        assert!(lines.iter().all(|line| width(line) <= 40), "{capped}");
        // A value that fits in its lines is not marked.
        let short = field_capped(PLAIN, "report", "two words", Paint::Plain, 40, 6);
        assert_eq!(short, "  report    two words");
    }

    #[test]
    fn a_row_whose_fixed_columns_are_too_wide_is_cut_to_the_width() {
        let mut table = Table::new(&["ID", "FROM", "TO", "STATUS", "AGE", "REPORT"]);
        table.row(vec![
            ("1".into(), Paint::Plain),
            ("reviewer".into(), Paint::Plain),
            ("developer".into(), Paint::Plain),
            ("delivered ◆".into(), Paint::Plain),
            ("12s".into(), Paint::Plain),
            (
                "which database should the migration target?".into(),
                Paint::Plain,
            ),
        ]);
        for limit in [20, 30, 40] {
            let text = table.render(PLAIN, limit);
            assert!(
                text.lines().all(|line| width(line) <= limit),
                "{limit}:\n{text}"
            );
        }
    }

    #[test]
    fn truncation_counts_cells_not_bytes() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("日本語です", 5), "日本…");
        assert_eq!(width(&truncate("日本語です", 5)), 5);
        assert_eq!(truncate("short", 10), "short");
    }

    #[test]
    fn colour_follows_the_flag_then_no_color_then_force() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }
        };
        assert!(color_enabled(false, env(&[("CLICOLOR_FORCE", "1")])));
        assert!(!color_enabled(true, env(&[("CLICOLOR_FORCE", "1")])));
        assert!(!color_enabled(
            false,
            env(&[("CLICOLOR_FORCE", "1"), ("NO_COLOR", "1")])
        ));
        // An empty NO_COLOR is unset, as no-color.org says.
        assert!(color_enabled(
            false,
            env(&[("CLICOLOR_FORCE", "1"), ("NO_COLOR", "")])
        ));
    }

    #[test]
    fn an_error_is_code_message_hint_next_without_repeating_the_hint() {
        let error = ErrorBody::new("refused", "refused by the x rule")
            .hint("pondlet report \"...\"")
            .next("pondlet report \"...\"")
            .next("pondlet ls");
        let text = render_error(&error, PLAIN);
        assert_eq!(
            text,
            "error[refused]: refused by the x rule\nhint: pondlet report \"...\"\nnext:\n  pondlet ls\n"
        );
    }
}
