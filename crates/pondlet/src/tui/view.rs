//! Drawing: `Data` and `Ui` into a [`Frame`], with every clickable place
//! recorded. Pure, so the golden-frame tests draw from fixed data.
//!
//! The proportions are the ones design 6.5 fixes: a one-row
//! header (the name, the layout's tabs, a count per state, the mail
//! waiting, the endpoint when it fits whole, a clock), a body of boxes, a
//! one-row footer (a flash for 6 s - dim for information, green when
//! something was done, bold red for an error - or else what the cursor is
//! on and the keys that act on it; the global buttons on the right). Every
//! box carries its name and its buttons in its border; a button shows its
//! key highlighted and is clicked as that key. A box offers only what can
//! be done now: no agent buttons without a daemon or a selected agent, no
//! `R` without a run going.
//!
//! The body is the active layout's tab. A `row` split is drawn side by side
//! from 110 columns and stacked below that; a `tree` panel in a row split
//! takes the width its columns want (its share at least, half the row at
//! most), clamped to 42-84 columns. Stacked, a box holding the tree keeps
//! enough rows to show a few agents. When the terminal is too small for the
//! layout (a pane would be under 12 × 3), the body falls back to the
//! stacked single-pane view: the tree over the focused pane, or the focused
//! pane alone. The frame is laid out for at least 40 × 10 and clipped to a
//! smaller terminal.
//!
//! Text that does not fit is cut where it can still be read: at a clause or
//! a word, never inside a name; a path keeps its last components; a hint is
//! shown whole or not at all. A list that does not fit says how much is out
//! of view in its border (`↓ 2 more`), and that label scrolls it.

use pondlet_core::AgentState;
use pondlet_core::state::WorkspaceState;

use crate::layout::{Dir, Node, PanelRef};
use crate::protocol::{AgentView, RunView, WorkspaceView};
use crate::util::escape_for_terminal;

use super::frame::{Area, Color, Frame, Rect, Style, clip};
use super::glyphs::Glyphs;
use super::input::Key;
use super::model::{Act, Daemon, Data, FlashKind, Mode, Row, STATES, Sel, Ui, going};

// ------------------------------------------------------------------ style

const ACCENT: Style = Style::fg(Color::Idx(16)).bold().on(Color::Idx(79));
const TITLE: Style = Style::fg(Color::Idx(255)).bold();
const DIM: Style = Style::fg(Color::Idx(245));
const FAINT: Style = Style::fg(Color::Idx(240));
const KEY: Style = Style::fg(Color::Idx(79)).bold();
const LABEL: Style = Style::fg(Color::Idx(252));
const HEAD: Style = Style::fg(Color::Idx(244)).bold();
const OK: Style = Style::fg(Color::Idx(78));
const ERR: Style = Style::fg(Color::Idx(203)).bold();
const WARN: Style = Style::fg(Color::Idx(220)).bold();
const PLAIN: Style = Style::PLAIN;
const UNFOCUSED: Style = Style::fg(Color::Idx(239));
const SELECTED_BG: Color = Color::Idx(237);
/// What is under an overlay: one quiet colour, nothing selected or bold.
const UNDER: Style = Style::fg(Color::Idx(238));

/// A state's glyph, style and word (design 6.5): blocked ◆ bold yellow,
/// working ● green, done ✓ cyan, idle ○ blue, unknown ? dim.
pub fn state_look(glyphs: &Glyphs, state: AgentState) -> (&'static str, Style, &'static str) {
    match state {
        AgentState::Blocked => (
            glyphs.g("◆", "!"),
            Style::fg(Color::Ansi(3)).bold(),
            "blocked",
        ),
        AgentState::Working => (glyphs.g("●", "*"), Style::fg(Color::Ansi(2)), "working"),
        AgentState::Done => (glyphs.g("✓", "+"), Style::fg(Color::Ansi(6)), "done"),
        AgentState::Idle => (glyphs.g("○", "o"), Style::fg(Color::Ansi(4)), "idle"),
        AgentState::Unknown => ("?", Style::PLAIN.dim(), "unknown"),
    }
}

fn panel_color(panel: &str) -> Color {
    Color::Idx(match panel {
        "tree" => 73,
        "terminal" => 140,
        "inbox" => 179,
        "runs" => 108,
        "board" => 180,
        "log" => 110,
        _ => 250,
    })
}

fn ws_look(glyphs: &Glyphs, state: WorkspaceState) -> (&'static str, Style, &'static str) {
    let agent = match state {
        WorkspaceState::Blocked => AgentState::Blocked,
        WorkspaceState::Working => AgentState::Working,
        WorkspaceState::Done => AgentState::Done,
        WorkspaceState::Idle => AgentState::Idle,
        WorkspaceState::Unknown => AgentState::Unknown,
        WorkspaceState::Empty => return ("-", DIM, "empty"),
    };
    state_look(glyphs, agent)
}

/// The separator between the parts of a line: ` · `, or ` - ` where the
/// dot is drawn two cells wide.
fn dot(g: &Glyphs) -> &'static str {
    g.g(" · ", " - ")
}

/// *(step 5)* The run of `ws` that waits on you (its conductor asks, its
/// brain is `blocked`, or a report no wire routes came to you), if one does.
fn waiting_run<'a>(data: &'a Data, ws: &'a WorkspaceView) -> Option<&'a RunView> {
    data.extra
        .get(&ws.id)
        .and_then(|extra| extra.run.as_ref())
        .or(ws.run.as_ref())
        .filter(|run| run.waiting_on_you && going(run))
}

/// *(step 5)* What a run waits on you for, on one line.
fn question_of(run: &RunView) -> String {
    escape_for_terminal(
        &run.question
            .as_deref()
            .unwrap_or("a report no wire routes came to you")
            .replace('\n', " "),
    )
}

