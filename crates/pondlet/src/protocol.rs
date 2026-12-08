//! The IPC protocol between the CLI (and, later, the TUI, agent skills and
//! hooks) and `serve`: JSON lines over the per-user endpoint
//! ([`crate::endpoint`]). Every frame is one JSON object on one line, at most
//! [`MAX_LINE`] bytes, tagged by `"t"`. `docs/ipc.md` describes it for people;
//! this module is the definition.
//!
//! A connection opens with a versioned hello in each direction. After it the
//! client sends requests and reads one reply per request, in order. Two
//! requests turn the connection into a stream for good: `subscribe` (the
//! daemon pushes `event` frames; the client sends nothing more and closes to
//! stop) and `attach` (terminal output one way, input and resizes the
//! other). `follow-log` streams `log` frames the same way.

use std::collections::BTreeMap;

use pondlet_core::board::BoardMode;
use pondlet_core::state::WorkspaceState;
use pondlet_core::{AgentState, ExitStatus, Source};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// *(step 5)* How an agent's `note` begins when it is the built-in top
/// agent, which the daemon runs itself (no terminal, no process).
pub const CONDUCTOR_NOTE: &str = "the built-in top agent";

/// The protocol version both sides state in their hello. A daemon refuses a
/// client of another version with the `protocol` error, whose next command
/// restarts the daemon.
pub const PROTOCOL: u32 = 1;

/// The longest frame either side accepts, in bytes.
pub const MAX_LINE: usize = 4 * 1024 * 1024;

/// What a client sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "kebab-case")]
pub enum ClientFrame {
    /// The first frame. `token` is an agent's credential; the user presents
    /// none.
    Hello {
        protocol: u32,
        client: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    Req {
        id: u64,
        request: Request,
    },
    /// Attached: input for the terminal, base64.
    In {
        data: String,
    },
    /// Attached: the client's terminal changed size. *(step 12)* On a
    /// `mod-panel` stream: the viewer shows the panel at this size now.
    Resize {
        cols: u16,
        rows: u16,
    },
    /// Attached: the user pressed the detach key.
    Detach,
}

/// What the daemon sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "kebab-case")]
pub enum ServerFrame {
    Hello {
        protocol: u32,
        server: String,
        pid: u32,
        scope: ScopeInfo,
    },
    /// The connection is refused (unknown credential, wrong protocol); the
    /// daemon closes it after this frame.
    Refused { error: ErrorBody },
    /// The answer to request `id`. `took_us` is how long the daemon spent on
    /// it, from reading the request to writing this reply.
    Reply {
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Value::is_null")]
        data: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<ErrorBody>,
        took_us: u64,
    },
    /// Subscribed: something changed; refetch it. Carries no data.
    Event {
        topic: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<String>,
    },
    /// Following the log: one line.
    Log { line: String },
    /// Attached: terminal output, base64.
    Out { data: String },
    /// Attached: the terminal is gone.
    Exit {
        #[serde(default)]
        exit: Option<ExitStatus>,
    },
    /// Attached: the stream ended for another reason (detached, the
    /// daemon is stopping, the client fell too far behind).
    End { reason: String },
    /// Previewing (step 6): the terminal changed size; the output after
    /// this is drawn for the new size.
    Resized { cols: u16, rows: u16 },
    /// *(step 6, mods)* Watching a mod's panel: its output or its state
    /// changed. Sent only on a `mod-panel` stream.
    Panel { panel: crate::mods::wire::PanelView },
    /// *(step 7)* A `screen` stream: the terminal's screen as the daemon's
    /// screen model reads it - every row when `full` (the first frame, a
    /// new size, after falling behind), else only the rows that changed
    /// since the last frame this client was sent. `cursor` is `[row, col]`,
    /// absent while the program hides it.
    Screen {
        cols: u16,
        rows: u16,
        full: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<[u16; 2]>,
        lines: Vec<ScreenLine>,
    },
}

/// *(step 7)* One row of a [`ServerFrame::Screen`]: its index from the top
/// and its runs (none for a blank row).
pub type ScreenLine = (u16, Vec<Run>);

/// *(step 7)* [`Run::flags`] bits; `WIDE` marks a run of characters that
/// take two cells each.
pub mod run_flags {
    pub const BOLD: u8 = 1;
    pub const DIM: u8 = 2;
    pub const ITALIC: u8 = 4;
    pub const UNDERLINE: u8 = 8;
    pub const INVERSE: u8 = 16;
    pub const STRIKE: u8 = 32;
    pub const WIDE: u8 = 64;
}

/// *(step 7)* A colour on the wire: an index (0-255) or true colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunColor {
    Index(u8),
    Rgb(u8, u8, u8),
}

