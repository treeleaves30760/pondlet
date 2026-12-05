//! The TUI's connections to the daemon, each on a thread of its own, all
//! reporting to the loop through one channel ([`Msg`]):
//!
//! - **events**: `subscribe` to `agents`, `workspaces`, `board`, `reports`
//!   and `runs`. Nothing is polled: an event says "refetch", and the loop
//!   asks the worker for exactly that topic of that workspace.
//! - **worker**: one connection for requests - fetches, and the actions the
//!   keys ask for - in order, so the screen never waits on the daemon.
//! - **log**: `follow-log`, pushed line by line.
//! - **previews**: one `preview` stream per agent whose screen is on show,
//!   interpreted by [`pondlet_term::screen::Screen`]; only the newest
//!   picture is kept, and the loop is told once per change it has not drawn.
//!
//! No process is started here except the daemon, through
//! [`crate::serve::spawn_daemon`], when the person presses `S`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use pondlet_core::board::BoardMode;
use pondlet_term::screen::Screen;
use serde_json::Value;

use crate::client::{Client, ClientError};
use crate::endpoint::{Conn, Endpoint};
use crate::protocol::{
    AgentData, BoardData, DownData, LsData, ReportsData, Request, RunLogData, RunView, SendData,
    ServerFrame, UpData,
};
use crate::util::b64_decode;

use super::model::{Daemon, Job, Preview};

/// Everything the loop is told.
pub enum Msg {
    Input(crate::term::Input),
    /// A pushed event: refetch `topic` (of `workspace`).
    Event {
        topic: String,
        workspace: Option<String>,
        at_ms: u64,
    },
    /// The events stream could not start or ended.
    Daemon(Daemon),
    Fetched(Box<Fetched>),
    /// An action finished: what to flash.
    Done {
        ok: bool,
        text: String,
        /// The daemon was started: connect the streams again.
        reconnect: bool,
    },
    /// A preview has a new picture.
    Preview,
    /// *(step 6, mods)* A mod panel on show has new output or state.
    Panel,
    Log(String),
    /// Attached: output from the agent's terminal.
    AttachOut(u64, Vec<u8>),
    /// Attached: the stream ended, and why.
    AttachEnd(u64, String),
}

/// What to fetch.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fetch {
    /// Every workspace and its agents.
    Agents,
    /// One workspace's run and run log.
    Runs(String),
    Reports(String),
    Board(String),
    /// *(step 6, mods)* Every workspace's installed mods (after a
    /// `workspaces` event: `mod-reload` publishes one).
    Mods,
    /// Everything about every workspace (at start, after a reconnect).
    All,
}

/// What a pushed event asks the TUI to fetch again.
pub fn fetches_for(topic: &str, workspace: Option<String>) -> Vec<Fetch> {
    match (topic, workspace) {
        ("agents", _) => vec![Fetch::Agents],
        // A team came up or went down, or *(step 6, mods)* a mod was
        // installed, updated, removed or had its events switched.
        ("workspaces", _) => vec![Fetch::Agents, Fetch::Mods],
        ("board", Some(ws)) => vec![Fetch::Board(ws)],
        ("reports", Some(ws)) => vec![Fetch::Reports(ws)],
        ("runs", Some(ws)) => vec![Fetch::Runs(ws)],
        _ => vec![Fetch::All],
    }
}

/// A run and its log as trail lines: (ms, kind, text).
pub type RunPart = (Option<RunView>, Vec<(u64, String, String)>);

#[derive(Debug, Default)]
pub struct Fetched {
    pub daemon: Option<Daemon>,
    pub workspaces: Option<Vec<crate::protocol::WorkspaceView>>,
    /// Per workspace id: the parts fetched.
    pub runs: BTreeMap<String, RunPart>,
    pub reports: BTreeMap<String, Vec<crate::protocol::ReportView>>,
    pub boards: BTreeMap<String, Option<BoardData>>,
    /// From the team files: (workflows, channels).
    pub team: BTreeMap<String, (Vec<String>, Vec<String>)>,
    /// *(step 6, mods)* Per workspace id: its installed mods.
    pub mods: BTreeMap<String, Vec<crate::mods::wire::ModView>>,
    /// When the oldest event this answers arrived (for the latency stats).
    pub event_at_ms: Option<u64>,
}

