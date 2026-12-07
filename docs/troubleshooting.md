---
description: "What pondlet's errors and notices mean and what to do: a message not typed, an agent that ends at once, refused commands, stalled runs, mods, the page."
---

# Troubleshooting

Every error pondlet prints has a code, the message, often a hint, and the commands to run next:

```text
error[<code>]: <message>
hint: <hint>
next:
  <command>
```

The messages below are pondlet's own words. Start with `pondlet status <agent>` and
`pondlet serve logs`: the daemon logs every start, stop, delivery and refusal.

## A message is not being typed

`pondlet ls` shows mail waiting (`INBOX`), and `pondlet status <agent>` says why, on its
`delivery` line, in the delivery gate's words:

| It says | What it means, and what to do |
|---|---|
| `it is working` / `it is blocked` | The agent is busy or waits for a person. Mail is typed when it says it is free; answer a `blocked` agent with `pondlet attach <agent>`. |
| `it has not been idle since it started` | The agent has not yet said it is idle once. A CLI showing a first-run screen (theme, login, folder trust) waits for you: `pondlet attach <agent>` and answer it. |
| `nothing tells when its prompt is free (no hook, no OSC 7501); deliver = "unconfirmed" in the team file types into it anyway` | The program has no hooks pondlet installs and prints no OSC 7501. Add `deliver = "unconfirmed"` to its `[[agent]]`, or set `hooks = "<tool>"` if it is a known CLI under another name ([state-sources.md](state-sources.md)). |
| `something was typed into it after it went idle; waiting for it to say idle again` | You (or a delivery) typed into it after it last said it was free; the next message waits for the agent to say so again. |
| `its terminal is still producing output` / `its terminal is not quiet yet` | Typing waits for 800 ms of quiet. |
| `it is not running` | Start it: `pondlet agent start <agent>` or `pondlet up`. |
| `its hook says it is working` / `its osc says it is working` | The agent shows `done` from a report made in the middle of a turn, but its hook or OSC 7501 has not said the turn ended. Typing waits for that; a report never opens the gate. |
| `it has drawn nothing yet` | An agent with `deliver = "unconfirmed"` and no hook or OSC 7501 has printed nothing since it started, or its activity guess is not `idle`. |
| `something was typed into it since its last output` | The same kind of agent: input went in after its last output, so its quiet says nothing about its prompt. |
| `its input has not turned bracketed paste on, so typed text would arrive as keys (a menu would take them as its choices); nothing is typed until it does` | The program has not turned bracketed paste on. Every agent CLI pondlet knows does, once it shows its prompt; a program at a menu or a dialog may not. Look with `pondlet attach <agent>`. A program that never turns it on gets nothing typed; `pondlet send --raw` types into it. |
| `waiting for its hooks to say it is ready (not heard from since it started)` | Its hooks are installed and have not spoken yet. After 30 s this becomes the `needs you` notice below. |

### `needs you` on an agent's row

`pondlet ls` puts it in the agent's `LAST` column and `pondlet status <agent>` on a `needs you`
line; the TUI and the page show it where they show why mail waits.

- `` typed, not sent: its screen did not show the text within 10 s, so Enter was not pressed (it
  may be showing a question). Look with `pondlet attach <agent>`: press Enter there to send it,
  or clear it; nothing else is typed into it until then ``. The message was typed, but the
  agent's screen never showed it: a menu, a dialog, an update prompt, or a program reading its
  input very late. pondlet did not press Enter, so nothing was chosen. Attach and look: if the
  text is in its input line, press Enter; if a question is showing, answer it yourself (the
  text went into the question, which ignores it, or into nothing). Anything you type there
  settles the message as `unconfirmed`; it is not typed again. If the text shows by itself
  later, pondlet presses Enter then. If the agent ends, the message is typed again at its next
  start. Nothing else is typed into the agent until one of these happens.
- `` the agent has not said it is ready; it may be showing a question:
  `pondlet attach <agent>` ``. Its hooks are installed and have said nothing for 30 s, so nothing is typed into
  it. Attach and look: a first-run screen, a sign-in, a folder-trust or update question waits
  for you. Codex says nothing until its first turn ends: give it `deliver = "unconfirmed"` to have
  its first message typed once its screen is quiet.

A message that was typed but never confirmed is `unconfirmed`. It is never typed again by
pondlet: look at the agent (`pondlet peek <agent>`) and, if it did not take it, send it again.

