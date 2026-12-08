//! `serve`: the per-user daemon for one config directory.
//!
//! It owns the workspaces that are up, their agents' terminals (through the
//! [`Backend`] trait; the built-in PTY backend), every agent's state, the
//! event bus and the boards, and it decides every request against
//! [`pondlet_core::may`].
//!
//! # Threads
//!
//! No async runtime: a thread accepts connections and one thread serves each
//! connection. Each terminal has the backend's own reader and waiter, plus a
//! watcher here that follows its output for the modes the program switches
//! (bracketed paste) and when it last wrote. One thread turns the backend's
//! events (a terminal gone) into registry changes; one clock thread sleeps
//! until the next moment something can change without an event (an
//! `activity` state going quiet, the idle deadline) - and with nothing
//! pending, it sleeps without a deadline. Nothing here spawns a process
//! except [`Backend::create`] when `up` starts an agent.
//!
//! # State
//!
//! Observations from the backend's state source (`osc`, `activity`) arrive
//! keyed by terminal; the sink re-keys them to `<workspace>/<agent>` through
//! the terminal map and applies them with the precedence and hold rules of
//! [`pondlet_core::state`]. An observation for a terminal not mapped yet
//! (output racing `up`'s bookkeeping) is held and applied once it is.
//!
//! # Topology (step 4)
//!
//! Mail, reports, channels and wires are in [`topology`]; the delivery rule
//! that types mail into a prompt is in [`delivery`]; adding, removing,
//! stopping and starting agents at run time in [`agents`]; workflow runs in
//! [`runs`]. Delivery wakes on events only - a state the program announced,
//! mail arriving, the end of a quiet period it asked the clock for - so mail
//! waiting for a busy agent costs nothing until the agent says it is free.

mod agents;
mod briefing;
mod conductor;
mod delivery;
mod hooks;
/// *(step 6, mods)* Running mods' actions, event hooks and panels.
mod mods;
mod page;
mod preview;
mod runs;
mod topology;

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use pondlet_core::board::{BoardMode, Boards};
use pondlet_core::bus::{Event, EventBus, Topic};
use pondlet_core::event_log::{EventLog, StateRecord};
use pondlet_core::file_lock::FileLock;
use pondlet_core::mail::{MailBook, MailStatus, Via};
use pondlet_core::paths::canonical;
use pondlet_core::scope::Member;
use pondlet_core::state::{ACTIVITY_WINDOW_MS, Observed, Published, roll_up};
use pondlet_core::team::{AgentSpec, Start};
use pondlet_core::{
    APP, Action, AgentState, AgentStates, Backend, BackendError, BackendEvent, ExitStatus,
    Observation, ObservationSink, RecvError, Refusal, Scope, Size, Source, Team, TerminalId,
    TerminalSpec, Topology, Workspace, WorkspaceStore, env_var, may, now_ms,
};
use pondlet_term::PtyBackend;
use pondlet_term::modes::ModeTracker;
use serde_json::{Value, json};

use crate::client::{protocol_mismatch, read_frame, write_frame};
use crate::endpoint::{self, Conn, Endpoint, Listener};
use crate::files::{self, Logger, ServeState};
use crate::protocol::{
    AgentView, BoardData, ClientFrame, DownData, ErrorBody, HooksView, Inbox, LsData, MessageView,
    NotStarted, PROTOCOL, RawData, Request, ScopeInfo, ServeInfo, ServerFrame, UpData, Wakes,
    WorkspaceView, code,
};
use crate::util::{b64_decode, b64_encode, random_token, same_secret};

/// How long an on-demand daemon waits, with no agent running and no client
/// connected, before it exits. `<APP>_SERVE_IDLE_MS` overrides it.
pub const DEFAULT_IDLE: Duration = Duration::from_secs(300);

/// How long `down` and a stop wait for terminals to be gone.
const TERMINAL_GRACE: Duration = Duration::from_secs(120);

/// How long a stop waits for the brain calls and mod commands it ended to
/// be gone: a brain is abandoned 10 s after its kill and its output read for
/// at most 2 s more (`conductor`), a mod's pipes for at most 5 s.
const CALLS_GRACE: Duration = Duration::from_secs(20);

/// The most observations held for one terminal not mapped yet.
const MAX_UNMAPPED: usize = 64;

/// The largest terminal a client may ask for: the page's `resize` limits
/// (`daemon/page.rs`), applied to every size a client sends (`attach`, an
/// attached client's `resize` frame). A screen is cols x rows cells, so an
/// unbounded size would let one client make the next `peek` build billions.
pub(crate) const MAX_COLS: u16 = 1000;
pub(crate) const MAX_ROWS: u16 = 500;

/// A size a client sent, clamped to 2..=[`MAX_COLS`] x 2..=[`MAX_ROWS`];
/// `None` for 0 in either (the client did not say).
fn client_size(cols: u16, rows: u16) -> Option<Size> {
    (cols > 0 && rows > 0).then(|| Size::new(cols.clamp(2, MAX_COLS), rows.clamp(2, MAX_ROWS)))
}

/// How the daemon was started.
#[derive(Debug, Clone)]
pub struct Options {
    pub config_dir: PathBuf,
    /// Started by a command that needed it: exits after `idle` with nothing
    /// running and nobody connected.
    pub on_demand: bool,
    pub idle: Duration,
    /// When `main` started, for the time-to-ready figure.
    pub main_started: Instant,
    /// Test hook: answer `stop` but do not stop, so the client's forced
    /// stop can be exercised. `<APP>_SERVE_TEST_IGNORE_STOP=1`.
    pub ignore_stop: bool,
    /// Test hook: once stopping, refuse every connection and request but
    /// do not exit, so what a client does with a daemon that is going can
    /// be exercised. `<APP>_SERVE_TEST_HOLD_STOP=1`.
    pub hold_stop: bool,
    /// Test hook: a request with this op panics its connection's thread.
    /// `<APP>_SERVE_TEST_PANIC_ON=<op>`.
    pub panic_on: Option<String>,
}

/// How long a connection with the credential of an agent being started
/// waits for the agent to be recorded. `up` records its agents once the last
/// has started, and creating a process can take seconds each on a loaded
/// machine. The hold is longer than `pondlet hook`'s own 2 s on purpose: the
/// hook is not the only client with that credential - every `pondlet`
/// command the agent runs (`report`, `send`, `board`) carries it and waits
/// for its answer without such a box - so the server waits as long as a
/// start can take, and a hook simply stops waiting first. A daemon that is
/// stopping ends every hold at once.
const STARTING_HOLD: Duration = Duration::from_secs(30);

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `<workspace id>/<agent>`: the key of an agent's state cell.
fn state_key(workspace: &str, agent: &str) -> String {
    format!("{workspace}/{agent}")
}

/// Who is calling.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Caller {
    User,
    Agent {
        workspace: String,
        agent: String,
    },
    /// *(step 6, mods)* A mod's command, by its scoped credential.
    Mod {
        workspace: Option<String>,
        mod_id: String,
        permissions: Vec<pondlet_core::mods::Permission>,
    },
}

impl Caller {
    fn scope(&self) -> Scope {
        match self {
            Self::User => Scope::User,
            Self::Agent { agent, .. } => Scope::Agent(agent.clone()),
            Self::Mod {
                mod_id,
                permissions,
                ..
            } => Scope::Mod(pondlet_core::ModGrant {
                id: mod_id.clone(),
                permissions: permissions.clone(),
            }),
        }
    }

    fn name(&self) -> String {
        match self {
            Self::User => "user".to_owned(),
            Self::Agent { agent, .. } => agent.clone(),
            Self::Mod { mod_id, .. } => format!("mod:{mod_id}"),
        }
    }
}

/// What a terminal's output says about the program's terminal modes, and
/// when it was last written to or typed into.
#[derive(Default)]
struct Modes {
    bracketed_paste: AtomicBool,
    last_output_ms: AtomicU64,
    /// The last time anything was typed into the terminal - by a person
    /// attached, by `send --raw`, or by a delivery. The delivery gate's
    /// "nothing typed since" reads it.
    last_typed_ms: AtomicU64,
    /// *(wp22a)* Output came after the last typing. Exact where the two
    /// millisecond times can tie: a shell echoes Enter within the same ms.
    output_since_typed: AtomicBool,
    /// *(wp22a)* The delivery gate is closed for a reason output ends: the
    /// terminal's next output looks at it again (`Daemon::output_kick`).
    kick_on_output: AtomicBool,
    /// Who may write to the terminal now. A delivery is one unit: from its
    /// paste to its Enter no other writer gets in between (design 6.2).
    input: Mutex<Input>,
    /// *(step 17)* While a delivery is stuck (its text typed, not shown, no
    /// Enter): what wakes it when anyone types into the terminal.
    stuck_wake: Mutex<Option<std::sync::mpsc::Sender<StuckWake>>>,
}

/// *(step 17)* What wakes a stuck delivery (design 6.2): the terminal's
/// output, its replay after a subscriber fell behind, typing, or its end.
pub(crate) enum StuckWake {
    Output(Vec<u8>),
    Reset(Vec<u8>),
    Typed,
    Gone,
}

/// [`Modes::input`]: a delivery between its paste and its Enter, and what
/// other writers typed meanwhile, written right after that Enter.
#[derive(Default)]
struct Input {
    delivering: bool,
    held: Vec<u8>,
}

/// The most a person or `send --raw` can type while one delivery is being
/// submitted (the wait for its text to show, at most `NOT_SEEN_MS`).
const MAX_HELD: usize = 64 * 1024;

impl Modes {
    fn typed_now(&self) {
        self.last_typed_ms.fetch_max(now_ms(), Ordering::SeqCst);
        self.output_since_typed.store(false, Ordering::SeqCst);
    }

    /// Typing by anyone but a delivery: a person attached, `send --raw`.
    /// While a delivery is between its paste and its Enter the bytes are
    /// held and written right after that Enter, so they are never glued
    /// onto the delivered message. Returns whether they were held.
    fn type_in(
        &self,
        backend: &PtyBackend,
        terminal: &TerminalId,
        bytes: &[u8],
    ) -> Result<bool, BackendError> {
        let typed = self.type_in_now(backend, terminal, bytes);
        if let Some(wake) = lock(&self.stuck_wake).as_ref() {
            let _ = wake.send(StuckWake::Typed);
        }
        typed
    }

    fn type_in_now(
        &self,
        backend: &PtyBackend,
        terminal: &TerminalId,
        bytes: &[u8],
    ) -> Result<bool, BackendError> {
        let mut input = lock(&self.input);
        if input.delivering {
            if input.held.len() + bytes.len() > MAX_HELD {
                return Err(BackendError::Failed(format!(
                    "{terminal} is taking a delivered message; at most {} KiB can wait for it",
                    MAX_HELD / 1024
                )));
            }
            self.typed_now();
            input.held.extend_from_slice(bytes);
            return Ok(true);
        }
        self.typed_now();
        backend.send(terminal, bytes).map(|()| false)
    }

    /// A delivery's paste: from here until [`DeliveryUnit::finish`] (or its
    /// drop) every other writer's bytes are held. The lock is held only
    /// while writing, never across the echo wait.
    fn begin_delivery<'a>(
        &'a self,
        backend: &'a PtyBackend,
        terminal: &'a TerminalId,
        bytes: &[u8],
    ) -> Result<DeliveryUnit<'a>, BackendError> {
        let mut input = lock(&self.input);
        self.typed_now();
        backend.send(terminal, bytes)?;
        input.delivering = true;
        Ok(DeliveryUnit {
            modes: self,
            backend,
            terminal,
            open: true,
        })
    }
}

/// One delivery in progress between its paste and its Enter.
pub(crate) struct DeliveryUnit<'a> {
    modes: &'a Modes,
    backend: &'a PtyBackend,
    terminal: &'a TerminalId,
    open: bool,
}

impl DeliveryUnit<'_> {
    /// Ends the unit: presses Enter if `enter`, then writes what other
    /// writers typed meanwhile, all under the input lock.
    fn finish(mut self, enter: bool) -> Result<(), BackendError> {
        self.close(enter)
    }

    fn close(&mut self, enter: bool) -> Result<(), BackendError> {
        if !std::mem::replace(&mut self.open, false) {
            return Ok(());
        }
        let mut input = lock(&self.modes.input);
        let result = if enter {
            self.modes.typed_now();
            self.backend
                .send(self.terminal, pondlet_core::delivery::ENTER)
        } else {
            Ok(())
        };
        input.delivering = false;
        let held = std::mem::take(&mut input.held);
        if !held.is_empty() {
            self.modes.typed_now();
            let _ = self.backend.send(self.terminal, &held);
        }
        result
    }
}

impl Modes {
    /// *(step 17)* Enter for a delivery whose unit was let go because its
    /// text did not show (design 6.2), pressed now that it does - only if
    /// nothing was typed into the terminal since the delivery's own text
    /// (`typed_ms`, its time) and no other delivery is in progress.
    /// `Ok(false)`: someone typed; Enter is theirs to press.
    fn enter_if_untouched(
        &self,
        backend: &PtyBackend,
        terminal: &TerminalId,
        typed_ms: u64,
    ) -> Result<bool, BackendError> {
        let input = lock(&self.input);
        if input.delivering || self.last_typed_ms.load(Ordering::SeqCst) > typed_ms {
            return Ok(false);
        }
        self.typed_now();
        backend
            .send(terminal, pondlet_core::delivery::ENTER)
            .map(|()| true)
    }
}

