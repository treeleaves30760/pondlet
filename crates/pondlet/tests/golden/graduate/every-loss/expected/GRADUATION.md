# Graduating 'Every Loss: 審查' to KohakuTerrarium

Written by `pondlet graduate --to kt` from the team file `pondlet.toml`. Nothing was installed or run.

## What was lost or changed

- renamed: the workspace name 'Every Loss: 審查' is written 'every-loss' as the package and terrarium name
- renamed: agent 'top': the top agent is the terrarium's inline root, named 'root' in KohakuTerrarium; wires to it are written 'to: root'
- lost: agent 'top': runs 'claude'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- changed: agent 'top': its listen and can_send are not written: KohakuTerrarium's root listens on every channel and sends with its privileged group tools
- changed: agent 'top': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
- lost: agent 'mid': runs 'codex'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- lost: agent 'mid': hooks = 'none' is not carried: there is no agent CLI to install hooks into - a creature's turns are KohakuTerrarium's own, and its output wiring fires at the end of each of them
- lost: agent 'mid': cwd 'services/api' is not carried: every creature works in the folder kt run is started from
- lost: agent 'mid': privileged = true is dropped: in KohakuTerrarium only the root is privileged (a recipe member's privileged key is not read)
- changed: agent 'mid': its role holds '{{', '{%' or '{#', which KohakuTerrarium renders as a Jinja template; it is wrapped in {% raw %} so it reads as written
- changed: agent 'mid': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
- lost: agent 'leaf': is started by the 'some-launcher' launcher; the agent CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- lost: agent 'leaf': parent 'mid' is not carried: KohakuTerrarium has one root and no deeper hierarchy, so it sits directly under the root
- changed: agent 'leaf': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
- renamed: agent 'leaf': MCP server 'search': transport 'http' is written 'streamable_http' (KohakuTerrarium reads 'http' as SSE)
- lost: agent 'loner': runs 'opencode'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- changed: agent 'loner': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
- renamed: channel 'leaf': written as 'leaf-channel' everywhere: KohakuTerrarium gives the creature 'leaf' a direct channel of that name
- renamed: channel 'report_to_root': written as 'report_to_root-channel' everywhere: KohakuTerrarium makes its own 'report_to_root' channel for the root
- changed: 2 wire(s) become output_wiring, which fires at the end of every turn, empty or not; pondlet fires a wire only when there is something to carry
- changed: a wire's prompt becomes the whole output_wiring template, written as '[output-wire from {source}] <prompt>' with the turn's text ({content}) after it when the wire carries content
- changed: 'pondlet report' becomes, on 'loner' (no wire of their own), output wiring to the root, so the root gets the final message of every turn and not only deliberate reports; and, for 'mid', 'leaf', a line in system.md asking for reports on 'report_to_root'
- lost: workflow 'fix': 'leaf-channel' and 'yes' stay as channels, but nothing ends a KohakuTerrarium run when a message reaches 'yes', and there is no 'pondlet run': send the task on 'leaf-channel' yourself; the run goes on until the root stops or a termination limit is reached
- changed: workflow 'fix': termination on the root: max_rounds 6 becomes max_turns 6 (the root's own turns, not deliveries); timeout 1h30m becomes max_duration 5400 (seconds)
- lost: workflow 'triage': '123' and 'yes' stay as channels, but nothing ends a KohakuTerrarium run when a message reaches 'yes', and there is no 'pondlet run': send the task on '123' yourself; the run goes on until the root stops or a termination limit is reached
- lost: workflow 'triage': its limits (timeout 500ms) are not carried: the root has one termination block, taken from the first workflow with limits
- changed: creatures/leaf/config.yaml: holds '${...}', which KohakuTerrarium replaces with an environment variable when it loads the config
- changed: the team file is kept under pondlet/ for reference; KohakuTerrarium does not read it

## Files

- `kohaku.yaml`
- `terrariums/every-loss/terrarium.yaml`
- `terrariums/every-loss/prompts/root.md`
- `creatures/mid/config.yaml`
- `creatures/mid/system.md`
- `creatures/leaf/config.yaml`
- `creatures/leaf/system.md`
- `creatures/loner/config.yaml`
- `creatures/loner/system.md`
- `pondlet/pondlet.toml`

## Next

From the folder that holds `every-loss/`:

```sh
kt install ./every-loss
kt run @every-loss/terrariums/every-loss
```