/// "3s", "4m", "2h", "5d".
pub fn age(now_ms: u64, at_ms: Option<u64>) -> String {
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

/// `HH:MM` (or with seconds) local time.
pub fn clock(now_ms: u64, offset_s: i64, seconds: bool) -> String {
    let local = (now_ms / 1000) as i64 + offset_s;
    let day = local.rem_euclid(86_400);
    if seconds {
        format!("{:02}:{:02}:{:02}", day / 3600, day % 3600 / 60, day % 60)
    } else {
        format!("{:02}:{:02}", day / 3600, day % 3600 / 60)
    }
}

/// The local offset from UTC at `ms`: asked of the system for that instant
/// ([`crate::localtime`], so a daylight-saving change in the middle of a
/// log is right on both sides) when the data says so, else the fixed one
/// (the golden tests).
fn offset_at(data: &Data, ms: u64) -> i64 {
    if data.local_zone {
        crate::localtime::local(ms).offset_s
    } else {
        data.utc_offset_s
    }
}

/// "1 message", "2 messages".
fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

// ------------------------------------------------------------ cutting text

/// `text` cut to at most `room` cells where it can still be read - after a
/// clause (`;` `,` `:` or ` - `) when that keeps two thirds of the room,
/// else after a word - ending in an ellipsis. `None` when not even its
/// first word fits: a fragment of a word says nothing.
pub fn fit_words(g: &Glyphs, text: &str, room: usize) -> Option<String> {
    if g.width(text) <= room {
        return Some(text.to_owned());
    }
    let ellipsis = g.g("…", "~");
    let budget = room.checked_sub(g.width(ellipsis))?;
    let mut word: Option<&str> = None;
    let mut clause: Option<&str> = None;
    for (at, c) in text.char_indices() {
        if c != ' ' {
            continue;
        }
        let before = &text[..at];
        let kept = before.trim_end_matches([' ', ',', ';', ':', '-', '·', '—']);
        if kept.is_empty() {
            continue;
        }
        if g.width(kept) > budget {
            break;
        }
        word = Some(kept);
        let ends_clause = before.ends_with([';', ',', ':']) || text[at..].starts_with(" - ");
        if ends_clause {
            clause = Some(kept);
        }
    }
    let chosen = match (clause, word) {
        (Some(clause), _) if g.width(clause) * 3 >= budget * 2 => clause,
        (_, Some(word)) => word,
        _ => return None,
    };
    Some(format!("{chosen}{ellipsis}"))
}

/// A folder in at most `room` cells: whole, or its last components after
/// `…\` - never a name cut in the middle. `None` when not even its last
/// component fits.
pub fn short_path(g: &Glyphs, dir: &str, room: usize) -> Option<String> {
    if g.width(dir) <= room {
        return Some(dir.to_owned());
    }
    let separator = if dir.contains('\\') { '\\' } else { '/' };
    let ellipsis = g.g("…", "~");
    let mut kept: Vec<&str> = Vec::new();
    let mut used = g.width(ellipsis);
    for part in dir.split(separator).rev().filter(|part| !part.is_empty()) {
        let cost = g.width(part) + 1;
        if used + cost > room {
            break;
        }
        used += cost;
        kept.push(part);
    }
    if kept.is_empty() {
        return None;
    }
    kept.reverse();
    Some(format!(
        "{ellipsis}{separator}{}",
        kept.join(&separator.to_string())
    ))
}

// ---------------------------------------------------------------- borders

/// One thing set into a box border.
enum Item {
    /// A button: its key highlighted, then its label; clicking it is
    /// pressing the key (or, for a scroll label, scrolling).
    Button {
        key: String,
        label: String,
        act: Act,
    },
    /// A panel's tab in a pane: its key, its label bright when it is the
    /// one shown, and after the shown one what it shows (`· developer`).
    Tab {
        key: String,
        label: String,
        extra: String,
        on: bool,
        act: Act,
    },
    Text(Vec<(String, Style)>),
}

fn button(key: &str, label: &str, pressed: Key) -> Item {
    Item::Button {
        key: key.to_owned(),
        label: label.to_owned(),
        act: Act::Key(pressed),
    }
}

fn text(spans: Vec<(String, Style)>) -> Item {
    Item::Text(spans)
}

/// The label of a list that does not fit: `↓ 2 more` (or `↑ 3 earlier`),
/// which scrolls it.
fn more(g: &Glyphs, up: bool, count: usize, word: &str, act: Act) -> Item {
    Item::Button {
        key: if up { g.g("↑", "^") } else { g.g("↓", "v") }.to_owned(),
        label: format!("{count} {word}"),
        act,
    }
}

impl Item {
    fn spans(&self) -> Vec<(String, Style)> {
        match self {
            Item::Text(spans) => spans.clone(),
            Item::Tab {
                key,
                label,
                extra,
                on,
                ..
            } => {
                let look = if *on { TITLE } else { DIM };
                let mut out = Vec::new();
                if key.is_empty() {
                    out.push((label.clone(), look));
                } else {
                    out.push((key.clone(), KEY));
                    out.push((format!(" {label}"), look));
                }
                if *on && !extra.is_empty() {
                    out.push((extra.clone(), DIM));
                }
                out
            }
            Item::Button { key, label, .. } => {
                if !key.is_empty() && label.starts_with(key.as_str()) {
                    vec![(key.clone(), KEY), (label[key.len()..].to_owned(), LABEL)]
                } else {
                    vec![(key.clone(), KEY), (format!(" {label}"), LABEL)]
                }
            }
        }
    }

    fn act(&self) -> Option<&Act> {
        match self {
            Item::Button { act, .. } | Item::Tab { act, .. } => Some(act),
            Item::Text(_) => None,
        }
    }

    fn width(&self, glyphs: &Glyphs) -> usize {
        self.spans()
            .iter()
            .map(|(text, _)| glyphs.width(text))
            .sum::<usize>()
            + 2
    }
}

/// The cells `items` take in a border: each in its notches, one `─`
/// between two.
fn items_width(g: &Glyphs, items: &[Item]) -> usize {
    items.iter().map(|item| item.width(g)).sum::<usize>() + items.len().saturating_sub(1)
}

/// One horizontal edge of a box at row `y`, `w` wide from `x`, with items
/// on the left and the right. Items that do not fit are dropped whole from
/// the end, the right side's first.
#[allow(clippy::too_many_arguments)]
fn border(
    frame: &mut Frame<Act>,
    y: u16,
    x: u16,
    w: u16,
    top: bool,
    style: Style,
    left: &[Item],
    right: &[Item],
) {
    if w < 2 {
        return;
    }
    let g = frame.glyphs.clone();
    let (lc, rc, open, close) = if top {
        (g.g("╭", "+"), g.g("╮", "+"), g.g("┐", "["), g.g("┌", "]"))
    } else {
        (g.g("╰", "+"), g.g("╯", "+"), g.g("┘", "["), g.g("└", "]"))
    };
    let hz = g.g("─", "-");
    // A corner and a `─` on each side.
    let avail = usize::from(w).saturating_sub(4);
    let both = |left: &[Item], right: &[Item]| {
        let gap = usize::from(!left.is_empty() && !right.is_empty());
        items_width(&g, left) + gap + items_width(&g, right)
    };
    let mut right_count = right.len();
    while right_count > 0 && both(left, &right[..right_count]) > avail {
        right_count -= 1;
    }
    let mut left_count = left.len();
    while left_count > 0 && items_width(&g, &left[..left_count]) > avail {
        left_count -= 1;
    }
    let limit = x + w;
    frame.put(x, y, lc, style, limit);
    let mut col = x + 1;
    for _ in 1..w.saturating_sub(1) {
        col = frame.put(col, y, hz, style, limit - 1);
    }
    frame.put(x + w - 1, y, rc, style, limit);
    let place = |frame: &mut Frame<Act>, items: &[Item], start: u16| {
        let mut col = start;
        for item in items {
            let begin = col;
            col = frame.put(col, y, open, style, limit - 2);
            for (text, span) in item.spans() {
                col = frame.put(col, y, &text, span, limit - 2);
            }
            col = frame.put(col, y, close, style, limit - 2);
            if let Some(act) = item.act() {
                frame.hit(y, begin, col, act.clone());
            }
            // The `─` between two items is already there.
            col += 1;
        }
    };
    place(frame, &left[..left_count], x + 2);
    let right_width = items_width(&g, &right[..right_count]) as u16;
    place(
        frame,
        &right[..right_count],
        (x + w).saturating_sub(2 + right_width),
    );
}

/// A box: borders with their items, the sides, the inside cleared.
/// Returns the inside.
#[allow(clippy::too_many_arguments)]
fn draw_box(
    frame: &mut Frame<Act>,
    rect: Rect,
    style: Style,
    top_left: &[Item],
    top_right: &[Item],
    bottom_left: &[Item],
    bottom_right: &[Item],
) -> Rect {
    if rect.w < 2 || rect.h < 2 {
        return Rect::default();
    }
    frame.fill(rect, PLAIN);
    border(
        frame, rect.y, rect.x, rect.w, true, style, top_left, top_right,
    );
    let side = frame.glyphs.g("│", "|").to_owned();
    for y in rect.y + 1..rect.bottom() - 1 {
        frame.put(rect.x, y, &side, style, rect.right());
        frame.put(rect.right() - 1, y, &side, style, rect.right());
    }
    border(
        frame,
        rect.bottom() - 1,
        rect.x,
        rect.w,
        false,
        style,
        bottom_left,
        bottom_right,
    );
    rect.inner()
}

/// Spans from (x, y), cut at `limit`: the span that does not fit ends at a
/// clause or a word with an ellipsis when that keeps most of it, else at
/// the last cell that fits.
fn spans(frame: &mut Frame<Act>, x: u16, y: u16, limit: u16, parts: &[(String, Style)]) -> u16 {
    let ellipsis = frame.glyphs.g("…", "~").to_owned();
    let mut col = x;
    for (text, style) in parts {
        if col >= limit {
            break;
        }
        let room = usize::from(limit - col);
        if frame.glyphs.width(text) > room {
            let cut = fit_words(&frame.glyphs, text, room)
                .filter(|cut| frame.glyphs.width(cut) * 3 >= room * 2)
                .unwrap_or_else(|| clip(&frame.glyphs, text, room, &ellipsis));
            return frame.put(col, y, &cut, *style, limit);
        }
        col = frame.put(col, y, text, *style, limit);
    }
    col
}

/// The text area of a box's inside: one column of margin each side.
fn content(inner: Rect) -> Rect {
    if inner.w >= 4 {
        Rect::new(inner.x + 1, inner.y, inner.w - 2, inner.h)
    } else {
        inner
    }
}

// ------------------------------------------------------------------ frame

/// Draws a frame for a terminal of `cols` × `rows`.
pub fn render(
    data: &Data,
    ui: &mut Ui,
    cols: u16,
    rows: u16,
    glyphs: &Glyphs,
    color: bool,
) -> Frame<Act> {
    let w = cols.max(40);
    let h = rows.max(10);
    ui.size = (cols, rows);
    let mut frame = Frame::new(w, h, glyphs.clone());
    let row_list = ui.rows(data, glyphs);
    ui.sel_row(data, &row_list);
    header(&mut frame, data, ui);
    let body = Rect::new(0, 1, w, h - 2);
    body_panes(&mut frame, data, ui, body);
    footer(&mut frame, data, ui);
    match ui.mode.clone() {
        Mode::Normal => {}
        Mode::Help => {
            frame.hits.clear();
            // The overlay's widest text: the frame less its margins.
            let inner = usize::from(w).saturating_sub(8);
            overlay(
                &mut frame,
                "keys · any key or click closes",
                help_lines(glyphs, inner),
                &[button("esc", "close", Key::Esc)],
                None,
            );
        }
        Mode::Confirm(confirm) => {
            frame.hits.clear();
            let room = usize::from(w).saturating_sub(10);
            let body = confirm
                .body
                .iter()
                .flat_map(|line| wrap(glyphs, line, room))
                .map(|line| vec![(line, PLAIN)])
                .collect();
            overlay(
                &mut frame,
                &confirm.title,
                body,
                &[
                    button("y", "yes", Key::Char('y')),
                    button("n", "no", Key::Char('n')),
                ],
                None,
            );
        }
        Mode::Input(line) => {
            frame.hits.clear();
            let mut body = vec![Vec::new(), vec![(line.hint.clone(), DIM)]];
            if let Some(problem) = &line.error {
                body.push(vec![(format!("{} {problem}", glyphs.g("✕", "x")), ERR)]);
            }
            overlay(
                &mut frame,
                &line.title,
                body,
                &[
                    button(glyphs.g("⏎", "enter"), "send", Key::Enter),
                    button("esc", "cancel", Key::Esc),
                ],
                Some(&line.text),
            );
        }
        Mode::Pick(pick) => {
            frame.hits.clear();
            let enter = glyphs.g("⏎", "enter");
            overlay(
                &mut frame,
                &pick.title,
                super::mods::pick_lines(&pick, glyphs),
                &[
                    button(enter, "run", Key::Enter),
                    button("esc", "cancel", Key::Esc),
                ],
                None,
            );
        }
    }
    if !color {
        // No colour: the selection and the buttons stay visible as
        // reverse video and bold (what NO_COLOR leaves).
        frame.restyle(Rect::new(0, 0, w, h), |style| {
            if style.bg == SELECTED_BG {
                Style {
                    reverse: true,
                    ..style
                }
            } else {
                style
            }
        });
    }
    frame
}

// ----------------------------------------------------------------- header

fn header(frame: &mut Frame<Act>, data: &Data, ui: &Ui) {
    let g = frame.glyphs.clone();
    let w = frame.w;
    let clock = clock(data.now_ms, offset_at(data, data.now_ms), false);
    let clock_x = w.saturating_sub(g.width(&clock) as u16 + 1);
    // Everything else ends a space before the clock.
    let room_end = clock_x.saturating_sub(1);
    let mut col = frame.put(0, 0, " pondlet ", ACCENT, w) + 1;
    // The layout: its tabs (`1:agents 2:team`, the key, then the name),
    // or the name of a layout with one.
    if ui.layout.tabs.len() > 1 {
        for (index, tab) in ui.layout.tabs.iter().enumerate() {
            let begin = col;
            col = frame.put(col, 0, &format!("{}", index + 1), KEY, room_end);
            col = frame.put(col, 0, ":", FAINT, room_end);
            col = frame.put(
                col,
                0,
                &tab.title,
                if index == ui.tab { TITLE } else { DIM },
                room_end,
            );
            frame.hit(0, begin, col, Act::Tab(index));
            col += 2;
        }
        col -= 1;
    } else {
        col = frame.put(col, 0, &ui.layout.id, DIM, room_end) + 1;
    }
    // Then, after a bar: what the agents are doing, and what waits.
    let mut counts: Vec<Vec<(String, Style)>> = Vec::new();
    let mut waits: Vec<Vec<(String, Style)>> = Vec::new();
    match &data.daemon {
        Daemon::Up { .. } => {
            let mut tally = [0usize; 5];
            let mut mail = 0;
            for ws in &data.workspaces {
                for agent in ws.agents.iter().filter(|agent| agent.running) {
                    let at = STATES
                        .iter()
                        .position(|state| *state == agent.state)
                        .unwrap_or(4);
                    tally[at] += 1;
                }
                mail += ws
                    .agents
                    .iter()
                    .map(|agent| agent.inbox.undelivered)
                    .sum::<usize>();
            }
            for (state, count) in STATES.iter().zip(tally) {
                if count > 0 {
                    let (glyph, style, word) = state_look(&g, *state);
                    counts.push(vec![
                        (format!("{glyph} "), style),
                        (format!("{count} {word}"), PLAIN),
                    ]);
                }
            }
            if tally.iter().sum::<usize>() == 0 {
                counts.push(vec![("no agent running".to_owned(), DIM)]);
            }
            if mail > 0 {
                waits.push(vec![(format!("{} {mail} waiting", g.g("✉", "@")), WARN)]);
            }
            // *(step 5)* Runs that wait on you: one part, never shortened.
            let waiting = data
                .workspaces
                .iter()
                .filter(|ws| waiting_run(data, ws).is_some())
                .count();
            if waiting > 0 {
                let what = if waiting == 1 {
                    "a run waits on you".to_owned()
                } else {
                    format!("{waiting} runs wait on you")
                };
                waits.push(vec![(format!("{} {what}", g.g("◆", "!")), WARN)]);
            }
        }
        Daemon::NotRunning | Daemon::Unknown => {
            counts.push(vec![("daemon not running".to_owned(), WARN)]);
        }
        Daemon::Lost(_) => counts.push(vec![("lost the daemon".to_owned(), ERR)]),
    }
    let part_width = |part: &[(String, Style)]| part.iter().map(|(t, _)| g.width(t)).sum::<usize>();
    let total = |counts: &[Vec<(String, Style)>], waits: &[Vec<(String, Style)>]| {
        counts
            .iter()
            .chain(waits)
            .map(|part| part_width(part) + 2)
            .sum::<usize>()
            + 3
    };
    // Too wide: the counts lose their words (`◆ 1`), then the mail its.
    let shorten = |parts: &mut Vec<Vec<(String, Style)>>| {
        for part in parts.iter_mut() {
            if part.len() == 2
                && let Some((number, _)) = part[1].0.split_once(' ')
            {
                part[1].0 = number.to_owned();
            }
        }
    };
    if usize::from(col) + total(&counts, &waits) > usize::from(room_end) {
        shorten(&mut counts);
    }
    if usize::from(col) + total(&counts, &waits) > usize::from(room_end) {
        for part in &mut waits {
            if part[0].0.starts_with(g.g("✉", "@"))
                && let Some((number, _)) = part[0].0.rsplit_once(' ')
            {
                part[0].0 = number.to_owned();
            }
        }
    }
    // A part is shown whole or not at all; the bar only before one.
    let bar = format!(" {} ", g.g("│", "|"));
    if let Some(first) = counts.iter().chain(&waits).next()
        && usize::from(col) + g.width(&bar) + 1 + part_width(first) <= usize::from(room_end)
    {
        col = frame.put(col, 0, &bar, FAINT, room_end) + 1;
    } else {
        col = room_end;
    }
    for part in counts.iter().chain(&waits) {
        if usize::from(col) + part_width(part) > usize::from(room_end) {
            break;
        }
        col = spans(frame, col, 0, room_end, part);
        col += 2;
    }
    // The endpoint, only whole: a cut pipe name says nothing.
    let free = usize::from(room_end).saturating_sub(usize::from(col));
    if g.width(&data.endpoint) < free {
        let x = room_end - g.width(&data.endpoint) as u16;
        frame.put(x, 0, &data.endpoint, FAINT, room_end);
    }
    frame.put(clock_x, 0, &clock, DIM, w);
}

// ----------------------------------------------------------------- footer

/// A key shown in the footer with what it does: shown whole or not at all,
/// and clicked as the key.
struct Hint {
    key: String,
    label: String,
    act: Act,
}

fn hint_key(key: &str, label: &str, pressed: Key) -> Hint {
    Hint {
        key: key.to_owned(),
        label: label.to_owned(),
        act: Act::Key(pressed),
    }
}

/// The footer's left side when no flash is on: a line about what the
/// cursor is on, and the keys that act on it, most useful first.
fn hint(data: &Data, ui: &Ui, g: &Glyphs) -> (Option<(String, Style)>, Vec<Hint>) {
    let enter = g.g("⏎", "enter");
    if ui.fallback {
        return (
            Some((
                format!("too small for {}: one box at a time", ui.layout.id),
                DIM,
            )),
            vec![hint_key("tab", "next box", Key::Tab)],
        );
    }
    match &data.daemon {
        Daemon::NotRunning | Daemon::Unknown => {
            // The header and the tree say it is not running.
            return (
                None,
                vec![hint_key("S", "start the daemon", Key::Char('S'))],
            );
        }
        Daemon::Lost(reason) => {
            return (
                Some((
                    format!("lost the daemon ({})", escape_for_terminal(reason)),
                    ERR,
                )),
                vec![hint_key("S", "start it again", Key::Char('S'))],
            );
        }
        Daemon::Up { .. } => {}
    }
    // *(step 5)* A run of the selected team that waits on you comes first:
    // nothing moves until you answer.
    if let Some(run) = ui.ws(data).and_then(|ws| waiting_run(data, ws)) {
        return (
            Some((
                format!(
                    "{} {} waits on you: {}",
                    g.g("◆", "!"),
                    run.id,
                    question_of(run)
                ),
                WARN,
            )),
            // The question needs the room; `m` and `c` are on the boxes.
            Vec::new(),
        );
    }
    if let Some((_, agent)) = ui.agent(data) {
        let name = &agent.name;
        if agent.is_conductor() {
            let mut hints = Vec::new();
            if ui
                .ws(data)
                .is_some_and(|ws| super::model::conductor_refusal(data, ws, agent).is_none())
            {
                hints.push(hint_key("m", "message its brain", Key::Char('m')));
            }
            hints.push(hint_key("v", "reports", Key::Char('v')));
            return (
                Some((
                    format!(
                        "{name} is the built-in top agent: the daemon runs it, with no terminal"
                    ),
                    DIM,
                )),
                hints,
            );
        }
        let act_on = |running: bool| {
            let mut hints = Vec::new();
            if running {
                hints.push(hint_key(enter, "attach", Key::Enter));
            }
            hints.push(hint_key("m", "message", Key::Char('m')));
            hints.push(hint_key(
                "s",
                if running { "stop" } else { "start" },
                Key::Char('s'),
            ));
            hints.push(hint_key("x", "remove", Key::Char('x')));
            // *(step 6, mods)* Least useful last: dropped first.
            if !super::mods::applicable(data, ui).is_empty() {
                hints.push(hint_key("M", "mod actions", Key::Char('M')));
            }
            hints
        };
        if !agent.running {
            let mut hints = act_on(false);
            hints.retain(|hint| hint.key != "m");
            return (Some((format!("{name} is not running"), DIM)), hints);
        }
        let status = match agent.state {
            AgentState::Blocked => Some((
                format!(
                    "{} {name} is blocked{}",
                    g.g("◆", "!"),
                    agent
                        .message
                        .as_deref()
                        .map(|message| format!(": {}", escape_for_terminal(message)))
                        .unwrap_or_default()
                ),
                WARN,
            )),
            AgentState::Done => Some((
                format!(
                    "{} {name} is done{}",
                    g.g("✓", "+"),
                    agent
                        .last_report
                        .as_ref()
                        .map(|report| format!("; its report went to {}", report.to))
                        .unwrap_or_default()
                ),
                DIM,
            )),
            _ if agent.inbox.undelivered > 0 => Some((
                format!(
                    "{} {} for {name}{}",
                    g.g("✉", "@"),
                    plural(agent.inbox.undelivered, "message waits", "messages wait"),
                    agent
                        .delivery
                        .as_deref()
                        .map(|why| format!(": {}", escape_for_terminal(why)))
                        .unwrap_or_default()
                ),
                DIM,
            )),
            _ => None,
        };
        return (status, act_on(true));
    }
    match &ui.sel {
        Some(Sel::Here) => (
            Some((
                format!("{} has a team file and is not up", data.here.name),
                DIM,
            )),
            vec![hint_key("u", "start it", Key::Char('u'))],
        ),
        Some(Sel::Ws(_)) => {
            let ws = ui.ws(data);
            let name = ws.map(|ws| ws.name.clone()).unwrap_or_default();
            let mut hints = vec![hint_key("u", "up", Key::Char('u'))];
            if ws.is_some_and(|ws| ws.agents.iter().any(|agent| agent.running)) {
                hints.push(hint_key("d", "down", Key::Char('d')));
            }
            if ws.is_some_and(|ws| {
                data.extra
                    .get(&ws.id)
                    .is_some_and(|extra| !extra.workflows.is_empty())
            }) {
                hints.push(hint_key("r", "run", Key::Char('r')));
            }
            hints.push(hint_key("b", "board", Key::Char('b')));
            if ws.is_some_and(|ws| !ws.agents.is_empty()) {
                hints.push(hint_key(g.g("↓", "j"), "an agent", Key::Down));
            }
            if !super::mods::applicable(data, ui).is_empty() {
                hints.push(hint_key("M", "mod actions", Key::Char('M')));
            }
            (Some((escape_for_terminal(&name), DIM)), hints)
        }
        _ => {
            if data.here.team {
                (
                    Some(("the team in this folder is not up".to_owned(), DIM)),
                    vec![hint_key("u", "start it", Key::Char('u'))],
                )
            } else {
                (
                    Some(("no team here".to_owned(), DIM)),
                    vec![hint_key(
                        "i",
                        "write a starter pondlet.toml",
                        Key::Char('i'),
                    )],
                )
            }
        }
    }
}

fn footer(frame: &mut Frame<Act>, data: &Data, ui: &Ui) {
    let g = frame.glyphs.clone();
    let y = frame.h - 1;
    let w = frame.w;
    // `? help` and `q quit` are always there; `L layout` when it fits.
    let mut buttons = vec![
        ("L", "layout", Key::Char('L')),
        ("?", "help", Key::Char('?')),
        ("q", "quit", Key::Char('q')),
    ];
    if w < 64 {
        buttons.remove(0);
    }
    let right_width: usize = buttons
        .iter()
        .map(|(key, label, _)| 2 + g.width(key) + 1 + g.width(label))
        .sum::<usize>()
        + 1;
    let start = w.saturating_sub(right_width as u16);
    let mut col = start;
    for (key, label, pressed) in buttons {
        let begin = col + 2;
        col = frame.put(begin, y, key, KEY, w);
        col = frame.put(col, y, &format!(" {label}"), LABEL, w);
        frame.hit(y, begin, col, Act::Key(pressed));
    }
    let (mut status, mut hints) = match ui.live_flash(data.now_ms) {
        Some(flash) => (
            Some((
                escape_for_terminal(&flash.text),
                match flash.kind {
                    FlashKind::Info => DIM,
                    FlashKind::Done => OK,
                    FlashKind::Error => ERR,
                },
            )),
            Vec::new(),
        ),
        None => hint(data, ui, &g),
    };
    // From column 1 to a space before the buttons.
    let room = usize::from(start).saturating_sub(2);
    let sep = dot(&g);
    let hints_width = |hints: &[Hint]| {
        hints
            .iter()
            .map(|hint| g.width(&hint.key) + 1 + g.width(&hint.label))
            .sum::<usize>()
            + hints.len().saturating_sub(1) * g.width(sep)
    };
    let status_width =
        |status: &Option<(String, Style)>| status.as_ref().map_or(0, |(text, _)| g.width(text));
    loop {
        let gap = if status.is_some() && !hints.is_empty() {
            3
        } else {
            0
        };
        let used = status_width(&status) + gap + hints_width(&hints);
        if used <= room {
            break;
        }
        // The keys go first, least useful first, down to the one that
        // matters most; then that one too if the line then fits whole;
        // else the line is cut where it can be read.
        if hints.len() > 1 {
            hints.pop();
            continue;
        }
        if !hints.is_empty() && status_width(&status) <= room {
            hints.pop();
            continue;
        }
        let left_for_status = room.saturating_sub(gap + hints_width(&hints));
        if let Some((text, style)) = &status
            && left_for_status >= 16
            && let Some(cut) = fit_words(&g, text, left_for_status)
        {
            status = Some((cut, *style));
            break;
        }
        if !hints.is_empty() {
            hints.pop();
            continue;
        }
        if let Some((text, style)) = &status {
            let cut =
                fit_words(&g, text, room).unwrap_or_else(|| clip(&g, text, room, g.g("…", "~")));
            status = Some((cut, *style));
        }
        break;
    }
    let limit = start.saturating_sub(1);
    let mut col = 1;
    if let Some((text, style)) = &status {
        col = frame.put(col, y, text, *style, limit);
        if !hints.is_empty() {
            col += 3;
        }
    }
    for (index, hint) in hints.iter().enumerate() {
        if index > 0 {
            col = frame.put(col, y, sep, FAINT, limit);
        }
        let begin = col;
        col = frame.put(col, y, &hint.key, KEY, limit);
        col = frame.put(col, y, &format!(" {}", hint.label), DIM, limit);
        frame.hit(y, begin, col, hint.act.clone());
    }
}

// --------------------------------------------------------------- overlays

/// `text` broken into lines of at most `room` cells, at words.
fn wrap(g: &Glyphs, text: &str, room: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let wanted = if line.is_empty() {
            g.width(word)
        } else {
            g.width(&line) + 1 + g.width(word)
        };
        if wanted > room && !line.is_empty() {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    out.push(line);
    out
}

/// The help: what each key does, in two columns where they fit (moving
/// about on the left, acting on the right), else in one.
fn help_lines(g: &Glyphs, inner: usize) -> Vec<Vec<(String, Style)>> {
    let enter = format!("{}  a", g.g("⏎", "enter"));
    let arrows = format!("{}  j k", g.g("↑ ↓", "up dn"));
    let moving: Vec<(String, &str)> = vec![
        (arrows, "move, or scroll a box"),
        ("PgUp PgDn".to_owned(), "a page up / down"),
        ("Home End".to_owned(), "the top / the end (g G)"),
        ("tab".to_owned(), "next box (shift-tab back)"),
        ("1-9".to_owned(), "switch tab"),
        ("w".to_owned(), "next panel in a box"),
        ("v".to_owned(), "inbox / reports"),
        ("L".to_owned(), "next layout"),
        ("q  Ctrl-C".to_owned(), "quit; agents keep running"),
    ];
    let acting: Vec<(String, &str)> = vec![
        (enter, "attach (Ctrl-] returns)"),
        ("m".to_owned(), "message the agent"),
        ("c".to_owned(), "message a #channel"),
        ("s".to_owned(), "stop / start the agent"),
        ("x".to_owned(), "remove the agent"),
        ("u  d".to_owned(), "up / down the team"),
        ("r  R".to_owned(), "start / stop a run"),
        ("b".to_owned(), "append to the board"),
        ("S".to_owned(), "start / stop the daemon"),
        ("i".to_owned(), "write a starter team file"),
        ("M".to_owned(), "a mod's actions"),
    ];
    let entry = |keys: &str, what: &str, key_w: usize, width: usize| {
        let mut line = vec![
            (keys.to_owned(), KEY),
            (" ".repeat(key_w.saturating_sub(g.width(keys)) + 1), PLAIN),
        ];
        let what = fit_words(g, what, width.saturating_sub(key_w + 1))
            .unwrap_or_else(|| clip(g, what, width.saturating_sub(key_w + 1), "…"));
        line.push((what, PLAIN));
        line
    };
    let key_w = |entries: &[(String, &str)]| {
        entries
            .iter()
            .map(|(keys, _)| g.width(keys))
            .max()
            .unwrap_or(0)
    };
    let (left_key, right_key) = (key_w(&moving), key_w(&acting));
    let col_width = |entries: &[(String, &str)], key: usize| {
        entries
            .iter()
            .map(|(_, what)| key + 1 + g.width(what))
            .max()
            .unwrap_or(0)
    };
    let left_width = col_width(&moving, left_key);
    let right_width = col_width(&acting, right_key);
    let mut lines = Vec::new();
    if left_width + 2 + right_width <= inner {
        for index in 0..moving.len().max(acting.len()) {
            let mut line = Vec::new();
            if let Some((keys, what)) = moving.get(index) {
                line = entry(keys, what, left_key, left_width);
            }
            let used: usize = line.iter().map(|(text, _)| g.width(text)).sum();
            if let Some((keys, what)) = acting.get(index) {
                line.push((" ".repeat(left_width + 2 - used), PLAIN));
                line.extend(entry(keys, what, right_key, right_width));
            }
            lines.push(line);
        }
    } else {
        let key = left_key.max(right_key);
        for (keys, what) in moving.iter().chain(&acting) {
            lines.push(entry(keys, what, key, inner));
        }
    }
    lines.push(Vec::new());
    lines.push(vec![(
        "Every highlighted key in a border is a button too.".to_owned(),
        DIM,
    )]);
    lines.push(vec![(
        "Destructive keys ask first; esc, n or q cancel.".to_owned(),
        DIM,
    )]);
    lines
}

/// A dialog over the frame: what is under it goes quiet, and a margin of
/// one blank cell keeps its edge clean of the boxes below.
fn overlay(
    frame: &mut Frame<Act>,
    title: &str,
    mut body: Vec<Vec<(String, Style)>>,
    buttons: &[Item],
    input: Option<&str>,
) {
    let g = frame.glyphs.clone();
    let w = frame.w;
    let h = frame.h;
    let line_width =
        |line: &[(String, Style)]| -> usize { line.iter().map(|(text, _)| g.width(text)).sum() };
    let mut inner = (g.width(title) + 6).max(items_width(&g, buttons) + 4);
    for line in &body {
        inner = inner.max(line_width(line) + 2);
    }
    if input.is_some() {
        inner = inner.max(60);
    }
    // Two columns each side: the margin, and the boxes below it.
    let inner = inner.min(usize::from(w).saturating_sub(6)) as u16;
    // Two rows above and below: the header or footer, and the margin.
    let most = h.saturating_sub(6) as usize;
    if body.len() > most && most > 0 {
        let hidden = body.len() - (most - 1);
        body.truncate(most - 1);
        body.push(vec![(
            format!(
                "{} {hidden} more - a taller terminal shows them",
                g.g("…", "~")
            ),
            FAINT,
        )]);
    }
    let rows = body.len() as u16 + 2;
    let top = (h.saturating_sub(rows) / 2).max(2);
    let left = w.saturating_sub(inner + 2) / 2;
    let rect = Rect::new(left, top, inner + 2, rows.min(h.saturating_sub(top + 2)));
    // What is under it goes quiet, and its edge gets a blank margin - to
    // the screen's edges when only a sliver of the boxes below would be
    // left beside it.
    frame.restyle(Rect::new(0, 0, w, h), |_| UNDER);
    let margin_top = rect.y.saturating_sub(1).max(1);
    let margin_bottom = (rect.bottom() + 1).min(h - 1);
    let (band_x, band_w) = if rect.x < 8 || w.saturating_sub(rect.right()) < 8 {
        (0, w)
    } else {
        (rect.x - 1, rect.w + 2)
    };
    frame.fill(
        Rect::new(
            band_x,
            margin_top,
            band_w,
            margin_bottom.saturating_sub(margin_top),
        ),
        PLAIN,
    );
    let content_rect = draw_box(
        frame,
        rect,
        Style::fg(Color::Idx(250)),
        &[text(vec![(title.to_owned(), TITLE)])],
        &[],
        buttons,
        &[],
    );
    let content_rect = content(content_rect);
    for (index, line) in body.iter().enumerate() {
        let y = content_rect.y + index as u16;
        if y >= content_rect.bottom() {
            break;
        }
        if index == 0
            && let Some(input) = input
        {
            // The line being typed, its end in view, the cursor after it.
            let cursor = g.g("█", "_");
            let room = usize::from(content_rect.w).saturating_sub(3);
            let shown = escape_for_terminal(input);
            let mut tail: String = shown.clone();
            while g.width(&tail) > room {
                tail.remove(0);
            }
            let mut col = frame.put(content_rect.x, y, "> ", KEY, content_rect.right());
            col = frame.put(col, y, &tail, TITLE, content_rect.right());
            frame.put(col, y, cursor, KEY, content_rect.right());
            continue;
        }
        spans(frame, content_rect.x, y, content_rect.right(), line);
    }
}

// ------------------------------------------------------------------- body

/// Splits `total` cells by `sizes` (shares), the rounding spread so the
/// parts add up exactly.
fn split_cells(total: u16, sizes: &[u32]) -> Vec<u16> {
    let sum: u64 = sizes
        .iter()
        .map(|size| u64::from(*size))
        .sum::<u64>()
        .max(1);
    let mut out = Vec::new();
    let mut used = 0u64;
    let mut acc = 0u64;
    for size in sizes {
        acc += u64::from(*size);
        let end = (u64::from(total) * acc + sum / 2) / sum;
        out.push((end - used) as u16);
        used = end;
    }
    out
}

/// [`split_cells`], then each part raised to its minimum with cells from
/// the parts that have the most to spare (when the minimums fit at all).
fn split_min(total: u16, sizes: &[u32], mins: &[u16]) -> Vec<u16> {
    let mut out = split_cells(total, sizes);
    if mins.iter().map(|min| u32::from(*min)).sum::<u32>() > u32::from(total) {
        return out;
    }
    while let Some(short) = (0..out.len()).find(|index| out[*index] < mins[*index]) {
        let Some(donor) = (0..out.len())
            .filter(|index| out[*index] > mins[*index])
            .max_by_key(|index| out[*index] - mins[*index])
        else {
            break;
        };
        out[donor] -= 1;
        out[short] += 1;
    }
    out
}

const MIN_W: u16 = 12;
const MIN_H: u16 = 3;
/// What the tree's last column would like to show, in cells.
const LAST_WANT: u16 = 28;
/// The tree's fixed columns: state (with the gap before it) and age.
const STATE_W: u16 = 9;
const AGE_W: u16 = 5;

/// What the tree wants of the layout: a width for its columns and a
/// height for a few rows. Neither depends on what the agents say, so a
/// state change never moves a box.
struct Want {
    tree_w: u16,
    tree_h: u16,
}

fn is_tree(ui: &Ui, pane: usize) -> bool {
    ui.panel_of(pane)
        .is_some_and(|(_, panel)| panel.panel == "tree")
}

/// The least height `node` can be given, its first pane being `first`.
fn min_h(ui: &Ui, node: &Node, first: usize, frame_w: u16, want: &Want) -> u16 {
    match node {
        Node::Pane { .. } => {
            if is_tree(ui, first) {
                want.tree_h
            } else {
                MIN_H
            }
        }
        Node::Split { dir, children, .. } => {
            let mut at = first;
            let mut each = Vec::new();
            for child in children {
                each.push(min_h(ui, child, at, frame_w, want));
                at += child.panes().len();
            }
            if *dir == Dir::Row && frame_w >= 110 {
                each.into_iter().max().unwrap_or(MIN_H)
            } else {
                each.into_iter().sum()
            }
        }
    }
}

/// The rect of every pane (by index in reading order).
fn place(
    ui: &Ui,
    node: &Node,
    rect: Rect,
    frame_w: u16,
    want: &Want,
    out: &mut Vec<Rect>,
    pane_index: &mut usize,
) {
    match node {
        Node::Pane { .. } => {
            out.push(rect);
            *pane_index += 1;
        }
        Node::Split {
            dir,
            sizes,
            children,
        } => {
            let side_by_side = *dir == Dir::Row && frame_w >= 110;
            if side_by_side {
                // A tree pane takes the width its columns want: its share
                // at least, half the row at most, clamped to 42-84.
                let mut widths = split_cells(rect.w, sizes);
                let mut first = *pane_index;
                let mut tree_child = None;
                for (index, child) in children.iter().enumerate() {
                    if let Node::Pane { .. } = child
                        && is_tree(ui, first)
                    {
                        tree_child = Some(index);
                    }
                    first += child.panes().len();
                }
                if let Some(tree) = tree_child
                    && children.len() > 1
                {
                    let others = (children.len() - 1) as u16 * MIN_W;
                    let share = widths[tree];
                    let wanted = share
                        .max(want.tree_w)
                        .min(share.max(rect.w / 2))
                        .clamp(42, 84)
                        .min(rect.w.saturating_sub(others));
                    let rest_total = rect.w - wanted;
                    let rest_sizes: Vec<u32> = sizes
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| *index != tree)
                        .map(|(_, size)| *size)
                        .collect();
                    let mut rest = split_cells(rest_total, &rest_sizes).into_iter();
                    for (index, width) in widths.iter_mut().enumerate() {
                        *width = if index == tree {
                            wanted
                        } else {
                            rest.next().unwrap_or(0)
                        };
                    }
                }
                let mut x = rect.x;
                for (child, width) in children.iter().zip(widths) {
                    place(
                        ui,
                        child,
                        Rect::new(x, rect.y, width, rect.h),
                        frame_w,
                        want,
                        out,
                        pane_index,
                    );
                    x += width;
                }
            } else {
                let mut at = *pane_index;
                let mins: Vec<u16> = children
                    .iter()
                    .map(|child| {
                        let min = min_h(ui, child, at, frame_w, want);
                        at += child.panes().len();
                        min
                    })
                    .collect();
                let heights = split_min(rect.h, sizes, &mins);
                let mut y = rect.y;
                for (child, height) in children.iter().zip(heights) {
                    place(
                        ui,
                        child,
                        Rect::new(rect.x, y, rect.w, height),
                        frame_w,
                        want,
                        out,
                        pane_index,
                    );
                    y += height;
                }
            }
        }
    }
}

/// The width of the tree's name column: the widest name with its tree
/// lines, at least 12.
fn name_width(data: &Data, rows: &[Row], g: &Glyphs) -> u16 {
    let mut name_w: usize = 12;
    for row in rows {
        let shown = match row {
            Row::Here => g.width(&data.here.name) + 2,
            Row::Ws(ws) => g.width(&data.workspaces[*ws].name) + 2,
            Row::Agent { ws, agent, prefix } => {
                g.width(prefix) + 2 + g.width(&data.workspaces[*ws].agents[*agent].name)
            }
        };
        name_w = name_w.max(shown);
    }
    name_w.min(60) as u16
}

fn body_panes(frame: &mut Frame<Act>, data: &Data, ui: &mut Ui, body: Rect) {
    let panes_len = ui.panes().len();
    if panes_len == 0 {
        return;
    }
    ui.focus = ui.focus.min(panes_len - 1);
    let g = frame.glyphs.clone();
    let rows = ui.rows(data, &g);
    let want = Want {
        // The mark, the name, state, age, the last column, the margin and
        // the borders.
        tree_w: 1 + name_width(data, &rows, &g) + 2 + STATE_W + AGE_W + LAST_WANT + 1 + 2,
        // The borders, the column header and a few rows.
        tree_h: (rows.len() as u16 + 3).min(7.max(body.h / 3)),
    };
    let mut rects = Vec::new();
    if let Some(tab) = ui.layout.tabs.get(ui.tab) {
        let root = tab.root.clone();
        let mut index = 0;
        place(ui, &root, body, frame.w, &want, &mut rects, &mut index);
    }
    let too_small = rects.iter().any(|rect| rect.w < MIN_W || rect.h < MIN_H);
    ui.fallback = too_small;
    let shown: Vec<(usize, Rect)> = if too_small {
        // The stacked single-pane view: the tree over the focused pane,
        // or the focused pane alone.
        let tree = (0..panes_len).find(|pane| is_tree(ui, *pane));
        let focused = ui.focus;
        match tree {
            Some(tree) if tree != focused && body.h >= 12 => {
                let top = (body.h * 2 / 5).max(5);
                vec![
                    (tree, Rect::new(body.x, body.y, body.w, top)),
                    (
                        focused,
                        Rect::new(body.x, body.y + top, body.w, body.h - top),
                    ),
                ]
            }
            _ => vec![(focused, body)],
        }
    } else {
        rects.into_iter().enumerate().collect()
    };
    for (pane, rect) in shown {
        frame.areas.push(Area { rect, pane });
        draw_pane(frame, data, ui, pane, rect);
    }
}

/// The panel tabs of a pane with several panels, for its top border; the
/// shown one carries what it shows (`extra`).
fn panel_tabs(ui: &Ui, pane: usize, shown: usize) -> Vec<Item> {
    let panes = ui.panes();
    let Some(Node::Pane { panels, .. }) = panes.get(pane) else {
        return Vec::new();
    };
    if panels.len() < 2 {
        return Vec::new();
    }
    panels
        .iter()
        .enumerate()
        .map(|(index, panel)| Item::Tab {
            // `w` shows the next panel: its key is on that one's tab.
            key: if index == (shown + 1) % panels.len() {
                "w".to_owned()
            } else {
                String::new()
            },
            label: panel_title(panel),
            extra: String::new(),
            on: index == shown,
            act: Act::Panel(pane, index),
        })
        .collect()
}

fn panel_title(panel: &PanelRef) -> String {
    match panel.panel.as_str() {
        "tree" => "agents".to_owned(),
        "log" => "daemon log".to_owned(),
        other => other.to_owned(),
    }
}

fn draw_pane(frame: &mut Frame<Act>, data: &Data, ui: &mut Ui, pane: usize, rect: Rect) {
    let Some((shown, panel)) = ui
        .panel_of(pane)
        .map(|(index, panel)| (index, panel.clone()))
    else {
        return;
    };
    let focused = pane == ui.focus;
    let border_style = if focused {
        Style::fg(panel_color(&panel.panel))
    } else {
        UNFOCUSED
    };
    let tabs = panel_tabs(ui, pane, shown);
    let at = Place {
        pane,
        rect,
        style: border_style,
    };
    match panel.panel.as_str() {
        "tree" => tree(frame, data, ui, &at, tabs),
        "terminal" => terminal(frame, data, ui, &at, tabs, &panel),
        "inbox" => inbox(frame, data, ui, &at, tabs),
        "runs" => runs(frame, data, ui, &at, tabs),
        "board" => board(frame, data, ui, &at, tabs),
        "log" => log(frame, data, ui, &at, tabs),
        _ => mod_panel(frame, data, ui, &at, tabs, &panel),
    }
}

/// Where a panel is drawn: its pane, its rect, its border's style.
struct Place {
    pane: usize,
    rect: Rect,
    style: Style,
}

/// The title items: the given title, or a pane's panel tabs when it has
/// several - the shown tab then says what it shows, so a title never
/// repeats the panel's name.
fn titled(tabs: Vec<Item>, title: Vec<(String, Style)>) -> Vec<Item> {
    if tabs.is_empty() {
        return vec![text(title)];
    }
    let extra: String = title[1..].iter().map(|(text, _)| text.as_str()).collect();
    tabs.into_iter()
        .map(|item| match item {
            Item::Tab {
                key,
                label,
                on: true,
                act,
                ..
            } => Item::Tab {
                key,
                label,
                extra: extra.clone(),
                on: true,
                act,
            },
            other => other,
        })
        .collect()
}

/// Lines of text in a content rect, from the top; the rest blank.
fn lines(frame: &mut Frame<Act>, area: Rect, rows: &[Vec<(String, Style)>]) {
    for (index, row) in rows.iter().enumerate() {
        let y = area.y + index as u16;
        if y >= area.bottom() {
            break;
        }
        spans(frame, area.x, y, area.right(), row);
    }
}

/// The empty-state message: what is missing and the key that fills it.
fn empty(parts: &[(&str, Style)]) -> Vec<(String, Style)> {
    parts
        .iter()
        .map(|(text, style)| ((*text).to_owned(), *style))
        .collect()
}

/// What a panel other than the tree says without a daemon (the tree says
/// how to start it).
fn no_daemon_row() -> Vec<(String, Style)> {
    vec![("nothing to show while the daemon is down".to_owned(), FAINT)]
}

/// A list resting at its top (an inbox, a board), scrolled down by the
/// panel's offset, clamped so the last row stays at the bottom. Returns
/// (first row shown, rows above, rows below).
fn scroll_top(ui: &mut Ui, kind: &str, total: usize, visible: usize) -> (usize, usize, usize) {
    let most = total.saturating_sub(visible);
    let skip = ui.scroll.get(kind).copied().unwrap_or(0).min(most);
    if skip == 0 {
        ui.scroll.remove(kind);
    } else {
        ui.scroll.insert(kind.to_owned(), skip);
    }
    let below = total.saturating_sub(skip + visible);
    (skip, skip, below)
}

/// A list resting at its end (a log), scrolled back by the panel's offset.
/// Returns (first row shown, end, rows earlier, rows later).
fn scroll_end(
    ui: &mut Ui,
    kind: &str,
    total: usize,
    visible: usize,
) -> (usize, usize, usize, usize) {
    let most = total.saturating_sub(visible);
    let back = ui.scroll.get(kind).copied().unwrap_or(0).min(most);
    if back == 0 {
        ui.scroll.remove(kind);
    } else {
        ui.scroll.insert(kind.to_owned(), back);
    }
    let end = total - back;
    let begin = end.saturating_sub(visible);
    (begin, end, begin, back)
}

// ------------------------------------------------------------------- tree

/// The tree's columns at a width: the name always; then the state, the
/// age and what the agent last said, which give way in the reverse order
/// as the box narrows (the last column shrinks first, then goes; then the
/// age; then the state word - the glyph before the name still shows it).
struct Columns {
    name_x: u16,
    name_w: u16,
    /// 0 when dropped.
    state_w: u16,
    age_w: u16,
    state_x: u16,
    age_x: u16,
    last_x: u16,
    /// 0 when dropped.
    last_w: u16,
}

fn columns(inner: Rect, name_w: u16) -> Columns {
    let name_x = inner.x + 1;
    // The selection mark and a right margin.
    let avail = inner.w.saturating_sub(2);
    let name_w = name_w.min(avail);
    let rest = avail - name_w;
    let (state_w, age_w) = if rest >= 2 + STATE_W + AGE_W {
        (STATE_W, AGE_W)
    } else if rest >= 2 + STATE_W {
        (STATE_W, 0)
    } else {
        (0, 0)
    };
    let state_x = name_x + name_w + 2;
    let age_x = state_x + state_w;
    let last_x = age_x + age_w;
    let last_w = if state_w > 0 && age_w > 0 {
        (name_x + avail).saturating_sub(last_x)
    } else {
        0
    };
    Columns {
        name_x,
        name_w,
        state_w,
        age_w,
        state_x,
        age_x,
        last_x,
        last_w: if last_w >= 3 { last_w } else { 0 },
    }
}

fn tree(frame: &mut Frame<Act>, data: &Data, ui: &mut Ui, at: &Place, tabs: Vec<Item>) {
    let g = frame.glyphs.clone();
    let rect = at.rect;
    let rows = ui.rows(data, &g);
    let agents: usize = data.workspaces.iter().map(|ws| ws.agents.len()).sum();
    let up = matches!(data.daemon, Daemon::Up { .. });
    // Scrolling: the rows under the column header. The selection is
    // always in view.
    let visible = usize::from(rect.h.saturating_sub(3));
    let selected = ui.sel_row(data, &rows).unwrap_or(0);
    if selected < ui.tree_offset {
        ui.tree_offset = selected;
    }
    if visible > 0 && selected >= ui.tree_offset + visible {
        ui.tree_offset = selected + 1 - visible;
    }
    ui.tree_offset = ui.tree_offset.min(rows.len().saturating_sub(visible));
    ui.tree_page = visible.max(1);
    let page = visible.max(1) as isize;
    let above = ui.tree_offset;
    let below = rows.len().saturating_sub(ui.tree_offset + visible);
    // The buttons: only what can be done now.
    let mut top_right = Vec::new();
    let mut bottom_left = Vec::new();
    let mut bottom_right = Vec::new();
    if up && above > 0 {
        top_right.push(more(&g, true, above, "more", Act::Scroll(at.pane, -page)));
    }
    if up && below > 0 {
        bottom_right.push(more(&g, false, below, "more", Act::Scroll(at.pane, page)));
    }
    if up {
        let ws = ui.ws(data);
        if ui.ws_dir(data).is_some() {
            top_right.push(button("u", "up", Key::Char('u')));
        }
        if ws.is_some_and(|ws| ws.agents.iter().any(|agent| agent.running)) {
            top_right.push(button("d", "down", Key::Char('d')));
        }
        match ui.agent(data) {
            // *(step 5)* The built-in top agent has no terminal: no
            // attach, start or stop to offer - and a message only to its
            // brain, while a run goes.
            Some((ws, agent)) if agent.is_conductor() => {
                if super::model::conductor_refusal(data, ws, agent).is_none() {
                    bottom_left.push(button("m", "message", Key::Char('m')));
                }
                bottom_left.push(button("x", "remove", Key::Char('x')));
            }
            Some((_, agent)) => {
                if agent.running {
                    bottom_left.push(button(g.g("⏎", "enter"), "attach", Key::Enter));
                }
                bottom_left.push(button("m", "message", Key::Char('m')));
                bottom_left.push(button(
                    "s",
                    if agent.running { "stop" } else { "start" },
                    Key::Char('s'),
                ));
                bottom_left.push(button("x", "remove", Key::Char('x')));
            }
            None => {}
        }
        if ws.is_some_and(|ws| {
            data.extra
                .get(&ws.id)
                .is_some_and(|extra| !extra.channels.is_empty())
        }) {
            bottom_right.push(button("c", "#channel", Key::Char('c')));
        }
    }
    let mut title = vec![("agents".to_owned(), TITLE)];
    if up {
        title.push((format!(" {agents}"), DIM));
    }
    let inner = draw_box(
        frame,
        rect,
        at.style,
        &titled(tabs, title),
        &top_right,
        &bottom_left,
        &bottom_right,
    );
    if inner.h == 0 || inner.w < 4 {
        return;
    }
    let area = content(inner);
    match &data.daemon {
        Daemon::Up { .. } => {}
        Daemon::Lost(reason) => {
            lines(
                frame,
                area,
                &[
                    empty(&[("lost the daemon:", ERR)]),
                    vec![(escape_for_terminal(reason), DIM)],
                    empty(&[("S", KEY), (" starts it again", DIM)]),
                ],
            );
            return;
        }
        Daemon::NotRunning | Daemon::Unknown => {
            let mut rows = vec![
                empty(&[("the daemon is not running", WARN)]),
                empty(&[("S", KEY), (" starts it", DIM)]),
            ];
            if data.here.team {
                rows.push(Vec::new());
                rows.push(vec![
                    ("then ".to_owned(), DIM),
                    ("u".to_owned(), KEY),
                    (format!(" starts {}", data.here.name), DIM),
                ]);
            }
            lines(frame, area, &rows);
            return;
        }
    }
    if rows.is_empty() {
        let mut shown = vec![
            empty(&[("no team is up here", DIM)]),
            empty(&[("i", KEY), (" writes a starter pondlet.toml in", DIM)]),
        ];
        if let Some(dir) = short_path(
            &g,
            &escape_for_terminal(&data.here.dir),
            usize::from(area.w),
        ) {
            shown.push(vec![(dir, FAINT)]);
        }
        lines(frame, area, &shown);
        return;
    }
    let cols = columns(inner, name_width(data, &rows, &g));
    let name_end = cols.name_x + cols.name_w;
    // The column header.
    let header_y = inner.y;
    frame.put(cols.name_x, header_y, "name", HEAD, name_end);
    if cols.state_w > 0 {
        frame.put(cols.state_x, header_y, "state", HEAD, inner.right());
    }
    if cols.age_w > 0 {
        frame.put(cols.age_x, header_y, "age", HEAD, inner.right());
    }
    if cols.last_w >= 4 {
        frame.put(cols.last_x, header_y, "last", HEAD, inner.right());
    }
    // Where a row's own words end: before the right margin.
    let row_end = inner.right().saturating_sub(1);
    let ellipsis = g.g("…", "~").to_owned();
    for (shown, index) in (ui.tree_offset..rows.len()).enumerate() {
        if shown >= visible {
            break;
        }
        let y = inner.y + 1 + shown as u16;
        let row = &rows[index];
        let is_selected = index == selected;
        if is_selected {
            frame.put(inner.x, y, g.g("▌", ">"), KEY, inner.right());
        }
        match row {
            Row::Here => {
                let col = frame.put(
                    cols.name_x,
                    y,
                    &format!("{} ", g.g("▸", ">")),
                    DIM,
                    name_end,
                );
                let name = clip(
                    &g,
                    &escape_for_terminal(&data.here.name),
                    usize::from(name_end.saturating_sub(col)),
                    &ellipsis,
                );
                frame.put(col, y, &name, TITLE, name_end);
                if cols.state_w > 0 {
                    frame.put(cols.state_x, y, "down", DIM, row_end);
                }
                if cols.age_w > 0 {
                    spans(
                        frame,
                        cols.age_x,
                        y,
                        row_end,
                        &[("u".to_owned(), KEY), (" starts it".to_owned(), DIM)],
                    );
                }
            }
            Row::Ws(ws_index) => {
                let ws = &data.workspaces[*ws_index];
                let (glyph, look, word) = ws_look(&g, ws.state);
                let col = frame.put(cols.name_x, y, &format!("{glyph} "), look, name_end);
                let name = clip(
                    &g,
                    &escape_for_terminal(&ws.name),
                    usize::from(name_end.saturating_sub(col)),
                    &ellipsis,
                );
                frame.put(col, y, &name, TITLE, name_end);
                if cols.state_w > 0 {
                    frame.put(cols.state_x, y, word, look, cols.age_x.saturating_sub(1));
                }
                if cols.age_w > 0 {
                    // *(step 5)* The built-in top agent is up while its
                    // team is.
                    let running = ws
                        .agents
                        .iter()
                        .filter(|agent| agent.running || agent.is_conductor())
                        .count();
                    let count = format!("{running}/{} up", ws.agents.len());
                    let room = usize::from(row_end.saturating_sub(cols.age_x));
                    let mut parts = vec![(count.clone(), DIM)];
                    let sep = dot(&g);
                    let left = room.saturating_sub(g.width(&count) + g.width(sep));
                    if let Some(dir) = short_path(&g, &escape_for_terminal(&ws.dir), left) {
                        parts.push((sep.to_owned(), FAINT));
                        parts.push((dir, FAINT));
                    }
                    spans(frame, cols.age_x, y, row_end, &parts);
                }
            }
            Row::Agent { ws, agent, prefix } => {
                let agent = &data.workspaces[*ws].agents[*agent];
                let col = frame.put(cols.name_x, y, prefix, FAINT, name_end);
                let (glyph, look, word) = agent_look(&g, agent);
                let col = frame.put(col, y, glyph, look, name_end);
                let col = frame.put(col, y, " ", PLAIN, name_end);
                let name = clip(
                    &g,
                    &agent.name,
                    usize::from(name_end.saturating_sub(col)),
                    &ellipsis,
                );
                frame.put(col, y, &name, PLAIN, name_end);
                if cols.state_w > 0 {
                    // Not running, it has no age: its word may use that
                    // column.
                    let word_end = if agent.running && cols.age_w > 0 {
                        cols.age_x - 1
                    } else if cols.last_w > 0 {
                        cols.last_x - 1
                    } else {
                        row_end
                    };
                    frame.put(cols.state_x, y, &word, look, word_end);
                }
                if agent.running && cols.age_w > 0 {
                    frame.put(
                        cols.age_x,
                        y,
                        &age(data.now_ms, agent.since_ms),
                        DIM,
                        cols.last_x,
                    );
                }
                if cols.last_w > 0 {
                    let parts = teaser(agent, &g, usize::from(cols.last_w));
                    spans(frame, cols.last_x, y, row_end, &parts);
                }
            }
        }
        if is_selected {
            frame.restyle(Rect::new(inner.x + 1, y, inner.w - 1, 1), |style| Style {
                bg: SELECTED_BG,
                bold: style.bold || style == PLAIN,
                ..style
            });
        }
        frame.hit(y, inner.x, inner.right(), Act::Row(index));
    }
}

/// An agent's glyph, style and state word: its state while it runs, else
/// how it ended.
fn agent_look(g: &Glyphs, agent: &AgentView) -> (&'static str, Style, String) {
    // *(step 5)* The built-in top agent: run by the daemon, never "running";
    // `conductor` is the word `ls` shows for it.
    if agent.is_conductor() {
        return (
            g.g("▸", ">"),
            Style::fg(Color::Ansi(6)),
            "conductor".to_owned(),
        );
    }
    if agent.running {
        let (glyph, style, word) = state_look(g, agent.state);
        return (glyph, style, word.to_owned());
    }
    let word = match &agent.exit {
        Some(exit) if exit.killed => "stopped".to_owned(),
        Some(exit) => match exit.code {
            Some(code) => format!("exited {code}"),
            None => "exited".to_owned(),
        },
        None if agent.note.is_some() => "not started".to_owned(),
        None => "stopped".to_owned(),
    };
    ("-", DIM, word)
}

/// The tree's last column in `room` cells: the mail badge (`✉3`), then
/// what the agent last said or why its mail waits - each shown whole or
/// cut at a clause or a word, never as a fragment.
fn teaser(agent: &AgentView, g: &Glyphs, room: usize) -> Vec<(String, Style)> {
    let mut out = Vec::new();
    let mut left = room;
    if agent.inbox.undelivered > 0 {
        let badge = format!("{}{}", g.g("✉", "@"), agent.inbox.undelivered);
        let width = g.width(&badge);
        if width > left {
            return out;
        }
        out.push((badge, WARN));
        left -= width;
        if left < 4 {
            return out;
        }
        out.push((" ".to_owned(), PLAIN));
        left -= 1;
    }
    // Cut short, a teaser keeps a few words or is not shown: `its…` says
    // nothing.
    let ellipsis = g.g("…", "~");
    let says = |text: &str, left: usize| {
        fit_words(g, &escape_for_terminal(text), left)
            .filter(|cut| !cut.ends_with(ellipsis) || g.width(cut) >= 8)
    };
    let push = |text: Option<String>, style: Style, out: &mut Vec<(String, Style)>| {
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            out.push((text, style));
        }
    };
    if agent.is_conductor() {
        push(
            agent
                .note
                .as_deref()
                .and_then(|note| says(conductor_note(note), left)),
            DIM,
            &mut out,
        );
    } else if agent.state == AgentState::Blocked
        && let Some(message) = &agent.message
    {
        push(says(message, left), PLAIN, &mut out);
    } else if let Some(report) = &agent.last_report {
        // `→ developer: what it said`, or just where it went.
        let to = format!("{} {}", g.g("→", "->"), report.to);
        if g.width(&to) <= left {
            let rest = left - g.width(&to);
            match says(&report.text, rest.saturating_sub(2)).filter(|_| rest > 2) {
                Some(text) => {
                    out.push((format!("{to}:"), DIM));
                    out.push((format!(" {text}"), DIM));
                }
                None => out.push((to, DIM)),
            }
        }
    } else if let Some(why) = &agent.delivery {
        push(says(why, left), DIM, &mut out);
    } else if let Some(note) = &agent.note {
        push(says(note, left), DIM, &mut out);
    } else if let Some(message) = &agent.message {
        push(says(message, left), DIM, &mut out);
    }
    if out.last().is_some_and(|(text, _)| text == " ") {
        out.pop();
    }
    out
}