impl Drop for DeliveryUnit<'_> {
    fn drop(&mut self) {
        let _ = self.close(false);
    }
}

struct Running {
    terminal: TerminalId,
    pid: Option<u32>,
    argv: Vec<String>,
    token: String,
    modes: Arc<Modes>,
    /// *(step 9)* What was done about hooks for this run.
    hooks: HooksView,
    /// The role its briefing carries, read when it was started; `None`
    /// when it gets no briefing (design 6.2).
    briefing: Option<Result<String, String>>,
    /// When the daemon began to start it, ms since the epoch: no hook of
    /// this run can have started earlier.
    started_ms: u64,
}

struct AgentRt {
    spec: AgentSpec,
    run: Option<Running>,
    exit: Option<ExitStatus>,
    note: Option<String>,
    /// A delivery is being typed into it now.
    delivering: bool,
    /// The messages of that delivery once its Enter is pressed, until it is
    /// settled: a report from the agent meanwhile settles them as
    /// `delivered` (it took a turn after the message was submitted).
    submitted: Vec<u64>,
    /// Why waiting mail is not being typed now (the gate's answer).
    gate: Option<String>,
    /// A report this turn already fired its wires, so the end of the turn
    /// has nothing left to carry.
    carried: bool,
    /// Added at run time (`agent add`), not by the team file.
    added: bool,
    /// *(step 5)* Its last terminal, so the screen it left when it exited
    /// can still be read (`peek`, `status`).
    last_terminal: Option<TerminalId>,
    /// *(step 9)* What was done about hooks for its latest run, and what
    /// they have said.
    hooks: Option<HooksView>,
    /// *(step 9)* A hook has been heard from in this run: its wires fire at
    /// the end of each turn, not on a report (design 6.2).
    hooked: bool,
    /// *(step 9)* The text of this turn's latest report and who it went to.
    turn_report: Option<(String, String)>,
    /// The final message the turn-end hook carried.
    turn_final: Option<String>,
    /// This turn's report is for the conductor's brain, which is asked at
    /// the turn's end unless a wire takes the turn.
    brain_waits: bool,
    /// Its briefing's Enter was pressed: the time of the last thing typed
    /// into it then (`u64::MAX` between the mark and the Enter), until the
    /// turn after it ends ([`AgentRt::in_briefing`]).
    briefing_turn: Option<u64>,
    /// When the process of the latest hook applied in this run started
    /// (as the hook said, bounded): an earlier one arriving later is stale.
    last_hook_ms: u64,
    /// *(step 17)* The tool's id of the last turn whose end was applied in
    /// this run: the same end heard again is not applied again.
    last_turn_end: Option<String>,
    /// *(step 17)* A delivery typed its text and its screen did not show it,
    /// so Enter was not pressed: what the person is told, until that is
    /// resolved (design 6.2).
    stuck: Option<String>,
    /// *(step 17)* Its hooks are installed and have said nothing for
    /// [`pondlet_core::delivery::NOT_READY_MS`] since it started, with mail
    /// waiting: what the person is told.
    not_ready: Option<String>,
}

impl AgentRt {
    fn new(spec: AgentSpec) -> Self {
        Self {
            spec,
            run: None,
            exit: None,
            note: None,
            delivering: false,
            submitted: Vec::new(),
            gate: None,
            carried: false,
            added: false,
            last_terminal: None,
            hooks: None,
            hooked: false,
            turn_report: None,
            turn_final: None,
            brain_waits: false,
            briefing_turn: None,
            last_hook_ms: 0,
            last_turn_end: None,
            stuck: None,
            not_ready: None,
        }
    }
}

struct Ws {
    workspace: Workspace,
    team: Team,
    topology: Topology,
    agents: BTreeMap<String, AgentRt>,
    /// Every inbox and report, kept in `mail.jsonl`.
    mail: MailBook,
    /// The run going, if one is.
    run: Option<runs::RunRt>,
    /// The latest run, going or ended.
    last_run: Option<String>,
    /// How many `down`s have begun: a start that waited for the lifecycle
    /// lock while one ran must not land after it ([`Daemon::lifecycle_for`]).
    downs: u64,
    /// A `down` is stopping this workspace now.
    downing: bool,
}

type Key = (String, String);

#[derive(Default)]
struct Registry {
    workspaces: BTreeMap<String, Ws>,
    terminals: HashMap<TerminalId, Key>,
    unmapped: HashMap<TerminalId, Vec<Observation>>,
    /// Terminals that were gone before they were mapped.
    gone: HashMap<TerminalId, Option<ExitStatus>>,
    /// The credentials of agents whose terminal is being created and not
    /// yet recorded, each with the moment it stops being waited for. An
    /// agent's first hook can arrive in that window (all of `up`'s agents
    /// are recorded only once the last has started); its connection waits
    /// for the record instead of being refused ([`STARTING_HOLD`]).
    starting: Vec<(String, Instant)>,
}

impl Registry {
    fn running(&self) -> usize {
        self.workspaces
            .values()
            .flat_map(|ws| ws.agents.values())
            .filter(|agent| agent.run.is_some())
            .count()
    }

    /// When `token` is an agent's being started, the moment its
    /// connection stops waiting for it to be recorded.
    fn starting_until(&self, token: &str) -> Option<Instant> {
        self.starting
            .iter()
            .find(|(starting, _)| same_secret(starting, token))
            .map(|(_, until)| *until)
    }

    fn by_token(&self, token: &str) -> Option<Key> {
        for (id, ws) in &self.workspaces {
            for (name, agent) in &ws.agents {
                if let Some(run) = &agent.run
                    && same_secret(&run.token, token)
                {
                    return Some((id.clone(), name.clone()));
                }
            }
        }
        None
    }
}

/// Sleeps until the next deadline anyone asked for.
#[derive(Default)]
struct Clock {
    next: Mutex<Option<u64>>,
    ready: Condvar,
}

impl Clock {
    fn wake_at(&self, at_ms: u64) {
        let mut next = lock(&self.next);
        if next.is_none_or(|current| at_ms < current) {
            *next = Some(at_ms);
            self.ready.notify_all();
        }
    }

    /// Blocks until a deadline passes.
    fn wait(&self) {
        let mut next = lock(&self.next);
        loop {
            match *next {
                None => {
                    next = self
                        .ready
                        .wait(next)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                Some(at) => {
                    let now = now_ms();
                    if now >= at {
                        *next = None;
                        return;
                    }
                    next = self
                        .ready
                        .wait_timeout(next, Duration::from_millis(at - now))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            }
        }
    }
}

pub struct Daemon {
    config_dir: PathBuf,
    endpoint: Endpoint,
    logger: Logger,
    backend: Arc<PtyBackend>,
    store: WorkspaceStore,
    boards: Boards,
    bus: Arc<EventBus>,
    states: AgentStates,
    /// What subscribers were last told the agents were: the clock compares
    /// against it to announce a change no event announced (activity going
    /// quiet). Every `agents` publish refreshes it, under `publishing`.
    published: Published,
    /// Serialises refreshing `published` with publishing, so an older
    /// snapshot never overwrites a newer one. Taken before `registry`.
    publishing: Mutex<()>,
    registry: Mutex<Registry>,
    /// Woken when a started agent is recorded (or its start failed): a
    /// connection that came with its credential first waits on it.
    recorded: Condvar,
    /// Serialises `up` and `down`.
    lifecycle: Mutex<()>,
    clock: Clock,
    on_demand: bool,
    kept: AtomicBool,
    idle: Duration,
    idle_since: Mutex<Option<u64>>,
    started_at_ms: u64,
    ready_ms: Mutex<f64>,
    connections: AtomicUsize,
    next_stream: AtomicU64,
    stopping: AtomicBool,
    /// The idle countdown ran out and the daemon is checking, one last
    /// time, that nobody came: new connections are turned away meanwhile.
    idle_claim: AtomicBool,
    ignore_stop: bool,
    /// Test hook: once stopping, stay alive and refusing, until killed.
    hold_stop: bool,
    /// Test hook: the op whose request panics.
    panic_on: Option<String>,
    /// Agents whose delivery gate asked to be looked at again at a time.
    gate_due: Mutex<BTreeMap<Key, u64>>,
    /// Woken on every authoritative state change and every report:
    /// deliveries waiting for confirmation and `wait` requests sleep on it.
    changes: delivery::Notifier,
    wakes_clock: AtomicU64,
    wakes_gate: AtomicU64,
    deliveries: AtomicU64,
    /// *(step 5)* The conductor's brain calls in flight, per workspace.
    /// Shared with a stop, which waits for them to end.
    brains: Arc<conductor::Calls>,
    wakes_conductor: AtomicU64,
    wakes_brain: AtomicU64,
    /// *(step 6, mods)* What runs of the mods, and what it cost.
    mods: mods::Mods,
    /// *(step 7)* The page, when it is served.
    page: crate::page::Server,
}

/// Starts the daemon and serves until it is stopped. Prints one line on
/// stdout for whoever started it - `ready <pid> <ms>`, `exists`, or
/// `error <message>` - and then lets go of stdout.
pub fn run(options: Options) -> ExitCode {
    let say = |line: &str| {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    };
    let config_dir = options.config_dir.clone();
    if let Err(error) = std::fs::create_dir_all(config_dir.join("run")) {
        say(&format!(
            "error cannot create {}: {error}",
            config_dir.display()
        ));
        return ExitCode::FAILURE;
    }
    let config_dir = canonical(&config_dir).unwrap_or(config_dir);
    let logger = Logger::open(&config_dir);
    install_panic_hook();
    let Ok(held) =
        FileLock::acquire_timeout(&files::lock_file(&config_dir), Duration::from_millis(300))
    else {
        logger.line("another daemon holds the lock; not starting");
        say("exists");
        return ExitCode::SUCCESS;
    };
    let endpoint = match endpoint::endpoint_for(&config_dir) {
        Ok(endpoint) => endpoint,
        Err(error) => {
            say(&format!("error {error}"));
            return ExitCode::FAILURE;
        }
    };
    let mut listener = match Listener::bind(&endpoint) {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            logger.line(&format!("{} is taken; not starting", endpoint.display));
            say("exists");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            logger.line(&format!("cannot listen on {}: {error}", endpoint.display));
            say(&format!(
                "error cannot listen on {}: {error}",
                endpoint.display
            ));
            return ExitCode::FAILURE;
        }
    };

    let daemon = Arc::new(Daemon {
        store: WorkspaceStore::new(&config_dir),
        boards: Boards::new(&config_dir),
        config_dir: config_dir.clone(),
        endpoint,
        logger,
        backend: Arc::new(PtyBackend::new()),
        bus: EventBus::new(),
        states: AgentStates::new(),
        published: Published::default(),
        publishing: Mutex::new(()),
        registry: Mutex::new(Registry::default()),
        recorded: Condvar::new(),
        lifecycle: Mutex::new(()),
        clock: Clock::default(),
        on_demand: options.on_demand,
        kept: AtomicBool::new(false),
        idle: options.idle,
        idle_since: Mutex::new(None),
        started_at_ms: now_ms(),
        ready_ms: Mutex::new(0.0),
        connections: AtomicUsize::new(0),
        next_stream: AtomicU64::new(1),
        stopping: AtomicBool::new(false),
        idle_claim: AtomicBool::new(false),
        ignore_stop: options.ignore_stop,
        hold_stop: options.hold_stop,
        panic_on: options.panic_on.clone(),
        gate_due: Mutex::new(BTreeMap::new()),
        changes: delivery::Notifier::default(),
        wakes_clock: AtomicU64::new(0),
        wakes_gate: AtomicU64::new(0),
        deliveries: AtomicU64::new(0),
        brains: Arc::new(Mutex::new(HashMap::new())),
        wakes_conductor: AtomicU64::new(0),
        wakes_brain: AtomicU64::new(0),
        mods: mods::Mods::default(),
        page: crate::page::Server::new(),
    });

    if let Some(source) = daemon.backend.state_source() {
        let sink: Arc<dyn ObservationSink> = Arc::new(Sink(Arc::downgrade(&daemon)));
        if let Err(error) = source.start(sink) {
            daemon.log(&format!(
                "the backend's state source did not start: {error}"
            ));
        }
    }
    match daemon.backend.events() {
        Ok(events) => {
            let weak = Arc::downgrade(&daemon);
            spawn("backend-events", move || {
                while let Ok(event) = events.recv() {
                    let Some(daemon) = weak.upgrade() else { break };
                    if let BackendEvent::Removed { id, exit, .. } = event {
                        daemon.retire(&id, exit);
                    }
                }
            });
        }
        Err(error) => daemon.log(&format!("no backend events: {error}")),
    }
    {
        // The daemon lives until the process exits, so the clock may hold it.
        let daemon = Arc::clone(&daemon);
        spawn("clock", move || {
            loop {
                daemon.clock.wait();
                daemon.wakes_clock.fetch_add(1, Ordering::Relaxed);
                daemon.tick();
            }
        });
    }

    let ready_ms = options.main_started.elapsed().as_secs_f64() * 1000.0;
    *lock(&daemon.ready_ms) = ready_ms;
    let state = ServeState {
        pid: std::process::id(),
        endpoint: daemon.endpoint.display.clone(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        log: daemon.logger.path().to_string_lossy().into_owned(),
        started_at_ms: daemon.started_at_ms,
        on_demand: daemon.on_demand,
    };
    if let Err(error) = files::write_state(&daemon.config_dir, &state) {
        daemon.log(&format!("cannot write the state file: {error}"));
        say(&format!("error cannot write the state file: {error}"));
        return ExitCode::FAILURE;
    }
    daemon.log(&format!(
        "listening on {} (version {}, protocol {PROTOCOL}, {}); ready in {ready_ms:.1} ms",
        daemon.endpoint.display,
        env!("CARGO_PKG_VERSION"),
        if daemon.on_demand {
            format!(
                "started on demand, exits after {} s idle",
                daemon.idle.as_secs()
            )
        } else {
            "started explicitly, never exits on idleness".to_owned()
        }
    ));
    say(&format!("ready {} {ready_ms:.1}", std::process::id()));
    release_stdout();
    #[cfg(unix)]
    signals::install(Arc::downgrade(&daemon));
    daemon.idle_check();

    let mut failures = 0_u32;
    loop {
        match listener.accept() {
            Ok(conn) => {
                failures = 0;
                let daemon = Arc::clone(&daemon);
                // Counted before the thread starts and uncounted when the
                // guard drops - also when serving it panicked, or an
                // on-demand daemon would never idle out again.
                let counted = Counted::new(Arc::clone(&daemon), conn.clone());
                daemon.reset_idle();
                spawn("conn", move || {
                    let _counted = counted;
                    daemon.serve_conn(&conn);
                });
            }
            Err(error) => {
                failures += 1;
                daemon.log(&format!("accept failed: {error}"));
                if failures > 50 {
                    daemon.begin_shutdown("the endpoint keeps failing");
                    // `begin_shutdown` exits the process.
                    std::thread::park();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        // `held` stays locked for as long as this loop runs.
        let _ = &held;
    }
}

/// One connection counted in [`Daemon::connections`] for as long as it is
/// served. Dropping it - the thread ended, or unwound from a panic - shuts
/// the connection, uncounts it and runs the idle check.
struct Counted {
    daemon: Arc<Daemon>,
    conn: Conn,
}

impl Counted {
    fn new(daemon: Arc<Daemon>, conn: Conn) -> Self {
        daemon.connections.fetch_add(1, Ordering::SeqCst);
        Self { daemon, conn }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.conn.shutdown();
        self.daemon.connections.fetch_sub(1, Ordering::SeqCst);
        self.daemon.idle_check();
    }
}

/// What this thread is serving now, for the panic hook's one line.
mod serving {
    // The lint misfires on an initializer that is `const` already.
    #![allow(clippy::missing_const_for_thread_local)]
    thread_local! {
        pub static SERVING: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
    }
}
use serving::SERVING;

/// The daemon's panic hook: one stamped line in the log (the daemon's
/// stderr is its log), naming the thread and the request it was serving. A
/// connection's thread that panics is let go and uncounted ([`Counted`]);
/// the daemon goes on.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let request = SERVING.with(std::cell::Cell::get);
        let what = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".to_owned());
        let at = info
            .location()
            .map(|location| format!(" at {}:{}", location.file(), location.line()))
            .unwrap_or_default();
        // Straight to stderr, no lock taken: the panic may have happened
        // while one was held.
        eprintln!(
            "{} [{}] panic in thread '{}'{}: {what}{at}",
            files::stamp(),
            std::process::id(),
            thread.name().unwrap_or("?"),
            if request.is_empty() {
                String::new()
            } else {
                format!(" serving `{request}`")
            }
        );
    }));
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(body);
}

/// Lets go of stdout once the ready line is written, so whoever started the
/// daemon sees end-of-file and nothing later writes into their pipe.
fn release_stdout() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE, SetStdHandle};
        // SAFETY: the standard output handle is replaced first, then closed;
        // std looks the handle up on every write and treats a missing one as
        // a sink.
        unsafe {
            let handle = GetStdHandle(STD_OUTPUT_HANDLE);
            SetStdHandle(STD_OUTPUT_HANDLE, std::ptr::null_mut());
            if !handle.is_null() && handle != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
                CloseHandle(handle);
            }
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        if let Ok(null) = std::fs::OpenOptions::new().write(true).open("/dev/null") {
            // SAFETY: dup2 onto fd 1 replaces it atomically.
            unsafe { libc::dup2(null.as_raw_fd(), 1) };
        }
    }
}

