//! What the TUI knows (`Data`, filled from the daemon by push) and what the
//! person is doing with it (`Ui`: selection, focus, dialogs, the flash),
//! and what each key does. Pure: no terminal, no connection. A key returns
//! [`Effect`]s - requests to make, an agent to attach to - which the loop
//! ([`super::run`]) carries out; that is what lets the golden tests and the
//! key tests run without a daemon.

use std::collections::BTreeMap;

use pondlet_core::AgentState;

use crate::layout::{Layout, Node};
use crate::protocol::{AgentView, BoardData, ReportView, RunView, WorkspaceView};

use super::input::Key;

/// The daemon, as the TUI sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Daemon {
    /// Not asked yet.
    Unknown,
    NotRunning,
    Up {
        pid: u32,
        version: String,
    },
    /// The connection broke (the daemon stopped, or restarted).
    Lost(String),
}

/// The folder the TUI was started in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Here {
    /// Its canonical path.
    pub dir: String,
    /// Its name as a workspace (the folder's name).
    pub name: String,
    /// It has a team file.
    pub team: bool,
}

/// Per workspace, what is fetched besides its agents.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extra {
    /// The run going, else the latest.
    pub run: Option<RunView>,
    /// That run's log as trail lines: (ms, kind, text).
    pub trail: Vec<(u64, String, String)>,
    pub reports: Vec<ReportView>,
    pub board: Option<BoardData>,
    /// From the team file: workflow and channel names.
    pub workflows: Vec<String>,
    pub channels: Vec<String>,
    /// *(step 6, mods)* The mods installed for it (`mod-list`).
    pub mods: Vec<crate::mods::wire::ModView>,
}

/// An agent's screen, interpreted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preview {
    pub cols: u16,
    pub rows: u16,
    /// The screen's rows, top to bottom, trailing blank rows dropped.
    pub lines: Vec<String>,
    /// Why there is no live picture (the terminal ended, the stream lagged).
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Data {
    pub now_ms: u64,
    /// Local time minus UTC, for the clock, when `local_zone` is off.
    pub utc_offset_s: i64,
    /// Ask the system for the offset of each instant shown (the live TUI
    /// and `--snapshot`); off, `utc_offset_s` is used (the golden tests).
    pub local_zone: bool,
    pub daemon: Daemon,
    pub endpoint: String,
    pub here: Here,
    pub workspaces: Vec<WorkspaceView>,
    pub extra: BTreeMap<String, Extra>,
    /// The daemon's log, oldest first.
    pub log: Vec<String>,
    /// Keyed by (workspace id, agent).
    pub previews: BTreeMap<(String, String), Preview>,
    /// *(step 6, mods)* The mod panels on show, keyed by (workspace id or
    /// "", `<mod>/<panel>`).
    pub panels: BTreeMap<(String, String), crate::mods::wire::PanelView>,
    /// *(step 6, mods)* The user's keys for mod actions
    /// (`<config>/mods/keys.toml`): a character → `<mod>/<action>`.
    pub mod_keys: BTreeMap<char, String>,
}

impl Data {
    pub fn new(endpoint: String, here: Here) -> Self {
        Self {
            now_ms: pondlet_core::now_ms(),
            utc_offset_s: 0,
            local_zone: false,
            daemon: Daemon::Unknown,
            endpoint,
            here,
            workspaces: Vec::new(),
            extra: BTreeMap::new(),
            log: Vec::new(),
            previews: BTreeMap::new(),
            panels: BTreeMap::new(),
            mod_keys: BTreeMap::new(),
        }
    }

    /// The workspace that is the starting folder, if it is up.
    pub fn here_up(&self) -> Option<&WorkspaceView> {
        self.workspaces.iter().find(|ws| ws.dir == self.here.dir)
    }
}

/// *(step 5)* A run is going while it is `running` or `blocked` (its
/// conductor's brain failed twice and it waits on you; `run stop` still
/// ends it).
pub fn going(run: &RunView) -> bool {
    matches!(run.state.as_str(), "running" | "blocked")
}

/// The most log lines kept.
pub const LOG_LINES: usize = 500;

// ------------------------------------------------------------------ rows

/// One row of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// The starting folder: it has a team file and is not up.
    Here,
    Ws(usize),
    Agent {
        ws: usize,
        agent: usize,
        /// The tree lines in front of the name.
        prefix: String,
    },
}

/// What is selected: kept by id, so a refresh that reorders keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sel {
    Here,
    Ws(String),
    Agent(String, String),
}

