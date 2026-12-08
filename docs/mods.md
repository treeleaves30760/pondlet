---
description: "A pondlet mod is a folder with a manifest that adds actions, event hooks and panels, run as you with a credential that carries only the permissions it declares."
---

# Mods

A **mod** is a folder with a manifest, `pondlet-mod.toml`, and the files its commands use. It can
add three things:

- **actions** - a command run once when you ask (`pondlet mod run`, or `M` in the TUI and on the page);
- **event hooks** - a command run once per matching event, after you turn its events on;
- **panels** - a command whose output a layout shows, run while someone looks at it.

Every command is an argument vector (never a shell line) run as you, in the mod's folder, with a
**credential that carries only the permissions the manifest declares**, within the one workspace
it runs for. Installing a mod is the trust decision: the install screen shows every command line
it can run and every permission, and nothing of it runs until you use it.

## A first mod, line by line

`pondlet mod new` writes a working example:

```console
$ pondlet mod new my-mod
wrote a working example mod 'my-mod' in C:\src\my-mod:
  pondlet-mod.toml      the manifest: one action, one event, one panel
  hello.cmd / hello.sh  what they run (Windows / Unix), no other tool needed
next: pondlet mod install C:\src\my-mod
```

Its manifest:

```toml mod
# A pondlet mod: one action, one event, one panel. Edit freely; then
# `pondlet mod install <this folder>` shows what it runs and asks.
id = "my-mod"
name = "my-mod"
version = "0.1.0"
description = "A small working example: an action, an event hook and a panel"
min_pondlet_version = "0.0.1"
# What the commands' credential may do; ask for no more than they need.
permissions = ["read", "board:write"]

[[actions]]
id = "hello"
title = "Say hello on the board"
description = "Appends a line to the workspace's board"
contexts = ["workspace", "agent"]
command = { windows = ['cmd', '/d', '/c', '.\hello.cmd', 'action'], unix = ['sh', './hello.sh', 'action'] }

# Off until `pondlet mod events my-mod on`; then one run per event, queued.
[[events]]
on = "agent.reported"
command = { windows = ['cmd', '/d', '/c', '.\hello.cmd', 'event'], unix = ['sh', './hello.sh', 'event'] }

[[panels]]
id = "team"
title = "The team, as ls says it"
command = { windows = ['cmd', '/d', '/c', '.\hello.cmd', 'panel'], unix = ['sh', './hello.sh', 'panel'] }
render = "text"
refresh = "interval:15"
```

- `id` names the mod everywhere: `my-mod/hello` is its action, `my-mod/team` its panel. `name`,
  `version` and `description` are what the install screen and `mod list` show.
- `min_pondlet_version` refuses to install or run on an older pondlet.
- `permissions` are what the commands' credential may do. The action appends to the board
  (`board:write`); the panel runs `pondlet ls` (`read`); the event hook only writes a file in its
  own state folder, which needs no permission.
- The action applies in two `contexts`: to a workspace, and to one agent (`M`, in the TUI and on
  the page, offers it with an agent selected).
- Each `command` names one argument vector for Windows and one for macOS and Linux, because
  `cmd.exe` and `sh` are on every machine pondlet runs on. `.\hello.cmd` and `./hello.sh` are
  files inside the mod's folder.
- The event hook runs on `agent.reported`, once per report, after you turn events on.
- The panel's output is plain `text`, run again every 15 s while someone looks at it.

`hello.sh` (and `hello.cmd`, the same in `cmd.exe`) calls pondlet itself through `PONDLET_BIN`,
with the mod's own credential in `PONDLET_TOKEN`:

```sh
case "$1" in
  action)
    # Needs the board:write permission.
    exec "$PONDLET_BIN" board append "- hello from $PONDLET_MOD_ID"
    ;;
  event)
    # Needs no permission: it only writes into its own state folder.
    mkdir -p "$PONDLET_MOD_STATE_DIR"
    printf '%s\n' "$PONDLET_EVENT_JSON" >> "$PONDLET_MOD_STATE_DIR/events.log"
    ;;
  panel)
    # Needs the read permission.
    echo "hello from $PONDLET_MOD_ID - the team, as ls says it:"
    exec "$PONDLET_BIN" ls
    ;;
esac
```

Install it, then use it (these ran on Windows, through `hello.cmd`):

