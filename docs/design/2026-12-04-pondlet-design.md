# pondlet — design

Date: 2026-12-04 · Revision 2 (same day, after the owner set the positioning) ·
Status: **steps 1–5 and 8 of section 10 are built and accepted; the first half of step 6 - the
TUI and layouts - and the first half of step 9 - hook state sources and the alc launcher - are
built and merged, awaiting acceptance (all uncommitted); mods are built and accepted
(marked *(step 6, mods)*); the page is built and merged with mods, awaiting acceptance of the
merge (marked *(step 7)*); the pairmux backend and the rest are specified here.** Where a step
changed this document, the text is marked *(step 3)*, *(step 4)*, *(step 5)*, *(step 6)*,
*(step 7)*, *(step 8)* or *(step 9)*; steps 5, 6, 8 and 9
were built side by side and merged, and what a merge itself settled is marked *(merge)*. What
the polish package changed (three races the gate hid on a slow machine, and step 5's
leftovers) is marked *(polish)*.

The owner confirmed the name `pondlet` on 2026-12-04. Nothing depends on it outside one
constant and the crate/binary names (see 9.1).

## 1. Intent — the owner's words (translated)

- alc changes the **provider underneath** a coding agent. pondlet is a **framework that runs
  on top of** all kinds of coding agents.
- "We can make a simple **top agent** of our own (after KohakuTerrarium's design), and by
  writing a **skill** any agentic tool can be the top agent."
- It needs **hierarchy**, and the concept of **managing a workflow** — both borrowed from
  KohakuTerrarium's design.
- The goal: **a simple version that lets a user move to KohakuTerrarium later.**
- `serve` `start` / `status` / `stop` (as `kt serve` has) must be **as polished as pairmux's
  TUI**.
- It must support **custom layouts and mods, the way herdr does.**
- Earlier, and still in force: a separate tool, **decoupled from all-code and from pairmux**,
  clearly differentiated from KohakuTerrarium.

Everything below is the designer's reading of that. Where the reading had to guess, it says so
and the guess is listed in section 11.

## 2. Positioning

**pondlet is the small terrarium for the coding agents you already have.**

KohakuTerrarium builds *new* agents from parts on its own LLM loop, then composes them in a
terrarium: a root, creatures, channels, wiring. pondlet takes only that second half — the
composition — and its "creatures" are finished agent products (Claude Code, Codex, OpenCode,
…) running in terminals. It keeps KohakuTerrarium's words and shapes for the things it shares,
so that a team written for pondlet is already most of a terrarium recipe.

| Neighbour | It is | pondlet differs because |
|---|---|---|
| KohakuTerrarium | a framework for building agents and composing them; its own loop, tools, providers, sessions | pondlet has no agent loop, tools or providers of its own. It composes agent *products*. Same topology vocabulary, far less to learn; `graduate` moves a team across |
| alc | provider, usage and bridge underneath one agent | pondlet sits above agents; alc is one optional way to launch one |
| pairmux | terminal primitives for agents; a tree of sub-terminals | pondlet has no terminal verbs; pairmux is one optional terminal backend. pondlet adds roles, channels, wiring, workflows |
| herdr | a terminal multiplexer for agents, with layouts and plugins | pondlet's unit is a team with a topology, not a pane; it borrows herdr's layout and mod ideas for its own screens |

## 3. Goals, non-goals, anti-goals

**Goals**

- A team of agent CLIs with a **top agent**, a **hierarchy**, **channels**, **wiring**, and
  **workflow runs** that can be started, watched and stopped.
- Two ways to have a top agent: pondlet's own simple one, or any agentic tool through a skill.
- A terminal UI and `serve` commands held to pairmux's level of finish; **layouts and mods**
  the user can write and share.
- Works with neither alc nor pairmux installed; each is an adapter behind a trait.
- Windows first-class (ConPTY), with macOS and Linux. One static binary.
- Fast by construction (section 7).
- A data model that is KohakuTerrarium's, simplified, so graduating is mostly a rename (section 8).

**Non-goals:** a general LLM loop, tool framework, provider stack, usage or quota tracking;
terminal multiplexing verbs for the user; KohakuTerrarium's sessions, memory, packages, Lab,
triggers or compose algebra; a plugin marketplace; git worktree management.

**Anti-goals**

- The core naming alc or pairmux (types, env vars, binaries, version floors).
- A subprocess per request, per poll or per keystroke.
- A second, different vocabulary for something KohakuTerrarium already names.
- A mod or third-party panel obtaining an operator credential.
- A child agent controlling its parent or its siblings (control flows down only).

## 4. Vocabulary

Terms shared with KohakuTerrarium keep its meaning; the KT term is in brackets.

| Term | Meaning |
|---|---|
| Workspace | A folder + its team + what is running in it. |
| Team file | `pondlet.toml` in the workspace; committable. [recipe / `terrarium.yaml`] |
| Agent | A named agent CLI running in a terminal. [creature] |
| Top agent | The agent that manages the team for the user. [root / privileged node] |
| Privileged | May add and remove agents below it, send them messages, read their reports. [privileged — in KohakuTerrarium only the root is] |
| Hierarchy | The parent → child tree. Control flows down; reports flow up. |
| Report | What an agent hands upward on purpose: `pondlet report "…"`, delivered to its parent. [a message on `report_to_root`] |
| Channel | A named mailbox agents listen to and send on; every listener gets every message. [channel] |
| Wire | A fixed edge: when one agent finishes a turn, what it said last is delivered to another agent or the root. [`output_wiring`] |
| Workflow | A named way to run the team: where a task enters, when it is finished, and its limits. |
| Run | One execution of a workflow: started, watched, stopped; it has a log. |
| Agent state | `blocked`, `working`, `done` (finished, not yet seen), `idle`, `unknown`. Same as herdr. |
| Board | A per-workspace Markdown status board for the human. |
| Layout | A named arrangement of panels on screen. |
| Mod | A user-written extension: panels, actions, event hooks. |
| Launcher / Backend / State source | The three adapters (section 5.2). |

## 5. Architecture

```
pondlet CLI ─┐
pondlet TUI ─┼─ JSON lines over a named pipe / Unix socket ─► pondlet serve (per-user daemon)
agent skill ─┤   (each caller carries a scope: user, or an agent's id)   ├─ WorkspaceStore
agent hooks ─┘                                                           ├─ Topology: hierarchy, channels, wires
browser page (later) ── HTTP + WebSocket ───────────────────────────────►├─ Runs (workflow executions) + log
                                                                         ├─ StateMachine per agent, EventBus, Boards
                                                                         ├─ Layouts, Mods
                                                                         ├─ dyn Launcher  (raw | alc | kt)
                                                                         └─ dyn Backend   (builtin PTY | pairmux | tmux later)
```

### 5.1 Crates

| Crate | Holds | May depend on |
|---|---|---|
| `pondlet-core` | data model, team file, workspace store, topology rules, state machine, event bus, board, run model, layout and mod manifests, the adapter traits, `graduate` emitters | `serde`, `toml`, `serde_json`; `libc` / `windows-sys` for the lock file only (`flock` / `LockFile`: `std::fs::File::lock` needs Rust 1.89, above the MSRV); **no** PTY, HTTP, TUI, async runtime, process spawning |
| `pondlet-term` | `Backend` implementations: built-in PTY (default); pairmux behind a cargo feature | `pondlet-core`, `portable-pty` |
| `pondlet` (bin) | CLI, `serve` daemon, IPC, topology runtime, TUI, top agent, page | both; `clap`, `serde`, `serde_json`; `unicode-width` (display width of table cells); `libc` / `windows-sys` for the IPC endpoint, raw terminal mode, detaching the daemon and the credential's randomness *(step 3)*; *(step 7)* the page adds none (its HTTP and WebSocket server, SHA-1 and base64 are hand-written, on threads) |

A test in the core asserts that none of its sources names `alc` or `pairmux`.

### 5.2 Adapters (traits in `pondlet-core`)

- **`Launcher`** — an agent entry → `{argv, env, cwd}`. `RawLauncher` in the core; `alc` and
  `kt` launchers only build an argv.
- **`Backend`** — create (exact argv, cwd, env, size), a raw byte stream, send bytes, resize,
  kill the process tree, list, events; capability flags for the optional parts. No process per call.
  *(step 17)* The built-in backend finds `argv[0]` as a shell does (6.2, "Finding the agent's
  program"); the argv it reports is the one it was given.
- **`StateSource`** — `{agent, state, message?, source, at}`; precedence `hook` > `report` >
  `osc` (OSC 7501) > `backend` > `activity`. Authoritative sources are not overridden by weaker
  ones; `done` → `idle` once seen; a self-reported `blocked` holds until answered.
  *(step 4)* "Seen" is a person looking: `attach`, the TUI or page focusing the agent, and
  `status <agent>` printed as text. Anything a program reads does not count — `--json`,
  `--watch`, `ls`, `peek`, and every request made with an agent's credential — or a script
  polling for `done` would clear the state it is waiting for.

*(step 9)* **The `alc` launcher, as built** (`crates/pondlet/src/launchers.rs`, outside the core).
`launcher = "alc"` with `launch = { agent, provider?, model?, effort?, context?, args? }` builds
`<alc> --no-share <agent> [--provider P] [--model M] [--effort E] [--context C] -- <args…>`, the
shape read from `alc --help` (3.2.0) and its source (`alc-main/src/cli.rs`): every agent
subcommand passes the words after it unchanged, `--` being the unambiguous form; `--model`,
`--effort` (`low`…`max`) and `--context` (`standard`/`max`) exist only on `alc claude`.
`--no-share` is always passed: a shared alc session (`ALC_SHARE`, or alc's share-by-default)
would move the agent under alc's hub, away from pondlet's terminal and from the environment that
carries its credential. The program is `alc`, or `PONDLET_ALC_BIN` (`<APP>_ALC_BIN`) when set.
It reads nothing and starts nothing; `pondlet check` and `up` refuse a bad `launch` (5.4).

*(step 9)* **Hook state sources, as built** (`crates/pondlet/src/hooks/`, outside the core). When
the daemon starts an agent whose CLI it knows, it hands that one process a hook configuration
through the CLI's own per-run door — a flag naming a file the daemon wrote in its own config
directory (`<config>/workspaces/<id>/hooks/<agent>/`), a `-c` override, or an environment
variable naming such a file — and never writes a settings file the user owns. The hooks run
`pondlet hook <tool> <event>`, the daemon's own executable (quoted for the platform's shell,
forward slashes on Windows), which reads the tool's payload (stdin; for Codex the last argument),
maps it to a state, sends one `hook` request with the agent's own `PONDLET_TOKEN` (inherited from
the agent) and exits. The choices this left open:

- **Never in the way of a turn.** `pondlet hook` always exits 0 and prints nothing but the
  tool's neutral answer (`{}` for Gemini CLI, nothing for the rest): exit 2 or text on stdout
  would block, retry or steer the turn in these tools. It is answered before the argument parser,
  which would exit 2 on a word it does not expect. Everything runs inside a 2 s time box
  (`PONDLET_HOOK_TIMEOUT_MS`, 100 ms–30 s): a daemon that is gone, slow or wedged costs the agent
  at most that, silently. It never starts a daemon and writes no file. Each hook entry also
  carries the tool's own `timeout` (10 s) for a hook that cannot even start.
- **Which tool.** From the entry: the program's file name for `run` (`claude`, `codex.cmd` →
  `codex`, …), the `agent` for the alc launcher; `hooks = "<tool>" | "none"` overrides (5.4).
- **A user's own flag is merged, never clobbered.** Claude Code and Droid read one `--settings`:
  a user's own (inline JSON or a file, relative to the agent's directory) is read, pondlet's hook
  groups are appended after theirs, and their flag is replaced by one naming the merged file;
  their file is never written. One that cannot be read (not JSON, a `hooks` that is not an
  object) is left as it is and no hooks are installed. Codex's `-c notify=…` would replace the
  user's own `notify`, so pondlet installs nothing when one is set — in the agent's arguments or
  in `$CODEX_HOME/config.toml` (read, never written). Gemini CLI's and Qwen Code's door stands in
  for the machine's system settings file, so the file pondlet writes starts as a copy of the
  real one (the one the variable already names, else the platform's), and the system-defaults
  variable is pinned to the real defaults file.
- **What is shown.** `status <agent>` has a `hooks` line: the tool, installed or not and why,
  the launcher it went through, and the last event heard; `ls` and `status` show `hook` as the
  state source once one speaks (`AgentView.hooks`, `docs/ipc.md`). The TUI's terminal panel says
  `state from hook` where it says `osc` for an OSC 7501 agent, and, for an agent whose hooks
  were not installed for a reason other than `hooks = "none"`, `no hooks` - with the reason when
  the head line has room for it, else the two words, else nothing.
- **The scope rule is unchanged.** A `hook` request names no agent: the credential does, so an
  agent sets only its own state; the user (no credential) cannot send one.
- *(review fixes, 2026-12-05)* **Hooks are ordered by when they started.** Each hook is a
  process, and creating one can take seconds here, so a `Notification` begun before a `Stop`
  could arrive after it, leave the card `blocked` and the delivery gate shut for good. `pondlet
  hook` reads its own process's creation time once (Windows: the process's creation time;
  elsewhere the moment it begins, process creation being quick there) and sends it
  (`started_ms`); the daemon bounds it to "not in the future, not before this run began" and
  applies a hook only if it started no earlier than the latest one applied - an older one is
  heard and logged, and changes nothing. The 2 s time box and exit 0 are unchanged. What this
  does not do: a `Stop` arriving after the next turn's start is dropped (its turn's wires do not
  fire); that needs a person to have typed into the agent before the `Stop` came, since the
  gate waits for it. Hooks are not ordered against OSC 7501 or reports.
- **A permission `blocked` from a hook does not hold** (only a `report` or OSC 7501 `blocked`
  holds, 5.2 above): it lasts until the next hook event. The tools' "tool finished" hooks
  (`PostToolUse`) would end it sooner but cost the agent one process per tool call, so they are
  not hooked; until the turn's next hook the card says `blocked` even after the user answered.

The per-tool table, read from each tool's own documentation (and, where named, its source or its
installed `--help`) on 2026-12-04 by two research passes. **No real agent CLI was run**: every
row is tested only with stub programs that read the configuration and run the hooks the way the
documentation says the tool does.

| Tool (`hooks =`) | Events → state | Per-run door | Final message at turn end | Through alc | Source | Confirmed? |
|---|---|---|---|---|---|---|
| `claude` | `SessionStart` (not after `compact`) → idle; `UserPromptSubmit` → working; `Stop` → done; `StopFailure` → done (says the error); `Notification` `permission_prompt` / `elicitation_dialog` → blocked with its `message` | `--settings <file>`, applied above user/project/local; hook lists merge across levels. `--bare` runs no hooks: not installed | yes: `last_assistant_message` | yes: alc folds a `--settings` among the agent's arguments into its own settings document (`merge_user_settings`; alc writes no `hooks`), checked with `alc --dry-run` | code.claude.com/docs/en/hooks, /settings; `claude --help` 2.1.336 | docs and help; whether managed `allowManagedHooksOnly` also blocks `--settings` hooks, unconfirmed |
| `codex` | `notify` `agent-turn-complete` → done; *(step 17)* a turn end with the `turn-id` of the last one applied is heard and not applied, and the turn Codex takes to name its thread (message `{"title":"…"}`) is not the agent's | `-c notify=[argv…]` (TOML), interactive and `exec`; the JSON is appended as the last argument | yes: `last-assistant-message` (null on Windows when the command line would pass ~8 K/32 K) | yes: alc passes the agent's arguments unchanged and sets no `notify`; checked with `alc --dry-run` | learn.chatgpt.com/docs/config-file/config-advanced, /docs/hooks; `codex-rs/hooks/src/legacy_notify.rs`; `codex --help` 0.171.0 | docs, source and help. Codex's own hooks (`UserPromptSubmit`, `Stop`, …) can be passed with `-c` but run only once the user trusted them or with `--dangerously-bypass-hook-trust`, which would also run the user's other untrusted hooks: **not used**. So Codex says when a turn ends, never when one starts: a delivery to it is confirmed when the turn it started ends within the confirmation window (6.2), else it stays `unconfirmed`, and its first one waits for its first turn end unless `deliver = "unconfirmed"` |
| `gemini` | `SessionStart` → idle; `BeforeAgent` → working; `AfterAgent` → done; `Notification` (`ToolPermission`) → blocked | `GEMINI_CLI_SYSTEM_SETTINGS_PATH` names pondlet's file (a copy of the real system file plus the hooks; hook lists concatenate); `GEMINI_CLI_SYSTEM_DEFAULTS_PATH` pinned to the real defaults | yes: `prompt_response` | alc does not launch it | geminicli.com/docs/hooks/reference, /docs/reference/configuration; gemini-cli `settingsSchema.ts` | events, payloads, door: docs and source. **Unconfirmed**: that empty stdout is neutral (so `{}` is printed); the system files' locations; hooks run only in a trusted folder; with environment redaction on, `PONDLET_TOKEN` (it contains `TOKEN`) is removed and the hooks are never heard from |
| `qwen` | as `claude` | `QWEN_CODE_SYSTEM_SETTINGS_PATH`, as Gemini CLI's; system hooks load whatever the folder's trust. `--safe-mode`, `--bare` run no hooks: not installed | yes: `last_assistant_message` | yes: alc passes its environment on and sets no Qwen settings path (read in its source) | QwenLM/qwen-code `docs/users/features/hooks.md`, `docs/users/configuration/settings.md` | docs. **Unconfirmed**: the system files' default locations (Gemini CLI's, renamed) |
| `droid` | `SessionStart` → idle; `UserPromptSubmit` → working; `Stop` → done; `Notification` → blocked | `--settings <file>`, "merged on top of the normal settings hierarchy, for this process only"; groups concatenate | no (`transcript_path` only): its wires carry its report | alc does not launch it | docs.factory.com/reference/hooks-reference, /cli-reference | docs. **Unconfirmed**: `--settings` before a subcommand (`droid --settings f exec …`) |
| `opencode` | — | none used: `OPENCODE_CONFIG_CONTENT` exists, but OpenCode has no command hooks, only JavaScript plugins whose API differs between OpenCode 1 and 2, and an OpenCode 2 shared server does not see one launch's environment (`--standalone` would) | (not in the idle event) | no: alc replaces `OPENCODE_CONFIG_CONTENT` with its own (seen with `alc --dry-run`) | opencode.ai/docs/plugins, /docs/cli, /v1/docs/config | **no hook source** |
| `goose` | — | none: hooks only from plugin folders in the home and project; `GOOSE_PATH_ROOT` would move the user's config and sessions too | (`Stop` has `last_assistant_message`) | — | goose-docs.ai, context-engineering/hooks | **no hook source** |
| `copilot` | — | `--plugin-dir` exists, but that it loads a plugin's hooks is not documented | no (transcript only) | — | docs.github.com, hooks-configuration and cli-command-reference | **no hook source** (unconfirmed door) |
| `amp` | — | none: TypeScript plugins only; `XDG_CONFIG_HOME` would hide the user's own plugins | (from `messages`) | — | ampcode.com/docs/customize/plugins, /docs/plugin-api | **no hook source** |
| `cursor` (`cursor-agent`, `grok`) | — | none documented; `GROK_HOME` moves the login | undocumented | — | docs.grok.com/build/features/hooks (cursor.com/docs redirects there) | **no hook source** |
| `antigravity` (`agy`) | — | none documented | no (transcript only) | — | antigravity.google/docs/hooks | **no hook source** |
| `kiro` | — | none: hooks live in an agent profile chosen by name from the user's or project's folders; `KIRO_HOME` moves the sign-in | no | — | kiro.dev/docs/hooks, /docs/custom-agents | **no hook source** |

A tool with no per-run door gets no hook source rather than a write into user settings; its agent
keeps step 4's rule (OSC 7501 if it speaks it, else `deliver = "unconfirmed"`).

### 5.3 On disk

- `<workspace>/pondlet.toml` — the team file.
- `<config>/workspaces.json`, `<config>/workspaces/<id>/board.md` (256 KiB),
  `<config>/workspaces/<id>/events.jsonl`, `<config>/workspaces/<id>/runs/<run id>.jsonl`.
- *(step 4)* `<config>/workspaces/<id>/mail.jsonl`: every inbox message and report, and each
  change of a message's status, appended; replayed when the daemon first brings the workspace
  up, and rewritten as its current state once it passes 1 MiB. `<config>/workspaces/<id>/mail/`
  holds the messages delivered through a file (6.2, step 3). *(fixes, wp20b)* It is also
  rewritten while the daemon runs, whenever it has grown to twice what the last rewrite left
  (and at least 1 MiB), so a long-lived workspace's file stays bounded; and the mail waiting
  for one agent is bounded (6.2, "Bounded inboxes").
