---
description: "How to use pondlet, which runs the coding-agent CLIs you already use (Claude Code, Codex, OpenCode and others) as a team described in a committed pondlet.toml."
---

# pondlet documentation

pondlet runs a team of the coding-agent CLIs you already use - Claude Code, Codex, OpenCode and
others - described in a committed `pondlet.toml`: a top agent, a hierarchy, channels, wires and
workflows, run by a per-user daemon, shown in a terminal UI and a browser page, extended with
layouts and mods, and able to graduate to KohakuTerrarium.

pondlet is pre-alpha and is not published anywhere; you build it from source.

## By what you want to do

| I want to | Read |
|---|---|
| go from nothing to a running team | [getting-started.md](getting-started.md) |
| know what a word means (inbox, wire, run, privileged, …) | [concepts.md](concepts.md) |
| write or fix a team file | [team-file.md](team-file.md) |
| look up a command or a flag | [cli.md](cli.md) |
| have an agent CLI lead the team, or let pondlet's conductor do it | [top-agent.md](top-agent.md) |
| use the terminal UI, and know what every key does | [tui.md](tui.md) |
| use the browser page, and know what it exposes | [page.md](page.md) |
| arrange the screens my way | [layouts.md](layouts.md) |
| add an action, an event hook or a panel of my own | [mods.md](mods.md) |
| understand why an agent shows `working`, `done` or `blocked` | [state-sources.md](state-sources.md) |
| move a team to KohakuTerrarium | [graduate.md](graduate.md) |
| know what is protected from what | [security.md](security.md) |
| find out why something does not move | [troubleshooting.md](troubleshooting.md) |
| speak to the daemon from my own program | [ipc.md](ipc.md) |
| start from an example team | [getting-started.md](getting-started.md#start-from-an-example-team), [examples/teams/](../examples/teams) |
| use a ready-made layout | [layouts.md](layouts.md#templates), [layouts/](../layouts/README.md) |
| start a mod from a working one | [mods.md](mods.md#example-mods), [examples/mods/](../examples/mods) |

## About the examples

Every command line in these pages is parsed by a test against the real command line, every team
file, layout and mod manifest marked as one is validated by the code, and every key the code
accepts is in its reference table (`crates/pondlet/tests/docs.rs`).

The outputs shown were captured from real runs on Windows, against a throwaway config directory,
with stand-in programs in place of real agent CLIs: pondlet's documentation, like its tests,
never starts a real agent (it would spend its quota). The stand-ins announce their state with
OSC 7501, so their state source reads `osc`, and status lines name `powershell` as their program.
The folder the examples ran in is shown as `C:\src`, and the config directory as
`C:\src\config`; everything else is as printed.
