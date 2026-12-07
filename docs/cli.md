---
description: "Every command and flag of the pondlet command line, each with a real example: init, check, up, send, run, tui, page, serve, mod, layout and the rest."
---

# Command reference

Every command of `pondlet`, its flags, and a real example. `pondlet <command> --help` says the
same in short. Words are defined in [concepts.md](concepts.md).

Bare `pondlet` at a terminal opens the [TUI](tui.md); with no terminal it prints the help.

## Global flags

Every command takes these:

| Flag | What it does |
|---|---|
| `--json` | Print one JSON object instead of text (with `--watch`, one per line). Errors are JSON too, as `{"error": {code, message, hint, next}}` on stdout. |
| `--no-color` | No colour. `NO_COLOR` does the same; `CLICOLOR_FORCE=1` forces colour through a pipe. |
| `--config-dir <DIR>` | The config directory, and with it the daemon (default: `PONDLET_CONFIG_DIR`, else `%APPDATA%\pondlet` or `~/.config/pondlet`). |
| `-C, --dir <DIR>` | The workspace folder (default: the nearest folder upward with a `pondlet.toml`, else the current one). Global flags go before the command: `pondlet -C ../other up`. |
| `-h`, `--help` | Help, with examples. Reads no file and contacts no daemon. |
| `-V`, `--version` | The version. |

## How commands answer

- **Free text** (a message, a report, a task, the board) is taken as written: several words are
  joined with spaces, a text may start with `-`, and `-` alone reads it from stdin. Words at the
  very end that are exactly one of the command's flags (`--json`, `--no-color`, and `send`'s
  `--raw`, `--enter`, `--escapes`, `report`'s `--blocked`) are taken as flags; a text that must
  end in one of them is given on stdin.
- **An error** is printed to stderr as `error[<code>]: <message>`, then `hint:` and `next:` with
  the exact commands to run. The codes are stable: `refused`, `unknown-credential`, `protocol`,
  `not-found`, `invalid`, `exists`, `team-invalid`, `not-running`, `unsupported`,
  `needs-terminal`, `failed`, `io`, `going` ([troubleshooting.md](troubleshooting.md)).
- **Exit codes:** 0 success; 1 an error; 2 the command line itself was wrong; 3 "stopped",
  "starting" or "not served" (`serve status`, `page status`); 4 a stale daemon state file was
  found and cleaned (`serve status`); 5 `wait` timed out.
- **The daemon:** a command that needs it starts one when none runs, unless the command was run
  by an agent (with `PONDLET_TOKEN` set), which gets `not-running` instead. A daemon that is
  stopping (`going`) is waited for - at most 30 s - and then a new one is started, once. A
  daemon being started is given 120 s to say it is ready, else `error[failed]: the daemon did
  not start: no word from it in time` (it may still come up: `pondlet serve status` says);
  `PONDLET_START_TIMEOUT_MS` changes the 120 s, for a machine where starting a process is slow.
- **Times** printed for a person are local, with the zone said; JSON has UTC milliseconds.

## The team

### `pondlet init`

Write a starter `pondlet.toml` in the workspace folder: a lead and a worker, or one of the
example teams. Never overwrites one.

