//! *(step 6, mods)* What the mod requests answer, as on the wire
//! (`docs/ipc.md`). The requests themselves are in [`crate::protocol::Request`].

use pondlet_core::mods::{Context, EventKind, Permission, Render};
use serde::{Deserialize, Serialize};

/// `mod-list`: the mods installed for a workspace (its own, then the
/// user's), as the TUI and the page offer them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModListData {
    pub mods: Vec<ModView>,
    /// *(step 12)* The user's key bindings for actions
    /// (`<config>/mods/keys.toml`: a key to `<mod>/<action>`), for a screen
    /// that cannot read the file (the page). Bindings that are refused
    /// (a key pondlet uses, not one character) are left out.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keys: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModView {
    pub id: String,
    pub name: String,
    pub version: String,
    /// `user` or `workspace`.
    pub scope: String,
    pub permissions: Vec<Permission>,
    /// Its `[[events]]` run (the user turned them on).
    pub events_on: bool,
    /// Why it is not run now (its files changed since it was installed, its
    /// manifest no longer reads, another platform); `None`: it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub actions: Vec<ActionView>,
    pub panels: Vec<PanelInfo>,
    pub events: Vec<EventKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionView {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub contexts: Vec<Context>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelInfo {
    pub id: String,
    pub title: String,
    pub render: Render,
    /// `manual` or `interval:N`.
    pub refresh: String,
}

/// `mod-run`: one press of an action, after its command ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModRunData {
    #[serde(rename = "mod")]
    pub mod_id: String,
    pub action: String,
    /// The context it ran in: `global`, `workspace`, `agent` or `run`.
    pub context: Context,
    pub outcome: Outcome,
}

/// How one command ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    /// `ok` (exit 0), `failed` (another exit, or it could not start),
    /// `timed-out` (its whole process tree was ended), `cancelled` (the mod
    /// was removed or the daemon stopped meanwhile).
    pub result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// Its stdout, at most 1 MiB, lossily UTF-8.
    pub output: String,
    /// The output was cut at 1 MiB (and says so at its end).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// One line: why it failed (the exit status and the last line of its
    /// stderr, or why it could not start).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub took_ms: u64,
}

/// `mod-panel`: a panel's latest output and whether it is being refreshed.
/// Pushed as `{"t":"panel","panel":PanelView}` to everyone looking at it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelView {
    #[serde(rename = "mod")]
    pub mod_id: String,
    pub panel: String,
    pub title: String,
    pub render: Render,
    /// `manual` or `interval:N`.
    pub refresh: String,
    /// The workspace it runs for (`None`: global).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Its command is running now.
    pub running: bool,
    /// The last run's outcome; `None` before the first run ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Outcome>,
    /// When the last run ended (ms since the epoch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran_at_ms: Option<u64>,
    /// Why it cannot run at all (the mod is not installed or not runnable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// *(step 12)* The `COLUMNS` and `LINES` its last run had: the largest
    /// size anyone watching showed it at (80 x 24 with nobody's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cols: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u16>,
    /// *(step 12)* For `render = "ansi"`: the last output as the daemon's
    /// screen model reads it at `cols`, rows of styled runs (the `screen`
    /// frame's runs), trailing blank rows left out. A client with no
    /// terminal emulator (the page) draws these instead of `output`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<Vec<Vec<crate::protocol::Run>>>,
}

/// How long `mod-reload` waits for the commands it ended to be gone.
pub const RELOAD_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// `mod-reload`: what the daemon now knows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadData {
    /// Mods runnable in the workspaces that are up (each counted once per
    /// workspace).
    pub mods: usize,
    /// Of those, with events turned on and at least one `[[events]]`.
    pub event_mods: usize,
    /// Commands ended because their mod is gone or changed.
    pub ended: usize,
    /// Of those, the ones still running when the reply was sent (the wait
    /// is bounded): `mod <id>: its <what> (pid <n>)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub still_running: Vec<String>,
}