```console
$ pondlet mod install ../my-mod --yes
$ pondlet mod run my-mod/hello
board appended (67 bytes)
$ pondlet mod panel my-mod/team
hello from my-mod - the team, as ls says it:
review-team  ws-dhrv5px7  done  3 running  …\src\review-team
AGENT      STATE  SOURCE   INBOX  PASTE  PID    LAST
developer  done   osc 40s  -      -      34116
lead       done   osc 59s  -      -      29164  report → user: plan written to…
reviewer   done   osc 28s  -      -      32976
$ pondlet mod events my-mod on
my-mod's event hooks are on: each matching event runs its command, one at a time, queued
```

After the next report, the event hook had written this line to its state folder:

```json
{"agent":"lead","at_ms":1796391967774,"blocked":false,"event":"agent.reported","report":2,"text":"plan written to the board","to":"user","truncated":false,"workspace":{"dir":"C:\\src\\review-team","id":"ws-dhrv5px7","name":"review-team"}}
```

To show the panel in the TUI and on the page, name it in a layout: `{"panel": "my-mod/team"}`
([layouts.md](layouts.md#the-file) has the whole file and the frame it draws).

## Example mods

Four small mods come with pondlet's source, in [`examples/mods/`](../examples/mods), each with
a README. Each shows one idea and asks for the least permission that works. Each has a `.cmd`
half for Windows and a `.sh` half for macOS and Linux, needs nothing but `pondlet` (`changes`
also uses `git` when it is there), and reads what it was run for through
[`pondlet mod context`](#reading-the-context-pondlet-mod-context).

<!-- keys: example-mods -->
| Mod | What it is | Permission, and why | README |
|---|---|---|---|
| `changes` | a panel: `git status` of the team's folder | none: it never talks to the daemon | [README](../examples/mods/changes/README.md) |
| `digest` | a panel: every agent and every report in one scroll | `read`: it runs `ls` and `reports` | [README](../examples/mods/digest/README.md) |
| `nudge` | an action on one agent: asks it for a standup | `send`: one message into that agent's inbox | [README](../examples/mods/nudge/README.md) |
| `on-blocked` | an event hook: a blocked agent's question goes on the board | `board:write`: one line appended; `read`: an event hands it the agent's question only with it | [README](../examples/mods/on-blocked/README.md) |

`digest/team` and `changes/files` are the two panels of the
[`dashboard` layout template](layouts.md#dashboard).

Install them from the root of pondlet's source (the path is a folder; each is copied into your
config, so they work in every workspace afterwards):

```console
$ pondlet mod install examples/mods/changes --yes
$ pondlet mod install examples/mods/digest --yes
$ pondlet mod install examples/mods/nudge --yes
$ pondlet mod install examples/mods/on-blocked --yes
$ pondlet mod list
MOD         VERSION  SCOPE  PERMISSIONS       EVENTS  STATUS
changes     1.0.0    user   -                 -       ok
digest      1.0.0    user   read              -       ok
nudge       1.0.0    user   send              -       ok
on-blocked  1.0.0    user   read,board:write  off     ok
```

The output below is from a stand-in team (`lead` with `developer` and `reviewer` below it) in a
git repository with two new files.

### `changes`: a panel with no permission

```console
$ pondlet mod panel changes/files
review-team: git status in C:\src\review-team
## master
?? notes.md
?? pondlet.toml
```

It asks the context for the team's folder (`{workspace.dir}`) and hands it to git as one
argument with `mod context --run`. With nothing changed it adds
`nothing changed since the last commit`; without git, `git is not installed or not on PATH`;
outside a repository, `not a git repository`. Any request it made to the daemon would be
refused: its credential carries nothing. It refreshes every 15 s while it is on screen.

### `digest`: a panel that reads the team

```console
$ pondlet mod panel digest/team
review-team  ws-htnra96j  idle  3 running  …\src\review-team
AGENT      STATE  SOURCE  INBOX  PASTE  PID    LAST
developer  idle   osc 4s  -      -      30624
lead       idle   osc 4s  -      -      33464
reviewer   idle   osc 4s  -      -      25976

reports, newest last:
no reports yet; agents hand them up with `pondlet report`
```

`ls`, then `reports`: `read` is all that takes. It can read only the team the panel is shown
for (the workspace rule), and cannot send, write the board, start a run or touch an agent. It
refreshes every 30 s while it is on screen.

### `nudge`: an action on one agent

```console
$ pondlet mod run nudge/standup --agent developer
message #1 is in developer's inbox, waiting to be typed
```

The agent then gets, when the delivery rule lets it (as `pondlet peek developer` showed it, on
one line here):

```text
developer> [from mod:nudge] Standup, please: what is done, what you are on now, and what is in your way. Answer with pondlet report, then carry on.
```

It declares the `agent` context only, so it runs for one agent and never for a whole team:

```console
$ pondlet mod run nudge/standup
error[invalid]: nudge/standup applies to: agent; this request has no agent
hint: an agent context needs --agent, a run context a run, a workspace context a team that is up
```

In the TUI or on the page, select an agent and press `M`, or bind a key in
`<config>/mods/keys.toml` (`[keys]` `N = "nudge/standup"`; see
[tui.md](tui.md#keys-for-mod-actions)): the binding works in both.

### `on-blocked`: an event hook

Off at install, like every event hook:

```console
$ pondlet mod events on-blocked on
on-blocked's event hooks are on: each matching event runs its command, one at a time, queued
```

When the stand-in `reviewer` reported `--blocked "which database should the migration target?"`,
the board got:

```console
$ pondlet board show
- [ ] reviewer is blocked: which database should the migration target?
```

The agent's name comes from the event (`{event.agent}`), its question from the agent context the
hook runs in (`{agent.message}`). `board:write` lets it append that line; `read` is what makes an
event hand it the question at all (an event gives a mod without `read` no agent's text, see
[Events](#events)). It cannot send or touch an agent.

## The manifest

`pondlet-mod.toml`, at most 64 KiB. An unknown key is an error, and every error is listed with
the file and the key path (`pondlet-mod.toml: actions[1].command[0]: …`).

Strings are at most 200 characters with no control characters, and no word of a command may hold
one either (the install screen shows every word before you say yes; an escape sequence or a
carriage return could redraw that line). Ids are lower-case letters,
digits and `-`, starting with a letter or digit: a mod's id 2 to 40 characters, an action's or a
panel's 1 to 40, unique within their kind. At most 64 entries of each kind.

<!-- keys: manifest -->
| Key | Type | Default | What it is |
|---|---|---|---|
| `id` | string | required | The mod's id. |
| `name` | string | required | Shown at install and in lists. |
| `version` | string | required | `MAJOR.MINOR.PATCH` (anything after `-` or `+` is ignored when comparing). |
| `description` | string | none | One line about it. |
| `min_pondlet_version` | string | none | The oldest pondlet it installs and runs on. |
| `platforms` | array of strings | every platform | Any of `windows`, `macos`, `linux`; not empty if given. Checked at install and at every run. |
| `permissions` | array of strings | `[]` | What its commands' credential may do ([below](#permissions)). |
| `actions` | array of tables `[[actions]]` | `[]` | |
| `events` | array of tables `[[events]]` | `[]` | |
| `panels` | array of tables `[[panels]]` | `[]` | |

### `[[actions]]`

<!-- keys: action -->
| Key | Type | Default | What it is |
|---|---|---|---|
| `id` | string | required | `pondlet mod run <mod>/<id>`. |
| `title` | string | required | What the TUI's `M` list shows. |
| `description` | string | none | |
| `contexts` | array of strings | `["workspace"]` | Where it applies ([below](#contexts)); not empty if given. |
| `command` | command | required | What it runs. |
| `timeout` | integer | `30` | Seconds, 1 to 600; then its whole process tree is ended. |

### `[[events]]`

<!-- keys: event -->
| Key | Type | Default | What it is |
|---|---|---|---|
| `on` | string | required | The event ([below](#events)). |
| `command` | command | required | What it runs. |
| `timeout` | integer | `30` | Seconds, 1 to 600. |

### `[[panels]]`

<!-- keys: mod-panel -->
| Key | Type | Default | What it is |
|---|---|---|---|
| `id` | string | required | A layout names it `<mod>/<id>`. |
| `title` | string | required | Shown in the panel's border. |
| `command` | command | required | What it runs; its stdout is the panel. |
| `render` | string | `"text"` | How the output is drawn ([below](#panels)). |
| `refresh` | string | `"manual"` | `"manual"`: when first looked at, and on `r`. `"interval:N"`: also every N seconds (5 to 86400) while someone looks at it. |
| `timeout` | integer | `30` | Seconds, 1 to 600. |

### A command

A command is an argument vector - `["sh", "./run.sh", "x"]` - the same on every platform, or a
table with one for each:

<!-- keys: command -->
| Key | Type | What it is |
|---|---|---|
| `windows` | array of strings | The argument vector on Windows. |
| `unix` | array of strings | The argument vector on macOS and Linux. |

A string is refused: nothing runs through a shell. A program named with a relative path that
holds a separator (`./run.sh`, `.\run.cmd`) is the mod's own file, resolved inside its folder;
`..` is refused. Other programs (`sh`, `cmd`, `git`) are looked up on the `PATH`.

## Running

Every command runs:

- in the mod's folder, with stdin closed, inside a process tree (a job object on Windows, a
  process group elsewhere) that its timeout or the daemon's stop ends whole (a stop waits for it
  to be gone; a daemon killed outright ends it only on Windows);
- with every `PONDLET_*` variable of the daemon's own environment removed, and these set:

| Variable | What it holds |
|---|---|
| `PONDLET_TOKEN` | the credential for this one run, carrying only the manifest's permissions |
| `PONDLET_SOCKET`, `PONDLET_CONFIG_DIR` | where the daemon is |
| `PONDLET_BIN` | the `pondlet` program itself |
| `PONDLET_MOD_ID`, `PONDLET_MOD_ROOT` | the mod's id and folder |
| `PONDLET_MOD_STATE_DIR` | a folder for the mod's own data: `<config>/mods-state/<id>/`, or for a workspace's mod `<config>/mods-state/<workspace key>/<id>/` |
| `PONDLET_MOD_CONFIG_DIR` | settings you write for it: `<config>/mods-config/<id>/`, or `<workspace>/.pondlet/mods-config/<id>/` |
| `PONDLET_CONTEXT_JSON` | what it runs for ([below](#contexts)) |
| `PONDLET_EVENT`, `PONDLET_EVENT_JSON` | for an event hook: the event's name, and the event |
| `COLUMNS`, `LINES` | for a panel: the size of the largest box showing it ([below](#panels)) |

The output kept is stdout, up to 1 MiB (then cut, saying `[output cut at 1 MiB]`); the tail of
stderr is kept for the line that says why a run failed. A mod should write UTF-8; on Windows,
output that is not valid UTF-8 is read in the system's ANSI code page.

Before every run - an action, a panel and each event alike - the mod's files are compared with
what you installed. A mod whose files changed is not run ("its files changed since it was
installed"; for an event hook, the daemon's log says so, `pondlet serve logs`). The comparison
is a SHA-256 over every file's path, executable bit (on macOS and Linux), size and contents,
`.git` left out; a mod's folder that is a link or a junction, or holds one, is refused. To keep
an event storm cheap, the daemon remembers each file's size, times and identity from the last
time it read the folder whole, and reads it whole again when any of them moved (or the file
changed in the last few seconds, too close for the clock to tell); an unchanged mod costs a walk
of its folder per run, not a read of its files.

What the check cannot do: it reads the files just before the command starts, and the command
reads them again afterwards. A file changed in between - or a file the command's interpreter
loads later, from the mod's folder or from anywhere else (another script it sources, a module
on a search path, a program on the `PATH`) - is not seen by it. It tells you the mod is the one
you said yes to when it starts; it is not a sandbox, and a program running as you can still
change a file during a run.

A mod installed by an older pondlet has its files recorded in a way that could be fooled
(`fnv1a64:` in the lock). It is not run until you look at it again and install it again
(`pondlet mod install <its source>`, the line `mod list` gives); its event hooks are off after
that, until you turn them on.

### Contexts

An action runs in the most specific context it declares that the caller has:
`agent` > `run` > `workspace` > `global`. Panels run in the workspace's context. An event hook
runs in the `agent` context of the agent the event is about (`agent.state_changed`,
`agent.blocked`, `agent.reported`), else in the workspace's.

<!-- keys: contexts -->
| Context | What it runs for | In `PONDLET_CONTEXT_JSON` |
|---|---|---|
| `global` | nothing: no workspace. Its command may make no request about one. | `context` |
| `workspace` | a workspace that is up | `workspace {id, name, dir}` |
| `agent` | one agent of it | also `agent {name, parent, running, state, message}` |
| `run` | a workflow run of it (the one going, else the latest) | also `run {id, workflow, state, task}` |

For an action the JSON also has `mod` and `action`; for an event hook, `mod` and `event` (the
event's name; the event itself is in `PONDLET_EVENT_JSON`). An event hook of a mod without the
`read` permission gets no `agent.message` (the agent's own words; see [Events](#events)).

### Reading the context: `pondlet mod context`

A mod's command needs values out of that JSON, and a `.cmd` file has no way to read JSON, nor to
pass an agent's text through cmd.exe's quoting safely. `pondlet mod context` does it, from the
environment alone (it talks to no daemon and needs no permission). Inside it, the event's own
fields are under `event`.

| Form | What it does |
|---|---|
| `pondlet mod context` | prints the whole context as JSON |
| `pondlet mod context agent.name` | prints one value, by dotted path; a missing one is an error |
| `pondlet mod context --format "{agent.name} is {event.state}"` | prints a line with each `{key}` filled in (missing: empty; `{{` `}}` are braces) |
| `pondlet mod context --run -- <program> <args…>` | runs the program directly, no shell, each `{key}` filled into the argument it stands in, so a value with spaces or quotes stays one argument; exits with the program's code |

With a sample context of an `agent.blocked` event for `reviewer`:

```console
$ pondlet mod context agent.name
reviewer
$ pondlet mod context --format "{agent.name} is {event.state}: {agent.message}"
reviewer is blocked: which database should the migration target?
$ pondlet mod context --run -- git -C {workspace.dir} status --short
?? notes.md
?? pondlet.toml
```

**Hand a value to a program, never to a shell.** `--run` gives each value to the program as
one argument; that is only safe if the program does not parse its arguments as a command line
again. `cmd /c …`, `sh -c …`, `powershell -Command …` and a `.cmd` or `.bat` file all do:
with `{agent.message}` or `{event.text}` in them, an agent that writes `hi&calc` (or
`$(rm -rf ~)`) runs that command, as you. Pass the value to a program that takes it as data -
`git`, `pondlet` itself (`--run -- "%PONDLET_BIN%" board append "{agent.message}"`), your own
executable. In `sh`, reading it into a quoted variable is safe too
(`msg="$("$PONDLET_BIN" mod context agent.message)"`, then `"$msg"`); in `cmd.exe` nothing is:
a `%variable%` holding `&` runs what follows it, so a `.cmd` hands values on with `--run` only.

The example mods below use it for everything they read. `on-blocked`'s whole Windows half is
one line:

```text
"%PONDLET_BIN%" mod context --run -- "%PONDLET_BIN%" board append "- [ ] {event.agent} is blocked: {agent.message}"
```

### Events

Event hooks are **off** at install; `pondlet mod events <id> on` turns them on. With no mod's
events on, the daemon does nothing for them at all. With some on, one thread reads the daemon's
changes after they are published (never in their way) and queues the events per mod: at most 16
wait, a repeat of the same agent's state replaces the one waiting, and beyond 16 an event is
dropped and counted. Each mod's events run one at a time.

<!-- keys: events -->
| Event | When | Fields besides `event`, `workspace`, `at_ms` |
|---|---|---|
| `agent.state_changed` | an agent's state changed | `agent`, `state`, `previous`, `source` |
| `agent.blocked` | an agent became `blocked` (sent with its `agent.state_changed`) | `agent`, `state`, `previous`, `source` |
| `agent.reported` | an agent reported | `agent`, `to`, `report` (its id), `text` (cut at 8 KiB), `truncated`, `blocked` |
| `message.delivered` | a message was confirmed delivered | `message` (its id), `to`, `from`, `via`, `status`, `briefing` |
| `message.queued` | a message was put in an inbox, to wait until it can be typed (not a failed delivery) | `message`, `to`, `from`, `via`, `status`, `briefing` |
| `run.started` | a workflow run started | `run`, `workflow`, `task` |
| `run.finished` | a run ended, however it ended | `run`, `state`, `reason`, `workflow` |
| `workspace.opened` | `up` brought the workspace up | |

**An event hands a mod what an agent or you wrote only if it holds `read`.** Without it, the
event carries its kind, who and when, and none of what was written: no `text` or `truncated`
(`agent.reported`), no `task` (`run.started`), no `reason` (`run.finished`, which can quote
what reached `finish`), and its agent context has no `agent.message`. The install screen says
which of the two a mod's hooks get.

An agent's [briefing](concepts.md#the-briefing) is a message like any other, from `pondlet`:
it sends `message.queued` when the agent's terminal is started and `message.delivered` once it
is taken. `briefing` is `true` for it and `false` for every other message, so a mod that tells
you about new mail can skip it.

### Panels

A panel runs when someone looks at it - a TUI or a page showing it, or `pondlet mod panel` - and
not otherwise: an `interval:N` panel nobody shows is never run. It also runs once when first
looked at if it never ran or is older than its interval. `r` on a focused panel (or its
`refresh` button) runs it again.

A panel's command has no terminal, but it is told how wide it is shown: one run feeds every
screen showing it, so `COLUMNS` and `LINES` are the largest columns and rows of any TUI box, page
box or `pondlet mod panel` showing it now (80 and 24 with none that says). `pondlet ls`,
`reports`, `status` and every table pondlet prints fit `COLUMNS` when they print into a pipe,
so `digest`'s tables fit its box. When the widest box changes width - a window resized, a wider
screen opening the panel, the widest one closing - the panel runs again, once, after the new
width has held for a moment (a window being dragged costs one run, after it stops). A box made
only taller or shorter runs nothing, nor does a narrower one opening.

<!-- keys: render -->
| `render` | The TUI | The page |
|---|---|---|
| `text` | as it is | as it is |
| `ansi` | through pondlet's screen model: colours and cursor moves applied, never written raw | the same screen model's rows, in colour, drawn as text with the terminal palette |
| `markdown` | headings, lists, checkboxes, quotes, code, emphasis underlined, links as `text (url)` | the same, as text; no link is made |
| `json` | pretty-printed | pretty-printed |

The border shows the panel's title and when it last ran; a line says when it is refreshing,
failed (with the cause), timed out, or has not run yet.

## Permissions

A command's credential holds exactly the permissions its manifest lists, and every request it
makes is checked against them by the daemon.

<!-- keys: permissions -->
| Permission | What it lets a command do |
|---|---|
| `read` | read the team: `ls`, `status`, `board show`, `reports`, `wait`, `run status`, `run log`, push events, the team's workflows and channels, the daemon's facts (`serve status`: its pid, endpoint and log path); and an event's text ([Events](#events)) |
| `screens` | read what is on an agent's screen: `peek`, and the `preview` and `screen` streams of the [protocol](ipc.md) |
| `board:write` | `board set`, `board append` |
| `send` | `send` to an agent or a `#channel`, as you would: the delivery rule still applies |
| `runs` | start and stop workflow runs. Starting one posts its task on the workflow's `enter` channel, so it also needs `send`, as `send #<enter>` would; `runs` alone stops a run but starts none |
| `agents` | `agent add`, `agent rm`, `agent stop`, `agent start` |

With no permission a command may still ask the daemon whether it is there (`ping`) and use its
own state and config folders.

**The workspace rule:** a command run for a workspace may act on that workspace and no other; a
request naming another team's folder is refused. A command in the `global` context has no
workspace, and every request about one is refused.

**What no permission grants:** `up`, `down`, stopping the daemon, `send --raw`, `attach`,
following the daemon's log, `report`, the page's sign-in and serving, your layouts (`layouts`,
saving one), writing a team file, resizing a terminal, and installing, updating, removing,
running or turning on the events of mods. Every refusal is logged with the mod's id. These are
requests to the daemon; the `pondlet` commands that only write files do so under a mod's
credential too, so a mod's command can still change your layouts (`pondlet layout apply`),
write a team file (`pondlet init`) or a new mod folder (`pondlet mod new`). Only `mod install`,
`update`, `remove` and `events` refuse any credential.

**What a permission is not:** a sandbox. The command runs as your OS account, as an agent does:
it can read and write your files whatever its permissions, and could ignore its credential and
connect as you. The permissions are a declaration you read
at install and a guardrail the daemon enforces for a command that behaves; the trust decision is
the install. See [security.md](security.md).

## Installing is the trust decision

`pondlet mod install` shows everything the mod can do, then asks:

```console
$ pondlet mod install ../my-mod
my-mod 0.1.0 - my-mod (for you, in every workspace)
  A small working example: an action, an event hook and a panel
  source: folder C:\src\my-mod
  commit: none (a folder, copied as it is now)

Every command it can run (an argument vector, no shell; run in its folder):
  action hello (windows)               cmd /d /c .\hello.cmd action
  action hello (unix)                  sh ./hello.sh action
  event agent.reported (#1) (windows)  cmd /d /c .\hello.cmd event
  event agent.reported (#1) (unix)     sh ./hello.sh event
  panel team (windows)                 cmd /d /c .\hello.cmd panel
  panel team (unix)                    sh ./hello.sh panel

What its commands' credential may do, in the team it is run for and no other:
  read         read the team: agents, states, reports, runs and their logs, the board
  board:write  write the board

Nothing runs now.
Actions run when you press them.
Panels run while one is on screen.
Its event hook stays off until `pondlet mod events my-mod on`.
An event hands its command what was written - a report's text, a run's task, an agent's last message - because it holds read.
error[needs-terminal]: installing my-mod needs your yes, and there is no terminal to ask on
hint: read what it would do above, then answer with --yes
next:
  pondlet mod install ../my-mod --yes
```

(Run with no terminal, it stops at the question. At a terminal it asks; `--yes` answers yes.)

- **A folder** is copied into place, never linked, so what you agreed to cannot change under you.
- **`owner/repo[@ref]`** is cloned with the system's `git` from `https://github.com/owner/repo`
  at the ref (git's terminal prompt is turned off; a credential helper you configured can still
  ask), copied without `.git`, and the commit is
  recorded. This path has been tested only against a local repository, not against GitHub.
- Nothing runs at install: no build, no hook, no event.
- Installing a mod again over one of the same id keeps its event hooks on only when they were
  on and nothing of the mod changed (the same files, so the same digest). Anything else - other
  files, another source under the same id, a lock entry from an older pondlet - turns them off,
  and the install screen says so before it asks.
- The install screen escapes whatever it prints: a word of a command that holds a space, a
  quote or anything a terminal would not print as itself is shown quoted and escaped.
- `pondlet mod update` fetches or copies from the recorded source again, shows what changed
  (`+ action`, `+ permission`, `- event`, …), and asks again only when the mod would do more than
  before. Its event hooks follow the reinstall's rule: they stay on only when nothing of the mod
  changed; when its files changed in any way they go off, and `update` says so and names
  `pondlet mod events <id> on`. When the source is unchanged but the installed copy was
  edited, it copies the source again (no question: it is what you said yes to).
- `pondlet mod remove` deletes the lock entry first, then the files; the state folder goes with
  `--yes` or your say-so, the config folder never.
- A mod cannot install, update or remove a mod, or turn events on.

## Where mods live

| Path | What |
|---|---|
| `<config>/mods/<id>/` | a mod installed for you, in every workspace |
| `<workspace>/.pondlet/mods/<id>/` | a mod installed for one workspace (`--workspace`); it wins over yours of the same id |
| `<config>/mods/lock.json` | what you trusted: the source, the commit, a SHA-256 digest of the files, the permissions, every command line, whether events are on |
| `<config>/mods/keys.toml` | your keys for mod actions in the TUI and on the page ([tui.md](tui.md#keys-for-mod-actions)) |
| `<config>/mods-state/…` | each mod's own data; kept on `remove` unless you say |
| `<config>/mods-config/…`, `<workspace>/.pondlet/mods-config/<id>/` | settings you write for a mod; never deleted by pondlet |

The lock is always yours. A mod committed into a team's `.pondlet/mods/` does not run for you
until you install it yourself - in place, for this workspace:
`pondlet mod install .pondlet/mods/<id> --workspace` (without `--workspace` it is copied into
your own mods, for every workspace, and the workspace's copy stays not installed). Until then
`mod list` shows it as not installed.

A mod is at most 10,000 files and 50 MiB.

## What a mod cannot do

A manifest cannot bind a key (keys are yours, in `keys.toml`), run a build or a start-up command,
or register a link handler. Its output never becomes markup on the page, nor a style: an `ansi`
panel's colours reach the page only as palette numbers the daemon's screen model read. A mod's
credential cannot reach the page (its socket refuses every credential) and so cannot press the
page's `M` or run another mod's action: `mod-run` is the user's alone. `graduate` carries no mod: each one installed for
the workspace is listed in `GRADUATION.md` as not carried.
