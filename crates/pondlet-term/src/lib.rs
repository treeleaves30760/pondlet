//! Terminal backends for the agent-compose core.
//!
//! [`PtyBackend`] is the built-in [`Backend`](pondlet_core::Backend): one
//! PTY per agent, in-process, ConPTY on Windows. [`osc`] finds the OSC 7501
//! state sequences programs print; [`modes`] follows the terminal modes they
//! switch; [`screen`] interprets their output into the text a person would
//! read (`peek`); [`tree`] ends a terminal's whole process tree; on Windows,
//! `program` finds the program a terminal starts as a shell would.

pub mod modes;
pub mod osc;
#[cfg(windows)]
pub mod program;
mod pty;
pub mod screen;
pub mod tree;

pub use pty::{PtyBackend, PtyOptions};
