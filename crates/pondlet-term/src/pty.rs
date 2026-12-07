//! The built-in backend: one in-process PTY per terminal (ConPTY on
//! Windows), via `portable-pty`.
//!
//! Each terminal has two threads of its own and no others: a reader that
//! drains the PTY into the replay buffer and every subscriber (and watches
//! the bytes for OSC 7501 and activity), and a waiter that reaps the process
//! and retires the terminal. Nothing spawns a process except `create`.
//!
//! # Late subscribers: bounded replay
//!
//! The backend keeps the last [`PtyOptions::replay_bytes`] of each
//! terminal's output. A new subscriber gets that as
//! [`ByteStream::replay`] and then every later byte, with no gap and no
//! overlap: the copy and the registration happen under one lock. Replaying
//! raw bytes into a fresh terminal emulator reproduces the screen well for
//! line-oriented programs and approximately for full-screen ones (a TUI that
//! drew its frame more than the replay size ago is redrawn on its next
//! update); an exact screen would need a terminal emulator in the daemon,
//! which this backend deliberately does not have ([`Capabilities::snapshot`]
//! is false).

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use pondlet_core::{
    Backend, BackendError, BackendEvent, ByteSender, ByteStream, Capabilities, Change, EventStream,
    ExitStatus, Observation, ObservationSink, Size, Source, SourceError, StateSource, TerminalId,
    TerminalInfo, TerminalSpec, byte_channel, byte_channel_resizes, now_ms,
};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::osc::OscParser;
use crate::tree::ProcessTree;

/// Tuning for [`PtyBackend`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtyOptions {
    /// How much recent output each terminal keeps for late subscribers.
    pub replay_bytes: usize,
    /// How many unread bytes a subscriber may hold before it is cut off
    /// ([`pondlet_core::RecvError::Lagged`]).
    pub subscriber_limit: usize,
    /// The least time between two `activity` observations of one terminal.
    /// Output in between is not reported on its own, so the last output
    /// before a pause may be reported up to this much early - well inside the
    /// three-second activity window.
    pub activity_interval: Duration,
    /// How long to wait, after a process exits, for its last output to be
    /// read before the terminal is retired anyway (a background process may
    /// hold the PTY open on Unix).
    pub drain_grace: Duration,
}

impl Default for PtyOptions {
    fn default() -> Self {
        Self {
            replay_bytes: 256 * 1024,
            subscriber_limit: 8 * 1024 * 1024,
            activity_interval: Duration::from_millis(250),
            drain_grace: Duration::from_secs(5),
        }
    }
}

struct Output {
    ring: VecDeque<u8>,
    subscribers: Vec<ByteSender>,
    closed: bool,
}

struct Terminal {
    id: TerminalId,
    info: Mutex<TerminalInfo>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    tree: Mutex<Option<ProcessTree>>,
    output: Mutex<Output>,
    killed: AtomicBool,
    last_output_ms: AtomicU64,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Terminal {
    fn pid(&self) -> Option<u32> {
        lock(&self.info).pid
    }

    /// Appends to the replay ring and hands the chunk to every subscriber,
    /// dropping the ones that are gone or too far behind.
    fn publish(&self, chunk: &[u8], replay_bytes: usize) {
        let mut output = lock(&self.output);
        output.ring.extend(chunk);
        let excess = output.ring.len().saturating_sub(replay_bytes);
        output.ring.drain(..excess);
        output
            .subscribers
            .retain(|subscriber| subscriber.send(chunk));
    }

    fn close_output(&self) {
        let mut output = lock(&self.output);
        output.closed = true;
        output.subscribers.clear();
    }
}

struct Inner {
    options: PtyOptions,
    next_id: AtomicU64,
    terminals: Mutex<BTreeMap<TerminalId, Arc<Terminal>>>,
    listeners: Mutex<Vec<Sender<BackendEvent>>>,
    sink: Mutex<Option<Arc<dyn ObservationSink>>>,
    /// *(step 5)* The last output and size of the terminals retired most
    /// recently, so the screen a program left when it exited can still be
    /// read ([`PtyBackend::final_output`]). Bounded: [`ENDED_KEPT`]
    /// terminals, [`ENDED_BYTES`] each.
    ended: Mutex<VecDeque<(TerminalId, Vec<u8>, Size)>>,
}

/// How many retired terminals keep their last output.
pub const ENDED_KEPT: usize = 32;

/// How much of a retired terminal's output is kept.
pub const ENDED_BYTES: usize = 64 * 1024;

impl Inner {
    fn emit(&self, event: BackendEvent) {
        lock(&self.listeners).retain(|listener| listener.send(event.clone()).is_ok());
    }

