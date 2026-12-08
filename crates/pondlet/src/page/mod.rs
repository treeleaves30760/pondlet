//! *(step 7)* The page: the TUI's twin in a browser (design 6.6), served by
//! the daemon itself.
//!
//! # How it is built
//!
//! A small HTTP/1.1 and WebSocket server on threads, like the IPC server
//! beside it - no async runtime, no new crate. It listens on loopback only
//! (`127.0.0.1`, and `[::1]` on the same port where that binds). One thread
//! blocks in `accept` per address; one thread serves each connection; an
//! open page's WebSocket has a reader thread and a writer thread, and one
//! thread per stream it asked for. Nothing here wakes on a timer: an open,
//! idle page costs the daemon no wake and no CPU (the one exception is a
//! terminal on show, whose stream looks every 30 s whether it is still
//! wanted, as `preview` does).
//!
//! The assets ([`assets`]) are compiled into the binary: plain HTML, CSS
//! and JavaScript modules, served with validators.
//!
//! # Who may use it
//!
//! The page has the user's scope, so it is guarded like a credential
//! ([`auth`]): a one-time key in the address's fragment is traded for a
//! session cookie and a second secret, which the page keeps in its origin's
//! storage and says in its WebSocket's hello (a cookie reaches every port
//! of `127.0.0.1`; the secret does not); every request's `Host` must be one
//! of the loopback names it listens on; the WebSocket and every request
//! that is not a GET or HEAD must carry an `Origin` that is the page's own.
//!
//! *(review)* Connections that have not shown a live session have a small
//! budget of their own ([`MAX_UNPROVEN`]), the oldest that has not yet sent
//! a whole request let go to make room, so no number of them keeps a
//! signed-in browser out; refusals are logged at most
//! [`REFUSALS_LOGGED`] a minute.
//!
//! # One protocol
//!
//! A WebSocket message is an IPC frame of `docs/ipc.md`, handled by the
//! daemon's own request function as the user ([`Host::request`]); streams
//! (`subscribe`, `follow-log`, `screen`) are multiplexed on the one socket
//! by the request's id ([`client`]).

pub mod assets;
pub mod cli;
mod client;
pub mod http;
mod open;
pub mod screen;
mod sha1;
pub mod ws;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pondlet_core::bus::Subscription;
use pondlet_core::{APP, ByteStream, EventStream, Size, TerminalId, now_ms};
use serde_json::Value;

use crate::protocol::{ErrorBody, PageHere, PageInfo, Request, code};
use crate::util::{random_token, same_secret};

/// What the page needs from the daemon. The daemon implements it with its
/// own request function and the user's scope.
/// *(merge, mods)* A watched mod panel: `next` blocks for the next view
/// (`None` once the watch has ended); `close` ends the watch, which also
/// ends `next`. *(step 12)* `resize` says the page shows the panel at a
/// new size (columns, rows).
pub struct PanelWatch {
    pub next: Box<dyn FnMut() -> Option<Value> + Send>,
    pub close: Box<dyn FnOnce() + Send>,
    pub resize: Box<dyn Fn(u16, u16) + Send>,
}

pub trait Host: Send + Sync {
    /// A request, decided and answered exactly as one on the IPC endpoint
    /// from the user.
    fn request(&self, request: Request) -> Result<Value, ErrorBody>;
    /// The daemon's event bus.
    fn subscribe(&self) -> Subscription;
    /// The daemon's log, line by line, until [`Host::unfollow_log`] with
    /// the id this returns.
    fn follow_log(&self, lines: std::sync::mpsc::Sender<String>) -> u64;
    fn unfollow_log(&self, id: u64);
    /// An agent's terminal to follow for a `screen` stream, decided as
    /// `peek` is.
    fn screen(&self, dir: Option<&str>, agent: &str) -> Result<Terminal, ErrorBody>;
    /// Follows a terminal afresh after falling behind.
    fn resubscribe(&self, terminal: &TerminalId) -> Result<ByteStream, String>;
    /// `stop` from the page: the daemon stops (and the page with it).
    fn stop_daemon(&self);
    /// *(merge, mods)* A mod's panel, as the user sees it (`mod-panel`): its
    /// view now, and with `watch` the views pushed after it until
    /// [`PanelWatch::close`].
    /// *(step 12)* `size`: the columns and rows the page shows it at.
    fn mod_panel(
        &self,
        dir: Option<&str>,
        mod_id: &str,
        panel: &str,
        watch: bool,
        size: (Option<u16>, Option<u16>),
    ) -> Result<(Value, Option<PanelWatch>), ErrorBody>;
    fn log(&self, line: &str);
    fn stopping(&self) -> bool;
    /// The config directory (for the browser-opening file).
    fn config_dir(&self) -> PathBuf;
}

/// A terminal to follow: its output from now on (with the replay) and the
/// backend's events, for its resizes.
pub struct Terminal {
    pub id: TerminalId,
    pub size: Size,
    pub stream: ByteStream,
    pub events: Option<EventStream>,
}