#[cfg(unix)]
mod signals {
    use super::*;
    use std::sync::atomic::AtomicI32;

    static PIPE: AtomicI32 = AtomicI32::new(-1);

    extern "C" fn on_signal(_: libc::c_int) {
        let fd = PIPE.load(Ordering::Relaxed);
        if fd >= 0 {
            let byte = 1_u8;
            // SAFETY: write is async-signal-safe.
            unsafe { libc::write(fd, (&raw const byte).cast(), 1) };
        }
    }

    /// SIGTERM, SIGINT and SIGHUP stop the daemon gracefully.
    pub fn install(daemon: Weak<Daemon>) {
        let mut fds = [0; 2];
        // SAFETY: an out-array of two fds.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return;
        }
        PIPE.store(fds[1], Ordering::Relaxed);
        let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // SAFETY: installing a handler that only writes to a pipe.
        unsafe {
            libc::signal(libc::SIGTERM, handler);
            libc::signal(libc::SIGINT, handler);
            libc::signal(libc::SIGHUP, handler);
        }
        let read = fds[0];
        spawn("signals", move || {
            let mut byte = 0_u8;
            loop {
                // SAFETY: a blocking read of one byte from our own pipe.
                match unsafe { libc::read(read, (&raw mut byte).cast(), 1) } {
                    1 => break,
                    0 => return,
                    _ => {}
                }
            }
            if let Some(daemon) = daemon.upgrade() {
                daemon.begin_shutdown("a signal");
            }
        });
    }
}

struct Sink(Weak<Daemon>);

impl ObservationSink for Sink {
    fn observe(&self, observation: Observation) {
        let Some(daemon) = self.0.upgrade() else {
            return;
        };
        let terminal = TerminalId(observation.agent.clone());
        let key = {
            let mut registry = lock(&daemon.registry);
            match registry.terminals.get(&terminal) {
                Some(key) => key.clone(),
                None => {
                    let held = registry.unmapped.entry(terminal).or_default();
                    if held.len() < MAX_UNMAPPED {
                        held.push(observation);
                    }
                    return;
                }
            }
        };
        daemon.apply(&key, observation);
    }
}

fn refusal_error(refusal: &Refusal) -> ErrorBody {
    let error = ErrorBody::new(code::REFUSED, refusal.to_string());
    match refusal {
        Refusal::UnknownAgent { .. } => ErrorBody {
            code: code::NOT_FOUND.to_owned(),
            ..error
        }
        .hint("the agent names are the team file's, and those added with `agent add`")
        .next(format!("{APP} ls")),
        Refusal::UnknownChannel { .. } => ErrorBody {
            code: code::NOT_FOUND.to_owned(),
            ..error
        }
        .next(format!("{APP} status")),
        Refusal::NotPrivileged { .. } | Refusal::NotBelow { .. } => error
            .hint("hand it upward instead: your parent reads your reports")
            .next(format!("{APP} report \"<what you need, and why>\"")),
        Refusal::NotInCanSend { .. } => error
            .hint("the team file's can_send lists the channels you may post on")
            .next(format!("{APP} report \"<what you need, and why>\"")),
        Refusal::UserOnly { .. } => error
            .hint("only the user operates the team; ask them")
            .next(format!(
                "{APP} report --blocked \"<what you need the user to do>\""
            )),
        Refusal::NotPermitted { .. } => error
            .hint("a mod's permissions are what its manifest lists, granted at install")
            .next(format!("{APP} mod list")),
        Refusal::OtherWorkspace { .. } => error
            .hint("a mod's command acts on the workspace it was run for; run the mod in that team's folder")
            .next(format!("{APP} mod list")),
        Refusal::UnknownCaller { .. } | Refusal::UnknownCredential => ErrorBody {
            code: code::UNKNOWN_CREDENTIAL.to_owned(),
            ..error
        }
        .hint(format!(
            "unset {} to act as the user, or run this from inside the agent's terminal",
            env_var("TOKEN")
        ))
        .next(format!("{APP} ls")),
    }
}

/// An action as a log line says it.
fn describe(action: &Action) -> String {
    match action {
        Action::Report => "reporting".to_owned(),
        Action::ReadInbox => "reading its inbox".to_owned(),
        Action::WriteBoard => "writing the board".to_owned(),
        Action::SendOn { channel } => format!("sending on #{channel}"),
        Action::Add { parent } => format!("adding an agent below '{parent}'"),
        Action::Remove { agent } => format!("removing '{agent}'"),
        Action::Message { agent } => format!("sending '{agent}' a message"),
        Action::ReadReports { agent } => format!("reading the reports of '{agent}'"),
        Action::ReadState { agent } => format!("reading the state of '{agent}'"),
        Action::Stop { agent } => format!("stopping '{agent}'"),
        Action::Start { agent } => format!("starting '{agent}'"),
        Action::Peek { agent } => format!("peeking at '{agent}'"),
        Action::Workflow { what } | Action::Operate { what } | Action::Read { what } => {
            what.clone()
        }
    }
}

fn invalid(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(code::INVALID, message)
}

/// The answer of a daemon that has begun to stop.
fn going() -> ErrorBody {
    ErrorBody::new(
        code::GOING,
        "the daemon is stopping and takes no new request",
    )
    .hint("run the command again once it has stopped; a user's command then starts a new one")
    .next(format!("{APP} serve status"))
}

impl Daemon {
    /// Who holds `token` now: a running agent, or a mod's command still
    /// running. In memory only - no file, no process - so it is asked again
    /// for every request on a connection that presented one.
    fn caller_for(&self, token: &str) -> Option<Caller> {
        lock(&self.registry)
            .by_token(token)
            .map(|(workspace, agent)| Caller::Agent { workspace, agent })
            .or_else(|| self.mod_caller(token))
    }