| Flag | What it does |
|---|---|
| `--name <NAME>` | The workspace's name (default: the folder's name). |
| `--template <NAME>` | Start from an example team instead: `dev-and-reviewer`, `review-team`, `conductor` or `hierarchy` ([getting-started.md](getting-started.md#start-from-an-example-team)). |
| `--list` | List the example teams `--template` takes; writes nothing. |

```console
$ pondlet init
wrote C:\src\review-team\pondlet.toml
next: edit the agents' `run` to the CLIs you have, then
  pondlet check
  pondlet up
$ pondlet init
error[exists]: C:\src\review-team\pondlet.toml already exists
hint: init never overwrites a team file; edit it, or check it
next:
  pondlet check
$ pondlet init --list
TEMPLATE          WHAT IT IS
dev-and-reviewer  a developer and a reviewer, no lead; each turn is reviewed
review-team       lead, developer, reviewer on channels; a review workflow
conductor         the built-in conductor runs a coder and a tester
hierarchy         lead > architect > coder, tester; a writer; two wires
next: pondlet init --template <name>
$ pondlet init --template conductor --name build-bot
wrote C:\src\named\pondlet.toml from the template conductor
next: edit the agents' `run` to the CLIs you have, then
  pondlet check
  pondlet up
```

### `pondlet check`

Validate a team file and print every finding. `PATH` is the team file or a folder holding one
(default: the workspace's). Exit 1 if it has an error. The findings are listed in
[team-file.md](team-file.md#what-check-reports).

```console
$ pondlet check
ok C:\src\review-team\pondlet.toml: 3 agent(s), 4 channel(s), 0 wire(s), 1 workflow(s)
```

It also notes what pondlet adds to an agent's start: for an agent that runs Codex, `note:
reviewer: Codex is started with -c check_for_update_on_startup=false so it opens on its prompt,
not on an update prompt (for this run only; config.toml is not written)`
([state-sources.md](state-sources.md)). `--json` has them as `notes`.

### `pondlet up`

Start the team: every agent that is not running. Refuses a team file that does not pass `check`.
Prints the team as `ls` does, and names any agent that ended at once.

```console
$ pondlet up
started lead, developer, reviewer

review-team  ws-0d545m29  unknown  3 running  …\src\review-team
AGENT      STATE    SOURCE  INBOX  PASTE  PID    LAST
developer  unknown  -       -      -      17356
lead       unknown  -       1 new  -      39584
reviewer   unknown  -       -      -      12112
```

### `pondlet down`

Stop every agent of the team. A run going is ended as `stopped`. Mail and reports are kept.

```console
$ pondlet down
stopped developer, lead, reviewer
```

### `pondlet ls`

The team's agents, one line each: state, where the state came from and how long ago, mail
waiting (`INBOX`), whether the program turned on bracketed paste (`PASTE`), its process id, and
its last report. An agent that has ended shows its exit code.

| Flag | What it does |
|---|---|
| `--all` | Every workspace that is up, not only this folder's. |
| `--watch` | Print again on every change, pushed by the daemon (no polling). With `--json`, one line per change. |

```console
$ pondlet ls
review-team  ws-0d545m29  done  3 running  …\src\review-team
AGENT      STATE  SOURCE   INBOX  PASTE  PID    LAST
developer  done   osc 8s   -      -      17356
lead       done   osc 12s  -      -      39584  report → user: plan written to…
reviewer   done   osc 8s   -      -      12112
```

`ls` is a program reading: it does not count as you having seen a `done` agent.

### `pondlet status`

The workspace, or one agent in detail: its parent, rights, process, paste mode, hooks, briefing,
inbox, and - when mail waits - why it is not being typed (`delivery: waits: …`). Printed as text
for one agent, it counts as you having seen it (`done` becomes `idle`).

| Flag | What it does |
|---|---|
| `--watch` | Print again on every change, pushed by the daemon. |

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

Every line keeps to the width (`COLUMNS`, else the terminal's), as every command's tables
do. A field wider than that is wrapped under its value, a word longer than a line (a path,
a URL) broken across lines, so nothing in it is lost. The agent's latest `report` is shown
whole the same way, up to 6 lines; a longer one ends in `…`, and `pondlet reports --json`
has its whole text. The mail waiting for the agent is a list of one-line summaries, each
cut after a whole word. In a table whose fixed columns are wider than the width (long
names in a narrow box), each row is cut after a word, as any line is.

### `pondlet attach`

An agent's live terminal in yours, to watch and type. Ctrl-] (`0x1d`) detaches and leaves the
agent running; your terminal is put back as it was on every way out. Needs a terminal. The
agent's terminal takes your terminal's size, and attaching counts as having seen it. You only.

```console
$ pondlet attach lead
```

Not for the built-in top agent, which has no terminal.

### `pondlet peek`

An agent's recent screen as plain text, without attaching. The output is interpreted as a
terminal would show it (cursor moves, redraws, the alternate screen), not stripped. For an agent
that has ended, the screen it left.

| Flag | What it does |
|---|---|
| `-n`, `--lines <N>` | How many lines (default: the screen's height). |

```console
$ pondlet peek developer --lines 6
stand-in agent developer
developer> [from #tasks · user] fix the failing test in parser.rs
got: [from #tasks · user] fix the failing test in parser.rs
developer> [from #feedback · user] please also add a test for empty input
got: [from #feedback · user] please also add a test for empty input
developer>
```

## Messages and reports

### `pondlet send`

Put a message in an agent's inbox, or post on a channel (`"#name"`: every listener but you gets
it; in double quotes, because a bare `#` starts a comment in sh and PowerShell, and single quotes
are not quotes in cmd.exe). `--channel name` is the same post with nothing to quote: every word
after it is the message. The delivery rule types it when the agent is free ([concepts.md](concepts.md#inbox-messages-and-the-delivery-rule)).
Your `send` also resumes a run that waits on you. While a run is held by the loop guard
([concepts.md](concepts.md#workflows-and-runs)), your `send` - or the top agent's, while the run
waits on it - goes on with it: the held message is dropped and yours is the next instruction.

During a workflow run, `pondlet send <conductor> "<text>"` hands your text to the built-in top
agent's brain ([top-agent.md](top-agent.md#talking-to-the-conductor)).

| Flag | What it does |
|---|---|
| `--channel <NAME>` | Post on the channel `NAME` (`review` or `#review`) instead of naming an agent: the same as `"#review"`, without quotes. Not with `--raw`. |
| `--raw` | Write the text into the agent's terminal now, as keystrokes, bypassing the inbox. You only. While a message is being delivered, the bytes go right after its Enter. |
| `--enter` | With `--raw`: press Enter after the text. |
| `--escapes` | With `--raw`: interpret `\r \n \t \e \0 \\ \xNN`. |

```console
$ pondlet send lead "write a plan for the parser fix to the board"
message #1 is in lead's inbox, waiting to be typed
$ pondlet send "#feedback" "please also add a test for empty input"
posted on #feedback; 1 listener(s) will get it: developer
$ pondlet send --channel feedback the parser handles empty input now
posted on #feedback; 1 listener(s) will get it: developer
$ pondlet send --raw reviewer hello --enter
typed 6 byte(s) into reviewer
$ pondlet send --raw lead --escapes "\e[A\r"
```

Long text from a file or a pipe: `git diff | pondlet send reviewer -`.

### `pondlet report`

Hand a report up to your parent. **Agents run this**, in their own terminal: pondlet knows the
agent by `PONDLET_TOKEN`. The report reaches the parent's prompt as `[report from <you>]` (you,
the user, get it when the agent has no parent). It sets the agent `done`, and fires its wires at
once - unless its CLI's hooks have been heard from, in which case the wires fire at the end of
the turn ([concepts.md](concepts.md#wires)).

| Flag | What it does |
|---|---|
| `--blocked` | Ask for help: the agent shows `blocked` until someone answers. |

```console
$ pondlet report "tests pass; changed parser.rs; next: review"
$ pondlet report --blocked "which database should the migration target?"
$ pondlet report - built the parser, 14 tests pass
```

Run by you, without an agent's credential:

```console
$ pondlet report done
error[invalid]: `report` is what an agent runs; it names the agent by its credential
hint: pondlet sets PONDLET_TOKEN in each agent's environment when it starts it
next:
  pondlet board append "<your note>"
```

### `pondlet reports`

The reports handed up, oldest first. An agent sees its own, those handed to it and, when it is
privileged, those of the agents below it.

```console
$ pondlet reports
ID  FROM  TO    STATUS    AGE  REPORT
1   lead  user  for-user  12s  plan written to the board
$ pondlet reports developer
no reports yet; agents hand them up with `pondlet report`
```

### `pondlet wait`

Block until a report arrives - from the agents named, or from any you may read. Woken by the
report itself; nothing polls. Exit 0 with the reports, or 5 when the timeout passed with none,
which is not a failure (`--json` says `timed_out`). Reports handed to the waiting agent this way
are marked `read` and not typed into its prompt as well.

| Flag | What it does |
|---|---|
| `--timeout <DUR>` | How long to wait: `30s`, `9m`, `1h` (default `10m`). |

```console
$ pondlet wait developer --timeout 5s
no report in 5s; nothing failed (exit 5)
```

### `pondlet board`

The workspace's status board: one Markdown document, at most 256 KiB. Anyone in the team may
write it.

### `pondlet board show`

Print the board.

```console
$ pondlet board show
# Goal: fix the parser
- [x] failing test found
```

### `pondlet board set`

Replace the board. `-` reads it from stdin.

```console
$ pondlet board set "# Goal: fix the parser"
board set (22 bytes)
$ pondlet board set - < BOARD.md
```

### `pondlet board append`

Add a line to the end. `-` reads it from stdin.

```console
$ pondlet board append "- [x] failing test found"
board appended (47 bytes)
```

## Agents at run time

Agents added at run time are never privileged, are not written into the team file, and count
against `max_agents`. A privileged agent may use these commands on the agents below it.

### `pondlet agent`

Add, remove, stop and start agents while the team is up.

### `pondlet agent add`

Add an agent below you (for the user: below the root, or at the top of a flat team) and start
it. `--like` copies an agent's command line, role, channels and delivery mode; an argument
vector after `--` replaces the command line. Run by an agent, `--like` is held to the **copy
rule**: it may copy only an agent below it, and only if every channel the copy would post on
(`can_send`) or listen to (`listen`) is one it holds itself - otherwise `refused by the copy
rule: …`. You (and a mod) may copy any agent.

| Flag | What it does |
|---|---|
| `--like <AGENT>` | Copy this agent's settings. |
| `--parent <AGENT>` | The new agent's parent (default: you; for the user, the root). |

```console
$ pondlet agent add tester --like developer
added tester (pid 10980)
$ pondlet agent add helper --parent developer -- my-agent --yolo
```

### `pondlet agent rm`

Stop an agent (if running) and remove it. Refused while it has agents below it. Its waiting mail
is cancelled.

```console
$ pondlet agent rm tester
removed tester
$ pondlet agent rm lead
error[invalid]: 'lead' has agents below it (developer, reviewer); remove them first
```

### `pondlet agent stop`

Stop an agent's terminal. It stays in the team; mail waiting for it stays in its inbox.

```console
$ pondlet agent stop tester
stopped tester
```

### `pondlet agent start`

Start a stopped agent again.

```console
$ pondlet agent start tester
started tester (pid 29544)
```

## Workflow runs

### `pondlet run`

Start a run of a workflow: the task is posted on its `enter` channel. One run at a time per
workspace. `-` as the task reads it from stdin.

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
$ pondlet run nope do it
error[not-found]: there is no workflow 'nope' in this team
hint: the workflows are: review
next:
  pondlet check
```

### `pondlet run status`

Where a run is: its state, rounds used, time left, who holds it, what waits, and for an ended
run why it ended. Default: the run going, else the latest.

```console
$ pondlet run status
run-ajeq8d95  review  running
  task      fix the failing test in parser.rs
  route     enters at #tasks, finishes at #approved
  rounds    1 of 6
  time left 44m
  started   2026-12-05 01:45:11 UTC+08:00 (0s ago) by user
  holder    developer (typed into last)
  waiting   mail for developer
```

### `pondlet run stop`

Stop a run: the agents stay up and idle, and the run's waiting mail is cancelled.

| Flag | What it does |
|---|---|
| `--reason <TEXT>` | Why: kept in how the run ended (`stopped by lead: <reason>`). |

```console
$ pondlet run stop run-c3kh1z86
$ pondlet run stop --reason "the reviewer keeps asking for the same change"
```

### `pondlet run let-through`

A run the loop guard held (the same text from the same sender to the same agent twice) goes on,
and the held message is typed once more - a round, like every delivery. Only the person and the
team's top agent may, the top agent only while the run waits on it; anyone else is `refused`
(the top-agent rule). The same loop coming back after that goes to you, not to the top agent.
Instead of letting it through you can send another instruction (`pondlet send`; the held
message is dropped) or stop the run (`pondlet run stop --reason "<why>"`).

```console
$ pondlet run let-through
run-c3kh1z86 goes on; the held message is typed once more (a round)
```

### `pondlet run log`

A run's log as a readable trail, in local time.

```console
$ pondlet run log
run-c3kh1z86  review  finished  (times are local, UTC+08:00)
21:45:08 started   review by user: fix the failing test in parser.rs
21:45:08 posted    user → #tasks: fix the failing test in parser.rs
21:45:08 round     1
21:45:08 typed     into developer (from user)
21:45:09 posted    developer → #review: change ready: parser.rs fixed, 14 tests pass
21:45:09 round     2
21:45:09 typed     into reviewer (from developer)
21:45:09 posted    reviewer → #approved: approved: the change is safe to merge
21:45:09 ended     finished: reviewer posted on #approved: approved: the change is safe to merge
```

## The top agent

### `pondlet skill`

The skill that teaches an agentic tool to lead or work in a team ([top-agent.md](top-agent.md#the-skill)).

### `pondlet skill print`

Write the skill (`SKILL.md`) to stdout.

| Flag | What it does |
|---|---|
| `--tool <NAME>` | Also say, on stderr, where this tool reads it; stdout stays the skill alone, the same for every tool. With `--json`, `installs_to` names this tool's file only (without `--tool`, every default one). |

```console
$ pondlet skill print --tool claude --json
```

### `pondlet skill install`

Put the skill where agent tools read project skills: by default
`.agents/skills/pondlet/SKILL.md` and `.claude/skills/pondlet/SKILL.md` in the workspace folder.
Says which files it wrote; running it again changes nothing.

| Flag | What it does |
|---|---|
| `--tool <NAME>` | Only the folder this tool reads. The tools are in [top-agent.md](top-agent.md#which-folder-each-tool-reads). |
| `--global` | Install under your home directory instead of the project. |

```console
$ pondlet skill install
created C:\src\review-team\.agents\skills\pondlet\SKILL.md
  read by codex, opencode, gemini, goose, qwen, copilot, amp, antigravity, droid
created C:\src\review-team\.claude\skills\pondlet\SKILL.md
  read by claude
$ pondlet skill install --tool cursor
created C:\src\review-team\.cursor\skills\pondlet\SKILL.md
  read by cursor
```

## Screens

### `pondlet tui`

The team on one screen ([tui.md](tui.md)). Needs a terminal, except with `--snapshot`. It never
starts the daemon.

| Flag | What it does |
|---|---|
| `--snapshot` | Print one frame from live data as text and exit. Needs no terminal, starts no daemon, sends nothing, and counts as nobody looking. |
| `--size <WxH>` | The snapshot's size, `COLSxROWS` (default `110x30`). |
| `--layout <ID>` | Draw this layout instead of the active one; a template's id draws the template without copying it. |
| `--ansi` | The snapshot with its colours (ANSI escape sequences). |
| `--tab <N>` | The snapshot's tab of the layout, from 1. |
| `--select <AGENT>` | Select this agent first. |
| `--press <KEYS>` | The snapshot after these keys (`\t` tab, `\r` enter, `\e` esc). Nothing they would do is sent. |

```console
$ pondlet tui --snapshot --size 80x24
$ pondlet tui --snapshot --press "?"
```

### `pondlet page`

Serve the page - the team in a browser on this machine - and print, and open, a one-time
sign-in address ([page.md](page.md)). Running it again prints a new address. Starts the daemon
if needed; a daemon serving the page does not stop by itself.

| Flag | What it does |
|---|---|
| `--port <N>` | Listen on this port (default: the one it had, else one the system picks). |
| `--no-open` | Print the address; do not open a browser. |

```console
$ pondlet page --port 7741 --no-open
serving the page at http://127.0.0.1:7741/
  sign in    http://127.0.0.1:7741/#k=7548208ada395d7bb4e30ad5d438b1ae2810000d31f8e97b784f4e031f04df6d
             once, within 60 s; `pondlet page` prints a new address
  listening  127.0.0.1:7741 and [::1]:7741 (this machine only)
next:
  pondlet page stop
```

### `pondlet page status`

Is the page served, where, and to how many browsers? Exit 0 served, 3 not.

```console
$ pondlet page status
served at http://127.0.0.1:55666/
  listening  127.0.0.1:55666 and [::1]:55666
  signed in  0 browser(s); 0 page(s) open
  since      0s ago
next:
  pondlet page          a new sign-in address
  pondlet page stop
```

### `pondlet page stop`

Stop serving the page: open pages close, every sign-in ends, the port is freed.

```console
$ pondlet page stop
stopped the page; 0 page(s) closed, every sign-in ended, port 55666 free
```

## Layouts

### `pondlet layout`

Layouts: how the TUI and the page arrange their panels ([layouts.md](layouts.md)). A
workspace's layouts win over yours, which win over the built-in ones. The templates (`focus`,
`pair`, `review`, `dashboard`) stand apart until `layout apply` copies one into yours
([layouts.md](layouts.md#templates)).

### `pondlet layout list`

Every layout, where it comes from, what it shadows, and which is active (`*`); then the
templates, `+` marking one you have copied.

```console
$ pondlet layout list
   ID        FROM      TABS  NAME
*  focus     user      2     Focus - One agent's terminal as large as it gets…
   overview  built-in  2     Overview - The team as a tree, the selected…
   runs      built-in  1     Runs - A workflow run as it goes: the tree and the…
   wall      built-in  2     Wall - Four agents' screens at once (the first…
* the active layout; change it with `pondlet layout apply <id>`

   TEMPLATE   TABS  NAME
+  focus      2     Focus - One agent's terminal as large as it gets beside a…
   pair       1     Pair - The top agent's terminal beside the selected agent's…
   review     1     Review - For the person reviewing: the selected agent's…
   dashboard  1     Dashboard - The tree beside two mod panels: the example…
templates are not in the L cycle until applied: `pondlet layout apply <id>`
copies one into yours and makes it active (+ already copied);
`pondlet tui --layout <id>` tries one without copying it
```

### `pondlet layout show`

One layout - or a template - as an outline of its tabs, splits and panes.

```console
$ pondlet layout show overview
overview  Overview  (built-in)  active
The team as a tree, the selected agent's screen, its inbox; a second tab for runs, the board and the log

tab 1: agents (agents)
  row (side by side) 38% / 62%
    pane: tree
    column (stacked) 62% / 38%
      pane: terminal(agent=@selected)
      pane: inbox* | board

tab 2: team (team)
  row (side by side) 55% / 45%
    pane: runs
    column (stacked) 50% / 50%
      pane: board
      pane: log
$ pondlet layout show focus
focus  Focus  (template)
One agent's terminal as large as it gets beside a slim tree; a second tab shows the terminal alone

tab 1: focus (focus)
  row (side by side) 28% / 72%
    column (stacked) 100%
      pane: tree
    pane: terminal(agent=@selected)

tab 2: full (full)
  pane: terminal(agent=@selected)

a template: `pondlet layout apply focus` copies it into yours and makes it active
```

### `pondlet layout export`

Print a layout (or a template) as its JSON file, or write it to a file.

| Flag | What it does |
|---|---|
| `--out <FILE>` | Write it to this file. Never over an existing one. |

```console
$ pondlet layout export runs --out my-runs.json
wrote my-runs.json (1621 bytes)
next: edit it, then `pondlet layout import my-runs.json`
```

### `pondlet layout apply`

Make a layout the one the TUI and the page draw. It only records the choice: no agent is
stopped, restarted, resized or signalled. A template is first copied into your layouts (unless
you have a layout of that id already), and is yours from then on. A running daemon is told
(`layouts-changed`; none is started), so an open TUI switches to the layout at once and open
pages list a copied template; with no daemon running, a TUI follows when it next wakes (its
minute, or its window getting the focus). On the page, `L` opens a chooser that tries a
template in that tab without copying it, or adds it to your layouts as this command does.

```console
$ pondlet layout apply wall
wall is the active layout (Wall). An open TUI switches to it at once; no agent's terminal was touched.
$ pondlet layout apply focus
copied the template focus to C:\src\config\layouts\focus.json: it is one of your layouts now
(edit it there; `pondlet layout rm focus` removes it)
focus is the active layout (Focus). An open TUI switches to it at once; no agent's terminal was touched.
```

### `pondlet layout import`

Check a layout file and copy it into your layouts (or the workspace's).

| Flag | What it does |
|---|---|
| `--workspace` | Into the workspace's `.pondlet/layouts/`, to commit and share. |
| `--force` | Replace a layout of the same id there. |

```console
$ pondlet layout import my-runs.json
imported runs to C:\src\config\layouts\runs.json (it wins over the built-in one)
next: pondlet layout apply runs
$ pondlet layout import ../with-mod.json --workspace
imported with-mod to C:\src\review-team\.pondlet\layouts\with-mod.json (it wins over the user one)
next: pondlet layout apply with-mod
```

### `pondlet layout rm`

Remove one of your layouts (or, with `--workspace`, the workspace's). Built-in layouts cannot be
removed; removing yours of a built-in's id brings the built-in back. A template's copy is removed
like any layout of yours; a template itself cannot be.

| Flag | What it does |
|---|---|
| `--workspace` | Remove the workspace's layout of that id. |

```console
$ pondlet layout rm runs
removed C:\src\config\layouts\runs.json; 'runs' is now the built-in one
$ pondlet layout rm overview
error[not-found]: there is no user layout 'overview' to remove
hint: built-in layouts are part of pondlet and cannot be removed; to stop seeing it, apply another one
next:
  pondlet layout apply runs
  pondlet layout list
$ pondlet layout rm focus
error[not-found]: there is no user layout 'focus' to remove
hint: templates are part of pondlet; only a copy `layout apply` made can be removed, and there is none
next:
  pondlet layout list
```

## Mods

### `pondlet mod`

Mods: actions, event hooks and panels, each a command run with a credential that carries only
the permissions its manifest declares ([mods.md](mods.md)). `install`, `update`, `remove` and
`events` are yours alone: they are refused under any credential. `context` is the other way
round: it is for a mod's own commands. Four working mods are in `examples/mods/`
([mods.md](mods.md#example-mods)).

### `pondlet mod new`

Write a small working example mod into a new folder.

```console
$ pondlet mod new my-mod
wrote a working example mod 'my-mod' in C:\src\my-mod:
  pondlet-mod.toml      the manifest: one action, one event, one panel
  hello.cmd / hello.sh  what they run (Windows / Unix), no other tool needed
next: pondlet mod install C:\src\my-mod
```

### `pondlet mod install`

Install a mod from a folder or from `owner/repo[@ref]` on GitHub. It prints every command the mod
can run and every permission its credential gets, then asks. A folder is copied, never linked;
`owner/repo` is fetched with the system's `git` at the ref, and the commit is recorded. With no
terminal and no `--yes` it refuses. Nothing of the mod runs at install.

| Flag | What it does |
|---|---|
| `--workspace` | Install for this workspace only (`.pondlet/mods/`); it wins over yours. |
| `--yes` | Install without asking (read what it runs first). |

```console
$ pondlet mod install ../my-mod --yes
```

The whole screen is in [mods.md](mods.md#installing-is-the-trust-decision).

### `pondlet mod list`

The mods installed here (the workspace's, then yours) and whether each can run.

```console
$ pondlet mod list
MOD     VERSION  SCOPE  PERMISSIONS       EVENTS  STATUS
my-mod  0.1.0    user   read,board:write  off     ok
```

### `pondlet mod update`

Fetch (or copy) installed mods again from where they came from. It shows what changed, and asks
again when the mod would run more commands or hold more permissions than before. When anything
of the mod changed its event hooks go off, and it says so and names `pondlet mod events <id> on`.
Without an id: every mod.

| Flag | What it does |
|---|---|
| `--yes` | Accept without asking. |

```console
$ pondlet mod update my-mod --yes
my-mod 0.1.0: up to date
```

### `pondlet mod remove`

Remove a mod: its lock entry first (nothing of it runs after that), then its files. Its state
folder is deleted with `--yes` or after you say so; its settings folder is kept.

| Flag | What it does |
|---|---|
| `--workspace` | Remove the workspace's mod of that id. |
| `--yes` | Also delete its state folder without asking. |

```console
$ pondlet mod remove my-mod
removed my-mod: deleted C:\src\config\mods\my-mod
  kept its state C:\src\config\mods-state\my-mod (delete it yourself, or remove with --yes)
  kept its settings C:\src\config\mods-config\my-mod (yours; a reinstall uses them)
```

### `pondlet mod run`

Run a mod's action once and print what it printed. It runs in the most specific context the
action declares that you give: `--agent` (agent), `--run` (run), the workspace, or `--global`.

| Flag | What it does |
|---|---|
| `--agent <AGENT>` | Run it for this agent. |
| `--run <RUN>` | Run it for this run (default: the one going). |
| `--global` | Run it with no workspace. |

```console
$ pondlet mod run my-mod/hello
board appended (67 bytes)
```

### `pondlet mod panel`

Run a mod's panel once and print its output.

| Flag | What it does |
|---|---|
| `--global` | Run it with no workspace. |

```console
$ pondlet mod panel my-mod/team
hello from my-mod - the team, as ls says it:
review-team  ws-dhrv5px7  done  3 running  …\src\review-team
AGENT      STATE  SOURCE   INBOX  PASTE  PID    LAST
developer  done   osc 40s  -      -      34116
lead       done   osc 59s  -      -      29164  report → user: plan written to…
reviewer   done   osc 28s  -      -      32976
```

### `pondlet mod events`

Turn a mod's event hooks `on` or `off`. They are off at install.

| Flag | What it does |
|---|---|
| `--workspace` | The workspace's mod of that id. |

```console
$ pondlet mod events my-mod on
my-mod's event hooks are on: each matching event runs its command, one at a time, queued
```

### `pondlet mod context`

For a mod's own commands: what they were run for. It reads `PONDLET_CONTEXT_JSON` (with
`PONDLET_EVENT_JSON` under `event`, when an event runs the command) and prints all of it as
JSON, one value by its dotted path, a line, or runs a program with values filled into its
arguments. It talks to no daemon ([mods.md](mods.md#reading-the-context-pondlet-mod-context)).

| Flag | What it does |
|---|---|
| `--format <TEXT>` | Print this line with each `{key}` filled in (`{{` and `}}` are braces); a missing key is empty. |
| `--run` | Run the program after `--` directly (no shell), each `{key}` filled into the argument it is in, so a value with spaces or quotes stays one argument. Exits with the program's exit code. Never give it a program that parses its arguments as a command again (`cmd /c`, `sh -c`, a `.cmd` file): an agent's text in a value would be run ([mods.md](mods.md#reading-the-context-pondlet-mod-context)). |

A `KEY` (such as `agent.name`) prints one value; a missing one is `not-found`. With a sample
context of an `agent.blocked` event for `reviewer`:

```console
$ pondlet mod context agent.name
reviewer
$ pondlet mod context --format "{agent.name} is {event.state}: {agent.message}"
reviewer is blocked: which database should the migration target?
$ pondlet mod context --run -- git -C {workspace.dir} status --short
?? notes.md
?? pondlet.toml
$ pondlet mod context agent.nope
error[not-found]: the context has no 'agent.nope'
hint: `mod context` alone prints all of it
next:
  pondlet mod context
```

Outside a mod's command:

```console
$ pondlet mod context
error[not-found]: PONDLET_CONTEXT_JSON is not set: `mod context` is for a mod's own commands
hint: the daemon sets it when it runs a mod's action, event or panel
next:
  pondlet mod run <mod>/<action>
```

## KohakuTerrarium

### `pondlet graduate`

Write the team as a KohakuTerrarium package ([graduate.md](graduate.md)). Needs no daemon, no
network and no KohakuTerrarium. The team file must pass `check`.

| Flag | What it does |
|---|---|
| `--to <TARGET>` | `kt`, the only target. |
| `--out <DIR>` | The package folder (default: `graduate/kt/<team>` in the workspace); must stay inside the workspace. |
| `--force` | Write into a folder that is not empty: files of the same name are written over, nothing is deleted. |

```console
$ pondlet graduate --to kt --out graduate/kt/review-team --force
```

## The daemon

### `pondlet serve`

The daemon: start, status, stop, restart, logs.

### `pondlet serve start`

Start the daemon. One that is already running is success. A daemon started this way never stops
by itself; one that a command started on demand is kept from then on.

```console
$ pondlet serve start
started
  pid       31228
  version   0.0.1 (protocol 1)
  endpoint  \\.\pipe\pondlet-e09ec49da0973562
  log       C:\src\config\serve.log
  since     0s ago (never exits on idleness)
  agents    0 running in 0 workspace(s)
  ready in  2.4 ms in the daemon; 20 ms here, process creation included
```

### `pondlet serve status`

Is it running? Exit 0 running, 3 stopped, 4 stale (a state file nothing answered for, which it
removes and says so). Liveness is a connection to the daemon, not a process id. A state file is
removed only when no daemon holds the daemon lock; when one does but does not answer yet, it is
starting (or stopping): `starting`, exit 3, and nothing is removed. A daemon that is stopping is
waited for (at most 30 s) rather than reported.

```console
$ pondlet serve status
running
  pid       14784
  version   0.0.1 (protocol 1)
  endpoint  \\.\pipe\pondlet-e09ec49da0973562
  log       C:\src\config\serve.log
  since     4s ago (started on demand; exits when idle)
  agents    3 running in 1 workspace(s)
```

### `pondlet serve stop`

Stop it: every agent of every workspace is stopped first. After the timeout the daemon's process
tree is ended.

| Flag | What it does |
|---|---|
| `--timeout <SECONDS>` | How long to wait for a graceful stop (default 60). |

```console
$ pondlet serve stop
stopped (pid 31228)
```

### `pondlet serve restart`

Stop, then start. Every agent is stopped; bring teams back with `pondlet up`.

| Flag | What it does |
|---|---|
| `--timeout <SECONDS>` | As for `stop` (default 60). |

```console
$ pondlet serve restart
stopped (pid 14784)
started
  pid       33852
  version   0.0.1 (protocol 1)
  endpoint  \\.\pipe\pondlet-e09ec49da0973562
  log       C:\src\config\serve.log
  since     0s ago (never exits on idleness)
  agents    0 running in 0 workspace(s)
  ready in  1.9 ms in the daemon; 10 ms here, process creation included
```

### `pondlet serve logs`

The daemon's log: every agent started and stopped, every delivery, every refusal with who asked
and the rule. Control characters in a line (a mod's stderr can hold escape sequences) are shown
as `\xNN`, never sent to your terminal; `--json` carries each line as it is. The log is not
protected from an agent or a mod: without `-f` the file is read directly, and `-f` connects
without a credential, so both work from an agent's terminal, as anything running as you can read
the file. (The daemon refuses its follow request only to a connection that presents an agent's
or a mod's credential.) A follower that stops reading - `serve logs -f | less`, paused - is held to 1,024 lines behind: it is told
how many it missed.

| Flag | What it does |
|---|---|
| `-f`, `--follow` | Keep printing new lines as the daemon writes them (pushed, not polled). |
| `-n`, `--lines <N>` | How many lines to print first (default 50). |

```console
$ pondlet serve logs -n 12
2026-12-04T13:45:22.478Z [31228] ws-dhrv5px7: #approved from reviewer to 0 listener(s)
2026-12-04T13:45:32.808Z [31228] ws-dhrv5px7/tester: hooks not installed: pondlet has no hooks for 'powershell'; it has hooks for claude, codex, gemini, qwen, droid only: set hooks = "<tool>" if the program is one of those under another name
2026-12-04T13:45:32.817Z [31228] ws-dhrv5px7/tester: started in t-4
2026-12-04T13:45:32.817Z [31228] ws-dhrv5px7/tester: added by user below lead
2026-12-04T13:45:32.845Z [31228] ws-dhrv5px7/tester: t-4 ended (stopped)
2026-12-04T13:45:32.845Z [31228] ws-dhrv5px7/tester: stopped by user
2026-12-04T13:45:32.863Z [31228] ws-dhrv5px7/tester: hooks not installed: pondlet has no hooks for 'powershell'; it has hooks for claude, codex, gemini, qwen, droid only: set hooks = "<tool>" if the program is one of those under another name
2026-12-04T13:45:32.871Z [31228] ws-dhrv5px7/tester: started in t-5
2026-12-04T13:45:32.871Z [31228] ws-dhrv5px7/tester: started by user
2026-12-04T13:45:32.899Z [31228] ws-dhrv5px7/tester: t-5 ended (stopped)
2026-12-04T13:45:32.899Z [31228] ws-dhrv5px7/tester: removed by user
2026-12-04T13:45:33.252Z [31228] ws-dhrv5px7: #approved from reviewer to 0 listener(s)
```

## Commands you do not type

Three commands are hidden from `--help`: `pondlet hook <tool> <event>`, which an agent CLI's hook
runs ([state-sources.md](state-sources.md#pondlet-hook)), `pondlet serve run`, which is what
`serve start` launches, and `pondlet dev-pty [--seconds N] [--send TEXT] -- <program> <args…>`,
a developer's check that runs a program in the built-in terminal backend.
