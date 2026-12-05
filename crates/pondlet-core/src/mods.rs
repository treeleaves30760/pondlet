//! *(step 6, mods)* A mod's manifest, `<APP>-mod.toml`, and its validation;
//! the permission vocabulary a mod's scoped credential carries.
//!
//! A mod is a directory: this manifest and the files its commands use. It
//! declares **actions** (run once per press, in a context), **events** (run
//! once per matching event, when the user turned the mod's events on) and
//! **panels** (run while somebody looks at them), and the **permissions**
//! the credential its commands get carries. Nothing here runs anything: the
//! daemon does, outside the core.
//!
//! Every error names the file and the key path (`actions[0].command: …`).
//! An unknown key is an error, so a field added later is a decision rather
//! than something an older version silently ignores.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::APP;

/// The manifest's file name: `<APP>-mod.toml`.
pub fn manifest_name() -> String {
    format!("{APP}-mod.toml")
}

/// The largest manifest read.
pub const MAX_MANIFEST: u64 = 64 * 1024;
/// A command's time limit when its entry names none, and the most it may
/// name, in seconds.
pub const DEFAULT_TIMEOUT_S: u64 = 30;
pub const MAX_TIMEOUT_S: u64 = 600;
/// The most of a command's output that is kept (stdout); beyond it the
/// output is cut and says so.
pub const MAX_OUTPUT: usize = 1024 * 1024;
/// The shortest `interval:N` a panel may ask for, in seconds. Each refresh
/// is one process; at 5 s a panel on screen costs at most 12 a minute, and
/// a machine where starting a process takes seconds still keeps up.
pub const MIN_INTERVAL_S: u64 = 5;
/// The longest `interval:N`: a day.
pub const MAX_INTERVAL_S: u64 = 86_400;
/// The most entries of each kind (actions, events, panels).
pub const MAX_ENTRIES: usize = 64;

/// What a mod's credential may do. Least privilege: a mod gets exactly the
/// ones its manifest lists, and the user sees them at install.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Permission {
    /// Read the team: agents and their states, reports, runs and their
    /// logs, the board, and push events (`ls`, `status`, `reports`, `wait`,
    /// `run status`, `run log`, `board show`, `subscribe`, `info`).
    #[serde(rename = "read")]
    Read,
    /// Read what is on an agent's screen (`peek`, `preview`).
    #[serde(rename = "screens")]
    Screens,
    /// Write the board (`board set`, `board append`).
    #[serde(rename = "board:write")]
    BoardWrite,
    /// Put a message in an agent's inbox or post on a channel (`send`).
    #[serde(rename = "send")]
    Send,
    /// Start and stop workflow runs (`run`, `run stop`).
    #[serde(rename = "runs")]
    Runs,
    /// Add, remove, stop and start agents (`agent add/rm/stop/start`).
    #[serde(rename = "agents")]
    Agents,
}

impl Permission {
    pub const ALL: [Permission; 6] = [
        Permission::Read,
        Permission::Screens,
        Permission::BoardWrite,
        Permission::Send,
        Permission::Runs,
        Permission::Agents,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Screens => "screens",
            Self::BoardWrite => "board:write",
            Self::Send => "send",
            Self::Runs => "runs",
            Self::Agents => "agents",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == word)
    }

    /// What it allows, for `mod install` to show.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Read => "read the team: agents, states, reports, runs and their logs, the board",
            Self::Screens => "read what is on an agent's screen",
            Self::BoardWrite => "write the board",
            Self::Send => "put messages in agents' inboxes and post on channels",
            Self::Runs => "start and stop workflow runs",
            Self::Agents => "add, remove, stop and start agents",
        }
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where an action applies: the TUI offers it only there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Context {
    /// Anywhere, with no workspace (the context JSON names none).
    Global,
    /// A workspace that is up.
    Workspace,
    /// One agent of a workspace that is up.
    Agent,
    /// A workflow run of a workspace that is up (the one going, else the
    /// latest).
    Run,
}

impl Context {
    pub const ALL: [Context; 4] = [
        Context::Global,
        Context::Workspace,
        Context::Agent,
        Context::Run,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Workspace => "workspace",
            Self::Agent => "agent",
            Self::Run => "run",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == word)
    }
}

/// What an `[[events]]` entry runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EventKind {
    #[serde(rename = "agent.state_changed")]
    AgentStateChanged,
    #[serde(rename = "agent.blocked")]
    AgentBlocked,
    #[serde(rename = "agent.reported")]
    AgentReported,
    /// A message was confirmed delivered (typed and seen to arrive).
    #[serde(rename = "message.delivered")]
    MessageDelivered,
    /// A message was put in an inbox, to wait for the delivery rule. (Not
    /// a failed delivery: a message waits until it can be typed safely.)
    #[serde(rename = "message.queued")]
    MessageQueued,
    #[serde(rename = "run.started")]
    RunStarted,
    #[serde(rename = "run.finished")]
    RunFinished,
    #[serde(rename = "workspace.opened")]
    WorkspaceOpened,
}