    /// [`Self::caller_for`] for a new connection: a credential of an agent
    /// still being started is waited for until it is recorded (an agent's
    /// first hook can come that early), at most until its start's hold
    /// ends; nothing else waits.
    fn caller_for_connection(&self, token: &str) -> Option<Caller> {
        let registry = lock(&self.registry);
        let registry = match registry.starting_until(token) {
            Some(until) if registry.by_token(token).is_none() => {
                let left = until.saturating_duration_since(Instant::now());
                self.recorded
                    .wait_timeout_while(registry, left, |registry| {
                        registry.by_token(token).is_none()
                            && registry.starting_until(token).is_some()
                            && !self.stopping.load(Ordering::SeqCst)
                    })
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            _ => registry,
        };
        let found = registry.by_token(token);
        drop(registry);
        found
            .map(|(workspace, agent)| Caller::Agent { workspace, agent })
            .or_else(|| self.mod_caller(token))
    }

    /// Ends the wait for `token`'s start ([`Registry::starting`]).
    fn started_or_failed(&self, registry: &mut Registry, token: &str) {
        let now = Instant::now();
        registry
            .starting
            .retain(|(starting, until)| *until > now && !same_secret(starting, token));
        self.recorded.notify_all();
    }

    fn log(&self, text: &str) {
        self.logger.line(text);
    }

    fn publish(&self, topic: Topic) {
        self.bus.publish(Event::topic(topic));
    }

    /// Tells subscribers the agents changed, and records what they will now
    /// read, so the clock does not announce the same change again later.
    /// Never called with `registry` held (it takes it).
    fn publish_agents(&self) {
        let _publishing = lock(&self.publishing);
        let observed = self.observed(now_ms(), false);
        let _ = self.published.observe(&observed);
        self.publish(Topic::Agents);
        self.publish(Topic::Workspaces);
    }

    fn idles_out(&self) -> bool {
        self.on_demand && !self.kept.load(Ordering::SeqCst)
    }

    fn reset_idle(&self) {
        *lock(&self.idle_since) = None;
    }

    /// Starts, keeps or ends the idle countdown, and exits when it has run
    /// out.
    fn idle_check(&self) {
        if !self.idles_out() || self.stopping.load(Ordering::SeqCst) {
            return;
        }
        // *(step 7)* A daemon serving the page does not idle out.
        let quiet = self.connections.load(Ordering::SeqCst) == 0
            && lock(&self.registry).running() == 0
            && !self.page.serving();
        let mut since = lock(&self.idle_since);
        if !quiet {
            *since = None;
            return;
        }
        let now = now_ms();
        let started = *since.get_or_insert(now);
        let deadline = started + u64::try_from(self.idle.as_millis()).unwrap_or(u64::MAX);
        drop(since);
        if now < deadline {
            self.clock.wake_at(deadline);
            return;
        }
        // Decided in two steps, so that no request is taken and then cut
        // short: `idle_claim` is set first, then the counts are read again.
        // A connection is counted before its hello reads `idle_claim`, so
        // either this sees it (and the daemon stays) or its hello sees the
        // claim (and the client waits for this daemon to go, or - if it
        // stays after all - simply connects again).
        if self
            .idle_claim
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let still_quiet = self.connections.load(Ordering::SeqCst) == 0
            && lock(&self.registry).running() == 0
            && !self.page.serving();
        if !still_quiet {
            self.idle_claim.store(false, Ordering::SeqCst);
            *lock(&self.idle_since) = None;
            return;
        }
        if !self.stopping.swap(true, Ordering::SeqCst) {
            self.shut_down("idle: nothing running and nobody connected");
        }
    }

    /// Every agent's state as a subscriber would read it at `now`; with
    /// `schedule`, the clock is asked back for each activity that has yet
    /// to go quiet.
    fn observed(&self, now: u64, schedule: bool) -> Vec<Observed> {
        let keys: Vec<(String, String, bool)> = {
            let registry = lock(&self.registry);
            registry
                .workspaces
                .iter()
                .flat_map(|(id, ws)| {
                    ws.agents
                        .iter()
                        .map(move |(name, agent)| (id.clone(), name.clone(), agent.run.is_some()))
                })
                .collect()
        };
        let mut observed = Vec::with_capacity(keys.len());
        for (workspace, agent, running) in keys {
            let key = state_key(&workspace, &agent);
            let view = self.states.cell(&key).view_at(now);
            if schedule
                && view.source == Source::Activity
                && view.state == AgentState::Working
                && let Some(at) = view.at_ms
            {
                self.clock.wake_at(at + ACTIVITY_WINDOW_MS + 20);
            }
            observed.push(Observed {
                id: key,
                workspace: Some(workspace),
                running,
                state: view.state,
                extra: format!("{}|{:?}", view.source, view.message),
            });
        }
        observed
    }

    /// What the clock does when a deadline passes: publish states that
    /// changed with no event (activity going quiet), schedule the next
    /// such moment, and check the idle countdown.
    fn tick(self: &Arc<Self>) {
        let now = now_ms();
        {
            let _publishing = lock(&self.publishing);
            let observed = self.observed(now, true);
            let changes = self.published.observe(&observed);
            if changes.agents {
                self.publish(Topic::Agents);
            }
            if changes.workspaces {
                self.publish(Topic::Workspaces);
            }
        }
        self.gates_due(now);
        self.runs_due(now);
        self.idle_check();
    }

    fn apply(self: &Arc<Self>, key: &Key, mut observation: Observation) {
        let cell = state_key(&key.0, &key.1);
        observation.agent = cell.clone();
        let activity = observation.source == Source::Activity;
        let turn_source = matches!(observation.source, Source::Hook | Source::Osc);
        let authoritative = observation.source.is_authoritative();
        let at = observation.at_ms;
        let before = turn_source.then(|| self.states.cell(&cell).turn().last);
        if self.states.apply(&observation) {
            self.publish_agents();
            if let Some(view) = self.states.view(&cell)
                && let Ok(log) = EventLog::open(&self.config_dir, &key.0)
            {
                let _ = log.append(&StateRecord::from_view(&key.1, &view));
            }
        }
        if activity {
            self.clock.wake_at(at + ACTIVITY_WINDOW_MS + 20);
        }
        if let Some(before) = before {
            let after = self.states.cell(&cell).turn().last;
            let was_working = before.is_some_and(|turn| turn.state == AgentState::Working);
            let finished =
                after.is_some_and(|turn| matches!(turn.state, AgentState::Idle | AgentState::Done));
            let working = after.is_some_and(|turn| turn.state == AgentState::Working);
            if was_working && finished {
                self.end_turn(key);
            } else if working && !was_working {
                self.turn_started(key);
            }
        }
        if authoritative {
            self.changes.notify();
            self.kick(key);
            // *(step 5)* A state change is one of the two moments a run
            // can be seen to have stalled.
            self.stall_check(&key.0);
        }
    }

    /// A terminal is gone: its agent is no longer running. Idempotent. An
    /// agent that ended on its own (not stopped) while a run was going fails
    /// the run.
    fn retire(&self, terminal: &TerminalId, exit: Option<ExitStatus>) {
        let retired = {
            let mut registry = lock(&self.registry);
            registry.unmapped.remove(terminal);
            match registry.terminals.remove(terminal) {
                Some((workspace, agent)) => {
                    let Some(ws) = registry.workspaces.get_mut(&workspace) else {
                        return;
                    };
                    let rt = ws.agents.get_mut(&agent);
                    match rt {
                        Some(rt)
                            if rt.run.as_ref().is_some_and(|run| run.terminal == *terminal) =>
                        {
                            rt.run = None;
                            rt.last_terminal = Some(terminal.clone());
                            rt.delivering = false;
                            rt.briefing_turn = None;
                            // The briefing was for this process.
                            briefing::cancel_waiting(
                                ws,
                                &agent,
                                "its terminal ended before the briefing was typed",
                            );
                            let Some(rt) = ws.agents.get_mut(&agent) else {
                                return;
                            };
                            if exit.is_some() || rt.exit.is_none() {
                                rt.exit = exit.clone();
                            }
                            let on_its_own = !exit.as_ref().is_some_and(|exit| exit.killed);
                            // *(wp23)* The top agent a held run waits on
                            // was stopped: the person decides instead.
                            if !on_its_own
                                && ws
                                    .run
                                    .as_ref()
                                    .and_then(|run| run.hold.as_ref())
                                    .is_some_and(|hold| hold.on == runs::On::Top(agent.clone()))
                            {
                                self.top_gave_up(
                                    ws,
                                    &format!("the top agent '{agent}' was stopped"),
                                );
                            }
                            if on_its_own && ws.run.is_some() {
                                let how = match &exit {
                                    Some(ExitStatus {
                                        code: Some(code), ..
                                    }) => format!("exited with code {code}"),
                                    _ => "ended".to_owned(),
                                };
                                self.end_run(
                                    ws,
                                    pondlet_core::RunOutcome::Failed,
                                    format!("agent '{agent}' {how}"),
                                );
                            }
                            Some((workspace, agent))
                        }
                        _ => None,
                    }
                }
                None => {
                    if registry.gone.len() > 256 {
                        registry.gone.clear();
                    }
                    registry.gone.insert(terminal.clone(), exit.clone());
                    None
                }
            }
        };
        if let Some((workspace, agent)) = retired {
            self.log(&format!(
                "{workspace}/{agent}: {terminal} ended{}",
                match &exit {
                    Some(ExitStatus { killed: true, .. }) => " (stopped)".to_owned(),
                    Some(ExitStatus {
                        code: Some(code), ..
                    }) => format!(" with exit code {code}"),
                    _ => String::new(),
                }
            ));
            self.publish_agents();
            self.idle_check();
        }
    }

    /// Test hook: `<APP>_TEST_PAUSE_BEFORE_JOB=1` holds a brain or a mod's
    /// command the daemon has just started, before it is put in a job of its
    /// own, until the daemon is stopping and 3 s more: the instant in which
    /// a stop can come between the two, made long enough to be tested.
    fn pause_before_job_for_test(&self, what: &str, pid: u32) {
        if !std::env::var(env_var("TEST_PAUSE_BEFORE_JOB")).is_ok_and(|value| value == "1") {
            return;
        }
        self.log(&format!(
            "{what} (pid {pid}) is held before its job until the daemon stops (test hook)"
        ));
        while !self.stopping.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_secs(3));
    }

    fn begin_shutdown(&self, reason: &str) {
        if self.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shut_down(reason);
    }