    fn sink(&self) -> Option<Arc<dyn ObservationSink>> {
        lock(&self.sink).clone()
    }

    fn terminal(&self, id: &TerminalId) -> Result<Arc<Terminal>, BackendError> {
        lock(&self.terminals)
            .get(id)
            .cloned()
            .ok_or_else(|| BackendError::NotFound(id.clone()))
    }
}

/// The built-in PTY backend. Dropping it kills every terminal it still has.
pub struct PtyBackend {
    inner: Arc<Inner>,
}

impl Default for PtyBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl PtyBackend {
    pub fn new() -> Self {
        Self::with_options(PtyOptions::default())
    }

    pub fn with_options(options: PtyOptions) -> Self {
        Self {
            inner: Arc::new(Inner {
                options,
                next_id: AtomicU64::new(1),
                terminals: Mutex::new(BTreeMap::new()),
                listeners: Mutex::new(Vec::new()),
                sink: Mutex::new(None),
                ended: Mutex::new(VecDeque::new()),
            }),
        }
    }

    /// Kills every terminal and waits up to `timeout` for all of them to be
    /// gone. Returns whether they all were.
    pub fn shutdown(&self, timeout: Duration) -> bool {
        let events = self.subscribe_events();
        let ids: Vec<TerminalId> = lock(&self.inner.terminals).keys().cloned().collect();
        for id in &ids {
            let _ = self.kill(id);
        }
        let deadline = Instant::now() + timeout;
        while !lock(&self.inner.terminals).is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            // Woken by each `removed`; the timeout only bounds the wait.
            let _ = events.recv_timeout(left.min(Duration::from_millis(500)));
        }
        true
    }

    /// *(step 5)* What a retired terminal last showed: the tail of its
    /// output and its size, for one of the [`ENDED_KEPT`] terminals retired
    /// most recently. `None` for a terminal still running, or one retired
    /// longer ago.
    pub fn final_output(&self, id: &TerminalId) -> Option<(Vec<u8>, Size)> {
        lock(&self.inner.ended)
            .iter()
            .find(|(ended, _, _)| ended == id)
            .map(|(_, bytes, size)| (bytes.clone(), *size))
    }

    fn subscribe_events(&self) -> EventStream {
        let (tx, rx) = mpsc::channel();
        lock(&self.inner.listeners).push(tx);
        rx
    }
}

impl Drop for PtyBackend {
    fn drop(&mut self) {
        for terminal in lock(&self.inner.terminals).values() {
            terminal.killed.store(true, Ordering::SeqCst);
            if let Some(tree) = lock(&terminal.tree).as_ref() {
                let _ = tree.kill();
            } else {
                let _ = lock(&terminal.killer).kill();
            }
        }
    }
}

/// A variable to set for the program, beyond the spec's.
type ExtraVar = Option<(String, String)>;

