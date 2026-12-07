---
description: "Build pondlet from source, write a team file, check it, start a team of three agent CLIs, look at it, send a message, run a workflow and stop it."
---

# Getting started

From nothing to a team of three agents that takes a task through a review, in eight steps.
The words used here are defined in [concepts.md](concepts.md).

pondlet is pre-alpha and is not published anywhere: there is no package to download. You build
it from a copy of its source.

**Codex CLI versions.** pondlet is meant for Codex CLI 0.171.0 and newer. It has been run with
Codex CLI 0.171.0 and 0.174.0 on Windows; 0.171.0 is the oldest version it has been run with.
pondlet follows Codex as Codex is updated for new models rather than keeping older versions
working, so keep your Codex current: `codex update` upgrades it.

## 1. Build it

You need Rust 1.88 or newer. In the source folder:

```console
$ cargo build --release
```

The program is `target/release/pondlet` (`pondlet.exe` on Windows). Agents run `pondlet report`
from their own terminals; when an agent's `PATH` would not find the daemon's own build first,
the daemon puts its folder in front, so they always find the same build. For your own shell, add `target/release` to your `PATH`, or let cargo copy
it into `~/.cargo/bin`:

```console
$ cargo install --path crates/pondlet
```

Check it:

```console
$ pondlet --version
pondlet 0.0.1
```

## 2. Write a team

In your project's folder, `pondlet init` writes a starter team file with a top agent and one
worker:

```console
$ pondlet init
wrote C:\src\review-team\pondlet.toml
next: edit the agents' `run` to the CLIs you have, then
  pondlet check
  pondlet up
```

