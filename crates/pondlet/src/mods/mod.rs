//! *(step 6, mods)* Mods: directories with a manifest (`pondlet_core::mods`)
//! whose commands the daemon runs with a scoped credential.
//!
//! - [`store`]: where they live, the lock file (the trust decision), the
//!   digest of their files, the user's key bindings;
//! - [`cli`]: `pondlet mod install | list | update | remove | new | run |
//!   panel | events`;
//! - [`template`]: what `mod new` writes;
//! - [`wire`]: what the mod requests answer.
//!
//! Running them is the daemon's (`daemon/mods.rs`); drawing a panel is the
//! TUI's (`tui/modpanel.rs`).

pub mod cli;
pub mod sha256;
pub mod store;
pub mod template;
pub mod text;
pub mod wire;
