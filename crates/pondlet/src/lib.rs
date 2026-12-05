//! The `pondlet` command and the `serve` daemon, as a library so the tests
//! and benchmarks can drive the protocol in-process.
//!
//! - [`protocol`] defines every frame on the wire; [`endpoint`] carries
//!   them (a named pipe or a Unix socket, owner-only); [`client`] is the
//!   client side; [`daemon`] is `serve`.
//! - [`cli`] is the command line, [`app`] runs it, [`serve`] holds the
//!   daemon's lifecycle commands, [`attach`] and [`term`] the attached
//!   terminal, [`topology`] the commands of the topology runtime (agents,
//!   reports, `wait`, `peek`, runs), [`output`] the printing rules.

pub mod app;
pub mod attach;
pub mod cli;
pub mod client;
pub mod daemon;
pub mod endpoint;
pub mod files;
pub mod graduate;
/// *(step 9)* Hook state sources, installed per run.
pub mod hooks;
/// *(step 9)* Choosing a launcher; the alc launcher.
pub mod launchers;
pub mod layout;
pub mod localtime;
/// *(step 6, mods)* Mods: the manifest's install, the lock file, the CLI.
pub mod mods;
pub mod output;
/// *(step 7)* The page: the TUI's twin in a browser, served by the daemon.
pub mod page;
pub mod protocol;
pub mod serve;
pub mod skill;
pub mod term;
pub mod topology;
pub mod tui;
pub mod util;