/// How long a one-time key may be traded for a session.
pub const KEY_LIFETIME: Duration = Duration::from_secs(60);
/// Keys not yet used; a new one beyond this pushes out the oldest.
const MAX_KEYS: usize = 8;
/// Signed-in browsers; a new one beyond this pushes out the oldest (and
/// closes its open pages).
const MAX_SESSIONS: usize = 32;
/// Open connections that showed a live session cookie, HTTP and WebSocket
/// together; past it such a request is answered 503.
pub const MAX_CONNECTIONS: usize = 64;
/// *(review)* Open connections that have not (yet) shown a live session: a
/// budget apart, so they never take a signed-in browser's place. A new one
/// past it closes the oldest of them that may be closed ([`accept_loop`]),
/// or waits its turn.
pub const MAX_UNPROVEN: usize = 16;
/// How long a new connection is never closed to make room: a local
/// browser's request arrives well within it, and its own thread reads it.
pub const UNPROVEN_GRACE: Duration = Duration::from_millis(300);
/// Open WebSockets (pages) that said a good hello.
pub const MAX_CLIENTS: usize = 16;
/// *(review)* Refusal lines logged per [`REFUSAL_WINDOW`]; past it they are
/// counted, and the count is logged.
pub const REFUSALS_LOGGED: usize = 20;
pub const REFUSAL_WINDOW: Duration = Duration::from_secs(60);

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The session cookie's name.
pub fn cookie_name() -> String {
    format!("{APP}_session")
}

/// The file `pondlet page` opens in the browser: a redirect to the sign-in
/// address, so the key is never on a command line another user could read.
pub fn open_file(config_dir: &std::path::Path) -> PathBuf {
    config_dir.join("run").join("page-open.html")
}

/// *(review)* A signed-in browser: the id its cookie holds, and the secret
/// its page keeps in the origin's storage and says in the WebSocket's
/// hello. The cookie reaches any server on any port of `127.0.0.1`; the
/// secret reaches only this origin's scripts.
struct Session {
    id: String,
    secret: String,
}

/// One open connection.
struct Conn {
    stream: TcpStream,
    /// It showed a live session cookie: counted in [`MAX_CONNECTIONS`].
    proven: bool,
    /// A whole request has been read from it (not let go to make room).
    headed: bool,
    /// When it was accepted: within [`UNPROVEN_GRACE`] it is not let go.
    opened: Instant,
}

/// One open page (WebSocket).
pub(crate) struct PageConn {
    pub(crate) outbox: Arc<client::Outbox>,
    /// The session its hello proved; `None` until then.
    pub(crate) session: Option<String>,
}

/// Refusal lines logged in the current window, and those only counted.
struct Refusals {
    since: Instant,
    logged: usize,
    more: u64,
}

/// Why a page's hello did not bind it to a session.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unbound {
    /// No secret, or one no session of its cookie holds.
    Secret,
    /// [`MAX_CLIENTS`] pages are open.
    Full,
}

/// The page while it is served.
pub(crate) struct Shared {
    host: Arc<dyn Host>,
    port: u16,
    addresses: Vec<SocketAddr>,
    started_at_ms: u64,
    stopping: AtomicBool,
    /// One-time keys: (key, expires at ms).
    keys: Mutex<Vec<(String, u64)>>,
    /// Sessions, oldest first. Locked before `clients` when both are.
    sessions: Mutex<Vec<Session>>,
    /// Every open connection, to close them on stop.
    conns: Mutex<HashMap<u64, Conn>>,
    /// Woken when the unproven connections may make room: one ended, was
    /// answered or proven, or the page is stopping ([`accept_loop`]).
    room: Condvar,
    /// How often making room waited its whole time out (a grace, or the
    /// look again at a connection with bytes waiting) instead of being
    /// woken: what the tests read to tell "waited a grace out" from "slow".
    room_timeouts: AtomicU64,
    /// Every open page (WebSocket), to tell them on stop.
    clients: Mutex<HashMap<u64, PageConn>>,
    refusals: Mutex<Refusals>,
    next_id: AtomicU64,
}

impl Shared {
    fn new(host: Arc<dyn Host>, port: u16, addresses: Vec<SocketAddr>) -> Self {
        Self {
            host,
            port,
            addresses,
            started_at_ms: now_ms(),
            stopping: AtomicBool::new(false),
            keys: Mutex::new(Vec::new()),
            sessions: Mutex::new(Vec::new()),
            conns: Mutex::new(HashMap::new()),
            room: Condvar::new(),
            room_timeouts: AtomicU64::new(0),
            clients: Mutex::new(HashMap::new()),
            refusals: Mutex::new(Refusals {
                since: Instant::now(),
                logged: 0,
                more: 0,
            }),
            next_id: AtomicU64::new(1),
        }
    }

    /// Adds a one-time key (from the system's random source: there is no
    /// other); returns when it expires.
    fn add_key(&self, key: String) -> u64 {
        let expires = now_ms() + KEY_LIFETIME.as_millis() as u64;
        let mut keys = lock(&self.keys);
        let now = now_ms();
        keys.retain(|(_, at)| *at > now);
        if keys.len() >= MAX_KEYS {
            keys.remove(0);
        }
        keys.push((key, expires));
        expires
    }

    /// Trades a one-time key for a session (its id and its secret): the key
    /// is gone either way once it matched; an expired or unknown key gets
    /// nothing. Every key is compared in constant time. A session pushed
    /// out to make room has its open pages closed.
    fn redeem(&self, offered: &str) -> Option<(String, String)> {
        let now = now_ms();
        let mut keys = lock(&self.keys);
        let mut matched = None;
        for (index, (key, expires)) in keys.iter().enumerate() {
            if same_secret(key, offered) {
                matched = Some((index, *expires));
            }
        }
        // A key that matched is spent, in time or not.
        let valid = match matched {
            Some((index, expires)) => {
                keys.remove(index);
                expires > now
            }
            None => false,
        };
        keys.retain(|(_, expires)| *expires > now);
        drop(keys);
        if !valid {
            return None;
        }
        let (id, secret) = match (random_token(), random_token()) {
            (Ok(id), Ok(secret)) => (id, secret),
            (Err(error), _) | (_, Err(error)) => {
                self.host.log(&format!(
                    "page: could not sign a browser in: the system's random source failed ({error})"
                ));
                return None;
            }
        };
        let mut sessions = lock(&self.sessions);
        if sessions.len() >= MAX_SESSIONS {
            let gone = sessions.remove(0);
            let clients = lock(&self.clients);
            let mut closed = 0;
            for page in clients.values() {
                if page
                    .session
                    .as_deref()
                    .is_some_and(|session| same_secret(session, &gone.id))
                {
                    page.outbox.close(
                        ws::CLOSE_POLICY,
                        "this browser's sign-in ended (newer sign-ins pushed it out)",
                    );
                    closed += 1;
                }
            }
            drop(clients);
            if closed > 0 {
                self.host.log(&format!(
                    "page: the oldest sign-in was pushed out by a newer one; {closed} of its page(s) closed"
                ));
            }
        }
        sessions.push(Session {
            id: id.clone(),
            secret: secret.clone(),
        });
        Some((id, secret))
    }