/// The agents of a workspace in tree order: each parent before its
/// children, siblings in file order. With the prefix the tree draws.
pub fn agent_order(
    ws: &WorkspaceView,
    branch: &str,
    last: &str,
    pipe: &str,
) -> Vec<(usize, String)> {
    let names: Vec<&str> = ws.agents.iter().map(|agent| agent.name.as_str()).collect();
    let is_root = |agent: &AgentView| {
        agent
            .parent
            .as_deref()
            .is_none_or(|parent| !names.contains(&parent))
    };
    let mut out = Vec::new();
    fn walk(
        ws: &WorkspaceView,
        index: usize,
        prefix: &str,
        connector: &str,
        out: &mut Vec<(usize, String)>,
        glyphs: (&str, &str, &str),
        depth: usize,
    ) {
        out.push((index, format!("{prefix}{connector}")));
        if depth > 32 {
            return;
        }
        let name = &ws.agents[index].name;
        let children: Vec<usize> = ws
            .agents
            .iter()
            .enumerate()
            .filter(|(_, agent)| agent.parent.as_deref() == Some(name.as_str()))
            .map(|(child, _)| child)
            .collect();
        let (branch, last, pipe) = glyphs;
        // Below a root the children start flush; deeper, they carry the
        // parent's line.
        let below = if connector.is_empty() {
            prefix.to_owned()
        } else if connector.starts_with(last) {
            format!("{prefix}   ")
        } else {
            format!("{prefix}{pipe}  ")
        };
        for (position, child) in children.iter().enumerate() {
            let connector = if position + 1 == children.len() {
                format!("{last} ")
            } else {
                format!("{branch} ")
            };
            walk(ws, *child, &below, &connector, out, glyphs, depth + 1);
        }
    }
    for (index, agent) in ws.agents.iter().enumerate() {
        if is_root(agent) {
            walk(ws, index, "", "", &mut out, (branch, last, pipe), 0);
        }
    }
    out
}

// ---------------------------------------------------------------- the UI

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashKind {
    Info,
    Done,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flash {
    pub text: String,
    pub kind: FlashKind,
    pub at_ms: u64,
}

/// How long a flash stays (design 6.5).
pub const FLASH_MS: u64 = 6_000;

/// A request for the daemon (or, for starting it, the system).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    Up {
        dir: String,
    },
    Down {
        dir: String,
    },
    AgentStop {
        dir: String,
        agent: String,
    },
    AgentStart {
        dir: String,
        agent: String,
    },
    AgentRm {
        dir: String,
        agent: String,
    },
    Send {
        dir: String,
        to: String,
        text: String,
    },
    RunStart {
        dir: String,
        workflow: String,
        task: String,
    },
    RunStop {
        dir: String,
        run: String,
    },
    BoardAppend {
        dir: String,
        text: String,
    },
    /// A person is looking at the agent (design 5.2).
    Seen {
        dir: String,
        agent: String,
    },
    StartDaemon,
    StopDaemon,
    Init {
        dir: String,
    },
    /// *(step 6, mods)* One press of a mod's action.
    ModRun {
        dir: Option<String>,
        mod_id: String,
        action: String,
        agent: Option<String>,
    },
    /// *(step 6, mods)* Run a mod's panel now.
    ModRefresh {
        dir: Option<String>,
        mod_id: String,
        panel: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Quit,
    Job(Job),
    Attach {
        dir: String,
        agent: String,
    },
    /// Switch to the next layout.
    NextLayout,
}

/// Why `send` to the conductor `agent` would be refused now - the daemon's
/// own words (no brain; no run going) - or `None`: its brain would take it.
pub fn conductor_refusal(data: &Data, ws: &WorkspaceView, agent: &AgentView) -> Option<String> {
    let run_going = data
        .extra
        .get(&ws.id)
        .and_then(|extra| extra.run.as_ref())
        .is_some_and(|run| run.ended_at_ms.is_none());
    crate::protocol::conductor_refusal(&agent.name, agent.conductor_has_brain(), run_going)
        .map(|(_, why)| why)
}

/// What an input line is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    Message { dir: String, agent: String },
    Channel { dir: String, channels: Vec<String> },
    Board { dir: String },
    Run { dir: String, workflows: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputLine {
    pub title: String,
    pub hint: String,
    pub text: String,
    pub purpose: Purpose,
    /// Why the last submit was refused, shown under the line.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm {
    pub title: String,
    /// What will happen, a line each.
    pub body: Vec<String>,
    pub yes: Vec<Effect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Help,
    Confirm(Confirm),
    Input(InputLine),
    /// *(step 6, mods)* The list of mod actions `M` opens.
    Pick(super::mods::Pick),
}

/// What a click on a hit does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// A button: exactly what its key does.
    Key(Key),
    /// A tree row (by index in [`Ui::rows`]).
    Row(usize),
    /// A layout tab.
    Tab(usize),
    /// A panel's tab in a pane: (pane, panel).
    Panel(usize, usize),
    /// A button of a box bound to one agent: select it, then the key.
    On(Sel, Key),
    /// A list's `↑ 2 more` / `↓ 3 more` label: focus the pane and scroll
    /// it by that many rows (the tree moves its selection a page).
    Scroll(usize, isize),
    /// *(step 6, mods)* A mod panel's `r refresh`: focus its pane, refresh.
    Refresh(usize),
}

