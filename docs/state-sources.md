---
description: "Who says a pondlet agent is blocked, working, done or idle: the agent CLI's hooks, its reports, OSC 7501 in its output, or the activity guess."
---

# Where an agent's state comes from

pondlet shows each agent as `blocked`, `working`, `done`, `idle` or `unknown`
([concepts.md](concepts.md#agent-states)), and the [delivery rule](concepts.md#inbox-messages-and-the-delivery-rule)
types a message only when the agent itself has said it is free. This page says who says so.

## The five sources

Strongest first:

| Source | Who speaks | How |
|---|---|---|
| `hook` | the agent CLI's own hooks, which pondlet installs for each run | the CLI runs `pondlet hook <tool> <event>` at each transition |
| `report` | the agent, on purpose | `pondlet report` sets `done`, `report --blocked` sets `blocked` |
| `osc` | the program, in its own output | an OSC 7501 sequence ([below](#osc-7501)) |
| `backend` | the terminal backend | the built-in terminal backend produces none |
| `activity` | nobody: a guess | `working` while the terminal printed something in the last 3 seconds, `idle` after that, `unknown` before the first output |

`hook`, `report` and `osc` are **authoritative**. Once one of them has spoken for an agent,
`activity` is never consulted for it again: an agent that said `blocked` and is redrawing its
prompt is still blocked. Among the authoritative sources the latest word wins, except:

- **A `blocked` the agent stated itself holds** - through `report --blocked` or OSC 7501 -
  until you answer it by typing into the agent (`attach`, `send --raw`, a terminal on the page)
  or the agent says something else through a source at least as strong. Mail is not typed into
  a `blocked` agent, so a held `blocked` needs you.
- **A `blocked` from a hook** (a permission prompt) lasts until the next hook event. pondlet does
  not hook "tool finished" events (one process per tool call), so the agent shows `blocked`
  until its turn's next hook, even after you answered.
- **`done` becomes `idle`** once a person has seen the agent.

`pondlet ls` shows the source and its age (`osc 2s`); `pondlet status <agent>` and the TUI's
terminal panel say it too (`state from hook`).

For typed delivery only what a hook or OSC 7501 last said counts, never a report (a report is run
in the middle of a turn). An agent with neither gets typed messages only with
`deliver = "unconfirmed"`, judged by its terminal being quiet for the whole activity window; the
echo of the text typed into it is not taken for it turning busy before Enter.

## Hooks

When the daemon starts an agent CLI it knows, it hands **that one run** a hook configuration
through the CLI's own per-run door: a flag naming a file the daemon wrote in its own config
directory (`<config>/workspaces/<id>/hooks/<agent>/`), a `-c` override, or an environment variable
naming such a file. It never writes into a settings file of yours, global or per project. The
file is rewritten at each start.

**These doors have been checked only against stub programs that follow each CLI's
documentation, not against the real CLIs.** No real agent CLI has been run with pondlet's hooks
yet.

Which tool an agent is comes from its program's file name (`claude`, `codex.cmd` → `codex`), or
for the alc launcher from `launch.agent`. `hooks = "<tool>"` in the team file names it when the
program is called something else; `hooks = "none"` turns hooks off for the agent.

<!-- keys: hook-tools -->
| `hooks =` | Events → state | Per-run door | Turn's final message for wires | Through alc |
|---|---|---|---|---|
| `claude` | `SessionStart` → idle (not after a compaction); `UserPromptSubmit` → working; `Stop` → done; `StopFailure` → done, with the error; `Notification` (`permission_prompt`, `elicitation_dialog`) → blocked | `--settings <file>`; your own `--settings` (inline JSON or a file) is read and merged, pondlet's hooks after yours, never written. Not installed with `--bare` | yes | yes |
| `codex` | `notify` `agent-turn-complete` → done; the same `turn-id` again is heard and not applied; the turn Codex 0.174.0 takes to name a new thread, which runs `notify` too with the message `{"title":"…"}`, is ignored (it is not the agent's turn) | `-c notify=[…]`; nothing is installed when you set your own `notify` (in the arguments or in `$CODEX_HOME/config.toml`, which is read, never written) | yes | yes |
| `gemini` | `SessionStart` → idle; `BeforeAgent` → working; `AfterAgent` → done; `Notification` (`ToolPermission`) → blocked | `GEMINI_CLI_SYSTEM_SETTINGS_PATH` names a copy of your system settings file plus the hooks; `GEMINI_CLI_SYSTEM_DEFAULTS_PATH` is pinned to the real defaults | yes | alc does not launch it |
| `qwen` | as `claude` | `QWEN_CODE_SYSTEM_SETTINGS_PATH`, as Gemini CLI's. Not installed with `--safe-mode` or `--bare` | yes | yes |
| `droid` | `SessionStart` → idle; `UserPromptSubmit` → working; `Stop` → done; `Notification` → blocked | `--settings <file>`, merged as for Claude Code | no: its wires carry its report | alc does not launch it |
| `opencode` | - | none used: OpenCode has no command hooks, only JavaScript plugins | - | - |
| `goose` | - | none: its hooks come only from plugin folders in your home and project | - | - |
| `copilot` | - | none: whether it loads hooks from `--plugin-dir` is not documented | - | - |
| `amp` | - | none: TypeScript plugins only | - | - |
| `cursor` | - | none documented (programs `cursor-agent`, `grok`) | - | - |
| `antigravity` | - | none documented (programs `agy`, `antigravity`) | - | - |
| `kiro` | - | none: hooks come from an agent profile in your folders | - | - |

A tool with no door gets no hook source rather than an edit to your settings. Its agent keeps the
other sources: OSC 7501 if it prints it, else `deliver = "unconfirmed"`.

Codex says when a turn ends but never when one starts, so a delivery to Codex is confirmed when
the turn it started ends within the 5-second confirmation window, else it stays `unconfirmed`;
its first message waits for its first turn end unless it has `deliver = "unconfirmed"`. After
30 s of that, `ls` and `status` say `needs you: the agent has not said it is ready; it may be
showing a question: pondlet attach <agent>` (with the same advice about `deliver`). The same
notice appears for any agent whose hooks are installed and have said nothing for 30 s.

pondlet starts Codex with `-c check_for_update_on_startup=false` whenever it knows the agent
runs Codex (its program, the alc launcher's `agent`, or `hooks = "codex"`), with any `hooks`
setting, `none` included: otherwise Codex can open on "Update available … › 1. Update now (runs
npm install -g @openai/codex)", a prompt that takes the first Enter. Codex's own words for the
key: "When `true`, checks for Codex updates on startup and surfaces update prompts … Defaults to
`true`" (its source, `codex-rs/core/src/config/mod.rs`). Your own `-c
check_for_update_on_startup=…` in `run` is kept. It lasts for the run; `config.toml` is not
written. `pondlet check` lists it as a note. For Claude Code, Gemini CLI, Qwen Code and Droid
pondlet adds nothing: no per-run switch for a start-up prompt is documented that it could cite
(Gemini CLI's `general.enableAutoUpdateNotification` is a settings key, and whether its
notification takes keys is not documented). Whatever a tool shows, pondlet presses Enter only
once the agent's screen shows the typed text ([concepts.md](concepts.md#inbox-messages-and-the-delivery-rule)).

Gemini CLI, unconfirmed: that empty output from a hook is neutral (pondlet prints `{}` for it),
where its system files are, that hooks run only in a trusted folder, and whether its environment
redaction removes `PONDLET_TOKEN` (which would leave the hooks unheard).

What happened is in `pondlet status <agent>`'s `hooks` line: the tool, installed or not and why,
the launcher it went through, and the last event heard. For example, for a program pondlet does
not know:

```text
  hooks     not installed: pondlet has no hooks for 'powershell'; it has hooks for claude, codex, gemini, qwen, droid only: set hooks = "<tool>" if the program is one of those under another name
```

### What hooks change

Once an agent's hooks have been heard from in its current run, its [wires](concepts.md#wires)
fire once per turn, at the turn's end, carrying the turn's final message; its reports only go up.
The final message is cleaned of control characters and cut at 64 KiB. A turn's end also confirms
a message delivered to the agent, as a report does.

### `pondlet hook`

What an agent CLI's hook runs: `pondlet hook <tool> <event> [payload]`. It reads the tool's
payload (stdin, or for Codex the last argument), sends one request with the agent's own
`PONDLET_TOKEN`, and exits. It is never in the way of a turn:

- it always exits 0 and prints nothing but the tool's neutral answer (`{}` for Gemini CLI);
- it gives up after 2 seconds (`PONDLET_HOOK_TIMEOUT_MS`, 100 to 30000) when the daemon is gone,
  slow or stuck, and never starts one;
- it writes no file.

A hook sets only its own agent's state: the credential names the agent, and you (with no
credential) cannot send one.

Hooks are ordered by when they **started**, not when they arrive. Each one is a process of its
own, and creating a process can take seconds, so a `Notification` (blocked) begun before a turn's
`Stop` (done) can reach the daemon after it - and would leave the card at `blocked` and every
message waiting. So `pondlet hook` reads its own process's creation time once (on Windows the
process's creation time; elsewhere, where creating a process is quick, the moment it begins) and
sends it along; the daemon trusts it no further than "not in the future, not before this run of
the agent began", and a hook that started before the latest one applied is heard (it shows in
`status`'s `hooks` line as heard) but changes nothing. Two limits: a turn's `Stop` that arrives
after the *next* turn's start (possible only when you typed into the agent yourself before the
`Stop` came) is not applied, so that earlier turn's wires do not fire; and the order holds
between hooks only - OSC 7501 and reports are still taken as they arrive.

## OSC 7501

Any program can say its own state by printing

```text
ESC ] 7501 ; state=<state>[:app=<name>] BEL
```

(`ESC \` may end it instead of `BEL`), where `<state>` is `working`, `blocked`, `done` or
`idle`. Terminals ignore an OSC they do not know, so a program can print it always. pondlet reads
it from the terminal's output as it passes, without changing the output. This is how a wrapper
script, or a CLI that supports it, makes an agent's state authoritative without hooks:

```sh
printf '\033]7501;state=idle:app=mytool\007'
```

pondlet also reads `ESC[?2004h` / `ESC[?2004l` from the output (bracketed paste on and off;
`PASTE` in `ls`), which decides how a message is typed.

## The activity guess

For a program that says nothing, `activity` is all there is: `working` while output arrived in
the last 3 seconds, `idle` after. It is a guess and labelled as one. Silence never opens the
delivery gate on its own; only `deliver = "unconfirmed"` lets the daemon type on it, and such a
delivery is never confirmed.
