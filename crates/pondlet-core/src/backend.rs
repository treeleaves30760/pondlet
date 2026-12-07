//! Terminal backends: whatever hosts the agents' terminals.
//!
//! The built-in one runs a PTY per agent in-process. Others wrap a terminal
//! server that is already running and speaks a long-lived protocol - one
//! control stream for commands and events, one output stream per terminal
//! (or one multiplexed stream for all of them) - such as a terminal-server
//! tool's `events` / `attach --stream` pair or tmux's control mode. The trait
//! is shaped so such an adapter maps each method onto messages on streams it
//! already holds: nothing here assumes a process per call, and nothing
//! assumes the backend started the terminals it lists.
//!
//! # Threads, not async
//!
//! Every method is synchronous and the trait is object-safe and
//! `Send + Sync`. Streams are std channels wrapped in [`ByteStream`] and
//! [`EventStream`], so a backend feeds them from its own reader threads and a
//! consumer reads them from its own, with no runtime on either side.
//!
//! # Optional parts
//!
//! [`Capabilities`] says which of the optional methods do something. The
//! default bodies answer [`BackendError::Unsupported`], so a backend
//! implements only what it has.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::launcher::Launch;
use crate::source::StateSource;

/// A terminal's id, assigned by the backend. Opaque: the built-in backend
/// uses `t-<n>`, an adapter may use its server's own ids or paths.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TerminalId(pub String);

impl TerminalId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for TerminalId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for TerminalId {
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

/// A terminal size in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    pub const fn new(cols: u16, rows: u16) -> Self {
        Self { cols, rows }
    }
}

impl Default for Size {
    fn default() -> Self {
        Self::new(120, 32)
    }
}

/// Exactly what to start. `env` is set on top of the backend's own
/// environment and nothing else is added; `argv[0]` is the program, found on
/// the `PATH` it is started with the way the platform's shell finds programs
/// (on Windows, with `PATHEXT`'s extensions), and nothing goes through a
/// shell - except, on Windows, a `.cmd` or `.bat` program, which only
/// `cmd.exe` can run (its arguments quoted for it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSpec {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub size: Size,
}

impl TerminalSpec {
    pub fn from_launch(launch: Launch, size: Size) -> Self {
        Self {
            argv: launch.argv,
            cwd: launch.cwd,
            env: launch.env,
            size,
        }
    }
}

/// A terminal as listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalInfo {
    pub id: TerminalId,
    /// The process the terminal runs, when the backend can tell.
    pub pid: Option<u32>,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub size: Size,
    /// Milliseconds since the unix epoch.
    pub started_at_ms: u64,
}

/// How a terminal's process ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitStatus {
    /// The exit code, when there is one.
    pub code: Option<u32>,
    /// The signal that ended it, on unix, by name.
    pub signal: Option<String>,
    /// Whether it ended because [`Backend::kill`] was called.
    pub killed: bool,
}

/// What changed about a live terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Change {
    Resized { size: Size },
}

/// One event on a backend's event stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum BackendEvent {
    Added {
        id: TerminalId,
        pid: Option<u32>,
    },
    Changed {
        id: TerminalId,
        pid: Option<u32>,
        #[serde(flatten)]
        change: Change,
    },
    /// The terminal is gone. Sent after its output stream has been closed,
    /// so a consumer that saw `removed` has seen all the output there was.
    Removed {
        id: TerminalId,
        pid: Option<u32>,
        exit: Option<ExitStatus>,
    },
}

impl BackendEvent {
    pub fn id(&self) -> &TerminalId {
        match self {
            Self::Added { id, .. } | Self::Changed { id, .. } | Self::Removed { id, .. } => id,
        }
    }
}

/// A backend's event stream. Unbounded: events are rare (one per terminal
/// start, resize and exit). Subscribe *before* [`Backend::list`] to see every
/// terminal exactly once without a gap.
pub type EventStream = Receiver<BackendEvent>;

/// The optional parts a backend has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// A new subscriber gets the recent output ([`ByteStream::replay`]).
    pub replay: bool,
    /// [`Backend::snapshot`]: the current screen.
    pub snapshot: bool,
    /// [`Backend::journal`]: the full output history, by offset.
    pub journal: bool,
    /// [`Backend::children`]: terminals form a tree.
    pub child_tree: bool,
    /// [`Backend::attach_command`]: a command a human runs to attach.
    pub attach_command: bool,
    /// [`Backend::state_source`]: the backend observes agent state.
    pub state_source: bool,
}

/// A screen, as bytes that reproduce it when written to a blank terminal of
/// `size`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub size: Size,
    pub contents: Vec<u8>,
}