    /// The live sessions among the cookies offered (several cookies of the
    /// name can arrive: one set by a server on another port can stand in
    /// front of the real one). Every pair is compared in constant time.
    fn live_sessions(&self, offered: &[&str]) -> Vec<String> {
        let sessions = lock(&self.sessions);
        let mut live = Vec::new();
        for session in sessions.iter() {
            let mut found = false;
            for cookie in offered {
                found |= same_secret(&session.id, cookie);
            }
            if found {
                live.push(session.id.clone());
            }
        }
        live
    }

    /// Binds page `conn` to the session among `candidates` (its cookies'
    /// live sessions) whose secret is `secret`. Decided under the sessions'
    /// lock, so a session pushed out meanwhile closes this page too.
    fn bind(&self, conn: u64, candidates: &[String], secret: Option<&str>) -> Result<(), Unbound> {
        let sessions = lock(&self.sessions);
        let mut bound = None;
        if let Some(secret) = secret {
            for session in sessions.iter() {
                let mut candidate = false;
                for id in candidates {
                    candidate |= same_secret(&session.id, id);
                }
                if candidate & same_secret(&session.secret, secret) {
                    bound = Some(session.id.clone());
                }
            }
        }
        let Some(bound) = bound else {
            return Err(Unbound::Secret);
        };
        let mut clients = lock(&self.clients);
        let open = clients
            .values()
            .filter(|page| page.session.is_some())
            .count();
        if open >= MAX_CLIENTS {
            return Err(Unbound::Full);
        }
        if let Some(page) = clients.get_mut(&conn) {
            page.session = Some(bound);
        }
        Ok(())
    }

    /// A refusal for the log: the first [`REFUSALS_LOGGED`] of each
    /// [`REFUSAL_WINDOW`] as they come, then one line saying refusals are
    /// being counted, and at the next refusal after the window (or at
    /// `page stop`) how many were.
    fn refused(&self, line: &str) {
        let mut lines = Vec::new();
        {
            let mut refusals = lock(&self.refusals);
            if refusals.since.elapsed() >= REFUSAL_WINDOW {
                if let Some(said) = Self::counted(&refusals) {
                    lines.push(said);
                }
                refusals.since = Instant::now();
                refusals.logged = 0;
                refusals.more = 0;
            }
            if refusals.logged < REFUSALS_LOGGED {
                refusals.logged += 1;
                lines.push(line.to_owned());
            } else {
                if refusals.more == 0 {
                    lines.push(format!(
                        "page: more than {REFUSALS_LOGGED} refusals within {} s; the rest are counted, not logged",
                        REFUSAL_WINDOW.as_secs()
                    ));
                }
                refusals.more += 1;
            }
        }
        for line in lines {
            self.host.log(&line);
        }
    }

    fn counted(refusals: &Refusals) -> Option<String> {
        (refusals.more > 0).then(|| {
            format!(
                "page: {} more refusal(s) were not logged (the {} s after {REFUSALS_LOGGED} were)",
                refusals.more,
                REFUSAL_WINDOW.as_secs()
            )
        })
    }

    /// Logs the count of refusals not logged, if any.
    fn flush_refusals(&self) {
        let said = {
            let mut refusals = lock(&self.refusals);
            let said = Self::counted(&refusals);
            refusals.more = 0;
            said
        };
        if let Some(said) = said {
            self.host.log(&said);
        }
    }

    /// Connection `id` has sent a whole request.
    fn headed(&self, id: u64) {
        if let Some(conn) = lock(&self.conns).get_mut(&id) {
            conn.headed = true;
        }
        self.room.notify_all();
    }

    /// Connection `id` has ended.
    fn ended(&self, id: u64) {
        lock(&self.conns).remove(&id);
        self.room.notify_all();
    }

    /// Connection `id` showed a live session: it moves to the signed-in
    /// budget. `false`: that budget is full (or the connection was let go).
    fn prove(&self, id: u64) -> bool {
        let mut conns = lock(&self.conns);
        let proven = conns.values().filter(|conn| conn.proven).count();
        match conns.get_mut(&id) {
            Some(conn) if conn.proven => true,
            Some(conn) if proven < MAX_CONNECTIONS => {
                conn.proven = true;
                self.room.notify_all();
                true
            }
            _ => false,
        }
    }