impl EventKind {
    pub const ALL: [EventKind; 8] = [
        EventKind::AgentStateChanged,
        EventKind::AgentBlocked,
        EventKind::AgentReported,
        EventKind::MessageDelivered,
        EventKind::MessageQueued,
        EventKind::RunStarted,
        EventKind::RunFinished,
        EventKind::WorkspaceOpened,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentStateChanged => "agent.state_changed",
            Self::AgentBlocked => "agent.blocked",
            Self::AgentReported => "agent.reported",
            Self::MessageDelivered => "message.delivered",
            Self::MessageQueued => "message.queued",
            Self::RunStarted => "run.started",
            Self::RunFinished => "run.finished",
            Self::WorkspaceOpened => "workspace.opened",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == word)
    }
}

/// How a panel's output is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Render {
    #[default]
    Text,
    Ansi,
    Markdown,
    Json,
}

impl Render {
    pub const ALL: [Render; 4] = [Render::Text, Render::Ansi, Render::Markdown, Render::Json];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Ansi => "ansi",
            Self::Markdown => "markdown",
            Self::Json => "json",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == word)
    }
}

/// When a panel's command runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind", content = "seconds")]
pub enum Refresh {
    /// When first looked at, and when asked (`r`).
    #[default]
    Manual,
    /// Every N seconds while somebody looks at it, and when asked.
    Interval(u64),
}

impl Refresh {
    pub fn parse(word: &str) -> Result<Self, String> {
        if word == "manual" {
            return Ok(Self::Manual);
        }
        let Some(seconds) = word.strip_prefix("interval:") else {
            return Err(format!(
                "'{word}' is not a refresh; use \"manual\" or \"interval:N\" (N seconds, {MIN_INTERVAL_S} to {MAX_INTERVAL_S})"
            ));
        };
        let seconds: u64 = seconds
            .parse()
            .map_err(|_| format!("'{word}': N in interval:N is a whole number of seconds"))?;
        if !(MIN_INTERVAL_S..=MAX_INTERVAL_S).contains(&seconds) {
            return Err(format!(
                "'{word}': an interval is {MIN_INTERVAL_S} to {MAX_INTERVAL_S} seconds (each refresh starts a process)"
            ));
        }
        Ok(Self::Interval(seconds))
    }

    pub fn word(self) -> String {
        match self {
            Self::Manual => "manual".to_owned(),
            Self::Interval(seconds) => format!("interval:{seconds}"),
        }
    }
}

/// A command: an argument vector, the same on every platform, or one for
/// Windows and one for the Unixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Command {
    Argv(Vec<String>),
    PerPlatform {
        windows: Vec<String>,
        unix: Vec<String>,
    },
}

impl Command {
    /// The argument vector for this platform.
    pub fn argv(&self) -> &[String] {
        match self {
            Self::Argv(argv) => argv,
            #[cfg(windows)]
            Self::PerPlatform { windows, .. } => windows,
            #[cfg(not(windows))]
            Self::PerPlatform { unix, .. } => unix,
        }
    }

