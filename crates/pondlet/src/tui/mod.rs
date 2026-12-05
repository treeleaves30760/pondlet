//! `pondlet tui` - and bare `pondlet` in a terminal: the team on one
//! screen, drawn from the active layout, kept current by push.
//!
//! # How it is built, and why
//!
//! A small renderer of its own on the existing terminal code, not
//! `ratatui` + `crossterm`: the screen is a few boxes of text, and the
//! parts that are hard - reading the Windows console as records without
//! polling (so an idle TUI does not wake), mouse records from conhost,
//! win32-input-mode sequences from a pseudo console, restoring the console
//! on a close event - are the ones a library would still leave to us or do
//! differently (crossterm polls its event source with a timeout). Its
//! pieces: [`frame`] (a grid of cells that cannot hold a control
//! character), [`diff`] (only the changed cells, inside synchronized
//! output), [`view`] (data to frame, pure), [`model`] (keys to actions,
//! pure), [`input`] (bytes to keys, clicks, the wheel, pastes), [`sys`]
//! (the terminal's modes and their restoring), [`glyphs`] (the width
//! probe), [`live`] (the daemon, pushed) and [`run`] (the loop). No new
//! dependency.
//!
//! `--snapshot` draws one frame from live data and prints it as text (or,
//! with `--ansi`, with colour), so a frame can be looked at without a
//! terminal; it never starts the daemon and is not "seen" by anyone.

pub mod diff;
pub mod frame;
pub mod glyphs;
pub mod input;
pub mod live;
pub mod model;
/// *(step 6, mods)* Mod panels and actions.
pub mod mods;
pub mod run;
pub mod sys;
pub mod view;

use std::path::Path;

use pondlet_core::APP;
use serde_json::json;

use crate::app::{CliError, Ctx, Done};
use crate::client::{Client, ClientError};
use crate::layout::{self, Layout};
use crate::protocol::code;

use self::frame::{Frame, Style};
use self::glyphs::Glyphs;
use self::model::{Act, Daemon, Data, Here, Ui};

/// What `pondlet tui` was asked.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub snapshot: bool,
    pub size: Option<String>,
    pub layout: Option<String>,
    pub ansi: bool,
    pub tab: Option<usize>,
    pub select: Option<String>,
    pub press: Option<String>,
}

pub fn tui(ctx: &Ctx, options: &Options) -> Result<Done, CliError> {
    if options.snapshot {
        return snapshot(ctx, options);
    }
    if ctx.json {
        return Err(CliError::new(
            code::INVALID,
            "the TUI is for a person; --json goes with --snapshot or the listing commands",
        )
        .next(format!("{APP} tui --snapshot --json"))
        .next(format!("{APP} ls --json")));
    }
    if options.size.is_some() || options.ansi || options.press.is_some() || options.tab.is_some() {
        return Err(CliError::new(
            code::INVALID,
            "--size, --ansi, --tab and --press go with --snapshot",
        )
        .next(format!("{APP} tui --snapshot --size 110x30")));
    }
    run::run(ctx, options.layout.as_deref(), options.select.clone())
}

/// Whether bare `pondlet` should open the TUI: no arguments, a terminal
/// on stdin and stdout, and not inside an agent's terminal (an agent that
/// got a screen it cannot drive would hang; a person who gets the help
/// loses nothing).
pub fn bare_opens_tui() -> bool {
    use std::io::IsTerminal;
    std::env::args_os().len() == 1
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::env::var_os(pondlet_core::env_var("TOKEN")).is_none_or(|token| token.is_empty())
        && std::env::var("TERM").map_or(true, |term| term != "dumb")
}

/// The starting folder, as a workspace might be.
pub fn here_of(ctx: &Ctx) -> Here {
    let dir = ctx
        .workspace_dir()
        .ok()
        .and_then(|dir| pondlet_core::paths::canonical_dir(&dir).ok())
        .unwrap_or_default();
    let team = !dir.is_empty()
        && Path::new(&dir)
            .join(pondlet_core::team_file_name())
            .is_file();
    Here {
        name: pondlet_core::store::default_name(&dir),
        dir,
        team,
    }
}

/// The layout to draw: the one asked for (a template too, to try it
/// without copying it), else the active one.
pub fn pick_layout(
    ctx: &Ctx,
    workspace: Option<&Path>,
    id: Option<&str>,
) -> Result<Layout, CliError> {
    match id {
        Some(id) => layout::find_or_template(&ctx.config_dir, workspace, id)
            .map(|found| found.layout)
            .ok_or_else(|| {
                CliError::new(code::NOT_FOUND, format!("there is no layout '{id}'"))
                    .next(format!("{APP} layout list"))
            }),
        None => Ok(layout::active(&ctx.config_dir, workspace).layout),
    }
}

pub fn layout_ids(ctx: &Ctx, workspace: Option<&Path>) -> Vec<String> {
    layout::all(&ctx.config_dir, workspace)
        .0
        .into_iter()
        .map(|found| found.layout.id)
        .collect()
}

/// `110x30` → (110, 30).
fn parse_size(text: &str) -> Option<(u16, u16)> {
    let (cols, rows) = text.split_once(['x', 'X'])?;
    let cols: u16 = cols.trim().parse().ok()?;
    let rows: u16 = rows.trim().parse().ok()?;
    ((1..=1000).contains(&cols) && (1..=500).contains(&rows)).then_some((cols, rows))
}