    /// Stops the daemon; `stopping` is already set (by this call's caller).
    fn shut_down(&self, reason: &str) {
        self.log(&format!("stopping: {reason}"));
        // A connection waiting for a starting agent's record stops waiting.
        {
            let _registry = lock(&self.registry);
            self.recorded.notify_all();
        }
        // *(step 7)* Pages are told, sessions end, the port is freed.
        self.page.stop("the daemon is stopping");
        self.cancel_all_brains();
        self.mods_shutdown();
        // What the sweeps above ended is waited for below: a brain or a
        // mod's command started just before them may not be in its job yet
        // (it is ended as soon as it is), and an exit now would leave it
        // running - nothing else would ever end it.
        let brains_left = self.brain_calls_left();
        let commands_left = self.mod_commands_left();
        let backend = Arc::clone(&self.backend);
        let config_dir = self.config_dir.clone();
        let endpoint = self.endpoint.clone();
        let logger_path = self.logger.path().to_owned();
        let running = lock(&self.registry).running();
        if self.hold_stop {
            self.log("stopping held (test hook): refusing everything until killed");
            return;
        }
        spawn("shutdown", move || {
            let all_gone = backend.shutdown(TERMINAL_GRACE);
            // Polled, only while stopping: each call or command leaves its
            // registry when its process is gone (or abandoned, logged).
            let deadline = Instant::now() + CALLS_GRACE;
            let mut left = brains_left() + commands_left();
            while left > 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
                left = brains_left() + commands_left();
            }
            let _ = std::fs::remove_file(files::state_file(&config_dir));
            endpoint::remove_stale(&endpoint);
            let line = format!(
                "{} [{}] stopped ({running} agent(s) {}{}); state file removed",
                files::stamp(),
                std::process::id(),
                if all_gone {
                    "ended"
                } else {
                    "did not all end in time"
                },
                if left > 0 {
                    format!(
                        "; {left} brain call(s) or mod command(s) still running after {} s, left behind",
                        CALLS_GRACE.as_secs()
                    )
                } else {
                    String::new()
                }
            );
            if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(&logger_path) {
                let _ = writeln!(file, "{line}");
            }
            std::process::exit(0);
        });
    }

    // ------------------------------------------------------------ connections

    fn serve_conn(self: &Arc<Self>, conn: &Conn) {
        let mut reader = BufReader::new(conn.clone());
        let Ok(Some(ClientFrame::Hello {
            protocol, token, ..
        })) = read_frame::<ClientFrame, _>(&mut reader)
        else {
            return;
        };
        if protocol != PROTOCOL {
            let _ = write_frame(
                conn,
                &ServerFrame::Refused {
                    error: protocol_mismatch(PROTOCOL, protocol),
                },
            );
            return;
        }
        // Once the daemon has begun to stop it takes nobody new: the client
        // waits for it to be gone and starts a fresh one (design 6.5).
        if self.stopping.load(Ordering::SeqCst) || self.idle_claim.load(Ordering::SeqCst) {
            self.log("refused a connection: the daemon is stopping");
            let _ = write_frame(conn, &ServerFrame::Refused { error: going() });
            return;
        }
        let caller = match &token {
            None => Caller::User,
            Some(token) => match self.caller_for_connection(token) {
                Some(caller) => caller,
                None => {
                    self.log("refused a connection with an unknown credential");
                    let _ = write_frame(
                        conn,
                        &ServerFrame::Refused {
                            error: refusal_error(&Refusal::UnknownCredential),
                        },
                    );
                    return;
                }
            },
        };
        let scope = match &caller {
            Caller::User => ScopeInfo::User,
            Caller::Agent { workspace, agent } => ScopeInfo::Agent {
                workspace: workspace.clone(),
                agent: agent.clone(),
            },
            Caller::Mod {
                workspace,
                mod_id,
                permissions,
            } => ScopeInfo::Mod {
                mod_id: mod_id.clone(),
                workspace: workspace.clone(),
                permissions: permissions.clone(),
            },
        };
        if write_frame(
            conn,
            &ServerFrame::Hello {
                protocol: PROTOCOL,
                server: format!("{APP}/{}", env!("CARGO_PKG_VERSION")),
                pid: std::process::id(),
                scope,
            },
        )
        .is_err()
        {
            return;
        }
        loop {
            let frame = match read_frame::<ClientFrame, _>(&mut reader) {
                Ok(Some(frame)) => frame,
                Ok(None) | Err(_) => return,
            };
            let ClientFrame::Req { id, request } = frame else {
                continue;
            };
            let started = Instant::now();
            let reply = |result: Result<Value, ErrorBody>| {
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
                write_frame(conn, &frame).is_ok()
            };
            SERVING.with(|serving| serving.set(request.op()));
            if self.panic_on.as_deref() == Some(request.op()) {
                panic!("made to panic (test hook)");
            }
            // A daemon that has begun to stop serves no new request.
            if self.stopping.load(Ordering::SeqCst) {
                let _ = reply(Err(going()));
                return;
            }
            // A credential is valid while its agent's terminal lives (a
            // mod's, while its command runs): looked up again for every
            // request, in memory, and the connection closed once it is not.
            if let Some(token) = &token
                && self.caller_for(token).as_ref() != Some(&caller)
            {
                self.log(&format!(
                    "closed a connection of {}: its credential is no longer valid",
                    caller.name()
                ));
                let _ = write_frame(
                    conn,
                    &ServerFrame::Refused {
                        error: refusal_error(&Refusal::UnknownCredential),
                    },
                );
                return;
            }
            // *(step 6, mods)* A mod's credential: its permissions first.
            if let Err(error) = self.mod_gate(&caller, &request) {
                if !reply(Err(error)) {
                    return;
                }
                continue;
            }
            match request {
                Request::Subscribe { topics } => {
                    let topics = match parse_topics(&topics) {
                        Ok(topics) => topics,
                        Err(error) => {
                            if !reply(Err(error)) {
                                return;
                            }
                            continue;
                        }
                    };
                    // Subscribed before the reply, so nothing that changes
                    // after the client's next read can be missed.
                    let subscription = self.bus.subscribe();
                    if reply(Ok(json!({ "topics": topics }))) {
                        self.push_events(conn, reader, subscription, &topics, &caller, token);
                    }
                    return;
                }
                Request::FollowLog => {
                    // The daemon's log is every workspace's (mods' stderr,
                    // the conductor's reasons, refusals): the user's alone.
                    let allowed = self.check(
                        &caller,
                        &Action::Operate {
                            what: "following the daemon's log".to_owned(),
                        },
                        None,
                    );
                    match allowed {
                        Ok(()) => {
                            if reply(Ok(json!({ "log": self.logger.path() }))) {
                                self.push_log(conn, reader);
                            }
                            return;
                        }
                        Err(error) => {
                            if !reply(Err(error)) {
                                return;
                            }
                        }
                    }
                }
                Request::Attach {
                    dir,
                    agent,
                    cols,
                    rows,
                } => match self.attach_target(&caller, dir.as_deref(), &agent, cols, rows) {
                    Ok((terminal, key)) => {
                        let data = json!({ "agent": agent, "terminal": terminal.as_str() });
                        if reply(Ok(data)) {
                            self.stream_terminal(conn, reader, &terminal, &key);
                        }
                        return;
                    }
                    Err(error) => {
                        if !reply(Err(error)) {
                            return;
                        }
                    }
                },
                Request::Preview { dir, agent } => {
                    match self.preview_target(&caller, dir.as_deref(), &agent) {
                        Ok((terminal, size)) => {
                            let data = json!({ "agent": agent, "terminal": terminal.as_str(), "cols": size.cols, "rows": size.rows });
                            if reply(Ok(data)) {
                                self.stream_preview(conn, reader, &terminal);
                            }
                            return;
                        }
                        Err(error) => {
                            if !reply(Err(error)) {
                                return;
                            }
                        }
                    }
                }
                Request::ModPanel {
                    dir,
                    mod_id,
                    panel,
                    watch,
                    cols,
                    rows,
                } => match self.mod_panel_open(
                    &caller,
                    dir.as_deref(),
                    &mod_id,
                    &panel,
                    watch,
                    (cols, rows),
                ) {
                    Ok((view, watcher)) => {
                        let streaming = watch;
                        if !reply(
                            serde_json::to_value(view)
                                .map_err(|error| ErrorBody::new(code::FAILED, error.to_string())),
                        ) {
                            return;
                        }
                        if let Some(watcher) = watcher {
                            self.stream_panel(conn, reader, watcher);
                            return;
                        }
                        if streaming {
                            return;
                        }
                    }
                    Err(error) => {
                        if !reply(Err(error)) {
                            return;
                        }
                    }
                },
                Request::Screen { dir, agent } => {
                    match self.screen_target(&caller, dir.as_deref(), &agent) {
                        Ok(terminal) => {
                            let data = json!({ "agent": agent, "terminal": terminal.id.as_str(), "cols": terminal.size.cols, "rows": terminal.size.rows });
                            if reply(Ok(data)) {
                                self.stream_screen(conn, reader, terminal);
                            }
                            return;
                        }
                        Err(error) => {
                            if !reply(Err(error)) {
                                return;
                            }
                        }
                    }
                }
                Request::Stop => {
                    let result = self
                        .check(
                            &caller,
                            &Action::Operate {
                                what: "stopping the daemon".to_owned(),
                            },
                            None,
                        )
                        .map(|()| json!({ "stopping": true, "pid": std::process::id() }));
                    let allowed = result.is_ok();
                    if !reply(result) {
                        return;
                    }
                    if allowed {
                        if self.ignore_stop {
                            self.log("stop requested; ignored (test hook)");
                        } else {
                            self.begin_shutdown("requested by the user");
                        }
                    }
                }
                other => {
                    let result = self.handle(&caller, other);
                    if !reply(result) {
                        return;
                    }
                }
            }
        }
    }

    fn push_events(
        &self,
        conn: &Conn,
        reader: BufReader<Conn>,
        subscription: pondlet_core::bus::Subscription,
        topics: &[Topic],
        caller: &Caller,
        token: Option<String>,
    ) {
        let closer = subscription.closer();
        // The client sends nothing more; its end of stream ends the push.
        spawn("sub-eof", move || {
            let mut reader = reader;
            let mut sink = [0_u8; 256];
            while matches!(reader.read(&mut sink), Ok(read) if read > 0) {}
            closer.close();
        });
        // An agent's or a mod's requests are about its own workspace: it is
        // told of changes there, and of the ones that name no workspace (a
        // topic and nothing else; what it then reads is decided by its
        // scope), never of another team's.
        let own: Option<Option<&str>> = match caller {
            Caller::User => None,
            Caller::Agent { workspace, .. } => Some(Some(workspace.as_str())),
            Caller::Mod { workspace, .. } => Some(workspace.as_deref()),
        };
        loop {
            let events = subscription.wait(Duration::from_secs(3600));
            if subscription.is_closed() || self.stopping.load(Ordering::SeqCst) {
                return;
            }
            // The credential is looked up again, as for every request.
            if let Some(token) = &token
                && self.caller_for(token).as_ref() != Some(caller)
            {
                let _ = write_frame(
                    conn,
                    &ServerFrame::End {
                        reason: "the credential is no longer valid".to_owned(),
                    },
                );
                return;
            }
            for event in events {
                if !topics.contains(&event.topic) {
                    continue;
                }
                if let Some(own) = own
                    && event.workspace.is_some()
                    && event.workspace.as_deref() != own
                {
                    continue;
                }
                let frame = ServerFrame::Event {
                    topic: topic_name(event.topic).to_owned(),
                    workspace: event.workspace,
                };
                if write_frame(conn, &frame).is_err() {
                    return;
                }
            }
        }
    }

    fn push_log(self: &Arc<Self>, conn: &Conn, reader: BufReader<Conn>) {
        let id = self.next_stream.fetch_add(1, Ordering::Relaxed);
        // Bounded: a follower that stops reading (`serve logs -f | less`,
        // paused) loses lines - said once, with how many, when it reads
        // again - instead of growing the daemon's memory.
        let (sender, lines) = std::sync::mpsc::sync_channel(files::FOLLOW_QUEUE);
        self.logger.follow_bounded(id, sender);
        let daemon = Arc::clone(self);
        // Unfollowing drops the only sender, which ends the loop below.
        spawn("log-eof", move || {
            let mut reader = reader;
            let mut sink = [0_u8; 256];
            while matches!(reader.read(&mut sink), Ok(read) if read > 0) {}
            daemon.logger.unfollow(id);
        });
        while let Ok(line) = lines.recv() {
            if write_frame(conn, &ServerFrame::Log { line }).is_err() {
                break;
            }
        }
        self.logger.unfollow(id);
    }

    fn attach_target(
        &self,
        caller: &Caller,
        dir: Option<&str>,
        agent: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(TerminalId, Key), ErrorBody> {
        let workspace = self.resolve(caller, dir)?;
        self.check(
            caller,
            &Action::Operate {
                what: "attaching to a terminal".to_owned(),
            },
            Some(&workspace),
        )?;
        let terminal = self.running_terminal(&workspace, agent)?;
        if let Some(size) = client_size(cols, rows) {
            let _ = self.backend.resize(&terminal, size);
        }
        if self.states.seen(&state_key(&workspace, agent)) {
            self.publish_agents();
        }
        self.log(&format!("{workspace}/{agent}: attached"));
        Ok((terminal, (workspace, agent.to_owned())))
    }

    fn stream_terminal(
        &self,
        conn: &Conn,
        reader: BufReader<Conn>,
        terminal: &TerminalId,
        key: &Key,
    ) {
        let stream = match self.backend.subscribe(terminal) {
            Ok(stream) => stream,
            Err(error) => {
                let _ = write_frame(
                    conn,
                    &ServerFrame::End {
                        reason: error.to_string(),
                    },
                );
                return;
            }
        };
        if !stream.replay.is_empty()
            && write_frame(
                conn,
                &ServerFrame::Out {
                    data: b64_encode(&stream.replay),
                },
            )
            .is_err()
        {
            return;
        }
        let detached = Arc::new(AtomicBool::new(false));
        {
            let detached = Arc::clone(&detached);
            let backend = Arc::clone(&self.backend);
            let terminal = terminal.clone();
            let cell = self.states.cell(&state_key(&key.0, &key.1));
            let modes = self.modes_of(key);
            spawn("attach-in", move || {
                let mut reader = reader;
                loop {
                    match read_frame::<ClientFrame, _>(&mut reader) {
                        Ok(Some(ClientFrame::In { data })) => {
                            if let Some(bytes) = b64_decode(&data) {
                                // The person typed: a held `blocked` is
                                // answered, and the delivery gate waits for
                                // the agent to say idle again.
                                cell.answered();
                                let _ = match &modes {
                                    Some(modes) => modes.type_in(&backend, &terminal, &bytes),
                                    None => backend.send(&terminal, &bytes).map(|()| false),
                                };
                            }
                        }
                        Ok(Some(ClientFrame::Resize { cols, rows })) => {
                            if let Some(size) = client_size(cols, rows) {
                                let _ = backend.resize(&terminal, size);
                            }
                        }
                        Ok(Some(ClientFrame::Detach) | None) | Err(_) => break,
                        Ok(Some(_)) => {}
                    }
                }
                detached.store(true, Ordering::SeqCst);
            });
        }
        loop {
            if detached.load(Ordering::SeqCst) || self.stopping.load(Ordering::SeqCst) {
                let _ = write_frame(
                    conn,
                    &ServerFrame::End {
                        reason: "detached".to_owned(),
                    },
                );
                break;
            }
            match stream.recv_timeout(Duration::from_millis(500)) {
                Ok(chunk) => {
                    let frame = ServerFrame::Out {
                        data: b64_encode(&chunk),
                    };
                    if write_frame(conn, &frame).is_err() {
                        break;
                    }
                }
                Err(RecvError::Timeout) => {}
                Err(RecvError::Closed) => {
                    let exit = self.exit_of(key);
                    let _ = write_frame(conn, &ServerFrame::Exit { exit });
                    break;
                }
                Err(RecvError::Lagged) => {
                    let _ = write_frame(
                        conn,
                        &ServerFrame::End {
                            reason: "this client fell too far behind the terminal".to_owned(),
                        },
                    );
                    break;
                }
            }
        }
        self.log(&format!("{}/{}: detached", key.0, key.1));
    }

    /// The running agent's terminal modes.
    fn modes_of(&self, key: &Key) -> Option<Arc<Modes>> {
        lock(&self.registry)
            .workspaces
            .get(&key.0)
            .and_then(|ws| ws.agents.get(&key.1))
            .and_then(|rt| rt.run.as_ref())
            .map(|run| Arc::clone(&run.modes))
    }

    /// The agent's exit status, waiting briefly for the backend's `removed`
    /// (which follows the end of the output).
    fn exit_of(&self, key: &Key) -> Option<ExitStatus> {
        for _ in 0..40 {
            {
                let registry = lock(&self.registry);
                if let Some(agent) = registry
                    .workspaces
                    .get(&key.0)
                    .and_then(|ws| ws.agents.get(&key.1))
                    && agent.run.is_none()
                {
                    return agent.exit.clone();
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }

    // --------------------------------------------------------------- requests

    /// Decides `action` for `caller` against the workspace's topology.
    fn check(
        &self,
        caller: &Caller,
        action: &Action,
        workspace: Option<&str>,
    ) -> Result<(), ErrorBody> {
        // An agent's requests are about its own workspace, even those that
        // name none (`up`, `stop`): it is decided against that topology.
        let workspace = workspace.or(match caller {
            Caller::Agent { workspace, .. } => Some(workspace.as_str()),
            Caller::Mod { workspace, .. } => workspace.as_deref(),
            Caller::User => None,
        });
        let topology = workspace
            .and_then(|id| {
                lock(&self.registry)
                    .workspaces
                    .get(id)
                    .map(|ws| ws.topology.clone())
            })
            .unwrap_or_default();
        may(&caller.scope(), action, &topology).map_err(|refusal| {
            self.log_refusal(caller, action, &refusal);
            refusal_error(&refusal)
        })
    }

    /// Design 6.5: every refusal by a scope rule is in the log, with who
    /// asked and the rule.
    fn log_refusal(&self, caller: &Caller, action: &Action, refusal: &Refusal) {
        if let Some(rule) = refusal.rule() {
            let who = match caller {
                Caller::User => "the user".to_owned(),
                Caller::Agent { workspace, agent } => format!("{workspace}/{agent}"),
                Caller::Mod {
                    workspace, mod_id, ..
                } => match workspace {
                    Some(workspace) => format!("{workspace}/mod '{mod_id}'"),
                    None => format!("mod '{mod_id}'"),
                },
            };
            self.log(&format!(
                "refused {who} by the {rule} rule: {}",
                describe(action)
            ));
        }
    }

    /// The workspace a request is about: an agent's own, or the user's
    /// `dir`, which must be up.
    fn resolve(&self, caller: &Caller, dir: Option<&str>) -> Result<String, ErrorBody> {
        if let Caller::Agent { workspace, .. }
        | Caller::Mod {
            workspace: Some(workspace),
            ..
        } = caller
        {
            return Ok(workspace.clone());
        }
        let dir = dir.ok_or_else(|| invalid("name the workspace folder"))?;
        let found = self
            .store
            .find_by_cwd(Path::new(dir))
            .map_err(|error| invalid(error.to_string()))?;
        match found {
            Some(workspace) if lock(&self.registry).workspaces.contains_key(&workspace.id) => {
                Ok(workspace.id)
            }
            _ => Err(
                ErrorBody::new(code::NOT_FOUND, format!("no team is up in {dir}"))
                    .hint("start it first; `up` reads the team file in that folder")
                    .next(format!("{APP} up")),
            ),
        }
    }

    fn running_terminal(&self, workspace: &str, agent: &str) -> Result<TerminalId, ErrorBody> {
        let registry = lock(&self.registry);
        let ws = registry
            .workspaces
            .get(workspace)
            .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "that workspace is not up"))?;
        let rt = ws.agents.get(agent).ok_or_else(|| {
            refusal_error(&Refusal::UnknownAgent {
                agent: agent.to_owned(),
            })
        })?;
        if matches!(rt.spec.start, Start::Conductor { .. }) {
            return Err(conductor::not_a_terminal(
                agent,
                "attached to, peeked at, typed into or stopped",
            ));
        }
        rt.run
            .as_ref()
            .map(|run| run.terminal.clone())
            .ok_or_else(|| {
                ErrorBody::new(code::NOT_RUNNING, format!("agent '{agent}' is not running"))
                    .hint("`up` starts every agent of the team that is not running")
                    .next(format!("{APP} up"))
            })
    }

    fn handle(self: &Arc<Self>, caller: &Caller, request: Request) -> Result<Value, ErrorBody> {
        let to_value = |value: Result<Value, serde_json::Error>| {
            value.map_err(|error| ErrorBody::new(code::FAILED, error.to_string()))
        };
        match request {
            Request::Ping => Ok(json!({ "pong": true })),
            Request::Info => to_value(serde_json::to_value(self.info())),
            Request::Keep => {
                self.check(
                    caller,
                    &Action::Operate {
                        what: "keeping the daemon running".to_owned(),
                    },
                    None,
                )?;
                if !self.kept.swap(true, Ordering::SeqCst) && self.on_demand {
                    self.log("kept: no longer exits when idle (an explicit start)");
                }
                self.reset_idle();
                to_value(serde_json::to_value(self.info()))
            }
            Request::Up { dir } => {
                self.check(
                    caller,
                    &Action::Operate {
                        what: "starting the team".to_owned(),
                    },
                    None,
                )?;
                to_value(serde_json::to_value(self.up(&dir)?))
            }
            Request::Down { dir } => {
                self.check(
                    caller,
                    &Action::Operate {
                        what: "stopping the team".to_owned(),
                    },
                    None,
                )?;
                to_value(serde_json::to_value(self.down(&dir)?))
            }
            Request::Ls { dir, all } => {
                let ids: Vec<String> = if all && *caller == Caller::User {
                    lock(&self.registry).workspaces.keys().cloned().collect()
                } else {
                    vec![self.resolve(caller, dir.as_deref())?]
                };
                let workspaces = ids
                    .iter()
                    .filter_map(|id| self.workspace_view(caller, id, None))
                    .collect();
                to_value(serde_json::to_value(LsData { workspaces }))
            }
            Request::Status { dir, agent, seen } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                if let Some(agent) = &agent {
                    let own = matches!(caller, Caller::Agent { agent: me, .. } if me == agent);
                    if !own {
                        self.check(
                            caller,
                            &Action::ReadState {
                                agent: agent.clone(),
                            },
                            Some(&workspace),
                        )?;
                    }
                    // Seen only when a person looks: the user, printing it as
                    // text. Never a script (--json, --watch), never an agent.
                    if seen
                        && *caller == Caller::User
                        && self.states.seen(&state_key(&workspace, agent))
                    {
                        self.publish_agents();
                    }
                }
                let view = self
                    .workspace_view(caller, &workspace, agent.as_deref())
                    .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "that workspace is not up"))?;
                to_value(serde_json::to_value(view))
            }
            Request::Send { dir, agent, text } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(
                    self.send(caller, &workspace, &agent, &text)?,
                ))
            }
            Request::SendRaw { dir, agent, data } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                self.check(
                    caller,
                    &Action::Operate {
                        what: "typing raw input into a terminal".to_owned(),
                    },
                    Some(&workspace),
                )?;
                let bytes = b64_decode(&data).ok_or_else(|| invalid("data is not base64"))?;
                let terminal = self.running_terminal(&workspace, &agent)?;
                match self.modes_of(&(workspace.clone(), agent.clone())) {
                    Some(modes) => modes.type_in(&self.backend, &terminal, &bytes).map(|_| ()),
                    None => self.backend.send(&terminal, &bytes),
                }
                .map_err(|error| ErrorBody::new(code::FAILED, error.to_string()))?;
                // The human typed into it: a held `blocked` is answered.
                self.states.answered(&state_key(&workspace, &agent));
                to_value(serde_json::to_value(RawData {
                    agent,
                    bytes: bytes.len(),
                }))
            }
            Request::Report { text, blocked } => {
                to_value(serde_json::to_value(self.report(caller, &text, blocked)?))
            }
            Request::Hook {
                tool,
                event,
                state,
                message,
                final_message,
                ends_turn,
                turn,
                started_ms,
            } => to_value(serde_json::to_value(self.hook(
                caller,
                &hooks::HookEvent {
                    tool,
                    event,
                    state,
                    message,
                    final_message,
                    ends_turn,
                    turn,
                    started_ms,
                },
            )?)),
            Request::BoardShow { dir } => {
                let workspace = match caller {
                    Caller::Agent { workspace, .. }
                    | Caller::Mod {
                        workspace: Some(workspace),
                        ..
                    } => Some(workspace.clone()),
                    Caller::User | Caller::Mod { .. } => {
                        let dir = dir.ok_or_else(|| invalid("name the workspace folder"))?;
                        self.store
                            .find_by_cwd(Path::new(&dir))
                            .map_err(|error| invalid(error.to_string()))?
                            .map(|workspace| workspace.id)
                    }
                };
                let board = match &workspace {
                    Some(id) => Some(
                        self.boards
                            .get(id)
                            .map_err(|error| ErrorBody::new(code::IO, error.to_string()))?,
                    ),
                    None => None,
                };
                to_value(serde_json::to_value(BoardData {
                    workspace,
                    markdown: board
                        .as_ref()
                        .map(|b| b.markdown.clone())
                        .unwrap_or_default(),
                    updated_at: board.as_ref().map_or(0, |b| b.updated_at),
                    by: board.and_then(|b| b.by),
                }))
            }
            Request::BoardWrite {
                dir,
                mode,
                markdown,
            } => to_value(serde_json::to_value(self.board_write(
                caller,
                dir.as_deref(),
                mode,
                &markdown,
            )?)),
            Request::Reports { dir, agent } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(self.reports(
                    caller,
                    &workspace,
                    agent.as_deref(),
                )?))
            }
            Request::Wait {
                dir,
                agents,
                timeout_ms,
            } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(
                    self.wait(caller, &workspace, &agents, timeout_ms)?,
                ))
            }
            Request::Peek { dir, agent, lines } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(
                    self.peek(caller, &workspace, &agent, lines)?,
                ))
            }
            Request::AgentAdd {
                dir,
                name,
                like,
                parent,
                argv,
            } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(self.agent_add(
                    caller,
                    &workspace,
                    &name,
                    like.as_deref(),
                    parent.as_deref(),
                    argv,
                )?))
            }
            Request::AgentRm { dir, name } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(
                    self.agent_rm(caller, &workspace, &name)?,
                ))
            }
            Request::AgentStop { dir, name } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(
                    self.agent_stop(caller, &workspace, &name)?,
                ))
            }
            Request::AgentStart { dir, name } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(
                    self.agent_start(caller, &workspace, &name)?,
                ))
            }
            Request::RunStart {
                dir,
                workflow,
                task,
            } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(
                    self.run_start(caller, &workspace, &workflow, &task)?,
                ))
            }
            Request::RunStatus { dir, run } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(self.run_status_for(
                    caller,
                    &workspace,
                    run.as_deref(),
                )?))
            }
            Request::RunStop { dir, run, reason } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(self.run_stop(
                    caller,
                    &workspace,
                    run.as_deref(),
                    reason.as_deref(),
                )?))
            }
            Request::RunLetThrough { dir, run } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(self.run_let_through(
                    caller,
                    &workspace,
                    run.as_deref(),
                )?))
            }
            Request::RunLog { dir, run } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                to_value(serde_json::to_value(self.run_log(
                    caller,
                    &workspace,
                    run.as_deref(),
                )?))
            }
            Request::ModList { dir } => {
                to_value(serde_json::to_value(self.mod_list(caller, dir.as_deref())?))
            }
            Request::ModRun {
                dir,
                mod_id,
                action,
                agent,
                run,
            } => to_value(serde_json::to_value(self.mod_run(
                caller,
                dir.as_deref(),
                &mod_id,
                &action,
                agent.as_deref(),
                run.as_deref(),
            )?)),
            Request::ModRefresh { dir, mod_id, panel } => to_value(serde_json::to_value(
                self.mod_refresh(caller, dir.as_deref(), &mod_id, &panel)?,
            )),
            Request::ModReload => {
                self.check(
                    caller,
                    &Action::Operate {
                        what: "reloading the mods".to_owned(),
                    },
                    None,
                )?;
                to_value(serde_json::to_value(self.mod_reload()))
            }
            // *(polish)* The layouts on disk changed: screens that list
            // them read them again on `workspaces` (no layouts topic of its
            // own: one push, the topic the lists screens show already use).
            Request::LayoutsChanged => {
                self.check(
                    caller,
                    &Action::Operate {
                        what: "announcing a layout change".to_owned(),
                    },
                    None,
                )?;
                self.publish(Topic::Workspaces);
                Ok(serde_json::json!({}))
            }
            // *(step 7)*
            request @ (Request::PageStart { .. }
            | Request::PageStatus
            | Request::PageStop
            | Request::Layouts { .. }
            | Request::LayoutSave { .. }
            | Request::LayoutApply { .. }
            | Request::Team { .. }
            | Request::Init { .. }
            | Request::Resize { .. }) => self.page_request(caller, request),
            Request::Stop
            | Request::Subscribe { .. }
            | Request::FollowLog
            | Request::Attach { .. }
            | Request::Preview { .. }
            | Request::ModPanel { .. }
            | Request::Screen { .. } => Err(invalid("not handled here")),
        }
    }

    fn info(&self) -> ServeInfo {
        let registry = lock(&self.registry);
        ServeInfo {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            protocol: PROTOCOL,
            endpoint: self.endpoint.display.clone(),
            config_dir: self.config_dir.to_string_lossy().into_owned(),
            log: self.logger.path().to_string_lossy().into_owned(),
            state_file: files::state_file(&self.config_dir)
                .to_string_lossy()
                .into_owned(),
            started_at_ms: self.started_at_ms,
            ready_ms: *lock(&self.ready_ms),
            on_demand: self.on_demand,
            idles_out: self.idles_out(),
            workspaces: registry.workspaces.len(),
            agents_running: registry.running(),
            connections: self.connections.load(Ordering::SeqCst),
            wakes: Wakes {
                clock: self.wakes_clock.load(Ordering::Relaxed),
                gate: self.wakes_gate.load(Ordering::Relaxed),
                deliveries: self.deliveries.load(Ordering::Relaxed),
                conductor: self.wakes_conductor.load(Ordering::Relaxed),
                brain_calls: self.wakes_brain.load(Ordering::Relaxed),
                mod_processes: self.mods_wakes().0,
                mod_dispatches: self.mods_wakes().1,
                mod_dispatch_us: self.mods_wakes().2,
                mod_events: self.mods_wakes().3,
                mod_dropped: self.mods_wakes().4,
                clock_next_ms: *lock(&self.clock.next),
            },
        }
    }

    fn up(self: &Arc<Self>, dir: &str) -> Result<UpData, ErrorBody> {
        let _life = lock(&self.lifecycle);
        let dir = canonical(Path::new(dir)).map_err(|error| invalid(format!("{dir}: {error}")))?;
        let loaded = Team::load(&dir).map_err(|errors| {
            ErrorBody::new(code::TEAM_INVALID, errors.to_string())
                .hint("fix the team file; nothing was started")
                .next(format!("{APP} check"))
        })?;
        let team = loaded.team;
        // *(step 9)* The launchers' and hook adapters' own checks.
        let findings = crate::launchers::check_team(&team);
        if !findings.is_empty() {
            let text: Vec<String> = findings.iter().map(ToString::to_string).collect();
            return Err(ErrorBody::new(
                code::TEAM_INVALID,
                text.join(
                    "
",
                ),
            )
            .hint("fix the team file; nothing was started")
            .next(format!("{APP} check")));
        }
        let (workspace, _) = self
            .store
            .ensure(&dir, Some(&team.name))
            .map_err(|error| invalid(error.to_string()))?;

        let mut to_start = Vec::new();
        let mut already_running = Vec::new();
        let mut not_started = Vec::new();
        let known = lock(&self.registry).workspaces.contains_key(&workspace.id);
        // The first `up` of this daemon's life reads back what the last one
        // left: mail still to deliver, reports, a run cut short.
        let restored = if known {
            None
        } else {
            let book = MailBook::load(&self.config_dir, &workspace.id).map_err(|error| {
                ErrorBody::new(
                    code::IO,
                    format!("cannot read the workspace's mail: {error}"),
                )
            })?;
            if book.skipped_on_load() > 0 {
                self.log(&format!(
                    "{}: the mail file had {} line(s) that are not records (a write cut short); skipped",
                    workspace.id,
                    book.skipped_on_load()
                ));
            }
            let last_run = runs::recover(self, &workspace.id);
            Some((book, last_run))
        };
        {
            let mut registry = lock(&self.registry);
            if let Some((book, last_run)) = restored {
                registry.workspaces.insert(
                    workspace.id.clone(),
                    Ws {
                        workspace: workspace.clone(),
                        team: team.clone(),
                        topology: Topology::from_team(&team),
                        agents: BTreeMap::new(),
                        mail: book,
                        run: None,
                        last_run,
                        downs: 0,
                        downing: false,
                    },
                );
            }
            let Some(ws) = registry.workspaces.get_mut(&workspace.id) else {
                return Err(ErrorBody::new(code::FAILED, "the workspace vanished"));
            };
            ws.workspace = workspace.clone();
            // Agents no longer in the file and not running are forgotten;
            // running ones stay until `down`.
            ws.agents
                .retain(|name, agent| agent.run.is_some() || team.agent(name).is_some());
            let mut topology = Topology::from_team(&team);
            for (name, agent) in &ws.agents {
                if team.agent(name).is_none() {
                    topology.add(
                        name.clone(),
                        Member {
                            parent: agent.spec.parent.clone(),
                            privileged: agent.spec.privileged,
                            can_send: agent.spec.can_send.clone(),
                        },
                    );
                }
            }
            ws.topology = topology;
            ws.team = team.clone();
            for spec in &team.agents {
                let agent = ws
                    .agents
                    .entry(spec.name.clone())
                    .or_insert_with(|| AgentRt::new(spec.clone()));
                if agent.run.is_some() {
                    already_running.push(spec.name.clone());
                    continue;
                }
                agent.spec = spec.clone();
                let reason: Option<String> = match &spec.start {
                    // *(step 9)* Every launcher a valid team can name is built.
                    Start::Run(_) | Start::Launcher { .. } => None,
                    Start::Conductor { brain, .. } => {
                        // *(step 5)* Run by the daemon itself: nothing to
                        // start, and nothing missing.
                        agent.note = Some(conductor::note(brain.as_deref()));
                        continue;
                    }
                };
                agent.note = reason.clone();
                match reason {
                    Some(reason) => not_started.push(NotStarted {
                        agent: spec.name.clone(),
                        reason,
                    }),
                    None => to_start.push(spec.clone()),
                }
            }
        }

        // Started side by side: on a machine where creating a process takes
        // seconds, one at a time would multiply that by the team's size.
        let results: Vec<(AgentSpec, Result<Running, String>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = to_start
                .into_iter()
                .map(|spec| {
                    let workspace = &workspace;
                    scope.spawn(move || {
                        let result = self.start_agent(workspace, &spec);
                        (spec, result)
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok())
                .collect()
        });

        let mut started = Vec::new();
        for (spec, result) in results {
            match result {
                Ok(running) => {
                    self.register(&workspace.id, &spec.name, running);
                    started.push(spec.name);
                }
                Err(reason) => {
                    self.log(&format!(
                        "{}/{}: did not start: {reason}",
                        workspace.id, spec.name
                    ));
                    let mut registry = lock(&self.registry);
                    if let Some(agent) = registry
                        .workspaces
                        .get_mut(&workspace.id)
                        .and_then(|ws| ws.agents.get_mut(&spec.name))
                    {
                        agent.note = Some(reason.clone());
                    }
                    not_started.push(NotStarted {
                        agent: spec.name,
                        reason,
                    });
                }
            }
        }
        self.log(&format!(
            "{}: up in {} - started {:?}, already running {:?}, not started {}",
            workspace.id,
            dir.display(),
            started,
            already_running,
            not_started.len()
        ));
        self.publish_agents();
        self.idle_check();
        // *(step 6, mods)* Its mods, read once per `up`.
        self.mods_up(&workspace.id, &dir);
        let view = self
            .workspace_view(&Caller::User, &workspace.id, None)
            .ok_or_else(|| ErrorBody::new(code::FAILED, "the workspace vanished"))?;
        Ok(UpData {
            workspace: view,
            started,
            already_running,
            not_started,
            warnings: loaded.warnings.iter().map(ToString::to_string).collect(),
        })
    }

    fn start_agent(&self, workspace: &Workspace, spec: &AgentSpec) -> Result<Running, String> {
        // The daemon's own executable: what the per-run hooks run, and -
        // as `PONDLET_BIN` and first on the agent's `PATH` - the `pondlet`
        // in the agent's terminal, this very build (design 6.2, "finding
        // pondlet").
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(APP));
        // *(step 9)* The launcher for the entry, then the per-run hooks.
        let mut planned =
            crate::launchers::plan(spec, workspace).map_err(|error| error.to_string())?;
        // *(step 17)* What pondlet adds whatever the hooks (Codex: no update
        // prompt).
        if let Some(done) = crate::hooks::start_options(spec, &mut planned) {
            self.log(&format!("{}/{}: {done}", workspace.id, spec.name));
        }
        let hooks = crate::hooks::install(
            spec,
            &mut planned,
            &crate::hooks::Context::new(
                exe.clone(),
                crate::hooks::runtime_dir(&self.config_dir, &workspace.id, &spec.name),
            ),
        );
        self.log(&format!(
            "{}/{}: hooks {}",
            workspace.id,
            spec.name,
            match (&hooks.tool, hooks.installed, &hooks.reason) {
                (Some(tool), true, _) => format!("installed for {tool}"),
                (_, _, Some(reason)) => format!("not installed: {reason}"),
                _ => "not installed".to_owned(),
            }
        ));
        let mut launch = planned.launch;
        let token = random_token().map_err(|error| format!("no credential: {error}"))?;
        let path = agent_path(&exe, &launch.env);
        // Replace anything inherited from the daemon's own environment.
        for (key, value) in [
            (env_var("TOKEN"), token.clone()),
            (env_var("SOCKET"), self.endpoint.display.clone()),
            (
                env_var("CONFIG_DIR"),
                self.config_dir.to_string_lossy().into_owned(),
            ),
            (env_var("BIN"), exe.to_string_lossy().into_owned()),
        ] {
            launch.env.retain(|(existing, _)| *existing != key);
            launch.env.push((key, value));
        }
        if let Some(path) = path {
            launch.env.retain(|(existing, _)| !is_path_var(existing));
            launch.env.push(("PATH".to_owned(), path));
        }
        let briefing = briefing::read_role(Path::new(&workspace.cwd), spec);
        let started_ms = now_ms();
        // From here its credential is in the terminal's environment: a
        // connection with it waits for `register` instead of being refused.
        lock(&self.registry)
            .starting
            .push((token.clone(), Instant::now() + STARTING_HOLD));
        let info = self
            .backend
            .create(&TerminalSpec::from_launch(launch, Size::default()))
            .map_err(|error| {
                self.started_or_failed(&mut lock(&self.registry), &token);
                error.to_string()
            })?;
        Ok(Running {
            terminal: info.id,
            pid: info.pid,
            argv: info.argv,
            token,
            modes: Arc::new(Modes::default()),
            hooks,
            briefing,
            started_ms,
        })
    }

    /// Records a started agent and starts watching its terminal.
    fn register(self: &Arc<Self>, workspace: &str, agent: &str, running: Running) {
        let terminal = running.terminal.clone();
        let modes = Arc::clone(&running.modes);
        let key: Key = (workspace.to_owned(), agent.to_owned());
        let mut role = None;
        let mut briefed = None;
        let (held, gone) = {
            let mut registry = lock(&self.registry);
            // Recorded below (or ended): what waits for its credential is
            // woken once the lock is let go, and finds it or not.
            self.started_or_failed(&mut registry, &running.token);
            // Never two runs of one agent: a run already recorded keeps its
            // place, and this one - which nothing else would ever reach - is
            // ended. (Starts are serialised by the lifecycle lock, so this
            // is a guard, not a path.)
            let taken = registry
                .workspaces
                .get(workspace)
                .and_then(|ws| ws.agents.get(agent))
                .and_then(|rt| rt.run.as_ref())
                .map(|run| run.terminal.clone());
            if let Some(taken) = taken {
                drop(registry);
                self.log(&format!(
                    "{workspace}/{agent}: already running in {taken}; ending the second \
                     terminal {terminal}"
                ));
                let _ = self.backend.kill(&terminal);
                return;
            }
            // A new run starts from nothing known - cleared before the new
            // terminal is mapped, so no observation of it (an OSC 7501
            // `idle` printed at once) can land in the cell and be wiped.
            self.states.remove(&state_key(workspace, agent));
            let gone = registry.gone.remove(&terminal);
            if gone.is_none() {
                registry.terminals.insert(terminal.clone(), key.clone());
            }
            let held = registry.unmapped.remove(&terminal).unwrap_or_default();
            if let Some(rt) = registry
                .workspaces
                .get_mut(workspace)
                .and_then(|ws| ws.agents.get_mut(agent))
            {
                rt.last_hook_ms = 0;
                rt.last_turn_end = None;
                rt.stuck = None;
                rt.not_ready = None;
                rt.note = None;
                rt.delivering = false;
                rt.gate = None;
                rt.carried = false;
                rt.hooks = Some(running.hooks.clone());
                rt.hooked = false;
                rt.turn_report = None;
                rt.turn_final = None;
                rt.brain_waits = false;
                rt.briefing_turn = None;
                match &gone {
                    // It ended before it was even recorded.
                    Some(exit) => {
                        rt.run = None;
                        rt.exit = exit.clone();
                        rt.last_terminal = Some(terminal.clone());
                    }
                    None => {
                        rt.exit = None;
                        role = running.briefing.clone();
                        rt.run = Some(running);
                    }
                }
            }
            // A new process remembers nothing: its briefing is its first
            // message, typed by the delivery rule (design 6.2).
            if let Some(role) = role
                && let Some(ws) = registry.workspaces.get_mut(workspace)
            {
                let text = briefing::compose(ws, agent, &role);
                briefed = Some((briefing::queue(ws, agent, text), role.err()));
            }
            (held, gone)
        };
        if let Some((queued, unread)) = &briefed {
            if let Some(why) = unread {
                self.log(&format!(
                    "{workspace}/{agent}: briefed without its role: {why}"
                ));
            }
            self.log(&match queued {
                Ok(id) => format!("{workspace}/{agent}: briefing queued as message {id}"),
                Err(error) => format!("{workspace}/{agent}: cannot queue its briefing: {error}"),
            });
        }
        for observation in held {
            self.apply(&key, observation);
        }
        self.log(&format!("{workspace}/{agent}: started in {terminal}"));
        if gone.is_some() {
            return;
        }
        let weak = Arc::downgrade(self);
        let backend = Arc::clone(&self.backend);
        spawn("watch", move || watch(&weak, &backend, &terminal, &modes));
        if briefed.is_some() {
            // The gate is closed until it says it is idle; this records why.
            self.kick(&key);
        }
    }

    /// The lifecycle lock, for a start in `workspace` (`agent start`, `agent
    /// add`): starts are serialised with each other and with `up` and
    /// `down`, so exactly one start of an agent wins, and none lands after a
    /// `down` began - one asked for while a `down` runs, or that waited for
    /// the lock while one ran, is refused.
    fn lifecycle_for(&self, workspace: &str) -> Result<MutexGuard<'_, ()>, ErrorBody> {
        let stopped = || {
            ErrorBody::new(
                code::FAILED,
                "the team was being stopped (`down`) when this start was asked for; nothing was started",
            )
            .hint("`up` starts the team again")
            .next(format!("{APP} up"))
        };
        let downs = {
            let registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            if ws.downing {
                return Err(stopped());
            }
            ws.downs
        };
        let guard = lock(&self.lifecycle);
        let now = lock(&self.registry)
            .workspaces
            .get(workspace)
            .map(|ws| ws.downs);
        if now != Some(downs) {
            return Err(stopped());
        }
        Ok(guard)
    }

    fn down(&self, dir: &str) -> Result<DownData, ErrorBody> {
        let _life = lock(&self.lifecycle);
        let workspace = self.resolve(&Caller::User, Some(dir))?;
        if let Some(ws) = lock(&self.registry).workspaces.get_mut(&workspace) {
            ws.downs += 1;
            ws.downing = true;
        }
        let result = self.down_locked(&workspace);
        if let Some(ws) = lock(&self.registry).workspaces.get_mut(&workspace) {
            ws.downing = false;
        }
        result
    }

    /// [`Daemon::down`], under the lifecycle lock.
    fn down_locked(&self, workspace: &str) -> Result<DownData, ErrorBody> {
        let workspace = workspace.to_owned();
        let terminals: Vec<(String, TerminalId)> = {
            let mut registry = lock(&self.registry);
            if let Some(ws) = registry.workspaces.get_mut(&workspace)
                && ws.run.is_some()
            {
                self.end_run(
                    ws,
                    pondlet_core::RunOutcome::Stopped,
                    "the team was stopped (`down`)".to_owned(),
                );
            }
            registry
                .workspaces
                .get(&workspace)
                .map_or_else(Vec::new, |ws| {
                    ws.agents
                        .iter()
                        .filter_map(|(name, agent)| {
                            agent
                                .run
                                .as_ref()
                                .map(|run| (name.clone(), run.terminal.clone()))
                        })
                        .collect()
                })
        };
        let events = self
            .backend
            .events()
            .map_err(|error| ErrorBody::new(code::FAILED, error.to_string()))?;
        let mut waiting: Vec<TerminalId> = Vec::new();
        for (_, terminal) in &terminals {
            if self.backend.kill(terminal).is_ok() {
                waiting.push(terminal.clone());
            } else {
                self.retire(terminal, None);
            }
        }
        let deadline = Instant::now() + TERMINAL_GRACE;
        while !waiting.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match events.recv_timeout(left) {
                Ok(BackendEvent::Removed { id, exit, .. }) => {
                    self.retire(&id, exit);
                    waiting.retain(|terminal| *terminal != id);
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        if !waiting.is_empty() {
            return Err(ErrorBody::new(
                code::FAILED,
                format!("{} terminal(s) did not end in time", waiting.len()),
            )
            .hint("their processes may still be running")
            .next(format!("{APP} ls")));
        }
        self.log(&format!("{workspace}: down; stopped {}", terminals.len()));
        self.publish_agents();
        Ok(DownData {
            workspace,
            stopped: terminals.into_iter().map(|(name, _)| name).collect(),
        })
    }

    fn board_write(
        &self,
        caller: &Caller,
        dir: Option<&str>,
        mode: BoardMode,
        markdown: &str,
    ) -> Result<BoardData, ErrorBody> {
        let workspace = match caller {
            Caller::Agent { workspace, .. }
            | Caller::Mod {
                workspace: Some(workspace),
                ..
            } => workspace.clone(),
            Caller::User | Caller::Mod { .. } => {
                let dir = dir.ok_or_else(|| invalid("name the workspace folder"))?;
                self.store
                    .ensure(Path::new(dir), None)
                    .map_err(|error| invalid(error.to_string()))?
                    .0
                    .id
            }
        };
        self.check(caller, &Action::WriteBoard, Some(&workspace))?;
        let by = caller.name();
        let board = self
            .boards
            .write(&workspace, mode, markdown, Some(&by))
            .map_err(|error| ErrorBody::new(code::INVALID, error.to_string()))?;
        self.bus
            .publish(Event::for_workspace(Topic::Board, workspace.clone()));
        Ok(BoardData {
            workspace: Some(workspace),
            markdown: board.markdown,
            updated_at: board.updated_at,
            by: board.by,
        })
    }

    fn workspace_view(
        &self,
        caller: &Caller,
        id: &str,
        only: Option<&str>,
    ) -> Option<WorkspaceView> {
        let registry = lock(&self.registry);
        let ws = registry.workspaces.get(id)?;
        // Who the caller may see; `only` narrows the agents listed, not the
        // workspace's state and counts, which stay the workspace's.
        let may_see = |name: &str| -> bool {
            match caller {
                // A mod reads only with `read`, checked before this.
                Caller::User | Caller::Mod { .. } => true,
                Caller::Agent { agent, .. } => {
                    agent == name
                        || may(
                            &caller.scope(),
                            &Action::ReadState {
                                agent: name.to_owned(),
                            },
                            &ws.topology,
                        )
                        .is_ok()
                }
            }
        };
        let now = now_ms();
        let rolled = roll_up(
            ws.agents
                .iter()
                .filter(|(name, rt)| rt.run.is_some() && may_see(name))
                .map(|(name, _)| self.states.cell(&state_key(id, name)).view_at(now).state),
        );
        let agents: Vec<AgentView> = ws
            .agents
            .iter()
            .filter(|(name, _)| may_see(name) && only.is_none_or(|wanted| wanted == *name))
            .map(|(name, rt)| {
                let view = self.states.cell(&state_key(id, name)).view_at(now);
                let last_report = ws
                    .mail
                    .reports()
                    .iter()
                    .rev()
                    .find(|report| report.from == *name)
                    .map(|report| topology::report_view(&ws.mail, report));
                let inbox: Vec<&pondlet_core::mail::Mail> = ws.mail.inbox(name).collect();
                let undelivered = inbox.iter().filter(|mail| mail.status.is_waiting()).count();
                let unconfirmed = inbox
                    .iter()
                    .filter(|mail| mail.status == MailStatus::Unconfirmed)
                    .count();
                AgentView {
                    name: name.clone(),
                    parent: rt.spec.parent.clone(),
                    privileged: rt.spec.privileged,
                    running: rt.run.is_some(),
                    pid: rt.run.as_ref().and_then(|run| run.pid),
                    terminal: rt.run.as_ref().map(|run| run.terminal.to_string()),
                    argv: rt
                        .run
                        .as_ref()
                        .map(|run| run.argv.clone())
                        .unwrap_or_default(),
                    state: view.state,
                    source: view.source,
                    message: view.message,
                    since_ms: view.at_ms,
                    bracketed_paste: rt
                        .run
                        .as_ref()
                        .is_some_and(|run| run.modes.bracketed_paste.load(Ordering::Relaxed)),
                    last_output_ms: rt
                        .run
                        .as_ref()
                        .map(|run| run.modes.last_output_ms.load(Ordering::Relaxed))
                        .filter(|at| *at > 0),
                    inbox: Inbox {
                        undelivered,
                        unconfirmed,
                        total: inbox.len(),
                        messages: inbox
                            .iter()
                            .rev()
                            .take(20)
                            .rev()
                            .map(|mail| message_view(mail))
                            .collect(),
                    },
                    delivery: if undelivered > 0 || rt.stuck.is_some() {
                        rt.stuck
                            .clone()
                            .or_else(|| rt.not_ready.clone())
                            .or_else(|| rt.gate.clone())
                    } else {
                        None
                    },
                    attention: rt
                        .run
                        .as_ref()
                        .and(rt.stuck.clone().or_else(|| rt.not_ready.clone())),
                    added: rt.added,
                    last_report,
                    exit: if rt.run.is_none() {
                        rt.exit.clone()
                    } else {
                        None
                    },
                    note: rt.note.clone(),
                    hooks: rt.hooks.clone(),
                    briefing: briefing::view(ws, name, rt),
                }
            })
            .collect();
        Some(WorkspaceView {
            id: id.to_owned(),
            name: ws.workspace.name.clone(),
            dir: ws.workspace.cwd.clone(),
            root: ws.team.root.clone(),
            state: rolled.state,
            counts: rolled.counts,
            agents,
            run: ws.run.as_ref().map(|run| self.live_view(ws, run)),
        })
    }
}

/// Follows one terminal's output for the modes the program switches and
/// when it last wrote. Ends with the terminal.
fn watch(daemon: &Weak<Daemon>, backend: &Arc<PtyBackend>, terminal: &TerminalId, modes: &Modes) {
    let mut tracker = ModeTracker::new();
    let feed = |bytes: &[u8], tracker: &mut ModeTracker| {
        if bytes.is_empty() {
            return;
        }
        modes.last_output_ms.store(now_ms(), Ordering::SeqCst);
        modes.output_since_typed.store(true, Ordering::SeqCst);
        if modes.kick_on_output.swap(false, Ordering::SeqCst)
            && let Some(daemon) = daemon.upgrade()
        {
            daemon.output_kick(terminal);
        }
        if tracker.feed(bytes) {
            modes
                .bracketed_paste
                .store(tracker.bracketed_paste(), Ordering::SeqCst);
            if let Some(daemon) = daemon.upgrade() {
                daemon.publish_agents();
                // *(step 17)* Nothing is typed without bracketed paste: its
                // turning on is what the gate waits for.
                if tracker.bracketed_paste() {
                    daemon.output_kick(terminal);
                }
            }
        }
    };
    let mut lagged = 0;
    loop {
        let Ok(stream) = backend.subscribe(terminal) else {
            return;
        };
        if lagged > 0 {
            // A fresh replay may repeat a mode switch already seen; the
            // tracker only reports changes, so that is harmless.
            tracker = ModeTracker::new();
        }
        feed(&stream.replay, &mut tracker);
        loop {
            match stream.recv() {
                Ok(chunk) => feed(&chunk, &mut tracker),
                Err(RecvError::Lagged) => break,
                Err(_) => return,
            }
        }
        lagged += 1;
    }
}

/// Whether an environment variable's name is the program search path's
/// (`Path` and `PATH` are one variable on Windows).
fn is_path_var(name: &str) -> bool {
    if cfg!(windows) {
        name.eq_ignore_ascii_case("PATH")
    } else {
        name == "PATH"
    }
}

/// The `PATH` an agent is started with, when it must differ from the one it
/// would get (the launch's, else the daemon's own): `pondlet` typed in the
/// agent's terminal (or run by its skill, a launcher's child) must be this
/// build. If a plain search of that `PATH` already finds this executable
/// first, it is left exactly as it is (`None`); if it finds no `pondlet`, or
/// another build first, the daemon's folder is put in front. `None` also
/// when the folder cannot be joined (a separator in its name). A search of
/// the entries, no process.
fn agent_path(exe: &Path, env: &[(String, String)]) -> Option<String> {
    let folder = exe
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())?;
    let inherited = env
        .iter()
        .rev()
        .find(|(key, _)| is_path_var(key))
        .map(|(_, value)| std::ffi::OsString::from(value))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let pathext = env
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATHEXT"))
        .map(|(_, value)| std::ffi::OsString::from(value))
        .or_else(|| std::env::var_os("PATHEXT"));
    if finds_itself(exe, &inherited, pathext.as_deref()) {
        return None;
    }
    let mut parts = vec![folder.to_path_buf()];
    parts.extend(std::env::split_paths(&inherited));
    std::env::join_paths(parts)
        .ok()
        .map(|joined| joined.to_string_lossy().into_owned())
}

