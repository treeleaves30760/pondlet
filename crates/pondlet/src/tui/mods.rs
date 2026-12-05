//! *(step 6, mods)* A mod in the TUI: its panel drawn by its `render` kind,
//! its actions offered where their context applies, and the streams that
//! keep a panel on screen fresh.
//!
//! - **Drawing** never sends a mod's bytes to the terminal: `text` and
//!   `markdown` go through the frame's escaping like any agent text; `ansi`
//!   is interpreted by [`pondlet_term::screen::Screen`] first, as a preview
//!   is; `markdown` gets a modest terminal rendering (headings, lists,
//!   code, emphasis, quotes, links as their text and address); `json` is
//!   pretty-printed.
//! - **Looking** is a `mod-panel` stream per panel on screen, opened and
//!   closed with the screen ([`ModPanels::want`]); a panel nobody shows is
//!   not looked at, so its `interval:N` does not run.
//! - **Actions**: `M` lists those whose context fits the selection (an agent,
//!   a workspace, a run of it); keys bound in `<config>/mods/keys.toml` run
//!   one directly.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use pondlet_core::mods::{Context, Render};

use crate::client::Client;
use crate::endpoint::{Conn, Endpoint};
use crate::mods::wire::{ModView, PanelView};
use crate::protocol::ServerFrame;

use super::frame::{Color, Style};
use super::glyphs::Glyphs;
use super::input::Key;
use super::live::Msg;
use super::model::{Data, Effect, FlashKind, Job, Mode, Ui};

const TITLE: Style = Style::fg(Color::Idx(255)).bold();
const DIM: Style = Style::fg(Color::Idx(245));
const CODE: Style = Style::fg(Color::Idx(151));
const QUOTE: Style = Style::fg(Color::Idx(248));
const KEY: Style = Style::fg(Color::Idx(79)).bold();
const ERR: Style = Style::fg(Color::Idx(203)).bold();
const WARN: Style = Style::fg(Color::Idx(220)).bold();
const PLAIN: Style = Style::PLAIN;

/// One line of a panel: styled parts.
pub type Line = Vec<(String, Style)>;

/// *(step 12)* The columns and rows a box of `w` x `h` cells shows a
/// panel's output at: inside its border and its one cell of padding, as
/// `view.rs` draws it.
pub fn panel_cells(w: u16, h: u16) -> (u16, u16) {
    (w.saturating_sub(4).max(10), h.saturating_sub(2).max(2))
}

/// The key a panel's output is kept under: (workspace id or "", panel ref).
pub fn panel_key(ws: Option<&str>, panel: &str) -> (String, String) {
    (ws.unwrap_or_default().to_owned(), panel.to_owned())
}

/// The status line over a panel's output: refreshing, failed, timed out,
/// not run; `None` when the last run went well and none is going.
pub fn status(view: Option<&PanelView>, daemon_up: bool, g: &Glyphs) -> Option<Line> {
    if !daemon_up {
        return Some(vec![(
            "nothing to show while the daemon is down".to_owned(),
            Style::fg(Color::Idx(240)),
        )]);
    }
    let Some(view) = view else {
        return Some(vec![("asking the daemon…".to_owned(), DIM)]);
    };
    if let Some(problem) = &view.problem {
        return Some(vec![(format!("{} not run: {problem}", g.g("✕", "x")), ERR)]);
    }
    if view.running {
        return Some(vec![(format!("{} refreshing…", g.g("●", "*")), DIM)]);
    }
    match &view.last {
        None => Some(vec![
            ("not run yet - ".to_owned(), DIM),
            ("r".to_owned(), KEY),
            (" runs it".to_owned(), DIM),
        ]),
        Some(last) if last.result == "ok" => None,
        Some(last) if last.result == "timed-out" => Some(vec![(
            format!(
                "{} timed out: {}",
                g.g("◆", "!"),
                last.error.clone().unwrap_or_default()
            ),
            WARN,
        )]),
        Some(last) => Some(vec![(
            format!(
                "{} {}: {}",
                g.g("✕", "x"),
                last.result,
                last.error.clone().unwrap_or_default()
            ),
            ERR,
        )]),
    }
}

/// A panel's output as lines `width` cells wide, by its render kind.
pub fn lines(view: &PanelView, width: u16) -> Vec<Line> {
    let Some(last) = &view.last else {
        return Vec::new();
    };
    let output = &last.output;
    match view.render {
        Render::Text => plain(output),
        Render::Ansi => ansi(output, width),
        Render::Markdown => markdown(output),
        Render::Json => json(output),
    }
}