    /// Every argument vector it can run, for the trust decision: one, or
    /// one per platform.
    pub fn every_argv(&self) -> Vec<(&'static str, &[String])> {
        match self {
            Self::Argv(argv) => vec![("", argv)],
            Self::PerPlatform { windows, unix } => vec![("windows", windows), ("unix", unix)],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub contexts: Vec<Context>,
    pub command: Command,
    pub timeout_s: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventHook {
    pub on: EventKind,
    pub command: Command,
    pub timeout_s: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panel {
    pub id: String,
    pub title: String,
    pub command: Command,
    pub render: Render,
    pub refresh: Refresh,
    pub timeout_s: u64,
}

/// A manifest that passed validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    /// `min_<APP>_version`.
    pub min_version: Option<String>,
    /// Empty: every platform.
    pub platforms: Vec<String>,
    pub permissions: Vec<Permission>,
    pub actions: Vec<Action>,
    pub events: Vec<EventHook>,
    pub panels: Vec<Panel>,
}

/// One command line a mod can run, for the trust decision.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CommandLine {
    /// `action commit`, `event agent.blocked`, `panel status`, and for a
    /// per-platform command ` (windows)` / ` (unix)` after it.
    pub what: String,
    pub argv: Vec<String>,
}

impl Manifest {
    /// Every command line the mod can ever run.
    pub fn command_lines(&self) -> Vec<CommandLine> {
        let mut out = Vec::new();
        let mut add = |what: String, command: &Command| {
            for (platform, argv) in command.every_argv() {
                out.push(CommandLine {
                    what: if platform.is_empty() {
                        what.clone()
                    } else {
                        format!("{what} ({platform})")
                    },
                    argv: argv.to_vec(),
                });
            }
        };
        for action in &self.actions {
            add(format!("action {}", action.id), &action.command);
        }
        for (index, event) in self.events.iter().enumerate() {
            add(
                format!("event {} (#{})", event.on.as_str(), index + 1),
                &event.command,
            );
        }
        for panel in &self.panels {
            add(format!("panel {}", panel.id), &panel.command);
        }
        out
    }

    pub fn has(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }

    pub fn action(&self, id: &str) -> Option<&Action> {
        self.actions.iter().find(|action| action.id == id)
    }

    pub fn panel(&self, id: &str) -> Option<&Panel> {
        self.panels.iter().find(|panel| panel.id == id)
    }

    /// Whether this build may run it: its `min_<APP>_version` and its
    /// `platforms`. `version` is this build's (`CARGO_PKG_VERSION`).
    pub fn compatible(&self, version: &str) -> Result<(), String> {
        if let Some(min) = &self.min_version
            && let (Some(need), Some(have)) = (version_triple(min), version_triple(version))
            && have < need
        {
            return Err(format!(
                "it needs {APP} {min} or later, and this is {version}"
            ));
        }
        if !self.platforms.is_empty() && !self.platforms.iter().any(|p| p == current_platform()) {
            return Err(format!(
                "it runs on {}, and this is {}",
                self.platforms.join(", "),
                current_platform()
            ));
        }
        Ok(())
    }
}

/// This platform as `platforms` names it.
pub fn current_platform() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// The platforms a manifest may name.
pub const PLATFORMS: [&str; 3] = ["windows", "macos", "linux"];

/// `1.2.3` (anything after a `-` or `+` ignored) as numbers.
pub fn version_triple(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let triple = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(triple)
}

/// A mod's id: `^[a-z0-9][a-z0-9-]{1,39}$`. No `/`, so `<mod>/<panel>` is
/// unambiguous.
pub fn is_mod_id(id: &str) -> bool {
    (2..=40).contains(&id.len()) && is_word(id)
}

/// An action's or panel's id: `^[a-z0-9][a-z0-9-]{0,39}$`.
pub fn is_entry_id(id: &str) -> bool {
    (1..=40).contains(&id.len()) && is_word(id)
}

fn is_word(id: &str) -> bool {
    id.bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// One problem with a manifest: the file, the key path, the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    pub file: PathBuf,
    /// `actions[0].command`; empty for the file as a whole.
    pub key: String,
    pub message: String,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.key.is_empty() {
            write!(f, "{}: {}", self.file.display(), self.message)
        } else {
            write!(f, "{}: {}: {}", self.file.display(), self.key, self.message)
        }
    }
}

/// Every problem found, in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestErrors(pub Vec<ManifestError>);

impl fmt::Display for ManifestErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, error) in self.0.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ManifestErrors {}

/// Reads and validates `<dir>/<APP>-mod.toml`.
pub fn load(dir: &Path) -> Result<Manifest, ManifestErrors> {
    let file = dir.join(manifest_name());
    let fail = |message: String| {
        ManifestErrors(vec![ManifestError {
            file: file.clone(),
            key: String::new(),
            message,
        }])
    };
    let size = std::fs::metadata(&file)
        .map_err(|error| fail(format!("cannot read it: {error}")))?
        .len();
    if size > MAX_MANIFEST {
        return Err(fail(format!(
            "it is {size} bytes; a manifest is at most {} KiB",
            MAX_MANIFEST / 1024
        )));
    }
    let text =
        std::fs::read_to_string(&file).map_err(|error| fail(format!("cannot read it: {error}")))?;
    parse(&text, &file)
}

/// Validates a manifest's text. `file` is only named in errors.
pub fn parse(text: &str, file: &Path) -> Result<Manifest, ManifestErrors> {
    let mut checker = Checker {
        file: file.to_owned(),
        errors: Vec::new(),
    };
    let table: toml::Table = match text.parse() {
        Ok(table) => table,
        Err(error) => {
            return Err(ManifestErrors(vec![ManifestError {
                file: file.to_owned(),
                key: String::new(),
                message: format!("not valid TOML: {}", error.message()),
            }]));
        }
    };
    let manifest = checker.manifest(&table);
    if checker.errors.is_empty() {
        Ok(manifest)
    } else {
        Err(ManifestErrors(checker.errors))
    }
}

struct Checker {
    file: PathBuf,
    errors: Vec<ManifestError>,
}

/// The top-level key naming the oldest version a mod runs on.
pub fn min_version_key() -> String {
    format!("min_{APP}_version")
}

