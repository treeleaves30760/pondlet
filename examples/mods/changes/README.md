# changes - a panel with no permission

`git status` of the team's folder, beside the agents that are changing it. Shown in the
`dashboard` layout template as `changes/files`.

```sh
pondlet mod install examples/mods/changes   # from the root of pondlet's source
pondlet mod panel changes/files      # once, in the terminal
pondlet layout apply dashboard       # or in a layout, refreshed every 15 s while shown
```

It prints `<team>: git status in <folder>`, then `git status --short --branch`, and
`nothing changed since the last commit` when nothing has. When git is missing it says
`git is not installed or not on PATH`; outside a repository, `not a git repository`.

**Permissions: none.** It never talks to the daemon: `pondlet mod context` reads the folder
from what the panel was run for (`PONDLET_CONTEXT_JSON`), and `mod context --run` hands it to
git as one argument. A request to the daemon from it would be refused.

**Needs:** `git` on the daemon's PATH (optional, as above). `changes.cmd` (cmd.exe) runs on
Windows, `changes.sh` (POSIX sh) elsewhere.

Checked on: Windows 11, both halves - the `.cmd` by `tests/examples.rs`, the `.sh` by its
`the_sh_halves_run_where_sh_exists` with Git for Windows' `sh`. On Linux and macOS
the `.sh` runs as the mod's own command in the same tests, in CI; not run by hand there.