fn plain(text: &str) -> Vec<Line> {
    text.trim_end_matches('\n')
        .split('\n')
        .map(|line| vec![(line.trim_end_matches('\r').replace('\t', "    "), PLAIN)])
        .collect()
}

/// Interpreted by the screen model, as a terminal would show it; never
/// written raw. A lone `\n` is a new line (a program's output, not a
/// terminal's). *(step 12)* With its colours and attributes, read as the
/// page reads them (`page::screen::output_rows`); a true colour is drawn
/// as the nearest of the 256.
fn ansi(text: &str, width: u16) -> Vec<Line> {
    crate::page::screen::output_rows(text, width.max(10))
        .into_iter()
        .map(|runs| {
            let line: Line = runs
                .into_iter()
                .map(|run| {
                    let style = run_style(&run);
                    (run.text, style)
                })
                .collect();
            if line.is_empty() {
                vec![(String::new(), PLAIN)]
            } else {
                line
            }
        })
        .collect()
}

/// A wire run's look as the frame can draw it.
fn run_style(run: &crate::protocol::Run) -> Style {
    use crate::protocol::{RunColor, run_flags};
    let colour = |colour: Option<RunColor>| match colour {
        None => Color::Default,
        Some(RunColor::Index(index)) if index < 16 => Color::Ansi(index),
        Some(RunColor::Index(index)) => Color::Idx(index),
        Some(RunColor::Rgb(r, g, b)) => Color::Idx(nearest_256(r, g, b)),
    };
    Style {
        fg: colour(run.fg),
        bg: colour(run.bg),
        bold: run.flags & run_flags::BOLD != 0,
        dim: run.flags & run_flags::DIM != 0,
        reverse: run.flags & run_flags::INVERSE != 0,
        underline: run.flags & run_flags::UNDERLINE != 0,
    }
}

/// The xterm 256-colour index nearest a true colour: the 6x6x6 cube or the
/// grey ramp, whichever is closer.
fn nearest_256(r: u8, g: u8, b: u8) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let step = |value: u8| {
        (0..6)
            .min_by_key(|&at| (i32::from(STEPS[at]) - i32::from(value)).abs())
            .unwrap_or(0)
    };
    let (ri, gi, bi) = (step(r), step(g), step(b));
    let cube = (STEPS[ri], STEPS[gi], STEPS[bi]);
    let average = (u32::from(r) + u32::from(g) + u32::from(b)) / 3;
    let grey_at = (average.saturating_sub(3) / 10).min(23) as u8;
    let grey = 8 + grey_at * 10;
    let distance = |(x, y, z): (u8, u8, u8)| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(x, r) + d(y, g) + d(z, b)
    };
    if distance((grey, grey, grey)) < distance(cube) {
        232 + grey_at
    } else {
        16 + 36 * ri as u8 + 6 * gi as u8 + bi as u8
    }
}

fn json(text: &str) -> Vec<Line> {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(value) => serde_json::to_string_pretty(&value)
            .unwrap_or_default()
            .lines()
            .map(|line| vec![(line.to_owned(), PLAIN)])
            .collect(),
        Err(error) => {
            let mut out = vec![vec![(format!("not JSON: {error}"), ERR)]];
            out.extend(plain(text));
            out
        }
    }
}