/// *(Windows)* The argument vector to start for `spec`: its program found
/// as a shell finds it, in the `PATH` and `PATHEXT` it will be started with
/// (see [`crate::program`]); a batch file is run by `cmd.exe`, its command
/// line in the variable returned with it. The spec's own `argv` is what the
/// terminal reports.
#[cfg(windows)]
fn program_argv(spec: &TerminalSpec) -> Result<(Vec<String>, ExtraVar), BackendError> {
    use crate::program::{self, Found};
    let name = &spec.argv[0];
    let cannot = |why: String| BackendError::Spawn(format!("cannot start {name:?}: {why}"));
    let found = program::resolve(
        name,
        &spec.cwd,
        program::lookup(&spec.env, "PATH").as_deref(),
        program::lookup(&spec.env, "PATHEXT").as_deref(),
    )
    .map_err(cannot)?;
    match found {
        Found::Direct(path) => {
            let mut argv = spec.argv.clone();
            argv[0] = path.to_string_lossy().into_owned();
            Ok((argv, None))
        }
        Found::Batch(script) => {
            let line = program::batch_line(&script, &spec.argv[1..]).map_err(cannot)?;
            Ok((
                program::batch_argv(&program::command_interpreter()),
                Some((program::batch_line_var(), line)),
            ))
        }
    }
}

/// *(Unix)* The spec's own argument vector: `portable-pty` searches `PATH`
/// as `execvp` does.
#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
fn program_argv(spec: &TerminalSpec) -> Result<(Vec<String>, ExtraVar), BackendError> {
    Ok((spec.argv.clone(), None))
}

