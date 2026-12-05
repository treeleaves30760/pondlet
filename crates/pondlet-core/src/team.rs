//! The team file: `<workspace>/<APP>.toml`, committed with the repository.
//!
//! ```toml
//! [workspace]
//! name = "review-team"              # optional; default: the folder's name
//! root = "lead"                     # optional: the top agent; a team may be flat
//! max_agents = 8                    # optional cap on agents added at run time; 0 = none
//!
//! [[agent]]
//! name = "lead"                     # ^[a-z0-9][a-z0-9_-]{0,31}$
//! run = ["claude"]                  # exact argv; no shell
//! role = "roles/lead.md"            # standing role: a path, or inline `role_text`
//! model = "anthropic/claude-opus"   # optional hint: "<provider>/<model>"
//!
//! [[agent]]
//! name = "developer"
//! launcher = "some-launcher"        # optional; default "raw"
//! launch = { agent = "codex" }      # the launcher's own parameters
//! parent = "lead"                   # default: the root, when there is one
//! privileged = false                # true lets it manage its own subtree
//! listen = ["tasks"]
//! can_send = ["review"]
//! cwd = "."                         # must stay inside the workspace
//! deliver = "confirmed"             # optional: confirmed (default) | unconfirmed
//! brief = true                      # optional, default true: brief it with its role
//!
//! [[channel]]
//! name = "tasks"                    # every listener gets every message
//! description = "Incoming coding tasks"
//!
//! [[wire]]
//! from = "developer"                # when developer finishes a turn ...
//! to = "reviewer"                   # ... what it said goes to this agent (or "root")
//! with_content = true               # optional, default true
//! prompt = "Review this change:"    # optional text put in front of it
//!
//! [[workflow]]
//! name = "review"
//! enter = "#tasks"                  # where a run puts its task
//! finish = "#approved"              # the run is finished when something arrives here
//! max_rounds = 6
//! timeout = "45m"
//! ```
//!
//! The root may instead be the built-in top agent: no `run`, and
//! `conductor = { brain = ["some-cli", "-p"], timeout = "5m" }` (both optional;
//! such a root takes no `listen`, `deliver`, `mcp`, `hooks` or `brief`).
//!
//! Validation reports *every* problem, each naming the file, the entry
//! (`agent 'lead'`, `channel 'tasks'`, `wire #2`, `workflow 'review'`) and
//! the field. Errors: duplicate agent, channel or workflow names; an agent
//! named `root` (the word is reserved for wire targets); a `root`, `parent`,
//! `listen`, `can_send`, `from`, `enter` or `finish` naming nothing; a wire
//! `to` that is a channel, its own `from`, an unknown agent, or `root` in a
//! team with none; an `enter` / `finish` that is not `#channel`; a parent
//! cycle; a root with a parent or not privileged; not
//! exactly one of `run` / `launcher` + `launch` / (root only) `conductor`;
//! a `cwd` or `role` path leaving the workspace; an unknown key, except
//! inside a table whose key starts with `x-`. Warnings: a channel someone
//! listens to that nothing can send on, and one something sends on that
//! nobody listens to; `brief = true` on an agent with no role.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use toml::Value;

use crate::paths::{canonical, is_within, normalize_relative};

/// The longest agent, channel or workflow name.
pub const MAX_NAME: usize = 32;

/// A whole team, validated.
#[derive(Debug, Clone, PartialEq)]
pub struct Team {
    /// The team file it was read from.
    pub file: PathBuf,
    /// The workspace folder, canonical when it exists.
    pub dir: PathBuf,
    pub name: String,
    /// The top agent, if the team has one.
    pub root: Option<String>,
    /// Cap on agents added at run time; 0 = no cap.
    pub max_agents: u32,
    /// In file order.
    pub agents: Vec<AgentSpec>,
    pub channels: Vec<Channel>,
    pub wires: Vec<Wire>,
    pub workflows: Vec<Workflow>,
}

/// One `[[agent]]`.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentSpec {
    pub name: String,
    pub start: Start,
    pub role: Option<Role>,
    pub model: Option<ModelHint>,
    /// Relative to the workspace, normalised; empty for the workspace itself.
    pub cwd: PathBuf,
    /// Resolved: the written `parent`, else the root (for agents other than
    /// the root), else none.
    pub parent: Option<String>,
    /// Always true for the root.
    pub privileged: bool,
    pub listen: Vec<String>,
    pub can_send: Vec<String>,
    /// `deliver = "confirmed" | "unconfirmed"`; default confirmed.
    pub deliver: Deliver,
    pub mcp: Vec<McpServer>,
    /// *(step 9)* `hooks = "auto" | "none" | "<tool>"`; default auto. Which
    /// tools there are is the hook adapters' business (outside the core),
    /// which check the name.
    pub hooks: Hooks,
    /// `brief = true | false`; default true. Whether the daemon puts a
    /// briefing - the role and the agent's place in the team - in the
    /// agent's inbox each time it starts the agent's terminal (design 6.2).
    /// An agent with no role is never briefed.
    pub brief: bool,
}

/// *(step 9)* Whether, and for which tool, the daemon installs per-run hook
/// state sources when it starts an agent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Hooks {
    /// Decided from what the entry runs (the program name, or what its
    /// launcher starts).
    #[default]
    Auto,
    /// Never install hooks for this agent.
    None,
    /// Install this tool's hooks whatever the program is called.
    Tool(String),
}

impl Hooks {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
            Self::Tool(tool) => tool,
        }
    }
}

/// How an agent is started.
#[derive(Debug, Clone, PartialEq)]
pub enum Start {
    /// `run = [...]`: this argv, verbatim.
    Run(Vec<String>),
    /// `launcher = "..."` with `launch = {...}`: a launcher builds the argv.
    /// The parameters are the launcher's business and are checked by it.
    Launcher {
        launcher: String,
        launch: toml::Table,
    },
    /// The built-in top agent (root only). `brain` is an argv for an agent
    /// CLI's one-shot mode; without one the conductor only follows wires and
    /// workflows. `timeout` bounds one brain call (*(step 5)*: default
    /// [`BRAIN_TIMEOUT`], at most [`BRAIN_TIMEOUT_MAX`]).
    Conductor {
        brain: Option<Vec<String>>,
        timeout: Option<Duration>,
    },
}

/// How long one brain call may take when `conductor.timeout` is not given.
pub const BRAIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The longest `conductor.timeout` the team file may ask for.
pub const BRAIN_TIMEOUT_MAX: Duration = Duration::from_secs(30 * 60);

/// The keys an agent that is the built-in top agent may not have: nothing
/// is typed into it, so it listens to no channel, has no delivery mode and
/// no MCP servers of its own.
const NOT_FOR_A_CONDUCTOR: [&str; 5] = ["listen", "deliver", "mcp", "hooks", "brief"];

/// The standing role: a file in the workspace, or inline text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    /// Relative to the workspace, normalised.
    Path(PathBuf),
    Text(String),
}

/// `"<provider>/<model>"`: a hint, not a provider configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelHint {
    pub provider: String,
    pub model: String,
}

/// One MCP server, in the field shape graduation emits unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub transport: McpTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpTransport {
    Stdio,
    Http,
    Sse,
}

impl McpTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}

/// One `[[channel]]`. Channels have no kinds: every listener gets every
/// message, as in KohakuTerrarium, whose graph channels always broadcast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub name: String,
    pub description: Option<String>,
}

/// The word a wire's `to` uses for the top agent. No agent may take it as
/// its name.
pub const ROOT_WORD: &str = "root";

/// Where a wire delivers: an agent, or the team's root. Never a channel:
/// channels are for conditional traffic, wires for fixed edges.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum WireTarget {
    Agent(String),
    Root,
}

impl fmt::Display for WireTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Agent(name) => f.write_str(name),
            Self::Root => f.write_str(ROOT_WORD),
        }
    }
}

/// One `[[wire]]`: when `from` finishes a turn, what it said at the end of
/// the turn goes to `to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wire {
    pub from: String,
    pub to: WireTarget,
    /// Carry the turn's final message (default true); false sends only the
    /// prompt, as a nudge.
    pub with_content: bool,
    /// Text put in front of the carried message.
    pub prompt: Option<String>,
}

/// One `[[workflow]]`. `enter` and `finish` are channel names (written
/// `#name` in the file, stored without the `#`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workflow {
    pub name: String,
    pub enter: String,
    pub finish: String,
    pub max_rounds: Option<u32>,
    pub timeout: Option<Duration>,
}

/// How the daemon delivers typed messages to an agent (used at run time).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Deliver {
    /// Wait until the agent's state confirms it took the message.
    #[default]
    Confirmed,
    /// Type and move on.
    Unconfirmed,
}

/// Which entry a finding is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Agent,
    Channel,
    Wire,
    Workflow,
}

impl EntryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Channel => "channel",
            Self::Wire => "wire",
            Self::Workflow => "workflow",
        }
    }
}

/// An entry by kind and name; `#<n>` (1-based) for one with no usable name,
/// and always for wires, which have none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRef {
    pub kind: EntryKind,
    pub name: String,
}

impl fmt::Display for EntryRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.name.starts_with('#') {
            write!(f, "{} {}", self.kind.as_str(), self.name)
        } else {
            write!(f, "{} '{}'", self.kind.as_str(), self.name)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// One problem with a team file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub file: PathBuf,
    /// `None` for a problem outside any entry (`[workspace]`, the file).
    pub entry: Option<EntryRef>,
    /// The field, dotted from the entry (`mcp[1].command`) or from the top
    /// (`workspace.root`); `None` when the file or entry as a whole is meant.
    pub field: Option<String>,
    pub message: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.file.display())?;
        if self.severity == Severity::Warning {
            write!(f, ": warning")?;
        }
        if let Some(entry) = &self.entry {
            write!(f, ": {entry}")?;
        }
        if let Some(field) = &self.field {
            write!(f, ": field '{field}'")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// A team that passed validation, and the warnings it still has.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub team: Team,
    pub warnings: Vec<Finding>,
}

/// A team that failed validation: every error (never empty) and every
/// warning, each in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamErrors {
    pub errors: Vec<Finding>,
    pub warnings: Vec<Finding>,
}