/// A modest Markdown: `#` headings bold, `-`/`*`/`1.` lists with a bullet,
/// fenced and indented code in its own colour, `>` quotes with a bar,
/// `**bold**`, `*em*`/`_em_` (underlined: the frame has no italic) and `` `code` `` inline, `[text](url)` as
/// `text (url)`. No escape sequence of the mod's reaches the terminal.
fn markdown(text: &str) -> Vec<Line> {
    let mut out = Vec::new();
    let mut fenced = false;
    for raw in text.trim_end_matches('\n').split('\n') {
        let line = raw.trim_end_matches('\r').replace('\t', "    ");
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.starts_with("    ") {
            out.push(vec![(
                format!("  {}", line.trim_start_matches("    ")),
                CODE,
            )]);
            continue;
        }
        if let Some(level) = heading(trimmed) {
            let words = trimmed[level..].trim();
            out.push(inline(words, TITLE));
            continue;
        }
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            out.push(vec![("─".repeat(20), DIM)]);
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("> ")
            .or_else(|| trimmed.strip_prefix('>'))
        {
            let mut parts = vec![("│ ".to_owned(), DIM)];
            parts.extend(inline(rest, QUOTE));
            out.push(parts);
            continue;
        }
        let indent = (line.len() - trimmed.len()) / 2;
        let pad = "  ".repeat(indent);
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            let (mark, rest) = match rest
                .strip_prefix("[ ] ")
                .or_else(|| rest.strip_prefix("[x] "))
            {
                Some(after) if rest.starts_with("[x]") => ("☑ ", after),
                Some(after) => ("☐ ", after),
                None => ("• ", rest),
            };
            let mut parts = vec![(format!("{pad}{mark}"), DIM)];
            parts.extend(inline(rest, PLAIN));
            out.push(parts);
            continue;
        }
        if let Some((number, rest)) = trimmed.split_once(". ")
            && !number.is_empty()
            && number.len() <= 3
            && number.bytes().all(|byte| byte.is_ascii_digit())
        {
            let mut parts = vec![(format!("{pad}{number}. "), DIM)];
            parts.extend(inline(rest, PLAIN));
            out.push(parts);
            continue;
        }
        out.push(inline(trimmed, PLAIN));
    }
    out
}

fn heading(line: &str) -> Option<usize> {
    let level = line.bytes().take_while(|byte| *byte == b'#').count();
    ((1..=6).contains(&level) && line[level..].starts_with(' ')).then_some(level)
}

/// Inline emphasis, code and links, in `base`'s style.
fn inline(text: &str, base: Style) -> Line {
    let mut out: Line = Vec::new();
    let mut plain = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    let flush = |plain: &mut String, out: &mut Line| {
        if !plain.is_empty() {
            out.push((std::mem::take(plain), base));
        }
    };
    let find = |from: usize, needle: &[char]| -> Option<usize> {
        (from..chars.len().saturating_sub(needle.len() - 1))
            .find(|at| chars[*at..].starts_with(needle))
    };
    while index < chars.len() {
        let c = chars[index];
        if c == '`'
            && let Some(end) = find(index + 1, &['`'])
        {
            flush(&mut plain, &mut out);
            out.push((chars[index + 1..end].iter().collect(), CODE));
            index = end + 1;
            continue;
        }
        if (c == '*' || c == '_')
            && chars.get(index + 1) == Some(&c)
            && let Some(end) = find(index + 2, &[c, c])
            && end > index + 2
        {
            flush(&mut plain, &mut out);
            out.push((chars[index + 2..end].iter().collect(), base.bold()));
            index = end + 2;
            continue;
        }
        if (c == '*' || c == '_')
            && chars
                .get(index + 1)
                .is_some_and(|next| !next.is_whitespace())
            && let Some(end) = find(index + 1, &[c])
            && end > index + 1
        {
            flush(&mut plain, &mut out);
            out.push((
                chars[index + 1..end].iter().collect(),
                Style {
                    underline: true,
                    ..base
                },
            ));
            index = end + 1;
            continue;
        }
        if c == '['
            && let Some(close) = find(index + 1, &[']'])
            && chars.get(close + 1) == Some(&'(')
            && let Some(end) = find(close + 2, &[')'])
        {
            flush(&mut plain, &mut out);
            let words: String = chars[index + 1..close].iter().collect();
            let url: String = chars[close + 2..end].iter().collect();
            out.push((
                words,
                Style {
                    underline: true,
                    ..base
                },
            ));
            out.push((format!(" ({url})"), DIM));
            index = end + 1;
            continue;
        }
        plain.push(c);
        index += 1;
    }
    flush(&mut plain, &mut out);
    if out.is_empty() {
        out.push((String::new(), base));
    }
    out
}

// --------------------------------------------------------------- actions

/// An action that applies to what is selected, and how it would run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applicable {
    pub mod_id: String,
    pub action: String,
    pub title: String,
    pub context: Context,
    pub dir: String,
    pub agent: Option<String>,
}

