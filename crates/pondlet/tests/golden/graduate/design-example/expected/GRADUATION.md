# Graduating 'review-team' to KohakuTerrarium

Written by `pondlet graduate --to kt` from the team file `pondlet.toml`. Nothing was installed or run.

## What was lost or changed

- renamed: agent 'lead': the top agent is the terrarium's inline root, named 'root' in KohakuTerrarium; wires to it are written 'to: root'
- lost: agent 'lead': runs 'claude'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- changed: agent 'lead': the model hint 'anthropic/claude-opus-5-5' is written as model 'claude-opus-5-5' and provider 'anthropic'; KohakuTerrarium looks it up among your LLM profiles (kt model list) and uses it for real
- lost: agent 'developer': is started by the 'alc' launcher; the agent CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- changed: agent 'developer': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
- lost: agent 'reviewer': runs 'codex'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- changed: agent 'reviewer': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
- changed: 1 wire(s) become output_wiring, which fires at the end of every turn, empty or not; pondlet fires a wire only when there is something to carry
- changed: a wire's prompt becomes the whole output_wiring template, written as '[output-wire from {source}] <prompt>' with the turn's text ({content}) after it when the wire carries content
- changed: 'pondlet report' becomes, on 'reviewer' (no wire of their own), output wiring to the root, so the root gets the final message of every turn and not only deliberate reports; and, for 'developer', a line in system.md asking for reports on 'report_to_root'
- lost: workflow 'review': 'tasks' and 'approved' stay as channels, but nothing ends a KohakuTerrarium run when a message reaches 'approved', and there is no 'pondlet run': send the task on 'tasks' yourself; the run goes on until the root stops or a termination limit is reached
- changed: workflow 'review': termination on the root: max_rounds 6 becomes max_turns 6 (the root's own turns, not deliveries); timeout 45m becomes max_duration 2700 (seconds)
- changed: the team file is kept under pondlet/ for reference; KohakuTerrarium does not read it

## Files

- `kohaku.yaml`
- `terrariums/review-team/terrarium.yaml`
- `terrariums/review-team/prompts/root.md`
- `creatures/developer/config.yaml`
- `creatures/developer/system.md`
- `creatures/reviewer/config.yaml`
- `creatures/reviewer/system.md`
- `pondlet/pondlet.toml`

## Next

From the folder that holds `review-team/`:

```sh
kt install ./review-team
kt run @review-team/terrariums/review-team
```