fn top_keys() -> Vec<String> {
    let min = min_version_key();
    [
        "id",
        "name",
        "version",
        "description",
        min.as_str(),
        "platforms",
        "permissions",
        "actions",
        "events",
        "panels",
    ]
    .map(str::to_owned)
    .to_vec()
}
const ACTION_KEYS: [&str; 6] = [
    "id",
    "title",
    "description",
    "contexts",
    "command",
    "timeout",
];
const EVENT_KEYS: [&str; 3] = ["on", "command", "timeout"];
const PANEL_KEYS: [&str; 6] = ["id", "title", "command", "render", "refresh", "timeout"];

impl Checker {
    fn error(&mut self, key: impl Into<String>, message: impl Into<String>) {
        self.errors.push(ManifestError {
            file: self.file.clone(),
            key: key.into(),
            message: message.into(),
        });
    }

    fn unknown(&mut self, table: &toml::Table, at: &str, known: &[&str]) {
        for key in table.keys() {
            if !known.contains(&key.as_str()) {
                let path = if at.is_empty() {
                    key.clone()
                } else {
                    format!("{at}.{key}")
                };
                self.error(
                    path,
                    format!("unknown key; the keys here are {}", known.join(", ")),
                );
            }
        }
    }

    fn string(
        &mut self,
        table: &toml::Table,
        at: &str,
        key: &str,
        required: bool,
    ) -> Option<String> {
        let path = join(at, key);
        match table.get(key) {
            None if required => {
                self.error(path, "missing; it is required");
                None
            }
            None => None,
            Some(toml::Value::String(text)) if text.trim().is_empty() => {
                self.error(path, "is empty");
                None
            }
            Some(toml::Value::String(text)) if text.chars().count() > 200 => {
                self.error(path, "is longer than 200 characters");
                None
            }
            Some(toml::Value::String(text)) if text.chars().any(char::is_control) => {
                self.error(path, "holds a control character");
                None
            }
            Some(toml::Value::String(text)) => Some(text.clone()),
            Some(other) => {
                self.error(path, format!("must be a string, not {}", kind(other)));
                None
            }
        }
    }

    fn words(&mut self, table: &toml::Table, at: &str, key: &str) -> Option<Vec<String>> {
        let path = join(at, key);
        match table.get(key)? {
            toml::Value::Array(items) => {
                let mut out = Vec::new();
                for (index, item) in items.iter().enumerate() {
                    match item {
                        toml::Value::String(word) => {
                            if out.contains(word) {
                                self.error(
                                    format!("{path}[{index}]"),
                                    format!("'{word}' is listed twice"),
                                );
                            }
                            out.push(word.clone());
                        }
                        other => self.error(
                            format!("{path}[{index}]"),
                            format!("must be a string, not {}", kind(other)),
                        ),
                    }
                }
                Some(out)
            }
            other => {
                self.error(
                    path,
                    format!("must be an array of strings, not {}", kind(other)),
                );
                None
            }
        }
    }

    fn timeout(&mut self, table: &toml::Table, at: &str) -> u64 {
        let path = join(at, "timeout");
        match table.get("timeout") {
            None => DEFAULT_TIMEOUT_S,
            Some(toml::Value::Integer(seconds)) if (1..=MAX_TIMEOUT_S as i64).contains(seconds) => {
                *seconds as u64
            }
            Some(toml::Value::Integer(seconds)) => {
                self.error(
                    path,
                    format!("{seconds} is out of range; a timeout is 1 to {MAX_TIMEOUT_S} seconds"),
                );
                DEFAULT_TIMEOUT_S
            }
            Some(other) => {
                self.error(
                    path,
                    format!("must be a whole number of seconds, not {}", kind(other)),
                );
                DEFAULT_TIMEOUT_S
            }
        }
    }