/// *(step 7)* A stretch of a terminal row drawn alike. On the wire it is an
/// array, trailing defaults left out: `["text"]`, `["text", fg]`,
/// `["text", fg, bg, flags]`, where a colour is `null` (the terminal's
/// default), a number (an index) or `"#rrggbb"`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub fg: Option<RunColor>,
    pub bg: Option<RunColor>,
    pub flags: u8,
}

fn color_value(color: Option<RunColor>) -> Value {
    match color {
        None => Value::Null,
        Some(RunColor::Index(index)) => Value::from(index),
        Some(RunColor::Rgb(r, g, b)) => Value::from(format!("#{r:02x}{g:02x}{b:02x}")),
    }
}

fn color_of(value: &Value) -> Result<Option<RunColor>, String> {
    match value {
        Value::Null => Ok(None),
        Value::Number(number) => number
            .as_u64()
            .and_then(|index| u8::try_from(index).ok())
            .map(|index| Some(RunColor::Index(index)))
            .ok_or_else(|| format!("{number} is not a colour index")),
        Value::String(text) => {
            let hex = text
                .strip_prefix('#')
                .filter(|hex| hex.len() == 6)
                .ok_or_else(|| format!("{text} is not #rrggbb"))?;
            let byte =
                |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).map_err(|e| e.to_string());
            Ok(Some(RunColor::Rgb(byte(0)?, byte(2)?, byte(4)?)))
        }
        other => Err(format!("{other} is not a colour")),
    }
}

impl Serialize for Run {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut parts = vec![Value::from(self.text.as_str())];
        if self.fg.is_some() || self.bg.is_some() || self.flags != 0 {
            parts.push(color_value(self.fg));
        }
        if self.bg.is_some() || self.flags != 0 {
            parts.push(color_value(self.bg));
        }
        if self.flags != 0 {
            parts.push(Value::from(self.flags));
        }
        parts.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Run {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let parts = Vec::<Value>::deserialize(deserializer)?;
        let text = parts
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| D::Error::custom("a run starts with its text"))?
            .to_owned();
        let color = |index: usize| match parts.get(index) {
            Some(value) => color_of(value).map_err(D::Error::custom),
            None => Ok(None),
        };
        Ok(Run {
            text,
            fg: color(1)?,
            bg: color(2)?,
            flags: parts
                .get(3)
                .and_then(Value::as_u64)
                .and_then(|flags| u8::try_from(flags).ok())
                .unwrap_or(0),
        })
    }
}

/// Who the daemon decided the caller is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ScopeInfo {
    User,
    Agent {
        workspace: String,
        agent: String,
    },
    /// *(step 6, mods)* A mod's command: its id, the workspace it runs for
    /// (none for the global context) and the permissions it carries.
    Mod {
        #[serde(rename = "mod")]
        mod_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<String>,
        permissions: Vec<pondlet_core::mods::Permission>,
    },
}

