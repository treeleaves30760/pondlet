# digest - a panel that reads the team

The whole team in one scroll: every agent's state, mail waiting and last word (what
`pondlet ls` prints), then every report handed up, newest last (`pondlet reports`). The TUI's
boxes show one agent at a time; this is the page a person reads at a review. Shown in the
`dashboard` layout template as `digest/team`. Its tables fit the box they are shown in: pondlet
runs a panel with `COLUMNS` set to the widest box showing it, and `ls` and `reports` fit that.

```sh
pondlet mod install examples/mods/digest   # from the root of pondlet's source
pondlet mod panel digest/team
pondlet layout apply dashboard       # refreshed every 30 s while shown
```

**Permission: `read`** - `ls` and `reports` read the team. It cannot send, write the board,
start a run or touch an agent, and it reads only the team the panel is shown for (the
workspace rule).

**Needs:** nothing but `pondlet`. `digest.cmd` (cmd.exe) runs on Windows, `digest.sh`
(POSIX sh) elsewhere.

Checked on: Windows 11, both halves - the `.cmd` by `tests/examples.rs`, the `.sh` by its
`the_sh_halves_run_where_sh_exists` with Git for Windows' `sh`. On Linux and macOS
the `.sh` runs as the mod's own command in the same tests, in CI; not run by hand there.
