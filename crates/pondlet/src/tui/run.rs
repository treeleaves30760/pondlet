//! The loop: one thread waits on one channel for everything - keys, pushed
//! events, fetched data, previews, log lines, an attached agent's output -
//! applies it, and draws when something changed. Nothing redraws on a
//! timer: the only clock wake is the header's minute (and a flash's end),
//! so an idle TUI sleeps.
//!
//! Every frame is diffed against the last one ([`super::diff`]) and
//! written inside synchronized output; a frame with no change writes
//! nothing.
//!
//! Two environment variables are for measuring it, not for use:
//! `PONDLET_TUI_TRACE=<file>` appends every byte written to the terminal;
//! `PONDLET_TUI_STATS=<file>` appends a line per wake and per frame
//! (`wake <ms> <cause>`, `frame <ms> <bytes> <cause> <end> [<event ms>]`,
//! where `<end>` is how many bytes had been written to the terminal when
//! the frame was: a measurer replays the trace up to it to see exactly
//! what that frame showed).

use std::collections::{BTreeSet, VecDeque};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use pondlet_core::{APP, env_var, now_ms};
use serde_json::json;

use crate::app::{CliError, Ctx, Done};
use crate::client::Client;
use crate::endpoint::{Conn, Endpoint};
use crate::protocol::{ClientFrame, ServerFrame, code};
use crate::term::Input;
use crate::util::{b64_decode, b64_encode};

use super::frame::Frame;
use super::glyphs::{self, Glyphs};
use super::input::{Event, MouseKind, Parser, split_detach, without_mouse};
use super::live::{self, Fetch, Msg, Previews, Work};
use super::model::{Act, Daemon, Data, Effect, FlashKind, Job, LOG_LINES, Mode, Sel, Ui};
use super::sys::{self, ENTER, LEAVE};
use super::view;

/// What is written to the terminal, and the measuring copies of it.
struct Out {
    trace: Option<File>,
    stats: Option<File>,
    /// Bytes written to the terminal so far.
    written: u64,
}

impl Out {
    fn new() -> Self {
        let open = |name: &str| {
            std::env::var_os(env_var(name)).and_then(|path| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(PathBuf::from(path))
                    .ok()
            })
        };
        Self {
            trace: open("TUI_TRACE"),
            stats: open("TUI_STATS"),
            written: 0,
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        self.written += bytes.len() as u64;
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(bytes);
        let _ = stdout.flush();
        drop(stdout);
        if let Some(trace) = &mut self.trace {
            let _ = trace.write_all(bytes);
            let _ = trace.flush();
        }
    }

    fn stat(&mut self, line: &str) {
        if let Some(stats) = &mut self.stats {
            let _ = writeln!(stats, "{line}");
            let _ = stats.flush();
        }
    }
}

/// An attach in progress.
struct Attached {
    id: u64,
    writer: Conn,
    agent: String,
}

struct Loop {
    endpoint: Endpoint,
    config_dir: PathBuf,
    workspace: Option<PathBuf>,
    tx: Sender<Msg>,
    worker: Sender<Work>,
    previews: Previews,
    /// *(step 6, mods)* The mod panels on show.
    panels: super::mods::ModPanels,
    out: Out,
    data: Data,
    ui: Ui,
    glyphs: Glyphs,
    color: bool,
    cols: u16,
    rows: u16,
    last: Option<Frame<Act>>,
    pending: BTreeSet<Fetch>,
    in_flight: bool,
    /// When the newest event not yet asked about arrived.
    event_at: Option<u64>,
    /// The event the data being drawn answers (for the latency stats).
    frame_event: Option<u64>,
    attached: Option<Attached>,
    attach_seq: u64,
    parser: Parser,
    select: Option<String>,
    quit: bool,
    /// What `<config>/layouts/active` said when last read:
    /// when `layout apply` changes it, the TUI follows.
    active_seen: String,
}