/// A request. `dir` is the workspace folder as the client resolved it; an
/// agent's requests are always about its own workspace and `dir` is ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args", rename_all = "kebab-case")]
pub enum Request {
    Ping,
    /// The daemon's own facts ([`ServeInfo`]).
    Info,
    /// Make an on-demand daemon behave as an explicitly started one: it no
    /// longer exits when idle. User only.
    Keep,
    /// Stop every agent and exit. User only.
    Stop,
    /// Start the team in `dir`. User only.
    Up {
        dir: String,
    },
    /// Stop the team in `dir`. User only.
    Down {
        dir: String,
    },
    /// The agents of the workspace at `dir`, or of every running workspace.
    Ls {
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        all: bool,
    },
    /// One workspace, or one agent of it. `seen`: a person is looking at
    /// the agent (`status <agent>` printed as text), which turns `done`
    /// into `idle`; honoured for the user only.
    Status {
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        seen: bool,
    },
    /// Put a message in an agent's inbox, or (`agent` = `#channel`) in the
    /// inbox of every listener but the sender. The delivery rule types it.
    Send {
        #[serde(default)]
        dir: Option<String>,
        agent: String,
        text: String,
    },
    /// Write bytes (base64) to an agent's terminal now. User only.
    SendRaw {
        #[serde(default)]
        dir: Option<String>,
        agent: String,
        data: String,
    },
    /// An agent hands a report up and sets its state. Agents only.
    Report {
        text: String,
        blocked: bool,
    },
    BoardShow {
        #[serde(default)]
        dir: Option<String>,
    },
    BoardWrite {
        #[serde(default)]
        dir: Option<String>,
        mode: BoardMode,
        markdown: String,
    },
    /// Turn this connection into an event stream. Topics: `agents`,
    /// `workspaces`, `board`.
    Subscribe {
        topics: Vec<String>,
    },
    /// Turn this connection into a stream of the daemon's log lines.
    FollowLog,
    /// Turn this connection into the agent's terminal. User only.
    Attach {
        #[serde(default)]
        dir: Option<String>,
        agent: String,
        cols: u16,
        rows: u16,
    },
    /// The reports the caller may read, newest last; one agent's with
    /// `agent`.
    Reports {
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        agent: Option<String>,
    },
    /// Answer when a report arrives (from one of `agents`, or any the
    /// caller may read), or after `timeout_ms` with none.
    Wait {
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        agents: Vec<String>,
        timeout_ms: u64,
    },
    /// An agent's recent screen as plain text.
    Peek {
        #[serde(default)]
        dir: Option<String>,
        agent: String,
        #[serde(default)]
        lines: Option<usize>,
    },
    /// Add an agent at run time, below `parent`, and start it.
    AgentAdd {
        #[serde(default)]
        dir: Option<String>,
        name: String,
        #[serde(default)]
        like: Option<String>,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        argv: Vec<String>,
    },
    /// Stop (if running) and remove an agent.
    AgentRm {
        #[serde(default)]
        dir: Option<String>,
        name: String,
    },
    AgentStop {
        #[serde(default)]
        dir: Option<String>,
        name: String,
    },
    AgentStart {
        #[serde(default)]
        dir: Option<String>,
        name: String,
    },
    /// Start a run of `workflow`: post `task` at its `enter`.
    RunStart {
        #[serde(default)]
        dir: Option<String>,
        workflow: String,
        task: String,
    },
    /// One run (default: the one going, else the latest).
    RunStatus {
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        run: Option<String>,
    },
    RunStop {
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        run: Option<String>,
        /// *(wp23)* Why, said in the run's end.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// *(wp23)* The run the loop guard held goes on, and the message it
    /// held is typed once more. The person, and the workspace's top agent
    /// while the run waits on it; nobody else.
    RunLetThrough {
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        run: Option<String>,
    },
    /// A run's log, record by record.
    RunLog {
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        run: Option<String>,
    },
    /// Turn this connection into the agent's terminal output, without
    /// resizing it, typing into it or counting as seen (step 6: the TUI's
    /// `terminal` panel).
    Preview {
        #[serde(default)]
        dir: Option<String>,
        agent: String,
    },
    /// *(step 9)* An agent CLI's own hook says where its turn is (`pondlet
    /// hook`, installed per run). Agents only: the credential names the
    /// agent, so an agent sets only its own state.
    Hook {
        /// The hook adapter (`claude`, `codex`, ...).
        tool: String,
        /// The tool's own event name, for the log.
        event: String,
        /// `working`, `blocked`, `done` or `idle`.
        state: AgentState,
        /// Why it is blocked (a permission prompt's text), when the tool
        /// says.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// The turn's final assistant message, at the end of a turn, when the
        /// tool provides it: what the agent's wires carry (design 6.2).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        final_message: Option<String>,
        /// The event ends a turn, so the agent's wires fire on it even when
        /// no hook said the turn began (a tool whose only hook is its turn
        /// end).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ends_turn: bool,
        /// *(step 17)* The tool's own id of the turn that ended, when it
        /// gives one (Codex's `turn-id`). A turn end with the same id as the
        /// last one applied for the agent is heard and not applied: Codex
        /// has been seen to run `notify` twice for one turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<String>,
        /// When the hook process itself was created, ms since the epoch:
        /// hooks are separate processes that can arrive out of order, and
        /// the daemon orders them by this (never trusted beyond "not in the
        /// future, not before the agent started").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_ms: Option<u64>,
    },
    /// *(step 6, mods)* The mods installed for the workspace at `dir` (its
    /// own, then the user's). User only.
    ModList {
        #[serde(default)]
        dir: Option<String>,
    },
    /// *(step 6, mods)* Runs a mod's action once and answers when it ended,
    /// with its output. The context is the most specific the action
    /// declares and the request has: `agent`, `run`, `workspace` (`dir`
    /// names one that is up), `global`. User only.
    ModRun {
        #[serde(default)]
        dir: Option<String>,
        #[serde(rename = "mod")]
        mod_id: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
    },
    /// *(step 6, mods)* A mod's panel: its latest output. With `watch` the
    /// connection becomes a stream of `panel` frames, and the panel counts
    /// as looked at (it runs, and an `interval:N` one keeps refreshing)
    /// until the client closes it. User only.
    ModPanel {
        #[serde(default)]
        dir: Option<String>,
        #[serde(rename = "mod")]
        mod_id: String,
        panel: String,
        #[serde(default)]
        watch: bool,
        /// *(step 12)* With `watch`: how many columns and rows the viewer
        /// shows the panel at. The panel's command runs with `COLUMNS` and
        /// `LINES` of the largest viewer (80 x 24 for one that says none);
        /// `{"t":"resize","cols","rows"}` on the stream says a new size.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cols: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rows: Option<u16>,
    },
    /// *(step 6, mods)* Runs a panel's command now (unless it is running);
    /// whoever watches it gets the output. User only.
    ModRefresh {
        #[serde(default)]
        dir: Option<String>,
        #[serde(rename = "mod")]
        mod_id: String,
        panel: String,
    },
    /// *(step 6, mods)* The installed mods changed (`mod install`, `update`,
    /// `remove`, `events`): read them again; end what runs of a mod that is
    /// gone or changed. User only.
    ModReload,
    /// *(step 7)* Serve the page (start listening if it is not), and mint a
    /// fresh one-time sign-in key. `dir` is the folder `pondlet page` was
    /// run in: the page's "here". User only.
    PageStart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// *(step 7)* Whether the page is served, where, and to how many.
    PageStatus,
    /// *(step 7)* Stop serving the page: every client is closed, every
    /// session and key ends, the port is freed. User only.
    PageStop,
    /// *(step 7)* Every layout (as `layout list` finds them, with the
    /// workspace's at `dir`) and the active one, whole.
    Layouts {
        #[serde(default)]
        dir: Option<String>,
    },
    /// *(step 7)* Save a layout as one of the user's
    /// (`<config>/layouts/<id>.json`); never over one without `force`.
    /// User only.
    LayoutSave {
        layout: Value,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
    },
    /// *(polish)* The layouts on disk changed (`layout apply`, `import`,
    /// `rm`, run elsewhere): publish `workspaces`, on which a page reads
    /// its layout list again. What the CLI sends to a running daemon (it
    /// never starts one). User only.
    LayoutsChanged,
    /// *(step 12)* `pondlet layout apply <id>` for the page's "add to my
    /// layouts": a template is copied into the user's layouts (unless a
    /// layout of that id is found, with the workspace's at `dir`), and the
    /// layout made active; `workspaces` is published. User only.
    LayoutApply {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// *(step 7)* The team file's workflows and channels.
    Team {
        #[serde(default)]
        dir: Option<String>,
    },
    /// *(step 7)* Write a starter team file into `dir` (as `pondlet init`;
    /// never over one). User only.
    Init {
        dir: String,
    },
    /// *(step 7)* Resize an agent's terminal (the page's "fit"). User only.
    Resize {
        #[serde(default)]
        dir: Option<String>,
        agent: String,
        cols: u16,
        rows: u16,
    },
    /// *(step 7)* Turn this connection (on the page's WebSocket: this
    /// stream) into the agent's screen as rows ([`ServerFrame::Screen`]).
    /// Decided as `peek`; not "seen"; never resizes.
    Screen {
        #[serde(default)]
        dir: Option<String>,
        agent: String,
    },
}

impl Request {
    /// The op's name, as on the wire.
    pub fn op(&self) -> &'static str {
        match self {
            Self::Ping => "ping",
            Self::Info => "info",
            Self::Keep => "keep",
            Self::Stop => "stop",
            Self::Up { .. } => "up",
            Self::Down { .. } => "down",
            Self::Ls { .. } => "ls",
            Self::Status { .. } => "status",
            Self::Send { .. } => "send",
            Self::SendRaw { .. } => "send-raw",
            Self::Report { .. } => "report",
            Self::BoardShow { .. } => "board-show",
            Self::BoardWrite { .. } => "board-write",
            Self::Subscribe { .. } => "subscribe",
            Self::FollowLog => "follow-log",
            Self::Attach { .. } => "attach",
            Self::Reports { .. } => "reports",
            Self::Wait { .. } => "wait",
            Self::Peek { .. } => "peek",
            Self::AgentAdd { .. } => "agent-add",
            Self::AgentRm { .. } => "agent-rm",
            Self::AgentStop { .. } => "agent-stop",
            Self::AgentStart { .. } => "agent-start",
            Self::RunStart { .. } => "run-start",
            Self::RunStatus { .. } => "run-status",
            Self::RunStop { .. } => "run-stop",
            Self::RunLetThrough { .. } => "run-let-through",
            Self::RunLog { .. } => "run-log",
            Self::Preview { .. } => "preview",
            Self::Hook { .. } => "hook",
            Self::ModList { .. } => "mod-list",
            Self::ModRun { .. } => "mod-run",
            Self::ModPanel { .. } => "mod-panel",
            Self::ModRefresh { .. } => "mod-refresh",
            Self::ModReload => "mod-reload",
            Self::PageStart { .. } => "page-start",
            Self::PageStatus => "page-status",
            Self::PageStop => "page-stop",
            Self::Layouts { .. } => "layouts",
            Self::LayoutSave { .. } => "layout-save",
            Self::LayoutsChanged => "layouts-changed",
            Self::LayoutApply { .. } => "layout-apply",
            Self::Team { .. } => "team",
            Self::Init { .. } => "init",
            Self::Resize { .. } => "resize",
            Self::Screen { .. } => "screen",
        }
    }
}

/// An error, as the CLI prints it: a code, the message, a hint, and the
/// exact next commands - in that order, the hint never repeated among them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<String>,
}