- *(step 9)* `<config>/workspaces/<id>/hooks/<agent>/`: the file an agent's run is handed
  through its CLI's per-run door (5.2), rewritten at each start.
- `<config>/layouts/<id>.json`, `<config>/mods/<id>/`.
  *(step 6)* Also `<config>/layouts/active` (the id `layout apply` chose) and
  `<workspace>/.pondlet/layouts/<id>.json` (layouts a team commits and shares).
- *(step 6, mods)* A mod is installed for the user in `<config>/mods/<id>/` or for one workspace
  in `<workspace>/.pondlet/mods/<id>/` (the workspace's wins over the user's of the same id).
  Beside them, always in the user's own config: `<config>/mods/lock.json` (what was trusted:
  source, resolved commit, a digest of the files, permissions, every command line, whether
  events are on; workspace entries keyed by the workspace's folder), `<config>/mods/keys.toml`
  (the user's key bindings for mod actions), `<config>/mods-state/<id>/` and
  `<config>/mods-state/<workspace key>/<id>/` (`PONDLET_MOD_STATE_DIR`: the mod's own data,
  kept on `remove` unless the user says to delete it), and `<config>/mods-config/<id>/` or
  `<workspace>/.pondlet/mods-config/<id>/` (`PONDLET_MOD_CONFIG_DIR`: settings the user writes,
  never deleted by pondlet).

`<config>` is `%APPDATA%\pondlet` / `~/.config/pondlet`; `--config-dir` and
`PONDLET_CONFIG_DIR` override it (every test uses a throwaway one).

*(fixes, wp20b)* **Your OS account is the boundary, on disk too.** On Unix the config
directory is `0700` - created so, and an existing one of the user's set so when a command
first needs it (`fs_util::private_dir`) - and one owned by another user is refused, naming
the owner and `--config-dir`. The files pondlet writes there through its two writers - the
atomic rewrite (`fs_util::atomic_write`) and the append-only logs (`JsonlFile`: mail, events,
run logs) - and the daemon's log are `0600`. Windows is unchanged (the user profile's ACL).
**Append-only files survive a torn line.** A crash or a full disk can cut the last line of
`mail.jsonl`, `events.jsonl` or a run log short, even inside a multi-byte character. Every
reader takes the file as bytes and skips (and counts) a line that is not a record, so one bad
line never makes the whole file unreadable (`up` used to answer "cannot read the workspace's
mail" until the file was edited by hand); the daemon's log says how many lines of the mail
file were skipped. Before an append, a file that does not end in a newline gets one, so the
fragment never swallows the next record (a queued message, or a `cancelled` that keeps a
message from being typed after a restart).

### 5.4 Team file

```toml
[workspace]
name = "review-team"              # optional; default: folder name
root = "lead"                     # optional: the top agent. A team may be flat.
max_agents = 8                    # optional cap on agents added at run time; 0 = no cap

[[agent]]
name = "lead"                     # ^[a-z0-9][a-z0-9_-]{0,31}$
run = ["claude"]                  # exact argv; no shell
role = "roles/lead.md"            # standing role; a path, or inline `role_text`
model = "anthropic/claude-opus-5-5"   # optional provider-neutral hint

[[agent]]
name = "developer"
launcher = "alc"                  # optional; default "raw"
launch = { agent = "codex", provider = "openai" }
parent = "lead"                   # hierarchy; default: the root, when there is one
privileged = false                # true lets this agent manage its own subtree
listen = ["tasks", "feedback"]
can_send = ["review"]
cwd = "."                         # must stay inside the workspace

[[agent]]
name = "reviewer"
run = ["codex"]
parent = "lead"
listen = ["review"]
can_send = ["feedback", "approved"]

[[channel]]
name = "tasks"                    # every listener gets every message, as in KohakuTerrarium
description = "Incoming coding tasks"

[[channel]]
name = "review"

[[channel]]
name = "feedback"

[[channel]]
name = "approved"

[[wire]]
from = "developer"                # when developer finishes a turn …
to = "reviewer"                   # … what it said goes to this agent (or "root")
with_content = true               # optional, default true: carry the turn's final message
prompt = "Review this change:"    # optional text put in front of it

[[workflow]]
name = "review"
enter = "#tasks"                  # where `pondlet run review "<task>"` puts the task
finish = "#approved"              # the run is finished when something arrives here
max_rounds = 6                    # optional limits
timeout = "45m"

[[agent.mcp]]                     # optional; KohakuTerrarium's field shape
name = "docs"
transport = "stdio"
command = "npx"
args = ["-y", "some-mcp"]
```

Validation, every error naming the file, the entry and the field: unique agent, channel and
workflow names; `root`, `parent`, `listen`, `can_send`, `from`, `enter`, `finish` name
things that exist; a wire's `to` is an agent or the word `root` (never a channel, and not its
own `from`); `enter` and `finish` are channels written `#name`; no agent is named `root`; no
parent cycle; the root has no parent and is privileged; exactly one of `run` or
`launcher`+`launch` (or neither for the built-in top agent, 6.3 - *(step 5)* which takes
`conductor = { brain = [argv…], timeout = "5m" }`, both optional, `timeout` at most 30 min, and
no `listen`, `deliver` or `mcp`, since nothing is typed into it; a `timeout` without a `brain` is
a warning); `cwd` inside the workspace; a
channel someone listens to that nobody can send on (and the reverse) is a warning; a wire to
`root` in a team with no root is an error; an unknown key is an error, except under `[x-…]`
tables.

*(step 9)* Two more, with the same file / entry / field in every error:

- `hooks = "auto" | "none" | "<tool>"` on an agent (default `auto`; not on the built-in top
  agent): whether the daemon installs per-run hook state sources for it, and for which tool's
  hooks when the program's name does not say (5.2's table names the tools). The core checks the
  word's shape; an unknown tool is an error from the hook adapters, in `check` and `up`.
- A launcher's `launch` table is checked by the launcher, outside the core, in `check` and `up`:
  a `launcher` that is neither `alc` nor built is an error (`field 'launcher'`), and for
  `launcher = "alc"` the keys are `agent` (required: `claude`, `codex`, `opencode`, `pi`,
  `copilot`, `goose`, `qwen`, `kimi`, `agy`), `provider` (an alc provider profile), `model`,
  `effort` (`low`, `medium`, `high`, `xhigh`, `max`) and `context` (`standard`, `max`) — the
  last three for `agent = "claude"` only, as alc has them — and `args` (an array of strings
  passed to the agent unchanged); anything else is an error such as `field 'launch.agent'`. The
  agent's `model` hint is not passed to alc: `launch.model` says it in alc's terms.

*(briefing)* **The standing role reaches the agent.** Until this pass only the built-in conductor
and `graduate` read `role`/`role_text`; no agent CLI was ever given its own, so a team's members
did not know their jobs. Now each start of an agent's terminal puts a **briefing** in its inbox
(6.2, "The briefing"): the role, then the agent's place in the team. One more key:

- `brief = true | false` on an agent (default `true`; not on the built-in top agent, which has
  no terminal and reads its role itself - an error naming `brief`, as `listen` is). `false`
  turns the briefing off for that agent. An agent with **no role gets no briefing**: the part
  generated from the team file alone (name, parent, channels, how to report) is what the skill
  already teaches, and a briefing with no job in it would spend the agent's context on nothing.
  So `brief = true` written on an agent with no role is a **warning** in `check` (there is
  nothing to brief it with). There is **no `[workspace]`-level default**: the only reason to
  turn briefings off is a particular CLI or role, which is per agent, and a second place to say
  it would make the effective value harder to read from the file.
- The role is **not put on the command line**: `run` is an exact argv the user wrote and pondlet
  does not alter it, and no CLI-specific flag (`--append-system-prompt` and the like) is
  involved, so the same mechanism serves every CLI, behind a launcher or not.

*(step 10)* **Example teams**, `examples/teams/<name>/pondlet.toml` with a README each:
`dev-and-reviewer` (flat, one wire), `review-team` (this section's team with its workflow, all
`run` agents), `conductor` (led by the built-in conductor, with a brain) and `hierarchy` (a
privileged sub-lead with two agents below it, two wires, `max_agents`). Their `run` lines name
real CLIs as a user writes them, so no test starts them: each passes `pondlet check` with no
finding, and `graduate --to kt` works for each, with what it reports as lost pinned exactly
(`tests/examples.rs`). `pondlet init --template <name>` writes one (compiled in from
`crates/pondlet/src/teams/`, the same bytes; a test compares them) and `init --list` lists
them; a template names no workspace (the folder's name is the default) unless `--name` is
given.

Three choices here follow KohakuTerrarium as it really behaves (read from its source, not its
docs), so that graduating stays a rename:

- **Channels have no kinds.** KohakuTerrarium's graph channels are always broadcast and its
  `type:` key is ignored. A worker pool is the top agent's job, not a channel kind.
- **A wire targets an agent or the root, never a channel.** "Channels for conditional traffic,
  wires for deterministic edges" is KohakuTerrarium's own rule.
- **A wire carries what the agent said at the end of its turn**, as `output_wiring` does —
  not a separate report (6.2).

## 6. Behaviour

### 6.1 Hierarchy and scope

Every caller of the daemon has a scope: the user (everything), or an agent (given to it in its
environment when pondlet starts it). An agent may always: report, read its own inbox, send on
channels it `can_send`, write the board. A **privileged** agent may also, for agents *below*
it only: add and remove them, send them a message, read their reports and state, stop them.
The daemon enforces this; a refusal names the rule. This is pairmux's "control flows down,
reports flow up", applied to roles.

*(step 3)* Two more rules, also in `scope.rs`: operating the team itself - `up`, `down`,
typing raw input into a terminal, attaching, stopping the daemon - is the user's alone (the
**user-only rule**; privilege is over agents below, not over the team), and a credential no
running agent holds is refused at the hello (the **credential rule**). The agent's credential
is `<APP>_TOKEN`, set when the daemon starts it, valid while its terminal lives. The endpoint
admits only the user's own OS account; within it the scope is a guardrail for cooperating
agents, since an agent runs as the same OS user and could drop its credential. Binding a
connection to the terminal it comes from (job object / session of the peer pid) would make it
a boundary; that is on the roadmap. The protocol is in `docs/ipc.md`.

*(step 6, mods)* A third kind of scope: a **mod**, holding exactly the permissions its manifest
declares (6.5). A mod's command gets a credential of its own for the length of that run, and
every request it makes is decided by two rules before anything is looked up. First the
**workspace rule** (`workspace` in the refusal): a command run for a workspace may act on that
workspace and no other - a request whose `dir` is another team's folder is refused, naming the
mod, its workspace and the one asked for (a folder that is no team's, such as the mod's own,
means its own workspace); a command run in the **global context has no workspace**, and every
request about one is refused (`ping` and `info` remain). Then the **permission rule**
(`permission`): a request outside the mod's permissions is refused, naming the mod, what it
holds and what the request needs. Within both a mod acts as the user would on the workspace it
runs for. *(Acceptance of mods: the first build silently redirected a workspace mod's request
for another `dir` to its own workspace, and let a global mod act on any team by naming its
folder; both are refused now and tested with two teams up. A permission to act across
workspaces, shown at install, is a later item.)* What no permission grants - and no mod may ever do - is the user-only
rule's list plus installing, updating, removing or running mods: `up`, `down`, `keep`, `stop`
the daemon, `send-raw`, `attach`, `follow-log`, every `mod-*` request and the CLI's
`mod install/update/remove/events`. A mod does not report (it is not an agent). Every refusal
is logged with the mod's id. A merge that adds a request must classify it in
`daemon/mods.rs` `action_of`, which is an exhaustive match so that it cannot be forgotten.