fn pty_size(size: Size) -> PtySize {
    PtySize {
        rows: size.rows,
        cols: size.cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

impl Backend for PtyBackend {
    fn name(&self) -> &str {
        "pty"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            replay: true,
            state_source: true,
            ..Capabilities::default()
        }
    }

    fn create(&self, spec: &TerminalSpec) -> Result<TerminalInfo, BackendError> {
        if spec.argv.first().is_none_or(|program| program.is_empty()) {
            return Err(BackendError::Invalid("argv must name a program".to_owned()));
        }
        if spec.size.cols == 0 || spec.size.rows == 0 {
            return Err(BackendError::Invalid(
                "a terminal needs at least one row and one column".to_owned(),
            ));
        }
        let pair = native_pty_system()
            .openpty(pty_size(spec.size))
            .map_err(|error| BackendError::Failed(format!("cannot open a PTY: {error:#}")))?;
        let (argv, batch) = program_argv(spec)?;
        let mut command = CommandBuilder::from_argv(argv.iter().map(OsString::from).collect());
        // Exactly this process's environment plus the spec's variables:
        // portable-pty's default base environment also folds in values from
        // elsewhere (the registry, on Windows), which would make the child's
        // environment differ from what the caller asked for.
        command.env_clear();
        for (key, value) in std::env::vars_os() {
            command.env(key, value);
        }
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        if let Some((key, line)) = &batch {
            command.env(key, line);
        }
        command.cwd(&spec.cwd);
        let mut child = pair.slave.spawn_command(command).map_err(|error| {
            BackendError::Spawn(format!("cannot start {:?}: {error:#}", spec.argv[0]))
        })?;
        // The slave end belongs to the child now; holding it would keep the
        // PTY open after the child exits.
        drop(pair.slave);
        let pid = child.process_id();
        let tree = pid.and_then(|pid| ProcessTree::adopt(pid).ok());
        let reader = pair.master.try_clone_reader();
        let writer = pair.master.take_writer();
        let (reader, writer) = match (reader, writer) {
            (Ok(reader), Ok(writer)) => (reader, writer),
            (Err(error), _) | (_, Err(error)) => {
                let _ = child.kill();
                return Err(BackendError::Failed(format!(
                    "cannot attach to the PTY: {error:#}"
                )));
            }
        };
        let id = TerminalId(format!(
            "t-{}",
            self.inner.next_id.fetch_add(1, Ordering::Relaxed)
        ));
        let info = TerminalInfo {
            id: id.clone(),
            pid,
            argv: spec.argv.clone(),
            cwd: spec.cwd.clone(),
            size: spec.size,
            started_at_ms: now_ms(),
        };
        let terminal = Arc::new(Terminal {
            id: id.clone(),
            info: Mutex::new(info.clone()),
            master: Mutex::new(Some(pair.master)),
            writer: Mutex::new(Some(writer)),
            killer: Mutex::new(child.clone_killer()),
            tree: Mutex::new(tree),
            output: Mutex::new(Output {
                ring: VecDeque::new(),
                subscribers: Vec::new(),
                closed: false,
            }),
            killed: AtomicBool::new(false),
            last_output_ms: AtomicU64::new(0),
        });
        lock(&self.inner.terminals).insert(id.clone(), Arc::clone(&terminal));
        self.inner.emit(BackendEvent::Added {
            id: id.clone(),
            pid,
        });

        let (drained_tx, drained_rx) = mpsc::channel::<()>();
        let weak = Arc::downgrade(&self.inner);
        let options = self.inner.options;
        {
            let terminal = Arc::clone(&terminal);
            let weak = Weak::clone(&weak);
            thread::Builder::new()
                .name(format!("pty-read-{id}"))
                .spawn(move || {
                    read_loop(reader, &terminal, &weak, options);
                    let _ = drained_tx.send(());
                })
                .map_err(|error| BackendError::Failed(format!("cannot start a reader: {error}")))?;
        }
        thread::Builder::new()
            .name(format!("pty-wait-{id}"))
            .spawn(move || {
                let status = child.wait();
                // *(Unix)* The process is gone and reaped: what it left in
                // its group goes now, while the group id still names only
                // that (see `tree`). On Windows the job, kept until the
                // output is drained below, ends it.
                #[cfg(unix)]
                drop(lock(&terminal.tree).take());
                let exit = status.ok().map(|status| ExitStatus {
                    code: Some(status.exit_code()),
                    signal: status.signal().map(str::to_owned),
                    killed: terminal.killed.load(Ordering::SeqCst),
                });
                // Close our side of the PTY: ConPTY keeps its output pipe
                // open until the pseudo console is closed, so the reader
                // would never see the end otherwise.
                lock(&terminal.writer).take();
                lock(&terminal.master).take();
                let _ = drained_rx.recv_timeout(options.drain_grace);
                terminal.close_output();
                // Ends anything the process left running (see `tree`): on
                // Windows the job closes; on Unix it went above.
                lock(&terminal.tree).take();
                if let Some(inner) = weak.upgrade() {
                    {
                        let output = lock(&terminal.output);
                        let skip = output.ring.len().saturating_sub(ENDED_BYTES);
                        let tail: Vec<u8> = output.ring.iter().skip(skip).copied().collect();
                        let size = lock(&terminal.info).size;
                        let mut ended = lock(&inner.ended);
                        if ended.len() >= ENDED_KEPT {
                            ended.pop_front();
                        }
                        ended.push_back((terminal.id.clone(), tail, size));
                    }
                    lock(&inner.terminals).remove(&terminal.id);
                    inner.emit(BackendEvent::Removed {
                        id: terminal.id.clone(),
                        pid: terminal.pid(),
                        exit,
                    });
                }
            })
            .map_err(|error| BackendError::Failed(format!("cannot start a waiter: {error}")))?;
        Ok(info)
    }

    fn subscribe(&self, id: &TerminalId) -> Result<ByteStream, BackendError> {
        let terminal = self.inner.terminal(id)?;
        let mut output = lock(&terminal.output);
        if output.closed {
            return Err(BackendError::NotFound(id.clone()));
        }
        let replay: Vec<u8> = output.ring.iter().copied().collect();
        let (sender, stream) = byte_channel(replay, self.inner.options.subscriber_limit);
        output.subscribers.push(sender);
        Ok(stream)
    }

    fn subscribe_resizes(&self, id: &TerminalId) -> Result<ByteStream, BackendError> {
        let terminal = self.inner.terminal(id)?;
        let mut output = lock(&terminal.output);
        if output.closed {
            return Err(BackendError::NotFound(id.clone()));
        }
        let replay: Vec<u8> = output.ring.iter().copied().collect();
        let (sender, stream) = byte_channel_resizes(replay, self.inner.options.subscriber_limit);
        output.subscribers.push(sender);
        Ok(stream)
    }

    fn send(&self, id: &TerminalId, bytes: &[u8]) -> Result<(), BackendError> {
        let terminal = self.inner.terminal(id)?;
        let mut writer = lock(&terminal.writer);
        let writer = writer
            .as_mut()
            .ok_or_else(|| BackendError::NotFound(id.clone()))?;
        writer
            .write_all(bytes)
            .and_then(|()| writer.flush())
            .map_err(|error| BackendError::Failed(format!("cannot write to {id}: {error}")))
    }

    fn resize(&self, id: &TerminalId, size: Size) -> Result<(), BackendError> {
        if size.cols == 0 || size.rows == 0 {
            return Err(BackendError::Invalid(
                "a terminal needs at least one row and one column".to_owned(),
            ));
        }
        let terminal = self.inner.terminal(id)?;
        {
            let master = lock(&terminal.master);
            let master = master
                .as_ref()
                .ok_or_else(|| BackendError::NotFound(id.clone()))?;
            master
                .resize(pty_size(size))
                .map_err(|error| BackendError::Failed(format!("cannot resize {id}: {error:#}")))?;
        }
        lock(&terminal.info).size = size;
        self.inner.emit(BackendEvent::Changed {
            id: id.clone(),
            pid: terminal.pid(),
            change: Change::Resized { size },
        });
        // After the event: a follower woken here finds it waiting.
        lock(&terminal.output).subscribers.retain(ByteSender::wake);
        Ok(())
    }

    fn kill(&self, id: &TerminalId) -> Result<(), BackendError> {
        let terminal = self.inner.terminal(id)?;
        terminal.killed.store(true, Ordering::SeqCst);
        let by_tree = lock(&terminal.tree).as_ref().map(ProcessTree::kill);
        match by_tree {
            Some(Ok(())) => Ok(()),
            // No tree (the process exited before it could be adopted) or the
            // tree kill failed: fall back to the process itself.
            _ => lock(&terminal.killer)
                .kill()
                .or_else(|error| {
                    // Already gone is what we wanted.
                    if crate::tree::is_alive(terminal.pid().unwrap_or(0)) {
                        Err(error)
                    } else {
                        Ok(())
                    }
                })
                .map_err(|error| BackendError::Failed(format!("cannot kill {id}: {error}"))),
        }
    }

    fn list(&self) -> Result<Vec<TerminalInfo>, BackendError> {
        Ok(lock(&self.inner.terminals)
            .values()
            .map(|terminal| lock(&terminal.info).clone())
            .collect())
    }

    fn events(&self) -> Result<EventStream, BackendError> {
        Ok(self.subscribe_events())
    }

    fn state_source(&self) -> Option<Arc<dyn StateSource>> {
        Some(Arc::new(PtyStateSource {
            inner: Arc::downgrade(&self.inner),
        }))
    }
}

fn read_loop(
    mut reader: Box<dyn Read + Send>,
    terminal: &Terminal,
    inner: &Weak<Inner>,
    options: PtyOptions,
) {
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut osc = OscParser::new();
    let mut last_activity: Option<Instant> = None;
    let mut handshake = Handshake::new(cfg!(windows));
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let (chunk, answer) = handshake.filter(&buffer[..read]);
        if answer && let Some(writer) = lock(&terminal.writer).as_mut() {
            let _ = writer.write_all(CURSOR_REPLY).and_then(|()| writer.flush());
        }
        if chunk.is_empty() {
            continue;
        }
        let chunk = &chunk[..];
        let at = now_ms();
        terminal.last_output_ms.store(at, Ordering::Relaxed);
        let reports = osc.feed(chunk);
        terminal.publish(chunk, options.replay_bytes);

        let Some(inner) = inner.upgrade() else {
            continue;
        };
        let Some(sink) = inner.sink() else {
            continue;
        };
        for report in reports {
            sink.observe(Observation::new(terminal.id.as_str(), report.state, Source::Osc).at(at));
        }
        let due = last_activity.is_none_or(|last| last.elapsed() >= options.activity_interval);
        if due {
            last_activity = Some(Instant::now());
            sink.observe(
                Observation::new(
                    terminal.id.as_str(),
                    pondlet_core::AgentState::Working,
                    Source::Activity,
                )
                .at(at),
            );
        }
    }
}

