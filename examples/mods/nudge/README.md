# nudge - an action on the selected agent

Asks the selected agent for a standup: what is done, what it is on now, what is in its way,
answered with `pondlet report`. For an agent that has gone quiet.

```sh
pondlet mod install examples/mods/nudge   # from the root of pondlet's source
pondlet mod run nudge/standup --agent developer
```

In the TUI: select an agent, press `M`, pick "Ask for a standup" (or bind a key in
`<config>/mods/keys.toml`: `[keys]` `N = "nudge/standup"`). It prints what `pondlet send`
prints: `message #N is in developer's inbox, waiting to be typed`. The agent sees it under the
header `[from mod:nudge]`.

**Permission: `send`** - one message into the agent's inbox, as you would send it: the delivery
rule still types it in only when the agent is idle. It declares the `agent` context only, so
it runs for an agent and never for a whole team or with no team.

**The workspace rule:** it acts on the team of the agent it is run for and no other; a request
naming another team's folder is refused, whatever its permissions.

**Needs:** nothing but `pondlet`. `nudge.cmd` (cmd.exe) runs on Windows, `nudge.sh` (POSIX sh)
elsewhere.

Checked on: Windows 11, both halves - the `.cmd` by `tests/examples.rs`, the `.sh` by its
`the_sh_halves_run_where_sh_exists` with Git for Windows' `sh`. On Linux and macOS
the `.sh` runs as the mod's own command in the same tests, in CI; not run by hand there.