/// What the person is doing.
#[derive(Debug, Clone)]
pub struct Ui {
    pub layout: Layout,
    /// Every layout id, for `L`.
    pub layout_ids: Vec<String>,
    pub tab: usize,
    /// The focused pane: its index in the tab's panes, in reading order.
    pub focus: usize,
    /// Which panel a pane with several shows: (tab, pane) → panel.
    pub pane_panel: BTreeMap<(usize, usize), usize>,
    pub sel: Option<Sel>,
    pub tree_offset: usize,
    /// How many rows of the tree the last frame showed: a page.
    pub tree_page: usize,
    /// Per panel kind: how far it is scrolled from its resting place (the
    /// end of a log, the top of a board).
    pub scroll: BTreeMap<String, usize>,
    pub mode: Mode,
    pub flash: Option<Flash>,
    /// The inbox panel shows reports instead.
    pub reports_view: bool,
    /// The last click on a tree row: (ms, row), for a double click.
    pub last_click: Option<(u64, usize)>,
    /// The size the last frame was laid out for: (cols, rows).
    pub size: (u16, u16),
    /// The panes the last frame drew in the fallback view (too small for
    /// the layout).
    pub fallback: bool,
}

/// Two clicks on one row within this attach.
pub const DOUBLE_CLICK_MS: u64 = 400;