With `deliver = "unconfirmed"` pondlet judges the agent by its terminal alone, and it has limits.
It takes output that ends within 1 s of the text for the echo of the text: a program that starts
work of its own at that moment and prints only a short burst gets the Enter anyway. A program
that keeps redrawing for more than 1 s after the text is taken for busy: the message's note says
`its terminal was still printing 1 s after the text (more than an echo) before Enter; Enter was
not pressed`, and the text sits on its prompt line. Press Enter yourself
(`pondlet attach <agent>`), or give the agent hooks or OSC 7501 ([state-sources.md](state-sources.md)).

## An agent ended right after it started

`up` says so:

```text
worker exited with code 1 right after it started
  look: pondlet status worker, pondlet peek worker
```

`pondlet peek <agent>` shows the screen it left. Usually the program in `run` is not on the
daemon's `PATH`, or it needs an argument. The daemon's `PATH` is that of the command that
started it; `pondlet serve restart` from a shell with the right `PATH` fixes that (it stops every
agent; `pondlet up` brings them back).

When the program cannot be started at all, `up` says `cannot start "<program>": ...`, and on
Windows says where it looked:

```text
cannot start "codex": it is not on PATH: looked for codex.COM, codex.EXE, codex.BAT, codex.CMD in each of 12 folders: ...
```

On Windows the program is found as `cmd.exe` finds it: in each `PATH` folder, the name with each
`PATHEXT` extension in order. An extensionless file (the `codex` script that npm or mise put next
to `codex.exe`) is never taken unless `run` names it by its path. A first match with another
`PATHEXT` extension (`.js`, say) is refused: put its interpreter first in `run`. A `.cmd` or
`.bat` runs through `cmd.exe`; an argument with a line break cannot reach one intact and is
refused, and Ctrl+C in its terminal asks "Terminate batch job (Y/N)?" - name the `.exe` instead
where there is one.

## Codex does not behave as these pages say

pondlet is meant for Codex CLI 0.171.0 and newer: it has been run with Codex CLI 0.171.0 and
0.174.0 on Windows, and 0.171.0 is the oldest version it has been run with. pondlet follows
Codex as Codex is updated for new models; it does not keep older versions working. So when
Codex misbehaves under pondlet, first bring Codex up to date: `codex update` does it in one
command.

## `pondlet report` fails inside an agent

```text
error[not-running]: the daemon is not running
hint: an agent's command does not start one; the user's commands do
next:
  pondlet serve start
```

An agent's commands never start a daemon. The `pondlet` an agent runs is the daemon's own: the
daemon puts its folder in front on the agent's `PATH` when that would not find it first (and
names the program in `PONDLET_BIN`), with its own `PONDLET_SOCKET` and `PONDLET_CONFIG_DIR`, so
it finds the right daemon.

Run by you instead of an agent, `report` says:

```text
error[invalid]: `report` is what an agent runs; it names the agent by its credential
hint: pondlet sets PONDLET_TOKEN in each agent's environment when it starts it
next:
  pondlet board append "<your note>"
```

## An agent's command is refused

`error[refused]` names the rule. The ones an agent meets:

| Message starts | Rule |
|---|---|
| `refused by the privilege rule: '<agent>' is not privileged, so it may only report, read its inbox, write the board and send on its channels` | Only privileged agents manage others. Set `privileged = true` on it in the team file, or let its parent do it. |
| `refused by the hierarchy rule: '<agent>' may act only on agents below it` | Control flows down: no agent acts on its parent or siblings. |
| `refused by the can_send rule: '<agent>' may send only on the channels its can_send lists` | Add the channel to its `can_send`. |
| `refused by the user-only rule: '<agent>' is an agent, and <what> is for the user alone` | `up`, `down`, raw input, `attach` and stopping the daemon are yours. |
| `refused by the copy rule: …` | `agent add --like` by an agent copies only an agent below it, and only channel rights (`can_send`, `listen`) the agent holds itself. Give an argv after `--` instead, or ask your parent. |

A stale credential has a code of its own, `error[unknown-credential]`: `refused by the credential
rule: the credential presented belongs to no running agent`. The `PONDLET_TOKEN` is stale: the
agent was restarted, or the variable leaked into another shell. A connection that was opened
while it was valid is closed at its next request once it is not.

Anyone sending can meet `refused by the waiting-mail rule: '<agent>' already has …`: 500
messages or 16 MiB of text already wait for that agent. Nothing was queued; wait until it has
taken what waits (`pondlet status <agent>`), send less, or put a large text in a file and send
its path.

