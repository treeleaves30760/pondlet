# dev-and-reviewer

The smallest team that is more than one agent: a developer and a reviewer, no lead. You give
the developer a task; a wire hands every turn it finishes to the reviewer; the reviewer's
verdict, `pondlet report`, comes to you (a team without a root reports to its user).

```sh
pondlet init --template dev-and-reviewer     # or copy pondlet.toml into your project
pondlet check
pondlet up
pondlet send developer "add a --json flag to the export command, with tests"
pondlet tui --layout wall                    # the developer's and the reviewer's terminals
```

`run` names `claude` and `codex`; change them to the agent CLIs you have. (The `pair` layout
template is for a team with a lead: here, with no root, its first box says the team has no top
agent.)

Graduating (`pondlet graduate --to kt`) keeps the roles and the wire. Lost: both CLIs (a
KohakuTerrarium creature has only its role), and `pondlet report` (with no root there is no
one to report to); the wire fires on every turn.

Checked on: Windows 11 - `pondlet check` with no finding and `graduate --to kt`, in
`tests/examples.rs`. The agent CLIs themselves were not started.