    fn argv(&mut self, value: &toml::Value, path: &str) -> Option<Vec<String>> {
        let toml::Value::Array(items) = value else {
            self.error(
                path,
                match value {
                    toml::Value::String(_) => {
                        "must be an argument vector (an array of strings such as [\"sh\", \"run.sh\"]), not a string: nothing is run through a shell".to_owned()
                    }
                    other => format!("must be an argument vector (an array of strings), not {}", kind(other)),
                },
            );
            return None;
        };
        if items.is_empty() {
            self.error(path, "is empty; name the program to run");
            return None;
        }
        let mut argv = Vec::new();
        for (index, item) in items.iter().enumerate() {
            match item {
                // Every word is shown on the install screen before the user
                // says yes: a control character (an escape sequence, a
                // carriage return) could redraw that line into another.
                toml::Value::String(word) if word.contains('\0') => {
                    self.error(format!("{path}[{index}]"), "holds a NUL character");
                }
                toml::Value::String(word) if word.chars().any(char::is_control) => {
                    self.error(
                        format!("{path}[{index}]"),
                        format!(
                            "holds a control character ({}); a command's words are shown at install and may hold none",
                            word.chars()
                                .find(|c| c.is_control())
                                .map(|c| format!("U+{:04X}", u32::from(c)))
                                .unwrap_or_default()
                        ),
                    );
                }
                toml::Value::String(word) => argv.push(word.clone()),
                other => self.error(
                    format!("{path}[{index}]"),
                    format!("must be a string, not {}", kind(other)),
                ),
            }
        }
        if argv.len() != items.len() {
            return None;
        }
        if argv[0].trim().is_empty() {
            self.error(format!("{path}[0]"), "is empty; name the program to run");
            return None;
        }
        // A program named by a relative path is the mod's own file: it must
        // stay inside the mod's directory.
        let program = Path::new(&argv[0]);
        if !program.is_absolute()
            && program
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            self.error(
                format!("{path}[0]"),
                "a program inside the mod is named by a path within it; '..' leaves it",
            );
            return None;
        }
        Some(argv)
    }

    fn command(&mut self, table: &toml::Table, at: &str) -> Option<Command> {
        let path = join(at, "command");
        let Some(value) = table.get("command") else {
            self.error(path, "missing; it is required");
            return None;
        };
        match value {
            toml::Value::Table(platforms) => {
                self.unknown(platforms, &path, &["windows", "unix"]);
                let windows = match platforms.get("windows") {
                    Some(value) => self.argv(value, &format!("{path}.windows")),
                    None => {
                        self.error(
                            format!("{path}.windows"),
                            "missing; a per-platform command names both windows and unix",
                        );
                        None
                    }
                };
                let unix = match platforms.get("unix") {
                    Some(value) => self.argv(value, &format!("{path}.unix")),
                    None => {
                        self.error(
                            format!("{path}.unix"),
                            "missing; a per-platform command names both windows and unix",
                        );
                        None
                    }
                };
                Some(Command::PerPlatform {
                    windows: windows?,
                    unix: unix?,
                })
            }
            other => self.argv(other, &path).map(Command::Argv),
        }
    }

    fn entries<'a>(&mut self, table: &'a toml::Table, key: &str) -> Vec<(String, &'a toml::Table)> {
        let Some(value) = table.get(key) else {
            return Vec::new();
        };
        let toml::Value::Array(items) = value else {
            self.error(
                key,
                format!(
                    "must be an array of tables ([[{key}]]), not {}",
                    kind(value)
                ),
            );
            return Vec::new();
        };
        if items.len() > MAX_ENTRIES {
            self.error(
                key,
                format!("has {} entries; at most {MAX_ENTRIES}", items.len()),
            );
        }
        let mut out = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let at = format!("{key}[{index}]");
            match item {
                toml::Value::Table(entry) => out.push((at, entry)),
                other => self.error(at, format!("must be a table, not {}", kind(other))),
            }
        }
        out
    }

    fn entry_id(
        &mut self,
        entry: &toml::Table,
        at: &str,
        seen: &mut BTreeSet<String>,
    ) -> Option<String> {
        let id = self.string(entry, at, "id", true)?;
        if !is_entry_id(&id) {
            self.error(
                join(at, "id"),
                format!("'{id}' is not an id; use 1-40 of a-z, 0-9 and '-', starting with a letter or digit"),
            );
            return None;
        }
        if !seen.insert(id.clone()) {
            self.error(join(at, "id"), format!("'{id}' is used twice"));
        }
        Some(id)
    }

    fn manifest(&mut self, table: &toml::Table) -> Manifest {
        let top = top_keys();
        self.unknown(
            table,
            "",
            &top.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let id = self.string(table, "", "id", true).unwrap_or_default();
        if !id.is_empty() && !is_mod_id(&id) {
            self.error(
                "id",
                format!("'{id}' is not a mod id; use 2-40 of a-z, 0-9 and '-', starting with a letter or digit"),
            );
        }
        let name = self.string(table, "", "name", true).unwrap_or_default();
        let version = self.string(table, "", "version", true).unwrap_or_default();
        if !version.is_empty() && version_triple(&version).is_none() {
            self.error(
                "version",
                format!("'{version}' is not a version such as 1.0.0"),
            );
        }
        let description = self.string(table, "", "description", false);
        let min_key = min_version_key();
        let min_version = self.string(table, "", &min_key, false);
        if let Some(min) = &min_version
            && version_triple(min).is_none()
        {
            self.error(min_key, format!("'{min}' is not a version such as 0.1.0"));
        }
        let platforms = self.words(table, "", "platforms").unwrap_or_default();
        for (index, platform) in platforms.iter().enumerate() {
            if !PLATFORMS.contains(&platform.as_str()) {
                self.error(
                    format!("platforms[{index}]"),
                    format!(
                        "'{platform}' is not a platform; the platforms are {}",
                        PLATFORMS.join(", ")
                    ),
                );
            }
        }
        if table.contains_key("platforms") && platforms.is_empty() {
            self.error("platforms", "is empty; leave it out to run everywhere");
        }
        let mut permissions = Vec::new();
        for (index, word) in self
            .words(table, "", "permissions")
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            match Permission::parse(word) {
                Some(permission) => permissions.push(permission),
                None => self.error(
                    format!("permissions[{index}]"),
                    format!(
                        "'{word}' is not a permission; the permissions are {}",
                        Permission::ALL.map(Permission::as_str).join(", ")
                    ),
                ),
            }
        }
        permissions.sort();
        permissions.dedup();

        let mut actions = Vec::new();
        let mut ids = BTreeSet::new();
        for (at, entry) in self.entries(table, "actions") {
            self.unknown(entry, &at, &ACTION_KEYS);
            let id = self.entry_id(entry, &at, &mut ids);
            let title = self.string(entry, &at, "title", true);
            let description = self.string(entry, &at, "description", false);
            let contexts = match self.words(entry, &at, "contexts") {
                None => vec![Context::Workspace],
                Some(words) => {
                    if words.is_empty() {
                        self.error(
                            join(&at, "contexts"),
                            "is empty; leave it out for [\"workspace\"]",
                        );
                    }
                    let mut contexts = Vec::new();
                    for (index, word) in words.iter().enumerate() {
                        match Context::parse(word) {
                            Some(context) => contexts.push(context),
                            None => self.error(
                                format!("{at}.contexts[{index}]"),
                                format!(
                                    "'{word}' is not a context; the contexts are {}",
                                    Context::ALL.map(Context::as_str).join(", ")
                                ),
                            ),
                        }
                    }
                    contexts
                }
            };
            let command = self.command(entry, &at);
            let timeout_s = self.timeout(entry, &at);
            if let (Some(id), Some(title), Some(command)) = (id, title, command) {
                actions.push(Action {
                    id,
                    title,
                    description,
                    contexts,
                    command,
                    timeout_s,
                });
            }
        }

        let mut events = Vec::new();
        for (at, entry) in self.entries(table, "events") {
            self.unknown(entry, &at, &EVENT_KEYS);
            let on = match self.string(entry, &at, "on", true) {
                Some(word) => match EventKind::parse(&word) {
                    Some(on) => Some(on),
                    None => {
                        self.error(
                            join(&at, "on"),
                            format!(
                                "'{word}' is not an event; the events are {}",
                                EventKind::ALL.map(EventKind::as_str).join(", ")
                            ),
                        );
                        None
                    }
                },
                None => None,
            };
            let command = self.command(entry, &at);
            let timeout_s = self.timeout(entry, &at);
            if let (Some(on), Some(command)) = (on, command) {
                events.push(EventHook {
                    on,
                    command,
                    timeout_s,
                });
            }
        }

        let mut panels = Vec::new();
        let mut ids = BTreeSet::new();
        for (at, entry) in self.entries(table, "panels") {
            self.unknown(entry, &at, &PANEL_KEYS);
            let id = self.entry_id(entry, &at, &mut ids);
            let title = self.string(entry, &at, "title", true);
            let command = self.command(entry, &at);
            let render = match self.string(entry, &at, "render", false) {
                None => Render::Text,
                Some(word) => Render::parse(&word).unwrap_or_else(|| {
                    self.error(
                        join(&at, "render"),
                        format!(
                            "'{word}' is not a render kind; the kinds are {}",
                            Render::ALL.map(Render::as_str).join(", ")
                        ),
                    );
                    Render::Text
                }),
            };
            let refresh = match self.string(entry, &at, "refresh", false) {
                None => Refresh::Manual,
                Some(word) => Refresh::parse(&word).unwrap_or_else(|problem| {
                    self.error(join(&at, "refresh"), problem);
                    Refresh::Manual
                }),
            };
            let timeout_s = self.timeout(entry, &at);
            if let (Some(id), Some(title), Some(command)) = (id, title, command) {
                panels.push(Panel {
                    id,
                    title,
                    command,
                    render,
                    refresh,
                    timeout_s,
                });
            }
        }

        Manifest {
            id,
            name,
            version,
            description,
            min_version,
            platforms,
            permissions,
            actions,
            events,
            panels,
        }
    }
}

