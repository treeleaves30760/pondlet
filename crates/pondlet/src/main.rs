//! The `pondlet` binary. Everything is in the library; see `lib.rs`.
//!
//! `--version` and `--help` are answered by the argument parser alone: no
//! file is read, no daemon contacted, nothing spawned.

use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;

fn main() -> ExitCode {
    let started = Instant::now();
    // An agent CLI's hook: answered before the argument parser, which would
    // exit 2 on a word it does not expect - and exit 2 blocks a turn in
    // Claude Code. `pondlet hook` always exits 0.
    let mut args = std::env::args_os();
    if args.nth(1).is_some_and(|first| first == "hook") {
        let rest: Vec<String> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
        return pondlet::hooks::client::run(&rest);
    }
    // Bare `pondlet` at a person's terminal opens the TUI (design 6.5);
    // anywhere else - a pipe, an agent's own terminal - it prints the help.
    let cli = if pondlet::tui::bare_opens_tui() {
        pondlet::cli::Cli::parse_from(["pondlet", "tui"])
    } else {
        pondlet::cli::Cli::parse()
    };
    pondlet::app::run(cli, started)
}