pub fn run(ctx: &Ctx, layout_id: Option<&str>, select: Option<String>) -> Result<Done, CliError> {
    use std::io::IsTerminal;
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return Err(CliError::new(
            code::NEEDS_TERMINAL,
            "the TUI needs a terminal on stdin and stdout",
        )
        .hint("--snapshot prints one frame as text without a terminal")
        .next(format!("{APP} tui --snapshot"))
        .next(format!("{APP} ls")));
    }
    let endpoint = ctx.endpoint()?;
    let here = super::here_of(ctx);
    let workspace = here.team.then(|| PathBuf::from(&here.dir));
    let layout = super::pick_layout(ctx, workspace.as_deref(), layout_id)?;
    let layout_ids = super::layout_ids(ctx, workspace.as_deref());
    sys::raw().map_err(|error| {
        CliError::new(
            code::NEEDS_TERMINAL,
            format!("cannot put the terminal in raw mode: {error}"),
        )
    })?;
    let mut out = Out::new();
    out.write(ENTER.as_bytes());
    sys::mark_entered(true);

    let (tx, rx) = std::sync::mpsc::channel::<Msg>();
    {
        let tx = tx.clone();
        let input = sys::input();
        std::thread::Builder::new()
            .name("tui-keys".to_owned())
            .spawn(move || {
                while let Ok(event) = input.recv() {
                    let closed = matches!(event, Input::Closed);
                    if tx.send(Msg::Input(event)).is_err() || closed {
                        return;
                    }
                }
            })
            .ok();
    }
    // The glyphs, before the first frame. Keys typed meanwhile are kept.
    let mut early: VecDeque<Msg> = VecDeque::new();
    let glyphs = match Glyphs::from_env(std::env::var(env_var("TUI_GLYPHS")).ok().as_deref()) {
        Some(glyphs) => glyphs,
        None => {
            let (glyphs, rest) = glyphs::probe(
                |bytes| out.write(bytes),
                |wait| loop {
                    match rx.recv_timeout(wait) {
                        Ok(Msg::Input(Input::Bytes(bytes))) => return Some(bytes),
                        Ok(other) => early.push_back(other),
                        Err(_) => return None,
                    }
                },
            );
            if !rest.is_empty() {
                early.push_front(Msg::Input(Input::Bytes(rest)));
            }
            glyphs
        }
    };
    let (cols, rows) = sys::size().unwrap_or((80, 24));
    let active_seen = crate::layout::active_id(&ctx.config_dir).unwrap_or_default();
    let mut data = Data::new(endpoint.display.clone(), here);
    data.utc_offset_s = sys::utc_offset_s();
    data.local_zone = true;
    data.log = crate::files::log_tail(&ctx.config_dir, 200);
    data.mod_keys = crate::mods::store::keys(&ctx.config_dir).0;
    let worker = live::worker(endpoint.clone(), ctx.config_dir.clone(), tx.clone());
    let mut state = Loop {
        previews: Previews::new(endpoint.clone(), tx.clone()),
        panels: super::mods::ModPanels::new(endpoint.clone(), tx.clone()),
        endpoint,
        config_dir: ctx.config_dir.clone(),
        workspace,
        tx,
        worker,
        out,
        data,
        ui: Ui::new(layout, layout_ids),
        glyphs,
        color: ctx.style.color,
        cols,
        rows,
        last: None,
        pending: BTreeSet::new(),
        in_flight: false,
        event_at: None,
        frame_event: None,
        attached: None,
        attach_seq: 0,
        parser: Parser::new(),
        select,
        quit: false,
        active_seen,
    };
    state.connect();
    state.draw("start");
    for message in early {
        state.handle(message);
    }
    state.main(&rx);
    state.previews.clear();
    state.panels.clear();
    state.out.write(LEAVE.as_bytes());
    sys::mark_entered(false);
    sys::restore_modes();
    Ok(Done::new(json!({ "quit": true }), ""))
}

impl Loop {
    /// (Re)connects the pushed streams and fetches everything.
    fn connect(&mut self) {
        live::events(self.endpoint.clone(), self.tx.clone());
        live::follow_log(self.endpoint.clone(), self.tx.clone());
        self.pending.insert(Fetch::All);
        self.in_flight = false;
        self.send_fetch();
    }

    fn send_fetch(&mut self) {
        if self.in_flight || self.pending.is_empty() {
            return;
        }
        let what: Vec<Fetch> = std::mem::take(&mut self.pending).into_iter().collect();
        self.in_flight = true;
        let _ = self.worker.send(Work::Fetch(what, self.event_at.take()));
    }