impl Fetched {
    /// Applies what was fetched to the data.
    pub fn apply(self, data: &mut super::model::Data) {
        if let Some(daemon) = self.daemon {
            data.daemon = daemon;
        }
        if let Some(workspaces) = self.workspaces {
            let ids: BTreeSet<String> = workspaces.iter().map(|ws| ws.id.clone()).collect();
            data.extra.retain(|id, _| ids.contains(id));
            data.previews.retain(|(ws, _), _| ids.contains(ws));
            data.workspaces = workspaces;
        }
        for (id, (run, trail)) in self.runs {
            let extra = data.extra.entry(id).or_default();
            extra.run = run;
            extra.trail = trail;
        }
        for (id, reports) in self.reports {
            data.extra.entry(id).or_default().reports = reports;
        }
        for (id, board) in self.boards {
            data.extra.entry(id).or_default().board = board;
        }
        for (id, (workflows, channels)) in self.team {
            let extra = data.extra.entry(id).or_default();
            extra.workflows = workflows;
            extra.channels = channels;
        }
        for (id, mods) in self.mods {
            data.extra.entry(id).or_default().mods = mods;
        }
    }
}

/// The workflows and channels of the team file in `dir`.
pub fn team_names(dir: &str) -> (Vec<String>, Vec<String>) {
    let dir = Path::new(dir);
    let file = dir.join(pondlet_core::team_file_name());
    let Ok(text) = std::fs::read_to_string(&file) else {
        return (Vec::new(), Vec::new());
    };
    match pondlet_core::Team::parse(&text, &file, dir) {
        Ok(loaded) => (
            loaded
                .team
                .workflows
                .iter()
                .map(|workflow| workflow.name.clone())
                .collect(),
            loaded
                .team
                .channels
                .iter()
                .map(|channel| channel.name.clone())
                .collect(),
        ),
        Err(_) => (Vec::new(), Vec::new()),
    }
}

/// Fetches `what` over `client`. A failure of the connection itself is
/// the daemon going away.
pub fn fetch(client: &mut Client, what: &[Fetch]) -> Result<Fetched, ClientError> {
    let mut out = Fetched::default();
    let all = what.contains(&Fetch::All);
    let mut workspaces = None;
    if all || what.contains(&Fetch::Agents) {
        let data: LsData = client.call(&Request::Ls {
            dir: None,
            all: true,
        })?;
        for ws in &data.workspaces {
            out.team.insert(ws.id.clone(), team_names(&ws.dir));
        }
        workspaces = Some(data.workspaces);
    }
    // Which workspaces the per-workspace fetches are for, with their dirs.
    let dirs: BTreeMap<String, String> = match &workspaces {
        Some(list) => list
            .iter()
            .map(|ws| (ws.id.clone(), ws.dir.clone()))
            .collect(),
        None => {
            let data: LsData = client.call(&Request::Ls {
                dir: None,
                all: true,
            })?;
            data.workspaces
                .iter()
                .map(|ws| (ws.id.clone(), ws.dir.clone()))
                .collect()
        }
    };
    let wanted = |kind: fn(String) -> Fetch| -> Vec<String> {
        dirs.keys()
            .filter(|id| all || what.contains(&kind((*id).clone())))
            .cloned()
            .collect()
    };
    for id in wanted(Fetch::Runs) {
        let dir = Some(dirs[&id].clone());
        match client.call::<RunLogData>(&Request::RunLog { dir, run: None }) {
            Ok(log) => {
                let trail = log
                    .records
                    .iter()
                    .map(crate::topology::trail_line)
                    .collect();
                out.runs.insert(id, (Some(log.run), trail));
            }
            Err(ClientError::Daemon(_)) => {
                out.runs.insert(id, (None, Vec::new()));
            }
            Err(error) => return Err(error),
        }
    }
    for id in wanted(Fetch::Reports) {
        let dir = Some(dirs[&id].clone());
        match client.call::<ReportsData>(&Request::Reports { dir, agent: None }) {
            Ok(reports) => {
                out.reports.insert(id, reports.reports);
            }
            Err(ClientError::Daemon(_)) => {
                out.reports.insert(id, Vec::new());
            }
            Err(error) => return Err(error),
        }
    }
    // *(step 6, mods)* The installed mods change only with `mod install` and
    // the like, which publish a `workspaces` event; and at start, after a
    // reconnect.
    if all || what.contains(&Fetch::Mods) {
        for (id, dir) in &dirs {
            out.mods
                .insert(id.clone(), super::mods::fetch_mods(client, dir));
        }
    }
    for id in wanted(Fetch::Board) {
        let dir = Some(dirs[&id].clone());
        match client.call::<BoardData>(&Request::BoardShow { dir }) {
            Ok(board) => {
                out.boards.insert(id, Some(board));
            }
            Err(ClientError::Daemon(_)) => {
                out.boards.insert(id, None);
            }
            Err(error) => return Err(error),
        }
    }
    out.workspaces = workspaces;
    out.daemon = Some(Daemon::Up {
        pid: client.server_pid,
        version: client.server_version.clone(),
    });
    Ok(out)
}