/// *(step 5)* The built-in top agent's note without its first clause ("the
/// built-in top agent, run by the daemon"), which its word and its box's
/// title already say: what is left is its brain and when it is asked.
fn conductor_note(note: &str) -> &str {
    note.split_once("; ").map_or(note, |(_, rest)| rest)
}

// --------------------------------------------------------------- terminal

/// The agent a terminal panel shows: `@selected`, `@root` (the selected
/// team's top agent), `@n` of the selected team, or a name in it.
pub fn terminal_target<'a>(
    data: &'a Data,
    ui: &Ui,
    panel: &PanelRef,
    glyphs: &Glyphs,
) -> Option<(&'a WorkspaceView, &'a AgentView)> {
    let wanted = panel
        .params
        .get("agent")
        .map(String::as_str)
        .unwrap_or("@selected");
    if wanted == "@selected" {
        return ui.agent(data);
    }
    let ws = ui.ws(data)?;
    if wanted == "@root" {
        let root = ws.root.as_deref()?;
        return ws
            .agents
            .iter()
            .find(|agent| agent.name == root)
            .map(|agent| (ws, agent));
    }
    if let Some(number) = wanted.strip_prefix('@') {
        let n: usize = number.parse().ok()?;
        let order = super::model::agent_order(ws, glyphs.g("├─", "|-"), glyphs.g("└─", "`-"), "|");
        let (index, _) = order.get(n.checked_sub(1)?)?;
        return Some((ws, &ws.agents[*index]));
    }
    ws.agents
        .iter()
        .find(|agent| agent.name == wanted)
        .map(|agent| (ws, agent))
}