    fn next(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn info(&self) -> PageInfo {
        PageInfo {
            serving: true,
            port: Some(self.port),
            addresses: self.addresses.iter().map(ToString::to_string).collect(),
            url: Some(format!("http://127.0.0.1:{}/", self.port)),
            sessions: lock(&self.sessions).len(),
            clients: lock(&self.clients)
                .values()
                .filter(|page| page.session.is_some())
                .count(),
            since_ms: Some(self.started_at_ms),
            ..PageInfo::default()
        }
    }
}

struct Running {
    shared: Arc<Shared>,
    accepting: Vec<JoinHandle<()>>,
}

/// The page server: not serving until [`Server::start`].
#[derive(Default)]
pub struct Server {
    running: Mutex<Option<Running>>,
    /// The port last served on: the next start tries it first, so an
    /// address a person bookmarked stays the page's (design 6.6).
    last_port: Mutex<Option<u16>>,
    here: Mutex<Option<PageHere>>,
}

/// The listeners, the port, and why `[::1]` was not bound (if it was not).
type Bound = (Vec<TcpListener>, u16, Option<std::io::Error>);

fn bind(port: u16) -> std::io::Result<Bound> {
    let v4 = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))?;
    let port = v4.local_addr()?.port();
    let mut listeners = vec![v4];
    // `::1` where that binds; a machine without IPv6 serves IPv4 alone,
    // and says so (*(review)* in the log, and by the addresses it lists).
    let v6 = match TcpListener::bind(SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port)) {
        Ok(v6) => {
            listeners.push(v6);
            None
        }
        Err(error) => Some(error),
    };
    Ok((listeners, port, v6))
}

impl Server {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn serving(&self) -> bool {
        lock(&self.running).is_some()
    }

    /// Serves the page (if it is not) and mints a fresh one-time key.
    pub fn start(
        &self,
        host: Arc<dyn Host>,
        port: Option<u16>,
        here: Option<PageHere>,
    ) -> Result<PageInfo, ErrorBody> {
        self.start_keyed(host, port, here, random_token())
    }

    /// [`Server::start`] with the key the system's random source gave (or
    /// why it gave none: then nothing is served and no key is made up).
    fn start_keyed(
        &self,
        host: Arc<dyn Host>,
        port: Option<u16>,
        here: Option<PageHere>,
        key: std::io::Result<String>,
    ) -> Result<PageInfo, ErrorBody> {
        let key = key.map_err(|error| {
            ErrorBody::new(
                code::FAILED,
                format!("no sign-in key: the system's random source failed ({error})"),
            )
            .hint("nothing was started or changed; the page takes no key that is not random")
            .next(format!("{APP} page"))
        })?;
        if here.is_some() {
            *lock(&self.here) = here;
        }
        let mut running = lock(&self.running);
        let mut started = false;
        if let Some(current) = running.as_ref()
            && let Some(wanted) = port
            && wanted != current.shared.port
        {
            return Err(ErrorBody::new(
                code::EXISTS,
                format!(
                    "the page is served on port {}, not {wanted}",
                    current.shared.port
                ),
            )
            .hint("stop it first; the next start takes the port you name")
            .next(format!("{APP} page stop"))
            .next(format!("{APP} page --port {wanted}")));
        }
        if running.is_none() {
            let remembered = *lock(&self.last_port);
            let (listeners, port, v6) = match (port, remembered) {
                (Some(port), _) => bind(port).map_err(|error| {
                    ErrorBody::new(
                        code::FAILED,
                        format!("cannot listen on 127.0.0.1:{port}: {error}"),
                    )
                    .hint(
                        "another program has that port; leave --port out and the system picks one",
                    )
                    .next(format!("{APP} page"))
                })?,
                (None, Some(last)) => bind(last).or_else(|_| bind(0)).map_err(|error| {
                    ErrorBody::new(code::FAILED, format!("cannot listen on loopback: {error}"))
                })?,
                (None, None) => bind(0).map_err(|error| {
                    ErrorBody::new(code::FAILED, format!("cannot listen on loopback: {error}"))
                })?,
            };
            if let Some(error) = &v6 {
                host.log(&format!(
                    "page: [::1]:{port} was not bound ({error}); the page is served on 127.0.0.1 only"
                ));
            }
            // *(review)* Only the addresses a thread accepts on are said to
            // be served: each accept thread waits for the page's state,
            // which lists the addresses whose thread started.
            let mut addresses = Vec::new();
            let mut handles = Vec::new();
            let mut gates = Vec::new();
            for listener in listeners {
                let Ok(address) = listener.local_addr() else {
                    continue;
                };
                let (gate, opened) = std::sync::mpsc::channel::<Arc<Shared>>();
                let spawned = std::thread::Builder::new()
                    .name("page-accept".to_owned())
                    .spawn(move || {
                        if let Ok(shared) = opened.recv() {
                            accept_loop(&shared, &listener);
                        }
                    });
                match spawned {
                    Ok(handle) => {
                        addresses.push(address);
                        handles.push(handle);
                        gates.push(gate);
                    }
                    Err(error) => host.log(&format!(
                        "page: no thread to accept on {address} ({error}); it is not served"
                    )),
                }
            }
            if !addresses.iter().any(SocketAddr::is_ipv4) {
                // The address the page gives is 127.0.0.1's: without it,
                // nothing is served (the gates close, the threads end).
                drop(gates);
                for handle in handles {
                    let _ = handle.join();
                }
                return Err(ErrorBody::new(
                    code::FAILED,
                    "the page could not accept connections on 127.0.0.1 (no thread)",
                ));
            }
            let shared = Arc::new(Shared::new(Arc::clone(&host), port, addresses));
            for gate in gates {
                let _ = gate.send(Arc::clone(&shared));
            }
            *lock(&self.last_port) = Some(port);
            host.log(&format!(
                "page: serving on {} (loopback only)",
                shared
                    .addresses
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" and ")
            ));
            *running = Some(Running {
                shared,
                accepting: handles,
            });
            started = true;
        }
        let Some(current) = running.as_ref() else {
            return Err(ErrorBody::new(code::FAILED, "the page did not start"));
        };
        let expires = current.shared.add_key(key.clone());
        // The file that opened a browser holds the key: it does not outlive
        // it, whether or not the browser ever traded it (one wake, once).
        remove_open_file_after(current.shared.host.config_dir(), key.clone(), KEY_LIFETIME);
        let mut info = current.shared.info();
        info.sign_in = Some(format!("http://127.0.0.1:{}/#k={key}", current.shared.port));
        info.key_expires_at_ms = Some(expires);
        info.started = started;
        info.here = lock(&self.here).clone();
        Ok(info)
    }

    pub fn status(&self) -> PageInfo {
        let running = lock(&self.running);
        let mut info = match running.as_ref() {
            Some(current) => current.shared.info(),
            None => PageInfo {
                port: *lock(&self.last_port),
                ..PageInfo::default()
            },
        };
        info.here = lock(&self.here).clone();
        info
    }

    /// Stops serving: every page is told and closed, every connection and
    /// session and key ends, and the port is free when this returns.
    pub fn stop(&self, reason: &str) -> PageInfo {
        let Some(current) = lock(&self.running).take() else {
            return PageInfo {
                port: *lock(&self.last_port),
                here: lock(&self.here).clone(),
                ..PageInfo::default()
            };
        };
        let shared = &current.shared;
        let mut info = shared.info();
        shared.stopping.store(true, Ordering::SeqCst);
        // An accept waiting for room sees `stopping` at once.
        {
            let _conns = lock(&shared.conns);
            shared.room.notify_all();
        }
        // Wake each accept with a connection of our own; it sees `stopping`
        // and returns, dropping its listener.
        for address in &shared.addresses {
            let _ = TcpStream::connect_timeout(address, Duration::from_millis(500));
        }
        for handle in current.accepting {
            let _ = handle.join();
        }
        let clients: Vec<Arc<client::Outbox>> = lock(&shared.clients)
            .values()
            .filter(|page| page.session.is_some())
            .map(|page| Arc::clone(&page.outbox))
            .collect();
        let unbound: Vec<Arc<client::Outbox>> = lock(&shared.clients)
            .values()
            .filter(|page| page.session.is_none())
            .map(|page| Arc::clone(&page.outbox))
            .collect();
        for outbox in clients.iter().chain(&unbound) {
            outbox.close(ws::CLOSE_GOING_AWAY, reason);
        }
        // Give the writers a moment to send the close frame, then close
        // every connection outright.
        for outbox in &clients {
            outbox.wait_done(Duration::from_millis(500));
        }
        for (_, conn) in lock(&shared.conns).drain() {
            let _ = conn.stream.shutdown(Shutdown::Both);
        }
        lock(&shared.sessions).clear();
        lock(&shared.keys).clear();
        // The file that opened a browser holds a key that is void now.
        open::remove_open_file(&shared.host.config_dir(), None);
        shared.flush_refusals();
        shared.host.log(&format!(
            "page: stopped ({reason}); {} page(s) closed",
            clients.len()
        ));
        info.serving = false;
        info.stopped = true;
        info.clients = clients.len();
        info.here = lock(&self.here).clone();
        info
    }
}