*(merge, step 7 into mods)* The page's requests, classified so. The page is the user's surface:
its server, its sign-in and its view of the user's layouts belong to the user, so a mod may
never `page-start`, `page-stop` or `page-status` (no request lets a mod mint a sign-in key, end
the user's sessions or learn who is signed in), never `layouts` or `layout-save` (the user's
layouts are not the team), never `init` (writing a team file is operating the team, as `up`),
and never `resize` (a terminal's size is controlled as `send-raw` and `attach` are). The design
had no answer for these; the more restrictive reading was chosen. Two are reads of the team
and are granted as their closest neighbours are: `team` (the team file's workflows and
channels) under `read`, and `screen` (a screen as rows) under `screens`, as `peek` and
`preview`. On the workspace rule, `team`, `screen`, `resize` and `layouts` name a folder as
`status` does and `init` as `up` does; `page-start`, `page-status`, `page-stop` and
`layout-save` are about the daemon, not a workspace (they stay refused by the permission rule).
*(step 12)* `layout-apply` (the page's "add to my layouts", what `layout apply` does) is the
user's layouts as `layout-save` is: never for a mod; it names a folder as `layouts` does. The
page's mod actions are `mod-run` from the page's socket, which is the signed-in user and refuses
every credential at its hello, so a mod cannot reach `mod-run` through the page either.

| Permission | What it lets a mod's command do |
|---|---|
| (none) | `ping`; its own state and config folders (files, not the daemon) |
| `read` | `info`, `ls`, `status`, `board show`, `reports`, `wait`, `run status`, `run log`, `subscribe`, *(merge)* `team` |
| `screens` | `peek`, `preview`, *(merge)* `screen`: what an agent's terminal shows |
| `board:write` | `board write/append` |
| `send` | `send` to an agent or a `#channel` (as the user would: the delivery rule still applies) |
| `runs` | `run start` (with `send`: see below), `run stop`; *(wp23)* not `run let-through`, which no mod may do (the top-agent rule, 6.4) |
| `agents` | `agent add`, `agent rm`, `agent stop`, `agent start` |

*(step 4)* The verbs added at this step fall under the same rules: `agent start` is decided as
`agent stop` is (agents below only); `peek` as reading an agent's state (agents below only);
`wait` and `reports [agent]` as reading reports, where an agent always reads its own and the
ones handed to it; starting and stopping a workflow run is for the user and privileged agents.
*(security review, 2026-12-05)* Starting a run posts its task on the workflow's `enter`, so it
also needs the right to send there, decided as `send #<enter>` is: the can_send rule for an
agent, the `send` permission for a mod (`runs` alone stops a run but starts none); the user is
unrestricted. Before, a privileged agent with an empty `can_send` (or a mod holding only `runs`)
had its text typed into every listener of `enter`. And `run status` / `run log` give an agent
only what the `reports` rule lets it read: a report (`reported`, `to-user`) of its own, handed
to it or from below it; a message (`posted`) it sent, got (directly or on a channel it listens
on) or whose sender is below it; never the brain's records (`brain-asked`, `brain-replied`,
`conducted`, which hold the whole team's reports); and the run's `question` and `reason` without
the text of a report or message it may not read. The user and a mod with `read` read all of it.
Every refusal is written to the daemon's log (6.5). An agent added at run time is
never privileged, is not written into the team file, and counts against `max_agents`;
`agent rm` refuses an agent that still has agents below it.

*(review fixes, 2026-12-05)* Four gaps closed, each a rule now:

- **The copy rule** (`copy` in the refusal): `agent add --like <agent>` made by an agent copies
  only an agent the caller could act on itself - one below it - and the copy may not carry a
  channel right (`can_send`, `listen`) the caller does not hold itself; otherwise a privileged
  agent could add `x --like <root>` below itself and post, through `x`, on channels it may not,
  or read through it traffic it does not listen to. The user is unrestricted, and so is a mod
  (which acts as the user would, within its permissions).
- **The log is the user's** (the user-only rule): `follow-log` is refused to an agent, as it
  always was to a mod. The log is every workspace's: mods' stderr, the conductor's reasons,
  report snippets.
- **A subscription is about the caller's own workspace**: an agent's or a mod's `subscribe` is
  told of its own workspace's events and of those that name none (a topic and nothing else,
  after which what it reads is decided by its scope), never of another team's.
- **A credential is checked on every request**, not only at the hello: it is looked up again in
  memory (no file, no process) before each request, and before each batch of events on a
  subscription, and the connection is closed when it no longer names a running agent (or a mod
  command still running) - "valid while its terminal lives" (and "for the length of that run")
  now holds for connections opened while it was valid.
- **Starts are serialised.** `agent start` and `agent add` take the lifecycle lock `up` and
  `down` take, and the "already running" check and the recording of the new terminal are one
  step under it: of two starts of one agent exactly one starts a process (the other is
  `exists`), and a start asked for while a `down` of its workspace runs, or that waited for the
  lock while one ran, starts nothing (`failed`). Before, both starts made a process and the
  first - a real agent spending quota - was in no list, unreachable by `agent stop` and `down`.

### 6.2 Delivery

A message for an agent (from the user, a parent, a channel or a wire) goes into that agent's
inbox. An agent CLI has one door — its prompt — so the daemon delivers by typing. Typing into
the wrong moment does harm (some CLIs treat Enter while busy as a steer, others queue it, and a
first-run dialog would swallow it), so delivery follows one rule:

1. **Gate.** Deliver only when all hold: an authoritative source (a hook, or OSC 7501) last
   said `idle` or `done`; the terminal has been quiet for 800 ms; nothing has been typed since;
   and the agent has been seen idle by an authoritative source at least once since launch. An
   agent with no hook and no OSC 7501 is *unconfirmed-capable*: typed delivery to it is off
   until the team file opts in for that agent (`deliver = "unconfirmed"`). Silence alone never
   counts as ready.
   *(step 4)* "Last said" is what the program said through a hook or OSC 7501, kept apart
   from the state on its card: a `report` is run in the middle of a turn, so the `done` it sets
   is not a free prompt. "Typed since" means since that `idle`/`done`, and counts every writer:
   a person attached, `send --raw`, and the daemon's own deliveries - so after a delivery the
   gate stays closed until the agent says it is free again, whatever became of the message.
   With the opt-in, and while no hook or OSC 7501 has spoken, the activity source stands in:
   the terminal quiet for the whole activity window (3 s) and nothing typed since its last
   output; such deliveries are always `unconfirmed`. The gate is evaluated on events only -
   mail arriving, an authoritative state change, a delivery ending, and the one moment the
   quiet period ends, which it asks the clock for.
   *(wp22a)* For such an agent its output is an event too, while mail waits behind a closed
   gate and no clock time is asked for: "it has drawn nothing yet" and "something was typed
   since its last output" end with output, which is no authoritative change, so a briefing
   queued at `up` waited until another message arrived. A gate closed for such a reason arms
   its terminal: the next output (one atomic swap per chunk on the output path) looks at the
   gate once, and from there the gate asks the clock for the activity window's end as for any
   printing agent; nothing is polled, and an agent with nothing waiting costs nothing. For this
   source "nothing typed since its last output" is decided by order, not by comparing two
   millisecond times: a shell echoes Enter within the same millisecond, and the tie kept the
   gate shut. The gate's last output is the later of the terminal watcher's and the activity
   source's.
2. **Coalesce.** Everything waiting in the inbox becomes one message, each part under a header
   such as `[from #review · developer]`, blank lines between. One delivery per turn. (This is
   how KohakuTerrarium batches events into a turn.)
3. **Write.** If the program has turned on bracketed paste (`?2004`, tracked from its output),
   send the text inside `ESC[200~ … ESC[201~`. Otherwise send one line with newlines made
   spaces. Above 16 KiB, or when a single line would lose meaning, write the text to a file in
   the workspace's state directory and send "Read <path>".
   *(step 17)* **Superseded: nothing is typed into a terminal that has not turned bracketed
   paste on.** Without it the text arrives as keys: a menu or a dialog takes its characters as
   choices (a `1`, a `y`), and an Enter is a choice made. So the gate (step 1) stays closed, with
   the reason `its input has not turned bracketed paste on, so typed text would arrive as keys (a
   menu would take them as its choices); nothing is typed until it does`, and the terminal's
   turning it on wakes the gate (the terminal watcher sees `?2004h`; nothing polls). Every agent
   CLI pondlet knows turns it on, and so does bash; a program that never does gets no typed
   delivery, and `send --raw` is the person's way in. The one-line form above is still what
   `compose` makes without bracketed paste, but the daemon no longer types it.
   *(step 4)* Control characters other than newline are removed first (a tab becomes spaces),
   so no message can carry an escape sequence, or the end of the paste, into the prompt. A line
   "would lose meaning" when the text has a code fence or an indented line. The file is
   `<config>/workspaces/<id>/mail/message-<ids>.md`.
4. **Submit.** Send Enter as a *separate* write, after the paste echo settles (output quiet for
   150 ms, at most 1 s).
   *(step 17)* **Superseded: Enter only once the screen shows the text.** The quiet wait pressed
   Enter whether or not the text had arrived, which did harm twice with the real Codex
   (2026-12-05). (E) Codex 0.171.0 opened on its own prompt, "Update available … › 1. Update
   now (runs npm install -g @openai/codex) / 2. Skip …": the briefing's text went into the
   prompt, which shows nothing typed, the Enter chose "Update now", and Codex upgraded itself
   and exited. (F) With 0.174.0 under load, the text stayed in Codex's input line, unsent: Codex
   on Windows reads a pasted text as a burst of keys, and takes an Enter it *reads* within 120
   ms of the burst (`PASTE_ENTER_SUPPRESS_WINDOW`, `codex-rs/tui/src/bottom_pane/paste_burst.rs`)
   as a line break; a program that reads its input late reads the text and an Enter written 150
   ms after it back to back (measured with a stand-in, below). Now:
   - Before the text goes in, the delivery subscribes to the terminal and builds its screen from
     the replay (the screen model `peek` uses); after it, it feeds that screen each output. The
     text **shows** when the end of it - its last 24 characters, every space and box-drawing
     character taken out of both, so wrapping, indented continuation lines and frames do not
     matter - appears on the screen (its rows and 200 lines of scrollback) one more time than
     before the write; or a paste placeholder does (`[pasted`, any case: Codex's `[Pasted
     Content 1234 chars]`, Claude Code's `[Pasted text #1 +12 lines]`). Text the screen already
     held does not count.
   - Once it shows, Enter is written when the output has paused 150 ms, counted from the
     agent's own output (at most 1 s after it showed, for a program that never stops redrawing).
     The text on the screen means the program has read it; the pause puts the Enter well past a
     120 ms window counted from that read.
   - Not shown within **10 s** of the write: Enter is **not** pressed. The other writers' bytes
     held meanwhile go in, the agent's input is the person's again, and the person is told, on
     the agent's row (`ls`: `needs you: …`), in `status` (`needs you`), in the TUI and on the
     page (the delivery line): `typed, not sent: its screen did not show the text within 10 s,
     so Enter was not pressed (it may be showing a question). Look with ``pondlet attach
     <agent>``: press Enter there to send it, or clear it; nothing else is typed into it until
     then`. The message stays `typing`, with the note `typed; Enter not pressed: the text did not
     show on its screen`. The daemon's log names what it waited for (`… its screen did not show
     the end of the text ("…") or a paste placeholder within 10 s: Enter not pressed; waiting
     for it to show, for someone to type into it, or for it to end`).
   - **Resolved** - and only then is anything else typed into that agent - by the first of:
     the text showing later with nothing typed into the terminal since (Enter is pressed then,
     after the same pause, and the delivery is confirmed as any other; the log says `the text
     showed late; Enter pressed`); anyone typing into the terminal (a person attached, `send
     --raw`: whatever they did - Enter, clearing the line, answering the question - the message
     is theirs; it is `unconfirmed`, never typed again); or the agent ending (`undelivered`:
     typed again at its next start, into a new process). The wait follows the terminal's output
     and typing through one channel (a reader thread while a delivery is stuck; typing wakes
     it), so nothing polls; a person typing into a screen that shows nothing of it resolves it.
   - What this cannot tell: a program that shows the typed text somewhere other than at its
     input (a menu that echoes it as a search, say) looks like a prompt; a program that hides
     what is typed (a password prompt) never gets its Enter, and the person is told.
   Tested in `crates/pondlet/tests/topology.rs`, `enter_waits_for_the_text_on_the_screen`, with
   recording stand-ins: one opening on a menu whose default is destructive (one says it is
   idle, as a hook could; one says nothing, `deliver = "unconfirmed"`, as in E) - no Enter and
   no line break outside the paste reaches either, the person is told, nothing else is typed,
   someone typing resolves one and the other's end resolves it; one that reads its input 1.5 s
   late and takes an Enter read within 120 ms of other input as a line break (F) - it submits;
   one that reads 12 s late - the person is told, and Enter is pressed when its screen shows
   the text. On the base the menu stand-ins get the Enter and the late one a line break.
   **Which F was: the load, not Codex 0.174.0.** (1) Codex's paste-burst constants are the same
   in 0.171.0 and 0.174.0 (`PASTE_ENTER_SUPPRESS_WINDOW` 120 ms, Windows idle timeout 60 ms; read
   at both tags). (2) With the real Codex 0.174.0 and this rule (2026-12-05, three runs, two agents
   each, ten one-line messages): the text showed 146 and 155 ms after it was typed on a quiet
   machine, 179 and 185 ms during a release build, 108 to 163 ms during three test suites; every
   message was submitted and answered. The old rule pressed Enter 150 ms after the write when
   nothing was printed by then, so whenever Codex took longer than 150 ms to draw the text - as
   it did under load - the Enter reached it before it had taken in the text, inside the window,
   and became a line break; on a quiet machine Codex drew just inside 150 ms, and the Enter waited
   for that output to go quiet, which is why the same flow had worked. (3) A stand-in that stalls
   on its input and then reads the backlog at once reproduces it on the base and not with this
   rule.
   *(polish)* Steps 3 and 4 are **one unit** with respect to every other writer to the same
   terminal: what a person attached or `send --raw` types between the paste and its Enter is
   held and written right after that Enter, so it is never glued onto the delivered message
   (nor is the message submitted with someone's half-typed line). The hold costs no thread and
   no lock across the echo wait: the delivery marks the terminal as taking a message, the
   other writers append to a small buffer (at most 64 KiB; beyond that their write is refused)
   while the mark is up, and the Enter and the buffer go out together under one short lock.
   Found when the benchmark's `send-raw` of `work\r` landed between a 201-message paste and its
   Enter, and the agent never read a line `work`.
5. **Confirm.** The message is `delivered` when the agent reports `working` within 5 s.
   Otherwise it is `unconfirmed`: kept, shown, and **never retyped automatically**.
   *(polish)* A `pondlet report` from the agent after the Enter also confirms it (a report is
   run inside a turn, so the agent took one after the message was submitted), and is settled
   in the same step as the report, before anything the report sets off - the conductor's
   brain, say - reads the inbox. A message counts as waiting in the inbox (`undelivered`, or
   `typing` before its Enter) until then; one whose Enter was pressed is no longer waiting.
   *(step 9)* A hook is the agent's own word, so it confirms the same way: a hook's `working`
   (the turn began) confirms as OSC 7501's does, and the end of a turn after the Enter - a
   hook's `Stop`, `AfterAgent` or Codex's `notify`, or any authoritative `working` →
   `idle`/`done` - settles the message `delivered` through the very settle a report uses (the
   message is *submitted* from its Enter until settled; whichever comes first settles it, once).
   So Codex, which says nothing when a turn starts, has a delivery confirmed when the turn it
   started ends within the 5 s.
6. **Never** while the agent is `working` or `blocked`.
   *(step 4)* Also checked again just before Enter: if the agent turned `working` or `blocked`
   while the text went in, Enter is not pressed and the message is `unconfirmed`.
   *(wp22a)* With the activity source alone (`deliver = "unconfirmed"`, no hook or OSC 7501
   has spoken) `working` means only "printed in the last 3 s", and the echo of the typed text
   is output: every shell and CLI echoes, so Enter was never pressed and the next message was
   typed onto the same line. For that source the check is instead: the terminal printed after
   the gate opened and before the text went in, or the output had not gone quiet (150 ms) when
   the echo wait ran out (1 s after the text) - either is the program busy, not an echo.
   *(step 17)* The echo wait is now step 4's: the output did not pause within 1 s after the
   text showed.
   What it cannot tell apart: work that starts the instant the text arrives and prints only a
   burst ending within the wait looks like an echo; an echo redrawing for over a second looks
   like work. Any other source (a hook, OSC 7501, a report, the backend) keeps the check as it
   was.

*(step 17)* **An agent that never says it is ready.** An agent whose hooks are installed and
have not been heard from has no free prompt as far as the gate knows (step 1), so mail waits -
rightly, if it sits at a question. For the first 30 s after its start the delivery line says
`waiting for its hooks to say it is ready (not heard from since it started)`; after that the
person is told, as for a stuck delivery (`ls`, `status`, the TUI, the page): `the agent has not
said it is ready; it may be showing a question: ``pondlet attach <agent>```. For Codex, which
says nothing until a turn ends, it adds `(Codex says nothing until a turn ends: with deliver =
"unconfirmed" its first message is typed once its screen is quiet)`. The gate asks the clock for
that moment (the time the daemon already keeps for gates); it costs nothing while nothing
waits, and the notice goes when its hooks speak or nothing waits any more.

*(step 17)* **No update prompt for Codex.** pondlet starts Codex with `-c
check_for_update_on_startup=false` (before the agent's own arguments; after alc's `--`) whenever
it knows the agent runs Codex - the program or the alc launcher's `agent` is `codex`, or `hooks
= "codex"` - **whatever its `hooks`**, since the prompt opens with or without them (E's agent
had `hooks = "none"`); not when the agent's own arguments set the key. Codex's source
(`codex-rs/core/src/config/mod.rs`): "When `true`, checks for Codex updates on startup and
surfaces update prompts. Set to `false` only if your Codex updates are centrally managed.
Defaults to `true`"; its reference (learn.chatgpt.com/docs/config-file/config-reference, read
2026-12-05): "Check for Codex updates on startup". A `-c` lasts for the run; `config.toml` is
not written. `pondlet check` says so in a note per agent; the daemon's log says what was done.
`tui.disable_paste_burst` ("Disable burst-paste detection in the TUI (default: false)") is
**not** set: with it off Codex would take each typed character as a key and a line break in a
message as Enter. The other tools: Gemini CLI has `general.enableAutoUpdateNotification`
("Enable update notification prompts", default `true`, geminicli docs `reference/configuration.md`)
in its settings, which pondlet writes for a run only when it installs Gemini's hooks, and
whether that notification takes keys is not documented - **open**; Claude Code, Qwen Code and
Droid: no documented per-run switch for a start-up prompt was found - **open**. Step 4 keeps
an Enter out of any of them.

*(step 4)* A message's status is one of `undelivered`, `typing`, `delivered`, `unconfirmed`,
`read` (handed over by `wait`, so not typed as well) and `cancelled` (its run ended, or its
agent was removed, first). A message the daemon was typing when it died loads as
`unconfirmed`: it may have reached the prompt, and nothing is typed twice.

A channel delivers each message to every listener except the sender. Undelivered and
unconfirmed mail is visible (`pondlet ls`, the TUI) and survives a daemon restart.

*(fixes, wp20b)* **Bounded inboxes.** At most **500 messages**, and at most **16 MiB** of text,
wait (`undelivered` or `typing`) for one agent. A message that would pass either is refused -
nothing is queued, nothing dropped - with `refused` and `refused by the waiting-mail rule:
'<agent>' already has …; nothing was queued`, which says what to do (wait until the agent has
taken what waits - `pondlet status <agent>` shows its inbox - or send fewer messages, or put
the text in a file and send its path). A channel post reaches all its listeners or none: every
listener's room is checked first. The refusal is in the daemon's log with who asked, like every
refusal. A report or a wire to a full inbox is refused the same way (the reporting agent's
`pondlet report` gets the error). The briefing is exempt (one small message per start). Why:
one agent posting large channel messages to a listener that is busy for a long time grew the
daemon's memory and `mail.jsonl` without bound; no honest team keeps hundreds of messages
waiting for one agent, since everything waiting is typed as one delivery at its next free
prompt. The limits are `pondlet_core::mail::{MAX_WAITING, MAX_WAITING_BYTES}`.

A wire fires when its `from` agent finishes a turn. It carries what the agent said last: the
turn's final message when the CLI's turn-end hook provides it (Claude Code, Codex, Goose, Qwen
and Gemini CLI do), else text the agent passed to `pondlet report`, else nothing — and a wire
with nothing to carry does not fire, and says so in the run log. It arrives as
`[wire from <agent>]`, after the wire's `prompt` if it has one.

Which of two rules a wire follows depends on whether the agent's hooks speak.

**An agent whose hooks have not been heard from in its current run** (none installed, or a
tool that ignores them) *(step 4)*: a report fires the agent's wires at once with its text; the
end of that turn (an authoritative `working` → `idle`/`done`) then fires nothing more. A turn
that ends with no report has nothing to carry: its wires do not fire, and the daemon's log (and
the run's, if one is going) says so. A wire to the agent's own parent carries the report, so
the parent does not get it twice. The message is the header, the prompt, a blank line and the
text.

**An agent whose hooks have been heard from in its current run** *(step 9)* (its `hook` source
has spoken at least once — not merely "installed", so a tool that ignores the hooks keeps the
rule above):

- **Its wires fire once per turn, at the turn's end**: on the hook event that ends the turn
  (`Stop`, `AfterAgent`, Codex's `notify`), whether or not a hook said the turn began. Each
  carries the turn's final message from that hook; else the text of the turn's last report;
  else nothing, and then it does not fire and the logs say so.
- **A report only goes up**: it is queued for the parent (or kept for the user) as
  `[report from <agent>]`, sets the agent `done` or `blocked` as before, and is remembered as the
  turn's report; it fires no wire. So a report and a turn end make one wire message, never two.
- **A wire to where the turn's report already went** (the parent, typically) does not fire when
  it has no final message to add — the report is there. With a final message it fires, so the
  parent gets the report and the turn's last words as two messages (coalesced into one delivery
  when both wait).
- A report made before the agent's hooks were first heard from fired the wires at once (the rule
  above); that turn's end fires nothing more.
- A wire to the built-in top agent is not fired at a turn end: the conductor takes reports
  (6.3), as before.
- The final message is cleaned (control characters other than newline and tab removed; delivery
  removes them again when it types) and cut at 64 KiB on a character boundary, saying so.
  `pondlet hook` cuts it at 64 KiB before sending, too.
- What the wires queue at a turn end is mail like any other: typed by the delivery rule above,
  one unit against every other writer. Nothing a hook sets off types into a terminal itself.

`pondlet report "<text>"` is the way up: it goes to the agent's parent (the root, in a flat
team) as `[report from <agent>]`, and to the user when there is no parent.
*(step 4)* A report whose parent is the built-in top agent goes to the user until step 5 runs
that agent.
*(step 5)* It still does, unless the conductor has a brain, a run is going, the report is not
`--blocked`, and no wire to an agent routes it: then the brain is asked (6.3). A wire whose `to`
is the conductor (or `root` naming it) hands it the report the same way instead of queueing mail
no one would type; the conductor has no inbox.
*(merge)* For an agent whose hooks speak, whether a wire routes the turn is known only at the
turn's end, so a report it makes for the conductor within a turn waits for that end: the report
is recorded as the conductor's, and when the turn ends the brain is handed the turn's last
report - once, however many reports the turn made - unless a wire fired at that end, in which
case the brain is not asked. A report made outside a turn (no hook said one began) is decided
at once, by the rule for an agent without hooks.
`pondlet report "<text>"` sets the agent `done` and `pondlet report --blocked "<question>"`
sets it `blocked`, both with source `report` *(step 3: the plain report's state was
unspecified; a report is the outcome of a task, so `done`)*.

*(briefing)* **The briefing.** When the daemon starts an agent's terminal - `up`, `agent start`,
`agent add`, any start that makes a new process (a new process remembers nothing) - and the agent
has a role and `brief` is not `false` (5.4), it puts one message in the agent's inbox, from
pondlet itself (`from` is `<APP>`, `via` is `briefing`, typed under `[briefing from pondlet]`).
There is no "reconnect to a terminal still running" in this daemon (a terminal lives and dies
with it), so every start that makes a process is briefed and nothing else is. Never the built-in
top agent. Built in `crates/pondlet/src/daemon/briefing.rs`.

- **Content.** The role (trimmed, cut at **4 KiB** on a character boundary - the same cap as the
  conductor's own role - with `[the role is cut here at 4 KiB; the whole of it is in <path>]`, or
  without the path for `role_text`); a role file that cannot be read is replaced by one sentence
  saying so, and the daemon's log says why. Then, from the team file, one plain sentence each:
  `You are "<agent>" in the pondlet team "<team>".`; where its reports go (its parent; for a
  parent that is the built-in conductor, that it decides during a run and the user gets them
  otherwise; the user when it has no parent); who works under it, with how to give them a task,
  when anyone does; the channels it listens on and those it may post on, with the command; how
  to report (`pondlet report …`, `report --blocked …`); and last, that the briefing is from
  pondlet, no reply is needed, and to wait for the next task (not "the first": a restart in
  the middle of work is briefed too). Agents added later are not in an earlier briefing. Wires are not described (they act without the agent doing anything).
- **Delivered by the ordinary rule.** It is mail: the gate (so it waits for the agent to have
  said it is idle - a first-run screen never gets it), the same paste path, Enter as its own
  write, confirmation. Two differences, in step 2: a waiting briefing is typed **alone**, and
  **first** - a message already waiting (sent to a stopped agent, say) is typed in the next
  delivery, by the rule, after the briefing's turn. A briefing still waiting when its terminal
  ends, or when the agent is started again, is `cancelled` (it was for that process).
- **It has no side effects on the team's machinery.** Each guarantee, how it is kept, and the
  test that pins it (`crates/pondlet/tests/topology.rs`, each failing without its mechanism):
  - *No run's round, holder or log.* It is queued without the run's tag (so a run's end does
    not cancel it) and is never written to the run log; step 2 skips the run's round counting
    and holder for a delivery that is a briefing (`a_briefing_is_no_runs_business`: without
    this, the briefing's delivery counts the run's waiting task as a round and the task's own
    delivery repeats it, which the loop guard ends as `out-of-rounds`).
  - *The briefing turn.* The turn the briefing starts is the agent's **briefing turn**: from
    the briefing's Enter (the daemon marks it before pressing Enter and stamps it with the time
    of the last thing typed once Enter is written) until that turn is seen to end - an
    authoritative `working` → `idle`/`done`, or a hook that ends a turn, the same moment that
    settles a submitted message today - or until anything else is typed into the terminal (a
    person attached, `send --raw`, a later delivery: whatever starts then is not the briefing's).
    Its end **fires no wire**, carries no final message and logs no skipped wire in any run
    (`the_briefing_turn_fires_no_wire`).
  - *Not a report, not an answer.* A `pondlet report` made in the briefing turn confirms the
    briefing and goes nowhere: no report is recorded (so `wait` and `reports` never see it), no
    message to a parent, no wire, no brain; the agent's state is left to its turn's end; it
    answers `to: "pondlet"` and the daemon's log keeps its first line
    (`a_report_in_the_briefing_turn_goes_nowhere`).
  - *The conductor's brain.* Beyond the report above, the run's stall check does not count an
    agent as quiet while its briefing is about to be typed (waiting, and the agent's gate can
    open: a hook or OSC 7501 has spoken, or `deliver = "unconfirmed"`); while it is typed the
    existing `delivering` holds the check off, and in the turn after it the agent's own state
    does. So the brain is never asked about a situation the briefing is still changing. A
    briefing that can never be typed holds nothing up, and the briefing turn is deliberately not
    a hold of its own: an agent that never says `working` after it would otherwise keep a stall
    from ever being asked about. A stall already asked about is not asked again, since the
    briefing adds nothing to the run's log. Pinned in `crates/pondlet/tests/conductor.rs`
    (`a_briefing_wakes_no_brain`: a run that is stalled from its start begins while a briefing
    waits for the terminal to be quiet; the report part too).
  - *Not ahead of the rule.* Ordinary gate: nothing is typed before the agent said idle
    (`a_briefing_waits_for_the_gate_and_goes_first`, which also pins the order).
- **Visible.** `status <agent>` has a `briefing` line (`briefed 2m ago (message #3)`, `waiting
  since …`, `typed …, not confirmed`, `off (brief = false)`, `none: it has no role`), from
  `AgentView.briefing` (`docs/ipc.md`); the inbox panel of the TUI and of the page shows it as
  `briefing from pondlet` like any other message; a mod's message events carry it with
  `briefing: true` (6.5); the run log is not touched. `graduate` is
  unaffected: it carries the role as before and the briefing is a run-time message, not in the
  team file. Performance: one message per start, no process, no poll.

*(briefing)* **Finding pondlet.** The daemon sets `PONDLET_BIN` (`<APP>_BIN`) for every agent to
its own executable, as for mods. It changes the agent's `PATH` **only when it must**: it searches
the `PATH` the agent would get (the launch's, else the daemon's own) for `pondlet` - a plain
look at each entry in order, with each of `PATHEXT`'s extensions on Windows (default
`.COM;.EXE;.BAT;.CMD`), no process - and compares the first hit with its own executable by
canonical path. (1) The first hit is the daemon's own executable: `PATH` is passed on exactly as
it is, byte for byte - no folder moved ahead of the user's order, nothing duplicated. (2) No
`pondlet` is found, or (3) another build is found first: the daemon's folder is put in front of
that `PATH` (on Windows the variable is matched whatever its case). So `pondlet` in an agent's
terminal - the skill's `pondlet report` - is the same build as the daemon (no version skew),
even for a user who built from source and never edited `PATH`. Canonical paths are compared, so
a symbolic link to the daemon's executable counts as the same; a hard link or a copy elsewhere
does not, and then case 3 applies. Hook commands already name the daemon's executable by its full
path, and are unaffected. Behind a launcher (`launcher = "alc"`) the environment is the
launcher's: alc is itself found through that `PATH`, and its local launch (`--no-share`, which
pondlet always passes) leaves its environment to the agent it starts - its `env_clear` calls
are on its remote and shared paths only (read in `alc-main/src`, not run) - so the agent CLI
under alc gets the same `PATH`. The remaining cost is in cases 2 and 3 only: with the daemon's
folder in front, a program in that folder with the same name as another one later on the `PATH`
(the agent's CLI, say, when pondlet lives in a shared folder such as `~/.cargo/bin`) is found
first. Tested in `crates/pondlet/tests/topology.rs` with a stub agent that runs `pondlet
report` by name, one test per case: `a_path_that_finds_this_pondlet_is_left_alone` (1),
`an_agent_finds_pondlet_without_it_on_the_path` (2), `another_pondlet_first_is_overtaken` (3).

*(step 17)* **Finding the agent's program.** `run = ["codex"]` failed on Windows with `%1 is not
a valid Win32 application (os error 193)`: a folder on `PATH` (mise's shims; npm's global folder
is the same) holds both `codex`, an extensionless script for Unix shells, and `codex.exe`, and
`portable-pty` takes the bare name in a folder before trying any extension. The built-in backend
now finds `argv[0]` itself, as `cmd.exe` does, in the `PATH` and `PATHEXT` the program will be
started with (the spec's `env` - the team file's, the launch's, the daemon's `PATH` change above -
else the daemon's own), with no process: each `PATH` folder in order (a relative one taken from
the agent's `cwd`); in each, the name with each `PATHEXT` extension in order (default
`.COM;.EXE;.BAT;.CMD`), or the name itself when it already ends in one of them. A file without
such an extension is never taken. A name with a path in it (`\`, `/` or `:`) is taken as given,
relative to the agent's `cwd`, and only when that file does not exist is each extension added.
A first match that is neither `.exe`/`.com` nor `.bat`/`.cmd` (another `PATHEXT` entry, such as
`.JS`) is refused, not skipped: the shell would run it, so a later match is not what was meant.
Nothing found: the error names the extensions looked for and every folder searched. A `.cmd` or
`.bat` (npm's shims) is run by `cmd.exe` from the system folder - `cmd.exe /d /e:ON /v:OFF /c` -
and is the one exception to "never a shell string" (9.2): the arguments are quoted as Rust's
standard library quotes them for a batch file since CVE-2024-24576 (each argument with anything
but letters, digits and `#$*+-./:?@\_` in double quotes, `"` doubled; one with a line break is
refused with a message saying to start the program it runs directly), and the line reaches
`cmd.exe` in the variable `PONDLET_BATCH_LINE`, which `cmd.exe` expands once and clears before
it runs the line: expanded text is not expanded again, so `%` arrives as typed, and `&`, `|`,
`^` stay inside their quotes. Ctrl+C in a batch file's terminal is `cmd.exe`'s "Terminate batch
job (Y/N)?", so `codex.exe` is better than `codex.cmd` where both exist. The terminal still
reports the argv as written, and which tool an agent is (for hooks) still comes from the file
name in it (`run = ["codex"]` is `codex`). Unix is unchanged (`execvp`'s search). Tested in
`crates/pondlet-term/tests/pty.rs` with copies of the stub program and a `.cmd` stand-in:
`a_bare_name_finds_the_program_not_the_script`, `a_batch_file_receives_its_arguments_intact`
(spaces, `&`, `%`, `%PATH%`, `!`, `|<>^`, quotes, a trailing `\`, an empty argument),
`pathext_order_is_respected`, `a_name_with_a_path_is_taken_as_given`; and the search alone in
`crates/pondlet-term/src/program.rs`.

*(step 17)* **A turn end heard twice.** With Codex 0.171.0 the daemon's log showed `hook codex
notify -> done` twice within 1.6 s after one turn, the briefing. Codex never says a turn began, so
every `notify` takes the "ends a turn no hook said began" path and ends the turn again. A second
end, with no turn in between, is not harmless: (1) after a briefing, the first end clears the
briefing mark and carries nothing, and the second then fires the agent's wires with the briefing's
reply (a test showed it doing so before the fix); (2) after any turn, its wires fire a second time
with the same text, which in a run is the very repetition the loop guard holds; (3) a message
typed into the agent between the two (the first `done` opens the delivery gate) is settled as
delivered by a turn end that came before it (read in the code, `settle_submitted` in
`turn_ended`; not tested on its own). So the hook request carries the tool's own turn id
(`turn`, from Codex's `turn-id`), and a turn end with the same id as the last one applied for the
agent in this run is heard (the log says `repeats the end of turn <id>; heard, not applied`) and
not applied, as a stale hook is. A turn end with a new id, or with no id, is applied as before.
The applied line in the log names the id (`hook codex notify -> done (turn <id>)`), so a later
run with the real CLI shows whether its repeats share an id. Tested in
`crates/pondlet/tests/hooks.rs`, `a_codex_turn_end_heard_twice_counts_once`.
*(step 17, later the same day)* **Correction: the repeat was not the same turn.** With the real
Codex 0.174.0 and the log line above, the two `notify` calls after the first message carried
two ids, and the second's message was `{"title":"Reply READY only"}`: Codex names a new thread
in a turn of its own and runs `notify` for that turn too (once per thread; the next message
gave one `notify`). Same-id repeats stay handled as above. The title turn is now dropped where
the payload is read (`hooks/codex.rs`): an `agent-turn-complete` whose message is a JSON object
with the one key `title`, a string, is not the agent's turn - no state, no turn end, nothing
carried. Before, it ended the turn a second time and fired the agent's wires with the title
(the same test, with a title turn added, fails on the code before the change). An agent whose
own reply is exactly such an object would be missed; the applied log line now also shows the
start of each final message (`final: "…"`).

### 6.3 The top agent, two ways

1. **Any agentic tool, through a skill.** `pondlet skill install` puts a skill where the tool
   reads skills (`.claude/skills` for Claude Code, which does not read `.agents/skills`;
   `.agents/skills` for the others; per-tool exceptions in a table); `pondlet skill print`
   writes it out. The verbs map one to one onto KohakuTerrarium's root tools, so a graduated
   team keeps its habits:

   | pondlet | KohakuTerrarium |
   |---|---|
   | `pondlet status` | `group_status` |
   | `pondlet agent add <name> [--like <agent>] [-- argv…]` | `group_add_node` |
   | `pondlet agent rm <name>` | `group_remove_node` |
   | `pondlet agent stop <name>` / `agent start <name>` | `group_stop_node` / `group_start_node` |
   | `pondlet send <agent> "<msg>"` | `group_send` |
   | `pondlet send "#channel" "<msg>"` | `send_channel` |
   | `pondlet wait [agents…] --timeout 9m` | — blocks until a report arrives; a timeout is not a failure *(step 4: exit 5 and `"timed_out": true`; reports handed to the waiting agent are marked `read`, not typed in again)* |
   | `pondlet reports [agent]` | — |
   | `pondlet peek <agent> [--lines N]` | — the agent's recent screen as plain text, without attaching. For looking at a worker that is stuck or silent; not a substitute for reports *(step 4: the output is interpreted by a small screen model - cursor moves, erasing, scroll regions, the alternate screen - not stripped, because agent CLIs and ConPTY redraw in place and stripped output is every frame run together. Fixes, wp20b: the model takes any bytes an agent prints - parameters up to `usize::MAX` saturate, every cursor sum is clamped, so no sequence can panic it (a fuzz test feeds 320 000 generated sequences at sizes from 1x1 up and checks the cursor and grid after each); a screen is at most 1000 columns and a million cells whatever its caller asks)* |
   | `pondlet report "<outcome, evidence, next>"`, `report --blocked "<question>"` | — every agent, not only the top one |
   | `pondlet run <workflow> "<task>"`, `run status` | — |
   | `pondlet board set`, `board append` | — |

   The discipline the skill teaches: you drive agents below you only, and reports are the only
   way up; give each worker one precise task and say how it ends (`pondlet report`); after
   delegating, end your turn — reports are typed into your prompt as `[report from X]`; use
   `pondlet wait` only if you must stay in your turn; never sleep and poll; use
   `report --blocked` with a question when a human is needed; never put a secret in a report.

   *(step 5)* As built: the skill is one `SKILL.md` (`name: pondlet`, a `description`, 3.1 KiB in
   all) with a section for a worker (how to report, what not to do) and one for the lead
   (the verb table and the discipline above). Every `pondlet …` it shows is parsed by the real
   CLI in a test, so the two cannot drift. `skill install` writes only inside the workspace (`-C`,
   else the nearest folder upward with a team file, else the current one), says which files it
   wrote, and changes nothing when they are already current; only `--global` writes under the
   home directory. Without `--tool` it writes `.agents/skills/pondlet/SKILL.md` and
   `.claude/skills/pondlet/SKILL.md`, which between them every tool below reads except `cursor`
   and `kiro`, whose own folders are the documented ones (`--tool` installs there; *(polish)*
   `skill install --tool <unknown>`'s hint says so, derived from the table). The per-tool
   table, checked on 2026-12-04 against each tool's own documentation:

   | `--tool` | Folder it installs to | Also reads `.agents/skills` | Source | Status |
   |---|---|---|---|---|
   | `claude` | `.claude/skills` | no | code.claude.com/docs/en/skills | confirmed |
   | `codex` | `.agents/skills` | (native) | developers.openai.com/codex/skills | confirmed |
   | `opencode` | `.agents/skills` (its own: `.opencode/skills`) | yes | opencode.ai/docs/skills | confirmed |
   | `gemini` | `.agents/skills` (its own: `.gemini/skills`) | yes | geminicli.com/docs/cli/skills | confirmed |
   | `goose` | `.agents/skills` | (recommended) | goose-docs.ai, using-skills guide | confirmed |
   | `qwen` | `.agents/skills` (its own: `.qwen/skills`) | yes | qwenlm.github.io/qwen-code-docs, skills | confirmed |
   | `copilot` | `.agents/skills` (its own: `.github/skills`) | yes, "depends on the surface" | docs.github.com, about agent skills | confirmed |
   | `cursor` | `.cursor/skills` | said to, reported not to load for some | cursor.com/docs/context/skills (now redirects to a differently branded page) | **unconfirmed** |
   | `amp` | `.agents/skills` | (native) | ampcode.com/docs/customize/skills | confirmed |
   | `antigravity` | `.agents/skills` | (native; `.agent/skills` legacy) | antigravity.google/docs/skills | confirmed |
   | `kiro` | `.kiro/skills` | from CLI 3.7.1 | kiro.dev/docs/skills | confirmed |
   | `droid` | `.agents/skills` | yes | docs.factory.com/cli/configuration/skills | confirmed |

   The entries were read from those pages by a research pass on 2026-12-04, not by running the
   tools (no real agent CLI is started here).
2. **pondlet's own simple top agent.** A root with no `run`: `conductor = { … }`.
   - *Without a brain* it is deterministic: wires route each turn's output; a report no wire
     routes goes to the user and the run shows "waiting on you"; the run finishes when anything
     reaches `finish`; `max_rounds` counts deliveries and `timeout` is wall-clock; the same
     text from the same sender typed into the same agent twice ends the run as `out-of-rounds`
     (a loop guard; *(fixes, wp20b)* keyed on sender, recipient and text - 6.4). *(wp23)* No
     longer ends it: the message is held and the run waits on the top agent, then on the
     person (6.4, "A loop is handed to the top agent"); a conductor without a brain cannot
     step in, so its runs go to the person.
   - *With a brain* (`brain = ["claude", "-p"]` — any agent CLI's one-shot mode, as an argv) it
     is consulted only when a report arrives that no wire routes, or the run has stalled (every
     agent idle, nothing in flight) - *(polish)* or the user writes to it during a run.
     *(merge)* For a worker whose hooks speak, "a report no wire routes" is decided at the end of
     the turn the report was made in, when its wires have fired or not (6.2): the brain is asked
     at most once per turn, and never about a turn a wire took. The call is one-shot and
     **stateless**, so the run log
     reproduces it. On stdin: the roster (name, one-line role, state, inbox count), the
     workflow (enter, finish, rounds used and left, time left), the triggering report (capped
     near 8 KiB), the last 20 run-log lines, and the allowed actions. The reply must be one
     JSON object:
     `{"actions":[{"send":{"to":"<agent|#channel>","message":"…"}} | {"finish":{"summary":"…"}} | {"ask_human":{"question":"…"}} | {"wait":{}}],"why":"…"}`
     — at most three actions, each checked against the topology rules. An invalid reply is
     retried once with the error; a second failure sets the run `blocked` with the raw reply
     logged. Each brain call counts as a round, and its prompt and reply are logged. pondlet
     has no provider stack: the brain is somebody else's CLI. One process per *decision* is
     within the performance rules, which forbid a process per request, poll or keystroke.

   *(step 5)* As built, where the text above left a choice:

   - **Only while a run goes.** The brain decides the next step of a workflow run; outside a
     run a report for the conductor goes to the user, as without a brain. A `report --blocked`
     goes to the user even during a run: the worker asked for a person.
   - **The conductor is not a terminal.** `up` does not list it as "not started": its note says
     it is the built-in top agent, run by the daemon, and `ls` shows its state as `conductor`.
     `attach`, `peek`, `send --raw`, `agent stop` and `agent start` on it answer
     `unsupported` and say what it is.
   - *(polish)* **The person talks to it.** The top agent is who the human talks to, so during
     a run `pondlet send <conductor> "<text>"` from the user is accepted: the text is written
     to the run log (`posted: user → <conductor>`), resumes the run if it waits on the user (a
     `resumed` record), and is the brain's next trigger, of kind `human` (its text in the
     situation as a report's is; asked in turn if the brain is thinking; a call that counts a
     round like any other). With no run going it is refused (`not-running`) with the command
     that starts one; a conductor without a brain refuses it as `unsupported` (nothing would
     read it); an agent may not send to it (control flows down). The reply's `status` is
     `for-conductor` and its `id` 0: the conductor has no inbox. *(merge)* The TUI's `m` (and
     its `message` button, shown only then) on the conductor opens an input titled "message to
     <conductor>'s brain" while a run goes; otherwise it says the daemon's own refusal, from
     the same function (`protocol::conductor_refusal`), and sends nothing.
   - **Stalled** means: every running agent `idle` or `done`, none delivering, none of the run's
     mail waiting or being typed, *(merge)* none whose hooks speak with a report waiting for its
     turn's end (6.2), the brain not thinking, and the run not waiting on the user.
     It is looked at when an agent's state changes, when a delivery ends, and when a run starts
     (a task nobody listens for is stalled from the start) — never on a timer. A stall is asked
     about once per change in the run: after any decision, it is not asked about again until the
     run's log grows (a delivery, a report, a post, the user's send).
   - **On stdin**, a short instruction (the reply format and the rules), the conductor's own role
     (its `role`/`role_text`, cut at 4 KiB), then one JSON block: `team`, `conductor`,
     `workflow {name, task, enter, finish, rounds_used, rounds_left, time_left_s}`,
     `trigger {kind: report, from, text, truncated, bytes}`, *(polish)* `{kind: human, from:
     user, text, truncated, bytes}` or `{kind: stalled}`, `roster
     [{name, role (first line), parent, state, inbox}]` (the conductor itself excluded),
     `recent_log` (the last 20 run-log lines as `run log` words them, each cut at 300
     characters), and `allowed {send_to, send_on, actions, max_actions: 3}`. The report's text
     is cut at 8 KiB on a character boundary. A retry is the same prompt plus the error and the
     first 1 KiB of the reply that failed.
   - **Reading the reply.** Tolerated around the one object, in this order: the whole reply is the
     object (whitespace aside); else exactly one Markdown code fence (```` ``` ```` or
     ```` ```json ````) holds a JSON object; else exactly one balanced `{…}` in the text (strings
     respected) parses as an object with an `actions` key. None, or more than one, is an error.
     The object has `actions` (one to three) and an optional `why`, nothing else; each action has
     exactly one key; `send` needs `to` and a non-empty `message`, `finish` a `summary`,
     `ask_human` a `question` (each at most 64 KiB), `wait` an empty object; `finish` must be
     last and does not go with `ask_human`. Anything else is invalid and asked again.
   - **A failed call is an invalid reply.** A brain that exits non-zero, cannot be started, or
     does not answer within its `timeout` (default 5 min, at most 30) counts as an unusable
     reply: asked again once, then `blocked`. Its stdout is read up to 256 KiB.
     *(polish)* A failed call is said in one line - the exit status and the last non-empty
     line of its stderr, cut at 160 characters - wherever it is shown (`run status`, `ls`, the
     run log, the daemon's log); its whole stderr (the last 256 KiB) is kept in
     `<config>/workspaces/<id>/runs/<run id>/brain-<call>-<attempt>.stderr`, a file in the
     run's own folder, and the `brain-replied` record's `error` and the daemon's log line name
     that path. Nothing is written outside pondlet's own directories.
   - **Actions** run as the conductor's own identity (the root): `send` to an agent needs the
     hierarchy rule (agents below it), to `#channel` its `can_send`. A refused action is written
     to the run log (`conducted`, "not performed: <rule>") and to the daemon's log with its rule,
     and the decision's other actions are performed. When every action is refused, the run waits
     on the user with that said. A message is typed as `[from <conductor>]`; a post on the
     workflow's `finish` finishes the run as any post there does.
   - **`ask_human`** makes the run wait on the user with the question: `run status`, `ls` (and
     `ls --json`'s `workspaces[].run.question`) show it, and a `runs` event is pushed. Reports
     that arrive meanwhile are added to what it waits on, not sent to the brain. The user's next
     `send`, to an agent or a channel, resumes the run (a `resumed` record); *(polish)* so does
     a `send` to the conductor itself, which answers it directly: the brain is asked with the
     person's text as a `human` trigger. **`blocked`** is the
     same wait, with the run's state `blocked` until then. **`finish`** ends the run `finished`
     with the summary in its reason; **`wait`** is logged and does nothing.
   - **The brain's loop guard.** The same actions twice in a row on an unchanged situation — the
     same trigger (kind, sender, text) and the same roster (each agent's state and waiting mail)
     — end the run `out-of-rounds`. The delivery loop guard (6.4) still holds for its messages.
   - *(wp23)* **A loop is the brain's trigger.** When the delivery loop guard holds a message
     and the conductor is the top agent that can step in (6.4), the brain is asked with
     `trigger {kind: loop, from, to, text, truncated, bytes, note}` (the note says what was
     held and what each decision does). No new decision: a `send` is another instruction - the
     run goes on and the held message is dropped (a `resumed` record, `how`: "sent another
     instruction…"); `finish` ends the run; `ask_human` hands the run to the person with the
     question; a decision of only `wait`, or of only refused actions, hands it to the person
     too ("did not act on it"). Letting the same words through once needs no decision of its
     own: the brain can `send` them itself, which is a different sender and so no loop; adding
     a `let_through` action would have been a second way to do the same thing. A brain that
     gives no usable reply twice sets the run `blocked` as before, and the held run goes to the
     person with it.
   - **The process.** One per call, started on a thread of its own, never on a request's path:
     the argv as written (no shell), in the conductor's `cwd`, without the daemon's agent
     credential in its environment, with no console window on Windows and in a process group of
     its own on Unix. Its process tree is ended when it answers (anything it left running), at
     the timeout, when the run ends (`run stop`, a timeout, `down`, `finish` reached another way)
     and when the daemon stops. A call that comes back after its run ended is dropped and said in
     the daemon's log. *(review fixes, 2026-12-05)* Every wait on a call has a deadline, so the
     run's `in_flight` can never stay set (a run with it set is never consulted again): when
     putting the brain in a tree failed (it is logged), a kill ends the brain's own process
     directly (a handle kept from its start, so the pid cannot have been reused); a brain still
     running 10 s after it was killed is abandoned and logged; after it exits its output is read
     for at most 2 s more - a process it left behind holding its stdout is not waited for - and
     the reply is what it wrote; and `in_flight` is cleared whenever the call's thread ends
     without a decision (a panic included), with the reason logged.
   - **A daemon that dies mid-call.** The run is marked `failed` when the daemon next brings the
     workspace up (6.4), as any run cut short. The brain goes with the daemon: on a graceful stop
     it is ended explicitly; on Windows its job object ends it even when the daemon is killed.
     On Unix a daemon killed with `SIGKILL` cannot end it; it is left to finish on its own and
     its answer is never read (not tested).
     *(2026-12-08)* A call a stop (or the run's end) cut short is not an unusable reply and is
     not asked again; it is recorded and logged as cut short. Once the daemon is stopping no
     brain is started (checked under the lock the stop's sweep takes, so a call registered
     before the sweep is ended by it and one after it starts nothing), and the stop waits - at
     most 20 s - for every call it ended to be gone, and its outcome recorded, before the daemon
     exits, so a brain started in the instant the stop began, not yet in its job, is ended and
     waited for too. Before,
     the cut-short call was asked again and a second brain could start as the daemon exited,
     in no job and never ended (CI run 48033698162). Left open: a daemon *killed outright* in
     the few milliseconds between a brain's start and its job leaves that brain running; only
     starting it suspended and resuming it once in its job would close that.

### 6.4 Workflows and runs

`pondlet run <workflow> "<task>"` creates a run: it posts the task at `enter`, then the
topology carries it. `pondlet run status [<id>]` shows where it is (which agent holds it,
rounds used, time left); `pondlet run stop <id>` stops it and leaves the agents idle;
`pondlet run log <id>` prints the run's JSONL as a readable trail. A run ends as `finished`
(something reached `finish`), `stopped`, `timed-out`, `out-of-rounds` or `failed` (an agent
died). Without any `[[workflow]]`, the team still works: the user or the top agent sends
messages by hand.

*(step 4)* One run at a time per workspace: a message carries no run id into a prompt, so two
runs through the same agents could not be told apart. Every message queued while a run goes
belongs to it; when it ends, its messages still waiting are `cancelled`, so the team goes quiet
instead of carrying on. `failed` means an agent ended on its own while the run went (`agent
stop`, `down` and `run stop` are not failures; `down` ends the run as `stopped`); a run the
daemon was carrying when it died is marked `failed` when the daemon next brings the workspace
up. A report no wire routes that goes to the user marks the run "waiting on you" until the
user sends something.

*(fixes, wp20b)* **Rounds and the loop guard, exactly.** A round is one delivery of the run's
mail **that was typed** (or one brain call, 6.3). The round is held when the delivery starts
(step 2 of 6.2) - so deliveries in flight at once cannot together pass `max_rounds` - and
counted, with the run log's `round` and `delivered` lines, once the text is in the terminal; a
delivery that could not be typed (the file for a long message could not be written, the
terminal refused the write) gives it back, and its retry costs one round in all. The loop
guard's key is **(sender, recipient, text)** (the text with its whitespace normalised): a real
loop repeats with the same sender, so two workers each telling their lead "done" in different
turns are not one, and the same worker sending its lead the same text again is. A message the
user sent (`from` is `user`, and no agent is named `user`) is never a loop and is not checked,
though it still belongs to the run and its delivery is a round: the user typing `continue`
twice does not end a run. The guard records a delivery's texts only once it was typed, so a
retry never trips the guard on itself. The `out-of-rounds` reason names both:
`'<sender>' sent '<agent>' the same text twice (the loop guard)`. Before this, the key was
(recipient, text), and the round was counted before anything was written: two workers' "done"
ended runs, and a failed write's retry ended the run on its own text. Pinned in
`crates/pondlet/tests/topology.rs` (`the_loop_guard_keys_on_the_sender`) and `run.rs`'s tests.
*(wp23)* The guard's key and what it checks are unchanged; what happens when it trips is not
`out-of-rounds` any more - see the next paragraph. Outside a workflow run there is no guard at
all (it counts a run's deliveries; a team without a run is not affected).

*(wp23, the owner's decision of 2026-12-05: "keep the loop rule, but the top agent should be
able to step in and deal with it")* **A loop is handed to the top agent.** When the guard
trips, the delivery is not made and the run is **held**: it stops moving - none of its mail is
typed into anyone but the top agent it waits on - and keeps what was refused (the message,
still waiting in its recipient's inbox; who sent it to whom; the rounds used). The run log gets
a `held` record (`from`, `to`, `text`, `round`, `on`, `why`). The states, one at a time:

1. **Waits on the top agent** (`run status`'s `waiting_on` is its name; `held` has the
   message). The top agent is told:
   - an agent CLI by a message from `pondlet` through the ordinary delivery path (the gate, the
     briefing first if one waits; the message is the run's mail, so its delivery is a round),
     which says what looped and gives the commands below;
   - the conductor by its brain's next trigger, kind `loop` (6.3; the call is a round).
   It has until a bound to act: **`TOP_AGENT_WAIT`, 10 minutes**, from when the loop was held
   (for the conductor, twice its brain's timeout plus that, past both of its calls), waited for
   by the daemon's clock (the same one-deadline clock as a run's `timeout`; nothing polls).
2. **Goes on.** The top agent (or the person, at any time):
   - `pondlet run let-through` (request `run-let-through`): the held message is typed once
     more - the guard passes that key once, a delivery that cannot be typed gives the pass
     back - and the run goes on (a `resumed` record, `how`: "let it through once");
   - `pondlet send …` (to an agent or a channel; for the conductor, a `send` decision): another
     instruction; the held message is `cancelled` and the run goes on ("sent another
     instruction; the repeated message was dropped");
   - `pondlet run stop --reason "<why>"`: the run ends `stopped`, with the reason in its end.
3. **Waits on the person** (`waiting_on_you`, with the loop and why in its `question`; a second
   `held` record, `on: user`, `why`) when the top agent cannot or does not act: the same loop
   (key) comes back after it was handed to the top agent once; the team has no top agent; the
   top agent is the sender or the recipient of the looping message; it is not running, or
   `blocked`; it is a conductor without a brain, or whose brain is `blocked`; it did not act
   within its bound; it reported instead of acting; it was stopped while the run waited on it;
   its message could not be queued; the run already waited on the person; or the conductor
   answered with `ask_human`, only `wait`, or only refused actions. Its message, if still not
   typed, is `cancelled`. The person goes on as in 2 (`run let-through`, any `send`, `run
   stop`); the top agent may not let it through any more (`refused`, the top-agent rule).

It cannot loop forever: stepping in costs a round (the message to an agent top agent, or the
brain's call) and the run's `max_rounds` still ends it `out-of-rounds` - a held message let
through needs a round of its own; a loop comes to the top agent once and the second time goes
to the person; and every wait on the top agent has a bound, after which the person is told.
`run-let-through` is decided by its own rule, the **top-agent rule**: the person, and the
workspace's top agent (its `root`) while the run waits on it; any other agent and every mod are
refused, and the refusal is in the daemon's log. A mod's `runs` permission does not reach it.
Pinned in `crates/pondlet/tests/loop_guard.rs` (each test failed before the change: the run
ended `out-of-rounds`) and `run.rs`'s `a_loop_can_be_let_through_once_and_says_when_it_comes_back`.

What `max_rounds` running out does is unchanged: the run ends `out-of-rounds`. (Handing that to
the top agent too would need a way to grant more rounds - a new request and a cap on how often
it may be used - and is not recommended: a limit the top agent can lift is no limit against a
top agent that is itself looping; raising `max_rounds` is the person's call.)

*(step 5)* A run's state while it goes is `running`, or `blocked` when the conductor's brain
gave no usable reply twice (it still goes, and waits on the user). What it waits on the user for
is its `question`. *(wp23)* A held run is still `running`; who it waits on is `waiting_on` (the
top agent) or `waiting_on_you`, and `question` says what about; `run status`, `ls` (a line under
the table: `<run> (running) waits on <top agent>: …`), the TUI's and the page's `runs` panel
("waiting on <top agent>: …") and `run log` (`held`, `resumed`) show it. `run status`, `run log` and every other time printed for a person are in
local time with the zone said (JSON keeps UTC milliseconds). Posting on a channel says how many
listeners will get it or that nobody listens, and when the channel is a workflow's `finish`,
whether that finished a run. An agent that has ended shows its exit code in `ls` and `status`,
and `status` and `peek` show the screen it left; `up` names an agent that had already ended
when it answered (it does not wait to find out).

### 6.5 Serve, the TUI, layouts and mods

"As polished as pairmux's TUI" is made checkable here. Each line below is an acceptance test.

**`pondlet serve start | status | stop | restart | logs`** — the daemon, as `kt serve` has, with
the three things `kt serve` gets wrong put right:

- `start` is idempotent: "already running" exits 0 and prints pid, endpoint, version, log path.
  An explicit `start` never exits on idleness; a daemon another command started on demand does.
- `status` has three outcomes with their own exit codes: running 0, stopped 3, stale 4. It
  cleans a stale state file itself and says that it did. Liveness is a connection to the IPC
  endpoint, not a pid lookup (a reused pid must not read as "running").
- `stop` asks the daemon to stop, and only after a timeout kills the process tree.
  *(polish)* It returns once the killed processes are gone - on Windows, once their process
  objects are signaled, not merely once their exit code is set: the daemon's pipe is closed
  only in between, and a command run then (`serve status`, `serve start`) met a daemon that
  closed in the hello and failed. A client that meets such an ending daemon anyway (one killed
  outside pondlet) tries again for up to 1.5 s and then finds no daemon.
  *(fixes, wp20b)* The tree it kills is found by parent pid **and creation time**: a child
  counts only if it was created at or after its parent (`tree::child_pids`). On Windows a
  process keeps the pid of a parent that died, and pids are reused, so a stranger's process
  can name the daemon's pid as its parent; by parent pid alone, the forced stop could end it
  and everything below it. A parent whose creation time cannot be read has no children by
  this rule. (On Linux, where an orphan is re-parented, the same filter is applied with
  `/proc/<pid>/stat`'s start time.)
- *(fixes, wp20b)* **A terminal leaves nothing behind on Unix either.** An agent that exits by
  itself has whatever it started in the background ended when its terminal is retired: its
  process group gets `SIGKILL` right after the process is reaped (`ProcessTree`'s `Drop` on
  Unix; only for a process that led its own group when adopted, and only the group, never the
  bare pid). On Windows the job object's kill-on-close did this already. A descendant that
  left the group (`setsid`, a daemon) is still out of reach. Tested by
  `an_exit_leaves_no_background_process` in `crates/pondlet-term/tests/pty.rs` (run on Windows
  here; **not run on Unix**: no Linux machine was available, the Linux build is type-checked
  only).
- The daemon removes its state file when it exits. `logs [-f] [-n N]`.
- *(step 3)* The quiet period of an on-demand daemon is 5 minutes with no agent running and
  no client connected (`<APP>_SERVE_IDLE_MS` overrides it). `serve start` that finds an
  on-demand daemon keeps it: from then on it never idles out. `logs -f` is pushed by the
  daemon, not a file poll. `attach` detaches on Ctrl-] (`0x1d`, telnet's escape).
- *(review fixes, 2026-12-05)* **A daemon that is going.** Once it has begun to stop (idle,
  `stop`, a signal) it takes no new connection and no new request: both are answered `going`
  (a new error code), and a connection it already had is closed after that answer. The client
  library waits a `going` hello out - for at most 30 s - until the endpoint is gone, and a
  user's command then starts a new daemon, once, as with none running. The idle decision is
  made in two steps so that no request is accepted and then cut short: new connections are
  turned away first, then the daemon looks once more that nobody is connected, and stays if
  somebody came (a connection is counted before its hello looks, so one of the two sees the
  other). **Stale files are removed under the lock.** `status` and `stop` remove a state file
  nothing answers for (and on Unix the socket) only when no daemon holds the daemon lock - a
  daemon takes it before it creates either - and only while the state file is still the one
  read before the failed connection; a lock someone holds is a fourth outcome of `status`,
  `starting` (exit 3), and nothing is removed. **`logs` escapes** control characters as `\xNN`
  in text (a mod's stderr line is in the log); `--json` carries lines as they are. **`logs -f`
  is bounded**: a follower that stops reading is held to 1,024 lines, past which lines are
  skipped and one line says how many when it reads again. **A connection's thread that panics**
  is uncounted when it unwinds (or an on-demand daemon would never idle out) and the panic is
  one stamped log line naming the request. **Every size a client sends is clamped** to the
  page's `resize` limits, 2-1000 columns by 2-500 rows (`attach`'s size and an attached client's
  `resize` frame), so no client can make the next `peek` build a screen of billions of cells.

**Every command**

- `--json` twin; `--help` with at least one example.
- *(step 4)* Free text is taken as written. A message, report or board line may begin with `-`
  (a Markdown list item is the commonest report there is) and may be given as several words
  without quotes; `-` alone reads it from stdin, so long text needs no shell quoting.
  The command's own flags may still follow the text: words at its very end that are exactly
  one of them (`--json`, `--no-color`, `send`'s `--raw`/`--enter`/`--escapes`, `report`'s
  `--blocked`) are taken as flags; a text that must end in one is given on stdin.
  *(step 12)* `send --channel <name>` (`review` or `#review`) is an equal spelling of `send
  "#name"`, with nothing to quote in any shell: every word after it is the message (one that
  begins with `-` too); not with `--raw`. The briefing and the skill keep showing `"#name"`:
  it is one form to learn and works everywhere, and a forgotten quote fails loudly (`#` starts
  a comment, so `send` is left without its words) rather than doing something else.
- *(step 4)* Every refusal by a scope rule is written to the daemon's log with who asked and
  the rule, so "an agent tried to do something it may not" can be seen afterwards.
- An error is: a code, the message, a hint, the exact next commands — in that order, the hint
  not repeated among the next commands.
- Tables are padded by display width (CJK and emoji stay aligned); long text is cut with `…`.
- `NO_COLOR` and `--no-color` both work. No spinner that lies. Readable in 80 columns.
  *(step 3)* Precedence: `--no-color`, then `NO_COLOR`, then `CLICOLOR_FORCE` (which lets a
  test see colour through a pipe), then whether stdout is a terminal.

**`pondlet tui`** (also what bare `pondlet` opens in a terminal) — pairmux's proportions, since
they are what the owner pointed at:

- A one-row header (name, the layout's tabs, a count per state, the mail waiting, the endpoint
  when it fits whole, a clock), a body of boxes, a one-row footer (a 6 s flash on the left: dim
  for info, green for done, bold red for an error — otherwise what the cursor is on and the
  keys that act on it; the global keys on the right).
- Side by side from 110 columns, the list taking 38% clamped to 42–84 columns *(polish: or
  more, up to half the row, when its columns want it)*; stacked below that; under 40×10 the
  frame is clipped with autowrap off, and nothing scrolls.
- Every label on a box border is a button that does what its key does. Keys are shown with
  the action, not on a separate cheat sheet.
- Every destructive action asks first and says what will happen. Esc, `n` and `q` cancel, with
  a "cancelled" flash.
- States: `blocked` ◆ bold yellow, `working` ● green, `done` ✓ cyan, `idle` ○ blue, `unknown` ?
  dim; a mail badge for undelivered messages. At start the width of every glyph is probed, and
  any that renders two cells wide gets an ASCII fallback — every glyph has one; an environment
  variable overrides the probe.
- An empty state names the key that fills it. Text from agents is shown escaped. The terminal
  is restored on a panic or a signal.
- Beyond pairmux: updates arrive by push (change → screen ≤ 50 ms), frames are diffed and
  written inside synchronized output (`?2026`), idle CPU is ≈ 0, and it works in Windows
  Terminal and in conhost from the first release.
- Golden-frame tests at 80×24, 110×30 and 39×9.

*(step 6)* How this was built, and what was decided on the way:

- **Rendering:** a small renderer of pondlet's own on the existing terminal code, not
  `ratatui` + `crossterm`, and no new dependency. The frame is a grid of cells that cannot hold
  a control character (anything an agent wrote is escaped first, and a control character that
  slips through is drawn as `?`); each frame is diffed against the last and only changed cells
  are written, inside `?2026`. The hard parts were Windows input without polling, conhost's
  mouse records, win32-input-mode sequences from a pseudo console and restoring the console on
  a close event; a library would have left them to us or done them differently (crossterm polls
  its event source with a timeout, which would wake an idle TUI).
- **Input on Windows:** the console in virtual-terminal input mode, read as records by one
  thread blocked in `ReadConsoleInputW` (no timer); mouse records become SGR reports, a key that
  comes as a bare virtual-key code becomes its VT sequence, win32-input-mode sequences are
  decoded. Quick Edit is off while the TUI runs (so a click is a click) and restored after.
- **The clock** shows `HH:MM` and wakes the TUI once a minute; measured idle: no wake in 6 s
  but that one. A seconds clock would be 60 wakes a minute at about 40 bytes each - small, but
  not "idle CPU ≈ 0", so it was not taken.
- **The glyph override** is `PONDLET_TUI_GLYPHS`: `unicode` or `ascii`.
- **Seen (5.2):** moving the selection onto an agent in the tree is focusing it and sends
  `status <agent>` with `seen`; listing it, showing its screen in a preview, or a wall of
  terminals is not.
- **A terminal's screen without attaching** needed a stream the daemon did not have: `preview`
  (`docs/ipc.md`), output only, no resize, no input, not seen; the TUI interprets it with
  `pondlet_term::screen::Screen`.
- **Attaching** happens in the TUI's own process: the screen is handed back, the agent's
  terminal shown, and Ctrl-] returns to the TUI with the same agent selected.
- **No daemon:** the TUI says so and offers `S`; it never starts one by itself.
- **Restored on:** quit, a panic (a hook), Ctrl-C (a key, so a normal quit), a closed console,
  logoff, shutdown and Ctrl-Break (the console's control handler), and SIGTERM / SIGHUP on Unix.
  A process killed outright cannot restore anything; the daemon and the agents are unaffected
  (a test kills it).
- **Geometry:** a `row` split is side by side from 110 columns, stacked below; a `tree` panel in
  a row split takes its share clamped to 42–84 columns (the 38% rule above). When a pane would
  be smaller than 12 × 3 the body falls back to the stacked single-pane view: the tree over the
  focused pane, or the focused pane alone. The frame is laid out for at least 40 × 10 and
  clipped to a smaller terminal.
- *(polish)* **The tree's width and columns:** a `tree` pane that is a direct child of a row
  split takes the width its columns want - the mark, the widest name with its tree lines, state
  (9), age (5) and 28 cells for the last column - but at least its share and at most half the
  row, then the 42–84 clamp. The want depends on names only, never on what an agent says, so a
  state change never moves a box. As the box narrows the columns give way in this order: the
  last column shrinks, then goes; then the age; then the state word (the glyph before the name
  still shows the state); the name is cut last. Stacked, a box holding the tree keeps at least
  `min(rows + 3, max(7, a third of the body))` rows, taken from its siblings.
- *(polish)* **Cutting text:** nothing is cut into a meaningless fragment. A line ends after a
  clause (`;` `,` `:` ` - `) when that keeps two thirds of the room, else after a word, with
  `…`; a teaser in the tree that would keep under 8 cells is not shown (`✉3` alone, or
  `→ developer` without what it said). A path keeps its last components (`…\review-team`) or is
  left out. The endpoint is shown whole or not at all. Footer keys are shown whole or dropped,
  least useful first; when the line about the cursor fits whole without the last key, the key
  goes; `? help` and `q quit` never go, `L layout` goes under 64 columns. A header part (a state
  count, the mail) is shown whole; the counts lose their words first (`◆ 1`).
- *(polish)* **Scrolling:** a list longer than its box (the tree, an inbox, the board, a run's
  log, the daemon's log) says what is out of view in its border - `↑ 3 more` at the top,
  `↓ 2 more` at the bottom, `earlier` / `later` for a log, which rests at its newest line - and
  that label is a button that scrolls a page. The tree's selection is always in view; PgUp /
  PgDn move it by the rows the box shows, Home / End (g / G) to the ends. A scrolled box cannot
  go past its end.
- *(polish)* **Only what can be done now:** a border offers a button only when its key would
  act: no agent buttons without a daemon or a selected agent, no attach for a stopped agent, `d`
  only with something running, `c` only with a channel, `r` only with a workflow, `R` only with
  a run going. Without a daemon the boxes other than the tree say so in one line and the footer
  offers `S`.
- *(polish)* **Dialogs** (help, a confirmation, an input line) are drawn over a quiet copy of
  the screen (one dim colour, no selection), with one blank cell around them - or a blank band
  across the screen when only a sliver of the boxes would be left beside them. A confirmation's
  lines are wrapped to its width and say what will happen, in the future tense. The help is two
  columns where they fit, else one, and says how many lines a short terminal hides.
- **The keys** (each also a button where it is shown): ↑↓ j k PgUp PgDn Home End g G move or
  scroll; tab focuses the next box; 1–9 switch tab; ⏎/a attach; m message the agent; c message a channel;
  s stop/start; x remove; u up; d down; r start a run; R stop it; b append to the board; v inbox
  / reports; w next panel in a box; S start/stop the daemon; L next layout; i write a starter
  team; ? help; q quit. Stop, remove, `down`, stopping a run and stopping the daemon ask first.
- *(merge)* **The built-in top agent** *(step 5)* has no terminal: the tree draws it with ▸
  and the word `conductor` (never "not started"), counts it as up while its team is, and offers
  no attach, message, start or stop for it (the daemon would answer `unsupported`); those keys
  flash why instead. **A run that waits on you** (a question from the conductor, a `blocked`
  brain, or a report no wire routes) is said in the header ("a run waits on you"), in the footer
  of its team (the run and the question), and in the `runs` panel (the question, and that your
  next message resumes it); a `blocked` run is still going, so `R` stops it. *(wp23)* A run
  held by the loop guard that waits on its top agent is said only in the `runs` panel
  ("waiting on <top agent>: …", on the page too) and its log (`held`): nothing is asked of the
  person yet, so the header and footer stay as they are. The `runs` panel
  words run-log records with `pondlet::topology::trail_line`, as `pondlet run log` does, and the
  clock's offset comes from `pondlet::localtime`, as every local time pondlet prints.
  *(polish)* Each instant is converted with its own offset - every log line, run record and
  the header's clock - so a log that crosses a daylight-saving change is right on both sides.
- **`pondlet tui --snapshot [--size WxH] [--layout ID] [--tab N] [--select AGENT] [--press
  KEYS] [--ansi]`** prints one frame from live data, so a frame can be read without a
  terminal; it never starts the daemon, sends nothing and counts as no one looking.

**Layouts** are files, one schema for the TUI and the page:
`{id, name, description, tabs:[{id, title, root}]}`; a node is
`{type:"split", dir:"row"|"column", sizes:[percent…], children:[…]}` or
`{type:"pane", panels:[{panel, params}], active?}`; bounds: depth 6, 12 tabs, 64 nodes, 64 KiB.
Panel references: `tree`, `terminal` (param `agent`: `@selected` or a name), `inbox`, `runs`,
`board`, `log`, `<mod>/<panel>`. `pondlet layout list | show | export | apply | import | rm`.
Applying a layout only rearranges views: it **never** stops or restarts a terminal. (The
schema is the alc branch's, `feat/workspaces` `src/remote/layouts.rs`; `export` / `apply` are
herdr's verbs — whose `apply` does kill live terminals, which is the part not taken.)

*(step 6)* As built (`crates/pondlet/src/layout.rs`):

- Ids (layouts and tabs) are `^[a-z0-9][a-z0-9-]{0,39}$`, as on the alc branch. `sizes` is
  optional (equal shares), whole percents 1–100, one per child; sizes that do not add up to 100
  are taken as shares. A pane holds at most 12 panels. Parameters are strings; built-in panels
  take none but the terminal's `agent`. Every error names the file and the JSON path
  (`tabs[0].root.children[1].panels[0].panel: …`).
- `terminal`'s `agent` may also be `@1` … `@12`: the n-th agent of the selected team, in tree
  order. A built-in "wall of terminals" cannot name agents, so without this it could not exist.
- **Where they live, and which wins:** built in (`overview`, `runs`, `wall`, compiled from
  `crates/pondlet/src/layouts/`), the user's own in `<config>/layouts/<id>.json`, and a
  workspace's in `<workspace>/.pondlet/layouts/<id>.json`. The same id in several places: the
  workspace's wins, then the user's, then the built-in - the more specific place wins, as a
  repository's settings win over a user's. `list` shows what each one shadows. A file whose
  `id` is not its name is reported and skipped.
- `apply` writes the chosen id to `<config>/layouts/active` and does not contact the daemon at
  all - a test holds that agents' pids, terminals and process start times are unchanged across
  it. An open TUI switches with `L`; there is no push for a layout change (a bus topic for it
  was not worth a change to the core for a file one person edits). *(polish)* The page, though,
  keeps its own layout list, which a layout added in a terminal did not reach until a reload:
  `layout import`, `layout rm` and an `apply` that copies a template send `layouts-changed` to
  a running daemon (never starting one; nothing about agents), which publishes `workspaces` -
  the topic screens already re-read their lists on - and the page reads `layouts` again, keeping
  the layout its tab shows unless that one is gone (then the active one, said in a flash). A
  page's own `layout-save` publishes the same. *(polish)* An open TUI also
  follows an `apply` on wakes it has anyway: the header's minute, and the window getting the
  focus back (a console focus record on Windows) - one small read of `layouts/active`, no wake
  of its own; it flashes `layout <id> - <name> (applied elsewhere)`. *(step 12)* It follows at
  once now: **every** `apply` - a template copied or a layout already found made active - sends
  `layouts-changed` to a running daemon (never starting one), and the TUI reads
  `layouts/active` on the `workspaces` push it already subscribes to (no timer, no poll; the
  minute and the focus stay for an apply with no daemon running). `apply` says "An open TUI
  switches to it at once", or, when no daemon was there to tell, that it follows on its next
  wake (`tests/tui.rs` `layout_apply_never_touches_a_terminal`: no focus-in is sent now).
- `import` checks a file and copies it to the user's (or with `--workspace` the workspace's)
  folder, never over one without `--force`; `rm` removes only those, never a built-in.
- A `<mod>/<panel>` panel draws a placeholder naming the mod and the panel until mods exist.
  *(step 6, mods)* It now draws the mod's panel (below).
- *(step 10)* **Official templates** - `focus` (one agent's terminal as large as it gets beside
  a slim tree; a tab with the terminal alone), `pair` (the top agent's terminal beside the
  selected agent's, the tree below), `review` (the selected agent's mail at full height, the
  tree and the board beside it) and `dashboard` (the tree beside the example mods' panels
  `digest/team` and `changes/files`). What the built-ins already cover was not repeated: a
  "watch workflows" template would have been `runs` again, and a wall of terminals is `wall`.
  They are compiled in (`crates/pondlet/src/layouts/templates/`) and sit as plain files in the
  repository's top-level `layouts/` (the same bytes; a test compares them), but they are a
  **fourth origin, apart from the three above**: not in `all`, so not in the TUI's `L` cycle,
  the page's layout list or the `layouts` request, and never active by themselves - someone
  who never asked for one sees nothing more to cycle through. `layout list` shows them in a
  table of their own (`+` once copied), `show` and `export` read them, `tui --layout <id>`
  draws one without copying it, and `apply <template>` writes it to `<config>/layouts/<id>.json`
  (unless a layout of that id is already found, which is then simply applied) and makes it
  active; from then on it is one of the user's, edited, cycled and removed (`rm`) like any
  other. A template's id may not be a built-in's (a test). `apply` stays file-only: no daemon
  request was added. *(step 12)* For the page one was: its layout chooser lists the templates
  apart (the `layouts` answer's `templates`), tries one in that tab without copying it (as `tui
  --layout`), and "add to my layouts" sends `layout-apply`, which does exactly what `apply`
  does (`layout::apply_layout`, shared) and publishes `workspaces`. The TUI has no chooser - `L`
  only cycles - so it was left as it was.
- *(step 10)* `terminal`'s `agent` may also be `@root`: the selected team's top agent (its
  team file's `root`). The `pair` template needed it, and a layout cannot name "the lead" of
  every team otherwise. The TUI and the page resolve it the same way; a team with no root says
  "<team> has no top agent (no root)"; a conductor root shows what the
  conductor shows anywhere (no terminal, its note).
- *(step 10)* A mod panel whose mod is not installed (the daemon's `no mod '<id>' is
  installed`) also says, in the TUI as on the page, that a layout names the panel and that
  `pondlet mod install` installs its mod. Golden frames of every template's every tab at
  80×24, 110×30 and 39×9 (`tests/tui_golden.rs`; the dashboard with the example mods' output
  and without them), and `web/templates.test.js` lays out every template on the page wide and
  at 360 px, with every panel a kind the page draws or the placeholder for a missing mod.

**Mods** are directories with `pondlet-mod.toml`:

| Part | Fields |
|---|---|
| top | `id`, `name`, `version`, `min_pondlet_version`, `platforms`, `permissions` |
| `[[actions]]` | `id`, `title`, `description`, `contexts`, `command` |
| `[[events]]` | `on` (`agent.state_changed`, `agent.blocked`, `agent.reported`, `message.delivered`, `message.queued`, `run.started`, `run.finished`, `workspace.opened`), `command` |
| `[[panels]]` | `id`, `title`, `command`, `render` (`text`, `ansi`, `markdown`, `json`), `refresh` (`manual`, `interval:N`), `timeout` (default 30 s, at most 600) |

- Every `command` is an argument vector, run in the mod's directory with `PONDLET_SOCKET`,
  `PONDLET_CONFIG_DIR` (where the daemon is), `PONDLET_BIN` (the `pondlet` program itself, which
  `mod new`'s example and the example mods call), a **scoped** `PONDLET_TOKEN` that carries only
  the manifest's `permissions`, `PONDLET_MOD_ID`, `PONDLET_MOD_ROOT`, `PONDLET_MOD_CONFIG_DIR`,
  `PONDLET_MOD_STATE_DIR`, `PONDLET_CONTEXT_JSON`, and for events `PONDLET_EVENT` and
  `PONDLET_EVENT_JSON`; *(step 12)* for panels `COLUMNS` and `LINES` (item 4 below). Output is
  capped at 1 MiB.
- The message events follow a message's status (6.2): `message.queued` when a message is put
  in an inbox (status `undelivered`: waiting for the delivery rule - not a failed delivery,
  which pondlet does not have), `message.delivered` when its delivery is confirmed. *(polish)*
  The first was called `message.undelivered`, after the status; the name read as "delivery
  failed", so it was renamed before anything was published. *(briefing)* An agent's briefing
  (6.2) is a message like any other to a mod: it sends both events, and every message event
  carries `briefing` (`true` for a briefing, else `false`), so a mod that announces new mail can
  skip it (`tests/mods.rs`, `a_mod_sees_a_briefing_as_a_message_it_can_tell_apart`).
- Key bindings live in the user's config, not in a manifest.
- `pondlet mod install <owner/repo[@ref] | PATH> [--yes]` fetches at a ref, shows every command
  and every permission, asks (or takes `--yes`; with no terminal and no `--yes` it refuses),
  and records the resolved commit in a lock file. `list`, `update`, `remove`, `new DIR`.
- An unknown key in a manifest is an error. pondlet never runs a mod's build or a start-up
  command, and a mod has no link handlers.
- The shape is herdr's plugin manifest; the scoped credential and the declared permissions are
  what herdr's lacks, taken from the alc branch (`src/remote/plugins.rs`).

*(step 6, mods)* **As built.** The manifest is parsed in `pondlet-core` (`mods.rs`), which never
runs anything; the binary installs, runs and draws. Every manifest error names the file and the
key path (`pondlet-mod.toml: actions[1].command[0]: ...`), and every error is listed, not only
the first. Besides the table: `description` (top and per action), `timeout` on actions and events
too, `ids` of 2-40 (mod) and 1-40 (entry) lower-case letters, digits and `-`, at most 64 entries
of each kind, a manifest of at most 64 KiB. A `command` is an argument vector or
`{ windows = [...], unix = [...] }`; a string is refused (nothing runs through a shell), and a
relative program with a separator (`./x`) is resolved inside the mod's folder, never with `..`.
`contexts` is any of `global`, `workspace`, `agent`, `run`.

1. **Permissions and the scoped credential** (6.1). Six words, from the alc branch's list
   cut down to what pondlet's requests need: `read`, `screens`, `board:write`, `send`, `runs`,
   `agents` (table in 6.1), all of them within the workspace the command runs for (the
   workspace rule, 6.1). The credential is a random token registered for the run and dropped
   when the command ends; the hello answers `{"kind":"mod","mod":...,"workspace":...,
   "permissions":[...]}`. A test sends every request of the protocol under every permission set
   (none, each one alone, all) and checks each answer against the table; another sends every
   request with all permissions naming a second team that is up, from a workspace context and
   from the global context, and checks that both teams are unchanged. The test's list of
   requests is held complete by an exhaustive match, as `action_of` is.

   **What a permission is, and is not.** A mod's command runs as the user's own OS account, as
   an agent does; like an agent it could drop its credential and connect as the user. So the
   permission is a declaration the user reads at install and the daemon checks on every
   request a well-behaved command makes - a guardrail, not a sandbox. The trust decision is the
   install screen: what it shows (every command line, every permission) is what the user agrees
   to run. Binding a connection to the process tree it comes from would make the permission a
   boundary for mods as for agents (the roadmap's item on that covers both).
2. **Where things live** (5.3). User and workspace installs; the workspace's wins. The lock is
   always the user's own, so a mod committed into a team's `.pondlet/mods/` is not trusted until
   *this* user installs it (`pondlet mod install .pondlet/mods/<id> --workspace` - in place,
   nothing copied; without `--workspace` it is copied into the user's own mods);
   until then `mod list` shows it as not installed and nothing of it runs. `remove` deletes the
   lock entry first (nothing runs after that), then the folder - *(polish)* after the daemon
   has ended every command of the mod and waited (at most 10 s) for them to be gone, since on
   Windows a running program's folder cannot be deleted; a command about to start checks the
   lock file under the same lock, so none starts after the entry is gone. A folder something
   else still holds is tried again for 3 s, then the error names the file and what holds it
   (a command still running, by pid, or something outside pondlet); the state folder is deleted with
   `--yes` or after asking on a terminal, else kept and said so; the config folder is never
   deleted.
3. **Install is a trust decision.** `install` prints the id, version, name, scope, source, the
   resolved commit, every command line (each platform's) and every permission with what it
   allows, then asks; `update` prints what changed (`+`/`-` lines) before it asks;
   `--yes` answers yes; with no terminal and no `--yes` they refuse,
   naming the command with `--yes`. Nothing runs at install - no build, no hook, no event.
   `owner/repo[@ref]` is a `git clone` (a child of the CLI, never of the daemon; with
   `GIT_TERMINAL_PROMPT=0`) of `https://github.com/owner/repo` at the ref, then **copied** into
   place without `.git`. Copy, not link: what was shown is what runs, and the lock's digest of
   the copied files is checked before every run, so an edited mod is refused ("changed since it
   was installed; run mod update") instead of running unreviewed code. `update` re-fetches the
   recorded source, shows a diff (`+ action`, `+ permission`, `- event`...), asks again only if
   the mod grows (a new permission or command), and turns events off when anything of it
   changed. *(wp22a)* It was "when it grows", so a change to the files alone - a teammate's
   commit to a workspace mod installed in place - kept unreviewed code on its event hooks,
   which run with nobody watching. `update` now shares the reinstall's rule below (on only when
   they were on and the digest is unchanged) and says when they went off and how to turn them on.
   *(polish)* `update` also repairs: when the source is what was trusted but the installed
   copy no longer matches the lock (it was edited), the source is copied again - no new yes,
   since it is exactly what was said yes to. The refusal says what `update` will do for that
   mod: install it again from its source; for a workspace's mod installed in place, show the
   change and trust it as it is; for a folder that is gone, that it must be installed again.
   `min_pondlet_version` and `platforms` are checked at install and at run. A mod cannot install
   a mod: the CLI refuses `mod install/update/remove/events` under any credential.
   *(security review, 2026-12-05)* **The digest is an integrity check, not a change detector.**
   It was a 64-bit FNV-1a over `path\0contents\xff`: the framing was ambiguous (two files could
   read as one) and appended bytes could steer it, so a teammate editing a trusted workspace mod
   could keep the user's lock matching. It is now `sha256:` + SHA-256 (in-tree,
   `mods/sha256.rs`, tested on FIPS 180-4's vectors; no new dependency) over a framing nothing
   can confuse: a tag, the number of files, then per file in path order the path's length, the
   path, the executable bit (Unix), the size and the SHA-256 of the contents. Out, and why:
   `.git` (never copied), empty folders (nothing is read from one), other permission bits,
   owners and times (a copy changes them; none is code). A mod's folder that is itself a link or
   a junction is refused, as links beneath it always were; a file name that is not UTF-8 is
   refused. A lock entry an older pondlet wrote (`fnv1a64:`) is not run, and its refusal names
   the `mod install` line that looks at it again; `mod update` of one asks first, as for a mod
   that grew. Nobody is trusted silently and nobody is locked out without the command to run.
   **Reinstalling** keeps event hooks on only when they were on and the new digest equals the
   installed one; anything else turns them off, and the install screen says which before it asks.
   Every word of a command (as names, titles and descriptions already were) refuses control
   characters, and the install screen prints everything escaped: a word holding `ESC[2K` and a
   carriage return could redraw the line the user approves.
4. **Running it without breaking section 7.** The daemon runs every command, in the mod's folder,
   with stdin closed, `PONDLET_*` from its own environment removed and the documented set added,
   inside a process tree (a job object on Windows, a process group elsewhere) that a timeout or
   the daemon's stop kills whole. *(2026-12-08)* No command starts once the daemon is stopping,
   and a stop waits (at most 20 s) for the commands it ended to be gone before the daemon exits,
   so one started in the instant the stop began, not yet in its job, is ended too. A daemon
   killed outright ends them only on Windows (the job). A mod should write **UTF-8**; output that is not valid UTF-8 is
   read in the system's ANSI code page on Windows (what `cmd` and many Windows tools write into
   a pipe), and lossily as UTF-8 elsewhere. Output over 1 MiB is cut and says
   `[output cut at 1 MiB]`;
   stderr's tail is kept for the failure line. Events are **off** until
   `pondlet mod events <id> on`; with none on, the daemon has no dispatcher, no subscription and
   no wake. With one on, one dispatcher thread reads the bus after the change has been
   published (never on the change's path), derives the mod events, and queues them per mod:
   at most 16 wait; a repeat of the same agent's state replaces the one waiting (coalesced);
   beyond 16 an event is dropped, counted, and logged once per drain. Each mod's events run one
   at a time. *(security review, 2026-12-05)* Every command - an event's too - has its mod's
   files checked right before it starts (`daemon/mods.rs` `run_job`); events used to rely on the
   check made when the set was loaded at `up`, so a hook edited while the team was up ran with
   the mod's credential on every later event. A changed mod is not run, and the daemon's log
   says "files changed". To keep that within section 7 the check is file reads in the daemon,
   no process, and an event storm does not hash an unchanged tree again and again: the daemon
   keeps, per mod folder, each file's size, times and identity (Unix: device, inode, mtime,
   ctime, mode; Windows: size, creation and write times, attributes, asked of the file itself)
   from its last full read, and reads the folder whole again when any of them moved or a file
   changed within the last 3 s (too close for a coarse clock to show). An unchanged mod costs a
   walk of its folder per command. A panel's `interval:N` (at least 5 s) runs only while someone looks at it
   (a `mod-panel` stream with `watch`: the TUI, the page, `pondlet mod panel`), and once when
   it is first looked at if it never ran or is older than its interval; with nobody looking
   there is no ticker. `info` counts mod processes, event looks, the dispatcher's time, events
   queued and dropped.
   *(step 12)* **How wide a panel is.** A panel's command has no terminal, and one run feeds
   every viewer, each with its own size. So each watch says the size it shows the panel at
   (`mod-panel`'s `cols`/`rows`, then a `resize` frame on the stream when it changes: the TUI
   sends its box's inner size, the page its box's size in whole character cells, `pondlet mod
   panel` its terminal's), and the command runs with `COLUMNS` and `LINES` of the largest -
   the most columns and the most rows of any watcher, each on its own; 80 × 24 for a watcher
   that says none (an older client). The table printers already took `COLUMNS` into a pipe
   (`output::terminal_width`), so `pondlet ls` inside `digest` fits its box with no change to the
   example. *(After step 12's review)* Not only the table rows: every line `ls`, `status`,
   `reports` and `run status`/`start`/`stop` print keeps to that width in display cells
   (`output::fit_lines`). The run's line under `ls` used to budget its question as `width - 34`
   (at least 30), a guess at a prefix that is ~37 cells, so it came out wider than the box
   (102 at 99 columns); it now gives the question exactly the room its prefix leaves, cut after
   a whole word, and puts it on a line of its own when not even one word fits beside the prefix.
   A detail field (`status`'s `hooks`, `says`, `note`, `report`; `run status`'s `you`,
   `ended`) wraps under its value instead of being cut, because a detail is read whole: a word
   longer than the room is broken at the cell boundary (never inside a wide character), and
   the spacing within a line is kept. `report` stops after 6 lines with `…` (`reports --json`
   has the rest). A pending message under `status` stays a one-line summary, its text on the
   line below when its prefix leaves fewer than 12 cells, never empty. Decided for tables:
   when the fixed columns alone are wider than the width, `Table::render` cuts each row after
   a word like any line, so the promise holds at any width and for any names (the
   alternative, a stated minimum width, would break the panel-in-a-narrow-box case this item
   is about). Tests: tests/topology.rs `every_line_fits_columns` (a run waiting on you, a
   question with wide characters, COLUMNS 40/60/99/150) and
   `narrow_widths_keep_every_row_and_the_whole_report` (long names, a report with a long path
   whole in `status <agent>` at 40 and 60, a pending message keeping its text). When the widest width stops being the one the panel last ran at - a watcher
   resized, a wider one came, the widest went - the panel runs again **once, after the width
   has held for 800 ms** (`PANEL_SETTLE`: a window being dragged costs one run, after it stops;
   the TUI and the page say a new size only per whole cell, never per pixel), and never while a
   run goes (its end looks again). Decided: only the columns count; a box made taller or shorter
   runs nothing (`LINES` changes no table and would rerun a panel per vertical drag), nor does a
   narrower viewer opening. A `manual` panel follows a new width too: its output was made for a
   width nobody shows any more, which is the same as being looked at for the first time; with
   nobody looking nothing runs. `PanelView` says the size of its last run (`cols`, `rows`). Held
   by `tests/mods.rs` `a_panel_runs_as_wide_as_its_widest_viewer` (a drag in four steps is one
   run; taller runs nothing; the widest leaving runs at the next; a watcher with no size is 80 ×
   24) and `tests/cli.rs` `a_table_in_a_pipe_fits_columns`.
5. **Contexts and `PONDLET_CONTEXT_JSON`.** An action runs in the most specific context it
   declares that the caller has: `agent` > `run` > `workspace` > `global`. The JSON is
   `{"context": ..., "workspace": {"id","name","dir"}, "agent": {"name","parent","running",
   "state","message"}, "run": {"id","workflow","state","task"}}`, with only the parts the
   context has, and for an action its `mod` and `action`. A `global` action has no workspace:
   its command may make no request about one (6.1), so it suits what lives outside the teams.
   Panels run in the workspace's context. An event that names an agent (`agent.*`) runs in
   that agent's context - `agent {...}` in the JSON, which the `on-blocked` example reads -
   and any other event in the workspace's; for an event the JSON also has `mod` and
   `"event": "<name>"`. An event's
   `PONDLET_EVENT_JSON` is `{"event", "workspace", "at_ms", ...}` plus the event's own fields
   (`agent`, `state`, `previous`, `source`; `report`, `to`, `text`, `truncated`, `blocked`;
   `message`, `to`, `from`, `via`, `status`; `run`, `workflow`, `task` for `run.started`, and
   `run`, `state`, `reason`, `workflow` for `run.finished`). *(security review, 2026-12-05)*
   What an agent or the user wrote goes only to a mod that holds `read`: without it the payload
   has no `text`/`truncated`, `task` or `reason` (which quotes what reached `finish`), and the
   agent context no `agent.message` - the event's kind, who and when. Before, a mod with no
   permission was handed up to 8 KiB of every report. The install screen says which a mod's hooks
   get, and the `on-blocked` example now declares `read` beside `board:write`.
6. **The TUI.** A `<mod>/<panel>` panel draws the panel's title (and when it last ran), an
   `r refresh` button in its border, a line when it is refreshing, failed (with the cause,
   wrapped), timed out or not run yet, and its output by `render`: `text` as is; `ansi`
   through the screen model, never raw; `markdown` modestly (headings, lists, checkboxes,
   quotes, code, emphasis underlined, links as `text (url)`); `json` pretty-printed. *(step 12)*
   `ansi` keeps its colours and attributes: the first build interpreted it but drew every run
   plain, which the user documentation did not say; it now draws the screen model's runs (a true
   colour as the nearest of the 256), read by the same function the page's rows come from
   (`page::screen::output_rows`). It
   scrolls like the board. `r` on a focused mod panel refreshes it (elsewhere `r` still starts
   a run). `M` opens a short list of the actions whose context fits the selection (numbered;
   Enter or a digit runs one; the footer offers `M` only when one applies). Key bindings are
   the user's, in `<config>/mods/keys.toml` (`[keys]` `P = "mod/action"`; keys pondlet uses
   are refused); a manifest cannot bind a key. What is open follows an install, update, remove
   or `events on/off` by push, no timer: `mod-reload` publishes `workspaces` (on which the TUI
   reads the mod lists again), and every open panel stream - also one opened before its mod
   was installed - is told the panel's new state and runs once its mod can run.
   *(merge, step 7)* The page draws a mod panel the same way, from the same stream, with two
   differences said in 6.6 (as built, item 5): `ansi` output is shown with its escape sequences
   removed rather than interpreted, and the page offers no `M` list and no key bindings for
   actions. *(step 12)* Both differences are closed (6.6, as built, item 6): the page draws
   `ansi` in colour from the daemon's rows, and has `M` and the user's key bindings.
7. **`pondlet mod new DIR`** writes a working example: one action (appends to the board), one
   event (`agent.reported`, written to its state folder), one panel (`ls`), with `hello.cmd`
   (cmd.exe) and `hello.sh` (POSIX sh) chosen by `{ windows, unix }`, because those two are on
   every machine pondlet runs on and need nothing installed; both call `pondlet` itself through
   `PONDLET_BIN` with the mod's credential. A test installs it and runs its action and panel.
8. **Graduation.** A mod runs commands with a credential of pondlet's; KohakuTerrarium has
   nothing to take its place. `graduate` ships no mod files and notes each mod installed for
   the workspace (its own and the user's) in `GRADUATION.md` as lost (`mod-not-carried`).
9. *(step 10)* **`pondlet mod context`**, for a mod's own commands: `PONDLET_CONTEXT_JSON`
   (with `PONDLET_EVENT_JSON` under `event`) as a whole, one value by dotted path
   (`agent.name`), a line (`--format "{agent.name} is {event.state}"`), or `--run -- <program>
   <args>`, which starts the program directly (no shell) with each `{key}` filled into the
   argument it stands in, and exits with its code. Without it a `.cmd` has no way to read a
   value out of JSON, and passing an agent's text through cmd.exe's own quoting and code page
   is not safe; with it the examples need no interpreter. It reads only the environment and
   talks to no daemon; `--run` is a child of the mod's command, in its process tree (the
   source scan in `tests/cli.rs` names it). *(security review, 2026-12-05)* `--run` is safe only
   with a program that takes its arguments as data: the user documentation showed
   `--run -- cmd /c echo {workspace.dir}`, a pattern that, copied with `{agent.message}`, lets
   agent text such as `hi&calc` run a command (cmd.exe parses the line again). It now shows
   `git -C {workspace.dir}` and warns against `cmd /c`, `sh -c` and `.cmd` files; the examples
   never used the pattern. The CLI also escapes what agents and mods wrote where it prints it:
   `board show` (any agent writes the board) and a mod's stderr line in `mod run`/`mod panel`.
10. *(step 10)* **The example mods** (`examples/mods/`, each with a README and a test in
    `tests/examples.rs` that installs it from the folder and runs it against stub agents): one
    idea each, the least permission that works. `changes` - a panel needing no permission:
    `git status` of the team's folder (it never talks to the daemon), with a line when git is
    missing or the folder is no repository. `digest` - a panel that reads the team (`read`):
    `ls` and `reports` in one scroll. `nudge` - an action on the selected agent (`send`, the
    `agent` context only): a standup request into its inbox. `on-blocked` - an event hook
    (`board:write`, and *(2026-12-05)* `read`, without which an event hands it no question; off
    at install): a blocked agent's question appended to the board as a checkbox. `digest/team` and `changes/files` are what the `dashboard` template shows. A
    test adds one probe action to a copy of each manifest and checks that its credential is
    refused every request its permissions do not cover. The `.sh` halves run in that file only
    where a POSIX `sh` exists (on Windows, Git for Windows' `sh`, else the test says it
    skipped); elsewhere the manifests run them anyway.

### 6.6 The page

*(written before step 7; the designer's decisions while the owner was away, reasons in the
changelog)*

The page is the TUI's twin in a browser: the same layouts, the same panels, the same actions,
the same words. It is not a remote-access product (that is what alc's hub is): it is for the
person at this machine who would rather look at a browser tab than a terminal.

**Starting it**

- `pondlet page [--port N] [--no-open]` asks the daemon to listen (starting one if needed) and
  prints the address; `pondlet page status`, `pondlet page stop`. Idempotent like `serve start`.
  A daemon that serves a page does not idle out until `page stop` or `serve stop`.
- It listens on **loopback only** (`127.0.0.1`, and `::1` where that binds). There is no flag to
  listen anywhere else in this step. The default port is chosen by the system and remembered in
  the daemon's state; `--port` fixes one.

**Who may use it**

- The page has the **user's** scope, so it is guarded like a credential. The address printed
  carries a one-time key in its fragment (`#k=…`, never sent in a request line or a `Referer`);
  the page trades it once for a session cookie (`HttpOnly`, `SameSite=Strict`, path `/`). The
  key is single-use and short-lived; `pondlet page` prints a fresh one each time.
- Every request checks the `Host` header against the loopback names it listens on (a DNS name
  that resolves to loopback is refused: rebinding), every WebSocket upgrade and every request
  that changes anything checks `Origin`, and there is no CORS. Another local user who finds the
  port has no cookie and gets nothing but the sign-in page. *(review)* A server on another
  loopback port can hold the cookie (a browser sends it to every port of the host), so the
  cookie alone opens no WebSocket: see "As built", 2a.
- `Content-Security-Policy: default-src 'self'`; no inline script or style, no resource from
  another origin (no fonts, no CDN), `X-Content-Type-Options: nosniff`, `Referrer-Policy:
  no-referrer`, frames refused.
- Everything an agent wrote is inserted as text, never as markup. A mod's panel output is
  rendered by its declared `render` kind with the same rule (`markdown` through a renderer
  that emits no raw HTML and no link schemes but `http`, `https` and `mailto`).

**How it is built**

- Served by the daemon itself, from assets compiled into the binary (plain HTML, CSS and
  JavaScript modules; no framework, no build step, no network at build or run time). No async
  runtime: a small HTTP/1.1 and WebSocket server on threads, like the IPC server beside it.
- **One protocol.** A WebSocket message is an IPC request or frame of `docs/ipc.md`, as JSON,
  handled by the same functions with the user's scope. The page learns of changes from the same
  push topics as the TUI (`agents`, `workspaces`, `board`, `reports`, `runs`, a run's log). It
  never polls: an idle page makes no request and the daemon does no work for it.
- **Terminals** are drawn from the daemon's own screen model (`pondlet_term::screen::Screen`,
  which this step teaches colours and attributes), pushed as changed rows - the page needs no
  terminal emulator and cannot disagree with `peek` about what is on screen. Typing into a
  focused terminal is `send-raw`. The page **never resizes a terminal by itself**: it shows the
  terminal at its own size (scaled or scrolled) and offers "fit", which resizes it to the panel.
- **Layouts** are the same files (6.5): the page reads the active one, draws its tabs and
  splits, lets the person drag a split and switch layouts, and writes nothing unless asked to
  save. From 110 columns' worth of width a `row` split is side by side; below that it stacks,
  as in the TUI. A `<mod>/<panel>` panel shows the mod's output.
- **Parity with the TUI**, each an acceptance test: every action the TUI offers (up, down, start
  / stop / remove an agent, message an agent, a channel or the conductor's brain, start and
  stop a run, append to the board, switch layout, start the team) with the same keys where a
  browser leaves them free; every destructive action asks first and says what will happen;
  the same state glyphs, colours and words; a flash line; an empty state that names what fills
  it; "only what can be done now"; a run that waits on you says so wherever you are.
- Light and dark by the system's preference; usable from 360 px wide; honours reduced motion;
  every control reachable by keyboard with a visible focus; text contrast at least 4.5:1.
- *(step 13)* **Sizes follow the window.** The root font size is the body text: 13.5 px up to
  1600 CSS px wide, then `0.4vw + 7.1px` up to 17 px (reached near 2470 px), all in `em` of the
  browser's text size so a changed browser default scales it. Every other length is counted in
  13.5ths of the root (`--px`): text 11.5 / 12.5 / 13.5 / 15 / 20, the 4-px spacing scale,
  rows 26, terminals 13 px on 17 px lines; hairlines stay 1 px. The gap between boxes is 8 px
  scaled the same way, in whole px. Terminals are drawn at that size and scaled to their box
  between 60 % and the size where their text is 19.5 px (1.5 × 13 px); "fit" still resizes
  the agent's terminal, and the page never does so by itself. Prose keeps a 75-character
  measure. A narrow box in a wide window is compact by container query. Below 110 terminal
  columns the boxes stack; if the stack does not fit the height each box takes 85 % of it and
  scrolling snaps box by box (every panel reachable, one at a time). At most 480 px wide, every
  control is at least 40 px high. A mod panel's cell is measured inside the panel over 100
  characters, so the `cols` it tells the daemon are the columns that fit at every size.
  `scripts/page-shots.mjs` screenshots and checks all of this (`docs/page.md`).

**Performance** (section 7's rule applies): change to screen within 50 ms, measured from the
daemon's event to the frame painted; first load under 100 ms from a warm daemon with every
asset under 200 KB in total, served with validators so a reload costs conditional requests; an
open, idle page costs the daemon nothing; a terminal streaming output costs one small frame
per screen change, coalesced so a flood cannot queue without bound (a slow page is sent the
current screen, not the backlog).

*(step 7)* **As built.** What the paragraphs above left open, decided while building, each held
by `crates/pondlet/tests/page.rs` (real sockets, an ephemeral loopback port, a small HTTP and
WebSocket client written for the test) unless said otherwise.

1. **The server.** `crates/pondlet/src/page/`: an accept thread per listener (127.0.0.1, then
   `[::1]` on the same port when it binds), a thread per connection; at most 64 connections
   (503 past that) and 16 open pages. Limits: a head of 16 KiB and 64 headers (431), a body of
   4 KiB (413; nothing the page sends is larger), origin-form targets only, no
   `Transfer-Encoding`, no folded or repeated `Content-Length` (400); 10 s to send a whole head
   (a client that trickles one is let go - measured 10.0 s, while another request took
   0.3 ms), 30 s of keep-alive between requests. Errors carry no body. Assets have a strong
   `ETag` (a hash of the bytes) and `Cache-Control: no-cache`, so a reload is one conditional
   request each and 304s; `Vary: Cookie`, since `/` is the sign-in page or the page by the
   cookie. No compression: every asset together is 161 KB, under the 200 KB budget, and gzip
   would be a crate or a hand-written deflater for a loopback hop. A page's writes go through a
   bounded queue per page (4 MiB or 4,096 frames) and one writer thread with a 5 s write
   timeout: a page that stops reading is let go after 5 s, one that falls further behind is
   closed at once with 1008 ("fell behind"), and either reconnects for the current state;
   both are logged. Screen frames are not queued at all: the writer composes one from the
   latest screen when it can send, at most one per terminal per 16 ms.
2. **Signing in.** The key is 32 random bytes (hex) from the OS, good once and for 60 s; at
   most 8 are outstanding (the oldest is dropped). It is traded by `POST /session` with the key
   as the body, compared in constant time; the answer is `204` with `pondlet_session=<32 other
   random bytes>; HttpOnly; SameSite=Strict; Path=/`. Sessions live in the daemon's memory (at
   most 32, the oldest dropped) and end with `page stop` or the daemon. Without a session `/`
   is the sign-in page and only its own files (`signin.js`, `style.css`, `favicon.svg`) are
   served; everything else is 401. `Host` must be exactly `127.0.0.1:<port>`, `localhost:<port>`
   or `[::1]:<port>` (403, logged, nothing served - not even the sign-in page); a WebSocket
   upgrade and every method but GET/HEAD need `Origin` equal to `http://<Host>` (403, logged;
   a missing or `null` Origin is refused too). `pondlet page` opens the browser through a
   small redirect file in `<config>/run/` (mode 0600 on Unix), so the key is never on a
   command line another user could list; the file is deleted at sign-in. The CSP is
   `default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'
   ws://<Host>; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`,
   with `X-Frame-Options: DENY`, `nosniff`, `no-referrer` and same-origin COOP/CORP. The
   attack table is in the test: no cookie, a forged cookie, the key used again, a foreign /
   absent / `null` Origin on a form POST and on a WebSocket, a rebinding `Host`, a CORS
   preflight.
   2a. *(review, supersedes the parts of 1 and 2 it names)* `POST /session` answers `200` with
   the cookie and, as the body, a second secret per session that never travels in a cookie;
   the page keeps it in `localStorage` (origins are kept apart by port, cookies are not) and
   says it in the WebSocket's hello, which is refused (`unknown-credential`, 1008, logged)
   without it - the cookie alone gets the static files and the `/session` probe. Any live
   cookie of the name counts (one set from another port may stand in front); a session pushed
   out of the 32 has its pages closed. Connections that have not shown a live session have 16
   places of their own (a new one lets the oldest that has not sent a whole request go) and no
   keep-alive; the 64 are for signed-in connections. Refusals are logged 20 a minute, then
   counted. The redirect file is owner-only on Windows too (a protected DACL) and is removed at
   sign-in, at the key's expiry and at `page stop`. No key is made if the random source fails.
   An open stream's request id is refused when reused. Held by `tests/page.rs` and the unit
   tests in `src/page/`.
   *(WP21)* A sign-in address works in any tab, also one already showing the page (a pasted
   address is only a fragment change) and over a live cookie whose secret was lost: the page
   trades the key itself, by the same POST, and reconnects with the new secret. `proto.js`,
   which holds that trade and which the sign-in page imports, is served without a session.
3. **The bridge.** `/ws` speaks `docs/ipc.md` exactly: the page says `hello` (no token: it is
   the user), then `req` frames; replies are `reply` frames. A stream the page opens
   (`subscribe`, `follow-log`, `screen`) is multiplexed on the one socket: its frames carry
   `"s"`, the id of the request that opened it, and `{"t":"cancel","s":N}` ends it. Requests go
   to the same `handle` as the pipe's with the user's scope - a test asks `ls`, `status`,
   `board-show`, `reports` and an error both ways and gets the same answers. `attach` and
   `preview` are refused there (`unsupported`): the page watches a terminal with `screen` and
   types with `send-raw`. `page-start`/`page-stop` are refused from the page; `stop` is
   allowed (the `S` key), answered, then the daemon stops. `follow-log` on the page begins with
   the log's last 200 lines (the TUI reads them from the file, which the page cannot).
   On a lost socket the page asks `GET /session`: 401 means signed out (said, no retry); else
   it retries with backoff from 0.5 s to 15 s (±20 %), greys everything and says "Reconnecting.
   Nothing below is live", then fetches everything again and re-subscribes.
4. **Terminal rows on the wire.** `{"t":"screen","cols","rows","full","cursor":[row,col],
   "lines":[[row,[run…]]…]}`. A run is an array with trailing defaults left out: `[text]`,
   `[text, fg]`, `[text, fg, bg]`, `[text, fg, bg, flags]`; a colour is `null` (default), 0-255,
   or `"#rrggbb"`; flags are bold 1, dim 2, italic 4, underline 8, inverse 16, strike 32,
   wide 64 (wide characters get runs of their own, two cells each). The first frame of a stream,
   a size change and a reset after lag are `full`; otherwise only rows that differ from what
   was sent. `cursor` is left out while the program hides it. `screen` is also a pipe request
   (a stream, like `attach`). `resize` (user only, 2-1000 × 2-500) is the page's "fit". The page
   scales a terminal down to fit its box (not below 60 %) and scrolls past that; it never
   resizes by itself. *(step 13: it also scales up to fill the box, to at most 19.5 px text;
   "never scales up", written here first, no longer holds.)*
   History is `peek` (its last 2,000 lines, plain
   text). The screen model learnt 16 / 256 / true colours (`;` and `:` forms), bold, dim,
   italic, underline, inverse, strike, background-colour erase, `?25` and wide characters
   without slowing down: feeding it is faster than before (plain 197 vs 143 MB/s, coloured 195
   vs 89, full redraws 218 vs 207; `tests/screen_speed.rs`, release).
5. **Layouts on the page.** A `layouts` request gives every layout (with where it came from and
   what it shadows) and the active one; the page draws the active one unless this tab chose
   another (`L`, or the layout button), which it keeps in `sessionStorage` and never writes.
   Dragging a gutter (or arrow keys on it) changes that tab's sizes only, also in
   `sessionStorage`. "Save this arrangement as…" writes it, sizes and all, to the user's layouts
   folder through `layout-save` (`exists` unless asked to replace). Below 110 columns' width
   every pane is stacked full width and the page scrolls; a tree beside other boxes is 42-84
   columns and at most half the row, as in the TUI, until dragged. *(merge, mods)* A
   `<mod>/<panel>` box is watched as the TUI watches one: a `mod-panel` stream with `watch`
   per panel on screen (on the page's socket, as the user), closed when the panel leaves the
   screen, so a panel nobody shows is not looked at and its `interval:N` does not run. It draws
   the panel's title and when it last ran, an `r refresh` button (`r` on a focused mod panel;
   `mod-refresh`), the same status line as the TUI (asking, refreshing, failed with its cause,
   timed out, not run yet), and the output by `render` as text lines (`web/modpanel.js`):
   `text` as is, `markdown` modestly (headings, lists, quotes, code, a link as `text (url)` - no
   link is made at all, stricter than the rule above allows), `json` pretty-printed, and `ansi`
   **with its escape sequences removed** (the page has no terminal emulator for a mod's output;
   the TUI interprets them, so colours are lost on the page; *(step 12)* now drawn in colour
   from the daemon's rows, item 6). Every line is inserted as text; a
   test draws a hostile output against a fake DOM and finds only text nodes. The daemon pushes
   every refresh, interval and `mod-reload`, so a mod installed, updated or removed while the
   page is open reaches its open panels with no request from the page. A layout naming a panel
   whose mod is not installed shows the daemon's reason and `pondlet mod install`, never an
   error that breaks the page. Not on the page (the TUI has them): `M`, the list of a mod's
   actions for the selection, and the user's key bindings for actions (`mods/keys.toml`); the
   page runs no mod action. *(step 12: both are on the page now, item 6.)* Other requests the
   page needed: `team` (workflows and channels, for `r` and `c`), `init`
   (`i`), `page-status` (with the folder `pondlet page` was run in, the page's "here").
   *(step 10)* The page resolves a terminal's `@root` as the TUI does, and draws every
   official template (`web/templates.test.js`); templates are not in the `layouts` answer
   until `layout apply` copied one into the user's layouts.
6. *(step 12)* **What the TUI could do and the page could not.** (a) **`ansi` in colour.** The
   daemon reads an `ansi` panel's output once per run with the screen model, at the width the
   panel ran at (`page::screen::output_rows`), and puts the rows in `PanelView.runs` - the
   `screen` frame's runs; `web/modpanel.js` checks each run (a colour is an integer 0-255 or
   `#rrggbb`, flags the seven bits, text without a control character) and `panels.js` draws it
   as a span with the terminal preview's classes (`f0`-`f15`, `t-b`, ...), a 256 or true colour
   set through the style API from the checked value only; nothing of a mod's output becomes a
   class name, a style string or markup (`web/modpanel.test.js`: hostile runs, a fake DOM;
   `page::screen` tests: an OSC hyperlink to `javascript:`, a title, markup and a style string
   in an SGR parameter come out as text or not at all). `term.js`'s `runLook` takes only those
   values too. (b) **`M` and key bindings.** `M` lists the actions whose context fits the
   selection, worked out as the TUI's (`modpanel.js` `applicableActions`, `pickContext`; the
   mods from `mod-list`, read at load and again on `workspaces`, which `mod-reload` publishes);
   a digit, Enter or a click runs one through `mod-run`; the outcome is the TUI's flash
   (`running…`, then `ran <mod>/<action>: <first line>` or the failure). The TUI asks nothing
   before an action, so neither does the page: the action is what the user agreed to at
   install. The key bindings come with `mod-list` (`keys`, read from `mods/keys.toml` by the
   daemon, which the page cannot read); `pageKey` (`web/keys.js`) takes a key only when it is
   `isTrusted`, no terminal has the keyboard (typing into one or attached), no dialog, field or
   gutter has the focus - so neither a terminal's input nor a panel's content can press one.
   `mod-run` waits for its command (up to its timeout), so the page's socket runs it on a thread
   of its own, at most 4 per page, and answers it when it ends; the page matches replies by id.
   (c) **Templates** in the layout chooser, apart and marked, tried in the tab or added with
   `layout-apply` (6.5). (d) **A panel's width** (6.5, mods, item 4): the page says the size of
   each mod panel's box in whole cells of its own font. Held by `tests/page.rs`
   `mod_actions_ansi_panels_sizes_and_templates_on_the_page` (rows in colour at the page's size,
   again after a `resize`; a 2 s action while a `ping` is answered first; templates listed,
   added and announced).

Found on the way: a user's message that resumed a run waiting on them did not publish `runs`,
so a TUI or a page kept saying "a run waits on you" until something else changed; `send` and a
channel post now publish it when they resume a run (`daemon/topology.rs`).

Measured on this machine (spawn baseline 5 ms): an event to its frame on the page, median
2.0-4.7 ms, p95 5.5-6.3 ms (40 rounds); first load 14 files, 161 KB, 3 ms on one connection,
a reload 14 × 304 in 0.8 ms; an open page showing two terminals, 5 s with nothing happening:
0 frames, 0 clock wakes, 0.0 ms of daemon CPU; a page that never reads, flooded with 14,000
requests, let go after 5.0 s while another page's round trip stayed at 0.17 ms median, 0.3 ms
p95. The page was operated end to end in Chrome against the demo team (scratch scripts named
in the changelog).

## 7. Performance budget

| Rule | Budget |
|---|---|
| A CLI command that only talks to a running daemon spawns **zero** child processes | — |
| `--version`, `--help` | no file read, no network, no daemon contact |
| `ls`, `report`, `send`, `run status`, `board show` against a warm daemon | ≤ 15 ms in-process (excluding the OS's own spawn of `pondlet`) |
| The daemon never spawns a process per request, per poll or per keystroke | — |
| No self re-exec, no self-update check on the command path | — |
| The TUI and the page learn of every change by push | change → screen ≤ 50 ms. The rule times the push: from the request to the event, less the daemon's own time making the change; a write's sync to disk is reported beside it with a bound of its own (p95 ≤ 1500 ms) |
| *(polish)* An event is pushed only when something a subscriber can see changed | an idle TUI: no wake but its minute clock |
| Daemon start, when a command needs one | ≤ 150 ms to ready, measured |
| The TUI redraws only what changed | idle CPU ≈ 0 |
| *(step 4)* Delivery and `wait` wake on events; mail waiting for a busy agent costs nothing | no clock wake, no gate evaluation, ≈ 0 CPU until the agent says it is free |
| *(step 5)* The conductor's stall check runs on events (a state change, a delivery ending, a run starting); its brain is one process per decision, never per request | an idle team with a brain and no run: no clock wake, no stall check, no brain call, ≈ 0 CPU |
| *(step 7)* The page is pushed every change over one WebSocket and never polls; a page that stops reading is let go, not queued for | event → frame ≤ 50 ms; an open, idle page: no frame, no wake, ≈ 0 CPU; a slow page let go in ≤ 5 s without delaying another |
| *(step 9)* A hook event costs the daemon one IPC request in and a state change out: no child process, no clock wake, no polling. The process is the agent CLI's (`pondlet hook`), and it never blocks a turn | the request ≤ 15 ms round trip in-process; `pondlet hook` gives up after its 2 s time box |
| *(step 6, mods)* No mod in use costs nothing; a mod's processes are never on a change's path: events run from a bounded queue after the change is pushed, a panel's interval runs only while it is looked at, every command has a timeout and its whole process tree ends with it | no mod (or none with events on): 0 mod processes, 0 event looks, existing rows unchanged; with an event mod on, change → subscriber unchanged within noise, the dispatcher's time per look reported. *(step 12)* A viewer's new size costs at most one run of the panel, after the width has held for 800 ms; rows alone and a narrower viewer none |
| *(fixes, wp20b)* What waits for an agent is bounded, and so is the mail file of a daemon that never restarts: a refusal costs a scan of one inbox, the file is rewritten only when it has doubled | at most 500 messages / 16 MiB waiting per agent (`mail.rs` `waiting_mail_is_bounded_and_the_sender_is_refused`, `tests/topology.rs` `waiting_mail_is_bounded_and_the_sender_refused`); 2000 × 4 KiB through a running book keeps the file under 3 MiB + 8 MiB, with no reload (`a_growing_file_is_compacted_while_running`); no process, no timer |

*(polish)* The daemon's clock announces states that change with no event (activity going quiet)
by comparing what it sees with the last snapshot it took. That snapshot was taken only on the
clock's own ticks, so a change already pushed by an event was pushed again at the next tick -
three seconds after any output - and an idle TUI woke for nothing. Every `agents` publish now
records the snapshot too (under one small lock, so an older snapshot never overwrites a newer
one); `tests/tui.rs` `tui_bench` holds it (6 s idle: no wake but the clock).

Each rule gets a test or a benchmark that fails when it is broken. *(step 3)* In-process
numbers (the request round trip, the daemon's own time, time to ready from `main`) are held to
the budgets; wall-clock numbers include the OS's process creation and are reported beside a
measured spawn baseline, since that can take seconds on a loaded machine. "Zero child
processes" is counted exactly with a job object's accounting on Windows (a process is started
suspended inside a fresh job); elsewhere a source scan holds that only the daemon start
creates a process.

## 8. Graduating to KohakuTerrarium

`pondlet graduate --to kt [--out DIR]` emits a KohakuTerrarium package; KohakuTerrarium does
not need to be installed.

| pondlet | KohakuTerrarium | Fit |
|---|---|---|
| workspace | `kohaku.yaml` + `terrariums/<ws>/terrarium.yaml` (`TerrariumConfig`) | clean. *(step 8)* `<ws>` is the workspace name made a plain name (lower-case `a-z0-9_-`; renamed, noted, when that changes it); `max_agents` → `max_creatures` (both cap agents added at run time) |
| `root` | `root:` (inline config; no `@kt-biome` creature is assumed). Its name becomes `root`. | clean. *(step 8)* Its prompt is `terrariums/<ws>/prompts/root.md` (`system_prompt_file` is read relative to the terrarium's folder); a wire to the root agent is written `to: root`; its `listen`/`can_send` are not written, since KohakuTerrarium's root listens on every channel (`assign_root_to`) — noted |
| agent | `creatures/<agent>/{config.yaml, system.md}`, with `system_prompt_file: system.md` written out (it is not loaded by default) and a relative `base_config` | **lossy**: the CLI's own tools, skills and login do not carry over; the role does. The creature needs a model: `model` if the team file has one, else KohakuTerrarium's default, noted. *(step 8)* The terrarium entry's `base_config` is `../../creatures/<agent>`, resolved against the terrarium's folder (`_resolve_base_config_path`). A model hint `p/m` is written `model: m`, `provider: p`, which KohakuTerrarium looks up among the user's profiles. The creature has no tools but the channel tools until the user gives its config a `base_config` such as `@kt-biome/creatures/swe`, and the note says so. `cwd` is not carried, noted. KohakuTerrarium renders a system prompt as a Jinja template, so a role holding `{{`, `{%` or `{#` is wrapped in `{% raw %}`, noted |
| *(merge)* `launcher` (`alc`) and its `launch`; `hooks` | — (a creature is KohakuTerrarium's own agent: no CLI to launch, no hooks to install; its output wiring already fires at each turn's end) | lossy, noted: a launcher agent's note says the agent CLI behind the launcher does not carry over (as for `run`), and its launch parameters go with it; a `hooks` key other than the default is noted as not carried |
| `privileged` on the root | the `root:` block | clean |
| `privileged` below the root | — (a recipe member's `privileged: true` is ignored by KohakuTerrarium) | lossy; dropped, noted |
| `parent` below the root | — (one graph, one root) | lossy; flattened under the root, noted |
| `[[channel]]`, `listen`, `can_send` | `channels:` (description as a mapping value) and each creature's `channels{listen, can_send}` | clean — both broadcast. A channel named like an agent is renamed, noted (KohakuTerrarium gives each creature a direct channel of its own name). *(step 8)* The recipe makes that direct channel only when the name is free, so a team channel of the same name would silently become the creature's inbox. Renamed to `<name>-channel` everywhere (also in workflows); so is a channel named `report_to_root` in a team with a root, which the recipe also creates |
| `[[wire]]` | `output_wiring: [{to, with_content, prompt}]` on the `from` creature | clean, one difference noted: KohakuTerrarium fires on every turn, empty or not. *(step 8)* A given `prompt` replaces KohakuTerrarium's whole template (`[output-wire from {source}] {content}`, filled by `str.format_map`), so it is written `[output-wire from {source}] <prompt>` followed by a blank line and `{content}` when the wire carries content, with the prompt's braces doubled; noted |
| `pondlet report` | `output_wiring: [{to: root}]` on every creature that has no wire of its own, plus a line in its `system.md` naming `report_to_root` | near; noted. *(step 8)* The line is in every creature's `system.md`. A team with no root has no target for reports in KohakuTerrarium: nothing is written, and that is noted as lost |
| `[[workflow]]` | `termination` on the root: `max_rounds` → `max_turns`, `timeout` → `max_duration`; `enter` / `finish` stay as channels | lossy: nothing ends a KohakuTerrarium run when a channel is reached; noted. *(step 8)* `max_turns` counts the root's own turns, not deliveries; `max_duration` is in seconds. The root has one `termination`, so only the first workflow with limits is carried and the others' limits are noted as lost; a team with no root carries none |
| MCP servers | `mcp_servers[]` (`name`, `transport`, `command`, `args`, `env`, `url`) | clean. *(step 8)* Except one rename, noted: KohakuTerrarium reads `transport: http` as SSE (`normalize_mcp_transport`), so the team file's `http` is written `streamable_http`. Values holding `${VAR}` are expanded by KohakuTerrarium when it loads a config, noted |
| `conductor` | a `root:` with a system prompt that states the same loop | lossy: KohakuTerrarium's root is a real agent, which is the upgrade. *(step 8)* A `brain` is not carried, noted. *(merge)* Nor is its `timeout` *(step 5)*, which bounds one brain call; noted. *(polish)* The note and the root's prompt say what the conductor did: without a brain it followed fixed rules; with one it asked that CLI one stateless question per decision, only while a run went, where the root keeps the conversation and decides in its own turns |
| board, layouts, mods, run logs | — | none; shipped as files beside the package. *(step 8)* Inside the package, under `pondlet/` (with the team file itself), so writing stays confined to the package folder. *(step 6, mods)* Mods are no longer shipped: each mod installed for the workspace is noted as lost in `GRADUATION.md`; nothing of it is carried |

It also writes `GRADUATION.md`: exactly what was lost, and the commands to run next
(`kt install ./<pkg>`, `kt run @<pkg>/terrariums/<ws>`). Emitted files are pinned by
golden-file tests against the KohakuTerrarium loader's schema (`terrarium/config.py`,
`core/config/types.py`, `packages/manifest.py`), and one test asserts that every `base_config`
resolves — KohakuTerrarium only warns when one does not, and then builds the creature without
it. *(step 8: that last clause was wrong. KohakuTerrarium raises `ConfigNotFoundError` when a
creature's own `base_config` does not resolve (`core/config/load.py` `_resolve_inheritance`);
it only warns for a base's base (`_load_base_config_data`), and it skips a missing
`system_prompt_file` without a word (`_load_prompt_chain`). The test covers both kinds of
path.)*

*(step 8)* `--out` defaults to `graduate/kt/<pkg>` in the workspace and must stay inside the
workspace (convention 3); a folder that is not empty is refused unless `--force`, which writes
over files of the same name and deletes nothing. The conversion is a pure function in the core
(`pondlet_core::graduate`), so a screen can preview a graduation without writing it; the YAML
is written by a small hand-written emitter (block style, keys in a fixed order, a string bare
only when YAML 1.1 cannot read it as anything else).

This table was checked row by row against KohakuTerrarium's source at `80dccd37` (2.2.4) on
2026-12-04. Two of its own documents (`AGENTS.md`, the privileged-node page) say a recipe
member can be privileged; the loader does not read the key.

## 9. Conventions

1. The name appears in: crate and binary names, one `pub const APP` in the core, and what is
   derived from it (team file name, env prefix, config dir).
2. Every subprocess takes an argument vector, never a shell string. *(step 17, A)* The one
   exception: an agent's `run` that names a `.cmd` or `.bat` file, which only `cmd.exe` can run
   (6.2, "Finding the agent's program").
3. Every path from a client is canonicalised and confined before use.
4. Tests never touch the real config dir, never leave a process behind, never need a real
   agent CLI (stub binaries).
5. Gate: `cargo fmt -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`,
   `cargo test --all-targets --all-features`. Rust edition 2024, MSRV 1.88, MIT.

## 10. Build order

| Step | What |
|---|---|
| 1 | Scaffold; `pondlet-core`: model, team file + validation (incl. root, privileged, channels, wires, workflows), workspace store, state machine, event bus, board |
| 2 | Adapter traits + `RawLauncher`; `pondlet-term`: built-in PTY backend |
| 3 | `serve` daemon + IPC + scopes; CLI: `serve start/status/stop/restart/logs`, `init`, `up`, `down`, `ls`, `status`, `attach`, `send`, `report`, `board`; the OSC 7501 and activity state sources, and bracketed-paste tracking (both read from the terminal's own output, and delivery needs them); the section 7 benchmarks |
| 4 | Topology runtime: inbox and the delivery rule (6.2), channels, wires, hierarchy enforcement, `agent add/rm/stop/start`, `wait`, `reports`, `peek`; runs: `run`, `run status/stop/log` *(built)* |
| 5 | Top agent: the skill (`skill install/print`) and the built-in conductor *(built)* |
| 6 | `pondlet tui`; layouts; mods *(TUI and layouts built; mods built and accepted)* |
| 7 | The page, drawn from the same layouts; operated end to end in Chrome *(built, merged with mods: a mod's panel on the page is live; awaiting acceptance of the merge)* |
| 8 | `graduate --to kt` with golden files *(built)* |
| 9 | Hook state sources, installed per run and never by editing a user's global settings (Claude Code `--settings`, Codex `-c`, OpenCode `OPENCODE_CONFIG_CONTENT`, and the rest by their own per-run door); the alc launcher; the pairmux backend *(hook sources for Claude Code, Codex (`notify`), Gemini CLI, Qwen Code and Droid, and the alc launcher, built and merged - checked against stubs only; OpenCode's door carries only JavaScript plugins and is not used (5.2); the pairmux backend not started)* |
| 10 | Official layout templates, mod examples, documentation *(templates, example mods and example teams built (6.5, 5.4); the documentation is its own package)* |

Steps 5–9 are independent of one another once 4 is in. *(merge)* 5, the TUI and layouts of 6,
and 8 were built side by side from step 4's tree and merged three-way. The official website
(`pondlet-website`) starts only after 7 and 10.

Sources to port from (`D:\Github\all-code-program\all-code`, branch `feat/workspaces`, MIT,
same owner): `src/remote/workspace.rs`, `agent_state.rs`, `events.rs`, `board.rs`,
`layouts.rs`, `plugins.rs`, `plugin_cli.rs`, `src/file_lock.rs`, `config::atomic_write`.

## 11. Open

Guesses the designer made from the owner's words, to be confirmed:

1. "kt's `serve` start / status / stop must be as polished as pairmux's TUI" is read as:
   **pondlet's own** `serve` commands, modelled on `kt serve`. It is *not* read as a request
   to change KohakuTerrarium itself; nothing in that repository is touched.
2. "A simple top agent of our own" is read as 6.3 (2): a small loop whose decisions come from
   an agent CLI's one-shot mode, so pondlet still has no provider stack of its own.
   *(step 5: built that way; still the owner's to confirm.)*
3. "Layouts and mods like herdr" is read as: one layout schema and one mod format, drawn by
   both the terminal UI and a web page. The page is in scope, not optional — the owner asked
   for end-to-end testing in Chrome.

The owner asked that open choices be settled by analysis while they are away; the reasoning
for each is in the development changelog (`../changelogs/2026-12-04.md` beside this
repository).

The research that steps 3–6 waited on is done and written into sections 5.4, 6 and 8: how
each agent CLI is driven and observed without a human; `kt serve`'s behaviour; the structure
of pairmux's TUI; herdr's layout and plugin schemas; KohakuTerrarium's root tools and channel
semantics. Its full report, with source references, is summarised in the changelog.