fn terminal(
    frame: &mut Frame<Act>,
    data: &Data,
    ui: &Ui,
    at: &Place,
    tabs: Vec<Item>,
    panel: &PanelRef,
) {
    let g = frame.glyphs.clone();
    let up = matches!(data.daemon, Daemon::Up { .. });
    let target = if up {
        terminal_target(data, ui, panel, &g)
    } else {
        None
    };
    let fixed = panel
        .params
        .get("agent")
        .is_some_and(|agent| agent != "@selected");
    // On a panel bound to one agent, the buttons act on that agent.
    let on = |key: Key| match (fixed, target) {
        (true, Some((ws, agent))) => Act::On(Sel::Agent(ws.id.clone(), agent.name.clone()), key),
        _ => Act::Key(key),
    };
    let mut title = vec![("terminal".to_owned(), TITLE)];
    if let Some((_, agent)) = target {
        let (glyph, look, word) = agent_look(&g, agent);
        // *(step 5)* The built-in top agent's word is its kind: said once.
        let word = if agent.is_conductor() {
            "built-in top agent".to_owned()
        } else {
            word
        };
        title = vec![
            (agent.name.clone(), TITLE),
            (format!(" {glyph} {word}"), look),
        ];
    }
    // *(step 5)* The built-in top agent has no terminal to attach to or
    // type into; a stopped agent has none to attach to.
    let mut top_right = Vec::new();
    let mut bottom_left = Vec::new();
    if let Some((_, agent)) = target
        && !agent.is_conductor()
    {
        if agent.running {
            top_right.push(Item::Button {
                key: g.g("⏎", "enter").to_owned(),
                label: "attach".to_owned(),
                act: on(Key::Enter),
            });
        }
        bottom_left.push(Item::Button {
            key: "m".to_owned(),
            label: "message".to_owned(),
            act: on(Key::Char('m')),
        });
    }
    let inner = draw_box(
        frame,
        at.rect,
        at.style,
        &titled(tabs, title),
        &top_right,
        &bottom_left,
        &[],
    );
    if inner.h == 0 || inner.w < 4 {
        return;
    }
    let area = content(inner);
    if !up {
        lines(frame, area, &[no_daemon_row()]);
        return;
    }
    let Some((ws, agent)) = target else {
        let wanted = panel
            .params
            .get("agent")
            .map(String::as_str)
            .unwrap_or("@selected");
        let rows = if wanted == "@selected" {
            vec![vec![
                ("no agent selected - ".to_owned(), DIM),
                (g.g("↑ ↓", "j k").to_owned(), KEY),
                (" selects one".to_owned(), DIM),
            ]]
        } else if wanted == "@root" {
            vec![vec![(
                match ui.ws(data) {
                    Some(ws) => {
                        format!("{} has no top agent (no root)", ws.name)
                    }
                    None => "no team selected - its top agent shows here".to_owned(),
                },
                DIM,
            )]]
        } else {
            vec![vec![(
                format!(
                    "no agent {wanted} in {}",
                    ui.ws(data)
                        .map_or("the selected team".to_owned(), |ws| ws.name.clone())
                ),
                DIM,
            )]]
        };
        lines(frame, area, &rows);
        return;
    };
    if agent.is_conductor() {
        let mut rows = vec![vec![("no terminal: the daemon runs it".to_owned(), DIM)]];
        if let Some(note) = agent.note.as_deref().map(conductor_note) {
            for line in wrap(&g, &escape_for_terminal(note), usize::from(area.w)) {
                rows.push(vec![(line, DIM)]);
            }
        }
        lines(frame, area, &rows);
        return;
    }
    if !agent.running {
        let mut rows = vec![vec![
            (format!("{} is not running - ", agent.name), DIM),
            ("s".to_owned(), KEY),
            (" starts it".to_owned(), DIM),
        ]];
        if let Some(note) = &agent.note {
            rows.push(vec![(escape_for_terminal(note), DIM)]);
        }
        lines(frame, area, &rows);
        return;
    }
    // A head line: where the state came from and when, the process, the
    // mail.
    let sep = dot(&g);
    let source = agent.source.as_str();
    let from = if source == "none" {
        "no state source".to_owned()
    } else {
        format!(
            "state from {source}, {} ago",
            age(data.now_ms, agent.since_ms)
        )
    };
    let mut head = vec![(
        format!(
            "{from}{sep}pid {}",
            agent.pid.map_or("-".to_owned(), |pid| pid.to_string())
        ),
        DIM,
    )];
    if agent.inbox.undelivered > 0 {
        head.push((
            format!("{sep}{} {} waiting", g.g("✉", "@"), agent.inbox.undelivered),
            WARN,
        ));
    }
    // Why its CLI's own hooks do not report its state, when that was not
    // the team file's choice - whole if it fits, else just that, else not.
    if let Some(reason) = agent
        .hooks
        .as_ref()
        .filter(|hooks| !hooks.installed)
        .and_then(|hooks| hooks.reason.as_deref())
        .filter(|reason| !reason.starts_with("hooks = \"none\""))
    {
        let used: usize = head.iter().map(|(text, _)| text.chars().count()).sum();
        let room = usize::from(area.w).saturating_sub(used);
        let whole = format!("{sep}no hooks: {}", escape_for_terminal(reason));
        let short = format!("{sep}no hooks");
        if whole.chars().count() <= room {
            head.push((whole, FAINT));
        } else if short.chars().count() <= room {
            head.push((short, FAINT));
        }
    }
    spans(frame, area.x, area.y, area.right(), &head);
    let screen_area = Rect::new(area.x, area.y + 1, area.w, area.h.saturating_sub(1));
    let preview = data.previews.get(&(ws.id.clone(), agent.name.clone()));
    let Some(preview) = preview else {
        lines(
            frame,
            screen_area,
            &[vec![("(connecting to its screen)".to_owned(), FAINT)]],
        );
        return;
    };
    let mut shown: Vec<&String> = preview.lines.iter().collect();
    let back = ui.scroll.get("terminal").copied().unwrap_or(0);
    let room = usize::from(screen_area.h);
    let end = shown
        .len()
        .saturating_sub(back.min(shown.len().saturating_sub(room.min(shown.len()))));
    let begin = end.saturating_sub(room);
    shown = shown[begin..end].to_vec();
    if shown.is_empty() {
        lines(
            frame,
            screen_area,
            &[vec![("(no output yet)".to_owned(), FAINT)]],
        );
    }
    // The screen is plain text already (interpreted, not raw); cut, not
    // ellipsised, as a terminal would.
    for (index, line) in shown.iter().enumerate() {
        let y = screen_area.y + index as u16;
        if y >= screen_area.bottom() {
            break;
        }
        frame.put(screen_area.x, y, line, PLAIN, screen_area.right());
    }
    if let Some(note) = &preview.note {
        let y = screen_area.bottom().saturating_sub(1);
        spans(
            frame,
            screen_area.x,
            y,
            screen_area.right(),
            &[(escape_for_terminal(note), DIM)],
        );
    }
}