/// *(review)* Removes the browser-opening file once `key` has expired, if
/// it still holds that key: one thread, one wake.
fn remove_open_file_after(config_dir: PathBuf, key: String, after: Duration) {
    let _ = std::thread::Builder::new()
        .name("page-key-expiry".to_owned())
        .spawn(move || {
            std::thread::sleep(after);
            open::remove_open_file(&config_dir, Some(&key));
        });
}

fn accept_loop(shared: &Arc<Shared>, listener: &TcpListener) {
    for stream in listener.incoming() {
        if shared.stopping.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else {
            // A failed accept (the client went away first): try the next.
            continue;
        };
        let id = shared.next();
        {
            let Some(mut conns) = make_room(shared) else {
                return;
            };
            match stream.try_clone() {
                Ok(clone) => {
                    conns.insert(
                        id,
                        Conn {
                            stream: clone,
                            proven: false,
                            headed: false,
                            opened: Instant::now(),
                        },
                    );
                }
                // Not tracked, not served.
                Err(_) => continue,
            }
        }
        let shared = Arc::clone(shared);
        let spawned = std::thread::Builder::new()
            .name("page-conn".to_owned())
            .spawn(move || {
                auth::serve_conn(&shared, stream, id);
                shared.ended(id);
            });
        if spawned.is_err() {
            // No thread: the connection is dropped (closed).
            continue;
        }
    }
}