/// A piece of a terminal's output history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalChunk {
    /// The offset of `bytes[0]` in the terminal's whole output.
    pub offset: u64,
    pub bytes: Vec<u8>,
    /// The offset just past everything written so far.
    pub end: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendError {
    /// No terminal has that id (any more).
    NotFound(TerminalId),
    /// The backend does not have this optional part.
    Unsupported(&'static str),
    /// The request itself was wrong: an empty argv, a size of zero.
    Invalid(String),
    /// The program could not be started.
    Spawn(String),
    /// Anything else the backend or its server reported.
    Failed(String),
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "no terminal '{id}'"),
            Self::Unsupported(what) => write!(f, "this backend has no {what}"),
            Self::Invalid(message) | Self::Spawn(message) | Self::Failed(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for BackendError {}

/// Hosts terminals. See the module docs for the threading model.
pub trait Backend: Send + Sync {
    /// A short name for messages and configuration (`"pty"`).
    fn name(&self) -> &str;

    fn capabilities(&self) -> Capabilities;

    /// Starts `spec.argv` in a new terminal of `spec.size`. Returns once the
    /// process exists; an `added` event follows on every event stream.
    fn create(&self, spec: &TerminalSpec) -> Result<TerminalInfo, BackendError>;

    /// Follows a terminal's raw output. Any number of subscribers may follow
    /// one terminal; each gets every byte written after it subscribed, and,
    /// with [`Capabilities::replay`], the recent output before that in
    /// [`ByteStream::replay`] with no gap and no overlap between the two.
    fn subscribe(&self, id: &TerminalId) -> Result<ByteStream, BackendError>;

    /// [`Self::subscribe`], and told of every resize of the terminal: an
    /// empty chunk arrives after the [`Change::Resized`] event is sent, so a
    /// follower that also reads the events learns of a new size at once,
    /// whether or not the program prints. A backend that cannot wake its
    /// subscribers gives a plain subscription.
    fn subscribe_resizes(&self, id: &TerminalId) -> Result<ByteStream, BackendError> {
        self.subscribe(id)
    }

    /// Writes raw bytes to the terminal's input, exactly as given.
    fn send(&self, id: &TerminalId, bytes: &[u8]) -> Result<(), BackendError>;

    fn resize(&self, id: &TerminalId, size: Size) -> Result<(), BackendError>;

    /// Ends the terminal's whole process tree: the process and everything it
    /// started. Returns once the kill is issued; `removed` follows when the
    /// terminal is gone.
    fn kill(&self, id: &TerminalId) -> Result<(), BackendError>;

    /// The live terminals.
    fn list(&self) -> Result<Vec<TerminalInfo>, BackendError>;

    /// A new event stream, from now on.
    fn events(&self) -> Result<EventStream, BackendError>;

    /// The current screen. See [`Capabilities::snapshot`].
    fn snapshot(&self, _id: &TerminalId) -> Result<Snapshot, BackendError> {
        Err(BackendError::Unsupported("screen snapshot"))
    }

    /// Output history from offset `from`. See [`Capabilities::journal`].
    fn journal(&self, _id: &TerminalId, _from: u64) -> Result<JournalChunk, BackendError> {
        Err(BackendError::Unsupported("journal"))
    }

    /// The terminals started from inside this one. See
    /// [`Capabilities::child_tree`].
    fn children(&self, _id: &TerminalId) -> Result<Vec<TerminalId>, BackendError> {
        Err(BackendError::Unsupported("child tree"))
    }

    /// An argv a human runs in their own terminal to attach to this one. See
    /// [`Capabilities::attach_command`].
    fn attach_command(&self, _id: &TerminalId) -> Result<Vec<String>, BackendError> {
        Err(BackendError::Unsupported("attach command"))
    }

    /// The backend's own observations of agent state (`osc`, `backend`,
    /// `activity`), keyed by terminal id. See [`Capabilities::state_source`].
    fn state_source(&self) -> Option<Arc<dyn StateSource>> {
        None
    }
}

/// Why a [`ByteStream`] read returned no bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecvError {
    /// Nothing arrived in time; the stream is still open.
    Timeout,
    /// The terminal is gone and every byte has been read.
    Closed,
    /// This subscriber fell too far behind and was dropped. Subscribe again
    /// to resume (with a fresh replay).
    Lagged,
}

struct StreamShared {
    queued: AtomicUsize,
    lagged: AtomicBool,
    limit: usize,
    /// Opened with [`byte_channel_resizes`]: [`ByteSender::wake`] reaches it.
    resizes: bool,
}

/// The receiving end of one subscription to a terminal's output.
pub struct ByteStream {
    /// Output from before the subscription, if the backend keeps any. Read
    /// it first; [`recv`](Self::recv) continues exactly where it ends.
    pub replay: Vec<u8>,
    rx: Mutex<Receiver<Vec<u8>>>,
    shared: Arc<StreamShared>,
}

/// The sending end, held by the backend's reader.
pub struct ByteSender {
    tx: Sender<Vec<u8>>,
    shared: Arc<StreamShared>,
}

/// A subscription channel that holds at most `limit` unread bytes. A
/// subscriber that falls further behind is cut off and told so
/// ([`RecvError::Lagged`]) rather than growing the daemon's memory without
/// bound or slowing the terminal down for every other subscriber.
pub fn byte_channel(replay: Vec<u8>, limit: usize) -> (ByteSender, ByteStream) {
    channel(replay, limit, false)
}

/// [`byte_channel`] for a subscriber told of resizes
/// ([`Backend::subscribe_resizes`]): [`ByteSender::wake`] gives it an empty
/// chunk. No other subscriber ever reads an empty chunk.
pub fn byte_channel_resizes(replay: Vec<u8>, limit: usize) -> (ByteSender, ByteStream) {
    channel(replay, limit, true)
}

fn channel(replay: Vec<u8>, limit: usize, resizes: bool) -> (ByteSender, ByteStream) {
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(StreamShared {
        queued: AtomicUsize::new(0),
        lagged: AtomicBool::new(false),
        limit,
        resizes,
    });
    (
        ByteSender {
            tx,
            shared: Arc::clone(&shared),
        },
        ByteStream {
            replay,
            rx: Mutex::new(rx),
            shared,
        },
    )
}

impl ByteSender {
    /// Queues `chunk`. Returns `false` when this subscriber is gone or has
    /// lagged; the caller should then drop the sender.
    pub fn send(&self, chunk: &[u8]) -> bool {
        if chunk.is_empty() {
            return !self.shared.lagged.load(Ordering::Relaxed);
        }
        if self.shared.lagged.load(Ordering::Relaxed) {
            return false;
        }
        let queued = self.shared.queued.fetch_add(chunk.len(), Ordering::AcqRel) + chunk.len();
        if queued > self.shared.limit {
            self.shared.lagged.store(true, Ordering::Release);
            return false;
        }
        self.tx.send(chunk.to_vec()).is_ok()
    }

    /// After a resize: an empty chunk to a subscriber that asked for them
    /// ([`byte_channel_resizes`]), nothing to any other. Returns `false` as
    /// [`Self::send`] does.
    pub fn wake(&self) -> bool {
        if self.shared.lagged.load(Ordering::Relaxed) {
            return false;
        }
        !self.shared.resizes || self.tx.send(Vec::new()).is_ok()
    }
}

impl ByteStream {
    /// The next chunk, waiting as long as it takes.
    pub fn recv(&self) -> Result<Vec<u8>, RecvError> {
        let received = self.lock().recv();
        self.finish(received.map_err(|_| RecvTimeoutError::Disconnected))
    }

    /// The next chunk, waiting up to `timeout`.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<Vec<u8>, RecvError> {
        let received = self.lock().recv_timeout(timeout);
        self.finish(received)
    }

    /// The next chunk if one is already here.
    pub fn try_recv(&self) -> Result<Vec<u8>, RecvError> {
        let received = self.lock().try_recv().map_err(|error| match error {
            TryRecvError::Empty => RecvTimeoutError::Timeout,
            TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
        });
        self.finish(received)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Receiver<Vec<u8>>> {
        self.rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn finish(&self, received: Result<Vec<u8>, RecvTimeoutError>) -> Result<Vec<u8>, RecvError> {
        match received {
            Ok(chunk) => {
                self.shared.queued.fetch_sub(chunk.len(), Ordering::AcqRel);
                Ok(chunk)
            }
            Err(RecvTimeoutError::Timeout) => Err(RecvError::Timeout),
            Err(RecvTimeoutError::Disconnected) => {
                if self.shared.lagged.load(Ordering::Acquire) {
                    Err(RecvError::Lagged)
                } else {
                    Err(RecvError::Closed)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_delivers_in_order_then_closes() {
        let (tx, rx) = byte_channel(b"before".to_vec(), 1024);
        assert_eq!(rx.replay, b"before");
        assert!(tx.send(b"a"));
        assert!(tx.send(b"bc"));
        drop(tx);
        assert_eq!(rx.recv().unwrap(), b"a");
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), b"bc");
        assert_eq!(rx.recv(), Err(RecvError::Closed));
    }

    #[test]
    fn only_a_subscriber_told_of_resizes_is_woken() {
        let (plain_tx, plain) = byte_channel(Vec::new(), 1024);
        let (told_tx, told) = byte_channel_resizes(Vec::new(), 1024);
        assert!(plain_tx.wake());
        assert!(told_tx.wake());
        assert!(plain_tx.send(b"x"));
        // The plain one reads the output and never an empty chunk.
        assert_eq!(plain.recv().unwrap(), b"x");
        assert_eq!(told.recv().unwrap(), b"");
        drop(told_tx);
        assert_eq!(told.recv(), Err(RecvError::Closed));
    }

    #[test]
    fn a_slow_subscriber_is_cut_off_and_told() {
        let (tx, rx) = byte_channel(Vec::new(), 10);
        assert!(tx.send(&[0; 6]));
        assert!(!tx.send(&[0; 6]), "over the limit");
        assert!(!tx.send(b"x"), "and stays cut off");
        drop(tx);
        // What was queued before the cut is still readable.
        assert_eq!(rx.recv().unwrap().len(), 6);
        assert_eq!(rx.recv(), Err(RecvError::Lagged));
    }

    #[test]
    fn reading_frees_room() {
        let (tx, rx) = byte_channel(Vec::new(), 10);
        for _ in 0..100 {
            assert!(tx.send(&[1; 8]));
            assert_eq!(rx.try_recv().unwrap().len(), 8);
        }
        assert_eq!(rx.try_recv(), Err(RecvError::Timeout));
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(5)),
            Err(RecvError::Timeout)
        );
    }

    #[test]
    fn a_dropped_subscriber_stops_the_sender() {
        let (tx, rx) = byte_channel(Vec::new(), 10);
        drop(rx);
        assert!(!tx.send(b"x"));
    }

    #[test]
    fn events_have_a_stable_wire_shape() {
        let added = BackendEvent::Added {
            id: TerminalId::from("t-1"),
            pid: Some(42),
        };
        assert_eq!(
            serde_json::to_string(&added).unwrap(),
            r#"{"event":"added","id":"t-1","pid":42}"#
        );
        let changed = BackendEvent::Changed {
            id: TerminalId::from("t-1"),
            pid: Some(42),
            change: Change::Resized {
                size: Size::new(100, 30),
            },
        };
        assert_eq!(
            serde_json::to_string(&changed).unwrap(),
            r#"{"event":"changed","id":"t-1","pid":42,"change":"resized","size":{"cols":100,"rows":30}}"#
        );
        let removed = BackendEvent::Removed {
            id: TerminalId::from("t-1"),
            pid: Some(42),
            exit: Some(ExitStatus {
                code: Some(7),
                signal: None,
                killed: false,
            }),
        };
        assert_eq!(
            serde_json::to_string(&removed).unwrap(),
            r#"{"event":"removed","id":"t-1","pid":42,"exit":{"code":7,"signal":null,"killed":false}}"#
        );
        assert_eq!(removed.id().as_str(), "t-1");
    }

    /// A backend with only the required parts: proves the trait is
    /// object-safe and that the optional parts default to `Unsupported`.
    struct Nothing;

    impl Backend for Nothing {
        fn name(&self) -> &str {
            "nothing"
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }
        fn create(&self, _: &TerminalSpec) -> Result<TerminalInfo, BackendError> {
            Err(BackendError::Spawn("no".to_owned()))
        }
        fn subscribe(&self, id: &TerminalId) -> Result<ByteStream, BackendError> {
            Err(BackendError::NotFound(id.clone()))
        }
        fn send(&self, id: &TerminalId, _: &[u8]) -> Result<(), BackendError> {
            Err(BackendError::NotFound(id.clone()))
        }
        fn resize(&self, id: &TerminalId, _: Size) -> Result<(), BackendError> {
            Err(BackendError::NotFound(id.clone()))
        }
        fn kill(&self, id: &TerminalId) -> Result<(), BackendError> {
            Err(BackendError::NotFound(id.clone()))
        }
        fn list(&self) -> Result<Vec<TerminalInfo>, BackendError> {
            Ok(Vec::new())
        }
        fn events(&self) -> Result<EventStream, BackendError> {
            Ok(mpsc::channel().1)
        }
    }

    #[test]
    fn optional_parts_default_to_unsupported() {
        let backend: Arc<dyn Backend> = Arc::new(Nothing);
        let id = TerminalId::from("t-1");
        assert!(matches!(
            backend.snapshot(&id),
            Err(BackendError::Unsupported(_))
        ));
        assert!(matches!(
            backend.journal(&id, 0),
            Err(BackendError::Unsupported(_))
        ));
        assert!(matches!(
            backend.children(&id),
            Err(BackendError::Unsupported(_))
        ));
        assert!(matches!(
            backend.attach_command(&id),
            Err(BackendError::Unsupported(_))
        ));
        assert!(backend.state_source().is_none());
        // Usable from another thread.
        let shared = Arc::clone(&backend);
        std::thread::spawn(move || shared.list().unwrap())
            .join()
            .unwrap();
    }
}