    /// Milliseconds until the next thing the clock must do: the header's
    /// minute, or the end of a flash.
    fn next_wake(&self) -> Duration {
        let now = now_ms();
        let minute = 60_000 - now % 60_000;
        let flash = self
            .ui
            .live_flash(now)
            .map(|flash| (flash.at_ms + super::model::FLASH_MS).saturating_sub(now) + 1);
        Duration::from_millis(flash.map_or(minute, |flash| flash.min(minute)))
    }

    fn main(&mut self, rx: &Receiver<Msg>) {
        while !self.quit {
            let wait = self.next_wake();
            let first = match rx.recv_timeout(wait) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => {
                    self.out.stat(&format!("wake {} timer", now_ms()));
                    // A wake that happens anyway: has `layout apply` been
                    // run elsewhere?
                    self.follow_active_layout();
                    self.draw("timer");
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let cause = cause(&first);
            self.out.stat(&format!("wake {} {cause}", now_ms()));
            self.handle(first);
            // Everything already queued is applied before one draw.
            while !self.quit {
                match rx.try_recv() {
                    Ok(message) => self.handle(message),
                    Err(_) => break,
                }
            }
            if !self.quit {
                self.draw(cause);
            }
        }
    }

    fn handle(&mut self, message: Msg) {
        self.data.now_ms = now_ms();
        match message {
            Msg::Input(input) => self.input(input),
            Msg::Event {
                topic,
                workspace,
                at_ms,
            } => {
                // *(step 12)* `layout apply` (and the page's "add to my
                // layouts") publish `workspaces`: the TUI follows the active
                // layout on that push, at once - one small file read.
                if topic == "workspaces" {
                    self.follow_active_layout();
                }
                self.pending
                    .extend(super::live::fetches_for(&topic, workspace));
                self.event_at = Some(self.event_at.map_or(at_ms, |seen| seen.max(at_ms)));
                self.send_fetch();
            }
            Msg::Fetched(fetched) => {
                self.in_flight = false;
                if fetched.event_at_ms.is_some() {
                    self.frame_event = fetched.event_at_ms;
                }
                fetched.apply(&mut self.data);
                if let Some(agent) = self.select.take() {
                    self.select_agent(&agent);
                }
                self.send_fetch();
            }
            Msg::Daemon(daemon) => {
                let was_up = matches!(self.data.daemon, Daemon::Up { .. });
                self.in_flight = false;
                if !matches!(daemon, Daemon::Up { .. }) {
                    self.data.workspaces.clear();
                    self.data.extra.clear();
                    self.data.previews.clear();
                    self.previews.clear();
                    self.data.panels.clear();
                    self.panels.clear();
                    if was_up {
                        self.ui.flash(
                            FlashKind::Error,
                            "the daemon stopped - S starts it again",
                            self.data.now_ms,
                        );
                    }
                }
                self.data.daemon = daemon;
            }
            Msg::Done {
                ok,
                text,
                reconnect,
            } => {
                let kind = if ok {
                    FlashKind::Done
                } else {
                    FlashKind::Error
                };
                self.ui.flash(kind, text, self.data.now_ms);
                if reconnect {
                    self.connect();
                }
            }
            Msg::Preview => {
                if let Some(pictures) = self.previews.take() {
                    self.data.previews = pictures;
                }
            }
            Msg::Panel => {
                if let Some(views) = self.panels.take() {
                    self.data.panels = views;
                }
            }
            Msg::Log(line) => {
                self.data.log.push(line);
                if self.data.log.len() > LOG_LINES {
                    let excess = self.data.log.len() - LOG_LINES;
                    self.data.log.drain(..excess);
                }
            }
            Msg::AttachOut(id, bytes) => {
                if self
                    .attached
                    .as_ref()
                    .is_some_and(|attached| attached.id == id)
                {
                    self.out.write(&bytes);
                }
            }
            Msg::AttachEnd(id, reason) => {
                if let Some(attached) = self.attached.take_if(|attached| attached.id == id) {
                    self.back(
                        &format!("back from {}: {reason}", attached.agent),
                        FlashKind::Info,
                    );
                }
            }
        }
    }

    fn select_agent(&mut self, name: &str) {
        let ws = self
            .data
            .here_up()
            .or_else(|| self.data.workspaces.first())
            .map(|ws| ws.id.clone());
        if let Some(ws) = ws {
            let effects =
                self.ui
                    .select_sel(&self.data, &self.glyphs, Sel::Agent(ws, name.to_owned()));
            self.effects(effects);
        }
    }

    fn input(&mut self, input: Input) {
        match input {
            Input::Closed => self.quit = true,
            Input::Resize(cols, rows) => {
                self.cols = cols;
                self.rows = rows;
                if let Some(attached) = &self.attached {
                    let _ = crate::client::write_frame(
                        &attached.writer,
                        &ClientFrame::Resize { cols, rows },
                    );
                } else {
                    // The whole frame again: a resized console may have
                    // moved or kept what was drawn.
                    self.last = None;
                }
            }
            Input::Bytes(bytes) => {
                if let Some(attached) = &self.attached {
                    let bytes = without_mouse(&bytes);
                    let (before, detach) = split_detach(&bytes);
                    if !before.is_empty() {
                        let _ = crate::client::write_frame(
                            &attached.writer,
                            &ClientFrame::In {
                                data: b64_encode(before),
                            },
                        );
                    }
                    if detach {
                        let _ = crate::client::write_frame(&attached.writer, &ClientFrame::Detach);
                        if let Some(attached) = self.attached.take() {
                            attached.writer.shutdown();
                            self.back(&format!("back from {}", attached.agent), FlashKind::Done);
                        }
                    }
                    return;
                }
                for event in self.parser.feed(&bytes) {
                    self.event(event);
                    if self.quit || self.attached.is_some() {
                        break;
                    }
                }
            }
        }
    }

    fn event(&mut self, event: Event) {
        let effects = match event {
            Event::Key(key) => self.ui.key(&self.data, &self.glyphs, key),
            Event::Paste(text) => {
                self.ui.paste(&text);
                Vec::new()
            }
            Event::Mouse { x, y, kind } => self.mouse(x, y, kind),
            Event::Focus => {
                // Back from another window, where `layout apply` may have
                // been run.
                self.follow_active_layout();
                Vec::new()
            }
        };
        self.effects(effects);
    }

    fn mouse(&mut self, x: u16, y: u16, kind: MouseKind) -> Vec<Effect> {
        if matches!(self.ui.mode, Mode::Help) && kind == MouseKind::Press {
            self.ui.mode = Mode::Normal;
            return Vec::new();
        }
        let Some(frame) = &self.last else {
            return Vec::new();
        };
        let pane = frame
            .areas
            .iter()
            .find(|area| area.rect.contains(x, y))
            .map(|area| area.pane);
        match kind {
            MouseKind::WheelUp | MouseKind::WheelDown => {
                let delta = if kind == MouseKind::WheelUp { -3 } else { 3 };
                match pane {
                    Some(pane) if matches!(self.ui.mode, Mode::Normal) => {
                        self.ui.scroll_pane(&self.data, &self.glyphs, pane, delta)
                    }
                    _ => Vec::new(),
                }
            }
            MouseKind::Press => {
                let hit = frame
                    .hits
                    .iter()
                    .rev()
                    .find(|hit| hit.y == y && x >= hit.x0 && x < hit.x1)
                    .map(|hit| hit.action.clone());
                match hit {
                    Some(act) => self.ui.act(&self.data, &self.glyphs, act),
                    None => {
                        let Some(pane) = pane.filter(|_| matches!(self.ui.mode, Mode::Normal))
                        else {
                            return Vec::new();
                        };
                        self.ui.focus = pane;
                        // A box bound to one agent selects it.
                        let panel = self.ui.panel_of(pane).map(|(_, panel)| panel.clone());
                        let sel = panel
                            .filter(|panel| panel.panel == "terminal")
                            .and_then(|panel| {
                                view::terminal_target(&self.data, &self.ui, &panel, &self.glyphs)
                            })
                            .map(|(ws, agent)| Sel::Agent(ws.id.clone(), agent.name.clone()));
                        match sel {
                            Some(sel) => self.ui.select_sel(&self.data, &self.glyphs, sel),
                            None => Vec::new(),
                        }
                    }
                }
            }
        }
    }

    fn effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Quit => self.quit = true,
                Effect::Job(job) => {
                    let working = working_on(&job);
                    if !working.is_empty() {
                        self.ui.flash(FlashKind::Info, working, self.data.now_ms);
                    }
                    let _ = self.worker.send(Work::Job(job));
                }
                Effect::Attach { dir, agent } => self.attach(&dir, &agent),
                Effect::NextLayout => {
                    let (all, _) = crate::layout::all(&self.config_dir, self.workspace.as_deref());
                    if all.is_empty() {
                        continue;
                    }
                    let at = all
                        .iter()
                        .position(|found| found.layout.id == self.ui.layout.id)
                        .map_or(0, |index| (index + 1) % all.len());
                    let next = all[at].layout.clone();
                    self.ui.flash(
                        FlashKind::Info,
                        format!("layout {} - {}", next.id, next.name),
                        self.data.now_ms,
                    );
                    self.ui.layout_ids = all.iter().map(|found| found.layout.id.clone()).collect();
                    self.ui.set_layout(next);
                }
            }
        }
    }

    /// Switches to the active layout if `layout apply` changed it since it
    /// was last read. *(step 12)* Asked on the `workspaces` push that
    /// `layout apply` makes the daemon publish, and still on wakes that
    /// happen anyway - the minute's clock, the window getting the focus back
    /// (an apply with no daemon running) - never on a timer of its own.
    fn follow_active_layout(&mut self) {
        // One small file read; the layouts are read only when it changed.
        let id = crate::layout::active_id(&self.config_dir).unwrap_or_default();
        if id == self.active_seen {
            return;
        }
        self.active_seen = id;
        let found = crate::layout::active(&self.config_dir, self.workspace.as_deref()).layout;
        if found.id == self.ui.layout.id {
            return;
        }
        self.ui.flash(
            FlashKind::Info,
            format!("layout {} - {} (applied elsewhere)", found.id, found.name),
            now_ms(),
        );
        self.ui.layout_ids = crate::layout::all(&self.config_dir, self.workspace.as_deref())
            .0
            .into_iter()
            .map(|found| found.layout.id)
            .collect();
        self.ui.set_layout(found);
    }

    fn attach(&mut self, dir: &str, agent: &str) {
        self.out.write(LEAVE.as_bytes());
        sys::mark_entered(false);
        self.out.write(
            format!("[{APP}] attached to {agent}; Ctrl-] comes back to the TUI\r\n").as_bytes(),
        );
        let (cols, rows) = sys::size().unwrap_or((self.cols, self.rows));
        let stream = Client::connect(&self.endpoint, None)
            .and_then(|client| client.attach(Some(dir.to_owned()), agent, cols, rows));
        let mut stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                self.back(
                    &format!("cannot attach to {agent}: {error}"),
                    FlashKind::Error,
                );
                return;
            }
        };
        self.attach_seq += 1;
        let id = self.attach_seq;
        let writer = stream.writer();
        let tx = self.tx.clone();
        let name = agent.to_owned();
        std::thread::Builder::new()
            .name("tui-attach".to_owned())
            .spawn(move || {
                let reason = loop {
                    match stream.next_frame() {
                        Ok(Some(ServerFrame::Out { data })) => {
                            if let Some(bytes) = b64_decode(&data)
                                && tx.send(Msg::AttachOut(id, bytes)).is_err()
                            {
                                return;
                            }
                        }
                        Ok(Some(ServerFrame::Exit { .. })) => break format!("{name} exited"),
                        Ok(Some(ServerFrame::End { reason })) => break reason,
                        Ok(Some(_)) => {}
                        Ok(None) | Err(_) => break "the daemon closed the connection".to_owned(),
                    }
                };
                let _ = tx.send(Msg::AttachEnd(id, reason));
            })
            .ok();
        self.attached = Some(Attached {
            id,
            writer,
            agent: agent.to_owned(),
        });
    }

    /// Back to the TUI from an attach.
    fn back(&mut self, text: &str, kind: FlashKind) {
        self.out.write(ENTER.as_bytes());
        sys::mark_entered(true);
        self.last = None;
        self.ui.flash(kind, text, now_ms());
        // The agent was resized to the whole terminal: ask for its picture
        // again (the preview restarts with the new size).
        self.previews.clear();
        self.pending.insert(Fetch::Agents);
        self.send_fetch();
    }

    fn draw(&mut self, cause: &str) {
        if self.attached.is_some() {
            return;
        }
        self.data.now_ms = now_ms();
        let frame = view::render(
            &self.data,
            &mut self.ui,
            self.cols,
            self.rows,
            &self.glyphs,
            self.color,
        );
        let bytes =
            super::diff::paint(self.last.as_ref(), &frame, self.cols, self.rows, self.color);
        if !bytes.is_empty() {
            self.out.write(bytes.as_bytes());
            let event = self
                .frame_event
                .take()
                .map(|at| format!(" {at}"))
                .unwrap_or_default();
            let end = self.out.written;
            self.out.stat(&format!(
                "frame {} {} {cause} {end}{event}",
                now_ms(),
                bytes.len()
            ));
        } else if cause == "fetched" {
            self.frame_event = None;
        }
        // The screens on show get a preview stream; the rest do not.
        let mut wanted = Vec::new();
        for area in &frame.areas {
            if let Some((_, panel)) = self.ui.panel_of(area.pane)
                && panel.panel == "terminal"
                && let Some((ws, agent)) =
                    view::terminal_target(&self.data, &self.ui, &panel.clone(), &self.glyphs)
                && agent.running
            {
                wanted.push((ws.id.clone(), ws.dir.clone(), agent.name.clone()));
            }
        }
        if matches!(self.data.daemon, Daemon::Up { .. }) {
            self.previews.want(&wanted);
        }
        // *(step 6, mods)* So do the mod panels: looked at while drawn.
        let mut panels = Vec::new();
        for area in &frame.areas {
            if let Some((_, panel)) = self.ui.panel_of(area.pane)
                && panel.mod_panel().is_some()
            {
                let ws = self.ui.ws(&self.data);
                panels.push((
                    ws.map(|ws| ws.id.clone()).unwrap_or_default(),
                    ws.map(|ws| ws.dir.clone()).unwrap_or_default(),
                    panel.panel.clone(),
                    super::mods::panel_cells(area.rect.w, area.rect.h),
                ));
            }
        }
        if matches!(self.data.daemon, Daemon::Up { .. }) {
            self.panels.want(&panels);
        }
        self.last = Some(frame);
    }
}