/// Work for the worker.
pub enum Work {
    Fetch(Vec<Fetch>, Option<u64>),
    Job(Job),
}

/// Starts the worker; work goes in on the returned sender.
pub fn worker(endpoint: Endpoint, config_dir: PathBuf, tx: Sender<Msg>) -> Sender<Work> {
    let (work_tx, work_rx) = std::sync::mpsc::channel::<Work>();
    std::thread::Builder::new()
        .name("tui-worker".to_owned())
        .spawn(move || worker_loop(&endpoint, &config_dir, &tx, &work_rx))
        .ok();
    work_tx
}

fn worker_loop(endpoint: &Endpoint, config_dir: &Path, tx: &Sender<Msg>, work: &Receiver<Work>) {
    let mut client: Option<Client> = None;
    while let Ok(item) = work.recv() {
        // Connect when needed; a failure says the daemon is not there.
        if client.is_none() && !matches!(item, Work::Job(Job::StartDaemon | Job::Init { .. })) {
            match Client::connect(endpoint, None) {
                Ok(connected) => client = Some(connected),
                Err(ClientError::NotRunning) => {
                    let _ = tx.send(Msg::Daemon(Daemon::NotRunning));
                    if let Work::Job(job) = &item
                        && !matches!(job, Job::Seen { .. })
                    {
                        let _ = tx.send(Msg::Done {
                            ok: false,
                            text: "the daemon is not running - S starts it".to_owned(),
                            reconnect: false,
                        });
                    }
                    continue;
                }
                Err(error) => {
                    let _ = tx.send(Msg::Daemon(Daemon::Lost(error.to_string())));
                    continue;
                }
            }
        }
        match item {
            Work::Fetch(what, event_at_ms) => {
                let Some(connected) = client.as_mut() else {
                    continue;
                };
                match fetch(connected, &what) {
                    Ok(mut fetched) => {
                        fetched.event_at_ms = event_at_ms;
                        let _ = tx.send(Msg::Fetched(Box::new(fetched)));
                    }
                    Err(ClientError::Daemon(_)) => {}
                    Err(error) => {
                        client = None;
                        let _ = tx.send(Msg::Daemon(lost(&error)));
                    }
                }
            }
            Work::Job(job) => {
                let (ok, text, reconnect) = run_job(&mut client, config_dir, job);
                if text.is_empty() {
                    continue;
                }
                let _ = tx.send(Msg::Done {
                    ok,
                    text,
                    reconnect,
                });
            }
        }
    }
}

fn lost(error: &ClientError) -> Daemon {
    match error {
        ClientError::NotRunning => Daemon::NotRunning,
        other => Daemon::Lost(other.to_string()),
    }
}

