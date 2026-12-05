# Graduating 'pair' to KohakuTerrarium

Written by `pondlet graduate --to kt` from the team file `pondlet.toml`. Nothing was installed or run.

## What was lost or changed

- lost: agent 'writer': runs 'claude'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- changed: agent 'writer': the model hint 'anthropic/claude-sonnet-4-5' is written as model 'claude-sonnet-4-5' and provider 'anthropic'; KohakuTerrarium looks it up among your LLM profiles (kt model list) and uses it for real
- lost: agent 'editor': runs 'codex'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
- changed: agent 'editor': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
- changed: 1 wire(s) become output_wiring, which fires at the end of every turn, empty or not; pondlet fires a wire only when there is something to carry
- lost: the team has no root: 'pondlet report' went to an agent's parent or to the user, and KohakuTerrarium has neither; creatures can only talk on channels and wires
- changed: the team file is kept under pondlet/ for reference; KohakuTerrarium does not read it

## Files

- `kohaku.yaml`
- `terrariums/pair/terrarium.yaml`
- `creatures/writer/config.yaml`
- `creatures/writer/system.md`
- `creatures/editor/config.yaml`
- `creatures/editor/system.md`
- `pondlet/pondlet.toml`

## Next

From the folder that holds `pair/`:

```sh
kt install ./pair
kt run @pair/terrariums/pair
```