/// Whether the first `pondlet` a search of `path` finds is `exe` itself (the
/// same file, by canonical path). On Windows a name is tried with each of
/// `pathext`'s extensions in order (default `.COM;.EXE;.BAT;.CMD`), as a
/// shell does; elsewhere the bare name, which must be a file.
fn finds_itself(exe: &Path, path: &std::ffi::OsStr, pathext: Option<&std::ffi::OsStr>) -> bool {
    let names: Vec<String> = if cfg!(windows) {
        pathext
            .map_or_else(
                || ".COM;.EXE;.BAT;.CMD".to_owned(),
                |ext| ext.to_string_lossy().into_owned(),
            )
            .split(';')
            .filter(|ext| !ext.is_empty())
            .map(|ext| format!("{APP}{}", ext.to_ascii_lowercase()))
            .collect()
    } else {
        vec![APP.to_owned()]
    };
    let Ok(itself) = canonical(exe) else {
        return false;
    };
    let first = std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file());
    first.is_some_and(|found| canonical(&found).is_ok_and(|found| found == itself))
}

fn parse_topics(topics: &[String]) -> Result<Vec<Topic>, ErrorBody> {
    if topics.is_empty() {
        return Err(invalid(
            "name at least one topic: agents, workspaces, board, reports, runs",
        ));
    }
    topics
        .iter()
        .map(|topic| {
            Topic::parse(topic).ok_or_else(|| {
                invalid(format!(
                    "'{topic}' is not a topic; the topics are agents, workspaces, board, reports and runs"
                ))
            })
        })
        .collect()
}