/// Carries out one action: (it worked, what to say, reconnect).
fn run_job(client: &mut Option<Client>, config_dir: &Path, job: Job) -> (bool, String, bool) {
    let failed = |error: ClientError| (false, describe(&error), false);
    match job {
        Job::StartDaemon => match crate::serve::spawn_daemon(config_dir, true) {
            Ok(crate::serve::Started::Ready { pid, .. }) => {
                *client = None;
                (true, format!("the daemon started (pid {pid})"), true)
            }
            Ok(crate::serve::Started::Exists) => {
                *client = None;
                (true, "the daemon is running".to_owned(), true)
            }
            Err(error) => (false, error.body.message, false),
        },
        Job::Init { dir } => init(&dir),
        job => {
            let Some(connected) = client.as_mut() else {
                return (false, "not connected to the daemon".to_owned(), false);
            };
            let result = request_job(connected, job);
            if let Err(ClientError::Io(_)) = &result {
                *client = None;
            }
            match result {
                Ok(text) => (true, text, false),
                Err(error) => failed(error),
            }
        }
    }
}

fn describe(error: &ClientError) -> String {
    match error {
        ClientError::Daemon(body) => match &body.hint {
            Some(hint) => format!("{} ({hint})", body.message),
            None => body.message.clone(),
        },
        other => other.to_string(),
    }
}

