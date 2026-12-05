# Graduating 'build-loop' to KohakuTerrarium

Written by `pondlet graduate --to kt` from the team file `pondlet.toml`. Nothing was installed or run.

## What was lost or changed

- renamed: agent 'conductor': the top agent is the terrarium's inline root, named 'root' in KohakuTerrarium; wires to it are written 'to: root'
- changed: agent 'conductor': the built-in conductor becomes a real KohakuTerrarium root agent whose system prompt states the same loop; in pondlet its brain 'claude' was asked one stateless question per decision, only while a run went (a report no wire routed, a stall, a message from the user); here it is an agent of its own that keeps the conversation and decides in its own turns (that is the upgrade)
- lost: agent 'conductor': the conductor's brain 'claude' is not carried: the root is its own brain
- lost: agent 'conductor': the conductor's timeout 5m is not carried: it bounds one call to the brain, and the root has no brain to call
- changed: agent 'conductor': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
- lost: agent 'coder': runs 'codex'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- changed: agent 'coder': the model hint 'openai/gpt-5.4' is written as model 'gpt-5.4' and provider 'openai'; KohakuTerrarium looks it up among your LLM profiles (kt model list) and uses it for real
- lost: agent 'tester': runs 'opencode'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- changed: agent 'tester': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
- changed: 1 wire(s) become output_wiring, which fires at the end of every turn, empty or not; pondlet fires a wire only when there is something to carry
- changed: a wire's prompt becomes the whole output_wiring template, written as '[output-wire from {source}] <prompt>' with the turn's text ({content}) after it when the wire carries content
- changed: 'pondlet report' becomes, on 'tester' (no wire of their own), output wiring to the root, so the root gets the final message of every turn and not only deliberate reports; and, for 'coder', a line in system.md asking for reports on 'report_to_root'
- lost: workflow 'build': 'work' and 'green' stay as channels, but nothing ends a KohakuTerrarium run when a message reaches 'green', and there is no 'pondlet run': send the task on 'work' yourself; the run goes on until the root stops or a termination limit is reached
- changed: workflow 'build': termination on the root: max_rounds 10 becomes max_turns 10 (the root's own turns, not deliveries); timeout 30m becomes max_duration 1800 (seconds)
- changed: the team file is kept under pondlet/ for reference; KohakuTerrarium does not read it

## Files

- `kohaku.yaml`
- `terrariums/build-loop/terrarium.yaml`
- `terrariums/build-loop/prompts/root.md`
- `creatures/coder/config.yaml`
- `creatures/coder/system.md`
- `creatures/tester/config.yaml`
- `creatures/tester/system.md`
- `pondlet/pondlet.toml`

## Next

From the folder that holds `build-loop/`:

```sh
kt install ./build-loop
kt run @build-loop/terrariums/build-loop
```