/// The actions whose context fits the selection: an agent of a team that
/// is up (`agent`), the team (`workspace`), its run (`run`), anywhere
/// (`global`); each runs in the most specific context it declares.
pub fn applicable(data: &Data, ui: &Ui) -> Vec<Applicable> {
    let Some(ws) = ui.ws(data) else {
        return Vec::new();
    };
    let agent = ui.agent(data).map(|(_, agent)| agent.name.clone());
    let extra = data.extra.get(&ws.id);
    let has_run = extra.is_some_and(|extra| extra.run.is_some());
    let mut out = Vec::new();
    for view in extra.map(|extra| extra.mods.as_slice()).unwrap_or_default() {
        if view.problem.is_some() {
            continue;
        }
        for action in &view.actions {
            let Some(context) =
                crate::mods::cli::pick_context(&action.contexts, true, agent.is_some(), has_run)
            else {
                continue;
            };
            out.push(Applicable {
                mod_id: view.id.clone(),
                action: action.id.clone(),
                title: action.title.clone(),
                context,
                dir: ws.dir.clone(),
                agent: (context == Context::Agent).then(|| agent.clone()).flatten(),
            });
        }
    }
    out
}

fn job(item: &Applicable) -> Effect {
    Effect::Job(Job::ModRun {
        dir: (item.context != Context::Global).then(|| item.dir.clone()),
        mod_id: item.mod_id.clone(),
        action: item.action.clone(),
        agent: item.agent.clone(),
    })
}

/// The list `M` opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub title: String,
    pub items: Vec<Applicable>,
    pub cursor: usize,
}

/// `M`: the actions for the selection, or why there are none.
pub fn open(ui: &mut Ui, data: &Data) -> Vec<Effect> {
    let items = applicable(data, ui);
    let now = data.now_ms;
    if items.is_empty() {
        let installed = ui
            .ws(data)
            .and_then(|ws| data.extra.get(&ws.id))
            .is_some_and(|extra| !extra.mods.is_empty());
        ui.flash(
            FlashKind::Info,
            if ui.ws(data).is_none() {
                "select a team that is up: a mod's actions run for it"
            } else if installed {
                "no mod action applies here"
            } else {
                "no mods installed - pondlet mod install <folder | owner/repo>"
            },
            now,
        );
        return Vec::new();
    }
    let what = match ui.agent(data) {
        Some((_, agent)) => format!("for {}", agent.name),
        None => format!(
            "for {}",
            ui.ws(data).map(|ws| ws.name.clone()).unwrap_or_default()
        ),
    };
    ui.mode = Mode::Pick(Pick {
        title: format!("mod actions {what}"),
        items,
        cursor: 0,
    });
    Vec::new()
}

/// A key while the list is open.
pub fn pick_key(ui: &mut Ui, data: &Data, mut pick: Pick, key: Key) -> Vec<Effect> {
    match key {
        Key::Esc | Key::Char('q') | Key::Ctrl('c') => {
            ui.flash(FlashKind::Info, "cancelled", data.now_ms);
            Vec::new()
        }
        Key::Up | Key::Char('k') => {
            pick.cursor = pick.cursor.saturating_sub(1);
            ui.mode = Mode::Pick(pick);
            Vec::new()
        }
        Key::Down | Key::Char('j') => {
            pick.cursor = (pick.cursor + 1).min(pick.items.len().saturating_sub(1));
            ui.mode = Mode::Pick(pick);
            Vec::new()
        }
        Key::Enter => pick.items.get(pick.cursor).map(job).into_iter().collect(),
        Key::Char(digit @ '1'..='9') => {
            let index = usize::from(digit as u8 - b'1');
            match pick.items.get(index) {
                Some(item) => vec![job(item)],
                None => {
                    ui.mode = Mode::Pick(pick);
                    Vec::new()
                }
            }
        }
        _ => {
            ui.mode = Mode::Pick(pick);
            Vec::new()
        }
    }
}

/// A key bound in `<config>/mods/keys.toml`: its action, if it applies here.
pub fn bound(ui: &mut Ui, data: &Data, target: &str) -> Vec<Effect> {
    match applicable(data, ui)
        .into_iter()
        .find(|item| format!("{}/{}", item.mod_id, item.action) == target)
    {
        Some(item) => vec![job(&item)],
        None => {
            ui.flash(
                FlashKind::Info,
                format!("{target} does not apply here"),
                data.now_ms,
            );
            Vec::new()
        }
    }
}

