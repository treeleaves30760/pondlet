//! One open page: its WebSocket, carrying the IPC protocol.
//!
//! # Frames
//!
//! The page speaks first with the IPC hello (`{"t":"hello","protocol":1,
//! "client":…,"secret":…}`, no token: the page is the user) and is answered
//! with the daemon's. *(review)* `secret` is the one its session was given
//! at sign-in; a hello without it, or with another, is refused and the
//! socket closed - the cookie that opened the socket is not enough, since
//! a browser sends it to every port of the host. A socket that says no
//! hello within [`HELLO_WAIT`] is let go. Then every message is an IPC
//! request frame, answered by a
//! `reply` with its `id`, in order. Three requests open a stream on the
//! socket instead of turning it into one: `subscribe`, `follow-log` and
//! `screen`. Their frames (`event`, `log`, `screen`, `exit`, `end`) carry
//! `"s"`: the id of the request that opened them. `{"t":"cancel","s":N}`
//! ends one (*(review)* a request whose id is an open stream's is refused,
//! `invalid`: the stream is not replaced, nor left running unseen);
//! *(step 12)* `{"t":"resize","s":N,"cols","rows"}` says the size
//! a watched mod panel is shown at. `attach` and `preview` are refused
//! (`unsupported`): the page watches a terminal with `screen` and types with
//! `send-raw`. *(step 12)* `mod-run` is answered when its command ends, on a
//! thread of its own (at most [`MAX_ACTIONS`] per page), so its reply may
//! come after replies to later requests.
//!
//! # Never slowing the daemon
//!
//! Nothing that produces a frame ever writes to the socket: it puts the
//! frame in the page's [`Outbox`] and returns. One writer thread per page
//! writes, with a write timeout ([`WRITE_TIMEOUT`]): a page that stops
//! reading is let go when a write blocks that long, and blocks only its own
//! writer. The outbox is bounded ([`MAX_QUEUED`]): a page that falls that far
//! behind is closed with 1008, and reconnects and refetches - it is sent the
//! current state, never the backlog. Events wait as a set (a second `agents`
//! while one is queued is the same frame), and a terminal's rows are not
//! queued at all: the writer composes a screen frame from the latest screen
//! when it is ready to send one, at most one per stream per
//! [`screen::FRAME_INTERVAL`].

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::BufReader;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use pondlet_core::APP;
use pondlet_core::bus::{Closer, Topic};
use serde_json::{Value, json};

use super::screen::{self, Ended, ScreenModel};
use super::ws::{self, Message, WsError};
use super::{PageConn, Shared, Unbound, lock};
use crate::protocol::{ErrorBody, PROTOCOL, Request, ScopeInfo, ServerFrame, code};

/// How long one write to a page may block before the page is let go.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// *(review)* How long an opened socket may take to say its hello.
pub const HELLO_WAIT: Duration = Duration::from_secs(10);

/// How many of the log's last lines a page's `follow-log` begins with (the
/// TUI's log panel reads as many).
pub const LOG_TAIL: usize = 200;
/// The most bytes queued for one page before it counts as fallen behind.
pub const MAX_QUEUED: usize = 4 * 1024 * 1024;
/// The most frames queued for one page.
const MAX_ITEMS: usize = 4096;

enum Item {
    /// A text frame, ready.
    Text(String),
    /// A control frame, encoded.
    Raw(Vec<u8>),
    /// An event, kept as its parts so a repeat is one frame.
    Event(u64, Value),
}

struct Slot {
    model: Arc<Mutex<ScreenModel>>,
    dirty: bool,
    last: Option<Instant>,
    /// The frame that ends the stream, sent after its last screen.
    ended: Option<String>,
}

#[derive(Default)]
struct OutState {
    queue: VecDeque<Item>,
    bytes: usize,
    screens: BTreeMap<u64, Slot>,
    close: Option<(u16, String)>,
    done: bool,
}

/// What is waiting to be written to one page.
#[derive(Default)]
pub struct Outbox {
    state: Mutex<OutState>,
    ready: Condvar,
}

