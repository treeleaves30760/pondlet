# on-blocked - an event hook

When an agent is blocked, its question goes on the team's board as a checkbox for you:

```
- [ ] reviewer is blocked: which database should the migration target?
```

Event hooks are **off at install**; turn this one on:

```sh
pondlet mod install examples/mods/on-blocked   # from the root of pondlet's source
pondlet mod events on-blocked on     # and `off` again
```

While it is off the daemon runs nothing for it. While it is on, each `agent.blocked` runs it
once, queued after the change is pushed, never delaying it.

**Permissions: `read` and `board:write`** - one line appended to the board of the team the
event came from (`board:write`), holding the blocked agent's question: an event hands a mod
what an agent wrote only when it holds `read`. It cannot send or touch an agent. The agent's
name comes from the event (`PONDLET_EVENT_JSON`), its question from the context
(`PONDLET_CONTEXT_JSON`), both through `pondlet mod context`, which keeps the question one
argument whatever it holds.

**Needs:** nothing but `pondlet`. `on-blocked.cmd` (cmd.exe) runs on Windows,
`on-blocked.sh` (POSIX sh) elsewhere.

Checked on: Windows 11, both halves - the `.cmd` by `tests/examples.rs`, the `.sh` by its
`the_sh_halves_run_where_sh_exists` with Git for Windows' `sh`. On Linux and macOS
the `.sh` runs as the mod's own command in the same tests, in CI; not run by hand there.