/// The list's lines: a number, the title, the mod and the context.
pub fn pick_lines(pick: &Pick, g: &Glyphs) -> Vec<Line> {
    let title_w = pick
        .items
        .iter()
        .map(|item| g.width(&item.title))
        .max()
        .unwrap_or(0);
    let mut lines = Vec::new();
    for (index, item) in pick.items.iter().enumerate() {
        let on = index == pick.cursor;
        let number = if index < 9 {
            format!("{}", index + 1)
        } else {
            " ".to_owned()
        };
        lines.push(vec![
            (if on { "› " } else { "  " }.to_owned(), KEY),
            (number, KEY),
            (" ".to_owned(), PLAIN),
            (item.title.clone(), if on { TITLE } else { PLAIN }),
            (
                format!(
                    "{}  {} · {}",
                    " ".repeat(title_w.saturating_sub(g.width(&item.title))),
                    item.mod_id,
                    item.context.as_str()
                ),
                DIM,
            ),
        ]);
    }
    lines
}

/// What the list's flash says when an action ends.
pub fn ran_text(data: &crate::mods::wire::ModRunData) -> (bool, String) {
    let outcome = &data.outcome;
    let first = outcome
        .output
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| format!(": {}", line.trim()))
        .unwrap_or_default();
    if outcome.result == "ok" {
        (true, format!("ran {}/{}{first}", data.mod_id, data.action))
    } else {
        (
            false,
            format!(
                "{}/{} {}: {}",
                data.mod_id,
                data.action,
                outcome.result,
                outcome.error.clone().unwrap_or_default()
            ),
        )
    }
}

// --------------------------------------------------------------- streams

/// The panels on screen: one `mod-panel` stream each, keyed by
/// (workspace id or "", `<mod>/<panel>`).
pub struct ModPanels {
    endpoint: Endpoint,
    tx: Sender<Msg>,
    pub views: Arc<Mutex<BTreeMap<(String, String), PanelView>>>,
    pending: Arc<AtomicBool>,
    /// Each stream, and the size it last told the daemon.
    streams: BTreeMap<(String, String), (Conn, (u16, u16))>,
}

/// *(step 12)* A panel on screen: (workspace id, its dir, the panel ref,
/// the columns and rows its box shows).
pub type Wanted = (String, String, String, (u16, u16));

impl ModPanels {
    pub fn new(endpoint: Endpoint, tx: Sender<Msg>) -> Self {
        Self {
            endpoint,
            tx,
            views: Arc::new(Mutex::new(BTreeMap::new())),
            pending: Arc::new(AtomicBool::new(false)),
            streams: BTreeMap::new(),
        }
    }

    /// Keeps exactly the streams for `wanted`. Closing a stream is what
    /// stops a panel being looked at. *(step 12)* A box drawn at another
    /// size says so on its stream (`resize`); the daemon runs the panel
    /// again for a new widest width once it holds.
    pub fn want(&mut self, wanted: &[Wanted]) {
        let keys: BTreeSet<(String, String)> = wanted
            .iter()
            .map(|(ws, _, panel, _)| (ws.clone(), panel.clone()))
            .collect();
        let gone: Vec<(String, String)> = self
            .streams
            .keys()
            .filter(|key| !keys.contains(*key))
            .cloned()
            .collect();
        for key in gone {
            if let Some((conn, _)) = self.streams.remove(&key) {
                conn.shutdown();
            }
        }
        for (ws, dir, panel, size) in wanted {
            let key = (ws.clone(), panel.clone());
            if let Some((conn, told)) = self.streams.get_mut(&key) {
                if told != size {
                    *told = *size;
                    let _ = crate::client::write_frame(
                        &*conn,
                        &crate::protocol::ClientFrame::Resize {
                            cols: size.0,
                            rows: size.1,
                        },
                    );
                }
                continue;
            }
            if let Some(conn) = self.start(key.clone(), dir, *size) {
                self.streams.insert(key, (conn, *size));
            }
        }
    }