fn cause(message: &Msg) -> &'static str {
    match message {
        Msg::Input(_) => "input",
        Msg::Event { .. } => "event",
        Msg::Daemon(_) => "daemon",
        Msg::Fetched(_) => "fetched",
        Msg::Done { .. } => "done",
        Msg::Preview => "preview",
        Msg::Panel => "panel",
        Msg::Log(_) => "log",
        Msg::AttachOut(..) | Msg::AttachEnd(..) => "attach",
    }
}

/// The flash while an action is on its way.
fn working_on(job: &Job) -> String {
    match job {
        Job::Up { .. } => "starting the team…".to_owned(),
        Job::Down { .. } => "stopping the team…".to_owned(),
        Job::AgentStop { agent, .. } => format!("stopping {agent}…"),
        Job::AgentStart { agent, .. } => format!("starting {agent}…"),
        Job::AgentRm { agent, .. } => format!("removing {agent}…"),
        Job::Send { to, .. } => format!("sending to {to}…"),
        Job::RunStart { workflow, .. } => format!("starting a {workflow} run…"),
        Job::RunStop { run, .. } => format!("stopping {run}…"),
        Job::BoardAppend { .. } => "appending to the board…".to_owned(),
        Job::StartDaemon => "starting the daemon…".to_owned(),
        Job::StopDaemon => "stopping the daemon…".to_owned(),
        Job::Init { .. } => "writing pondlet.toml…".to_owned(),
        Job::Seen { .. } => String::new(),
        Job::ModRun { mod_id, action, .. } => format!("running {mod_id}/{action}…"),
        Job::ModRefresh { .. } => String::new(),
    }
}