// ------------------------------------------------------------------ inbox

fn status_style(status: &str) -> Style {
    match status {
        "undelivered" | "typing" => WARN,
        "unconfirmed" => Style::fg(Color::Idx(214)),
        "delivered" | "read" | "for-user" => OK,
        "cancelled" => FAINT,
        _ => DIM,
    }
}

fn inbox(frame: &mut Frame<Act>, data: &Data, ui: &mut Ui, at: &Place, tabs: Vec<Item>) {
    let g = frame.glyphs.clone();
    let up = matches!(data.daemon, Daemon::Up { .. });
    let reports_view = ui.reports_view;
    let sep = dot(&g);
    let mut title = vec![(
        if reports_view { "reports" } else { "inbox" }.to_owned(),
        TITLE,
    )];
    let ws = if up { ui.ws(data) } else { None };
    let selected = if up { ui.agent(data) } else { None };
    if let Some((_, agent)) = selected {
        title.push((format!("{sep}{}", agent.name), DIM));
    } else if let Some(ws) = ws {
        title.push((format!("{sep}{}", escape_for_terminal(&ws.name)), DIM));
    }
    let mut rows: Vec<Vec<(String, Style)>> = Vec::new();
    let now = data.now_ms;
    if !up {
        rows.push(no_daemon_row());
    } else if ws.is_none() {
        rows.push(vec![(
            "no team selected - its mail shows here".to_owned(),
            DIM,
        )]);
    } else if let (true, Some(ws)) = (reports_view, ws) {
        let reports = data
            .extra
            .get(&ws.id)
            .map(|extra| extra.reports.clone())
            .unwrap_or_default();
        let name = selected.map(|(_, agent)| agent.name.clone());
        let mut reports: Vec<_> = reports
            .into_iter()
            .filter(|report| {
                name.as_ref()
                    .is_none_or(|name| report.from == *name || report.to == *name)
            })
            .collect();
        reports.reverse();
        if reports.is_empty() {
            rows.push(vec![(
                "no reports yet - an agent hands one up with `pondlet report`".to_owned(),
                DIM,
            )]);
        }
        for report in reports {
            rows.push(vec![
                (format!("{:>3} ", age(now, Some(report.at_ms))), DIM),
                (
                    format!("{} {} {} ", report.from, g.g("→", "->"), report.to),
                    if report.blocked { WARN } else { PLAIN },
                ),
                (
                    format!("({}) ", report.status),
                    status_style(&report.status),
                ),
                (escape_for_terminal(&report.text), PLAIN),
            ]);
        }
    } else if let Some((_, agent)) = selected {
        let inbox = &agent.inbox;
        let mut summary = vec![(
            if inbox.undelivered > 0 {
                format!(
                    "{} {} waiting",
                    g.g("✉", "@"),
                    plural(inbox.undelivered, "message", "messages")
                )
            } else {
                "no mail waiting".to_owned()
            },
            if inbox.undelivered > 0 { WARN } else { DIM },
        )];
        if inbox.unconfirmed > 0 {
            summary.push((
                format!(
                    "{sep}{} unconfirmed (typed, never confirmed)",
                    inbox.unconfirmed
                ),
                status_style("unconfirmed"),
            ));
        }
        summary.push((format!("{sep}{} in all", inbox.total), DIM));
        rows.push(summary);
        if let Some(why) = &agent.delivery {
            rows.push(vec![
                ("waits: ".to_owned(), DIM),
                (escape_for_terminal(why), WARN),
            ]);
        }
        if let Some(report) = &agent.last_report {
            rows.push(vec![
                (
                    format!("last report {} {} ", g.g("→", "->"), report.to),
                    if report.blocked { WARN } else { DIM },
                ),
                (
                    format!("({}, {}) ", report.status, age(now, Some(report.at_ms))),
                    DIM,
                ),
                (escape_for_terminal(&report.text), PLAIN),
            ]);
        }
        let brain_listens = agent.is_conductor()
            && ws.is_some_and(|ws| super::model::conductor_refusal(data, ws, agent).is_none());
        if inbox.messages.is_empty() && brain_listens {
            rows.push(empty(&[
                ("no messages - ", DIM),
                ("m", KEY),
                (" writes to its brain", DIM),
            ]));
        } else if inbox.messages.is_empty() && agent.is_conductor() {
            rows.push(empty(&[
                (
                    "it takes no messages: it reads the reports no wire routes - ",
                    DIM,
                ),
                ("v", KEY),
                (" shows them", DIM),
            ]));
        } else if inbox.messages.is_empty() {
            rows.push(empty(&[
                ("no messages - ", DIM),
                ("m", KEY),
                (" sends one", DIM),
            ]));
        }
        for message in inbox.messages.iter().rev() {
            let from = match &message.channel {
                Some(channel) => format!("#{channel}{sep}{}", message.from),
                None if message.via == "wire" => format!("wire from {}", message.from),
                None if message.via == "report" => format!("report from {}", message.from),
                None if message.via == "briefing" => format!("briefing from {}", message.from),
                None => message.from.clone(),
            };
            rows.push(vec![
                (format!("{:>3} ", age(now, Some(message.at_ms))), DIM),
                (format!("{} ", escape_for_terminal(&from)), PLAIN),
                (
                    format!("({}) ", message.status),
                    status_style(&message.status),
                ),
                (escape_for_terminal(&message.text), PLAIN),
            ]);
        }
    } else if let Some(ws) = ws {
        // A workspace: every agent's mail at a glance.
        for agent in &ws.agents {
            if agent.inbox.undelivered + agent.inbox.unconfirmed == 0 {
                continue;
            }
            let mut row = vec![
                (format!("{} ", agent.name), PLAIN),
                (
                    format!("{}{} ", g.g("✉", "@"), agent.inbox.undelivered),
                    WARN,
                ),
            ];
            if let Some(why) = &agent.delivery {
                row.push((format!("waits: {}", escape_for_terminal(why)), DIM));
            }
            rows.push(row);
        }
        if rows.is_empty() && ws.agents.is_empty() {
            rows.push(vec![("no agents in this team".to_owned(), DIM)]);
        } else if rows.is_empty() {
            rows.push(vec![(
                "no mail waiting in this team - select an agent to read its inbox".to_owned(),
                DIM,
            )]);
        }
    }
    let visible = usize::from(at.rect.h.saturating_sub(2));
    let (skip, above, below) = scroll_top(ui, "inbox", rows.len(), visible);
    let page = visible.max(1) as isize;
    let mut top_right = Vec::new();
    let mut bottom_right = Vec::new();
    if above > 0 {
        top_right.push(more(&g, true, above, "more", Act::Scroll(at.pane, -page)));
    }
    if below > 0 {
        bottom_right.push(more(&g, false, below, "more", Act::Scroll(at.pane, page)));
    }
    let mut bottom_left = Vec::new();
    if let Some(ws) = ws {
        top_right.push(button(
            "v",
            if reports_view { "inbox" } else { "reports" },
            Key::Char('v'),
        ));
        // *(step 5)* The built-in top agent takes a message only for its
        // brain, while a run goes.
        if selected.is_some_and(|(_, agent)| {
            !agent.is_conductor() || super::model::conductor_refusal(data, ws, agent).is_none()
        }) {
            bottom_left.push(button("m", "message", Key::Char('m')));
        }
        if data
            .extra
            .get(&ws.id)
            .is_some_and(|extra| !extra.channels.is_empty())
        {
            bottom_right.push(button("c", "#channel", Key::Char('c')));
        }
    }
    let inner = draw_box(
        frame,
        at.rect,
        at.style,
        &titled(tabs, title),
        &top_right,
        &bottom_left,
        &bottom_right,
    );
    if inner.h == 0 || inner.w < 4 {
        return;
    }
    lines(frame, content(inner), &rows[skip..]);
}