It never overwrites a team file. (`pondlet init --template <name>` starts from one of the
example teams instead: [below](#start-from-an-example-team).) Edit it into the team you want. This one has a top agent
(`lead`) and two workers that pass a change from a developer to a reviewer over channels, and a
workflow that ends when the reviewer posts on `#approved`:

```toml team
[workspace]
name = "review-team"
root = "lead"

[[agent]]
name = "lead"
run = ["claude"]
role_text = "You lead this team."

[[agent]]
name = "developer"
run = ["codex"]
listen = ["tasks", "feedback"]
can_send = ["review"]

[[agent]]
name = "reviewer"
run = ["claude"]
listen = ["review"]
can_send = ["feedback", "approved"]

[[channel]]
name = "tasks"
description = "Work for the developer"

[[channel]]
name = "review"

[[channel]]
name = "feedback"

[[channel]]
name = "approved"

[[workflow]]
name = "review"
enter = "#tasks"
finish = "#approved"
max_rounds = 6
timeout = "45m"
```

`run` is the exact command line of each agent CLI, as a list; nothing goes through a shell.
Every key is in [team-file.md](team-file.md).

Two things to know before you start real agent CLIs:

- An agent is told its job by its `role_text`: when its terminal starts, the daemon types the
  role, with its place in the team, in as its first message ([the briefing](concepts.md#the-briefing)).
  Install the skill too, so that each CLI knows how to report and how to lead:
  `pondlet skill install` ([top-agent.md](top-agent.md#the-skill)).
- A CLI that shows a first-run screen (a theme, a login, a folder-trust question) has to be
  answered once by you, with `pondlet attach <agent>`. Until the agent has said it is idle, the
  daemon types nothing into it.

## 3. Check it

```console
$ pondlet check
ok C:\src\review-team\pondlet.toml: 3 agent(s), 4 channel(s), 0 wire(s), 1 workflow(s)
```

`check` prints every problem with the file, the entry and the field, and exits 1 if there is an
error. The findings are listed in [team-file.md](team-file.md#what-check-reports).

## 4. Start it

```console
$ pondlet up
started lead, developer, reviewer

review-team  ws-0d545m29  unknown  3 running  …\src\review-team
AGENT      STATE    SOURCE  INBOX  PASTE  PID    LAST
developer  unknown  -       -      -      17356
lead       unknown  -       1 new  -      39584
reviewer   unknown  -       -      -      12112
```

`up` starts the daemon if it is not running, then every agent that is not running. The states
are `unknown` until each agent says something about itself. `lead`'s `1 new` is its briefing,
typed in once it says it is idle.

The output on this page was taken from the team above with stand-in programs in place of
Claude Code and Codex: pondlet's documentation, like its tests, never starts a real agent CLI.
The stand-ins announce their state with OSC 7501, so `SOURCE` reads `osc`; with Claude Code or
Codex it reads `hook` once their hooks speak ([state-sources.md](state-sources.md)).

## 5. Look at it

```console
$ pondlet ls
review-team  ws-0d545m29  idle  3 running  …\src\review-team
AGENT      STATE  SOURCE  INBOX  PASTE  PID    LAST
developer  idle   osc 3s  -      -      17356
lead       idle   osc 2s  -      -      39584
reviewer   idle   osc 3s  -      -      12112
```

`pondlet status <agent>` gives one agent in detail:

```console
$ pondlet status developer
review-team  ws-0d545m29  idle  3 running  …\src\review-team
AGENT      STATE  SOURCE  INBOX  PASTE  PID    LAST
developer  idle   osc 3s  -      -      17356

developer  idle (osc, 3s ago)
  parent    lead
  process   pid 17356  t-3  output 3s ago
  paste     bracketed paste off
  hooks     not installed: pondlet has no hooks for 'powershell'; it has hooks
            for claude, codex, gemini, qwen, droid only: set hooks = "<tool>" if
            the program is one of those under another name
  briefing  none: it has no role
  inbox     0 waiting, 0 unconfirmed, 0 in all
```

(The `hooks` line names the stand-in program. For `run = ["codex"]` it says whether Codex's
hooks were installed.)

Three ways to watch more than one line at a time:

- `pondlet tui` - the team on one screen in your terminal ([tui.md](tui.md));
- `pondlet page` - the same in a browser tab on this machine ([page.md](page.md));
- `pondlet attach <agent>` - one agent's terminal in yours, to type into it; Ctrl-] gives your
  terminal back and leaves the agent running.

## 6. Send a message

```console
$ pondlet send lead "write a plan for the parser fix to the board"
message #2 is in lead's inbox, waiting to be typed
```

(Message #1 was its briefing.)

The message waits in `lead`'s inbox until the delivery rule lets the daemon type it: the agent
idle, its terminal quiet. Then the agent's terminal shows it with a header saying who sent it,
and the agent's report comes back to you (it has no parent):

```console
$ pondlet peek lead --lines 3
lead> [from user] write a plan for the parser fix to the board
got: [from user] write a plan for the parser fix to the board
lead>
$ pondlet reports
ID  FROM  TO    STATUS    AGE  REPORT
1   lead  user  for-user  3s   plan written to the board
```

## 7. Run the workflow

```console
$ pondlet run review "fix the failing test in parser.rs"
started run-ajeq8d95; the task is posted at #tasks
run-ajeq8d95  review  running
  task      fix the failing test in parser.rs
  route     enters at #tasks, finishes at #approved
  rounds    0 of 6
  time left 44m
  started   2026-12-05 01:45:11 UTC+08:00 (0s ago) by user
  waiting   mail for developer
```

The task goes to `developer` (it listens to `#tasks`); its post on `#review` goes to
`reviewer`; the reviewer's post on `#approved` finishes the run:

```console
$ pondlet run status
run-ajeq8d95  review  finished
  task      fix the failing test in parser.rs
  route     enters at #tasks, finishes at #approved
  rounds    2 of 6
  started   2026-12-05 01:45:11 UTC+08:00 (9s ago) by user
  holder    reviewer (typed into last)
  ended     reviewer posted on #approved: approved: the change is safe to merge
  at        2026-12-05 01:45:12 UTC+08:00
$ pondlet run log
run-ajeq8d95  review  finished  (times are local, UTC+08:00)
01:45:11 started   review by user: fix the failing test in parser.rs
01:45:11 posted    user → #tasks: fix the failing test in parser.rs
01:45:11 round     1
01:45:11 typed     into developer (from user)
01:45:11 posted    developer → #review: change ready: parser.rs fixed, 14 tests pass
01:45:11 round     2
01:45:11 typed     into reviewer (from developer)
01:45:12 posted    reviewer → #approved: approved: the change is safe to merge
01:45:12 ended     finished: reviewer posted on #approved: approved: the change is safe to merge
```

`pondlet run stop` ends a run early; the agents stay up.

## 8. Stop it

```console
$ pondlet down
stopped developer, lead, reviewer
```

`down` stops the team's agents. The daemon started on demand stops by itself after 5 minutes
with nothing to do; `pondlet serve stop` stops it now:

```console
$ pondlet serve stop
stopped (pid 31228)
```

Mail, reports, the board and run logs are kept and are there at the next `up`.

## Start from an example team

pondlet carries four example teams, each in `examples/teams/<name>/` of its source with a
README that says what it is for and what graduating it loses
([examples/teams](../examples/teams)). `init --list` names them and `init --template` writes one:

```console
$ pondlet init --list
TEMPLATE          WHAT IT IS
dev-and-reviewer  a developer and a reviewer, no lead; each turn is reviewed
review-team       lead, developer, reviewer on channels; a review workflow
conductor         the built-in conductor runs a coder and a tester
hierarchy         lead > architect > coder, tester; a writer; two wires
next: pondlet init --template <name>
$ pondlet init --template conductor
wrote C:\src\conductor\pondlet.toml from the template conductor
next: edit the agents' `run` to the CLIs you have, then
  pondlet check
  pondlet up
$ pondlet check
ok C:\src\conductor\pondlet.toml: 3 agent(s), 2 channel(s), 1 wire(s), 1 workflow(s)
```

<!-- keys: example-teams -->
| Team | What it shows | README |
|---|---|---|
| `dev-and-reviewer` | the smallest team: no lead; a wire hands each of the developer's turns to the reviewer, whose report comes to you | [README](../examples/teams/dev-and-reviewer/README.md) |
| `review-team` | a lead, a developer and a reviewer on four channels, with a `review` workflow | [README](../examples/teams/review-team/README.md) |
| `conductor` | the built-in top agent with a brain runs a coder and a tester in a `build` workflow | [README](../examples/teams/conductor/README.md) |
| `hierarchy` | a lead, a privileged architect over a coder and a tester, a writer, two wires, `max_agents` | [README](../examples/teams/hierarchy/README.md) |

The file a template writes is the same as `examples/teams/<name>/pondlet.toml`, with no
workspace name (the folder's name is used) unless you give `--name`. Its `run` lines name the
CLIs it was written for (`claude`, `codex`, `gemini`); change them to the ones you have before
`pondlet up`. Each passes `pondlet check` with no finding; the agent CLIs themselves were not
started.

Each example's `role_text` is written as instructions to its agent: each time the agent's
terminal starts, the daemon types it in as the agent's briefing
([concepts.md](concepts.md#the-briefing)).

## Next

- Let an agent CLI lead the team, or let pondlet's own conductor do it:
  [top-agent.md](top-agent.md).
- Everything a team file can say: [team-file.md](team-file.md).
- Every command: [cli.md](cli.md).
- When something does not move: [troubleshooting.md](troubleshooting.md).
