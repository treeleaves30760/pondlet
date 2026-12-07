//! The core of the tool: the data model, the team file, the workspace store,
//! the hierarchy rule, mail and the delivery rule, the run model, the agent state machine, the event
//! bus, the status board, and the three
//! traits every launcher, terminal backend and state source implements.
//!
//! This crate spawns no process, opens no socket, runs no async runtime and
//! knows no terminal. Those live behind [`Backend`] and [`Launcher`] in other
//! crates, so everything here builds and is tested with none of them.
//!
//! # The name
//!
//! The tool's name appears in this crate exactly once, in [`APP`]. Everything
//! that carries it - the team file's name, the environment variable prefix,
//! the config directory - is derived from that constant, so a rename is a
//! change to [`APP`] and to the crate and binary names, and nothing else.

pub mod backend;
pub mod board;
pub mod bus;
pub mod delivery;
pub mod event_log;
pub mod file_lock;
pub mod fs_util;
pub mod graduate;
pub mod launcher;
pub mod mail;
/// *(step 6, mods)* A mod's manifest and the permission vocabulary.
pub mod mods;
pub mod paths;
pub mod run;
pub mod scope;
pub mod source;
pub mod state;
pub mod store;
pub mod team;

pub use backend::{
    Backend, BackendError, BackendEvent, ByteSender, ByteStream, Capabilities, Change, EventStream,
    ExitStatus, JournalChunk, RecvError, Size, Snapshot, TerminalId, TerminalInfo, TerminalSpec,
    byte_channel, byte_channel_resizes,
};
pub use launcher::{Launch, LaunchError, Launcher, RawLauncher};
pub use run::{LoopTrip, Refused, RunOutcome, RunRecord};
pub use scope::{Action, ModGrant, Refusal, Scope, Topology, WorkspaceAim, may, workspace_rule};
pub use source::{ObservationSink, SourceError, StateSource};
pub use state::{
    AgentState, AgentStates, Observation, Source, StateCell, StateView, Turn, TurnInfo,
};
pub use store::{Workspace, WorkspaceStore};
pub use team::{
    AgentSpec, Channel, Deliver, Finding, Loaded, Team, TeamErrors, Wire, WireTarget, Workflow,
};

/// The tool's name. The one place it is written; see the crate docs.
pub const APP: &str = "pondlet";

/// The team file's name: `<APP>.toml`.
pub fn team_file_name() -> String {
    format!("{APP}.toml")
}

/// An environment variable in the tool's namespace: `<APP>_<suffix>`, upper
/// case. `env_var("CONFIG_DIR")` is the config directory override.
pub fn env_var(suffix: &str) -> String {
    format!("{}_{}", APP.to_ascii_uppercase(), suffix)
}

/// Milliseconds since the unix epoch; 0 if the clock is before it.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

/// Seconds since the unix epoch; 0 if the clock is before it.
pub fn now_secs() -> u64 {
    now_ms() / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_names_follow_the_constant() {
        assert_eq!(team_file_name(), format!("{APP}.toml"));
        assert_eq!(
            env_var("CONFIG_DIR"),
            format!("{}_CONFIG_DIR", APP.to_uppercase())
        );
    }
}