impl fmt::Display for TeamErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, finding) in self.errors.iter().chain(&self.warnings).enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{finding}")?;
        }
        Ok(())
    }
}

impl std::error::Error for TeamErrors {}

impl Team {
    /// Reads and validates `<workspace>/<APP>.toml`.
    pub fn load(workspace: &Path) -> Result<Loaded, TeamErrors> {
        let file = workspace.join(crate::team_file_name());
        let text = std::fs::read_to_string(&file).map_err(|error| TeamErrors {
            errors: vec![Finding {
                severity: Severity::Error,
                file: file.clone(),
                entry: None,
                field: None,
                message: format!("cannot be read: {error}"),
            }],
            warnings: Vec::new(),
        })?;
        Self::parse(&text, &file, workspace)
    }

    /// Validates `text` as the team file `file` of the workspace `dir`.
    /// `dir` is consulted on disk only to confine paths that exist.
    pub fn parse(text: &str, file: &Path, dir: &Path) -> Result<Loaded, TeamErrors> {
        let mut check = Checker {
            file: file.to_owned(),
            dir: canonical(dir).unwrap_or_else(|_| dir.to_owned()),
            errors: Vec::new(),
            warnings: Vec::new(),
        };
        let team = match toml::from_str::<toml::Table>(text) {
            Ok(table) => Some(check.team(&table)),
            Err(error) => {
                check.error(None, None, format!("is not valid TOML: {error}"));
                None
            }
        };
        match team {
            Some(team) if check.errors.is_empty() => Ok(Loaded {
                team,
                warnings: check.warnings,
            }),
            _ => Err(TeamErrors {
                errors: check.errors,
                warnings: check.warnings,
            }),
        }
    }

    pub fn agent(&self, name: &str) -> Option<&AgentSpec> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    pub fn channel(&self, name: &str) -> Option<&Channel> {
        self.channels.iter().find(|channel| channel.name == name)
    }

    pub fn workflow(&self, name: &str) -> Option<&Workflow> {
        self.workflows.iter().find(|workflow| workflow.name == name)
    }
}

/// Whether `name` is a valid agent, channel or workflow name:
/// `^[a-z0-9][a-z0-9_-]{0,31}$`.
pub fn is_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_NAME
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(byte))
}

/// Parses a duration such as `45m`, `1h30m`, `90s` or `500ms`: one or more
/// `<integer><unit>` with units `h`, `m`, `s`, `ms`. Zero is refused.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let mut rest = text.trim();
    if rest.is_empty() {
        return None;
    }
    let mut total = Duration::ZERO;
    while !rest.is_empty() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let number: u64 = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        let (unit, len) = if rest.starts_with("ms") {
            (Duration::from_millis(1), 2)
        } else if rest.starts_with('h') {
            (Duration::from_secs(3600), 1)
        } else if rest.starts_with('m') {
            (Duration::from_secs(60), 1)
        } else if rest.starts_with('s') {
            (Duration::from_secs(1), 1)
        } else {
            return None;
        };
        rest = &rest[len..];
        total = total.checked_add(unit.checked_mul(u32::try_from(number).ok()?)?)?;
    }
    (total > Duration::ZERO).then_some(total)
}

fn is_extension(key: &str, value: &Value) -> bool {
    key.starts_with("x-") && value.is_table()
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::String(_) => "a string",
        Value::Integer(_) => "an integer",
        Value::Float(_) => "a float",
        Value::Boolean(_) => "a boolean",
        Value::Datetime(_) => "a date",
        Value::Array(_) => "an array",
        Value::Table(_) => "a table",
    }
}

fn entry(kind: EntryKind, name: &str) -> EntryRef {
    EntryRef {
        kind,
        name: name.to_owned(),
    }
}

struct Checker {
    file: PathBuf,
    dir: PathBuf,
    errors: Vec<Finding>,
    warnings: Vec<Finding>,
}

/// An agent as written, before the cross-entry checks resolve it.
struct Draft {
    spec: AgentSpec,
    /// `parent` as written.
    parent: Option<String>,
    /// `privileged` as written.
    privileged: Option<bool>,
}

impl Checker {
    fn finding(
        &self,
        severity: Severity,
        entry: Option<&EntryRef>,
        field: Option<&str>,
        message: impl Into<String>,
    ) -> Finding {
        Finding {
            severity,
            file: self.file.clone(),
            entry: entry.cloned(),
            field: field.map(str::to_owned),
            message: message.into(),
        }
    }

    fn error(&mut self, entry: Option<&EntryRef>, field: Option<&str>, message: impl Into<String>) {
        let finding = self.finding(Severity::Error, entry, field, message);
        self.errors.push(finding);
    }

    fn warn(&mut self, entry: Option<&EntryRef>, field: Option<&str>, message: impl Into<String>) {
        let finding = self.finding(Severity::Warning, entry, field, message);
        self.warnings.push(finding);
    }

    /// Reports every key of `table` not in `known`, except `x-` tables.
    fn unknown_keys(
        &mut self,
        entry: Option<&EntryRef>,
        prefix: &str,
        table: &toml::Table,
        known: &[&str],
    ) {
        for (key, value) in table {
            if known.contains(&key.as_str()) || is_extension(key, value) {
                continue;
            }
            let field = format!("{prefix}{key}");
            let message = if key.starts_with("x-") {
                "an x- key is ignored only when it is a table; write [x-...] or x-name = { ... }"
                    .to_owned()
            } else {
                format!("unknown key; expected one of: {}", known.join(", "))
            };
            self.error(entry, Some(&field), message);
        }
    }

