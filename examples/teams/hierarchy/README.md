# hierarchy

A small hierarchy: a lead; an architect who is privileged over the coder and the tester below
it (it may message, add, stop and start them - nobody else's); a writer for the docs. Control
flows down, reports flow up. Two wires make the inner loop fixed: the coder's turns go to the
tester, the tester's to the architect.

```sh
pondlet init --template hierarchy
pondlet check
pondlet up
pondlet send lead "add rate limiting to the API, and document it"
pondlet tui --layout pair                    # the lead beside whoever you select
```

`max_agents = 6` caps agents added at run time (`pondlet agent add`). `run` names `claude`,
`codex` and `gemini`; change them to the agent CLIs you have.

Graduating (`pondlet graduate --to kt`) keeps the roles and the wires. Lost: the CLIs, the
architect's privilege (in KohakuTerrarium only the root is privileged), and the depth - the
coder and the tester sit directly under the root.

Checked on: Windows 11 - `pondlet check` with no finding and `graduate --to kt`, in
`tests/examples.rs`. The agent CLIs themselves were not started.