impl ErrorBody {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            hint: None,
            next: Vec::new(),
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn next(mut self, command: impl Into<String>) -> Self {
        self.next.push(command.into());
        self
    }
}

/// The error codes. Stable: scripts match on them.
pub mod code {
    /// A scope rule refused the request; the message is the rule's text.
    pub const REFUSED: &str = "refused";
    /// The connection presented a credential no running agent holds.
    pub const UNKNOWN_CREDENTIAL: &str = "unknown-credential";
    /// Client and daemon speak different protocol versions.
    pub const PROTOCOL: &str = "protocol";
    pub const NOT_FOUND: &str = "not-found";
    pub const INVALID: &str = "invalid";
    pub const EXISTS: &str = "exists";
    pub const TEAM_INVALID: &str = "team-invalid";
    pub const NOT_RUNNING: &str = "not-running";
    pub const UNSUPPORTED: &str = "unsupported";
    pub const NEEDS_TERMINAL: &str = "needs-terminal";
    pub const FAILED: &str = "failed";
    pub const IO: &str = "io";
    /// The daemon has begun to stop (idle, `serve stop`, a signal) and takes
    /// no new request: wait for it to be gone and start a new one.
    pub const GOING: &str = "going";
}

/// The daemon's facts: `info`, and what `serve start` / `status` print.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServeInfo {
    pub pid: u32,
    pub version: String,
    pub protocol: u32,
    pub endpoint: String,
    pub config_dir: String,
    pub log: String,
    pub state_file: String,
    pub started_at_ms: u64,
    /// From the start of `main` to listening, in milliseconds (design 7:
    /// at most 150 ms; the OS's own process creation is not included).
    pub ready_ms: f64,
    /// Started by a command that needed it, rather than by `serve start`.
    pub on_demand: bool,
    /// Whether it exits after a quiet period with nothing running.
    pub idles_out: bool,
    pub workspaces: usize,
    pub agents_running: usize,
    pub connections: usize,
    /// How often the daemon woke for something other than a request: the
    /// performance rules (design 7) are checked against these.
    #[serde(default)]
    pub wakes: Wakes,
}