// ------------------------------------------------------------------- runs

fn runs(frame: &mut Frame<Act>, data: &Data, ui: &mut Ui, at: &Place, tabs: Vec<Item>) {
    let g = frame.glyphs.clone();
    let up = matches!(data.daemon, Daemon::Up { .. });
    let ws = if up { ui.ws(data) } else { None };
    let extra = ws.and_then(|ws| data.extra.get(&ws.id));
    let run = extra.and_then(|extra| extra.run.as_ref());
    let workflows = extra
        .map(|extra| extra.workflows.clone())
        .unwrap_or_default();
    let sep = dot(&g);
    let title = match run {
        // The run's id says "run" already.
        Some(run) => vec![
            (run.id.clone(), TITLE),
            (format!("{sep}{}", run.workflow), DIM),
        ],
        None => vec![("runs".to_owned(), TITLE)],
    };
    let mut rows: Vec<Vec<(String, Style)>> = Vec::new();
    let mut trail_rows: Vec<Vec<(String, Style)>> = Vec::new();
    match (ws, run) {
        _ if !up => rows.push(no_daemon_row()),
        (None, _) => rows.push(vec![(
            "no team selected - its runs show here".to_owned(),
            DIM,
        )]),
        (Some(ws), None) => {
            if workflows.is_empty() {
                rows.push(vec![(
                    format!(
                        "{} has no [[workflow]] in its team file",
                        escape_for_terminal(&ws.name)
                    ),
                    DIM,
                )]);
                rows.push(vec![("add one, then r starts a run".to_owned(), DIM)]);
            } else {
                rows.push(empty(&[
                    ("no run yet - ", DIM),
                    ("r", KEY),
                    (" starts one", DIM),
                ]));
                rows.push(vec![(format!("workflows: {}", workflows.join(", ")), DIM)]);
            }
        }
        (Some(_), Some(run)) => {
            let state_style = match run.state.as_str() {
                "running" => Style::fg(Color::Ansi(2)),
                // *(step 5)* Its conductor's brain failed twice: it waits
                // on you.
                "blocked" => WARN,
                "finished" => OK,
                "stopped" => DIM,
                _ => ERR,
            };
            let mut head = vec![(run.state.clone(), state_style)];
            head.push((
                format!(
                    "{sep}round {}{}",
                    run.rounds,
                    run.max_rounds
                        .map(|max| format!(" of {max}"))
                        .unwrap_or_default()
                ),
                DIM,
            ));
            if let Some(left) = run.time_left_ms {
                head.push((format!("{sep}{} left", age(left, Some(0))), DIM));
            }
            if let Some(holder) = &run.holder {
                head.push((format!("{sep}with {holder}"), DIM));
            }
            if run.consulting {
                head.push((format!("{sep}the conductor is thinking"), DIM));
            }
            rows.push(head);
            rows.push(vec![
                ("task ".to_owned(), DIM),
                (escape_for_terminal(&run.task), PLAIN),
            ]);
            rows.push(vec![(
                format!("{} {} {}", run.enter, g.g("→", "->"), run.finish),
                FAINT,
            )]);
            if run.waiting_on_you {
                // *(step 5)* The question itself, then how to answer: the
                // person's next message (to an agent or a channel) resumes
                // the run.
                rows.push(vec![(
                    format!("waiting on you: {}", question_of(run)),
                    WARN,
                )]);
                rows.push(vec![(
                    "your next message (m to an agent, c to a channel) resumes it".to_owned(),
                    DIM,
                )]);
            }
            // *(wp23)* The loop guard held a message; the top agent decides.
            if let Some(top) = &run.waiting_on {
                rows.push(vec![(
                    format!(
                        "waiting on {}: {}",
                        escape_for_terminal(top),
                        question_of(run)
                    ),
                    WARN,
                )]);
            }
            if !run.waiting.is_empty() {
                rows.push(vec![(
                    format!("mail waiting for {}", run.waiting.join(", ")),
                    DIM,
                )]);
            }
            if let Some(reason) = &run.reason {
                rows.push(vec![(
                    format!("ended: {}", escape_for_terminal(reason)),
                    DIM,
                )]);
            }
            for (at_ms, kind, text_line) in extra.map(|extra| extra.trail.as_slice()).unwrap_or(&[])
            {
                trail_rows.push(vec![
                    (
                        format!("{} ", clock(*at_ms, offset_at(data, *at_ms), true)),
                        DIM,
                    ),
                    (format!("{kind:<9}"), Style::fg(Color::Idx(108))),
                    (text_line.clone(), PLAIN),
                ]);
            }
        }
    }
    // The run's log under its head, resting at its newest record.
    let area_h = usize::from(at.rect.h.saturating_sub(2));
    // The log's own line, when there is a row for it, then its records.
    let log_line = run.is_some() && area_h > rows.len();
    let room = area_h.saturating_sub(rows.len() + 1);
    let (begin, end, earlier, later) = scroll_end(ui, "runs", trail_rows.len(), room);
    let page = room.max(1) as isize;
    let mut top_right = Vec::new();
    let mut bottom_right = Vec::new();
    if earlier > 0 && room > 0 {
        top_right.push(more(
            &g,
            true,
            earlier,
            "earlier",
            Act::Scroll(at.pane, -page),
        ));
    }
    if later > 0 && room > 0 {
        bottom_right.push(more(&g, false, later, "later", Act::Scroll(at.pane, page)));
    }
    if ws.is_some() && !workflows.is_empty() {
        top_right.push(button("r", "run", Key::Char('r')));
    }
    if run.is_some_and(going) {
        top_right.push(button("R", "stop run", Key::Char('R')));
    }
    if log_line {
        rows.push(vec![(
            format!("log{sep}{}", plural(trail_rows.len(), "record", "records")),
            HEAD,
        )]);
        rows.extend(trail_rows[begin..end].iter().cloned());
    }
    let inner = draw_box(
        frame,
        at.rect,
        at.style,
        &titled(tabs, title),
        &top_right,
        &[],
        &bottom_right,
    );
    if inner.h == 0 || inner.w < 4 {
        return;
    }
    lines(frame, content(inner), &rows);
}