/// ConPTY's start-up handshake.
///
/// portable-pty creates the pseudo console with `PSEUDOCONSOLE_INHERIT_CURSOR`,
/// so ConPTY's very first output is a cursor-position request (`ESC [ 6 n`)
/// and it draws nothing - the program's output included - until a terminal
/// answers. A headless backend has no terminal to answer, so it answers this
/// one request itself (`ESC [ 1 ; 1 R`: top-left, a fresh screen) and keeps
/// it out of the stream, where a client attaching later would otherwise
/// answer it a second time into the program's input. Only that first request
/// is handled: one a program makes later is for whoever is attached.
struct Handshake {
    pending: bool,
    /// The start of the output, while it might still be a split request.
    held: Vec<u8>,
}

const CURSOR_REQUEST: &[u8] = b"\x1b[6n";
const CURSOR_REPLY: &[u8] = b"\x1b[1;1R";

impl Handshake {
    fn new(pending: bool) -> Self {
        Self {
            pending,
            held: Vec::new(),
        }
    }

    /// The bytes to publish, and whether to answer the request now.
    fn filter(&mut self, chunk: &[u8]) -> (Vec<u8>, bool) {
        if !self.pending {
            return (chunk.to_vec(), false);
        }
        self.held.extend_from_slice(chunk);
        if self.held.starts_with(CURSOR_REQUEST) {
            self.pending = false;
            let mut rest = std::mem::take(&mut self.held);
            rest.drain(..CURSOR_REQUEST.len());
            return (rest, true);
        }
        if CURSOR_REQUEST.starts_with(&self.held) {
            // A request split across reads: wait for the rest of it.
            return (Vec::new(), false);
        }
        // The output did not open with the request: no handshake to answer.
        self.pending = false;
        (std::mem::take(&mut self.held), false)
    }
}