/// Counters of the daemon's own wake-ups.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wakes {
    /// The clock thread woke (a deadline passed).
    pub clock: u64,
    /// The delivery gate was evaluated for an agent with mail waiting.
    pub gate: u64,
    /// Deliveries typed.
    pub deliveries: u64,
    /// *(step 5)* Times the conductor looked at a run for a stall (on a
    /// state change or a delivery ending; never on a timer).
    #[serde(default)]
    pub conductor: u64,
    /// *(step 5)* Brain processes started (one per decision attempt).
    #[serde(default)]
    pub brain_calls: u64,
    /// *(step 6, mods)* Processes started for mods (actions, events,
    /// panels). Zero with no mod in use.
    #[serde(default)]
    pub mod_processes: u64,
    /// *(step 6, mods)* Times the event dispatcher looked at a change (it
    /// exists only while some mod has its events on).
    #[serde(default)]
    pub mod_dispatches: u64,
    /// *(step 6, mods)* The dispatcher's own time over those looks, in
    /// microseconds.
    #[serde(default)]
    pub mod_dispatch_us: u64,
    /// *(step 6, mods)* Events queued for mods, and those dropped because a
    /// mod was slower than the events.
    #[serde(default)]
    pub mod_events: u64,
    #[serde(default)]
    pub mod_dropped: u64,
    /// The clock's next deadline (milliseconds since the epoch), when one
    /// is set: a wake still to come. A test that counts the wakes over a
    /// span waits until there is none, so a timer set before the span
    /// (an agent's activity window) is not counted in it.
    #[serde(default)]
    pub clock_next_ms: Option<u64>,
}