/// One frame from live data, as text.
fn snapshot(ctx: &Ctx, options: &Options) -> Result<Done, CliError> {
    let (cols, rows) = match &options.size {
        Some(text) => parse_size(text).ok_or_else(|| {
            CliError::new(
                code::INVALID,
                format!("'{text}' is not a size; write it COLSxROWS"),
            )
            .next(format!("{APP} tui --snapshot --size 110x30"))
        })?,
        None => (110, 30),
    };
    let endpoint = ctx.endpoint()?;
    let here = here_of(ctx);
    let workspace = here.team.then(|| std::path::PathBuf::from(&here.dir));
    let layout = pick_layout(ctx, workspace.as_deref(), options.layout.as_deref())?;
    let ids = layout_ids(ctx, workspace.as_deref());
    let mut data = Data::new(endpoint.display.clone(), here);
    data.utc_offset_s = sys::utc_offset_s();
    data.local_zone = true;
    data.log = crate::files::log_tail(&ctx.config_dir, 200);
    // Never starts the daemon: a snapshot shows what is there.
    let mut client = match Client::connect(&endpoint, None) {
        Ok(client) => Some(client),
        Err(ClientError::NotRunning) => {
            data.daemon = Daemon::NotRunning;
            None
        }
        Err(error) => return Err(error.into()),
    };
    if let Some(client) = &mut client {
        let fetched = live::fetch(client, &[live::Fetch::All])?;
        fetched.apply(&mut data);
    }
    let glyphs = Glyphs::from_env(
        std::env::var(pondlet_core::env_var("TUI_GLYPHS"))
            .ok()
            .as_deref(),
    )
    .unwrap_or_default();
    let mut ui = Ui::new(layout, ids);
    if let Some(tab) = options.tab {
        if tab == 0 || tab > ui.layout.tabs.len() {
            return Err(CliError::new(
                code::INVALID,
                format!("the layout has {} tab(s)", ui.layout.tabs.len()),
            ));
        }
        ui.tab = tab - 1;
    }
    if let Some(agent) = &options.select
        && let Some(ws) = data.here_up().or_else(|| data.workspaces.first())
    {
        ui.sel = Some(model::Sel::Agent(ws.id.clone(), agent.clone()));
    }
    // Lay out once to settle the selection, then fetch the screens on show.
    let first = view::render(&data, &mut ui, cols, rows, &glyphs, true);
    if let Some(client) = &mut client {
        for area in &first.areas {
            if let Some((_, panel)) = ui.panel_of(area.pane)
                && panel.panel == "terminal"
                && let Some((ws, agent)) =
                    view::terminal_target(&data, &ui, &panel.clone(), &glyphs)
                && agent.running
                && let Some(preview) = live::peek_lines(client, &ws.dir, &agent.name)
            {
                data.previews
                    .insert((ws.id.clone(), agent.name.clone()), preview);
            }
        }
    }
    // *(step 6, mods)* The mod panels on show: what the daemon has, without
    // running them (a snapshot looks at nothing).
    if let Some(client) = &mut client {
        for area in &first.areas {
            if let Some((_, panel)) = ui.panel_of(area.pane)
                && panel.mod_panel().is_some()
                && let Some(ws) = ui.ws(&data)
                && let Some(view) = mods::snapshot_view(client, &ws.dir, &panel.panel)
            {
                data.panels
                    .insert(mods::panel_key(Some(&ws.id), &panel.panel), view);
            }
        }
    }
    data.mod_keys = crate::mods::store::keys(&ctx.config_dir).0;
    if let Some(keys) = &options.press {
        let bytes = crate::util::unescape(keys).map_err(|problem| {
            CliError::new(code::INVALID, problem)
                .hint("--press takes keys, with \\t \\r \\e escapes")
        })?;
        let mut parser = input::Parser::new();
        for event in parser.feed(&bytes) {
            // Only what the keys do to the screen: nothing is sent.
            match event {
                input::Event::Key(key) => {
                    let _ = ui.key(&data, &glyphs, key);
                }
                input::Event::Paste(text) => ui.paste(&text),
                input::Event::Mouse { .. } | input::Event::Focus => {}
            }
        }
    }
    let frame = view::render(
        &data,
        &mut ui,
        cols,
        rows,
        &glyphs,
        ctx.style.color || options.ansi,
    );
    let text = if options.ansi {
        ansi(&frame, cols, rows)
    } else {
        frame.text(cols, rows)
    };
    let lines: Vec<String> = frame.text(cols, rows).lines().map(str::to_owned).collect();
    Ok(Done::new(
        json!({ "cols": cols, "rows": rows, "layout": ui.layout.id, "tab": ui.tab + 1, "lines": lines }),
        text,
    ))
}

/// The frame with its colours, row by row: what a terminal would show.
pub fn ansi(frame: &Frame<Act>, cols: u16, rows: u16) -> String {
    let mut out = String::new();
    for y in 0..rows.min(frame.h) {
        let mut current: Option<Style> = None;
        let mut col = 0;
        for x in 0..cols.min(frame.w) {
            let cell = frame.cell(x, y);
            if cell.ch == '\0' {
                continue;
            }
            if current != Some(cell.style) {
                out.push_str(&diff::sgr(cell.style, true));
                current = Some(cell.style);
            }
            let width = frame.glyphs.cells(cell.ch).max(1) as u16;
            if col + width > cols {
                out.push(' ');
            } else {
                out.push(cell.ch);
            }
            col += width;
        }
        out.push_str("\x1b[0m\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_parse() {
        assert_eq!(parse_size("110x30"), Some((110, 30)));
        assert_eq!(parse_size("39X9"), Some((39, 9)));
        assert_eq!(parse_size("0x9"), None);
        assert_eq!(parse_size("wide"), None);
    }
}
