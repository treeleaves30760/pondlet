# The team file: `pondlet.toml`

The team file describes a team: its agents, its top agent and hierarchy, its channels, wires
and workflows. It lives in the workspace folder and is meant to be committed. The words are
defined in [concepts.md](concepts.md).

`pondlet check` validates it ([below](#what-check-reports)); `pondlet up` refuses a file that
does not pass. Every example on this page marked as a team file is loaded by a test through the
same validation.

## A complete example

```toml team
[workspace]
name = "review-team"
root = "lead"
max_agents = 8

[[agent]]
name = "lead"
run = ["claude"]
role = "roles/lead.md"
model = "anthropic/claude-opus-5-5"

[[agent]]
name = "developer"
launcher = "alc"
launch = { agent = "codex", provider = "openai" }
parent = "lead"
listen = ["tasks", "feedback"]
can_send = ["review"]
cwd = "."

[[agent]]
name = "reviewer"
run = ["codex"]
parent = "lead"
listen = ["review"]
can_send = ["feedback", "approved"]

[[agent.mcp]]
name = "docs"
transport = "stdio"
command = "npx"
args = ["-y", "some-mcp"]

[[channel]]
name = "tasks"
description = "Incoming coding tasks"

[[channel]]
name = "review"

[[channel]]
name = "feedback"

[[channel]]
name = "approved"

[[wire]]
from = "developer"
to = "reviewer"
prompt = "Review this change:"

[[workflow]]
name = "review"
enter = "#tasks"
finish = "#approved"
max_rounds = 6
timeout = "45m"
```

(`[[agent.mcp]]` belongs to the `[[agent]]` above it, here `reviewer`.)

## The tables

The file has these tables and nothing else:

<!-- keys: team -->
| Key | Type | What it is |
|---|---|---|
| `workspace` | table `[workspace]` | the team as a whole; optional |
| `agent` | array of tables `[[agent]]` | one per agent |
| `channel` | array of tables `[[channel]]` | one per channel |
| `wire` | array of tables `[[wire]]` | one per wire |
| `workflow` | array of tables `[[workflow]]` | one per workflow |

**Unknown keys are errors**, in every table, so a misspelt key is found rather than ignored.
The one exception: a key that starts with `x-` and holds a table (`[x-notes]`, or
`x-mine = { ... }` inside an entry) is left for you and ignored by pondlet.

**Names** of agents, channels and workflows are 1 to 32 characters of `a-z`, `0-9`, `_` and
`-`, starting with a letter or a digit, and unique within their kind. No agent may be called
`root`.

**Durations** are written as one or more `<number><unit>` with the units `h`, `m`, `s` and
`ms`: `"90s"`, `"45m"`, `"1h30m"`. Zero is refused.

**Paths** (`role`, `cwd`) are relative to the workspace folder and must stay inside it, also
through symbolic links.

## `[workspace]`

<!-- keys: workspace -->
| Key | Type | Default | What it does |
|---|---|---|---|
| `name` | string | the folder's name | The team's name, shown everywhere. At most 80 characters, no control characters. |
| `root` | string | none: a flat team | The top agent: the name of one `[[agent]]`. It has no parent and is always privileged. Every agent without a `parent` is below it. |
| `max_agents` | integer | `0` | The most agents that may be added at run time (`pondlet agent add`); `0` means no cap. Agents in the file do not count. |

## `[[agent]]`

Each agent is started in exactly one way: `run`, or `launcher` with `launch`, or - for the root
only - `conductor` (the built-in top agent).

<!-- keys: agent -->
| Key | Type | Default | What it does |
|---|---|---|---|
| `name` | string | required | The agent's name. |
| `run` | array of strings | - | The exact command line: the program, then its arguments. No shell; the program is looked up on the agent's `PATH`: the daemon's `PATH`, with the daemon's own folder put in front when that `PATH` would not find this `pondlet` first ([concepts.md](concepts.md#agents)). On Windows it is looked up as `cmd.exe` does: in each folder, the name with each `PATHEXT` extension (`.COM;.EXE;.BAT;.CMD` by default), so `"codex"` finds `codex.exe` and never the extensionless `codex` script beside it; a name with a path in it is taken as given. A `.cmd` or `.bat` found this way runs through `cmd.exe`, with every argument quoted for it ([troubleshooting.md](troubleshooting.md#an-agent-ended-right-after-it-started)). |
| `launcher` | string | - | A program that builds the command line. The one built is `"alc"` ([below](#the-alc-launcher)). Goes with `launch`. |
| `launch` | table | - | The launcher's parameters. |
| `conductor` | table | - | Makes the root the built-in top agent, which the daemon runs itself ([below](#conductor-the-built-in-top-agent)). Root only. |
| `role` | string (path) | none | A file holding the agent's standing role. Each time the daemon starts the agent's terminal, the role is typed in as its first message, the **briefing** ([concepts.md](concepts.md#the-briefing)); the built-in top agent reads its own, and `graduate` carries it. Never put on the command line. |
| `role_text` | string | none | The role written inline. Not with `role`; not empty. |
| `model` | string | none | A hint written `"<provider>/<model>"`. Only `graduate` reads it; it is not passed to the CLI (for the alc launcher, say it in `launch.model`). |
| `cwd` | string (path) | the workspace folder | The folder the agent starts in. |
| `parent` | string | the root, if there is one | The agent above this one. Not on the root. No cycles. |
| `privileged` | boolean | `false` (`true` for the root) | May add, remove, stop, start, message and read the agents below it. The root cannot be made unprivileged. |
| `listen` | array of strings | `[]` | The channels whose messages this agent gets. Channel names without `#`. |
| `can_send` | array of strings | `[]` | The channels this agent may post on. |
| `deliver` | string | `"confirmed"` | `"unconfirmed"` lets the daemon type messages into an agent that has neither hooks nor OSC 7501, judging by its terminal's quiet alone; such deliveries are never confirmed. See [the delivery rule](concepts.md#inbox-messages-and-the-delivery-rule). |
| `mcp` | array of tables `[[agent.mcp]]` | `[]` | MCP servers for the agent, in KohakuTerrarium's field shape. Carried by `graduate`; pondlet does not hand them to the agent's CLI. |
| `hooks` | string | `"auto"` | Whether the daemon installs per-run hooks for this agent: `"auto"` (decided from the program's name), `"none"`, or a tool's name when the program has another name. See [state-sources.md](state-sources.md). |
| `brief` | boolean | `true` | Whether the agent gets a briefing (its role and its place in the team) as its first message each time its terminal is started. `false` turns it off. An agent with no `role` or `role_text` gets none either way. |

The built-in top agent takes no `listen`, `deliver`, `mcp`, `hooks` or `brief`: nothing is
typed into it.

### `conductor`: the built-in top agent

`conductor = { }` on the root makes it the built-in top agent ([top-agent.md](top-agent.md)).

<!-- keys: conductor -->
| Key | Type | Default | What it does |
|---|---|---|---|
| `brain` | array of strings | none | The command line of an agent CLI's one-shot mode, such as `["claude", "-p"]`. Without it the conductor follows wires and workflows only. |
| `timeout` | duration | `"5m"` | How long one brain call may take; at most `"30m"`. A warning without a `brain`. |

```toml team
[workspace]
root = "conductor"

[[agent]]
name = "conductor"
role_text = "Keep the build green. Send failing tests to the coder."
conductor = { brain = ["claude", "-p"], timeout = "5m" }

[[agent]]
name = "coder"
run = ["codex"]
```

### The alc launcher

`launcher = "alc"` starts the agent through alc, a separate tool that changes the provider
underneath an agent CLI (pondlet works without it):
`alc --no-share <agent> [--provider P] [--model M] [--effort E] [--context C] -- <args…>`. The
program is `alc`, or the one `PONDLET_ALC_BIN` names. `--no-share` is always passed, so the agent
stays in pondlet's terminal.

<!-- keys: launch-alc -->
| Key | Type | Default | What it does |
|---|---|---|---|
| `agent` | string | required | The agent alc starts: `claude`, `codex`, `opencode`, `pi`, `copilot`, `goose`, `qwen`, `kimi` or `agy`. |
| `provider` | string | none | An alc provider profile. |
| `model` | string | none | `--model`; only with `agent = "claude"`. |
| `effort` | string | none | `--effort`: `low`, `medium`, `high`, `xhigh` or `max`; only with `agent = "claude"`. |
| `context` | string | none | `--context`: `standard` or `max`; only with `agent = "claude"`. |
| `args` | array of strings | `[]` | Passed to the agent unchanged, after `--`. |

These are checked by `pondlet check` and `up`, not by the core validation, and the errors name
the field as `launch.<key>`.

### `[[agent.mcp]]`

<!-- keys: mcp -->
| Key | Type | Default | What it does |
|---|---|---|---|
| `name` | string | required | Unique within the agent. |
| `transport` | string | required | `stdio`, `http` or `sse`. |
| `command` | string | - | The program; required for `stdio`. |
| `args` | array of strings | `[]` | Its arguments. |
| `env` | table of strings | `{}` | Its environment. |
| `url` | string | - | The server's address; required for `http` and `sse`. |

## `[[channel]]`

<!-- keys: channel -->
| Key | Type | Default | What it does |
|---|---|---|---|
| `name` | string | required | The channel's name. Written `#name` on the command line and in a workflow. |
| `description` | string | none | What it is for. |

## `[[wire]]`

When `from` finishes a turn, what it said last goes to `to`
([concepts.md](concepts.md#wires)).

<!-- keys: wire -->
| Key | Type | Default | What it does |
|---|---|---|---|
| `from` | string | required | An agent. |
| `to` | string | required | Another agent, or `"root"` for the top agent. Never a channel, never `from` itself. |
| `with_content` | boolean | `true` | `false` sends only the `prompt`, as a nudge, without what the agent said. |
| `prompt` | string | none | Text put in front of what is carried. |

## `[[workflow]]`

<!-- keys: workflow -->
| Key | Type | Default | What it does |
|---|---|---|---|
| `name` | string | required | Used as `pondlet run <name> "<task>"`. |
| `enter` | string | required | The channel the task is posted on, written `"#name"`. |
| `finish` | string | required | The channel whose first post finishes the run, written `"#name"`. |
| `max_rounds` | integer | no limit | The most deliveries the run may make; at least 1. |
| `timeout` | duration | no limit | How long the run may go. |

## What `check` reports

`pondlet check [PATH]` reads the team file (of the workspace, or the file or folder given),
prints one line per finding - the file, the entry, the field and what is wrong - and ends with
`ok` or an error. Exit 0 when the file is valid (warnings allowed), 1 when it is not.
`check --json` gives the same as `{file, valid, errors, warnings}`.

This file has seven errors:

```toml team-invalid
[workspace]
root = "lead"

[[agent]]
name = "lead"
run = ["claude"]

[[agent]]
name = "Developer"
run = ["codex"]
listen = ["#tasks"]

[[agent]]
name = "reviewer"
run = ["claude"]
parent = "nobody"
colour = "blue"

[[channel]]
name = "tasks"

[[channel]]
name = "review"

[[wire]]
from = "reviewer"
to = "#review"

[[workflow]]
name = "review"
enter = "tasks"
finish = "#done"
timeout = "soon"
```

```console
$ pondlet check
C:\src\bad\pondlet.toml: agent #2: field 'name': 'Developer' is not a valid name; use 1-32 of a-z, 0-9, '_' and '-', starting with a letter or digit
C:\src\bad\pondlet.toml: agent 'reviewer': field 'colour': unknown key; expected one of: name, run, launcher, launch, conductor, role, role_text, model, cwd, parent, privileged, listen, can_send, deliver, mcp, hooks, brief
C:\src\bad\pondlet.toml: agent 'reviewer': field 'parent': names 'nobody', which is not an agent in this file
C:\src\bad\pondlet.toml: wire #1: field 'to': '#review' is a channel; a wire goes to an agent or to "root", never to a channel (agents post on channels through can_send)
C:\src\bad\pondlet.toml: workflow 'review': field 'enter': 'tasks' must be a channel, written "#name"
C:\src\bad\pondlet.toml: workflow 'review': field 'finish': names '#done', which is not a [[channel]] in this file
C:\src\bad\pondlet.toml: workflow 'review': field 'timeout': 'soon' is not a duration; write e.g. "45m", "1h30m", "90s"
error[team-invalid]: C:\src\bad\pondlet.toml has 7 error(s)
hint: each line above names the entry and the field
next:
  pondlet check
```

An agent whose name is invalid is reported once, by its position (`agent #2`), and left out of
the other checks, so its `listen = ["#tasks"]` (which would say "write channel names here
without '#'") is reported only once the name is fixed.

This one passes the core checks but not the launcher's and the hooks', and has a warning:

```toml team-invalid
[[agent]]
name = "dev"
launcher = "alc"
launch = { agent = "codex", effort = "max" }
hooks = "vim"

[[channel]]
name = "review"

[[agent]]
name = "reviewer"
run = ["claude"]
listen = ["review"]
```

```console
$ pondlet check
C:\src\bad\pondlet.toml: agent 'dev': field 'launch.effort': only `alc claude` takes --effort; for another agent put its own flag in `args`
C:\src\bad\pondlet.toml: agent 'dev': field 'hooks': pondlet has no hooks for 'vim'; it has hooks for claude, codex, gemini, qwen, droid (or say "auto" or "none")
C:\src\bad\pondlet.toml: warning: channel 'review': is listened to, but nothing can send on it (no can_send or workflow enter names it)
error[team-invalid]: C:\src\bad\pondlet.toml has 2 error(s)
hint: each line above names the entry and the field
next:
  pondlet check
```

Every check, by where it applies:

| Where | Error (unless it says warning) |
|---|---|
| the file | not valid TOML; an unknown table; `[agent]` written instead of `[[agent]]` |
| any entry | an unknown key (other than an `x-` table); a value of the wrong type |
| names | not `a-z 0-9 _ -` starting with a letter or digit, or longer than 32; a name used twice in its kind; an agent named `root` |
| `[workspace]` | `name` empty, longer than 80 or holding a control character; `root` naming no agent; `max_agents` negative |
| an agent's start | none of `run`, `launcher` + `launch`, `conductor`; more than one; `launch` without `launcher` or the reverse; `launcher = "raw"` with `launch`; an empty program; a NUL in an argument; a `launcher` that is not built (`check` and `up`); a `launch` key the launcher does not take (`check` and `up`) |
| `conductor` | on an agent that is not the root; with `run`, `launcher` or `launch`; with `listen`, `deliver`, `mcp`, `hooks` or `brief`; a `timeout` that is not a duration or is over 30 minutes; **warning:** a `timeout` without a `brain` |
| `role`, `cwd` | not a relative path inside the workspace, or resolving outside it through a link |
| `role` + `role_text` | both given; `role_text` empty |
| `model` | not `"<provider>/<model>"` |
| `parent` | naming no agent; on the root; a cycle (each agent on it is named) |
| `privileged` | `false` on the root |
| `listen`, `can_send` | naming no channel (with a hint when written with `#`) |
| `deliver` | not `confirmed` or `unconfirmed` |
| `hooks` | not `auto`, `none` or a name; a tool pondlet has no hook adapter for (`check` and `up`) |
| `brief` | **warning:** `brief = true` written on an agent with no role (there is nothing to brief it with) |
| `[[agent.mcp]]` | `name` missing, empty or repeated; `transport` missing or unknown; `command` missing for `stdio`; `url` missing for `http` or `sse`; an `env` value that is not a string |
| `[[wire]]` | `from` or `to` missing or naming no agent; `to` a channel; `to` equal to `from`; `to = "root"` in a team with no root, or from the root itself |
| `[[workflow]]` | `enter` or `finish` missing, not written `#name`, or naming no channel; `max_rounds` below 1; `timeout` not a duration |
| channels | **warning:** a channel someone listens to that nothing can send on (no `can_send`, no workflow `enter`), or the reverse (no `listen`, no workflow `finish`); a workflow's `finish` that nothing can send on is named as the finish, with what it means: that workflow can never finish |
