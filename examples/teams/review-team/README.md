# review-team

The design's review team: a lead who turns what you ask into tasks, a developer and a reviewer
who talk over channels (`#tasks`, `#review`, `#feedback`, `#approved`), and a workflow that
runs one task through them until the reviewer approves it.

```sh
pondlet init --template review-team
pondlet check
pondlet up
pondlet run review "fix the flaky test in parser.rs"
pondlet run status
```

The run ends when something reaches `#approved`, after 6 rounds, or after 45 minutes. `run`
names `claude`, `codex` and `gemini`; change them to the agent CLIs you have.

Graduating (`pondlet graduate --to kt`) keeps the roles, the channels, the wire and the root.
Lost: the three CLIs, and what ends a run - KohakuTerrarium does not stop when a message
reaches `#approved`; the limits become the root's `termination`.

Checked on: Windows 11 - `pondlet check` with no finding and `graduate --to kt`, in
`tests/examples.rs`. The agent CLIs themselves were not started.