    pub fn clear(&mut self) {
        self.want(&[]);
        self.views
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// The views if one changed since the last take.
    pub fn take(&self) -> Option<BTreeMap<(String, String), PanelView>> {
        if !self.pending.swap(false, Ordering::SeqCst) {
            return None;
        }
        Some(
            self.views
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
    }

    fn start(&self, key: (String, String), dir: &str, size: (u16, u16)) -> Option<Conn> {
        let (mod_id, panel) = key.1.split_once('/')?;
        let client = Client::connect(&self.endpoint, None).ok()?;
        let dir = (!dir.is_empty()).then(|| dir.to_owned());
        let (mut stream, reply) = client
            .mod_panel_at(dir, mod_id, panel, true, Some(size))
            .ok()?;
        let conn = stream.writer();
        let views = Arc::clone(&self.views);
        let pending = Arc::clone(&self.pending);
        let tx = self.tx.clone();
        let publish = move |view: PanelView| {
            views
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(key.clone(), view);
            if !pending.swap(true, Ordering::SeqCst) {
                let _ = tx.send(Msg::Panel);
            }
        };
        if let Ok(first) = serde_json::from_value::<PanelView>(reply.data) {
            publish(first);
        }
        std::thread::Builder::new()
            .name("tui-mod-panel".to_owned())
            .spawn(move || {
                while let Ok(Some(frame)) = stream.next_frame() {
                    if let ServerFrame::Panel { panel } = frame {
                        publish(panel);
                    }
                }
            })
            .ok()?;
        Some(conn)
    }
}

/// The snapshot's panels: what the daemon has, without running anything or
/// counting as looked at.
pub fn snapshot_view(client: &mut Client, dir: &str, panel: &str) -> Option<PanelView> {
    let (mod_id, name) = panel.split_once('/')?;
    let reply = client
        .request(&crate::protocol::Request::ModPanel {
            dir: Some(dir.to_owned()),
            mod_id: mod_id.to_owned(),
            panel: name.to_owned(),
            watch: false,
            cols: None,
            rows: None,
        })
        .ok()?;
    serde_json::from_value(reply.data).ok()
}

/// The mods of each workspace, for the action list.
pub fn fetch_mods(client: &mut Client, dir: &str) -> Vec<ModView> {
    client
        .call::<crate::mods::wire::ModListData>(&crate::protocol::Request::ModList {
            dir: Some(dir.to_owned()),
        })
        .map(|data| data.mods)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| line.iter().map(|(t, _)| t.as_str()).collect())
            .collect()
    }

    #[test]
    fn markdown_is_drawn_modestly_with_no_escape_left() {
        let out = markdown(
            "# Status\n\n- **bold** and *em* and `code`\n  - nested [site](https://x.example)\n1. one\n> quoted\n```\nlet x = 1;\n```\n\x1b[31mred\x1b[0m",
        );
        let shown = text(&out);
        assert_eq!(shown[0], "Status");
        assert_eq!(shown[2], "• bold and em and code");
        assert_eq!(shown[3], "  • nested site (https://x.example)");
        assert_eq!(shown[4], "1. one");
        assert_eq!(shown[5], "│ quoted");
        assert_eq!(shown[6], "  let x = 1;");
        // The escape is still a character in the text: the frame escapes
        // it when it is drawn, never the terminal.
        assert!(shown[7].contains('\x1b'));
        assert_eq!(out[0][0].1, TITLE);
    }

    #[test]
    fn ansi_is_interpreted_not_passed_through() {
        let out = ansi("\x1b[1;31mred\x1b[0m plain\nnext\x1b[2K\rover", 40);
        let shown = text(&out);
        assert_eq!(shown, ["red plain", "over"]);
        // *(step 12)* With its colours, as the page draws them.
        assert_eq!(out[0][0].1.fg, Color::Ansi(1));
        assert!(out[0][0].1.bold);
        assert_eq!(out[0][1].1, PLAIN);
        let out = ansi("\x1b[38;5;208mo\x1b[48;2;255;0;0mr\x1b[0m", 40);
        assert_eq!(out[0][0].1.fg, Color::Idx(208));
        assert_eq!(out[0][1].1.bg, Color::Idx(196));
        assert_eq!(nearest_256(128, 128, 128), 244);
        assert_eq!(nearest_256(0, 0, 0), 16);
    }

    #[test]
    fn json_is_pretty_or_said_not_to_be() {
        assert_eq!(
            text(&json("{\"a\":[1]}")),
            ["{", "  \"a\": [", "    1", "  ]", "}"]
        );
        assert!(text(&json("{oops"))[0].starts_with("not JSON"));
    }

    /// `mod-reload` publishes `workspaces`; on it the TUI reads the mod
    /// lists again (no timer).
    #[test]
    fn a_workspaces_event_refetches_the_mods() {
        use super::super::live::{Fetch, fetches_for};
        assert_eq!(
            fetches_for("workspaces", None),
            [Fetch::Agents, Fetch::Mods]
        );
        assert_eq!(fetches_for("agents", None), [Fetch::Agents]);
    }
}
