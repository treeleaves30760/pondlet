# conductor

A team led by pondlet's built-in conductor: no agent CLI sits at the top. The daemon runs the
build workflow itself - posts the task on `#work`, counts rounds, ends the run when the tester
sends to `#green` - and, only while a run goes, asks its brain (one stateless call to
`claude -p`) what to do with a report no wire routes, or when the run stalls. A run that
needs you says "waiting on you" in the TUI and the page.

```sh
pondlet init --template conductor
pondlet check
pondlet up
pondlet run build "make the parser tests pass"
```

`run` names `codex` and `claude`, and the brain `claude -p`; change them to the CLIs you
have. Without a `brain` the conductor follows its fixed rules and asks you instead.

Graduating (`pondlet graduate --to kt`) turns the conductor into a real KohakuTerrarium root
whose prompt states the same loop. Lost: the brain and its timeout (the root is its own
brain), the two CLIs, and what ends a run at `#green`.

Checked on: Windows 11 - `pondlet check` with no finding and `graduate --to kt`, in
`tests/examples.rs`. The agent CLIs and the brain were not started.