// ------------------------------------------------------------------ board

fn board(frame: &mut Frame<Act>, data: &Data, ui: &mut Ui, at: &Place, tabs: Vec<Item>) {
    let g = frame.glyphs.clone();
    let up = matches!(data.daemon, Daemon::Up { .. });
    let ws = if up { ui.ws(data) } else { None };
    let mut title = vec![("board".to_owned(), TITLE)];
    if let Some(ws) = ws {
        title.push((format!("{}{}", dot(&g), escape_for_terminal(&ws.name)), DIM));
    }
    let rows: Vec<Vec<(String, Style)>> = match ws {
        _ if !up => vec![no_daemon_row()],
        None => vec![vec![(
            "no team selected - its board shows here".to_owned(),
            DIM,
        )]],
        Some(ws) => {
            let markdown = data
                .extra
                .get(&ws.id)
                .and_then(|extra| extra.board.as_ref())
                .map(|board| board.markdown.clone())
                .unwrap_or_default();
            if markdown.trim().is_empty() {
                vec![empty(&[
                    ("the board is empty - ", DIM),
                    ("b", KEY),
                    (" appends a line", DIM),
                ])]
            } else {
                markdown
                    .lines()
                    .map(|line| {
                        let style = if line.starts_with('#') {
                            TITLE
                        } else if line.trim_start().starts_with("- [x]") {
                            OK
                        } else {
                            PLAIN
                        };
                        vec![(escape_for_terminal(line), style)]
                    })
                    .collect()
            }
        }
    };
    let visible = usize::from(at.rect.h.saturating_sub(2));
    let (skip, above, below) = scroll_top(ui, "board", rows.len(), visible);
    let page = visible.max(1) as isize;
    let mut top_right = Vec::new();
    let mut bottom_right = Vec::new();
    if above > 0 {
        top_right.push(more(&g, true, above, "more", Act::Scroll(at.pane, -page)));
    }
    if below > 0 {
        bottom_right.push(more(&g, false, below, "more", Act::Scroll(at.pane, page)));
    }
    if ws.is_some() {
        top_right.push(button("b", "append", Key::Char('b')));
    }
    let inner = draw_box(
        frame,
        at.rect,
        at.style,
        &titled(tabs, title),
        &top_right,
        &[],
        &bottom_right,
    );
    if inner.h == 0 || inner.w < 4 {
        return;
    }
    lines(frame, content(inner), &rows[skip..]);
}