    /// The tables of an array-of-tables key such as `[[agent]]`.
    fn tables<'t>(
        &mut self,
        table: &'t toml::Table,
        key: &str,
        kind: EntryKind,
    ) -> Vec<&'t toml::Table> {
        match table.get(key) {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                let mut tables = Vec::new();
                for (index, item) in items.iter().enumerate() {
                    match item {
                        Value::Table(found) => tables.push(found),
                        other => self.error(
                            Some(&entry(kind, &format!("#{}", index + 1))),
                            None,
                            format!("must be a table ([[{key}]]), not {}", type_name(other)),
                        ),
                    }
                }
                tables
            }
            Some(other) => {
                self.error(
                    None,
                    Some(key),
                    format!(
                        "must be an array of tables (write [[{key}]], not [{key}]); found {}",
                        type_name(other)
                    ),
                );
                Vec::new()
            }
        }
    }

    fn team(&mut self, table: &toml::Table) -> Team {
        self.unknown_keys(
            None,
            "",
            table,
            &["workspace", "agent", "channel", "wire", "workflow"],
        );

        let mut name = None;
        let mut root = None;
        let mut max_agents = 0;
        match table.get("workspace") {
            None => {}
            Some(Value::Table(workspace)) => {
                self.unknown_keys(
                    None,
                    "workspace.",
                    workspace,
                    &["name", "root", "max_agents"],
                );
                if let Some(text) = self.string(None, workspace, "name", "workspace.name") {
                    match crate::store::name_problem(&text) {
                        None => name = Some(text.trim().to_owned()),
                        Some(problem) => self.error(None, Some("workspace.name"), problem),
                    }
                }
                root = self.string(None, workspace, "root", "workspace.root");
                match workspace.get("max_agents") {
                    None => {}
                    Some(Value::Integer(count)) => match u32::try_from(*count) {
                        Ok(count) => max_agents = count,
                        Err(_) => self.error(
                            None,
                            Some("workspace.max_agents"),
                            "must be 0 (no cap) or a positive number",
                        ),
                    },
                    Some(other) => self.error(
                        None,
                        Some("workspace.max_agents"),
                        format!("must be an integer, not {}", type_name(other)),
                    ),
                }
            }
            Some(other) => self.error(
                None,
                Some("workspace"),
                format!("must be a table ([workspace]), not {}", type_name(other)),
            ),
        }
        let name = name.unwrap_or_else(|| crate::store::default_name(&self.dir.to_string_lossy()));

        let channels = self.channels(table);
        let channel_names: BTreeSet<String> = channels
            .iter()
            .map(|channel| channel.name.clone())
            .collect();

        let mut drafts = Vec::new();
        let mut seen = BTreeSet::new();
        for (index, table) in self
            .tables(table, "agent", EntryKind::Agent)
            .into_iter()
            .enumerate()
        {
            if let Some(draft) = self.agent(index, table, root.as_deref()) {
                if !seen.insert(draft.spec.name.clone()) {
                    self.error(
                        Some(&entry(EntryKind::Agent, &draft.spec.name)),
                        Some("name"),
                        "another agent already has this name; names must be unique",
                    );
                    continue;
                }
                drafts.push(draft);
            }
        }
        let agent_names: BTreeSet<String> =
            drafts.iter().map(|draft| draft.spec.name.clone()).collect();

        if let Some(root) = &root
            && !agent_names.contains(root)
        {
            self.error(
                None,
                Some("workspace.root"),
                format!("names '{root}', which is not an agent in this file"),
            );
        }
        let agents = self.hierarchy(drafts, root.as_deref(), &channel_names);

        let wires = self.wires(table, &agent_names, &channel_names, root.as_deref());
        let workflows = self.workflows(table, &channel_names);
        self.channel_warnings(&channels, &agents, &workflows);

        Team {
            file: self.file.clone(),
            dir: self.dir.clone(),
            name,
            root,
            max_agents,
            agents,
            channels,
            wires,
            workflows,
        }
    }

    /// A name field shared by agents, channels and workflows.
    fn name(&mut self, kind: EntryKind, index: usize, table: &toml::Table) -> Option<String> {
        let fallback = entry(kind, &format!("#{}", index + 1));
        match table.get("name") {
            Some(Value::String(name)) if is_name(name) => Some(name.clone()),
            Some(Value::String(name)) => {
                self.error(
                    Some(&fallback),
                    Some("name"),
                    format!(
                        "'{name}' is not a valid name; use 1-{MAX_NAME} of a-z, 0-9, '_' and \
                         '-', starting with a letter or digit"
                    ),
                );
                None
            }
            Some(other) => {
                self.error(
                    Some(&fallback),
                    Some("name"),
                    format!("must be a string, not {}", type_name(other)),
                );
                None
            }
            None => {
                self.error(Some(&fallback), Some("name"), "is required");
                None
            }
        }
    }

    fn channels(&mut self, table: &toml::Table) -> Vec<Channel> {
        let mut channels: Vec<Channel> = Vec::new();
        for (index, table) in self
            .tables(table, "channel", EntryKind::Channel)
            .into_iter()
            .enumerate()
        {
            let name = self.name(EntryKind::Channel, index, table);
            let at = entry(
                EntryKind::Channel,
                name.as_deref().unwrap_or(&format!("#{}", index + 1)),
            );
            self.unknown_keys(Some(&at), "", table, &["name", "description"]);
            let description = self.string(Some(&at), table, "description", "description");
            let Some(name) = name else { continue };
            if channels.iter().any(|channel| channel.name == name) {
                self.error(
                    Some(&at),
                    Some("name"),
                    "another channel already has this name; names must be unique",
                );
                continue;
            }
            channels.push(Channel { name, description });
        }
        channels
    }

    /// One agent's own fields. `None` when it is too broken to name.
    fn agent(&mut self, index: usize, table: &toml::Table, root: Option<&str>) -> Option<Draft> {
        const KNOWN: [&str; 17] = [
            "name",
            "run",
            "launcher",
            "launch",
            "conductor",
            "role",
            "role_text",
            "model",
            "cwd",
            "parent",
            "privileged",
            "listen",
            "can_send",
            "deliver",
            "mcp",
            "hooks",
            "brief",
        ];
        let mut name = self.name(EntryKind::Agent, index, table);
        if name.as_deref() == Some(ROOT_WORD) {
            self.error(
                Some(&entry(EntryKind::Agent, ROOT_WORD)),
                Some("name"),
                format!(
                    "'{ROOT_WORD}' is reserved: a wire's `to = \"{ROOT_WORD}\"` means the top agent; name this agent something else"
                ),
            );
            name = None;
        }
        let at = entry(
            EntryKind::Agent,
            name.as_deref().unwrap_or(&format!("#{}", index + 1)),
        );
        let at = &at;
        self.unknown_keys(Some(at), "", table, &KNOWN);

        let is_root = name.is_some() && name.as_deref() == root;
        let start = self.start(at, table, is_root);
        let role = self.role(at, table);
        let model = self
            .string(Some(at), table, "model", "model")
            .and_then(|text| match text.split_once('/') {
                Some((provider, model))
                    if !provider.trim().is_empty()
                        && !model.trim().is_empty()
                        && provider == provider.trim() =>
                {
                    Some(ModelHint {
                        provider: provider.to_owned(),
                        model: model.to_owned(),
                    })
                }
                _ => {
                    self.error(
                        Some(at),
                        Some("model"),
                        format!("'{text}' is not \"<provider>/<model>\""),
                    );
                    None
                }
            });
        let cwd = match self.string(Some(at), table, "cwd", "cwd") {
            None => Some(PathBuf::new()),
            Some(text) => self.confined(at, "cwd", &text),
        };
        let parent = self.string(Some(at), table, "parent", "parent");
        let privileged = match table.get("privileged") {
            None => None,
            Some(Value::Boolean(flag)) => Some(*flag),
            Some(other) => {
                self.error(
                    Some(at),
                    Some("privileged"),
                    format!("must be true or false, not {}", type_name(other)),
                );
                None
            }
        };
        let listen = self
            .strings(Some(at), table, "listen", "listen")
            .unwrap_or_default();
        let can_send = self
            .strings(Some(at), table, "can_send", "can_send")
            .unwrap_or_default();
        let deliver = match self
            .string(Some(at), table, "deliver", "deliver")
            .as_deref()
        {
            None | Some("confirmed") => Deliver::Confirmed,
            Some("unconfirmed") => Deliver::Unconfirmed,
            Some(other) => {
                self.error(
                    Some(at),
                    Some("deliver"),
                    format!("'{other}' is not a delivery mode; use confirmed or unconfirmed"),
                );
                Deliver::Confirmed
            }
        };
        let mcp = self.mcp(at, table);
        // *(step 9)* The tool name's shape is checked here; whether a hook
        // adapter by that name exists, outside the core.
        let hooks = match self.string(Some(at), table, "hooks", "hooks").as_deref() {
            None | Some("auto") => Hooks::Auto,
            Some("none") => Hooks::None,
            Some(tool) if is_name(tool) => Hooks::Tool(tool.to_owned()),
            Some(other) => {
                self.error(
                    Some(at),
                    Some("hooks"),
                    format!(
                        "'{other}' is not \"auto\", \"none\" or a tool name such as \"claude\""
                    ),
                );
                Hooks::Auto
            }
        };
        let brief = match table.get("brief") {
            None => true,
            Some(Value::Boolean(flag)) => {
                if *flag && role.is_none() {
                    self.warn(
                        Some(at),
                        Some("brief"),
                        "the agent has no `role` or `role_text`, so there is nothing to \
                         brief it with; no briefing is sent",
                    );
                }
                *flag
            }
            Some(other) => {
                self.error(
                    Some(at),
                    Some("brief"),
                    format!("must be true or false, not {}", type_name(other)),
                );
                true
            }
        };

        // A named agent is kept for the cross-entry checks even when its own
        // fields failed, so one typo does not also report every `parent`
        // that names it as missing. The team is refused either way.
        Some(Draft {
            spec: AgentSpec {
                name: name?,
                start: start.unwrap_or(Start::Run(Vec::new())),
                role,
                model,
                cwd: cwd.unwrap_or_default(),
                parent: None,
                privileged: false,
                listen,
                can_send,
                deliver,
                mcp,
                hooks,
                brief,
            },
            parent,
            privileged,
        })
    }

    fn start(&mut self, at: &EntryRef, table: &toml::Table, is_root: bool) -> Option<Start> {
        let run = table.contains_key("run");
        let launcher = table.contains_key("launcher");
        let launch = table.contains_key("launch");
        let conductor = table.contains_key("conductor");
        if conductor {
            if !is_root {
                self.error(
                    Some(at),
                    Some("conductor"),
                    "only the root (workspace.root) can be the built-in top agent",
                );
                return None;
            }
            if run || launcher || launch {
                let field = if run {
                    "run"
                } else if launcher {
                    "launcher"
                } else {
                    "launch"
                };
                self.error(
                    Some(at),
                    Some(field),
                    "the built-in top agent (conductor) takes no `run`, `launcher` or `launch`",
                );
                return None;
            }
            return self.conductor(at, table);
        }
        match (run, launcher, launch) {
            (true, true, _) | (true, false, true) => {
                let field = if launcher { "launcher" } else { "launch" };
                self.error(
                    Some(at),
                    Some(field),
                    "use either `run` or `launcher` + `launch`, not both",
                );
                None
            }
            (true, false, false) => {
                let argv = self.strings(Some(at), table, "run", "run")?;
                self.argv(at, "run", argv).map(Start::Run)
            }
            (false, false, false) => {
                let hint = if is_root {
                    "the root needs `run`, `launcher` + `launch`, or `conductor = { ... }` for \
                     the built-in top agent"
                } else {
                    "each agent needs `run`, or `launcher` + `launch`"
                };
                self.error(Some(at), Some("run"), hint);
                None
            }
            (false, false, true) => {
                self.error(Some(at), Some("launcher"), "is required with `launch`");
                None
            }
            (false, true, false) => {
                self.error(Some(at), Some("launch"), "is required with `launcher`");
                None
            }
            (false, true, true) => {
                let launcher = match &table["launcher"] {
                    Value::String(text) if text == "raw" => {
                        self.error(
                            Some(at),
                            Some("launcher"),
                            "the raw launcher takes `run`, not `launch`",
                        );
                        return None;
                    }
                    Value::String(text) if is_name(text) => text.clone(),
                    Value::String(text) => {
                        self.error(
                            Some(at),
                            Some("launcher"),
                            format!("'{text}' is not a launcher name"),
                        );
                        return None;
                    }
                    other => {
                        self.error(
                            Some(at),
                            Some("launcher"),
                            format!("must be a string, not {}", type_name(other)),
                        );
                        return None;
                    }
                };
                match &table["launch"] {
                    Value::Table(launch) => Some(Start::Launcher {
                        launcher,
                        launch: launch.clone(),
                    }),
                    other => {
                        self.error(
                            Some(at),
                            Some("launch"),
                            format!("must be a table, not {}", type_name(other)),
                        );
                        None
                    }
                }
            }
        }
    }

    fn conductor(&mut self, at: &EntryRef, table: &toml::Table) -> Option<Start> {
        match &table["conductor"] {
            Value::Table(conductor) => {
                self.unknown_keys(Some(at), "conductor.", conductor, &["brain", "timeout"]);
                for key in NOT_FOR_A_CONDUCTOR {
                    if table.contains_key(key) {
                        self.error(
                            Some(at),
                            Some(key),
                            "the built-in top agent (conductor) has no terminal: nothing is \
                             typed into it, so it takes no `listen`, `deliver`, `mcp`, \
                             `hooks` or `brief`",
                        );
                    }
                }
                let timeout = self
                    .string(Some(at), conductor, "timeout", "conductor.timeout")
                    .and_then(|text| match parse_duration(&text) {
                        Some(timeout) if timeout <= BRAIN_TIMEOUT_MAX => Some(timeout),
                        Some(_) => {
                            self.error(
                                Some(at),
                                Some("conductor.timeout"),
                                format!(
                                    "'{text}' is longer than the most a brain call may take \
                                     ({} min)",
                                    BRAIN_TIMEOUT_MAX.as_secs() / 60
                                ),
                            );
                            None
                        }
                        None => {
                            self.error(
                                Some(at),
                                Some("conductor.timeout"),
                                format!("'{text}' is not a duration; write e.g. \"90s\", \"5m\""),
                            );
                            None
                        }
                    });
                let brain = match conductor.get("brain") {
                    None => None,
                    Some(_) => {
                        let argv = self.strings(Some(at), conductor, "brain", "conductor.brain")?;
                        Some(self.argv(at, "conductor.brain", argv)?)
                    }
                };
                if brain.is_none() && timeout.is_some() {
                    self.warn(
                        Some(at),
                        Some("conductor.timeout"),
                        "bounds a brain call, and this conductor has no `brain`",
                    );
                }
                Some(Start::Conductor { brain, timeout })
            }
            other => {
                self.error(
                    Some(at),
                    Some("conductor"),
                    format!("must be a table, not {}", type_name(other)),
                );
                None
            }
        }
    }

    fn argv(&mut self, at: &EntryRef, field: &str, argv: Vec<String>) -> Option<Vec<String>> {
        let problem = match argv.first() {
            None => "must name a program: [\"program\", ...]",
            Some(program) if program.trim().is_empty() => {
                "the program (first element) cannot be empty"
            }
            Some(_) if argv.iter().any(|arg| arg.contains('\0')) => {
                "an argument cannot contain a NUL character"
            }
            Some(_) => return Some(argv),
        };
        self.error(Some(at), Some(field), problem);
        None
    }

    fn role(&mut self, at: &EntryRef, table: &toml::Table) -> Option<Role> {
        let path = self.string(Some(at), table, "role", "role");
        let text = self.string(Some(at), table, "role_text", "role_text");
        match (path, text) {
            (Some(_), Some(_)) => {
                self.error(
                    Some(at),
                    Some("role_text"),
                    "use either `role` (a file) or `role_text` (inline), not both",
                );
                None
            }
            (Some(path), None) => self.confined(at, "role", &path).map(Role::Path),
            (None, Some(text)) if text.trim().is_empty() => {
                self.error(Some(at), Some("role_text"), "cannot be empty");
                None
            }
            (None, Some(text)) => Some(Role::Text(text)),
            (None, None) => None,
        }
    }

    /// A path written in the file, normalised, and checked to stay inside the
    /// workspace: lexically always, and through symlinks when it exists.
    fn confined(&mut self, at: &EntryRef, field: &str, text: &str) -> Option<PathBuf> {
        let Some(relative) = normalize_relative(Path::new(text)) else {
            self.error(
                Some(at),
                Some(field),
                format!("'{text}' must be a relative path that stays inside the workspace"),
            );
            return None;
        };
        if let Ok(resolved) = canonical(&self.dir.join(&relative))
            && !is_within(&self.dir, &resolved)
        {
            self.error(
                Some(at),
                Some(field),
                format!(
                    "'{text}' resolves to {}, outside the workspace",
                    resolved.display()
                ),
            );
            return None;
        }
        Some(relative)
    }

    fn string(
        &mut self,
        at: Option<&EntryRef>,
        table: &toml::Table,
        key: &str,
        field: &str,
    ) -> Option<String> {
        match table.get(key)? {
            Value::String(text) => Some(text.clone()),
            other => {
                self.error(
                    at,
                    Some(field),
                    format!("must be a string, not {}", type_name(other)),
                );
                None
            }
        }
    }

    fn strings(
        &mut self,
        at: Option<&EntryRef>,
        table: &toml::Table,
        key: &str,
        field: &str,
    ) -> Option<Vec<String>> {
        match table.get(key)? {
            Value::Array(items) => {
                let mut strings = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    match item {
                        Value::String(text) => strings.push(text.clone()),
                        other => {
                            self.error(
                                at,
                                Some(&format!("{field}[{index}]")),
                                format!("must be a string, not {}", type_name(other)),
                            );
                            return None;
                        }
                    }
                }
                Some(strings)
            }
            other => {
                self.error(
                    at,
                    Some(field),
                    format!("must be an array of strings, not {}", type_name(other)),
                );
                None
            }
        }
    }

    fn mcp(&mut self, at: &EntryRef, table: &toml::Table) -> Vec<McpServer> {
        const KNOWN: [&str; 6] = ["name", "transport", "command", "args", "env", "url"];
        let items = match table.get("mcp") {
            None => return Vec::new(),
            Some(Value::Array(items)) => items,
            Some(other) => {
                self.error(
                    Some(at),
                    Some("mcp"),
                    format!(
                        "must be an array of tables ([[agent.mcp]]), not {}",
                        type_name(other)
                    ),
                );
                return Vec::new();
            }
        };
        let at = Some(at);
        let mut servers = Vec::new();
        let mut names = BTreeSet::new();
        for (index, item) in items.iter().enumerate() {
            let prefix = format!("mcp[{index}]");
            let field = |key: &str| format!("{prefix}.{key}");
            let Value::Table(table) = item else {
                self.error(
                    at,
                    Some(&prefix),
                    format!("must be a table, not {}", type_name(item)),
                );
                continue;
            };
            let errors_before = self.errors.len();
            self.unknown_keys(at, &format!("{prefix}."), table, &KNOWN);
            let name = self.string(at, table, "name", &field("name"));
            match &name {
                None if !table.contains_key("name") => {
                    self.error(at, Some(&field("name")), "is required");
                }
                Some(name) if name.trim().is_empty() => {
                    self.error(at, Some(&field("name")), "cannot be empty");
                }
                Some(name) if !names.insert(name.clone()) => {
                    self.error(
                        at,
                        Some(&field("name")),
                        "another MCP server of this agent already has this name",
                    );
                }
                _ => {}
            }
            let transport = match self
                .string(at, table, "transport", &field("transport"))
                .as_deref()
            {
                Some("stdio") => Some(McpTransport::Stdio),
                Some("http") => Some(McpTransport::Http),
                Some("sse") => Some(McpTransport::Sse),
                Some(other) => {
                    self.error(
                        at,
                        Some(&field("transport")),
                        format!("'{other}' is not a transport; use stdio, http or sse"),
                    );
                    None
                }
                None => {
                    if !table.contains_key("transport") {
                        self.error(at, Some(&field("transport")), "is required");
                    }
                    None
                }
            };
            let command = self.string(at, table, "command", &field("command"));
            let args = self
                .strings(at, table, "args", &field("args"))
                .unwrap_or_default();
            let url = self.string(at, table, "url", &field("url"));
            let mut env = BTreeMap::new();
            match table.get("env") {
                None => {}
                Some(Value::Table(vars)) => {
                    for (key, value) in vars {
                        match value {
                            Value::String(text) => {
                                env.insert(key.clone(), text.clone());
                            }
                            other => self.error(
                                at,
                                Some(&field(&format!("env.{key}"))),
                                format!("must be a string, not {}", type_name(other)),
                            ),
                        }
                    }
                }
                Some(other) => self.error(
                    at,
                    Some(&field("env")),
                    format!("must be a table of strings, not {}", type_name(other)),
                ),
            }
            match transport {
                Some(McpTransport::Stdio) if command.is_none() => self.error(
                    at,
                    Some(&field("command")),
                    "is required for the stdio transport",
                ),
                Some(kind @ (McpTransport::Http | McpTransport::Sse)) if url.is_none() => self
                    .error(
                        at,
                        Some(&field("url")),
                        format!("is required for the {} transport", kind.as_str()),
                    ),
                _ => {}
            }
            if self.errors.len() == errors_before
                && let (Some(name), Some(transport)) = (name, transport)
            {
                servers.push(McpServer {
                    name,
                    transport,
                    command,
                    args,
                    env,
                    url,
                });
            }
        }
        servers
    }

    /// Resolves parents and privilege, and checks the hierarchy and each
    /// agent's channel names.
    fn hierarchy(
        &mut self,
        drafts: Vec<Draft>,
        root: Option<&str>,
        channels: &BTreeSet<String>,
    ) -> Vec<AgentSpec> {
        let names: BTreeSet<String> = drafts.iter().map(|draft| draft.spec.name.clone()).collect();
        let root = root.filter(|root| names.contains(*root));
        let mut agents = Vec::with_capacity(drafts.len());
        for draft in drafts {
            let Draft {
                mut spec,
                parent,
                privileged,
            } = draft;
            let at = entry(EntryKind::Agent, &spec.name);
            let is_root = root == Some(spec.name.as_str());
            if is_root {
                if parent.is_some() {
                    self.error(
                        Some(&at),
                        Some("parent"),
                        "the root (workspace.root) has no parent",
                    );
                }
                if privileged == Some(false) {
                    self.error(
                        Some(&at),
                        Some("privileged"),
                        "the root (workspace.root) is always privileged",
                    );
                }
                spec.parent = None;
                spec.privileged = true;
            } else {
                if let Some(parent) = &parent
                    && !names.contains(parent)
                {
                    self.error(
                        Some(&at),
                        Some("parent"),
                        format!("names '{parent}', which is not an agent in this file"),
                    );
                }
                spec.parent = parent.or_else(|| root.map(str::to_owned));
                spec.privileged = privileged.unwrap_or(false);
            }
            for (field, list) in [("listen", &spec.listen), ("can_send", &spec.can_send)] {
                for (index, channel) in list.iter().enumerate() {
                    if !channels.contains(channel) {
                        let hint = if channel.starts_with('#') {
                            " (write channel names here without '#')"
                        } else {
                            ""
                        };
                        self.error(
                            Some(&at),
                            Some(&format!("{field}[{index}]")),
                            format!(
                                "names '{channel}', which is not a [[channel]] in this file{hint}"
                            ),
                        );
                    }
                }
            }
            agents.push(spec);
        }
        self.cycles(&agents);
        agents
    }

    /// Each agent on a parent cycle reports it, so every one of them is named.
    fn cycles(&mut self, agents: &[AgentSpec]) {
        let parents: BTreeMap<&str, &str> = agents
            .iter()
            .filter_map(|agent| Some((agent.name.as_str(), agent.parent.as_deref()?)))
            .collect();
        for agent in agents {
            let mut path = vec![agent.name.as_str()];
            let mut current = agent.name.as_str();
            while let Some(&next) = parents.get(current) {
                if next == agent.name {
                    path.push(next);
                    self.error(
                        Some(&entry(EntryKind::Agent, &agent.name)),
                        Some("parent"),
                        format!("makes a cycle: {}", path.join(" -> ")),
                    );
                    break;
                }
                if path.contains(&next) {
                    // A cycle above this agent, reported by its members.
                    break;
                }
                path.push(next);
                current = next;
            }
        }
    }

    fn wires(
        &mut self,
        table: &toml::Table,
        agents: &BTreeSet<String>,
        channels: &BTreeSet<String>,
        root: Option<&str>,
    ) -> Vec<Wire> {
        let mut wires = Vec::new();
        for (index, table) in self
            .tables(table, "wire", EntryKind::Wire)
            .into_iter()
            .enumerate()
        {
            let at = entry(EntryKind::Wire, &format!("#{}", index + 1));
            let at = &at;
            self.unknown_keys(
                Some(at),
                "",
                table,
                &["from", "to", "with_content", "prompt"],
            );
            let from = match self.string(Some(at), table, "from", "from") {
                Some(from) if agents.contains(&from) => Some(from),
                Some(from) => {
                    self.error(
                        Some(at),
                        Some("from"),
                        format!("names '{from}', which is not an agent in this file"),
                    );
                    None
                }
                None => {
                    if !table.contains_key("from") {
                        self.error(Some(at), Some("from"), "is required");
                    }
                    None
                }
            };
            let to = match self.string(Some(at), table, "to", "to") {
                Some(text) => self.wire_target(at, &text, from.as_deref(), agents, channels, root),
                None => {
                    if !table.contains_key("to") {
                        self.error(Some(at), Some("to"), "is required");
                    }
                    None
                }
            };
            let with_content = match table.get("with_content") {
                None => true,
                Some(Value::Boolean(flag)) => *flag,
                Some(other) => {
                    self.error(
                        Some(at),
                        Some("with_content"),
                        format!("must be true or false, not {}", type_name(other)),
                    );
                    true
                }
            };
            let prompt = self.string(Some(at), table, "prompt", "prompt");
            if let (Some(from), Some(to)) = (from, to) {
                wires.push(Wire {
                    from,
                    to,
                    with_content,
                    prompt,
                });
            }
        }
        wires
    }

    /// A wire's `to`: an existing agent other than `from`, or `root` when
    /// the team has one. Never a channel.
    fn wire_target(
        &mut self,
        at: &EntryRef,
        text: &str,
        from: Option<&str>,
        agents: &BTreeSet<String>,
        channels: &BTreeSet<String>,
        root: Option<&str>,
    ) -> Option<WireTarget> {
        let problem = if text.starts_with('#')
            || (channels.contains(text) && !agents.contains(text) && text != ROOT_WORD)
        {
            format!(
                "'{text}' is a channel; a wire goes to an agent or to \"{ROOT_WORD}\", never to a \
                 channel (agents post on channels through can_send)"
            )
        } else if text == ROOT_WORD {
            match root {
                None => format!(
                    "goes to \"{ROOT_WORD}\", but this team has no root (set workspace.root)"
                ),
                Some(root) if Some(root) == from => {
                    "goes back to its own `from` (the root)".to_owned()
                }
                Some(_) => return Some(WireTarget::Root),
            }
        } else if !agents.contains(text) {
            format!("names '{text}', which is not an agent in this file")
        } else if Some(text) == from {
            "goes back to its own `from`; a wire joins two different agents".to_owned()
        } else {
            return Some(WireTarget::Agent(text.to_owned()));
        };
        self.error(Some(at), Some("to"), problem);
        None
    }

    /// A workflow's `enter` or `finish`: `#name` of an existing channel.
    fn workflow_channel(
        &mut self,
        at: &EntryRef,
        field: &str,
        text: &str,
        channels: &BTreeSet<String>,
    ) -> Option<String> {
        let Some(name) = text.strip_prefix('#') else {
            self.error(
                Some(at),
                Some(field),
                format!("'{text}' must be a channel, written \"#name\""),
            );
            return None;
        };
        if channels.contains(name) {
            Some(name.to_owned())
        } else {
            self.error(
                Some(at),
                Some(field),
                format!("names '#{name}', which is not a [[channel]] in this file"),
            );
            None
        }
    }

    fn workflows(&mut self, table: &toml::Table, channels: &BTreeSet<String>) -> Vec<Workflow> {
        let mut workflows: Vec<Workflow> = Vec::new();
        for (index, table) in self
            .tables(table, "workflow", EntryKind::Workflow)
            .into_iter()
            .enumerate()
        {
            let name = self.name(EntryKind::Workflow, index, table);
            let at = entry(
                EntryKind::Workflow,
                name.as_deref().unwrap_or(&format!("#{}", index + 1)),
            );
            self.unknown_keys(
                Some(&at),
                "",
                table,
                &["name", "enter", "finish", "max_rounds", "timeout"],
            );
            let mut ends = [None, None];
            for (slot, field) in ends.iter_mut().zip(["enter", "finish"]) {
                *slot = match self.string(Some(&at), table, field, field) {
                    Some(text) => self.workflow_channel(&at, field, &text, channels),
                    None => {
                        if !table.contains_key(field) {
                            self.error(Some(&at), Some(field), "is required");
                        }
                        None
                    }
                };
            }
            let max_rounds = match table.get("max_rounds") {
                None => None,
                Some(Value::Integer(rounds)) if *rounds > 0 => u32::try_from(*rounds).ok(),
                Some(Value::Integer(_)) => {
                    self.error(Some(&at), Some("max_rounds"), "must be at least 1");
                    None
                }
                Some(other) => {
                    self.error(
                        Some(&at),
                        Some("max_rounds"),
                        format!("must be an integer, not {}", type_name(other)),
                    );
                    None
                }
            };
            let timeout = self
                .string(Some(&at), table, "timeout", "timeout")
                .and_then(|text| {
                    let parsed = parse_duration(&text);
                    if parsed.is_none() {
                        self.error(
                            Some(&at),
                            Some("timeout"),
                            format!(
                                "'{text}' is not a duration; write e.g. \"45m\", \"1h30m\", \"90s\""
                            ),
                        );
                    }
                    parsed
                });
            let Some(name) = name else { continue };
            if workflows.iter().any(|workflow| workflow.name == name) {
                self.error(
                    Some(&at),
                    Some("name"),
                    "another workflow already has this name; names must be unique",
                );
                continue;
            }
            let [enter, finish] = ends;
            if let (Some(enter), Some(finish)) = (enter, finish) {
                workflows.push(Workflow {
                    name,
                    enter,
                    finish,
                    max_rounds,
                    timeout,
                });
            }
        }
        workflows
    }

    /// A channel someone listens to that nothing can send on, or the reverse.
    ///
    /// Senders: an agent's `can_send`, a workflow's `enter` (the run posts
    /// its task there). Listeners: an agent's `listen`, a workflow's
    /// `finish` (the run watches it). Wires never touch channels.
    fn channel_warnings(
        &mut self,
        channels: &[Channel],
        agents: &[AgentSpec],
        workflows: &[Workflow],
    ) {
        let mut senders: BTreeSet<&str> = BTreeSet::new();
        let mut listeners: BTreeSet<&str> = BTreeSet::new();
        for agent in agents {
            senders.extend(agent.can_send.iter().map(String::as_str));
            listeners.extend(agent.listen.iter().map(String::as_str));
        }
        for workflow in workflows {
            senders.insert(&workflow.enter);
        }
        for channel in channels {
            let at = entry(EntryKind::Channel, &channel.name);
            // The workflows that finish on it: a run watches it, so it is
            // heard, but by no agent.
            let finishing: Vec<&str> = workflows
                .iter()
                .filter(|workflow| workflow.finish == channel.name)
                .map(|workflow| workflow.name.as_str())
                .collect();
            let listened = listeners.contains(channel.name.as_str());
            let heard = listened || !finishing.is_empty();
            let fed = senders.contains(channel.name.as_str());
            if heard && !fed {
                let what = if listened {
                    "is listened to"
                } else if finishing.len() == 1 {
                    "is a workflow's finish"
                } else {
                    "is the finish of workflows"
                };
                let never = match finishing.as_slice() {
                    [] => String::new(),
                    [one] => format!(", so workflow '{one}' can never finish"),
                    many => format!(
                        ", so workflows {} can never finish",
                        many.iter()
                            .map(|name| format!("'{name}'"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                };
                self.warn(
                    Some(&at),
                    None,
                    format!(
                        "{what}, but nothing can send on it (no can_send or workflow enter \
                         names it){never}"
                    ),
                );
            } else if fed && !heard {
                self.warn(
                    Some(&at),
                    None,
                    "is sent on, but nobody listens to it (no listen or workflow finish names it)",
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_in(dir: &Path, text: &str) -> Result<Loaded, TeamErrors> {
        Team::parse(text, &dir.join(crate::team_file_name()), dir)
    }

    fn parse(text: &str) -> Result<Loaded, TeamErrors> {
        let temp = tempfile::tempdir().unwrap();
        parse_in(temp.path(), text)
    }

    fn team(text: &str) -> Team {
        match parse(text) {
            Ok(loaded) => loaded.team,
            Err(errors) => panic!("{errors}"),
        }
    }

    fn errors(text: &str) -> Vec<Finding> {
        parse(text).expect_err("should be refused").errors
    }

    /// The one error expected.
    fn only(text: &str) -> Finding {
        let mut all = errors(text);
        assert_eq!(all.len(), 1, "{all:#?}");
        all.remove(0)
    }

    /// `("agent 'a'", "field")` for compact assertions.
    fn at(finding: &Finding) -> (Option<String>, Option<&str>) {
        (
            finding.entry.as_ref().map(ToString::to_string),
            finding.field.as_deref(),
        )
    }

    fn agent_at(name: &str, field: &str) -> (Option<String>, Option<&'static str>) {
        let entry = if name.starts_with('#') {
            format!("agent {name}")
        } else {
            format!("agent '{name}'")
        };
        (
            Some(entry),
            Some(Box::leak(field.to_owned().into_boxed_str())),
        )
    }

    const A: &str = "[[agent]]\nname = \"a\"\nrun = [\"x\"]\n";

    const DESIGN_EXAMPLE: &str = r##"
[workspace]
name = "review-team"
root = "lead"
max_agents = 8

[[agent]]
name = "lead"
run = ["claude"]
role = "roles/lead.md"
model = "anthropic/claude-opus-5-5"

[[agent]]
name = "developer"
launcher = "other"
launch = { agent = "codex", provider = "openai" }
parent = "lead"
privileged = false
listen = ["tasks", "feedback"]
can_send = ["review"]
cwd = "."
deliver = "unconfirmed"

[[agent]]
name = "reviewer"
run = ["codex"]
parent = "lead"
listen = ["review"]
can_send = ["feedback", "approved"]

[[channel]]
name = "tasks"
description = "Incoming coding tasks"

[[channel]]
name = "review"

[[channel]]
name = "feedback"

[[channel]]
name = "approved"

[[wire]]
from = "developer"
to = "reviewer"
with_content = true
prompt = "Review this change:"

[[wire]]
from = "reviewer"
to = "root"
with_content = false

[[workflow]]
name = "review"
enter = "#tasks"
finish = "#approved"
max_rounds = 6
timeout = "45m"

[[agent.mcp]]
name = "docs"
transport = "stdio"
command = "npx"
args = ["-y", "some-mcp"]
"##;

    #[test]
    fn the_design_example_parses_without_warnings() {
        let loaded = parse(DESIGN_EXAMPLE).unwrap();
        assert!(loaded.warnings.is_empty(), "{:#?}", loaded.warnings);
        let team = loaded.team;
        assert_eq!(team.name, "review-team");
        assert_eq!(team.root.as_deref(), Some("lead"));
        assert_eq!(team.max_agents, 8);
        let lead = team.agent("lead").unwrap();
        assert_eq!(lead.start, Start::Run(vec!["claude".to_owned()]));
        assert!(lead.privileged, "the root is privileged");
        assert_eq!(lead.parent, None);
        assert_eq!(lead.role, Some(Role::Path(PathBuf::from("roles/lead.md"))));
        assert_eq!(
            lead.model,
            Some(ModelHint {
                provider: "anthropic".to_owned(),
                model: "claude-opus-5-5".to_owned()
            })
        );
        let developer = team.agent("developer").unwrap();
        assert!(
            matches!(&developer.start, Start::Launcher { launcher, launch }
            if launcher == "other" && launch["agent"].as_str() == Some("codex"))
        );
        assert_eq!(developer.parent.as_deref(), Some("lead"));
        assert!(!developer.privileged);
        assert_eq!(developer.listen, ["tasks", "feedback"]);
        assert_eq!(developer.can_send, ["review"]);
        assert_eq!(developer.deliver, Deliver::Unconfirmed);
        assert_eq!(lead.deliver, Deliver::Confirmed, "the default");
        // `[[agent.mcp]]` attaches to the last agent above it.
        assert_eq!(
            team.agent("reviewer").unwrap().mcp[0].args,
            ["-y", "some-mcp"]
        );
        assert_eq!(
            team.channel("tasks").unwrap().description.as_deref(),
            Some("Incoming coding tasks")
        );
        assert_eq!(
            team.wires,
            [
                Wire {
                    from: "developer".to_owned(),
                    to: WireTarget::Agent("reviewer".to_owned()),
                    with_content: true,
                    prompt: Some("Review this change:".to_owned()),
                },
                Wire {
                    from: "reviewer".to_owned(),
                    to: WireTarget::Root,
                    with_content: false,
                    prompt: None,
                }
            ]
        );
        let review = team.workflow("review").unwrap();
        assert_eq!(review.enter, "tasks");
        assert_eq!(review.finish, "approved");
        assert_eq!(review.max_rounds, Some(6));
        assert_eq!(review.timeout, Some(Duration::from_secs(45 * 60)));
    }

    #[test]
    fn a_flat_team_and_an_empty_file_are_fine() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("my-repo");
        std::fs::create_dir(&dir).unwrap();
        let loaded = parse_in(&dir, A).unwrap();
        assert_eq!(loaded.team.name, "my-repo");
        assert_eq!(loaded.team.root, None);
        assert_eq!(loaded.team.agents[0].parent, None);
        assert!(!loaded.team.agents[0].privileged);
        assert!(parse_in(&dir, "").unwrap().team.agents.is_empty());
    }

    #[test]
    fn load_reads_the_file_named_after_the_app() {
        let temp = tempfile::tempdir().unwrap();
        assert!(Team::load(temp.path()).is_err());
        std::fs::write(temp.path().join(crate::team_file_name()), A).unwrap();
        let team = Team::load(temp.path()).unwrap().team;
        assert_eq!(team.agents[0].name, "a");
        assert_eq!(team.file, temp.path().join(crate::team_file_name()));
    }

    #[test]
    fn every_error_names_the_file_the_entry_and_the_field() {
        let error = only(&format!("{A}parnet = \"b\"\n"));
        assert_eq!(at(&error), agent_at("a", "parnet"));
        let text = error.to_string();
        assert!(text.contains(&crate::team_file_name()), "{text}");
        assert!(text.contains("agent 'a'"), "{text}");
        assert!(text.contains("field 'parnet'"), "{text}");
    }

    #[test]
    fn the_parent_defaults_to_the_root() {
        let team = team(
            "[workspace]\nroot = \"lead\"\n\
             [[agent]]\nname = \"lead\"\nrun = [\"x\"]\n\
             [[agent]]\nname = \"dev\"\nrun = [\"x\"]\nprivileged = true\n\
             [[agent]]\nname = \"helper\"\nrun = [\"x\"]\nparent = \"dev\"\n",
        );
        assert_eq!(team.agent("dev").unwrap().parent.as_deref(), Some("lead"));
        assert!(team.agent("dev").unwrap().privileged);
        assert_eq!(team.agent("helper").unwrap().parent.as_deref(), Some("dev"));
    }

    #[test]
    fn the_root_exists_has_no_parent_and_is_privileged() {
        let error = only(&format!("[workspace]\nroot = \"ghost\"\n{A}"));
        assert_eq!(at(&error), (None, Some("workspace.root")));
        let two = "[[agent]]\nname = \"b\"\nrun = [\"x\"]\n";
        let error = only(&format!(
            "[workspace]\nroot = \"a\"\n{A}parent = \"b\"\n{two}"
        ));
        assert_eq!(at(&error), agent_at("a", "parent"));
        let error = only(&format!(
            "[workspace]\nroot = \"a\"\n{A}privileged = false\n"
        ));
        assert_eq!(at(&error), agent_at("a", "privileged"));
        for bad in ["max_agents = -1", "max_agents = \"8\""] {
            let error = only(&format!("[workspace]\n{bad}\n"));
            assert_eq!(at(&error), (None, Some("workspace.max_agents")), "{bad}");
        }
    }

    #[test]
    fn the_built_in_top_agent_is_a_root_with_a_conductor() {
        let team = team(
            "[workspace]\nroot = \"lead\"\n\
             [[agent]]\nname = \"lead\"\nconductor = { brain = [\"some-cli\", \"-p\"] }\n",
        );
        assert_eq!(
            team.agents[0].start,
            Start::Conductor {
                brain: Some(vec!["some-cli".to_owned(), "-p".to_owned()]),
                timeout: None,
            }
        );
        let team = self::team(
            "[workspace]\nroot = \"lead\"\n[[agent]]\nname = \"lead\"\nconductor = {}\n",
        );
        assert_eq!(
            team.agents[0].start,
            Start::Conductor {
                brain: None,
                timeout: None
            }
        );
        let team = self::team(
            "[workspace]\nroot = \"lead\"\n[[agent]]\nname = \"lead\"\n\
             conductor = { brain = [\"x\"], timeout = \"90s\" }\nrole_text = \"lead\"\n\
             can_send = [\"c\"]\n[[channel]]\nname = \"c\"\n",
        );
        assert_eq!(
            team.agents[0].start,
            Start::Conductor {
                brain: Some(vec!["x".to_owned()]),
                timeout: Some(Duration::from_secs(90)),
            }
        );

        let cases = [
            // Not the root.
            ("", "conductor = {}", "conductor"),
            // Both a conductor and a run.
            ("root = \"a\"", "conductor = {}\nrun = [\"x\"]", "run"),
            (
                "root = \"a\"",
                "conductor = { brian = [\"x\"] }",
                "conductor.brian",
            ),
            (
                "root = \"a\"",
                "conductor = { brain = [] }",
                "conductor.brain",
            ),
            ("root = \"a\"", "conductor = \"yes\"", "conductor"),
            (
                "root = \"a\"",
                "conductor = { brain = [\"x\"], timeout = \"soon\" }",
                "conductor.timeout",
            ),
            (
                "root = \"a\"",
                "conductor = { brain = [\"x\"], timeout = \"2h\" }",
                "conductor.timeout",
            ),
            (
                "root = \"a\"",
                "conductor = { brain = [\"x\"] }\ndeliver = \"unconfirmed\"",
                "deliver",
            ),
            // A root with nothing to start.
            ("root = \"a\"", "", "run"),
        ];
        for (workspace, body, field) in cases {
            let error = only(&format!(
                "[workspace]\n{workspace}\n[[agent]]\nname = \"a\"\n{body}\n"
            ));
            assert_eq!(at(&error), agent_at("a", field), "{body}");
        }
    }

    #[test]
    fn names_are_checked_and_unique_per_kind() {
        for bad in ["", "Lead", "-a", "_a", "a b", "a.b", &"a".repeat(33)] {
            let error = only(&format!("[[agent]]\nname = \"{bad}\"\nrun = [\"x\"]\n"));
            assert_eq!(at(&error), agent_at("#1", "name"), "{bad}");
        }
        for good in ["a", "0", "lead-2", "a_b", &"a".repeat(32)] {
            assert!(is_name(good), "{good}");
        }
        let error = only("[[agent]]\nrun = [\"x\"]\n");
        assert_eq!(at(&error).0.as_deref(), Some("agent #1"));
        let error = only(&format!("{A}{A}"));
        assert_eq!(at(&error), agent_at("a", "name"));
        assert!(error.message.contains("unique"));

        let error = only("[[channel]]\nname = \"c\"\n[[channel]]\nname = \"c\"\n");
        assert_eq!(at(&error), (Some("channel 'c'".to_owned()), Some("name")));
        let flow = "[[workflow]]\nname = \"w\"\nenter = \"#c\"\nfinish = \"#c\"\n";
        let error = only(&format!(
            "[[channel]]\nname = \"c\"\n{A}listen = [\"c\"]\n{flow}{flow}"
        ));
        assert_eq!(at(&error), (Some("workflow 'w'".to_owned()), Some("name")));
        // A channel and an agent may share a name: `#` tells them apart.
        team(
            "[[channel]]\nname = \"a\"\n[[agent]]\nname = \"a\"\nrun = [\"x\"]\nlisten = [\"a\"]\ncan_send = [\"a\"]\n",
        );
    }

    #[test]
    fn exactly_one_way_to_start() {
        let cases = [
            ("run = [\"x\"]\nlauncher = \"l\"\nlaunch = {}", "launcher"),
            ("run = [\"x\"]\nlaunch = {}", "launch"),
            ("", "run"),
            ("launcher = \"l\"", "launch"),
            ("launch = { a = \"b\" }", "launcher"),
            ("launcher = \"raw\"\nlaunch = {}", "launcher"),
            ("launcher = \"Bad Name\"\nlaunch = {}", "launcher"),
            ("launcher = \"l\"\nlaunch = \"x\"", "launch"),
            ("run = []", "run"),
            ("run = [\"\"]", "run"),
            ("run = \"claude --flag\"", "run"),
            ("run = [\"x\", 1]", "run[1]"),
        ];
        for (body, field) in cases {
            let error = only(&format!("[[agent]]\nname = \"a\"\n{body}\n"));
            assert_eq!(at(&error), agent_at("a", field), "{body}");
        }
        let team = team("[[agent]]\nname = \"a\"\nlauncher = \"l\"\nlaunch = {}\n");
        assert!(matches!(team.agents[0].start, Start::Launcher { .. }));
    }

    #[test]
    fn parents_must_exist_and_must_not_cycle() {
        let error = only(&format!("{A}parent = \"ghost\"\n"));
        assert_eq!(at(&error), agent_at("a", "parent"));

        let error = only(&format!("{A}parent = \"a\"\n"));
        assert_eq!(at(&error), agent_at("a", "parent"));
        assert!(error.message.contains("a -> a"), "{}", error.message);

        let cycle = errors(
            "[[agent]]\nname = \"a\"\nrun = [\"x\"]\nparent = \"c\"\n\
             [[agent]]\nname = \"b\"\nrun = [\"x\"]\nparent = \"a\"\n\
             [[agent]]\nname = \"c\"\nrun = [\"x\"]\nparent = \"b\"\n\
             [[agent]]\nname = \"d\"\nrun = [\"x\"]\nparent = \"c\"\n",
        );
        let named: Vec<_> = cycle.iter().map(at).collect();
        assert_eq!(
            named,
            [
                agent_at("a", "parent"),
                agent_at("b", "parent"),
                agent_at("c", "parent")
            ],
            "{cycle:#?}"
        );
    }

    #[test]
    fn an_agent_with_a_broken_field_still_counts_as_existing() {
        // One typo in `a` must not also make `b`'s parent "missing".
        let all = errors(&format!(
            "{A}modle = \"x/y\"\n[[agent]]\nname = \"b\"\nrun = [\"x\"]\nparent = \"a\"\n"
        ));
        assert_eq!(all.len(), 1, "{all:#?}");
        assert_eq!(at(&all[0]), agent_at("a", "modle"));
    }

    #[test]
    fn listen_and_can_send_name_channels() {
        let error = only(&format!("{A}listen = [\"nowhere\"]\n"));
        assert_eq!(at(&error), agent_at("a", "listen[0]"));
        let error = only(&format!(
            "[[channel]]\nname = \"c\"\n{A}listen = [\"c\"]\ncan_send = [\"#c\"]\n"
        ));
        assert_eq!(at(&error), agent_at("a", "can_send[0]"));
        assert!(error.message.contains("without '#'"));
        // Channels have no kinds: `type` is an unknown key like any other.
        let error = only("[[channel]]\nname = \"c\"\ntype = \"queue\"\n");
        assert_eq!(at(&error), (Some("channel 'c'".to_owned()), Some("type")));
        assert!(error.message.contains("unknown key"));
    }

    #[test]
    fn deliver_is_confirmed_or_unconfirmed() {
        let error = only(&format!("{A}deliver = \"maybe\"\n"));
        assert_eq!(at(&error), agent_at("a", "deliver"));
        let error = only(&format!("{A}deliver = true\n"));
        assert_eq!(at(&error), agent_at("a", "deliver"));
        assert_eq!(
            team(&format!("{A}deliver = \"unconfirmed\"\n")).agents[0].deliver,
            Deliver::Unconfirmed
        );
    }

    #[test]
    fn no_agent_may_be_named_root() {
        let error = only("[[agent]]\nname = \"root\"\nrun = [\"x\"]\n");
        assert_eq!(at(&error), agent_at("root", "name"));
        assert!(error.message.contains("reserved"));
    }

    #[test]
    fn wires_go_to_an_agent_or_the_root_never_a_channel() {
        let b = "[[agent]]\nname = \"b\"\nrun = [\"x\"]\n";
        let wired = team(&format!("{A}{b}[[wire]]\nfrom = \"a\"\nto = \"b\"\n"));
        assert_eq!(wired.wires[0].to, WireTarget::Agent("b".to_owned()));
        assert!(wired.wires[0].with_content, "the default");
        assert_eq!(wired.wires[0].prompt, None);
        let rooted = team(&format!(
            "[workspace]\nroot = \"b\"\n{A}{b}[[wire]]\nfrom = \"a\"\nto = \"root\"\n"
        ));
        assert_eq!(rooted.wires[0].to, WireTarget::Root);

        let channel = "[[channel]]\nname = \"c\"\n";
        let cases = [
            ("from = \"ghost\"\nto = \"a\"", "from"),
            ("from = \"a\"\nto = \"ghost\"", "to"),
            ("from = \"a\"\nto = \"#c\"", "to"),
            ("from = \"a\"\nto = \"c\"", "to"),
            ("from = \"a\"\nto = \"a\"", "to"),
            ("from = \"a\"\nto = \"root\"", "to"),
            ("to = \"a\"", "from"),
            ("from = \"a\"", "to"),
            (
                "from = \"a\"\nto = \"b\"\nwith_content = \"yes\"",
                "with_content",
            ),
            ("from = \"a\"\nto = \"b\"\nprompt = 1", "prompt"),
            ("from = \"a\"\nto = \"b\"\nvia = \"c\"", "via"),
        ];
        let to_channel = only(&format!(
            "{channel}{A}{b}[[wire]]\nfrom = \"a\"\nto = \"#c\"\n"
        ));
        assert!(
            to_channel.message.contains("never to a channel"),
            "{}",
            to_channel.message
        );
        let no_root = only(&format!("{A}{b}[[wire]]\nfrom = \"a\"\nto = \"root\"\n"));
        assert!(no_root.message.contains("no root"), "{}", no_root.message);
        // From the root to "root" is a wire to itself.
        let own = only(&format!(
            "[workspace]\nroot = \"a\"\n{A}{b}[[wire]]\nfrom = \"a\"\nto = \"root\"\n"
        ));
        assert_eq!(at(&own), (Some("wire #1".to_owned()), Some("to")));
        for (body, field) in cases {
            let error = only(&format!("{channel}{A}{b}[[wire]]\n{body}\n"));
            assert_eq!(
                at(&error),
                (Some("wire #1".to_owned()), Some(field)),
                "{body}"
            );
        }
    }

    #[test]
    fn workflows_need_ends_that_exist_and_sane_limits() {
        let base = "[[channel]]\nname = \"in\"\n[[channel]]\nname = \"out\"\n";
        let ok = team(&format!(
            "{base}{A}listen = [\"in\"]\ncan_send = [\"out\"]\n\
             [[workflow]]\nname = \"w\"\nenter = \"#in\"\nfinish = \"#out\"\ntimeout = \"1h30m\"\n"
        ));
        assert_eq!(ok.workflows[0].timeout, Some(Duration::from_secs(90 * 60)));
        assert_eq!(ok.workflows[0].max_rounds, None);
        let cases = [
            ("enter = \"#nope\"\nfinish = \"#out\"", "enter"),
            ("enter = \"#in\"\nfinish = \"nobody\"", "finish"),
            ("enter = \"in\"\nfinish = \"#out\"", "enter"),
            ("enter = \"#in\"\nfinish = \"a\"", "finish"),
            ("finish = \"#out\"", "enter"),
            ("enter = \"#in\"", "finish"),
            (
                "enter = \"#in\"\nfinish = \"#out\"\nmax_rounds = 0",
                "max_rounds",
            ),
            (
                "enter = \"#in\"\nfinish = \"#out\"\nmax_rounds = \"6\"",
                "max_rounds",
            ),
            (
                "enter = \"#in\"\nfinish = \"#out\"\ntimeout = \"soon\"",
                "timeout",
            ),
            (
                "enter = \"#in\"\nfinish = \"#out\"\ntimeout = 45",
                "timeout",
            ),
        ];
        for (body, field) in cases {
            let error = only(&format!(
                "{base}{A}listen = [\"in\"]\ncan_send = [\"out\"]\n[[workflow]]\nname = \"w\"\n{body}\n"
            ));
            assert_eq!(
                at(&error),
                (Some("workflow 'w'".to_owned()), Some(field)),
                "{body}"
            );
        }
    }

    #[test]
    fn durations_parse_in_the_usual_units() {
        for (text, seconds) in [("45m", 2700), ("1h30m", 5400), ("90s", 90), ("2h", 7200)] {
            assert_eq!(
                parse_duration(text),
                Some(Duration::from_secs(seconds)),
                "{text}"
            );
        }
        assert_eq!(parse_duration("500ms"), Some(Duration::from_millis(500)));
        for bad in ["", "0s", "m", "45", "1d", "1.5h", "-3m", "45 m"] {
            assert_eq!(parse_duration(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_one_sided_channel_is_a_warning_not_an_error() {
        let listened = parse(&format!("[[channel]]\nname = \"c\"\n{A}listen = [\"c\"]\n")).unwrap();
        assert_eq!(listened.warnings.len(), 1, "{:#?}", listened.warnings);
        assert_eq!(listened.warnings[0].severity, Severity::Warning);
        assert_eq!(
            listened.warnings[0].entry.as_ref().unwrap().to_string(),
            "channel 'c'"
        );
        assert!(listened.warnings[0].to_string().contains("warning"));

        let sent = parse(&format!(
            "[[channel]]\nname = \"c\"\n{A}can_send = [\"c\"]\n"
        ))
        .unwrap();
        assert_eq!(sent.warnings.len(), 1);
        assert!(sent.warnings[0].message.contains("nobody listens"));

        // A workflow's enter counts as a sender, its finish as a listener.
        let flowed = parse(&format!(
            "[[channel]]\nname = \"in\"\n[[channel]]\nname = \"out\"\n\
             {A}listen = [\"in\"]\ncan_send = [\"out\"]\n\
             [[workflow]]\nname = \"w\"\nenter = \"#in\"\nfinish = \"#out\"\n"
        ))
        .unwrap();
        assert!(flowed.warnings.is_empty(), "{:#?}", flowed.warnings);
        let unheard = parse(&format!(
            "[[channel]]\nname = \"in\"\n[[channel]]\nname = \"out\"\n\
             {A}can_send = [\"out\"]\n\
             [[workflow]]\nname = \"w\"\nenter = \"#in\"\nfinish = \"#out\"\n"
        ))
        .unwrap();
        assert_eq!(unheard.warnings.len(), 1, "{:#?}", unheard.warnings);
        assert_eq!(
            unheard.warnings[0].entry.as_ref().unwrap().to_string(),
            "channel 'in'"
        );
        // *(wp22a)* A channel that is only a workflow's finish, with no
        // listener and nobody who can send on it: not "listened to" - it is
        // the finish, and the workflow can never finish.
        let unfinished = parse(&format!(
            "[[channel]]\nname = \"in\"\n[[channel]]\nname = \"done\"\n\
             {A}listen = [\"in\"]\n\
             [[workflow]]\nname = \"w\"\nenter = \"#in\"\nfinish = \"#done\"\n"
        ))
        .unwrap();
        assert_eq!(unfinished.warnings.len(), 1, "{:#?}", unfinished.warnings);
        assert_eq!(
            unfinished.warnings[0].entry.as_ref().unwrap().to_string(),
            "channel 'done'"
        );
        assert_eq!(
            unfinished.warnings[0].message,
            "is a workflow's finish, but nothing can send on it (no can_send or workflow enter \
             names it), so workflow 'w' can never finish"
        );
        // Listened to by an agent as well: said so, with the consequence.
        let both_ends = parse(&format!(
            "[[channel]]\nname = \"in\"\n[[channel]]\nname = \"done\"\n\
             {A}listen = [\"in\", \"done\"]\n\
             [[workflow]]\nname = \"w\"\nenter = \"#in\"\nfinish = \"#done\"\n"
        ))
        .unwrap();
        assert_eq!(both_ends.warnings.len(), 1, "{:#?}", both_ends.warnings);
        assert!(
            both_ends.warnings[0]
                .message
                .starts_with("is listened to, but nothing can send on it")
                && both_ends.warnings[0]
                    .message
                    .ends_with(", so workflow 'w' can never finish"),
            "{:#?}",
            both_ends.warnings
        );

        // Errors and warnings come back separately when both exist.
        let both = parse(&format!(
            "[[channel]]\nname = \"c\"\n{A}listen = [\"c\"]\nbogus = 1\n"
        ))
        .unwrap_err();
        assert_eq!(both.errors.len(), 1);
        assert_eq!(both.warnings.len(), 1);
    }

    #[test]
    fn paths_stay_inside_the_workspace() {
        for (field, value) in [
            ("cwd", "../elsewhere"),
            ("cwd", "/etc"),
            ("cwd", "a/../../b"),
            ("role", "../secrets.md"),
        ] {
            let error = only(&format!("{A}{field} = \"{value}\"\n"));
            assert_eq!(at(&error), agent_at("a", field), "{value}");
        }
        let team = team(&format!("{A}cwd = \"./sub/../pkg\"\n"));
        assert_eq!(team.agents[0].cwd, PathBuf::from("pkg"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_workspace_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("repo");
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
        let error = parse_in(&dir, &format!("{A}cwd = \"link\"\n")).unwrap_err();
        assert_eq!(at(&error.errors[0]), agent_at("a", "cwd"));
        assert!(error.errors[0].message.contains("outside"));
    }

    #[test]
    fn unknown_keys_are_errors_except_in_x_tables() {
        let error = only("colour = \"red\"\n");
        assert_eq!(at(&error), (None, Some("colour")));
        let error = only("[workspace]\nnmae = \"x\"\n");
        assert_eq!(at(&error), (None, Some("workspace.nmae")));
        let error = only(&format!("{A}task = \"gone in revision 2\"\n"));
        assert_eq!(at(&error), agent_at("a", "task"));
        let error = only(&format!(
            "{A}[[agent.mcp]]\nname = \"m\"\ntransport = \"stdio\"\ncommand = \"c\"\ncmd = \"c\"\n"
        ));
        assert_eq!(at(&error), agent_at("a", "mcp[0].cmd"));

        // `x-` tables are ignored at the top, in [workspace], in an agent
        // and in an MCP entry, whatever they hold.
        let team = team(&format!(
            "[x-editor]\nanything = [1, 2]\n\
             [workspace]\nname = \"w\"\n[workspace.x-ui]\ncolour = \"red\"\n\
             {A}x-notes = {{ who = \"me\" }}\n\
             [[agent.mcp]]\nname = \"m\"\ntransport = \"http\"\nurl = \"http://localhost:1\"\nx-y = {{}}\n"
        ));
        assert_eq!(team.agents[0].mcp[0].transport, McpTransport::Http);

        // An x- key that is not a table is not an extension table.
        let error = only("x-flag = true\n");
        assert_eq!(at(&error), (None, Some("x-flag")));
    }

    #[test]
    fn field_types_and_shapes_are_checked() {
        let cases = [
            ("model = \"claude\"", "model"),
            ("model = \"/m\"", "model"),
            ("model = \"p/\"", "model"),
            ("cwd = 1", "cwd"),
            ("parent = [\"a\"]", "parent"),
            ("privileged = \"yes\"", "privileged"),
            ("listen = \"c\"", "listen"),
            ("role = \"r.md\"\nrole_text = \"be nice\"", "role_text"),
            ("role_text = \"  \"", "role_text"),
            ("mcp = { name = \"m\" }", "mcp"),
        ];
        for (body, field) in cases {
            let error = only(&format!("{A}{body}\n"));
            assert_eq!(at(&error), agent_at("a", field), "{body}");
        }
        let error = only("[workspace]\nname = \"\"\n");
        assert_eq!(at(&error), (None, Some("workspace.name")));
        let error = only("[agent]\nname = \"a\"\n");
        assert_eq!(at(&error), (None, Some("agent")));
    }

    #[test]
    fn mcp_entries_follow_their_transport() {
        let base = format!("{A}[[agent.mcp]]\n");
        let cases = [
            ("transport = \"stdio\"\ncommand = \"c\"", "mcp[0].name"),
            ("name = \"m\"\ncommand = \"c\"", "mcp[0].transport"),
            ("name = \"m\"\ntransport = \"pipe\"", "mcp[0].transport"),
            ("name = \"m\"\ntransport = \"stdio\"", "mcp[0].command"),
            ("name = \"m\"\ntransport = \"sse\"", "mcp[0].url"),
            (
                "name = \"m\"\ntransport = \"stdio\"\ncommand = \"c\"\nenv = { K = 1 }",
                "mcp[0].env.K",
            ),
        ];
        for (body, field) in cases {
            let error = only(&format!("{base}{body}\n"));
            assert_eq!(at(&error), agent_at("a", field), "{body}");
        }
        let team = team(&format!(
            "{base}name = \"m\"\ntransport = \"stdio\"\ncommand = \"c\"\nenv = {{ K = \"v\" }}\n"
        ));
        assert_eq!(team.agents[0].mcp[0].env["K"], "v");
    }

    #[test]
    fn every_problem_is_reported_at_once() {
        let all = errors(
            "bogus = 1\n\
             [[agent]]\nname = \"A\"\nrun = [\"x\"]\n\
             [[agent]]\nname = \"b\"\nparent = \"nobody\"\n",
        );
        let named: Vec<_> = all.iter().map(at).collect();
        assert_eq!(
            named,
            [
                (None, Some("bogus")),
                agent_at("#1", "name"),
                agent_at("b", "run"),
                agent_at("b", "parent"),
            ],
            "{all:#?}"
        );
    }

    #[test]
    fn invalid_toml_names_the_file() {
        let all = errors("[[agent]\nname = ");
        assert_eq!(all.len(), 1);
        assert_eq!(at(&all[0]), (None, None));
        assert!(all[0].to_string().contains(&crate::team_file_name()));
    }

    #[test]
    fn brief_is_on_by_default_and_checked() {
        let on = team("[[agent]]\nname = \"a\"\nrun = [\"x\"]\nrole_text = \"r\"\n");
        assert!(on.agents[0].brief);
        let off =
            team("[[agent]]\nname = \"a\"\nrun = [\"x\"]\nrole_text = \"r\"\nbrief = false\n");
        assert!(!off.agents[0].brief);
        let wrong = only("[[agent]]\nname = \"a\"\nrun = [\"x\"]\nbrief = \"no\"\n");
        assert_eq!(at(&wrong), agent_at("a", "brief"));
        // Written on an agent with no role: nothing to brief it with.
        let loaded = parse("[[agent]]\nname = \"a\"\nrun = [\"x\"]\nbrief = true\n").unwrap();
        assert_eq!(loaded.warnings.len(), 1, "{:#?}", loaded.warnings);
        assert_eq!(at(&loaded.warnings[0]), agent_at("a", "brief"));
        // The built-in top agent has no terminal to brief.
        let conductor = only(
            "[workspace]\nroot = \"lead\"\n[[agent]]\nname = \"lead\"\nconductor = {}\nbrief = false\n",
        );
        assert_eq!(at(&conductor), agent_at("lead", "brief"));
    }
}