/// One agent as `ls` and `status` show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentView {
    pub name: String,
    pub parent: Option<String>,
    pub privileged: bool,
    pub running: bool,
    pub pid: Option<u32>,
    pub terminal: Option<String>,
    pub argv: Vec<String>,
    pub state: AgentState,
    pub source: Source,
    pub message: Option<String>,
    /// Milliseconds since the epoch the state rests on.
    pub since_ms: Option<u64>,
    /// Whether the program has bracketed paste on (`?2004`), read from its
    /// output. Delivery (a later step) types differently when it is.
    pub bracketed_paste: bool,
    pub last_output_ms: Option<u64>,
    pub inbox: Inbox,
    /// Why waiting mail is not being typed now (the delivery rule's gate),
    /// when there is waiting mail.
    #[serde(default)]
    pub delivery: Option<String>,
    /// *(step 17)* Something the person must look at for the agent to go on:
    /// a message typed whose Enter was not pressed (its screen did not show
    /// the text), or an agent whose hooks have not said it is ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<String>,
    /// Added at run time (`agent add`) rather than by the team file.
    #[serde(default)]
    pub added: bool,
    pub last_report: Option<ReportView>,
    /// How it last ended, when it is not running.
    pub exit: Option<ExitStatus>,
    /// Why it is not running, when that is not an exit (e.g. its launcher
    /// is not in this build).
    pub note: Option<String>,
    /// *(step 9)* Whether hook state sources were installed for its run,
    /// and why not. `None` for an agent never started (or the conductor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<HooksView>,
    /// Whether, and when, it was briefed (design 6.2): `None` for the
    /// conductor, and for an agent with a role never started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub briefing: Option<BriefingView>,
}

/// The briefing of an agent's latest start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefingView {
    /// `off` (`brief = false`), `no-role` (nothing to brief it with), or the
    /// briefing message's status: `undelivered`, `typing`, `delivered`,
    /// `unconfirmed`, `cancelled`.
    pub status: String,
    /// The briefing message, in the agent's inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// When it was queued (the terminal was started), ms since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_ms: Option<u64>,
    /// When its status was last set (typed, confirmed, cancelled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl BriefingView {
    /// An agent that is not briefed, and why (`off`, `no-role`).
    pub fn without(status: &str) -> Self {
        Self {
            status: status.to_owned(),
            ..Self::default()
        }
    }
}

/// *(step 9)* The hook state source of one agent's run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksView {
    /// The hook adapter, when one was chosen (`claude`, `codex`, ...).
    pub tool: Option<String>,
    /// The per-run hook configuration was handed to the agent.
    pub installed: bool,
    /// Why not, when not: an unknown tool, a tool with no per-run door, the
    /// user's own settings flag, `hooks = "none"`, a launcher whose agent
    /// the door does not reach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The launcher in front of the agent CLI, if any (`alc`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// A hook has been heard from in this run.
    #[serde(default)]
    pub heard: bool,
    /// The last hook event, as the tool names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event: Option<String>,
}

/// *(step 9)* `hook`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookData {
    pub agent: String,
    /// The state the agent's card shows after it.
    pub state: AgentState,
    pub source: Source,
}

impl AgentView {
    /// *(step 5)* It is the built-in top agent: the daemon runs it, so it
    /// has no terminal to attach to, type into, start or stop.
    pub fn is_conductor(&self) -> bool {
        self.note
            .as_deref()
            .is_some_and(|note| note.starts_with(CONDUCTOR_NOTE))
    }

    /// It is the built-in top agent and has a brain (its note says which).
    pub fn conductor_has_brain(&self) -> bool {
        self.is_conductor()
            && !self
                .note
                .as_deref()
                .is_some_and(|note| note.contains(CONDUCTOR_NO_BRAIN))
    }
}

/// How the conductor's note says it has no brain.
pub const CONDUCTOR_NO_BRAIN: &str = "; no brain";