fn request_job(client: &mut Client, job: Job) -> Result<String, ClientError> {
    Ok(match job {
        Job::Up { dir } => {
            let data: UpData = client.call(&Request::Up { dir })?;
            let mut parts = Vec::new();
            if !data.started.is_empty() {
                parts.push(format!("started {}", data.started.join(", ")));
            }
            if !data.not_started.is_empty() {
                parts.push(format!(
                    "not started: {}",
                    data.not_started
                        .iter()
                        .map(|skipped| format!("{} ({})", skipped.agent, skipped.reason))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if parts.is_empty() {
                format!("{} is up; nothing to start", data.workspace.name)
            } else {
                parts.join("; ")
            }
        }
        Job::Down { dir } => {
            let data: DownData = client.call(&Request::Down { dir })?;
            if data.stopped.is_empty() {
                "nothing was running".to_owned()
            } else {
                format!("stopped {}", data.stopped.join(", "))
            }
        }
        Job::AgentStop { dir, agent } => {
            let data: AgentData = client.call(&Request::AgentStop {
                dir: Some(dir),
                name: agent,
            })?;
            format!("{} {}", data.done, data.agent.name)
        }
        Job::AgentStart { dir, agent } => {
            let data: AgentData = client.call(&Request::AgentStart {
                dir: Some(dir),
                name: agent,
            })?;
            format!("{} {}", data.done, data.agent.name)
        }
        Job::AgentRm { dir, agent } => {
            let data: AgentData = client.call(&Request::AgentRm {
                dir: Some(dir),
                name: agent,
            })?;
            format!("{} {}", data.done, data.agent.name)
        }
        Job::Send { dir, to, text } => {
            let data: SendData = client.call(&Request::Send {
                dir: Some(dir),
                agent: to,
                text,
            })?;
            if data.agent.starts_with('#') {
                format!(
                    "sent to {}: {} listener(s){}",
                    data.agent,
                    data.recipients.len(),
                    data.finished_run
                        .map(|run| format!("; it finished {run}"))
                        .unwrap_or_default()
                )
            } else {
                format!(
                    "message #{} is in {}'s inbox ({})",
                    data.id, data.agent, data.status
                )
            }
        }
        Job::RunStart {
            dir,
            workflow,
            task,
        } => {
            let run: RunView = client.call(&Request::RunStart {
                dir: Some(dir),
                workflow,
                task,
            })?;
            format!("started {}; the task is posted at {}", run.id, run.enter)
        }
        Job::RunStop { dir, run } => {
            let run: RunView = client.call(&Request::RunStop {
                dir: Some(dir),
                run: Some(run),
                reason: None,
            })?;
            format!("stopped {}; the agents stay, idle", run.id)
        }
        Job::BoardAppend { dir, text } => {
            let _: BoardData = client.call(&Request::BoardWrite {
                dir: Some(dir),
                mode: BoardMode::Append,
                markdown: text,
            })?;
            "appended to the board".to_owned()
        }
        Job::Seen { dir, agent } => {
            let _: Value = client
                .request(&Request::Status {
                    dir: Some(dir),
                    agent: Some(agent),
                    seen: true,
                })?
                .data;
            String::new()
        }
        Job::StopDaemon => {
            let _ = client.request(&Request::Stop)?;
            "the daemon is stopping; every agent with it".to_owned()
        }
        Job::ModRun {
            dir,
            mod_id,
            action,
            agent,
        } => {
            let data: crate::mods::wire::ModRunData = client.call(&Request::ModRun {
                dir,
                mod_id,
                action,
                agent,
                run: None,
            })?;
            let (ok, text) = super::mods::ran_text(&data);
            if !ok {
                return Err(ClientError::Daemon(crate::protocol::ErrorBody::new(
                    crate::protocol::code::FAILED,
                    text,
                )));
            }
            text
        }
        Job::ModRefresh { dir, mod_id, panel } => {
            let _ = client.request(&Request::ModRefresh {
                dir,
                mod_id,
                panel: panel.clone(),
            })?;
            String::new()
        }
        Job::StartDaemon | Job::Init { .. } => String::new(),
    })
}

/// Writes a starter team file, as `init` does; never over one.
fn init(dir: &str) -> (bool, String, bool) {
    let dir_path = Path::new(dir);
    let file = dir_path.join(pondlet_core::team_file_name());
    if file.exists() {
        return (false, format!("{} already exists", file.display()), false);
    }
    let name = pondlet_core::store::default_name(dir);
    let name = name.replace(['\\', '"'], "");
    let text = crate::app::starter(&name);
    if pondlet_core::Team::parse(&text, &file, dir_path).is_err() {
        return (
            false,
            "the starter team file did not validate".to_owned(),
            false,
        );
    }
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .and_then(|mut created| std::io::Write::write_all(&mut created, text.as_bytes()));
    match written {
        Ok(()) => (
            true,
            format!(
                "wrote {}: edit the agents' run lines, then u starts the team",
                file.display()
            ),
            false,
        ),
        Err(error) => (false, format!("{}: {error}", file.display()), false),
    }
}

/// Starts the events stream.
pub fn events(endpoint: Endpoint, tx: Sender<Msg>) {
    std::thread::Builder::new()
        .name("tui-events".to_owned())
        .spawn(move || {
            let client = match Client::connect(&endpoint, None) {
                Ok(client) => client,
                Err(error) => {
                    let _ = tx.send(Msg::Daemon(lost(&error)));
                    return;
                }
            };
            let mut stream =
                match client.subscribe(&["agents", "workspaces", "board", "reports", "runs"]) {
                    Ok(stream) => stream,
                    Err(error) => {
                        let _ = tx.send(Msg::Daemon(lost(&error)));
                        return;
                    }
                };
            loop {
                match stream.next_frame() {
                    Ok(Some(ServerFrame::Event { topic, workspace })) => {
                        let message = Msg::Event {
                            topic,
                            workspace,
                            at_ms: pondlet_core::now_ms(),
                        };
                        if tx.send(message).is_err() {
                            return;
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => {
                        let _ = tx.send(Msg::Daemon(Daemon::Lost("the daemon stopped".to_owned())));
                        return;
                    }
                }
            }
        })
        .ok();
}

/// Starts following the daemon's log.
pub fn follow_log(endpoint: Endpoint, tx: Sender<Msg>) {
    std::thread::Builder::new()
        .name("tui-log".to_owned())
        .spawn(move || {
            let Ok(client) = Client::connect(&endpoint, None) else {
                return;
            };
            let Ok(mut stream) = client.follow_log() else {
                return;
            };
            while let Ok(Some(frame)) = stream.next_frame() {
                if let ServerFrame::Log { line } = frame
                    && tx.send(Msg::Log(line)).is_err()
                {
                    return;
                }
            }
        })
        .ok();
}

/// The previews on show: one stream per (workspace id, agent).
pub struct Previews {
    endpoint: Endpoint,
    tx: Sender<Msg>,
    /// The newest pictures, shared with the stream threads.
    pub pictures: Arc<Mutex<BTreeMap<(String, String), Preview>>>,
    /// Set by a stream when it has a picture the loop has not taken.
    pending: Arc<AtomicBool>,
    streams: BTreeMap<(String, String), Conn>,
}

impl Previews {
    pub fn new(endpoint: Endpoint, tx: Sender<Msg>) -> Self {
        Self {
            endpoint,
            tx,
            pictures: Arc::new(Mutex::new(BTreeMap::new())),
            pending: Arc::new(AtomicBool::new(false)),
            streams: BTreeMap::new(),
        }
    }

    /// Keeps exactly the streams for `wanted`: (workspace id, its dir,
    /// agent).
    pub fn want(&mut self, wanted: &[(String, String, String)]) {
        let keys: BTreeSet<(String, String)> = wanted
            .iter()
            .map(|(ws, _, agent)| (ws.clone(), agent.clone()))
            .collect();
        let gone: Vec<(String, String)> = self
            .streams
            .keys()
            .filter(|key| !keys.contains(*key))
            .cloned()
            .collect();
        for key in gone {
            if let Some(conn) = self.streams.remove(&key) {
                conn.shutdown();
            }
            self.pictures
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&key);
        }
        for (ws, dir, agent) in wanted {
            let key = (ws.clone(), agent.clone());
            if self.streams.contains_key(&key) {
                continue;
            }
            if let Some(conn) = self.start(key.clone(), dir.clone()) {
                self.streams.insert(key, conn);
            }
        }
    }

    /// Ends every stream (the daemon went away, or the TUI is leaving).
    pub fn clear(&mut self) {
        self.want(&[]);
    }

    /// Takes the pictures if one changed since the last take.
    pub fn take(&self) -> Option<BTreeMap<(String, String), Preview>> {
        if !self.pending.swap(false, Ordering::SeqCst) {
            return None;
        }
        Some(
            self.pictures
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
    }

    fn start(&self, key: (String, String), dir: String) -> Option<Conn> {
        let client = Client::connect(&self.endpoint, None).ok()?;
        let (mut stream, reply) = client.preview(Some(dir), &key.1).ok()?;
        let cols = reply.data["cols"].as_u64().unwrap_or(120) as u16;
        let rows = reply.data["rows"].as_u64().unwrap_or(32) as u16;
        let conn = stream.writer();
        let pictures = Arc::clone(&self.pictures);
        let pending = Arc::clone(&self.pending);
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("tui-preview".to_owned())
            .spawn(move || {
                let mut screen = Screen::new(cols, rows);
                let (mut cols, mut rows) = (cols, rows);
                let publish = |screen: &Screen, cols: u16, rows: u16, note: Option<String>| {
                    let picture = Preview {
                        cols,
                        rows,
                        lines: screen.lines(usize::from(rows)),
                        note,
                    };
                    pictures
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(key.clone(), picture);
                    if !pending.swap(true, Ordering::SeqCst) {
                        let _ = tx.send(Msg::Preview);
                    }
                };
                publish(&screen, cols, rows, None);
                loop {
                    match stream.next_frame() {
                        Ok(Some(ServerFrame::Out { data })) => {
                            if let Some(bytes) = b64_decode(&data) {
                                screen.feed(&bytes);
                                publish(&screen, cols, rows, None);
                            }
                        }
                        Ok(Some(ServerFrame::Resized {
                            cols: new_cols,
                            rows: new_rows,
                        })) => {
                            cols = new_cols;
                            rows = new_rows;
                            screen = Screen::new(cols, rows);
                        }
                        Ok(Some(ServerFrame::Exit { .. })) => {
                            publish(&screen, cols, rows, Some("(its terminal ended)".to_owned()));
                            return;
                        }
                        Ok(Some(ServerFrame::End { reason })) => {
                            publish(&screen, cols, rows, Some(format!("({reason})")));
                            return;
                        }
                        Ok(Some(_)) => {}
                        Ok(None) | Err(_) => return,
                    }
                }
            })
            .ok()?;
        Some(conn)
    }
}

/// An agent's screen as plain lines, from `peek` (the snapshot's preview).
pub fn peek_lines(client: &mut Client, dir: &str, agent: &str) -> Option<Preview> {
    let data: crate::protocol::PeekData = client
        .call(&Request::Peek {
            dir: Some(dir.to_owned()),
            agent: agent.to_owned(),
            lines: None,
        })
        .ok()?;
    Some(Preview {
        cols: data.cols,
        rows: data.rows,
        lines: data.lines,
        note: None,
    })
}
