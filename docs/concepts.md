---
description: "The words pondlet uses: team, daemon, top agent, hierarchy, scopes, inbox and the delivery rule, reports, channels, wires, workflows, runs, the board."
---

# Concepts

This page defines the words the rest of the documentation uses. Where pondlet shares a word
with KohakuTerrarium, it keeps KohakuTerrarium's meaning; the KohakuTerrarium word is given in
brackets.

## Workspace and team

A **workspace** is a folder, the team described in it, and what is running for it. The
**team file** is `pondlet.toml` in that folder [recipe, `terrarium.yaml`]. It is meant to be
committed with the project. Every field is in [team-file.md](team-file.md).

A command finds its workspace the way git finds a repository: `-C <dir>` if given, else the
nearest folder upward that has a `pondlet.toml`, else the current folder.

Each workspace that has been brought up gets an id such as `ws-dhrv5px7`; its files live under
`<config>/workspaces/<id>/` (see [Where things are kept](#where-things-are-kept)).

## The daemon

One background process per user, `pondlet serve`, keeps every agent's terminal, every inbox
and every run. The CLI, the [TUI](tui.md), the [page](page.md), the agents and their hooks all
talk to it over a named pipe (Windows) or a Unix socket that only your OS account can open; the
protocol is in [ipc.md](ipc.md).

- A command that needs the daemon starts one when none is running. A daemon started that way
  stops by itself after 5 minutes with no agent running, no client connected and no page
  served (`PONDLET_SERVE_IDLE_MS` changes the 5 minutes).
- `pondlet serve start` starts one that never stops by itself, and turns a running on-demand
  daemon into one that does not either.
- An agent's own `pondlet` commands never start a daemon.

One daemon serves one **config directory** (`<config>`): `%APPDATA%\pondlet` on Windows,
`~/.config/pondlet` elsewhere. `PONDLET_CONFIG_DIR` or `--config-dir` chooses another one, and
with it another daemon.

## Agents

An **agent** is a named agent CLI running in a terminal that the daemon owns
[creature]. The team file says how to start it: an exact argument vector (`run`), or a
**launcher** that builds one (`launcher = "alc"`). pondlet never runs a command through a
shell.

When the daemon starts an agent it sets these variables in the agent's environment:

| Variable | What it holds |
|---|---|
| `PONDLET_AGENT` | the agent's name |
| `PONDLET_WORKSPACE` | the workspace id |
| `PONDLET_TOKEN` | the agent's **credential**: 32 random bytes, valid while its terminal lives |
| `PONDLET_SOCKET` | the daemon's endpoint |
| `PONDLET_CONFIG_DIR` | the daemon's config directory |
| `PONDLET_BIN` | the daemon's own `pondlet` program |
| `PATH` | the `PATH` it would have had, unchanged when the first `pondlet` on it is the daemon's own; otherwise with the folder of the daemon's `pondlet` put in front |

Everything else is inherited from the daemon, whose environment is that of the command that
started it. The daemon looks along that `PATH` for `pondlet` (no process is started for it): if
the first one is its own program, the `PATH` is left exactly as it is; if there is none, or
another build comes first, the daemon's folder is put in front. Either way `pondlet report` in an
agent's terminal (and in its hooks, and through a launcher such as alc, which passes its
environment on) is the very build that runs the daemon, even when you never put pondlet on your
`PATH`. Only when the folder was put in front can a program there shadow one of the same name
later on the `PATH` (the agent's CLI, if pondlet sits in a shared folder).

### The briefing

An agent's `role` (or `role_text`) is given to it as its **briefing**: each time the daemon
starts the agent's terminal (`up`, `agent start`, `agent add`), it puts one message from pondlet
in the agent's inbox. It holds the role (cut at 4 KiB, saying so), then a few sentences made from
the team file: the agent's name and team, where its reports go, who works under it, the channels
it listens to and may post on, and how to report. It ends by saying no reply is needed. It is
not put on the command line: `run` is exactly what you wrote.

The briefing is typed by the delivery rule below, like any message: it waits until the agent
has said it is idle (so a first-run screen never gets it), it is typed alone, and a message
already waiting is typed after it. The turn the agent spends on it changes nothing: it fires no
wire, counts no workflow round, is not part of any run (the run log does not show it), and a
`pondlet report` made in it is not passed on (no `wait` returns for it, no brain is asked).
`pondlet status <agent>` says whether and when the agent was briefed, and the inbox shows the
briefing as a message from `pondlet`. An agent with no role, or with `brief = false`, gets none;
nor does the built-in top agent, which reads its role itself. How to work in a team in general
comes from the [skill](top-agent.md#the-skill).

## The top agent and the hierarchy

The **top agent** is the agent that manages the team for you [root]. The team file names it in
`[workspace] root`. A team without one is **flat**.

The **hierarchy** is the tree of parents and children. Every agent's parent is the one its
`parent` key names, else the top agent. The rule is: **control flows down, reports flow up.**

- A **privileged** agent may add, remove, stop and start the agents below it, send them
  messages and read their reports and states. The top agent is always privileged; any other
  agent is privileged only with `privileged = true`.
- No agent may control its parent or its siblings.

The top agent exists in two forms, described in [top-agent.md](top-agent.md): an agent CLI that
leads through the **skill**, or the **built-in top agent** (the **conductor**), which the
daemon runs itself and which has no terminal.

## Scopes: who may do what

Every caller of the daemon has a **scope**:

| Scope | Who | What it may do |
|---|---|---|
| user | you: any process of your OS account that presents no credential | everything |
| agent | a process presenting an agent's `PONDLET_TOKEN` | report; read its own inbox, its own reports and the reports handed to it; send on the channels in its `can_send`; read and write the board; read runs and their logs, as far as they hold reports and messages it may read (its own, those handed to it, those below it). A privileged agent also: add, remove, stop, start, message and `peek` the agents below it, read their states and reports, stop runs, and start a run of a workflow whose `enter` channel is in its `can_send` (the task is posted there) |
| mod | a mod's command, with the credential made for that one run | what its manifest's permissions allow, in the one workspace it runs for ([mods.md](mods.md#permissions)) |

Operating the team itself is the user's alone: `up`, `down`, typing raw input into a terminal
(`send --raw`), `attach`, stopping the daemon, and following its log through the daemon
(the log is every team's). The log itself is not protected from an agent: it runs as you, so it
can read the file, and `pondlet serve logs` (with or without `-f`) works in its terminal, since
it reads the file and connects without a credential. An agent's or a mod's requests are about
its own workspace, and so is what its
subscription is told of. A credential is looked up again for every request: once its agent's
terminal has ended (or the mod's command), the connection that presented it is closed.
`agent add --like` by an agent follows the **copy rule**: it may copy only an agent below it, and
the copy may not have a channel right (`can_send`, `listen`) the agent lacks itself. A refusal
names the rule that refused it and is written to the daemon's log. The scopes are a guardrail
for programs that cooperate, not a security boundary; [security.md](security.md) says why.

## Inbox, messages and the delivery rule

Each agent has an **inbox**. A **message** for an agent - from you, a parent, a channel or a
wire - goes into it. An agent CLI has one way in, its prompt, so the daemon delivers by typing,
and it types only when the **delivery rule** allows:

1. **Gate.** All of these hold: the agent's last word through an authoritative state source (a
   hook or OSC 7501, see [state-sources.md](state-sources.md)) was `idle` or `done`; its
   terminal has been quiet for 800 ms; nothing has been typed into it since; and it has been
   seen idle at least once since it started. An agent with neither hooks nor OSC 7501 gets no
   typed delivery unless its team-file entry says `deliver = "unconfirmed"`.
2. **Coalesce.** Everything waiting becomes one message, each part under a header such as
   `[from #review · developer]`, with blank lines between them. A waiting
   [briefing](#the-briefing) is the exception: it is typed alone, and the rest after it.
3. **Write.** Control characters are removed and the text is pasted (bracketed paste). Nothing
   is typed into a program that has not turned bracketed paste on: there the text would arrive
   as keys, and a menu would take them as its choices. Text over 16 KiB, or text with a code
   fence or an indented line, is written to a file and the agent is sent `Read <path>`.
4. **Submit.** Enter is sent as a separate keystroke only once the agent's screen shows the
   text (its end, or a `[Pasted …]` placeholder), and its output has then paused for 150 ms. If
   the text has not shown within 10 s, Enter is **not** pressed: `ls`, `status`, the TUI and the
   page say `typed, not sent: …` and name `pondlet attach <agent>`, and nothing else is typed
   into that agent until it is resolved - the text shows later (Enter is pressed then), someone
   types into it (the message is theirs), or the agent ends (it is typed again at its next
   start). What a person or `send --raw` types while the text waits to show is held and written
   after it.
5. **Confirm.** The message is `delivered` when the agent says `working` within 5 s, reports, or
   ends the turn it started. Otherwise it is `unconfirmed`: it is kept and shown, and **never
   typed again** by pondlet.

Nothing is typed while the agent is `working` or `blocked`, and if it turns busy while the text
goes in, Enter is not pressed. For an agent with `deliver = "unconfirmed"` and nothing that says
its state, "turns busy" means its terminal printed before the text went in, or was still printing
1 s after the text showed: the echo of the typed text, which every shell and CLI prints, does
not count.

An agent whose hooks are installed but have said nothing gets nothing typed (nothing says its
prompt is free). After 30 s its row says `needs you: the agent has not said it is ready; it may
be showing a question: pondlet attach <agent>`.

The headers a message can carry:

| Header | Where it came from |
|---|---|
| `[from user]` | `pondlet send <agent>` by you |
| `[from lead]` | `pondlet send <agent>` by an agent above it, or the conductor |
| `[from mod:nudge]` | `pondlet send` run by the mod `nudge`'s command |
| `[from #tasks · user]` | a post on the channel `tasks` |
| `[wire from developer]` | a wire, at the end of `developer`'s turn |
| `[report from developer]` | a report from a child |
| `[briefing from pondlet]` | the agent's [briefing](#the-briefing), when its terminal started |

A message is in one of these **message states**: `undelivered` (waiting), `typing`,
`delivered`, `unconfirmed`, `read` (handed over by `pondlet wait` instead of being typed), or
`cancelled` (its run ended, or its agent was removed, first; a briefing, when its terminal ended
or was started again first). Mail survives a daemon restart; a
message the daemon was typing when it died comes back as `unconfirmed`.

What may wait for one agent is bounded: at most **500 messages** and **16 MiB** of text. A
message that would pass either is refused, not dropped: the sender gets `error[refused]` with
`refused by the waiting-mail rule: '<agent>' already has …; nothing was queued`, and is told
what to do - wait until the agent has taken what waits (`pondlet status <agent>` shows its
inbox), send fewer messages, or put a large text in a file and send its path. A post on a
channel reaches every listener or none. The daemon's log records each refusal. The agent's
briefing is never refused.

## Reports

A **report** is what an agent hands upward on purpose, by running
`pondlet report "<outcome, evidence, next>"` in its terminal. It goes to the agent's parent as
`[report from <agent>]`, or to you when the agent has no parent (or its parent is the built-in
top agent and that agent does not take it). A report sets the agent's state to `done`;
`pondlet report --blocked "<question>"` sets it to `blocked`, which holds until someone answers.

`pondlet reports` lists them; `pondlet wait` blocks until one arrives.

## Channels

A **channel** is a named mailbox [channel]. Agents `listen` to channels and may post on the ones
in their `can_send`. Every listener except the sender gets every message, as in
KohakuTerrarium; there are no channel kinds. You may post on any channel:
`pondlet send "#review" "..."`.

## Wires

A **wire** is a fixed edge from one agent to another (or to `root`) [`output_wiring`]: when
the `from` agent finishes a turn, what it said last is delivered to the `to` agent as
`[wire from <agent>]`, after the wire's `prompt` if it has one. Wires never point at channels.

What a wire carries, and when it fires, depends on whether the agent's hooks have been heard
from in its current run:

- **Hooks heard from:** the wire fires once per turn, at the turn's end, carrying the turn's
  final message (from the hook), else the text of the turn's last report. A report then only
  goes up.
- **No hooks heard from:** a report fires the wires at once, carrying the report's text. A turn
  that ends without a report has nothing to carry, and its wires do not fire (the logs say so).

A wire to the agent's own parent does not deliver the same report twice.

## Workflows and runs

A **workflow** is a named way to run the team: the channel where a task enters (`enter`), the
channel whose first message finishes it (`finish`), and optional limits (`max_rounds`,
`timeout`).

A **run** is one execution of a workflow: `pondlet run <workflow> "<task>"` posts the task on
`enter`, and the team's channels and wires carry it from there. Each delivery counts as a
**round** - once it was typed: a delivery that could not be typed and is retried costs one
round in all. One run goes at a time per workspace; every message queued while it goes belongs to
it, and when it ends its messages still waiting are cancelled.

A run is `running`, or `blocked` (the conductor's brain gave no usable reply twice; the run still
goes and waits on you). It ends as one of:

| Ending | When |
|---|---|
| `finished` | something was posted on its `finish` channel (or the conductor's brain finished it) |
| `stopped` | `pondlet run stop`, or `down` |
| `timed-out` | its `timeout` passed |
| `out-of-rounds` | `max_rounds` was used up (a held message let through, or the top agent stepping in, needs a round too) |
| `failed` | an agent ended on its own while it went, or the daemon died while carrying it |

A run **waits on you** when a report goes to you that no wire routes, or the conductor asks you
a question. Your next `send`, to an agent or a channel, resumes it.

**The loop guard.** In a run, the same text from the same sender typed into the same agent a
second time is a loop (what you send is never counted as one). It does not end the run: the
message is **held** - not typed - and the run stops moving and **waits on the top agent**, which
is told what looped (an agent CLI through a message in its prompt, the conductor through its
brain) and may let it through once (`pondlet run let-through`), send another instruction
(`pondlet send`; the held message is dropped), or stop the run (`pondlet run stop --reason`).
Stepping in costs a round. The run **waits on you** instead when the top agent cannot or does
not act: it is part of the loop, not running, blocked, has no brain, does not act within 10
minutes, reports instead - or the same loop comes back after it stepped in. `run status`, `ls`,
the TUI and the page say who the run waits on. Outside a run there is no loop guard.

## The board

The **board** is one Markdown document per workspace for the human: the goal, what is done,
what is blocked. Anyone in the team may write it (`pondlet board set`, `board append`); it holds
at most 256 KiB.

## Agent states

An agent is in one of five **states**:

| State | Glyph | Meaning |
|---|---|---|
| `blocked` | ◆ | it needs a person: a permission prompt, a question, `report --blocked` |
| `working` | ● | in the middle of a turn |
| `done` | ✓ | finished, and nobody has looked yet |
| `idle` | ○ | waiting for input, and seen |
| `unknown` | ? | nothing has said anything yet |

`done` becomes `idle` once a person has **seen** the agent: `attach`, focusing it in the TUI or
on the page, or `pondlet status <agent>` printed as text. What a program reads (`--json`,
`--watch`, `ls`, `peek`, a request made with an agent's credential) does not count.

The built-in top agent shows `conductor` instead of a state.

Where a state comes from - the **state source** - is one of `hook`, `report`, `osc`,
`backend` or `activity`, strongest first. The rules are in
[state-sources.md](state-sources.md).

## Layouts and mods

A **layout** is a named arrangement of **panels** on screen, read by both the TUI and the page
([layouts.md](layouts.md)). A **mod** is a folder with a `pondlet-mod.toml` that adds actions,
event hooks and panels, each a command run with a credential that carries only the permissions
the manifest declares ([mods.md](mods.md)).

## Where things are kept

| Path | What |
|---|---|
| `<workspace>/pondlet.toml` | the team file |
| `<workspace>/.pondlet/layouts/<id>.json` | layouts the team shares |
| `<workspace>/.pondlet/mods/<id>/` | mods installed for this workspace only |
| `<config>/workspaces.json` | every workspace the daemon has brought up |
| `<config>/workspaces/<id>/board.md` | the board |
| `<config>/workspaces/<id>/mail.jsonl` | every message and report, and each change of status |
| `<config>/workspaces/<id>/mail/` | messages delivered through a file |
| `<config>/workspaces/<id>/runs/<run>.jsonl` | a run's log |
| `<config>/workspaces/<id>/hooks/<agent>/` | the hook settings handed to an agent's current run |
| `<config>/workspaces/<id>/events.jsonl` | the workspace's state changes |
| `<config>/serve.json`, `<config>/serve.log` | the daemon's state file and log (rotated at 1 MiB) |
| `<config>/layouts/<id>.json`, `<config>/layouts/active` | your layouts, and the one applied |
| `<config>/mods/`, `<config>/mods-state/`, `<config>/mods-config/` | your mods, their data, their settings |

On Unix the config directory is `0700` (pondlet sets it so, and refuses one that belongs to
another user) and the files pondlet writes in it are `0600`: mail, run logs, the board and the
daemon's log are yours alone. The `.jsonl` files are appended to; a line cut short by a crash or
a full disk is skipped when the file is read (the daemon's log says how many lines of a
workspace's mail were), never a reason the file cannot be read. `mail.jsonl` is rewritten as its
current state when it grows past 1 MiB, and again each time it doubles while the daemon runs.