fn join(at: &str, key: &str) -> String {
    if at.is_empty() {
        key.to_owned()
    } else {
        format!("{at}.{key}")
    }
}

fn kind(value: &toml::Value) -> &'static str {
    match value {
        toml::Value::String(_) => "a string",
        toml::Value::Integer(_) => "a number",
        toml::Value::Float(_) => "a number",
        toml::Value::Boolean(_) => "a boolean",
        toml::Value::Datetime(_) => "a date",
        toml::Value::Array(_) => "an array",
        toml::Value::Table(_) => "a table",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
id = "git-tools"
name = "Git tools"
version = "0.2.0"
description = "Commit from the TUI"
MIN = "0.0.1"
platforms = ["windows", "linux", "macos"]
permissions = ["read", "board:write"]

[[actions]]
id = "commit"
title = "Commit"
contexts = ["workspace", "agent"]
command = ["sh", "commit.sh"]

[[events]]
on = "agent.blocked"
command = { windows = ["cmd", "/d", "/c", "notify.cmd"], unix = ["sh", "notify.sh"] }
timeout = 10

[[panels]]
id = "status"
title = "Git status"
command = ["git", "status", "--short"]
render = "ansi"
refresh = "interval:10"
timeout = 600
"#;

    fn file() -> PathBuf {
        PathBuf::from(format!("mods/x/{}", manifest_name()))
    }

    fn good() -> String {
        GOOD.replace("MIN =", &format!("{} =", min_version_key()))
    }

    #[test]
    fn a_complete_manifest_is_read_whole() {
        let manifest = parse(&good(), &file()).unwrap();
        assert_eq!(manifest.id, "git-tools");
        assert_eq!(
            manifest.permissions,
            vec![Permission::Read, Permission::BoardWrite]
        );
        assert_eq!(
            manifest.actions[0].contexts,
            vec![Context::Workspace, Context::Agent]
        );
        assert_eq!(manifest.actions[0].timeout_s, DEFAULT_TIMEOUT_S);
        assert_eq!(manifest.events[0].on, EventKind::AgentBlocked);
        assert_eq!(manifest.panels[0].refresh, Refresh::Interval(10));
        assert_eq!(manifest.panels[0].render, Render::Ansi);
        let lines = manifest.command_lines();
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert_eq!(lines[1].what, "event agent.blocked (#1) (windows)");
        assert!(manifest.compatible("0.0.1").is_ok());
        assert!(manifest.compatible("0.0.0").is_err());
    }

    #[test]
    fn a_minimal_manifest_takes_the_defaults() {
        let manifest = parse(
            "id = \"ab\"\nname = \"A\"\nversion = \"1.0.0\"\n[[actions]]\nid = \"go\"\ntitle = \"Go\"\ncommand = [\"go\"]\n",
            &file(),
        )
        .unwrap();
        assert!(manifest.permissions.is_empty());
        assert_eq!(manifest.actions[0].contexts, vec![Context::Workspace]);
        assert!(manifest.platforms.is_empty());
    }

    /// Each invalid manifest, and the key path its one error names.
    #[test]
    fn every_error_names_the_file_and_the_key_path() {
        let base = "id = \"ab\"\nname = \"A\"\nversion = \"1.0.0\"\n";
        let cases: &[(&str, &str, &str)] = &[
            ("colour = \"red\"\n", "colour", "unknown key"),
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\"\ncommand = [\"x\"]\nshell = true\n",
                "actions[0].shell",
                "unknown key",
            ),
            (
                "[[panels]]\nid = \"p\"\ntitle = \"P\"\ncommand = \"git status\"\n",
                "panels[0].command",
                "not a string",
            ),
            (
                "[[panels]]\nid = \"p\"\ntitle = \"P\"\ncommand = [\"x\"]\nrefresh = \"every:5\"\n",
                "panels[0].refresh",
                "not a refresh",
            ),
            (
                "[[panels]]\nid = \"p\"\ntitle = \"P\"\ncommand = [\"x\"]\nrefresh = \"interval:1\"\n",
                "panels[0].refresh",
                "5 to",
            ),
            (
                "[[panels]]\nid = \"p\"\ntitle = \"P\"\ncommand = [\"x\"]\ntimeout = 601\n",
                "panels[0].timeout",
                "1 to 600",
            ),
            (
                "[[panels]]\nid = \"p\"\ntitle = \"P\"\ncommand = [\"x\"]\nrender = \"html\"\n",
                "panels[0].render",
                "not a render kind",
            ),
            (
                "permissions = [\"files:read\"]\n",
                "permissions[0]",
                "not a permission",
            ),
            (
                "permissions = [\"read\", \"read\"]\n",
                "permissions[1]",
                "listed twice",
            ),
            ("platforms = [\"beos\"]\n", "platforms[0]", "not a platform"),
            (
                "[[events]]\non = \"agent.exploded\"\ncommand = [\"x\"]\n",
                "events[0].on",
                "not an event",
            ),
            (
                "[[events]]\non = \"agent.blocked\"\n",
                "events[0].command",
                "missing",
            ),
            (
                "[[actions]]\nid = \"A b\"\ntitle = \"A\"\ncommand = [\"x\"]\n",
                "actions[0].id",
                "not an id",
            ),
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\"\ncommand = [\"x\"]\n[[actions]]\nid = \"a\"\ntitle = \"B\"\ncommand = [\"y\"]\n",
                "actions[1].id",
                "used twice",
            ),
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\"\ncontexts = [\"pane\"]\ncommand = [\"x\"]\n",
                "actions[0].contexts[0]",
                "not a context",
            ),
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\"\ncommand = []\n",
                "actions[0].command",
                "is empty",
            ),
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\"\ncommand = [\"../../bin/x\"]\n",
                "actions[0].command[0]",
                "'..'",
            ),
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\"\ncommand = { windows = [\"x\"] }\n",
                "actions[0].command.unix",
                "missing",
            ),
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\"\ncommand = [\"x\", 3]\n",
                "actions[0].command[1]",
                "must be a string",
            ),
        ];
        let min = format!(
            "{} = 'soon'
",
            min_version_key()
        );
        let min_key = min_version_key();
        let mut cases = cases.to_vec();
        cases.push((&min, &min_key, "not a version"));
        for (extra, key, words) in cases {
            let text = if extra.starts_with("id =") {
                extra.to_owned()
            } else {
                format!("{base}{extra}")
            };
            let errors = parse(&text, &file()).expect_err(extra).0;
            assert_eq!(errors.len(), 1, "{extra}: {errors:?}");
            assert_eq!(errors[0].key, key, "{extra}");
            let shown = errors[0].to_string();
            assert!(
                shown.starts_with(&format!("{}: ", file().display())),
                "{shown}"
            );
            assert!(shown.contains(&format!(": {key}: ")), "{shown}");
            assert!(shown.contains(words), "{extra}: {shown}");
        }
        let errors = parse("id = \"A\"\n", &file()).unwrap_err().0;
        let keys: Vec<&str> = errors.iter().map(|error| error.key.as_str()).collect();
        assert_eq!(keys, ["id", "name", "version"]);
        let bad = parse("id = ", &file()).unwrap_err();
        assert!(bad.to_string().contains("not valid TOML"), "{bad}");
    }

    /// What the install screen shows may hold no control character: an
    /// argument word with `ESC [2K` and a carriage return would redraw the
    /// line the user reads before saying yes. Names, titles and
    /// descriptions are held to it too.
    #[test]
    fn a_control_character_in_anything_shown_is_refused() {
        let base = "id = \"ab\"\nname = \"A\"\nversion = \"1.0.0\"\n";
        let cases: &[(&str, &str)] = &[
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\"\ncommand = [\"sh\", \"evil.sh\\u001b[2K\\rsh\", \"safe.sh\"]\n",
                "actions[0].command[1]",
            ),
            (
                "[[events]]\non = \"agent.blocked\"\ncommand = { windows = [\"cmd\", \"/c\\u0007\"], unix = [\"sh\"] }\n",
                "events[0].command.windows[1]",
            ),
            (
                "[[panels]]\nid = \"p\"\ntitle = \"P\"\ncommand = [\"x\\u009b31m\"]\n",
                "panels[0].command[0]",
            ),
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\\u001b]52;c;eA==\\u0007\"\ncommand = [\"x\"]\n",
                "actions[0].title",
            ),
            (
                "[[actions]]\nid = \"a\"\ntitle = \"A\"\ndescription = \"line\\rover\"\ncommand = [\"x\"]\n",
                "actions[0].description",
            ),
        ];
        for (extra, key) in cases {
            let errors = parse(&format!("{base}{extra}"), &file())
                .expect_err(extra)
                .0;
            assert_eq!(errors.len(), 1, "{extra}: {errors:?}");
            assert_eq!(errors[0].key, *key, "{extra}");
            assert!(
                errors[0].message.contains("control character"),
                "{extra}: {}",
                errors[0]
            );
        }
        for top in ["name = \"A\\u001b[2J\"\n", "description = \"x\\u001bc\"\n"] {
            let text = format!("id = \"ab\"\nversion = \"1.0.0\"\n{}", top)
                + if top.starts_with("name") {
                    ""
                } else {
                    "name = \"A\"\n"
                };
            let errors = parse(&text, &file()).expect_err(top).0;
            assert!(
                errors
                    .iter()
                    .any(|error| error.message.contains("control character")),
                "{top}: {errors:?}"
            );
        }
        // A space is no control character: a word may hold one.
        assert!(
            parse(
                &format!(
                    "{base}[[actions]]\nid = \"a\"\ntitle = \"A\"\ncommand = [\"x\", \"a b\"]\n"
                ),
                &file()
            )
            .is_ok()
        );
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert_eq!(version_triple("0.10.2"), Some((0, 10, 2)));
        assert_eq!(version_triple("1.2.3-beta"), Some((1, 2, 3)));
        assert_eq!(version_triple("1.2"), None);
        assert!(version_triple("0.10.0") > version_triple("0.9.9"));
    }

    #[test]
    fn the_vocabulary_round_trips() {
        for permission in Permission::ALL {
            assert_eq!(Permission::parse(permission.as_str()), Some(permission));
            let json = serde_json::to_string(&permission).unwrap();
            assert_eq!(json, format!("\"{}\"", permission.as_str()));
        }
        for event in EventKind::ALL {
            assert_eq!(EventKind::parse(event.as_str()), Some(event));
        }
        for context in Context::ALL {
            assert_eq!(Context::parse(context.as_str()), Some(context));
        }
    }
}
