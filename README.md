# pondlet

The small terrarium for the coding agents you already have: a committed team file
(`pondlet.toml`) describing a team of agent CLIs — Claude Code, Codex, OpenCode, … — with a top
agent, a hierarchy, channels, wires and workflows, plus a board that shows who needs you.
A team written for pondlet is meant to graduate to KohakuTerrarium later.

- **Website:** <https://pondlet.treeleaves30760.com>
- **Documentation:** <https://treeleaves30760.github.io/pondlet/> (the pages in [`docs/`](docs/README.md))

The design is in [`docs/design/2026-12-04-pondlet-design.md`](docs/design/2026-12-04-pondlet-design.md);
what comes next is in [`ROADMAP.md`](ROADMAP.md).

## Status: pre-alpha, unpublished

pondlet is not published anywhere: build it from source. Not built yet: the pairmux terminal
backend. The per-run hooks for Claude Code, Codex, Gemini CLI, Qwen Code and Droid have been
checked only against stub programs that follow each CLI's documentation, not against the real
CLIs. The TUI has been driven by tests, not yet by a person in a real terminal. The test suite
passes on Linux and macOS in CI (GitHub's runners), but nobody has operated pondlet by hand on
either yet.

## In 60 seconds

```console
$ cargo install --path crates/pondlet
$ pondlet init
$ pondlet check
$ pondlet up
$ pondlet send lead "fix the failing test in parser.rs"
$ pondlet tui
$ pondlet down
```

`init` writes a team of two agents (`claude` leading, `codex` working); edit their `run` lines
to the CLIs you have. [docs/getting-started.md](docs/getting-started.md) walks through it with a
workflow, step by step.

## Documentation

| | |
|---|---|
| [Getting started](docs/getting-started.md) | build, write a team, start it, look at it, send a message, run a workflow, stop it |
| [Concepts](docs/concepts.md) | every word: team, top agent, hierarchy, inbox and the delivery rule, reports, channels, wires, runs, the board, states, scopes |
| [The team file](docs/team-file.md) | every table and key of `pondlet.toml`, and what `check` reports |
| [Commands](docs/cli.md) | every command and flag, with an example |
| [The top agent](docs/top-agent.md) | the skill for any agentic tool, and the built-in conductor |
| [The TUI](docs/tui.md) and [the page](docs/page.md) | what is on screen, every key, how the page signs you in |
| [Layouts](docs/layouts.md) and [mods](docs/mods.md) | arranging the screens; actions, event hooks and panels of your own |
| [State sources](docs/state-sources.md) | hooks, OSC 7501 and the activity guess |
| [Graduating](docs/graduate.md) | `graduate --to kt`: what maps, what is lost |
| [Security](docs/security.md) and [troubleshooting](docs/troubleshooting.md) | the trust boundaries; what the errors mean |
| [The protocol](docs/ipc.md) | the daemon's IPC protocol |

To start from something that works: [`examples/teams/`](examples/teams) has four example teams
(`pondlet init --list`, `pondlet init --template <name>`), [`examples/mods/`](examples/mods)
four small mods, and [`layouts/`](layouts) four layout templates (`pondlet layout list`), each
with a README.

## Building

Rust 1.88 or newer.

```sh
cargo build --release
cargo test --all-targets --all-features
node --test crates/pondlet/web/*.test.js   # the page's pure modules; Node 18+, no packages
```

## Licence

MIT — see [LICENSE](LICENSE).