fn topic_name(topic: Topic) -> &'static str {
    match topic {
        Topic::Agents => "agents",
        Topic::Workspaces => "workspaces",
        Topic::Board => "board",
        Topic::Reports => "reports",
        Topic::Runs => "runs",
    }
}

/// A message as `ls` and `status` show it.
fn message_view(mail: &pondlet_core::mail::Mail) -> MessageView {
    let (via, channel) = match &mail.via {
        Via::Direct => ("direct", None),
        Via::Channel { channel } => ("channel", Some(channel.clone())),
        Via::Wire => ("wire", None),
        Via::Report { .. } => ("report", None),
        Via::Briefing => ("briefing", None),
    };
    MessageView {
        id: mail.id,
        from: mail.from.clone(),
        text: mail.text.clone(),
        at_ms: mail.at_ms,
        status: mail.status.as_str().to_owned(),
        via: via.to_owned(),
        channel,
        note: mail.note.clone(),
        run: mail.run.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every size a client sends is held to the page's limits; 0 means the
    /// client did not say.
    #[test]
    fn a_client_size_is_clamped_to_the_page_limits() {
        assert_eq!(client_size(60_000, 60_000), Some(Size::new(1000, 500)));
        assert_eq!(client_size(65_535, 3), Some(Size::new(1000, 3)));
        assert_eq!(client_size(1, 1), Some(Size::new(2, 2)));
        assert_eq!(client_size(120, 40), Some(Size::new(120, 40)));
        assert_eq!(client_size(0, 40), None);
        assert_eq!(client_size(80, 0), None);
    }
}