A mod's command meets `refused by the permission rule: mod '<id>' holds …` (add the permission
to its manifest and reinstall) or `refused by the workspace rule` (a mod acts only on the
workspace it runs for) - see [mods.md](mods.md#permissions).

## `check` or `up` refuses the team file

`error[team-invalid]: <file> has N error(s)`, after one line per finding with the entry and the
field. [team-file.md](team-file.md#what-check-reports) lists every check.

## A run does not move, or ends early

`pondlet run status` says where it is: who holds it, what waits, and what it waits on you for.

- **"waiting on you"**: a report went to you that no wire routes, or the conductor asked a
  question. Your next `pondlet send` resumes it.
- **`blocked`**: the conductor's brain gave no usable reply twice. `pondlet run log` has the
  prompt, the reply and the error; a brain that failed keeps its whole stderr in
  `<config>/workspaces/<id>/runs/<run>/brain-<call>-<attempt>.stderr`. The run still goes; your
  next `send` resumes it.
- **`out-of-rounds`**: `max_rounds` was used up (a round is a delivery that was typed, or a brain
  call; the top agent stepping in on a loop, and a held message let through, are rounds too).
- **"waits on \<top agent>"**, or `held` in `run log`: the same sender sent the same agent the
  same text twice (the loop guard: `'<sender>' sent '<agent>' the same text twice`). The message
  was not typed and the run waits on its top agent to let it through (`pondlet run
  let-through`), send another instruction, or stop the run. If it does not within 10 minutes,
  or cannot (it is part of the loop, stopped, blocked), the run waits on you, with why in
  `run status`. Two agents saying the same thing, or you repeating yourself, is not a loop.
- **`failed`**: an agent ended on its own during the run, or the daemon died while carrying it.
- A second run while one goes is refused with `exists`; stopping a run that ended is
  `not-running`.

The built-in top agent without a brain refuses your messages:

```text
error[unsupported]: 'conductor' is the built-in top agent without a brain: nothing would read the message
hint: give it one in pondlet.toml: conductor = { brain = ["<cli>", "<one-shot flag>"] }
next:
  pondlet send <worker> "<message>"
```

## `wait` exits 5

```text
no report in 5s; nothing failed (exit 5)
```

The timeout passed with no report. It is not an error; `--json` says `"timed_out": true`.

## A command needs a terminal

```text
error[needs-terminal]: attach needs a terminal on stdin and stdout
hint: to type into an agent from a script, send raw input instead
next:
  pondlet send --raw <agent> "<text>" --enter
```

`pondlet tui` says the same and offers `pondlet tui --snapshot`. `pondlet mod install` and
`mod update` ask for your yes on a terminal; without one they need `--yes`.

## A mod does not run

`pondlet mod list` says why in its `STATUS` column:

- `its files changed since it was installed` - something edited the installed copy.
  `pondlet mod update <id>` installs it again from its source (asking first only if the source
  now runs or does more than you said yes to). When the folder it came from is gone, the message
  says so: install it again from a folder that holds it.
- `it needs pondlet <version> or later` / `it runs on <platforms>` - its `min_pondlet_version` or
  `platforms`.
- A layout naming a panel whose mod is not installed shows the reason in the panel, with the
  command that installs it.

A panel or action that failed shows the exit code and the last line of its stderr.

## The page does not sign in

The sign-in address works once, within 60 seconds. Run `pondlet page` again for a new one. A page
that says it is signed out lost its session (`pondlet page stop`, `serve stop`, or a daemon
restart). A page that says "Reconnecting. Nothing below is live" retries by itself.

## The daemon

- `pondlet serve status` exits 0 running, 3 stopped, and 4 when it found a state file nothing
  answered for: it removes the file and says so. `starting` (exit 3) means a daemon holds the
  lock but does not answer yet; nothing is removed then. Ask again in a moment.
- `error[going]`: the daemon has begun to stop and takes no new request. A command waits for it
  to be gone (at most 30 s) and starts a new one by itself; if it was still stopping after that
  (it ends every agent first), run the command again.
- `error[protocol]`: the `pondlet` you ran and the daemon are different versions. The next command
  it names, `pondlet serve restart`, starts the daemon from the program you ran (and stops every
  agent).
- A daemon started on demand stops by itself after 5 minutes with no agent, no client and no
  page. `pondlet serve start` keeps it.
- Teams of different config directories are different daemons: check `--config-dir` and
  `PONDLET_CONFIG_DIR`.

## A layout is skipped

`pondlet layout list` prints `skipped: <file>: <path>: <problem>` for a file that does not
validate, or whose `id` is not its file name
(`the id is 'x' but the file is named y.json; they must match`). Every error names the JSON path
([layouts.md](layouts.md#the-file)).