/// The backend's `osc` and `activity` observations, keyed by terminal id.
struct PtyStateSource {
    inner: Weak<Inner>,
}

impl StateSource for PtyStateSource {
    fn provides(&self) -> Vec<Source> {
        vec![Source::Osc, Source::Activity]
    }

    fn start(&self, sink: Arc<dyn ObservationSink>) -> Result<(), SourceError> {
        let inner = self
            .inner
            .upgrade()
            .ok_or_else(|| SourceError::Failed("the backend is gone".to_owned()))?;
        let mut slot = lock(&inner.sink);
        if slot.is_some() {
            return Err(SourceError::AlreadyStarted);
        }
        *slot = Some(sink);
        Ok(())
    }

    fn stop(&self) {
        if let Some(inner) = self.inner.upgrade() {
            lock(&inner.sink).take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_up_request_is_answered_once_and_kept_out_of_the_stream() {
        let mut handshake = Handshake::new(true);
        assert_eq!(handshake.filter(b"[6nhello"), (b"hello".to_vec(), true));
        // A later request is the program's, for whoever is attached.
        assert_eq!(handshake.filter(b"[6n"), (b"[6n".to_vec(), false));
    }

    #[test]
    fn a_split_request_is_held_until_complete() {
        let mut handshake = Handshake::new(true);
        assert_eq!(handshake.filter(b"["), (Vec::new(), false));
        assert_eq!(handshake.filter(b"6"), (Vec::new(), false));
        assert_eq!(handshake.filter(b"nx"), (b"x".to_vec(), true));
    }

    #[test]
    fn output_without_the_request_passes_untouched() {
        let mut handshake = Handshake::new(true);
        assert_eq!(handshake.filter(b"[31mred"), (b"[31mred".to_vec(), false));
        assert_eq!(handshake.filter(b"[6n"), (b"[6n".to_vec(), false));
        let mut off = Handshake::new(false);
        assert_eq!(off.filter(b"[6n"), (b"[6n".to_vec(), false));
    }
}