/// *(review)* Room for one more unproven connection, the connections
/// locked; `None` once the page is stopping. A connection is unproven until
/// it shows a live session; those have a budget apart ([`MAX_UNPROVEN`]).
/// Past it, the oldest unproven connection that may be closed is let go, so
/// a client holding or reopening sockets never keeps a signed-in browser
/// out. One may be closed when it
///
/// - has not had a whole request read from it (one that has is being
///   answered),
/// - is older than [`UNPROVEN_GRACE`] (a browser's request arrives within
///   it), and
/// - has nothing waiting unread in its socket. Each connection's own thread
///   reads as bytes arrive, so bytes wait unread only until that thread
///   runs: a browser's whole request that arrived is never closed unread,
///   while a client dribbling a request a byte at a time has nothing
///   waiting, however much it has sent.
///
/// When none may be closed, the new connection waits its turn (it is not
/// read meanwhile) until one ends, is answered or proven - each wakes this
/// wait - or the youngest's grace ends.
fn make_room(shared: &Shared) -> Option<MutexGuard<'_, HashMap<u64, Conn>>> {
    let mut conns = lock(&shared.conns);
    loop {
        if shared.stopping.load(Ordering::SeqCst) {
            return None;
        }
        let unproven = conns.values().filter(|conn| !conn.proven).count();
        if unproven < MAX_UNPROVEN {
            return Some(conns);
        }
        let now = Instant::now();
        let mut closable: Option<u64> = None;
        let mut graced_until: Option<Instant> = None;
        for (id, conn) in conns.iter() {
            if conn.proven || conn.headed {
                continue;
            }
            let grace_ends = conn.opened + UNPROVEN_GRACE;
            if grace_ends > now {
                graced_until = Some(graced_until.map_or(grace_ends, |at| at.min(grace_ends)));
                continue;
            }
            if waiting_bytes(&conn.stream) > 0 {
                continue;
            }
            closable = Some(closable.map_or(*id, |oldest| oldest.min(*id)));
        }
        if let Some(gone) = closable.and_then(|id| conns.remove(&id)) {
            let _ = gone.stream.shutdown(Shutdown::Both);
            continue;
        }
        // Nothing may be closed now: wait for one to end, be answered or
        // proven, or for the next grace to end. A connection skipped for
        // bytes waiting is looked at again after one grace at the latest.
        let wait =
            graced_until.map_or(UNPROVEN_GRACE, |until| until.saturating_duration_since(now));
        let (woken, waited) = shared
            .room
            .wait_timeout(conns, wait.max(Duration::from_millis(1)))
            .unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            shared.room_timeouts.fetch_add(1, Ordering::Relaxed);
        }
        conns = woken;
    }
}

/// How many bytes wait unread in `stream`'s socket (`FIONREAD`): asked of
/// the kernel, nothing read, never blocking. 0 when it cannot be asked.
#[cfg(unix)]
fn waiting_bytes(stream: &TcpStream) -> usize {
    use std::os::fd::AsRawFd;
    let mut waiting: libc::c_int = 0;
    // SAFETY: FIONREAD writes one int through the pointer it is given.
    let asked = unsafe { libc::ioctl(stream.as_raw_fd(), libc::FIONREAD, &mut waiting) };
    if asked == 0 {
        usize::try_from(waiting).unwrap_or(0)
    } else {
        0
    }
}

#[cfg(windows)]
fn waiting_bytes(stream: &TcpStream) -> usize {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{FIONREAD, ioctlsocket};
    let mut waiting: u32 = 0;
    // SAFETY: FIONREAD writes one u32 through the pointer it is given; the
    // socket is open for as long as `stream` is.
    let asked = unsafe { ioctlsocket(stream.as_raw_socket() as usize, FIONREAD, &mut waiting) };
    if asked == 0 {
        usize::try_from(waiting).unwrap_or(0)
    } else {
        0
    }
}

mod auth;

#[cfg(test)]
mod tests {
    use super::*;

    /// A host that only logs; the tests here never ask it anything else.
    struct LogHost {
        lines: Mutex<Vec<String>>,
        dir: PathBuf,
    }

    impl LogHost {
        fn new(dir: &std::path::Path) -> Arc<Self> {
            Arc::new(Self {
                lines: Mutex::new(Vec::new()),
                dir: dir.to_path_buf(),
            })
        }

        fn lines(&self) -> Vec<String> {
            lock(&self.lines).clone()
        }
    }

    impl Host for LogHost {
        fn request(&self, _: Request) -> Result<Value, ErrorBody> {
            unimplemented!()
        }
        fn subscribe(&self) -> Subscription {
            unimplemented!()
        }
        fn follow_log(&self, _: std::sync::mpsc::Sender<String>) -> u64 {
            unimplemented!()
        }
        fn unfollow_log(&self, _: u64) {}
        fn screen(&self, _: Option<&str>, _: &str) -> Result<Terminal, ErrorBody> {
            unimplemented!()
        }
        fn resubscribe(&self, _: &TerminalId) -> Result<ByteStream, String> {
            unimplemented!()
        }
        fn stop_daemon(&self) {}
        fn mod_panel(
            &self,
            _: Option<&str>,
            _: &str,
            _: &str,
            _: bool,
            _: (Option<u16>, Option<u16>),
        ) -> Result<(Value, Option<PanelWatch>), ErrorBody> {
            unimplemented!()
        }
        fn log(&self, line: &str) {
            lock(&self.lines).push(line.to_owned());
        }
        fn stopping(&self) -> bool {
            false
        }
        fn config_dir(&self) -> PathBuf {
            self.dir.clone()
        }
    }

    fn shared(host: &Arc<LogHost>) -> Shared {
        let host: Arc<dyn Host> = Arc::clone(host) as Arc<dyn Host>;
        Shared::new(host, 1, Vec::new())
    }

    use std::io::{Read as _, Write as _};

    /// [`shared`], where a local `shared` hides it.
    fn shared_for(host: &Arc<LogHost>) -> Shared {
        shared(host)
    }

