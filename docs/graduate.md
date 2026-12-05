# Graduating to KohakuTerrarium

pondlet takes the composition half of KohakuTerrarium - a root, members, channels, wiring - and
uses finished agent CLIs as the members. KohakuTerrarium builds its members on its own agent loop.
`pondlet graduate --to kt` writes your team as a KohakuTerrarium package, so a team that outgrows
pondlet can move across. KohakuTerrarium need not be installed, and nothing is installed or run.

## Running it

```console
$ pondlet graduate --to kt
graduated 'review-team' as a KohakuTerrarium package in C:\src\review-team\graduate\kt\review-team

wrote (11):
  kohaku.yaml
  terrariums/review-team/terrarium.yaml
  terrariums/review-team/prompts/root.md
  creatures/developer/config.yaml
  creatures/developer/system.md
  creatures/reviewer/config.yaml
  creatures/reviewer/system.md
  pondlet/pondlet.toml
  pondlet/board.md
  pondlet/runs/run-c3kh1z86.jsonl
  GRADUATION.md

lost or changed (11, also in GRADUATION.md):
  renamed: agent 'lead': the top agent is the terrarium's inline root, named 'root' in KohakuTerrarium; wires to it are written 'to: root'
  lost: agent 'lead': runs 'powershell'; that CLI, its own tools, skills and login do not carry over, only its role does - the creature has KohakuTerrarium's channel tools and nothing else until its config gets a base_config such as @kt-biome/creatures/swe
  changed: agent 'lead': the team file names no model, so none is written: KohakuTerrarium uses its default model (kt model default)
  …
  changed: 'pondlet report' becomes, on 'developer', 'reviewer' (no wire of their own), output wiring to the root, so the root gets the final message of every turn and not only deliberate reports; and, for all of them, a line in system.md asking for reports on 'report_to_root'
  lost: workflow 'review': 'tasks' and 'approved' stay as channels, but nothing ends a KohakuTerrarium run when a message reaches 'approved', and there is no 'pondlet run': send the task on 'tasks' yourself; the run goes on until the root stops or a termination limit is reached
  changed: workflow 'review': termination on the root: max_rounds 6 becomes max_turns 6 (the root's own turns, not deliveries); timeout 45m becomes max_duration 2700 (seconds)
  changed: the team file, the board and run logs are kept under pondlet/ for reference; KohakuTerrarium does not read them

next (from C:\src\review-team\graduate\kt):
  kt install ./review-team
  kt run @review-team/terrariums/review-team
```

(The team was the stand-in team of [getting-started.md](getting-started.md), whose agents ran
`powershell`; four similar lines for the other agents are left out above.)

- The team file must pass `pondlet check`.
- `--out` defaults to `graduate/kt/<team>` in the workspace and must stay inside it.
- A folder that is not empty is refused unless `--force`, which writes over files of the same
  name and deletes nothing.
- `<team>` is the workspace's name made a plain name (lower-case `a-z0-9_-`); a change is noted.

`GRADUATION.md` in the package repeats the list of what was lost or changed and the commands to
run next.

## The mapping

| pondlet | KohakuTerrarium | Fit |
|---|---|---|
| the workspace | `kohaku.yaml` and `terrariums/<team>/terrarium.yaml` | clean; `max_agents` becomes `max_creatures` |
| the top agent (`root`) | the terrarium's inline `root:`, named `root`; its prompt in `terrariums/<team>/prompts/root.md` | renamed. Its `listen` and `can_send` are not written: KohakuTerrarium's root listens on every channel |
| an agent | `creatures/<agent>/config.yaml` and `system.md` (the role), referenced from the terrarium with a relative `base_config` | **lossy**: the agent CLI, its tools, skills and login do not carry over; the role does |
| `model = "p/m"` | `model: m`, `provider: p` | clean; without it, KohakuTerrarium's default model, noted |
| `launcher`, `launch`, `hooks` | - | lost, noted: there is no CLI to launch and no hook to install |
| `parent` below the root | - | **lossy**: KohakuTerrarium has one root; every agent is flattened under it, noted |
| `privileged` below the root | - | dropped (KohakuTerrarium ignores it on a member), noted |
| `cwd` | - | not carried, noted |
| `[[channel]]`, `listen`, `can_send` | `channels:` and each creature's `channels {listen, can_send}` | clean - both broadcast. A channel named like an agent (or `report_to_root` in a team with a root) is renamed `<name>-channel` everywhere, noted |
| `[[wire]]` | `output_wiring: [{to, with_content, prompt}]` on the `from` creature | clean, with one difference noted: KohakuTerrarium fires on every turn, empty or not. A `prompt` is written into KohakuTerrarium's template as `[output-wire from {source}] <prompt>` |
| `pondlet report` | `output_wiring` to the root on every creature without a wire of its own, and a line in each `system.md` naming `report_to_root` | near, noted. A team without a root has no target for reports: nothing is written, noted |
| `[[workflow]]` | `termination` on the root: `max_rounds` → `max_turns`, `timeout` → `max_duration` (seconds) | **lossy**: nothing ends a KohakuTerrarium run when a channel is reached, and there is no `pondlet run`. Only the first workflow with limits is carried; a team without a root carries none |
| `[[agent.mcp]]` | `mcp_servers[]` | clean; `transport = "http"` is written `streamable_http` (KohakuTerrarium reads `http` as SSE), noted |
| the built-in top agent | a `root:` whose prompt describes the loop the conductor followed | **lossy**, and the upgrade: KohakuTerrarium's root is a real agent. Its `brain` and `timeout` are not carried, noted |
| the board, run logs, the team file | files under `pondlet/` in the package | kept for reference; KohakuTerrarium does not read them |
| layouts, mods | - | not carried; each mod installed for the workspace is noted |

A role holding `{{`, `{%` or `{#` is wrapped in `{% raw %}`, since KohakuTerrarium renders system
prompts as templates; noted.

## What you add afterwards

1. **Tools for each creature.** A graduated creature has only KohakuTerrarium's channel tools.
   Give its `config.yaml` a `base_config` such as `@kt-biome/creatures/swe` for a coding agent.
2. **A model**, where the team file named none: the creature uses KohakuTerrarium's default
   (`kt model default`) until you set one.
3. **How a run ends**, if a workflow ended on a channel: KohakuTerrarium stops on the root's
   termination limits only, so have the root stop when the work is done.
4. Then, from the folder holding the package:

```console
$ kt install ./review-team
$ kt run @review-team/terrariums/review-team
```

These last two were not run here: they would install into your KohakuTerrarium and call a model.
The packages `graduate` writes are pinned by golden-file tests against KohakuTerrarium's loader,
and the installed loader (2.2.0) accepted them; running a graduated team has not been tried.