// -------------------------------------------------------------------- log

fn log(frame: &mut Frame<Act>, data: &Data, ui: &mut Ui, at: &Place, tabs: Vec<Item>) {
    let g = frame.glyphs.clone();
    let visible = usize::from(at.rect.h.saturating_sub(2));
    let (begin, end, earlier, later) = scroll_end(ui, "log", data.log.len(), visible);
    let page = visible.max(1) as isize;
    let mut top_right = Vec::new();
    let mut bottom_right = Vec::new();
    if earlier > 0 {
        top_right.push(more(
            &g,
            true,
            earlier,
            "earlier",
            Act::Scroll(at.pane, -page),
        ));
    }
    if later > 0 {
        bottom_right.push(more(&g, false, later, "later", Act::Scroll(at.pane, page)));
    }
    let inner = draw_box(
        frame,
        at.rect,
        at.style,
        &titled(tabs, vec![("daemon log".to_owned(), TITLE)]),
        &top_right,
        &[],
        &bottom_right,
    );
    if inner.h == 0 || inner.w < 4 {
        return;
    }
    let area = content(inner);
    if data.log.is_empty() {
        lines(frame, area, &[vec![("nothing logged yet".to_owned(), DIM)]]);
        return;
    }
    let rows: Vec<Vec<(String, Style)>> = data.log[begin..end]
        .iter()
        .map(|line| {
            // `2026-12-04T10:00:00.123Z text`: the time, then the text.
            let (stamp, rest) = line.split_once(' ').unwrap_or(("", line.as_str()));
            // The daemon's pid in front of every line says nothing here.
            let rest = match rest.split_once("] ") {
                Some((pid, text))
                    if pid.starts_with('[') && pid[1..].bytes().all(|b| b.is_ascii_digit()) =>
                {
                    text
                }
                _ => rest,
            };
            // Each line's own offset: a log can cross a daylight-saving
            // change.
            let time = stamp_ms(stamp)
                .map(|ms| clock(ms, offset_at(data, ms), true))
                .unwrap_or_else(|| stamp.to_owned());
            let style = if rest.contains("refused") {
                WARN
            } else {
                PLAIN
            };
            vec![
                (format!("{time} "), DIM),
                (escape_for_terminal(rest), style),
            ]
        })
        .collect();
    lines(frame, area, &rows);
}

/// A log stamp (`2026-12-04T10:00:00.123Z`) as milliseconds since the
/// epoch.
pub fn stamp_ms(stamp: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| stamp.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hours, minutes, seconds) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if stamp.get(4..5) != Some("-") || stamp.get(10..11) != Some("T") || !(1..=12).contains(&month)
    {
        return None;
    }
    let millis = stamp
        .get(20..23)
        .and_then(|part| part.parse::<i64>().ok())
        .unwrap_or(0);
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms = ((days * 86_400 + hours * 3600 + minutes * 60 + seconds) * 1000) + millis;
    u64::try_from(ms).ok()
}

// -------------------------------------------------------------------- mod

/// *(step 6, mods)* A mod's panel: its title, `r refresh` in the border, a
/// line saying it is refreshing or why it failed, and its output drawn by
/// its render kind (`tui/mods.rs`) - never written raw. It scrolls like a
/// board, resting at its top.
fn mod_panel(
    frame: &mut Frame<Act>,
    data: &Data,
    ui: &mut Ui,
    at: &Place,
    tabs: Vec<Item>,
    panel: &PanelRef,
) {
    let g = frame.glyphs.clone();
    let ws = ui.ws(data).map(|ws| ws.id.clone());
    let key = super::mods::panel_key(ws.as_deref(), &panel.panel);
    let view = data.panels.get(&key);
    let up = matches!(data.daemon, Daemon::Up { .. });
    let title = view
        .map(|view| view.title.clone())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| panel.panel.clone());
    let mut heading = vec![(escape_for_terminal(&title), TITLE)];
    if let Some(at_ms) = view.and_then(|view| view.ran_at_ms) {
        heading.push((
            format!(" {}", clock(at_ms, offset_at(data, at_ms), false)),
            DIM,
        ));
    }
    let refresh = up && view.is_some_and(|view| view.problem.is_none() && !view.running);
    let right = if refresh {
        vec![Item::Button {
            key: "r".to_owned(),
            label: "refresh".to_owned(),
            act: Act::Refresh(at.pane),
        }]
    } else {
        Vec::new()
    };
    let output = view
        .filter(|_| up)
        .map(|view| super::mods::lines(view, at.rect.w.saturating_sub(4)))
        .unwrap_or_default();
    let status = super::mods::status(view, up, &g);
    let mut rows: Vec<Vec<(String, Style)>> = Vec::new();
    match status {
        // A failure keeps its cause: wrapped, at most three lines.
        Some(status) if status.len() == 1 => {
            let (text, style) = status[0].clone();
            let room = usize::from(at.rect.w.saturating_sub(4)).max(10);
            for line in wrap(&g, &text, room).into_iter().take(3) {
                rows.push(vec![(line, style)]);
            }
        }
        Some(status) => rows.push(status),
        None => {}
    }
    // *(step 10)* A layout (a template, say) naming a mod that is not
    // installed says how to get it, as the page does.
    if up
        && view
            .and_then(|view| view.problem.as_deref())
            .is_some_and(|problem| problem.starts_with("no mod '"))
    {
        let room = usize::from(at.rect.w.saturating_sub(4)).max(10);
        rows.push(Vec::new());
        for line in wrap(
            &g,
            &format!(
                "a layout names this panel ({}); `{} mod install <folder | owner/repo>` installs its mod and it shows here",
                panel.panel,
                pondlet_core::APP
            ),
            room,
        ) {
            rows.push(vec![(line, DIM)]);
        }
    }
    let top = rows.len();
    rows.extend(output);
    let visible = usize::from(at.rect.h.saturating_sub(2)).max(1);
    let scrollable = rows.len().saturating_sub(top);
    // The key `scroll_pane` uses: the panel's own name.
    let (skip, above, below) =
        scroll_top(ui, &panel.panel, scrollable, visible.saturating_sub(top));
    let mut bottom_right = Vec::new();
    if above > 0 {
        bottom_right.push(more(
            &g,
            true,
            above,
            "more",
            Act::Scroll(at.pane, -(visible as isize)),
        ));
    }
    if below > 0 {
        bottom_right.push(more(
            &g,
            false,
            below,
            "more",
            Act::Scroll(at.pane, visible as isize),
        ));
    }
    let inner = draw_box(
        frame,
        at.rect,
        at.style,
        &titled(tabs, heading),
        &right,
        &[],
        &bottom_right,
    );
    if inner.h == 0 || inner.w < 4 {
        return;
    }
    let mut shown: Vec<Vec<(String, Style)>> = rows[..top].to_vec();
    shown.extend(rows.into_iter().skip(top + skip));
    lines(frame, content(inner), &shown);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_at_a_clause_or_a_word_never_inside_one() {
        let g = Glyphs::unicode();
        let why = "it is working; mail waits until it says idle";
        assert_eq!(fit_words(&g, why, 60).unwrap(), why);
        assert_eq!(fit_words(&g, why, 20).unwrap(), "it is working…");
        assert_eq!(
            fit_words(&g, why, 30).unwrap(),
            "it is working; mail waits…"
        );
        assert_eq!(fit_words(&g, "supercalifragilistic and", 8), None);
        assert_eq!(
            short_path(&g, r"C:\work\review-team", 16).unwrap(),
            r"…\review-team"
        );
        assert_eq!(short_path(&g, r"C:\work\review-team", 8), None);
        assert_eq!(short_path(&g, "/a/b", 10).unwrap(), "/a/b");
    }

    #[test]
    fn a_log_stamp_is_read_whole() {
        assert_eq!(
            stamp_ms("1970-01-02T00:00:01.500Z"),
            Some(86_400_000 + 1_500)
        );
        assert_eq!(stamp_ms("2026-12-04T12:00:00Z"), Some(1_796_385_600_000));
        assert_eq!(stamp_ms("not a stamp"), None);
    }

    #[test]
    fn the_minimums_are_kept_when_they_fit() {
        assert_eq!(split_min(22, &[38, 62], &[10, 6]), vec![10, 12]);
        assert_eq!(split_min(10, &[50, 50], &[8, 8]), vec![5, 5]);
    }
}