impl Ui {
    pub fn new(layout: Layout, layout_ids: Vec<String>) -> Self {
        Self {
            layout,
            layout_ids,
            tab: 0,
            focus: 0,
            pane_panel: BTreeMap::new(),
            sel: None,
            tree_offset: 0,
            tree_page: 1,
            scroll: BTreeMap::new(),
            mode: Mode::Normal,
            flash: None,
            reports_view: false,
            last_click: None,
            size: (80, 24),
            fallback: false,
        }
    }

    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
        self.tab = 0;
        self.focus = 0;
        self.pane_panel.clear();
        self.scroll.clear();
    }

    pub fn flash(&mut self, kind: FlashKind, text: impl Into<String>, now_ms: u64) {
        self.flash = Some(Flash {
            text: text.into(),
            kind,
            at_ms: now_ms,
        });
    }

    /// The flash, while it lasts.
    pub fn live_flash(&self, now_ms: u64) -> Option<&Flash> {
        self.flash
            .as_ref()
            .filter(|flash| now_ms.saturating_sub(flash.at_ms) < FLASH_MS)
    }

    /// The panes of the shown tab, in reading order.
    pub fn panes(&self) -> Vec<&Node> {
        self.layout
            .tabs
            .get(self.tab)
            .map(|tab| tab.root.panes())
            .unwrap_or_default()
    }

    /// The panel a pane shows: its chosen one, else its `active`, else the
    /// first.
    pub fn panel_of(&self, pane: usize) -> Option<(usize, &crate::layout::PanelRef)> {
        let panes = self.panes();
        let Node::Pane { panels, active } = panes.get(pane)? else {
            return None;
        };
        let index = self
            .pane_panel
            .get(&(self.tab, pane))
            .copied()
            .or(*active)
            .unwrap_or(0)
            .min(panels.len().saturating_sub(1));
        panels.get(index).map(|panel| (index, panel))
    }

    /// The kind of the focused pane's panel.
    pub fn focused_panel(&self) -> Option<String> {
        self.panel_of(self.focus)
            .map(|(_, panel)| panel.panel.clone())
    }

    fn tab_has_tree(&self) -> bool {
        (0..self.panes().len()).any(|pane| {
            self.panel_of(pane)
                .is_some_and(|(_, panel)| panel.panel == "tree")
        })
    }

    // ------------------------------------------------------- selection

    /// The tree's rows.
    pub fn rows(&self, data: &Data, glyphs: &super::glyphs::Glyphs) -> Vec<Row> {
        let mut rows = Vec::new();
        if data.here.team && data.here_up().is_none() {
            rows.push(Row::Here);
        }
        for (ws_index, ws) in data.workspaces.iter().enumerate() {
            rows.push(Row::Ws(ws_index));
            for (agent, prefix) in agent_order(
                ws,
                glyphs.g("├─", "|-"),
                glyphs.g("└─", "`-"),
                glyphs.g("│", "|"),
            ) {
                // Indented under their workspace's row.
                rows.push(Row::Agent {
                    ws: ws_index,
                    agent,
                    prefix: format!("  {prefix}"),
                });
            }
        }
        rows
    }

    fn sel_of(data: &Data, row: &Row) -> Sel {
        match row {
            Row::Here => Sel::Here,
            Row::Ws(ws) => Sel::Ws(data.workspaces[*ws].id.clone()),
            Row::Agent { ws, agent, .. } => Sel::Agent(
                data.workspaces[*ws].id.clone(),
                data.workspaces[*ws].agents[*agent].name.clone(),
            ),
        }
    }

    /// The selected row's index, after making sure the selection exists:
    /// a selection that is gone falls back to its workspace, then to the
    /// starting folder's, then to the first row.
    pub fn sel_row(&mut self, data: &Data, rows: &[Row]) -> Option<usize> {
        if rows.is_empty() {
            self.sel = None;
            return None;
        }
        let find = |sel: &Sel| rows.iter().position(|row| Self::sel_of(data, row) == *sel);
        if let Some(sel) = &self.sel {
            if let Some(index) = find(sel) {
                return Some(index);
            }
            if let Sel::Agent(ws, _) = sel
                && let Some(index) = find(&Sel::Ws(ws.clone()))
            {
                self.sel = Some(Self::sel_of(data, &rows[index]));
                return Some(index);
            }
        }
        // First choice: the starting folder's first agent, else its row.
        let start = data
            .here_up()
            .and_then(|ws| {
                rows.iter().position(|row| {
                    matches!(row, Row::Agent { ws: index, .. } if data.workspaces[*index].id == ws.id)
                })
            })
            .unwrap_or(0);
        self.sel = Some(Self::sel_of(data, &rows[start]));
        Some(start)
    }

    /// The workspace the panels are about.
    pub fn ws<'a>(&self, data: &'a Data) -> Option<&'a WorkspaceView> {
        match &self.sel {
            Some(Sel::Ws(id) | Sel::Agent(id, _)) => data.workspaces.iter().find(|ws| ws.id == *id),
            Some(Sel::Here) => None,
            None => data.here_up().or_else(|| data.workspaces.first()),
        }
    }

    pub fn agent<'a>(&self, data: &'a Data) -> Option<(&'a WorkspaceView, &'a AgentView)> {
        let Some(Sel::Agent(ws, name)) = &self.sel else {
            return None;
        };
        let ws = data.workspaces.iter().find(|view| view.id == *ws)?;
        let agent = ws.agents.iter().find(|agent| agent.name == *name)?;
        Some((ws, agent))
    }

    /// The folder a workspace action is about: the selected workspace's,
    /// else the starting folder when it has a team file.
    pub fn ws_dir(&self, data: &Data) -> Option<String> {
        match self.ws(data) {
            Some(ws) => Some(ws.dir.clone()),
            None => data.here.team.then(|| data.here.dir.clone()),
        }
    }

    fn select(&mut self, data: &Data, rows: &[Row], index: usize) -> Vec<Effect> {
        let Some(row) = rows.get(index) else {
            return Vec::new();
        };
        let new = Self::sel_of(data, row);
        if self.sel.as_ref() == Some(&new) {
            return Vec::new();
        }
        self.sel = Some(new.clone());
        // Selecting an agent is a person looking at it (design 5.2);
        // merely listing it is not.
        match (&new, row) {
            (Sel::Agent(_, agent), Row::Agent { ws, .. }) => vec![Effect::Job(Job::Seen {
                dir: data.workspaces[*ws].dir.clone(),
                agent: agent.clone(),
            })],
            _ => Vec::new(),
        }
    }

    /// Selects `sel` (a box bound to one agent was clicked).
    pub fn select_sel(
        &mut self,
        data: &Data,
        glyphs: &super::glyphs::Glyphs,
        sel: Sel,
    ) -> Vec<Effect> {
        let rows = self.rows(data, glyphs);
        match rows.iter().position(|row| Self::sel_of(data, row) == sel) {
            Some(index) => self.select(data, &rows, index),
            None => Vec::new(),
        }
    }

    fn move_by(
        &mut self,
        data: &Data,
        glyphs: &super::glyphs::Glyphs,
        delta: isize,
    ) -> Vec<Effect> {
        let rows = self.rows(data, glyphs);
        let Some(current) = self.sel_row(data, &rows) else {
            return Vec::new();
        };
        let target = (current as isize + delta).clamp(0, rows.len() as isize - 1) as usize;
        self.select(data, &rows, target)
    }

    fn scroll_by(&mut self, panel: &str, delta: isize) {
        let entry = self.scroll.entry(panel.to_owned()).or_insert(0);
        *entry = (*entry as isize + delta).max(0) as usize;
    }

    /// The wheel or the arrow keys over a pane: the tree moves the
    /// selection, anything else scrolls.
    pub fn scroll_pane(
        &mut self,
        data: &Data,
        glyphs: &super::glyphs::Glyphs,
        pane: usize,
        delta: isize,
    ) -> Vec<Effect> {
        match self.panel_of(pane).map(|(_, panel)| panel.panel.clone()) {
            Some(panel) if panel == "tree" => self.move_by(data, glyphs, delta),
            Some(panel) => {
                // Logs and screens rest at their end: up is "back".
                let backwards = matches!(panel.as_str(), "log" | "runs" | "terminal");
                self.scroll_by(&panel, if backwards { -delta } else { delta });
                Vec::new()
            }
            None => Vec::new(),
        }
    }

    // ------------------------------------------------------------- keys

    /// A key, in whatever mode the UI is in.
    pub fn key(&mut self, data: &Data, glyphs: &super::glyphs::Glyphs, key: Key) -> Vec<Effect> {
        let now = data.now_ms;
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Help => Vec::new(),
            Mode::Confirm(confirm) => match key {
                Key::Char('y' | 'Y') => confirm.yes,
                Key::Esc | Key::Char('n' | 'N' | 'q') | Key::Ctrl('c') => {
                    self.flash(FlashKind::Info, "cancelled", now);
                    Vec::new()
                }
                _ => {
                    self.mode = Mode::Confirm(confirm);
                    Vec::new()
                }
            },
            Mode::Input(mut line) => match key {
                Key::Esc | Key::Ctrl('c') => {
                    self.flash(FlashKind::Info, "cancelled", now);
                    Vec::new()
                }
                Key::Enter => match submit(&line) {
                    Ok(effects) => effects,
                    Err(problem) => {
                        line.error = Some(problem);
                        self.mode = Mode::Input(line);
                        Vec::new()
                    }
                },
                Key::Backspace => {
                    line.text.pop();
                    line.error = None;
                    self.mode = Mode::Input(line);
                    Vec::new()
                }
                Key::Ctrl('u') => {
                    line.text.clear();
                    self.mode = Mode::Input(line);
                    Vec::new()
                }
                Key::Char(c) => {
                    if line.text.chars().count() < 16 * 1024 {
                        line.text.push(c);
                    }
                    line.error = None;
                    self.mode = Mode::Input(line);
                    Vec::new()
                }
                _ => {
                    self.mode = Mode::Input(line);
                    Vec::new()
                }
            },
            Mode::Pick(pick) => super::mods::pick_key(self, data, pick, key),
            Mode::Normal => self.normal_key(data, glyphs, key),
        }
    }

    /// Pasted text: into an open input line, one line, control characters
    /// dropped; ignored otherwise.
    pub fn paste(&mut self, text: &str) {
        if let Mode::Input(line) = &mut self.mode {
            line.text.push_str(&one_line(text));
            line.error = None;
        }
    }

    fn normal_key(&mut self, data: &Data, glyphs: &super::glyphs::Glyphs, key: Key) -> Vec<Effect> {
        let now = data.now_ms;
        let moves_selection =
            self.focused_panel().as_deref() == Some("tree") || !self.tab_has_tree();
        // A page is what the list shows: the tree's rows, or about a
        // box's height.
        let page = if moves_selection {
            self.tree_page.max(1)
        } else {
            usize::from(self.size.1.saturating_sub(6).max(1))
        } as isize;
        let step = |ui: &mut Ui, delta: isize| -> Vec<Effect> {
            if moves_selection {
                ui.move_by(data, glyphs, delta)
            } else {
                ui.scroll_pane(data, glyphs, ui.focus, delta)
            }
        };
        match key {
            Key::Char('q') | Key::Ctrl('c') => vec![Effect::Quit],
            Key::Char('?') => {
                self.mode = Mode::Help;
                Vec::new()
            }
            Key::Up | Key::Char('k') => step(self, -1),
            Key::Down | Key::Char('j') => step(self, 1),
            Key::PageUp => step(self, -page),
            Key::PageDown => step(self, page),
            Key::Home | Key::Char('g') => step(self, -100_000),
            Key::End | Key::Char('G') => step(self, 100_000),
            Key::Tab | Key::BackTab => {
                let count = self.panes().len().max(1);
                self.focus = if key == Key::Tab {
                    (self.focus + 1) % count
                } else {
                    (self.focus + count - 1) % count
                };
                Vec::new()
            }
            Key::Char(digit @ '1'..='9') => {
                let tab = digit as usize - '1' as usize;
                if tab < self.layout.tabs.len() {
                    self.tab = tab;
                    self.focus = 0;
                }
                Vec::new()
            }
            Key::Char('L') => vec![Effect::NextLayout],
            Key::Char('w') => {
                let panes = self.panes();
                if let Some(Node::Pane { panels, .. }) = panes.get(self.focus)
                    && panels.len() > 1
                {
                    let count = panels.len();
                    let current = self.panel_of(self.focus).map_or(0, |(index, _)| index);
                    self.pane_panel
                        .insert((self.tab, self.focus), (current + 1) % count);
                }
                Vec::new()
            }
            Key::Char('v') => {
                self.reports_view = !self.reports_view;
                Vec::new()
            }
            Key::Esc => {
                self.flash = None;
                Vec::new()
            }
            Key::Enter | Key::Char('a') => match self.agent(data) {
                Some((_, agent)) if agent.is_conductor() => {
                    self.not_a_terminal(agent, "attach to", now)
                }
                Some((ws, agent)) if agent.running => vec![Effect::Attach {
                    dir: ws.dir.clone(),
                    agent: agent.name.clone(),
                }],
                Some((_, agent)) => {
                    self.flash(
                        FlashKind::Error,
                        format!("{} is not running - s starts it", agent.name),
                        now,
                    );
                    Vec::new()
                }
                None => {
                    self.flash(FlashKind::Info, "select an agent first (↑ ↓)", now);
                    Vec::new()
                }
            },
            Key::Char('m') => match self.agent(data) {
                Some((ws, agent)) if agent.is_conductor() => {
                    // The user may write to the conductor's brain while a
                    // run goes; otherwise the daemon's own refusal, unsent.
                    match conductor_refusal(data, ws, agent) {
                        Some(why) => {
                            self.flash(FlashKind::Info, why, now);
                        }
                        None => {
                            self.mode = Mode::Input(InputLine {
                                title: format!("message to {}'s brain", agent.name),
                                hint: "the conductor's brain reads it next, and decides the run's next step"
                                    .to_owned(),
                                text: String::new(),
                                purpose: Purpose::Message {
                                    dir: ws.dir.clone(),
                                    agent: agent.name.clone(),
                                },
                                error: None,
                            });
                        }
                    }
                    Vec::new()
                }
                Some((ws, agent)) => {
                    self.mode = Mode::Input(InputLine {
                        title: format!("message to {}", agent.name),
                        hint: "it waits in the inbox until the agent is free".to_owned(),
                        text: String::new(),
                        purpose: Purpose::Message {
                            dir: ws.dir.clone(),
                            agent: agent.name.clone(),
                        },
                        error: None,
                    });
                    Vec::new()
                }
                None => {
                    self.flash(FlashKind::Info, "select an agent to message (↑ ↓)", now);
                    Vec::new()
                }
            },
            Key::Char('c') => match self.ws(data) {
                Some(ws) => {
                    let channels = data
                        .extra
                        .get(&ws.id)
                        .map(|extra| extra.channels.clone())
                        .unwrap_or_default();
                    if channels.is_empty() {
                        self.flash(FlashKind::Info, "the team file has no [[channel]]", now);
                        return Vec::new();
                    }
                    self.mode = Mode::Input(InputLine {
                        title: format!("message to a channel of {}", ws.name),
                        hint: format!(
                            "#channel then the text; channels: {}",
                            channels
                                .iter()
                                .map(|channel| format!("#{channel}"))
                                .collect::<Vec<_>>()
                                .join(" ")
                        ),
                        text: format!("#{} ", channels[0]),
                        purpose: Purpose::Channel {
                            dir: ws.dir.clone(),
                            channels,
                        },
                        error: None,
                    });
                    Vec::new()
                }
                None => self.no_team(data, now),
            },
            Key::Char('s') => match self.agent(data) {
                Some((_, agent)) if agent.is_conductor() => {
                    self.not_a_terminal(agent, "start or stop", now)
                }
                Some((ws, agent)) if agent.running => {
                    self.mode = Mode::Confirm(Confirm {
                        title: format!("stop {}?", agent.name),
                        body: vec![
                            format!(
                                "{}'s terminal (pid {}) will be ended.",
                                agent.name,
                                agent.pid.map_or("-".to_owned(), |pid| pid.to_string())
                            ),
                            "It stays in the team; s starts it again.".to_owned(),
                            "Mail waiting for it stays in its inbox.".to_owned(),
                        ],
                        yes: vec![Effect::Job(Job::AgentStop {
                            dir: ws.dir.clone(),
                            agent: agent.name.clone(),
                        })],
                    });
                    Vec::new()
                }
                Some((ws, agent)) => vec![Effect::Job(Job::AgentStart {
                    dir: ws.dir.clone(),
                    agent: agent.name.clone(),
                })],
                None => {
                    self.flash(
                        FlashKind::Info,
                        "select an agent to stop or start (↑ ↓)",
                        now,
                    );
                    Vec::new()
                }
            },
            Key::Char('x') => match self.agent(data) {
                Some((ws, agent)) => {
                    let mut body = vec![format!(
                        "{} will be {}removed from the running team.",
                        agent.name,
                        if agent.running { "stopped and " } else { "" }
                    )];
                    if agent.added {
                        body.push("It was added at run time: it will be gone for good.".to_owned());
                    } else {
                        body.push(
                            "It stays in pondlet.toml: the next u (up) starts it again.".to_owned(),
                        );
                    }
                    if agent.inbox.undelivered > 0 {
                        body.push(if agent.inbox.undelivered == 1 {
                            "The message waiting for it will be cancelled.".to_owned()
                        } else {
                            format!(
                                "The {} messages waiting for it will be cancelled.",
                                agent.inbox.undelivered
                            )
                        });
                    }
                    self.mode = Mode::Confirm(Confirm {
                        title: format!("remove {}?", agent.name),
                        body,
                        yes: vec![Effect::Job(Job::AgentRm {
                            dir: ws.dir.clone(),
                            agent: agent.name.clone(),
                        })],
                    });
                    Vec::new()
                }
                None => {
                    self.flash(FlashKind::Info, "select an agent to remove (↑ ↓)", now);
                    Vec::new()
                }
            },
            Key::Char('u') => {
                if !matches!(data.daemon, Daemon::Up { .. }) {
                    return self.no_daemon(now);
                }
                match self.ws_dir(data) {
                    Some(dir) => vec![Effect::Job(Job::Up { dir })],
                    None => self.no_team(data, now),
                }
            }
            Key::Char('d') => match self.ws(data) {
                Some(ws) => {
                    let running: Vec<&str> = ws
                        .agents
                        .iter()
                        .filter(|agent| agent.running)
                        .map(|agent| agent.name.as_str())
                        .collect();
                    if running.is_empty() {
                        self.flash(
                            FlashKind::Info,
                            format!("no agent of {} is running", ws.name),
                            now,
                        );
                        return Vec::new();
                    }
                    let mut body = vec![format!(
                        "Every agent of {} will be stopped: {}.",
                        ws.name,
                        running.join(", ")
                    )];
                    if let Some(run) = data
                        .extra
                        .get(&ws.id)
                        .and_then(|extra| extra.run.as_ref())
                        .filter(|run| going(run))
                    {
                        body.push(format!("The run going ({}) will end as stopped.", run.id));
                    }
                    body.push("u starts the team again.".to_owned());
                    self.mode = Mode::Confirm(Confirm {
                        title: format!("down {}?", ws.name),
                        body,
                        yes: vec![Effect::Job(Job::Down {
                            dir: ws.dir.clone(),
                        })],
                    });
                    Vec::new()
                }
                None => self.no_team(data, now),
            },
            // *(step 6, mods)* On a mod's panel, `r` runs it again.
            Key::Char('r')
                if self
                    .focused_panel()
                    .is_some_and(|panel| panel.contains('/')) =>
            {
                self.refresh_mod_panel(data)
            }
            Key::Char('M') => super::mods::open(self, data),
            Key::Char('r') => match self.ws(data) {
                Some(ws) => {
                    let workflows = data
                        .extra
                        .get(&ws.id)
                        .map(|extra| extra.workflows.clone())
                        .unwrap_or_default();
                    if workflows.is_empty() {
                        self.flash(
                            FlashKind::Info,
                            "the team file has no [[workflow]] - add one to start runs",
                            now,
                        );
                        return Vec::new();
                    }
                    self.mode = Mode::Input(InputLine {
                        title: format!("start a run in {}", ws.name),
                        hint: format!("<workflow> <task>; workflows: {}", workflows.join(", ")),
                        text: format!("{} ", workflows[0]),
                        purpose: Purpose::Run {
                            dir: ws.dir.clone(),
                            workflows,
                        },
                        error: None,
                    });
                    Vec::new()
                }
                None => self.no_team(data, now),
            },
            Key::Char('R') => match self.ws(data) {
                Some(ws) => match data
                    .extra
                    .get(&ws.id)
                    .and_then(|extra| extra.run.as_ref())
                    .filter(|run| going(run))
                {
                    Some(run) => {
                        let mut body = vec![format!(
                            "{} ({}) will end as stopped.",
                            run.id, run.workflow
                        )];
                        if !run.waiting.is_empty() {
                            body.push(format!(
                                "Its mail still waiting for {} will be cancelled.",
                                run.waiting.join(", ")
                            ));
                        }
                        body.push("The agents keep running.".to_owned());
                        self.mode = Mode::Confirm(Confirm {
                            title: format!("stop {}?", run.id),
                            body,
                            yes: vec![Effect::Job(Job::RunStop {
                                dir: ws.dir.clone(),
                                run: run.id.clone(),
                            })],
                        });
                        Vec::new()
                    }
                    None => {
                        self.flash(FlashKind::Info, "no run is going - r starts one", now);
                        Vec::new()
                    }
                },
                None => self.no_team(data, now),
            },
            Key::Char('b') => match self.ws(data) {
                Some(ws) => {
                    self.mode = Mode::Input(InputLine {
                        title: format!("append to {}'s board", ws.name),
                        hint: "one Markdown line".to_owned(),
                        text: String::new(),
                        purpose: Purpose::Board {
                            dir: ws.dir.clone(),
                        },
                        error: None,
                    });
                    Vec::new()
                }
                None => self.no_team(data, now),
            },
            Key::Char('S') => match &data.daemon {
                Daemon::Up { pid, .. } => {
                    let agents: usize = data
                        .workspaces
                        .iter()
                        .map(|ws| ws.agents.iter().filter(|agent| agent.running).count())
                        .sum();
                    self.mode = Mode::Confirm(Confirm {
                        title: "stop the daemon?".to_owned(),
                        body: vec![
                            format!(
                                "The daemon (pid {pid}) will stop, and with it every agent: {agents} running in {}.",
                                if data.workspaces.len() == 1 {
                                    "1 team".to_owned()
                                } else {
                                    format!("{} teams", data.workspaces.len())
                                }
                            ),
                            "Mail and run logs are kept; S starts it again.".to_owned(),
                        ],
                        yes: vec![Effect::Job(Job::StopDaemon)],
                    });
                    Vec::new()
                }
                _ => vec![Effect::Job(Job::StartDaemon)],
            },
            Key::Char('i') => {
                if data.here.team {
                    self.flash(
                        FlashKind::Info,
                        "this folder already has a pondlet.toml",
                        now,
                    );
                    Vec::new()
                } else {
                    vec![Effect::Job(Job::Init {
                        dir: data.here.dir.clone(),
                    })]
                }
            }
            // *(step 6, mods)* The user's own keys for mod actions.
            Key::Char(c) if data.mod_keys.contains_key(&c) => {
                let target = data.mod_keys[&c].clone();
                super::mods::bound(self, data, &target)
            }
            _ => Vec::new(),
        }
    }

    /// *(step 6, mods)* `r` on a mod's panel.
    fn refresh_mod_panel(&mut self, data: &Data) -> Vec<Effect> {
        let Some(panel) = self.focused_panel() else {
            return Vec::new();
        };
        let Some((mod_id, name)) = panel.split_once('/') else {
            return Vec::new();
        };
        if !matches!(data.daemon, Daemon::Up { .. }) {
            return self.no_daemon(data.now_ms);
        }
        vec![Effect::Job(Job::ModRefresh {
            dir: self.ws(data).map(|ws| ws.dir.clone()),
            mod_id: mod_id.to_owned(),
            panel: name.to_owned(),
        })]
    }

    /// *(step 5)* The built-in top agent has no terminal: the daemon would
    /// answer `unsupported`, so the key is not offered, only explained.
    fn not_a_terminal(&mut self, agent: &AgentView, what: &str, now: u64) -> Vec<Effect> {
        self.flash(
            FlashKind::Info,
            format!(
                "{} is the built-in top agent: the daemon runs it, so there is no terminal to \
                 {what} - m on another agent or c on a channel reaches the team",
                agent.name
            ),
            now,
        );
        Vec::new()
    }

    fn no_daemon(&mut self, now: u64) -> Vec<Effect> {
        self.flash(
            FlashKind::Error,
            "the daemon is not running - S starts it",
            now,
        );
        Vec::new()
    }

    fn no_team(&mut self, data: &Data, now: u64) -> Vec<Effect> {
        if !matches!(data.daemon, Daemon::Up { .. }) {
            return self.no_daemon(now);
        }
        let text = if data.here.team {
            "no team is up - u starts the one in this folder"
        } else {
            "no team here - i writes a starter pondlet.toml"
        };
        self.flash(FlashKind::Info, text, now);
        Vec::new()
    }

    /// A click on a hit.
    pub fn act(&mut self, data: &Data, glyphs: &super::glyphs::Glyphs, act: Act) -> Vec<Effect> {
        match act {
            Act::Key(key) => self.key(data, glyphs, key),
            Act::On(sel, key) => {
                let mut effects = self.select_sel(data, glyphs, sel);
                effects.extend(self.key(data, glyphs, key));
                effects
            }
            Act::Tab(tab) => {
                if tab < self.layout.tabs.len() {
                    self.tab = tab;
                    self.focus = 0;
                }
                Vec::new()
            }
            Act::Panel(pane, panel) => {
                self.focus = pane;
                self.pane_panel.insert((self.tab, pane), panel);
                Vec::new()
            }
            Act::Scroll(pane, delta) => {
                self.focus = pane;
                self.scroll_pane(data, glyphs, pane, delta)
            }
            Act::Refresh(pane) => {
                self.focus = pane;
                self.refresh_mod_panel(data)
            }
            Act::Row(row) => {
                let rows = self.rows(data, glyphs);
                let again = self.last_click.is_some_and(|(at, clicked)| {
                    clicked == row && data.now_ms.saturating_sub(at) < DOUBLE_CLICK_MS
                });
                self.last_click = Some((data.now_ms, row));
                if let Some(tree) = (0..self.panes().len()).find(|pane| {
                    self.panel_of(*pane)
                        .is_some_and(|(_, panel)| panel.panel == "tree")
                }) {
                    self.focus = tree;
                }
                let mut effects = self.select(data, &rows, row);
                if again {
                    self.last_click = None;
                    effects.extend(self.key(data, glyphs, Key::Enter));
                }
                effects
            }
        }
    }
}