impl Outbox {
    fn push(&self, item: Item) {
        let mut state = lock(&self.state);
        if state.done || state.close.is_some() {
            return;
        }
        let size = match &item {
            Item::Text(text) => text.len(),
            Item::Raw(bytes) => bytes.len(),
            Item::Event(..) => 64,
        };
        if state.bytes + size > MAX_QUEUED || state.queue.len() >= MAX_ITEMS {
            // Fallen behind: let go of the backlog; the page reconnects and
            // is sent the current state.
            state.queue.clear();
            state.bytes = 0;
            state.close = Some((
                ws::CLOSE_POLICY,
                "this page fell behind; it reconnects for the current state".to_owned(),
            ));
            self.ready.notify_all();
            return;
        }
        if let Item::Event(stream, event) = &item
            && state
                .queue
                .iter()
                .any(|queued| matches!(queued, Item::Event(s, e) if s == stream && e == event))
        {
            return;
        }
        state.bytes += size;
        state.queue.push_back(item);
        self.ready.notify_all();
    }

    fn text(&self, text: String) {
        self.push(Item::Text(text));
    }

    fn frame(&self, frame: &ServerFrame, stream: Option<u64>) {
        self.text(tagged(frame, stream));
    }

    fn add_screen(&self, stream: u64, model: Arc<Mutex<ScreenModel>>) {
        lock(&self.state).screens.insert(
            stream,
            Slot {
                model,
                dirty: true,
                last: None,
                ended: None,
            },
        );
        self.ready.notify_all();
    }

    /// The stream's screen changed. `false`: nobody is reading it anymore.
    fn screen_changed(&self, stream: u64) -> bool {
        let mut state = lock(&self.state);
        if state.done {
            return false;
        }
        match state.screens.get_mut(&stream) {
            Some(slot) => {
                slot.dirty = true;
                self.ready.notify_all();
                true
            }
            None => false,
        }
    }

    fn screen_ended(&self, stream: u64, frame: String) {
        let mut state = lock(&self.state);
        if let Some(slot) = state.screens.get_mut(&stream) {
            slot.ended = Some(frame);
            self.ready.notify_all();
        }
    }

    fn remove_screen(&self, stream: u64) {
        lock(&self.state).screens.remove(&stream);
    }

    /// Closes the page with `code`: the writer sends the close frame after
    /// nothing else, and shuts the connection.
    pub fn close(&self, code: u16, reason: &str) {
        let mut state = lock(&self.state);
        if !state.done && state.close.is_none() {
            state.close = Some((code, reason.to_owned()));
        }
        self.ready.notify_all();
    }

    fn is_done(&self) -> bool {
        lock(&self.state).done
    }

    /// Waits up to `timeout` for the writer to finish.
    pub fn wait_done(&self, timeout: Duration) {
        let state = lock(&self.state);
        let _ = self
            .ready
            .wait_timeout_while(state, timeout, |state| !state.done);
    }

    fn finish(&self) {
        lock(&self.state).done = true;
        self.ready.notify_all();
    }

    /// The close code asked for, if any (for tests).
    #[cfg(test)]
    pub(crate) fn closing(&self) -> Option<u16> {
        lock(&self.state).close.as_ref().map(|(code, _)| *code)
    }
}

/// A server frame as JSON text, with `"s"` when it belongs to a stream.
fn tagged(frame: &ServerFrame, stream: Option<u64>) -> String {
    let mut value = serde_json::to_value(frame).unwrap_or(Value::Null);
    if let (Some(stream), Some(object)) = (stream, value.as_object_mut()) {
        object.insert("s".to_owned(), Value::from(stream));
    }
    value.to_string()
}

enum Job {
    Write(Vec<u8>),
    Close(u16, Vec<u8>),
    Stop,
}