/// Why the user's message to the conductor `conductor` is refused, as the
/// daemon answers `send <conductor>` (code, message) - and as the TUI says
/// it before sending: without a brain nothing would read it; without a run
/// the brain is not asked. `None`: it is taken, for the brain.
pub fn conductor_refusal(
    conductor: &str,
    has_brain: bool,
    run_going: bool,
) -> Option<(&'static str, String)> {
    if !has_brain {
        return Some((
            code::UNSUPPORTED,
            format!(
                "'{conductor}' is {CONDUCTOR_NOTE} without a brain: nothing would read the message"
            ),
        ));
    }
    if !run_going {
        return Some((
            code::NOT_RUNNING,
            format!(
                "no run is going: '{conductor}' ({CONDUCTOR_NOTE}) is asked only while a workflow run goes"
            ),
        ));
    }
    None
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inbox {
    /// Waiting to be typed (`undelivered` or `typing`).
    pub undelivered: usize,
    /// Typed, and the agent never said `working`: shown, never retyped.
    #[serde(default)]
    pub unconfirmed: usize,
    pub total: usize,
    /// The newest 20.
    pub messages: Vec<MessageView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageView {
    pub id: u64,
    pub from: String,
    pub text: String,
    pub at_ms: u64,
    /// `undelivered`, `typing`, `delivered`, `unconfirmed`, `read` or
    /// `cancelled` (`pondlet_core::mail`).
    pub status: String,
    /// `direct`, `channel`, `wire`, `report` or `briefing`.
    #[serde(default)]
    pub via: String,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub run: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportView {
    #[serde(default)]
    pub id: u64,
    pub from: String,
    /// The parent, or `user` when there is none.
    pub to: String,
    pub text: String,
    pub blocked: bool,
    pub at_ms: u64,
    /// The status of the message that carries it (`undelivered`,
    /// `delivered`, `unconfirmed`, `read`, ...), or `for-user`.
    pub status: String,
    #[serde(default)]
    pub run: Option<String>,
}

/// One workspace with its agents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceView {
    pub id: String,
    pub name: String,
    pub dir: String,
    pub root: Option<String>,
    pub state: WorkspaceState,
    /// Running agents per state.
    pub counts: BTreeMap<AgentState, usize>,
    pub agents: Vec<AgentView>,
    /// *(step 5)* The run going, if one is (so `ls` can say it waits on
    /// you, and what it asks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LsData {
    pub workspaces: Vec<WorkspaceView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpData {
    pub workspace: WorkspaceView,
    pub started: Vec<String>,
    pub already_running: Vec<String>,
    pub not_started: Vec<NotStarted>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotStarted {
    pub agent: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownData {
    pub workspace: String,
    pub stopped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendData {
    /// The agent, or `#channel`.
    pub agent: String,
    /// The message's id (for a channel: the first recipient's, 0 for none;
    /// 0 for the built-in top agent, which has no inbox).
    pub id: u64,
    /// `undelivered`; *(polish)* `for-conductor` when the message went to
    /// the built-in top agent's brain.
    pub status: String,
    /// For a channel: every listener but the sender, with its message id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipients: Vec<Recipient>,
    /// The run this message finished (it reached the workflow's `finish`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_run: Option<String>,
    /// *(step 5)* For a channel: the workflows whose `finish` it is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finish_of: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipient {
    pub agent: String,
    pub id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportsData {
    pub reports: Vec<ReportView>,
}

/// `wait`'s answer. A timeout is an answer too: `timed_out` and no reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitData {
    pub timed_out: bool,
    pub reports: Vec<ReportView>,
    pub waited_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeekData {
    pub agent: String,
    pub cols: u16,
    pub rows: u16,
    /// The last lines a person would read, oldest first.
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentData {
    pub agent: AgentView,
    /// What happened: `added`, `removed`, `stopped`, `started`.
    pub done: String,
}

/// One workflow run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunView {
    pub id: String,
    pub workflow: String,
    pub task: String,
    pub by: String,
    /// `running`, `blocked` *(step 5: the conductor's brain gave no valid
    /// reply twice; the run waits on you)*, or how it ended: `finished`,
    /// `stopped`, `timed-out`, `out-of-rounds`, `failed`.
    pub state: String,
    pub started_at_ms: u64,
    pub ended_at_ms: Option<u64>,
    pub reason: Option<String>,
    pub rounds: u32,
    pub max_rounds: Option<u32>,
    /// Milliseconds left before the timeout, while running.
    pub time_left_ms: Option<u64>,
    /// The agent last typed into for this run.
    pub holder: Option<String>,
    /// Agents with this run's mail waiting.
    pub waiting: Vec<String>,
    /// A report no wire routes went to the user, and nothing since.
    pub waiting_on_you: bool,
    pub enter: String,
    pub finish: String,
    /// *(step 5)* What the run waits on you for: the conductor's question
    /// (`ask_human`), why its brain is `blocked`, or the report no wire
    /// routes. Cleared by the user's next `send`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// *(step 5)* The conductor's brain is being asked now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub consulting: bool,
    /// *(wp23)* The top agent the run waits on: the loop guard held a
    /// delivery (`held`) and it decides. When the run waits on you instead,
    /// `waiting_on_you` says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
    /// *(wp23)* The delivery the loop guard held, while the run waits on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<HeldView>,
}

/// *(wp23)* A delivery the loop guard held: `from` sent `to` the same `text`
/// twice. `round`: the rounds used then; `why`: why the run waits on you
/// (absent while it waits on the top agent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldView {
    pub from: String,
    pub to: String,
    pub text: String,
    pub round: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLogData {
    pub run: RunView,
    pub records: Vec<pondlet_core::RunRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawData {
    pub agent: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportData {
    pub agent: String,
    pub to: String,
    pub state: AgentState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardData {
    pub workspace: Option<String>,
    pub markdown: String,
    pub updated_at: u64,
    pub by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachData {
    pub agent: String,
    pub terminal: String,
}

/// *(step 7)* What `page-start`, `page-status` and `page-stop` answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageInfo {
    /// The page is being served (after `page-stop`: false).
    pub serving: bool,
    pub port: Option<u16>,
    /// Where it listens: `127.0.0.1:<port>`, and `[::1]:<port>` when that
    /// bound.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// The page's address, without a key.
    #[serde(default)]
    pub url: Option<String>,
    /// `page-start` only: the address with a fresh one-time key in its
    /// fragment, good once, until `key_expires_at_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_expires_at_ms: Option<u64>,
    /// Signed-in browsers (sessions), and open WebSockets.
    #[serde(default)]
    pub sessions: usize,
    #[serde(default)]
    pub clients: usize,
    #[serde(default)]
    pub since_ms: Option<u64>,
    /// `page-start`: it was not being served and now is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub started: bool,
    /// `page-stop`: the sessions and clients it ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// The folder `pondlet page` was last run in.
    #[serde(default)]
    pub here: Option<PageHere>,
}

/// *(step 7)* The page's "here": as the TUI's starting folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageHere {
    pub dir: String,
    pub name: String,
    /// It has a team file.
    pub team: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_have_the_documented_shape() {
        let hello = ClientFrame::Hello {
            protocol: PROTOCOL,
            client: "pondlet/0.0.1".into(),
            token: None,
        };
        assert_eq!(
            serde_json::to_string(&hello).unwrap(),
            r#"{"t":"hello","protocol":1,"client":"pondlet/0.0.1"}"#
        );
        let request = ClientFrame::Req {
            id: 7,
            request: Request::Ls {
                dir: Some("/w".into()),
                all: false,
            },
        };
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            r#"{"t":"req","id":7,"request":{"op":"ls","args":{"dir":"/w","all":false}}}"#
        );
        let ping = ClientFrame::Req {
            id: 1,
            request: Request::Ping,
        };
        assert_eq!(
            serde_json::to_string(&ping).unwrap(),
            r#"{"t":"req","id":1,"request":{"op":"ping"}}"#
        );
        let reply = ServerFrame::Reply {
            id: 7,
            ok: false,
            data: Value::Null,
            error: Some(ErrorBody::new(code::REFUSED, "refused by the x rule")),
            took_us: 12,
        };
        assert_eq!(
            serde_json::to_string(&reply).unwrap(),
            r#"{"t":"reply","id":7,"ok":false,"error":{"code":"refused","message":"refused by the x rule"},"took_us":12}"#
        );
        // The event frame is exactly the bus's own frame.
        let event = ServerFrame::Event {
            topic: "board".into(),
            workspace: Some("ws-7qk2m9xb".into()),
        };
        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            pondlet_core::bus::Event::for_workspace(pondlet_core::bus::Topic::Board, "ws-7qk2m9xb")
                .frame()
        );
    }

    #[test]
    fn screen_runs_are_compact_arrays() {
        let frame = ServerFrame::Screen {
            cols: 80,
            rows: 2,
            full: true,
            cursor: Some([1, 4]),
            lines: vec![
                (
                    0,
                    vec![
                        Run {
                            text: "plain".into(),
                            ..Run::default()
                        },
                        Run {
                            text: "red".into(),
                            fg: Some(RunColor::Index(1)),
                            ..Run::default()
                        },
                        Run {
                            text: "完成".into(),
                            fg: None,
                            bg: Some(RunColor::Rgb(1, 2, 255)),
                            flags: run_flags::BOLD | run_flags::WIDE,
                        },
                    ],
                ),
                (1, Vec::new()),
            ],
        };
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(
            text,
            r##"{"t":"screen","cols":80,"rows":2,"full":true,"cursor":[1,4],"lines":[[0,[["plain"],["red",1],["完成",null,"#0102ff",65]]],[1,[]]]}"##
        );
        assert_eq!(serde_json::from_str::<ServerFrame>(&text).unwrap(), frame);
    }

    #[test]
    fn every_frame_round_trips() {
        let frames = [
            ClientFrame::Req {
                id: 3,
                request: Request::BoardWrite {
                    dir: None,
                    mode: BoardMode::Append,
                    markdown: "- done".into(),
                },
            },
            ClientFrame::Req {
                id: 4,
                request: Request::Report {
                    text: "all good".into(),
                    blocked: false,
                },
            },
            ClientFrame::In {
                data: "aGk=".into(),
            },
            ClientFrame::Resize { cols: 80, rows: 24 },
            ClientFrame::Detach,
        ];
        for frame in frames {
            let text = serde_json::to_string(&frame).unwrap();
            assert_eq!(serde_json::from_str::<ClientFrame>(&text).unwrap(), frame);
        }
        let scope = ServerFrame::Hello {
            protocol: 1,
            server: "s".into(),
            pid: 9,
            scope: ScopeInfo::Agent {
                workspace: "ws-7qk2m9xb".into(),
                agent: "lead".into(),
            },
        };
        let text = serde_json::to_string(&scope).unwrap();
        assert!(
            text.contains(r#""scope":{"kind":"agent","workspace":"ws-7qk2m9xb","agent":"lead"}"#)
        );
        assert_eq!(serde_json::from_str::<ServerFrame>(&text).unwrap(), scope);
    }
}