/// Text made one line: newlines and tabs become spaces, other control
/// characters are dropped.
pub fn one_line(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' | '\t' => Some(' '),
            '\r' => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// What submitting an input line does, or why it cannot.
fn submit(line: &InputLine) -> Result<Vec<Effect>, String> {
    let text = one_line(&line.text).trim().to_owned();
    match &line.purpose {
        Purpose::Message { dir, agent } => {
            if text.is_empty() {
                return Err("type a message first".to_owned());
            }
            Ok(vec![Effect::Job(Job::Send {
                dir: dir.clone(),
                to: agent.clone(),
                text,
            })])
        }
        Purpose::Channel { dir, channels } => {
            let (channel, rest) = text.split_once(' ').unwrap_or((text.as_str(), ""));
            let name = channel.trim_start_matches('#');
            if !channels.iter().any(|known| known == name) {
                return Err(format!(
                    "'{channel}' is not a channel; the channels are {}",
                    channels
                        .iter()
                        .map(|channel| format!("#{channel}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                ));
            }
            if rest.trim().is_empty() {
                return Err("type the message after the channel".to_owned());
            }
            Ok(vec![Effect::Job(Job::Send {
                dir: dir.clone(),
                to: format!("#{name}"),
                text: rest.trim().to_owned(),
            })])
        }
        Purpose::Board { dir } => {
            if text.is_empty() {
                return Err("type the line to append".to_owned());
            }
            Ok(vec![Effect::Job(Job::BoardAppend {
                dir: dir.clone(),
                text,
            })])
        }
        Purpose::Run { dir, workflows } => {
            let (workflow, task) = text.split_once(' ').unwrap_or((text.as_str(), ""));
            if !workflows.iter().any(|known| known == workflow) {
                return Err(format!(
                    "'{workflow}' is not a workflow; the workflows are {}",
                    workflows.join(", ")
                ));
            }
            if task.trim().is_empty() {
                return Err("type the task after the workflow's name".to_owned());
            }
            Ok(vec![Effect::Job(Job::RunStart {
                dir: dir.clone(),
                workflow: workflow.to_owned(),
                task: task.trim().to_owned(),
            })])
        }
    }
}

/// The word and the order of a state, for counts in the header.
pub const STATES: [AgentState; 5] = [
    AgentState::Blocked,
    AgentState::Working,
    AgentState::Done,
    AgentState::Idle,
    AgentState::Unknown,
];