    /// `count` loopback connections as the page tracks them (the server's
    /// ends, opened `age` ago), with the client ends the test writes into.
    /// No thread reads the server ends: what a client writes waits unread.
    fn tracked(shared: &Shared, count: usize, age: Duration) -> Vec<(u64, TcpStream)> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut clients = Vec::new();
        let mut conns = lock(&shared.conns);
        for _ in 0..count {
            let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let (server, _) = listener.accept().unwrap();
            let id = shared.next();
            conns.insert(
                id,
                Conn {
                    stream: server,
                    proven: false,
                    headed: false,
                    opened: Instant::now() - age,
                },
            );
            clients.push((id, client));
        }
        clients
    }

    /// Waits until the server has the bytes the client wrote.
    fn arrived(shared: &Shared, id: u64, bytes: usize) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while waiting_bytes(&lock(&shared.conns)[&id].stream) < bytes {
            assert!(Instant::now() < deadline, "the bytes never arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_request_waiting_unread_is_never_closed_to_make_room() {
        let temp = tempfile::tempdir().unwrap();
        let host = LogHost::new(temp.path());
        let shared = shared(&host);
        let clients = tracked(&shared, MAX_UNPROVEN, Duration::from_secs(5));
        // The oldest has sent its whole request; its thread has not read it.
        let request = b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
        let (oldest, mut browser) = clients.into_iter().next().unwrap();
        browser.write_all(request).unwrap();
        arrived(&shared, oldest, request.len());
        let conns = make_room(&shared).unwrap();
        assert!(
            conns.contains_key(&oldest),
            "the waiting request was closed"
        );
        assert!(
            !conns.contains_key(&(oldest + 1)),
            "the next oldest made room"
        );
        assert_eq!(conns.len(), MAX_UNPROVEN - 1);
    }

    #[test]
    fn a_dribbling_flooder_is_closed_to_make_room() {
        let temp = tempfile::tempdir().unwrap();
        let host = LogHost::new(temp.path());
        let shared = shared(&host);
        let mut clients = tracked(&shared, MAX_UNPROVEN, Duration::from_secs(5));
        // Each has dribbled most of a request, and its own thread (here, the
        // test) has read what came: nothing waits, however much was sent.
        for (id, client) in &mut clients {
            let dribbled = b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Slow: aaaaaaaa";
            client.write_all(dribbled).unwrap();
            arrived(&shared, *id, dribbled.len());
            let mut read = vec![0_u8; dribbled.len()];
            let conns = lock(&shared.conns);
            (&conns[id].stream).read_exact(&mut read).unwrap();
        }
        let conns = make_room(&shared).unwrap();
        // It closed one at once: it did not wait a grace out (counted, not
        // timed, so a slow machine does not break it).
        assert_eq!(shared.room_timeouts.load(Ordering::Relaxed), 0, "it waited");
        assert!(
            !conns.contains_key(&clients[0].0),
            "the oldest dribbler stays"
        );
        assert_eq!(conns.len(), MAX_UNPROVEN - 1);
        drop(conns);
        // And its client sees the connection closed.
        let mut byte = [0_u8; 1];
        clients[0]
            .1
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        assert!(matches!(clients[0].1.read(&mut byte), Ok(0) | Err(_)));
    }

    #[test]
    fn a_young_connection_is_not_closed_and_the_new_one_waits() {
        let temp = tempfile::tempdir().unwrap();
        let host = LogHost::new(temp.path());
        let shared = Arc::new(shared(&host));
        let clients = tracked(&shared, MAX_UNPROVEN, Duration::ZERO);
        // The oldest's grace is the first to end.
        let opened = lock(&shared.conns)[&clients[0].0].opened;
        let waiter = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                let conns = make_room(&shared).unwrap();
                (Instant::now(), conns.len())
            })
        };
        let (made, left) = waiter.join().unwrap();
        // Nothing was closed while every one was within its grace: the new
        // connection waited its turn, then the oldest made room.
        assert!(
            made.duration_since(opened) >= UNPROVEN_GRACE,
            "room made after {:?}",
            made.duration_since(opened)
        );
        assert_eq!(left, MAX_UNPROVEN - 1);
        assert!(!lock(&shared.conns).contains_key(&clients[0].0));

        // One ending wakes the wait at once: no grace to wait out. Their
        // graces are moved 10 s ahead, so the wait cannot end by its time
        // first however slow the machine; it was woken, not timed out.
        let shared = Arc::new(shared_for(&host));
        let clients = tracked(&shared, MAX_UNPROVEN, Duration::ZERO);
        for conn in lock(&shared.conns).values_mut() {
            conn.opened += Duration::from_secs(10);
        }
        let waiter = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || make_room(&shared).unwrap().len())
        };
        std::thread::sleep(Duration::from_millis(50));
        shared.ended(clients[0].0);
        let left = waiter.join().unwrap();
        assert_eq!(shared.room_timeouts.load(Ordering::Relaxed), 0);
        assert_eq!(left, MAX_UNPROVEN - 1);

        // A page stopping ends the wait.
        let shared = Arc::new(shared_for(&host));
        let _clients = tracked(&shared, MAX_UNPROVEN, Duration::ZERO);
        let waiter = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || make_room(&shared).is_none())
        };
        std::thread::sleep(Duration::from_millis(50));
        shared.stopping.store(true, Ordering::SeqCst);
        {
            let _conns = lock(&shared.conns);
            shared.room.notify_all();
        }
        assert!(waiter.join().unwrap());
    }

    #[test]
    fn no_key_is_made_up_when_the_random_source_fails() {
        let temp = tempfile::tempdir().unwrap();
        let host = LogHost::new(temp.path());
        let server = Server::new();
        let refused = server
            .start_keyed(
                host,
                None,
                None,
                Err(std::io::Error::other("the generator is broken")),
            )
            .unwrap_err();
        assert_eq!(refused.code, code::FAILED);
        assert!(
            refused.message.contains("random source failed"),
            "{}",
            refused.message
        );
        assert!(!server.serving(), "served without a key");
    }

    #[test]
    fn a_failed_v6_bind_is_said_and_not_listed() {
        let temp = tempfile::tempdir().unwrap();
        // Someone else's [::1]:<port>, with 127.0.0.1:<port> free.
        let Ok(taken) = TcpListener::bind("[::1]:0") else {
            println!("no IPv6 loopback here; nothing to check");
            return;
        };
        let port = taken.local_addr().unwrap().port();
        if TcpListener::bind(("127.0.0.1", port)).is_err() {
            println!("127.0.0.1:{port} is taken too; nothing to check");
            return;
        }
        let host = LogHost::new(temp.path());
        let server = Server::new();
        let info = server
            .start(Arc::clone(&host) as Arc<dyn Host>, Some(port), None)
            .unwrap();
        assert_eq!(info.addresses, vec![format!("127.0.0.1:{port}")]);
        assert_eq!(server.status().addresses, info.addresses);
        let lines = host.lines();
        assert!(
            lines
                .iter()
                .any(|line| line.contains(&format!("[::1]:{port} was not bound"))),
            "{lines:#?}"
        );
        server.stop("test");
        drop(taken);
    }

    #[test]
    fn refusals_are_counted_past_the_limit() {
        let temp = tempfile::tempdir().unwrap();
        let host = LogHost::new(temp.path());
        let shared = shared(&host);
        for index in 0..500 {
            shared.refused(&format!("page: refused {index}"));
        }
        let lines = host.lines();
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.starts_with("page: refused "))
                .count(),
            REFUSALS_LOGGED
        );
        assert_eq!(lines.len(), REFUSALS_LOGGED + 1, "{lines:#?}");
        assert!(lines[REFUSALS_LOGGED].contains("counted, not logged"));
        // The window over: the count, then the next refusal as it comes.
        lock(&shared.refusals).since = Instant::now() - REFUSAL_WINDOW;
        shared.refused("page: refused later");
        let lines = host.lines();
        let more = 500 - REFUSALS_LOGGED;
        assert!(
            lines[REFUSALS_LOGGED + 1].contains(&format!("{more} more refusal(s)")),
            "{lines:#?}"
        );
        assert_eq!(lines.last().unwrap(), "page: refused later");
        // `page stop` says a count still open ("later" was this window's
        // first).
        for _ in 0..REFUSALS_LOGGED - 1 + 3 {
            shared.refused("page: refused again");
        }
        shared.flush_refusals();
        assert!(host.lines().last().unwrap().contains("3 more refusal(s)"));
    }

    fn sign_in(shared: &Shared) -> (String, String) {
        let key = random_token().unwrap();
        shared.add_key(key.clone());
        shared.redeem(&key).expect("a session")
    }

    #[test]
    fn a_page_needs_its_sessions_secret_and_any_live_cookie_counts() {
        let temp = tempfile::tempdir().unwrap();
        let host = LogHost::new(temp.path());
        let shared = shared(&host);
        let (id, secret) = sign_in(&shared);
        let (other_id, other_secret) = sign_in(&shared);
        assert_ne!(id, secret);
        // A junk cookie in front of the real one.
        let junk = "0".repeat(64);
        assert_eq!(shared.live_sessions(&[&junk, &id]), vec![id.clone()]);
        assert!(shared.live_sessions(&[&junk]).is_empty());
        let page = |conn: u64| {
            lock(&shared.clients).insert(
                conn,
                PageConn {
                    outbox: Arc::new(client::Outbox::default()),
                    session: None,
                },
            );
        };
        page(1);
        let candidates = vec![id.clone()];
        assert_eq!(shared.bind(1, &candidates, None), Err(Unbound::Secret));
        assert_eq!(
            shared.bind(1, &candidates, Some(&junk)),
            Err(Unbound::Secret)
        );
        // Another session's secret does not go with this cookie.
        assert_eq!(
            shared.bind(1, &candidates, Some(&other_secret)),
            Err(Unbound::Secret)
        );
        assert_eq!(shared.bind(1, &candidates, Some(&secret)), Ok(()));
        assert_eq!(lock(&shared.clients)[&1].session.as_deref(), Some(&*id));
        page(2);
        assert_eq!(
            shared.bind(2, std::slice::from_ref(&other_id), Some(&other_secret)),
            Ok(())
        );
    }

    #[test]
    fn a_session_pushed_out_closes_its_pages() {
        let temp = tempfile::tempdir().unwrap();
        let host = LogHost::new(temp.path());
        let shared = shared(&host);
        let (id, secret) = sign_in(&shared);
        let outbox = Arc::new(client::Outbox::default());
        lock(&shared.clients).insert(
            7,
            PageConn {
                outbox: Arc::clone(&outbox),
                session: None,
            },
        );
        shared
            .bind(7, std::slice::from_ref(&id), Some(&secret))
            .unwrap();
        for _ in 1..MAX_SESSIONS {
            sign_in(&shared);
        }
        assert_eq!(outbox.closing(), None, "closed while its session lives");
        sign_in(&shared);
        assert!(shared.live_sessions(&[&id]).is_empty());
        assert_eq!(outbox.closing(), Some(ws::CLOSE_POLICY));
        assert!(
            host.lines()
                .iter()
                .any(|line| line.contains("1 of its page(s) closed")),
            "{:#?}",
            host.lines()
        );
    }

    #[test]
    fn the_open_file_does_not_outlive_page_stop() {
        let temp = tempfile::tempdir().unwrap();
        let host = LogHost::new(temp.path());
        let server = Server::new();
        let info = server
            .start(Arc::clone(&host) as Arc<dyn Host>, None, None)
            .unwrap();
        let file = open_file(temp.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, info.sign_in.unwrap()).unwrap();
        server.stop("test");
        assert!(!file.exists(), "the key's file outlived page stop");
    }

    #[test]
    fn the_open_file_does_not_outlive_its_key() {
        let temp = tempfile::tempdir().unwrap();
        let file = open_file(temp.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        // A browser already signed in opens it and never trades the key.
        std::fs::write(&file, "http://127.0.0.1:1/#k=abcd").unwrap();
        remove_open_file_after(
            temp.path().to_path_buf(),
            "abcd".to_owned(),
            Duration::from_millis(50),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while file.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!file.exists(), "the file outlived its key");
    }
}