/// The writer: the only thread that writes to the page's socket. A page
/// let go (it read nothing for [`WRITE_TIMEOUT`], or fell behind) is said
/// in the daemon's log.
fn writer(outbox: &Outbox, mut stream: TcpStream, shared: &Shared) {
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    loop {
        let job = next_job(outbox);
        let (bytes, last) = match job {
            Job::Write(bytes) => (bytes, false),
            Job::Close(code, bytes) => {
                if code == ws::CLOSE_POLICY {
                    shared.host.log(
                        "page: let a page go: it fell behind (too much waiting to be sent); it reconnects",
                    );
                }
                (bytes, true)
            }
            Job::Stop => break,
        };
        if let Err(error) = std::io::Write::write_all(&mut stream, &bytes) {
            let timed_out = matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            );
            if timed_out && !shared.stopping.load(Ordering::SeqCst) {
                shared.host.log(&format!(
                    "page: let a page go: it read nothing for {} s",
                    WRITE_TIMEOUT.as_secs()
                ));
            }
            break;
        }
        if last {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
    outbox.finish();
}

fn next_job(outbox: &Outbox) -> Job {
    let mut state = lock(&outbox.state);
    loop {
        if state.done {
            return Job::Stop;
        }
        if let Some(item) = state.queue.pop_front() {
            let bytes = match item {
                Item::Text(text) => {
                    state.bytes = state.bytes.saturating_sub(text.len());
                    ws::encode(ws::OP_TEXT, text.as_bytes())
                }
                Item::Raw(raw) => {
                    state.bytes = state.bytes.saturating_sub(raw.len());
                    raw
                }
                Item::Event(stream, mut event) => {
                    state.bytes = state.bytes.saturating_sub(64);
                    if let Some(object) = event.as_object_mut() {
                        object.insert("s".to_owned(), Value::from(stream));
                    }
                    ws::encode(ws::OP_TEXT, event.to_string().as_bytes())
                }
            };
            return Job::Write(bytes);
        }
        // Closing: what was queued before went first (a reply to `stop`).
        if let Some((code, reason)) = state.close.take() {
            return Job::Close(code, ws::close_frame(code, &reason));
        }
        // A screen frame, composed now from the latest screen.
        let now = Instant::now();
        let mut wait: Option<Duration> = None;
        let mut finished = None;
        let mut composed = None;
        for (stream, slot) in &mut state.screens {
            if !slot.dirty && slot.ended.is_none() {
                continue;
            }
            if let Some(last) = slot.last {
                let since = now.duration_since(last);
                if since < screen::FRAME_INTERVAL {
                    let left = screen::FRAME_INTERVAL - since;
                    wait = Some(wait.map_or(left, |current| current.min(left)));
                    continue;
                }
            }
            slot.dirty = false;
            let frame = slot
                .model
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .frame();
            if let Some(frame) = frame {
                slot.last = Some(now);
                composed = Some(tagged(&frame, Some(*stream)));
                break;
            }
            if let Some(end) = slot.ended.take() {
                finished = Some((*stream, end));
                break;
            }
        }
        if let Some(text) = composed {
            return Job::Write(ws::encode(ws::OP_TEXT, text.as_bytes()));
        }
        if let Some((stream, end)) = finished {
            state.screens.remove(&stream);
            return Job::Write(ws::encode(ws::OP_TEXT, end.as_bytes()));
        }
        state = match wait {
            Some(left) => {
                outbox
                    .ready
                    .wait_timeout(state, left)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0
            }
            None => outbox
                .ready
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        };
    }
}

/// A reply to request `id`, queued for the page.
fn reply_to(outbox: &Outbox, id: u64, started: Instant, result: Result<Value, ErrorBody>) {
    let took_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let frame = match result {
        Ok(data) => ServerFrame::Reply {
            id,
            ok: true,
            data,
            error: None,
            took_us,
        },
        Err(error) => ServerFrame::Reply {
            id,
            ok: false,
            data: Value::Null,
            error: Some(error),
            took_us,
        },
    };
    outbox.frame(&frame, None);
}

/// *(step 12)* The most mod actions one page runs at once. An action's
/// reply waits for its command to end (up to its timeout), so each runs on
/// a thread of its own and the page's other requests are not held behind
/// it; past this many the page is told to wait.
pub const MAX_ACTIONS: usize = 4;

/// A stream the page opened.
enum Stream {
    Events(Closer),
    Log(u64),
    Screen(Arc<AtomicBool>),
    /// *(merge, mods)* A watched mod panel: closing it ends the watch;
    /// *(step 12)* resizing it says the size the page shows it at.
    Panel(Box<dyn FnOnce() + Send>, Box<dyn Fn(u16, u16) + Send>),
}

struct Page {
    shared: Arc<Shared>,
    outbox: Arc<Outbox>,
    /// The connection's id.
    conn: u64,
    /// The live sessions its cookies named when it opened.
    sessions: Vec<String>,
    hello: bool,
    streams: HashMap<u64, Stream>,
    /// *(step 12)* Mod actions of this page running now.
    actions: Arc<AtomicUsize>,
}

/// Serves one page's WebSocket until it closes. `sessions`: the live
/// sessions its cookies named; its hello must say one's secret.
pub(super) fn serve(shared: &Arc<Shared>, stream: TcpStream, id: u64, sessions: Vec<String>) {
    let outbox = Arc::new(Outbox::default());
    lock(&shared.clients).insert(
        id,
        PageConn {
            outbox: Arc::clone(&outbox),
            session: None,
        },
    );
    if let Ok(write_half) = stream.try_clone() {
        let writing = Arc::clone(&outbox);
        let sharing = Arc::clone(shared);
        let spawned = std::thread::Builder::new()
            .name("page-writer".to_owned())
            .spawn(move || writer(&writing, write_half, &sharing));
        if spawned.is_err() {
            outbox.finish();
        }
    } else {
        outbox.finish();
    }
    // Its hello comes at once, or the socket is let go; after it, an open
    // page waits for the person: no read timeout, no wake.
    let _ = stream.set_read_timeout(Some(HELLO_WAIT));
    let timing = stream.try_clone().ok();
    let mut reader = BufReader::new(stream);
    let mut page = Page {
        shared: Arc::clone(shared),
        outbox: Arc::clone(&outbox),
        conn: id,
        sessions,
        hello: false,
        streams: HashMap::new(),
        actions: Arc::new(AtomicUsize::new(0)),
    };
    let mut partial = None;
    loop {
        if outbox.is_done() {
            break;
        }
        match ws::read_message(&mut reader, &mut partial) {
            Ok(Message::Text(text)) => {
                let before = page.hello;
                if let Err((code, why)) = page.message(&text) {
                    outbox.close(code, &why);
                    break;
                }
                if !before
                    && page.hello
                    && let Some(timing) = &timing
                {
                    let _ = timing.set_read_timeout(None);
                }
            }
            Ok(Message::Ping(payload)) => outbox.push(Item::Raw(ws::encode(ws::OP_PONG, &payload))),
            Ok(Message::Pong) => {}
            Ok(Message::Close(_)) => {
                outbox.close(ws::CLOSE_NORMAL, "");
                break;
            }
            Err(WsError::Protocol(code, why)) => {
                outbox.close(code, why);
                break;
            }
            Err(WsError::Io(_)) => {
                outbox.close(ws::CLOSE_GOING_AWAY, "");
                break;
            }
        }
    }
    let ids: Vec<u64> = page.streams.keys().copied().collect();
    for stream in ids {
        page.cancel(stream);
    }
    outbox.wait_done(Duration::from_secs(1));
    outbox.finish();
    lock(&shared.clients).remove(&id);
}

impl Page {
    fn reply(&self, id: u64, started: Instant, result: Result<Value, ErrorBody>) {
        reply_to(&self.outbox, id, started, result);
    }

    /// One text message. `Err`: close the page with this code and reason.
    fn message(&mut self, text: &str) -> Result<(), (u16, String)> {
        let value: Value = serde_json::from_str(text)
            .map_err(|_| (ws::CLOSE_PROTOCOL, "a message that is not JSON".to_owned()))?;
        let kind = value.get("t").and_then(Value::as_str).unwrap_or("");
        if !self.hello {
            return self.hello(&value, kind);
        }
        match kind {
            "req" => {
                let id = value.get("id").and_then(Value::as_u64).unwrap_or(0);
                let started = Instant::now();
                match serde_json::from_value::<Request>(
                    value.get("request").cloned().unwrap_or(Value::Null),
                ) {
                    Ok(request) => self.request(id, started, request),
                    Err(error) => self.reply(
                        id,
                        started,
                        Err(ErrorBody::new(
                            code::INVALID,
                            format!("not a request: {error}"),
                        )),
                    ),
                }
                Ok(())
            }
            "cancel" => {
                if let Some(stream) = value.get("s").and_then(Value::as_u64) {
                    self.cancel(stream);
                }
                Ok(())
            }
            // *(step 12)* A watched mod panel shown at a new size.
            "resize" => {
                let number = |name: &str| {
                    value
                        .get(name)
                        .and_then(Value::as_u64)
                        .and_then(|n| u16::try_from(n).ok())
                };
                if let (Some(stream), Some(cols), Some(rows)) = (
                    value.get("s").and_then(Value::as_u64),
                    number("cols"),
                    number("rows"),
                ) && let Some(Stream::Panel(_, resize)) = self.streams.get(&stream)
                {
                    resize(cols, rows);
                }
                Ok(())
            }
            // Attach frames have no meaning here; anything else is ignored
            // as the IPC endpoint ignores it.
            _ => Ok(()),
        }
    }

    fn hello(&mut self, value: &Value, kind: &str) -> Result<(), (u16, String)> {
        if kind != "hello" {
            return Err((
                ws::CLOSE_PROTOCOL,
                "the page speaks first with hello".to_owned(),
            ));
        }
        let protocol = value.get("protocol").and_then(Value::as_u64).unwrap_or(0);
        let refusal = if protocol != u64::from(PROTOCOL) {
            Some(crate::client::protocol_mismatch(
                PROTOCOL,
                u32::try_from(protocol).unwrap_or(0),
            ))
        } else if value.get("token").is_some_and(|token| !token.is_null()) {
            Some(
                ErrorBody::new(
                    code::UNKNOWN_CREDENTIAL,
                    "the page has the user's scope and takes no credential",
                )
                .next(format!("{APP} page")),
            )
        } else {
            // *(review)* The session's secret: the cookie that opened the
            // socket reaches every port of the host; the secret only this
            // page's origin.
            let secret = value.get("secret").and_then(Value::as_str);
            match self.shared.bind(self.conn, &self.sessions, secret) {
                Ok(()) => None,
                Err(Unbound::Secret) => {
                    self.shared.refused(&format!(
                        "page: refused a page's socket: its hello {} (a cookie alone signs nothing in)",
                        if secret.is_some() {
                            "said a secret no session of its cookie holds"
                        } else {
                            "said no secret"
                        }
                    ));
                    Some(
                        ErrorBody::new(
                            code::UNKNOWN_CREDENTIAL,
                            "this page's sign-in is not this browser's session: sign in again",
                        )
                        .next(format!("{APP} page")),
                    )
                }
                Err(Unbound::Full) => Some(
                    ErrorBody::new(
                        code::EXISTS,
                        format!("{} pages are open; close one", super::MAX_CLIENTS),
                    )
                    .next(format!("{APP} page status")),
                ),
            }
        };
        if let Some(error) = refusal {
            self.outbox.frame(&ServerFrame::Refused { error }, None);
            return Err((ws::CLOSE_POLICY, "refused".to_owned()));
        }
        self.hello = true;
        self.outbox.frame(
            &ServerFrame::Hello {
                protocol: PROTOCOL,
                server: format!("{APP}/{}", env!("CARGO_PKG_VERSION")),
                pid: std::process::id(),
                scope: ScopeInfo::User,
            },
            None,
        );
        Ok(())
    }

    fn request(&mut self, id: u64, started: Instant, request: Request) {
        // *(review)* An open stream's id again: refused, so the stream is
        // neither replaced nor left running where no `cancel` reaches it.
        if self.streams.contains_key(&id) {
            self.reply(
                id,
                started,
                Err(ErrorBody::new(
                    code::INVALID,
                    format!(
                        "request id {id} is an open stream's; give each request a new id (cancel the stream with {{\"t\":\"cancel\",\"s\":{id}}})"
                    ),
                )),
            );
            return;
        }
        let host = Arc::clone(&self.shared.host);
        match request {
            Request::Subscribe { topics } => {
                let mut parsed = Vec::new();
                for topic in &topics {
                    match Topic::parse(topic) {
                        Some(topic) => parsed.push(topic),
                        None => {
                            self.reply(
                                id,
                                started,
                                Err(ErrorBody::new(
                                    code::INVALID,
                                    format!(
                                        "unknown topic '{topic}'; the topics are agents, workspaces, board, reports, runs"
                                    ),
                                )),
                            );
                            return;
                        }
                    }
                }
                // Subscribed before the reply: nothing after it is missed.
                let subscription = host.subscribe();
                self.streams
                    .insert(id, Stream::Events(subscription.closer()));
                self.reply(id, started, Ok(json!({ "topics": topics })));
                let outbox = Arc::clone(&self.outbox);
                let _ = std::thread::Builder::new()
                    .name("page-events".to_owned())
                    .spawn(move || {
                        loop {
                            let events = subscription.wait(Duration::from_secs(3600));
                            if subscription.is_closed() || outbox.is_done() || host.stopping() {
                                return;
                            }
                            for event in events {
                                if !parsed.contains(&event.topic) {
                                    continue;
                                }
                                let mut frame = json!({
                                    "t": "event",
                                    "topic": serde_json::to_value(event.topic).unwrap_or(Value::Null),
                                });
                                if let Some(workspace) = event.workspace {
                                    frame["workspace"] = Value::from(workspace);
                                }
                                outbox.push(Item::Event(id, frame));
                            }
                        }
                    });
            }
            Request::FollowLog => {
                // The page cannot read the log file as the TUI does: it is
                // sent the last lines first, then each new one.
                let tail = crate::files::log_tail(&host.config_dir(), LOG_TAIL);
                let (sender, lines) = std::sync::mpsc::channel();
                let follow = host.follow_log(sender);
                self.streams.insert(id, Stream::Log(follow));
                self.reply(
                    id,
                    started,
                    Ok(json!({ "log": "following", "tail": tail.len() })),
                );
                for line in tail {
                    self.outbox.frame(&ServerFrame::Log { line }, Some(id));
                }
                let outbox = Arc::clone(&self.outbox);
                let _ = std::thread::Builder::new()
                    .name("page-log".to_owned())
                    .spawn(move || {
                        while let Ok(line) = lines.recv() {
                            outbox.frame(&ServerFrame::Log { line }, Some(id));
                        }
                    });
            }
            Request::Screen { dir, agent } => match host.screen(dir.as_deref(), &agent) {
                Ok(terminal) => {
                    let (cols, rows) = (terminal.size.cols, terminal.size.rows);
                    self.reply(
                        id,
                        started,
                        Ok(json!({
                            "agent": agent,
                            "terminal": terminal.id.as_str(),
                            "cols": cols,
                            "rows": rows,
                        })),
                    );
                    let model = Arc::new(Mutex::new(ScreenModel::new(cols, rows)));
                    self.outbox.add_screen(id, Arc::clone(&model));
                    let stop = Arc::new(AtomicBool::new(false));
                    self.streams.insert(id, Stream::Screen(Arc::clone(&stop)));
                    let outbox = Arc::clone(&self.outbox);
                    let _ = std::thread::Builder::new()
                        .name("page-screen".to_owned())
                        .spawn(move || {
                            let ended = screen::follow(&*host, terminal, &model, &stop, || {
                                outbox.screen_changed(id)
                            });
                            let frame = match ended {
                                Ended::Exit => ServerFrame::Exit { exit: None },
                                Ended::Failed(reason) => ServerFrame::End { reason },
                                Ended::Stopped => return,
                            };
                            outbox.screen_ended(id, tagged(&frame, Some(id)));
                        });
                }
                Err(error) => self.reply(id, started, Err(error)),
            },
            // *(merge, mods)* A mod's panel, as the TUI watches one: the
            // view now, then `panel` frames on this stream as the daemon
            // pushes them (a refresh, an interval, a `mod-reload`).
            Request::ModPanel {
                dir,
                mod_id,
                panel,
                watch,
                cols,
                rows,
            } => match host.mod_panel(dir.as_deref(), &mod_id, &panel, watch, (cols, rows)) {
                Ok((view, watcher)) => {
                    self.reply(id, started, Ok(view));
                    if let Some(watcher) = watcher {
                        let crate::page::PanelWatch {
                            mut next,
                            close,
                            resize,
                        } = watcher;
                        self.streams.insert(id, Stream::Panel(close, resize));
                        let outbox = Arc::clone(&self.outbox);
                        let _ = std::thread::Builder::new()
                            .name("page-mod-panel".to_owned())
                            .spawn(move || {
                                while let Some(view) = next() {
                                    let frame = json!({ "t": "panel", "panel": view, "s": id });
                                    outbox.text(frame.to_string());
                                }
                            });
                    }
                }
                Err(error) => self.reply(id, started, Err(error)),
            },
            // *(step 12)* A mod's action, as the TUI's `M` runs it: the
            // user's request (the page is the user), answered when its
            // command ends - on its own thread, so the page's next requests
            // are answered meanwhile (the page matches replies by id).
            request @ Request::ModRun { .. } => {
                if self.actions.load(Ordering::SeqCst) >= MAX_ACTIONS {
                    self.reply(
                        id,
                        started,
                        Err(ErrorBody::new(
                            code::EXISTS,
                            format!(
                                "{MAX_ACTIONS} mod actions from this page are running; wait for one to end"
                            ),
                        )),
                    );
                    return;
                }
                self.actions.fetch_add(1, Ordering::SeqCst);
                let outbox = Arc::clone(&self.outbox);
                let actions = Arc::clone(&self.actions);
                let spawned = std::thread::Builder::new()
                    .name("page-mod-run".to_owned())
                    .spawn(move || {
                        let result = host.request(request);
                        actions.fetch_sub(1, Ordering::SeqCst);
                        reply_to(&outbox, id, started, result);
                    });
                if spawned.is_err() {
                    self.actions.fetch_sub(1, Ordering::SeqCst);
                    self.reply(
                        id,
                        started,
                        Err(ErrorBody::new(
                            code::FAILED,
                            "could not start a thread for the action",
                        )),
                    );
                }
            }
            Request::Attach { .. } | Request::Preview { .. } => self.reply(
                id,
                started,
                Err(ErrorBody::new(
                    code::UNSUPPORTED,
                    "the page watches a terminal with `screen` and types into it with `send-raw`",
                )),
            ),
            Request::PageStart { .. } | Request::PageStop => self.reply(
                id,
                started,
                Err(
                    ErrorBody::new(code::UNSUPPORTED, "the page does not start or stop itself")
                        .next(format!("{APP} page stop")),
                ),
            ),
            Request::Stop => {
                self.reply(
                    id,
                    started,
                    Ok(json!({ "stopping": true, "pid": std::process::id() })),
                );
                host.log("page: the user stopped the daemon from the page");
                host.stop_daemon();
            }
            other => {
                let result = host.request(other);
                self.reply(id, started, result);
            }
        }
    }

    fn cancel(&mut self, stream: u64) {
        match self.streams.remove(&stream) {
            Some(Stream::Events(closer)) => closer.close(),
            Some(Stream::Log(id)) => self.shared.host.unfollow_log(id),
            Some(Stream::Screen(stop)) => {
                stop.store(true, Ordering::SeqCst);
                self.outbox.remove_screen(stream);
            }
            Some(Stream::Panel(close, _)) => close(),
            None => {}
        }
    }
}
