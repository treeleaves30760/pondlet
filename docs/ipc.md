---
description: "How the pondlet CLI, the TUI and agent hooks talk to the pondlet serve daemon: endpoint, framing, hello, scopes, requests, streams and versioning."
---

# The IPC protocol

How the `pondlet` CLI - and the TUI, the agents through it, and their CLIs' hooks (`pondlet hook`) - talks to `pondlet serve`.
The definition is `crates/pondlet/src/protocol.rs`; this page describes it. Protocol version: **1**.

## The endpoint

One daemon per user per config directory, listening on one endpoint derived from the canonical
path of the config directory (so every process that names the same directory finds the same
daemon):

| Platform | Endpoint | Who can connect |
|---|---|---|
| Windows | named pipe `\\.\pipe\pondlet-<16 hex>` | The pipe's DACL is protected and grants access to the current user's SID only; remote clients are rejected (`PIPE_REJECT_REMOTE_CLIENTS`). The daemon creates the first instance with `FILE_FLAG_FIRST_PIPE_INSTANCE`, so a name another process already holds makes the start fail instead of being shared. A client checks that the serving process runs as its own user before sending anything, and connects at identification level (`SECURITY_SQOS_PRESENT \| SECURITY_IDENTIFICATION`). |
| Unix | socket `<config>/run/serve.sock` | The directory is `0700`, the socket `0600`, and the daemon checks each peer's uid (`SO_PEERCRED` / `getpeereid`). If that path is too long for `sun_path`, the socket is `/tmp/pondlet-<uid>/<16 hex>.sock` in a `0700` directory the daemon verifies it owns. A client, before it sends anything, checks the same from its side: the socket's directory is a real directory owned by its own uid with no access for group or others, and the peer's uid is its own; otherwise it refuses to talk (a predictable name in `/tmp` could have been taken by another user first). *(This check is type-checked for Linux but has not been run on Unix.)* |

Agents find the endpoint in `PONDLET_SOCKET`; they also get `PONDLET_CONFIG_DIR`, so the
`pondlet` they run talks to the daemon that started them.

## Framing

Every frame is one JSON object on one line (`\n`-terminated), at most 4 MiB, tagged by `"t"`.
Byte payloads (terminal output and input) are standard base64.

## The hello

The client speaks first:

```json
{"t":"hello","protocol":1,"client":"pondlet/0.0.1"}
{"t":"hello","protocol":1,"client":"pondlet/0.0.1","token":"<an agent's credential>"}
```

The daemon answers with its own hello and the scope it gave the caller:

```json
{"t":"hello","protocol":1,"server":"pondlet/0.0.1","pid":4242,"scope":{"kind":"user"}}
{"t":"hello","protocol":1,"server":"pondlet/0.0.1","pid":4242,"scope":{"kind":"agent","workspace":"ws-7qk2m9xb","agent":"worker"}}
```

or refuses the connection and closes it:

```json
{"t":"refused","error":{"code":"unknown-credential","message":"refused by the credential rule: …","hint":"…","next":["pondlet ls"]}}
{"t":"refused","error":{"code":"protocol","message":"the daemon speaks protocol 1 and this pondlet speaks 2","hint":"…","next":["pondlet serve restart"]}}
{"t":"refused","error":{"code":"going","message":"the daemon is stopping and takes no new request","hint":"…","next":["pondlet serve status"]}}
```

A daemon that has begun to stop - idle, `serve stop`, a signal - takes nobody new (`going`), and
answers `going` to any further request on a connection it already had, then closes it. The
client library waits a `going` hello out: it tries again (every 50 ms, for at most 30 s) until
the endpoint is gone - and a user's command then starts a new daemon, once, as it would with
none running - or answers again. An on-demand daemon decides to idle out in two steps so that it
never takes a request it then cuts short: it first turns new connections away, then looks once
more that nobody is connected; if somebody came, it stays.

## Scopes and credentials

- **The user** presents no credential and may do everything.
- **An agent** presents the credential the daemon put in its environment (`PONDLET_TOKEN`, 32
  random bytes as hex, from the OS's random source) when it started it. The credential maps to
  that agent in its workspace and lives as long as the agent's terminal; requests are then about
  the agent's own workspace, and every one is decided by `pondlet_core::may` (the hierarchy
  rule: control flows down, reports flow up). A refusal carries the rule's text from `scope.rs`.
- A credential no running agent holds is refused at the hello. It is looked up again (in
  memory: no file, no process) for every request on the connection and for every batch of
  events on a subscription: once the agent's terminal has ended - or, for a mod's, once that run
  of its command has - the connection is sent `refused` (`unknown-credential`) and closed (a
  subscription gets `{"t":"end","reason":"the credential is no longer valid"}`).
- *(step 6, mods)* **A mod** presents the credential the daemon made for one run of one of its
  commands (`PONDLET_TOKEN` in that command's environment, the same form); it lives as long as
  that run. The hello answers
  `{"kind":"mod","mod":"<id>","workspace":"ws-…","permissions":["read",…]}` (`workspace` absent
  for the global context). Every
  request is decided first by the **workspace** rule - a `dir` that is another team's folder is
  refused (a folder that is no team's means the mod's own workspace), and with no `workspace`
  (the global context) every request about a workspace is refused, leaving `ping` and `info` -
  then by `may` with the mod's permissions (the **permission** rule; design 6.1 has the table:
  `info` needs `read`). A mod may never make `keep`, `stop`, `up`, `down`, `send-raw`,
  `attach`, `follow-log`, `report`, `hook` or any `mod-*` request.

What this is and is not: the endpoint is the security boundary (only your OS user reaches it).
Inside it, the scope is a **guardrail for cooperating agents**: an agent's process runs as the
same OS user, so a process that deliberately drops `PONDLET_TOKEN` connects as the user. Tying a
connection to the agent whose terminal it comes from (the job object on Windows, the session on
Unix, checked from the peer's pid) would close that; it is listed in the roadmap.

## Requests and replies

```json
{"t":"req","id":7,"request":{"op":"ls","args":{"dir":"/home/me/project","all":false}}}
{"t":"reply","id":7,"ok":true,"data":{…},"took_us":412}
{"t":"reply","id":8,"ok":false,"error":{"code":"refused","message":"refused by the privilege rule: …","hint":"…","next":["pondlet report \"…\""]},"took_us":35}
```

Replies come in request order. `took_us` is the daemon's own time on the request. `dir` is the
workspace folder as the client resolved it; an agent's requests are always about its own
workspace and `dir` is ignored. A frame that is not valid JSON, a request with an unknown `op`,
or a request sent before the hello gets no reply: the daemon closes the connection without a
word.

| `op` | `args` | Who | `data` |
|---|---|---|---|
| `ping` | — | anyone | `{"pong":true}` |
| `info` | — | anyone | `ServeInfo`: pid, version, protocol, endpoint, config dir, log, state file, start time, `ready_ms`, `on_demand`, `idles_out`, counts, `wakes` (`clock`, `gate`, `deliveries`: how often the daemon woke for something other than a request; *(step 5)* `conductor`: stall checks, `brain_calls`: brain processes started) |
| `keep` | — | user | `ServeInfo`; an on-demand daemon stops idling out (what `serve start` does when it finds one) |
| `stop` | — | user | `{"stopping":true,"pid":…}`; the daemon then stops every agent, removes its state file and exits, which closes the connection |
| `up` | `dir` | user | `UpData`: the workspace, `started`, `already_running`, `not_started` (with reasons), `warnings` |
| `down` | `dir` | user | `{"workspace","stopped":[…]}` |
| `ls` | `dir?`, `all` | anyone (an agent sees itself and the agents below it it may read) | `{"workspaces":[WorkspaceView…]}` |
| `status` | `dir?`, `agent?`, `seen?` | anyone; another agent's state needs the hierarchy rule | `WorkspaceView`. `seen: true` (sent by `status <agent>` printed as text) turns `done` into `idle`; honoured for the user only |
| `send` | `dir?`, `agent`, `text` | user; an agent for agents below it; `agent` = `#channel`: anyone whose `can_send` has it | `{"agent","id","status":"undelivered"}`; for a channel also `recipients:[{agent,id}]` (every listener but the sender; absent when nobody listens, and `id` is then 0, meaning none), `finished_run` when it reached a run's `finish`, and *(step 5)* `finish_of`: the workflows whose `finish` the channel is. The delivery rule types it. *(step 5)* The user's `send` resumes a run that waits on them. *(polish)* To the built-in top agent (the user only): while a run goes and the conductor has a brain, `{"agent","id":0,"status":"for-conductor"}` - the text is written to the run log (`posted`), resumes a run that waits on the user, and is the brain's next trigger (`kind: human`); with no run going, `not-running` (the error names `run <workflow>`); without a brain, `unsupported`. The TUI says the same refusal before sending (`protocol::conductor_refusal`) |
| `send-raw` | `dir?`, `agent`, `data` (base64) | user | `{"agent","bytes"}` — written to the terminal now (`unsupported` for the built-in top agent). *(polish)* While a delivery is between its paste and its Enter, the bytes are held and written right after that Enter (the same for a person attached); at most 64 KiB can wait, beyond which the write fails |
| `report` | `text`, `blocked` | agents | `{"agent","to","state"}` — queued for the parent (or kept for the `user`), fires the agent's wires, sets the agent `done` (or `blocked`) with source `report`; messages whose Enter was pressed and that wait for confirmation are settled `delivered`. *(step 5)* For a parent that is the built-in top agent with a brain, while a run goes and no wire routes it: `to` is the conductor and its brain is asked (a `--blocked` report still goes to the user). *(step 9)* For an agent whose hooks have been heard from in this run, the wires are not fired here but at the end of its turn (design 6.2); a report it makes for the conductor within a turn has `to` = the conductor, and the brain is asked at that turn's end, once, only if no wire took the turn (design 6.3) |
| `hook` *(step 9)* | `tool`, `event`, `state` (`working`/`blocked`/`done`/`idle`), `message?`, `final_message?`, `ends_turn?`, `turn?`, `started_ms?` | agents (the credential names the agent: a hook sets only its own state) | `{"agent","state","source"}` — the state the card shows after it. Applied with source `hook`, like any state change (published, so subscribers and the clock's snapshot agree). `final_message` (at a turn end) is what the agent's wires carry, cleaned and cut at 64 KiB; `ends_turn` ends the turn even when no hook said it began (Codex's `notify`). A turn's end settles messages submitted to the agent, as a report does. What `pondlet hook` sends; one request, no process. `started_ms`: when the hook's own process was created (ms since the epoch; absent means now). Hooks are ordered by it, bounded to "not in the future, not before this run of the agent began": one that started before the latest applied is heard (`hooks.heard`) but changes nothing, and the reply is the state as it stands. *(step 17)* `turn`: the tool's own id of the turn that ended (Codex's `turn-id`); a turn end with the same `turn` as the last one applied for the agent in this run is heard and not applied in the same way (Codex 0.171.0 was seen to run `notify` twice for one turn) |
| `reports` | `dir?`, `agent?` | anyone: an agent reads its own, those handed to it, and (privileged) those of agents below | `{"reports":[ReportView…]}`, oldest first |
| `wait` | `dir?`, `agents` (may be empty), `timeout_ms` | as `reports` | answers when a new report arrives, or at the timeout: `{"timed_out","reports":[ReportView…],"waited_ms"}`. Reports handed to the waiting agent are marked `read` |
| `peek` | `dir?`, `agent`, `lines?` | user; an agent for itself and agents below | `{"agent","cols","rows","lines":[…]}`: the screen as a person reads it. *(step 5)* For an agent that has ended, the screen it left (the backend keeps the last 64 KiB of the 32 terminals retired last); `unsupported` for the built-in top agent |
| `agent-add` | `dir?`, `name`, `like?`, `parent?`, `argv` | user; a privileged agent below itself | `{"agent":AgentView,"done":"added"}`. With `like`, an agent is held to the **copy rule**: it may copy only an agent below it, and only if the copy's `can_send` and `listen` are channels it holds itself (refused, naming the rule, otherwise); the user and a mod copy any agent |
| `agent-rm` / `agent-stop` / `agent-start` | `dir?`, `name` | user; a privileged agent for agents below | `{"agent":AgentView,"done":"removed"\|"stopped"\|"started"}`. Starts (`agent-start`, `agent-add`) are serialised with each other and with `up` and `down`: of two `agent-start`s of one agent exactly one starts it and the other is `exists`; a start asked for while a `down` of its workspace runs, or that waited for one, is `failed` and starts nothing |
| `run-start` | `dir?`, `workflow`, `task` | user; a privileged agent whose `can_send` has the workflow's `enter` channel (the task is posted there, so it is decided as `send` to that channel is too; refused by the `can_send` rule otherwise) | `RunView` |
| `run-status` | `dir?`, `run?` | anyone; an agent is not given the text of a report it may not read (as `reports` decides) in `question`, nor that of a message on `finish` it did not send, get or may read in `reason` | `RunView` (default: the run going, else the latest) |
| `run-stop` | `dir?`, `run?`, *(wp23)* `reason?` (kept in how it ended) | user, privileged agents | `RunView` |
| `run-let-through` | `dir?`, `run?` | *(wp23)* the top-agent rule: the user, and the workspace's top agent while the held run waits on it; no other agent, no mod | `RunView` |
| `run-log` | `dir?`, `run?` | anyone; an agent gets the records it may read: `reported` and `to-user` as `reports` decides, `posted` (*(wp23)* and `held`) when it sent it, it was for it (the agent, or a channel it listens on) or (privileged) its sender is below it, and no `brain-asked`, `brain-replied` or `conducted` (they hold the whole team's reports); the run view as `run-status` | `{"run":RunView,"records":[RunRecord…]}` (`pondlet_core::run`) |
| `board-show` | `dir?` | anyone | `{"workspace","markdown","updated_at","by"}` |
| `board-write` | `dir?`, `mode` (`set`/`append`), `markdown` | anyone | as `board-show` |
| `subscribe` | `topics` (`agents`, `workspaces`, `board`, `reports`, `runs`) | anyone; an agent or a mod is told of its own workspace only | see below |
| `follow-log` | — | user | see below |
| `attach` | `dir?`, `agent`, `cols`, `rows` | user | see below; `cols`/`rows` are clamped to 2-1000 × 2-500 (0 leaves the size as it is) |
| `preview` *(step 6)* | `dir?`, `agent` | user; an agent for itself and agents below (as `peek`) | see below; `unsupported` for the built-in top agent |
| `mod-list` *(step 6, mods)* | `dir?` | user | `{"mods":[ModView…]}`: the mods installed for the workspace (its own, then the user's not shadowed) or, with no `dir`, the user's. *(step 12)* `keys?`: the user's key bindings for actions (`<config>/mods/keys.toml`, `{"P":"<mod>/<action>"}`, the refused ones left out), for a screen that cannot read the file (the page) |
| `mod-run` *(step 6, mods)* | `dir?`, `mod`, `action`, `agent?`, `run?` | user | `{"mod","action","context","outcome":Outcome}` once the command ends (or times out). The context is the most specific the action declares that the arguments give (`agent` > `run` > `workspace` > `global`); none fits → `invalid`. A failed command is still `ok: true` with `outcome.result` `failed` (the CLI turns it into exit 1) |
| `mod-panel` *(step 6, mods)* | `dir?`, `mod`, `panel`, `watch`, *(step 12)* `cols?`, `rows?` | user | `PanelView`. With `watch: true` the connection becomes a stream (below); with `false`, one reply and nothing runs (a snapshot is not someone looking). `cols`/`rows`: the size the viewer shows the panel at (80 × 24 when absent; 10-1000 × 2-500) |
| `mod-refresh` *(step 6, mods)* | `dir?`, `mod`, `panel` | user | `PanelView` with `running: true`: the panel runs now (once; a refresh while one runs is a no-op), and every stream on it gets the result |
| `mod-reload` *(step 6, mods)* | — | user | `{"mods","event_mods","ended","still_running"?}`: re-reads the lock for every workspace that is up; queued events of mods no longer installed are dropped and their runs ended, and the reply waits (at most 10 s) until they have (`still_running` names, by pid, any that had not); a command about to start checks the lock first and starts nothing for a mod that is gone; every open `mod-panel` stream gets the panel's new state; a `workspaces` event is published (a screen reads its mod lists again on it). What `mod install/update/remove/events` send to a running daemon (they never start one) |
| `screen` *(step 7)* | `dir?`, `agent` | user; an agent for itself and agents below (as `peek`) | see below: the terminal as rows of styled runs |
| `resize` *(step 7)* | `dir?`, `agent`, `cols` (2-1000), `rows` (2-500) | user | `{"agent","cols","rows"}`; the page's "fit" |
| `team` *(step 7)* | `dir?` | anyone | `{"team":true,"name","root","workflows":[{name,enter,finish}],"channels":[{name,description}]}` - the running team's, else the team file's; `{"team":false,…}` with empty lists when there is none |
| `layouts` *(step 7)* | `dir?` | anyone | `{"active","layouts":[Layout + {from, shadows}],"errors"}`: every layout as `pondlet layout list` resolves them for that folder. *(step 10)* The official templates are not among them (they are not in the page's cycle) until `layout apply` copied one into the user's layouts; a terminal's `agent` may be `@root`. *(step 12)* `templates`: `[Layout + {from: "template", copied}]`, the official templates apart (`copied`: a layout of that id is among `layouts`) |
| `layout-save` *(step 7)* | `layout` (a layout, as its file), `force` | user | `{"id","file","from":"user"}`: written to `<config>/layouts/<id>.json`; `exists` unless `force`; a `workspaces` event is published, so other open pages list it |
| `layouts-changed` | — | user | `{}`: the layouts on disk changed (`layout import`, `layout rm`, *(step 12)* every `layout apply`, which send it to a running daemon and never start one); a `workspaces` event is published, on which an open page reads `layouts` again and an open TUI follows the active layout |
| `layout-apply` *(step 12)* | `id`, `dir?` | user | `{"active","from","copied_template","terminals_touched":0}`: what `pondlet layout apply <id>` does (a template is copied into `<config>/layouts/` unless a layout of that id is found - with the workspace's at `dir` - and the layout is made active); a `workspaces` event is published. The page's "add to my layouts". `not-found` for an id that is no layout and no template |
| `init` *(step 7)* | `dir` | user | `{"file","written":true}`: a starter team file, as `pondlet init`; `exists` if there is one |
| `page-start` *(step 7)* | `port?`, `dir?` | user | `PageInfo`: `{serving, port, addresses, url, sign_in, key_expires_at_ms, sessions, clients, since_ms, started, here}`; serves the page, or mints a new one-time key if it is served; `exists` for another `port` while served |
| `page-status` *(step 7)* | — | user | `PageInfo` without a key; `here` is `{dir, name, team}` of the folder `pondlet page` was last run in |
| `page-stop` *(step 7)* | — | user | `PageInfo` with `stopped` and the `clients` it closed; every sign-in ends, the port is free |

*(merge)* A mod may make none of the page's requests except `team` (with `read`) and `screen`
(with `screens`); the table and the reasons are in design 6.1. *(step 12)* `layout-apply` is
the user's too: a mod may never make it.

`WorkspaceView` is `{id, name, dir, root, state, counts, agents:[AgentView…], run?}` (*(step 5)* `run`: the `RunView` of the run going, if one is); `AgentView` is
`{name, parent, privileged, running, pid, terminal, argv, state, source, message, since_ms,
bracketed_paste, last_output_ms, inbox:{undelivered,unconfirmed,total,messages}, delivery,
added, last_report, exit, note}`. `bracketed_paste` is read from the program's own output
(`ESC[?2004h` / `l`); the delivery rule types differently when it is on. `delivery` says why
waiting mail is not being typed now (the gate's answer). A message is `{id, from, text, at_ms,
status, via, channel, note, run}` with `status` one of `undelivered`, `typing`, `delivered`,
`unconfirmed`, `read`, `cancelled` and `via` one of `direct`, `channel`, `wire`, `report`,
`briefing` (from `pondlet`, when the agent's terminal was started). A
`ReportView` is `{id, from, to, text, blocked, at_ms, status, run}`, its `status` that of the
message carrying it, or `for-user` (*(step 5)* or `for-conductor`: handed to the built-in top agent's
brain). A `RunView` is `{id, workflow, task, by, state, started_at_ms,
ended_at_ms, reason, rounds, max_rounds, time_left_ms, holder, waiting, waiting_on_you, enter,
finish, question?, consulting?, waiting_on?, held?}`, `state` being `running`, *(step 5)* `blocked` (the conductor's
brain gave no usable reply twice; the run still goes and waits on the user), or how it ended
(`finished`, `stopped`, `timed-out`, `out-of-rounds`, `failed`). *(step 5)* `question` is what
the run waits on the user for (the conductor's `ask_human`, why it is blocked, or the report no
wire routes); `consulting` is true while the conductor's brain is being asked.
*(wp23)* `held` is `{from, to, text, round, why?}`: the message the loop guard held (the same
text from the same sender to the same agent twice), while the run waits on it; `waiting_on` is
the top agent the run waits on to decide (`question` then says about what), and when it waits
on the user instead `waiting_on_you` is true and `held.why` says why it came to them.
The built-in top agent appears in `agents` with `running: false` and a `note` that starts with
`the built-in top agent`.

*(step 6, mods)* A `ModView` is `{id, name, version, scope ("user"|"workspace"), permissions,
events_on, problem?, actions:[{id,title,description?,contexts}], panels:[{id,title,render,
refresh}], events:[kinds]}`; `problem` says why it does not run (changed since it was
installed, another platform, a newer pondlet needed). An `Outcome` is `{result ("ok"|"failed"|
"timed-out"|"cancelled"), exit?, output, truncated, error?, took_ms}`: `output` is stdout (lossy
UTF-8, cut at 1 MiB with `[output cut at 1 MiB]`), `error` one line with the exit code and the
tail of stderr. A `PanelView` is `{mod, panel, title, render ("text"|"ansi"|"markdown"|"json"),
refresh ("manual"|"interval:N"), workspace?, running, last?: Outcome, ran_at_ms?, problem?}`.
A client draws `output` by `render` and never writes it raw (`ansi` through a screen model).
*(step 12)* `PanelView` gained `cols?` and `rows?` (the `COLUMNS` and `LINES` its last run had:
the largest size any watcher showed it at) and, for `render = "ansi"`, `runs?`: the output read
by the daemon's screen model at `cols`, as rows of runs in the `screen` frame's shape (below),
trailing blank rows left out - what a client without a terminal emulator (the page) draws.
`info`'s `wakes` gained `mod_processes` (commands started), `mod_dispatches` (event looks),
`mod_dispatch_us` (the dispatcher's own time on them), `mod_events` (queued) and
`mod_dropped`. It later gained `clock_next_ms?`: the clock's next deadline, when one is set.

*(step 9)* `AgentView` gained `hooks?`: `{tool?, installed, reason?, via?, heard, last_event?}` -
the hook adapter chosen for the agent's latest run, whether its per-run hook configuration was
handed to it, why not (an unknown tool, a tool with no per-run door, the user's own settings flag
that cannot be merged, `hooks = "none"`, a launcher the door does not reach), the launcher in front
of the agent (`alc`), whether a hook has been heard from in this run, and the last event's name as
the tool calls it. Absent for an agent never started and for the built-in top agent.

`AgentView` gained `briefing?`: `{status, id?, queued_ms?, at_ms?, note?}` - the briefing of the
agent's latest start (design 6.2). `status` is `off` (`brief = false`), `no-role`, or the
briefing message's status (`undelivered`, `typing`, `delivered`, `unconfirmed`, `cancelled`);
`id` is that message in the agent's inbox, `queued_ms` when the terminal was started, `at_ms`
when its status was last set. Absent for the built-in top agent and for an agent with a role
never started. A `report` made in the turn an agent spends on its briefing answers with
`to: "pondlet"`: it is not recorded or passed on.

*(step 5)* Run-log records added: `brain-asked {call, attempt, trigger, prompt}` (the whole
prompt, as the brain got it on stdin), `brain-replied {call, attempt, reply, ok, error?,
took_ms}` (stdout as it gave it, capped at 256 KiB), `conducted {call, action, outcome}` (one per
action: performed, or `not performed: <the rule's refusal>`), `asked {question, blocked?}`,
`resumed {by}`. A brain call is preceded by a `round` record: it counts as a round.
*(polish)* `brain-asked`'s `trigger` may also be `human` (the user's `send` to the conductor,
recorded before it as `posted {from: "user", to: <conductor>, text}`). A failed call's `error`
is one line - the exit status and the last non-empty line of its stderr - followed by `(its
whole stderr: <path>)` when it wrote any; the file is
`<config>/workspaces/<id>/runs/<run id>/brain-<call>-<attempt>.stderr`.

*(polish)* A message's `typing` lasts from its paste to its confirmation; one whose agent runs
`report` after its Enter is settled `delivered` with the report (note `it reported after the
Enter`). The brain's roster counts as `inbox` only messages not yet submitted: `undelivered`,
and `typing` before their Enter.

### Error codes

`refused`, `unknown-credential`, `protocol`, `not-found`, `invalid`, `exists`, `team-invalid`,
`not-running`, `unsupported`, `needs-terminal`, `failed`, `io`, `going` (the daemon has begun to
stop; see the hello). Scripts may match on them. Every
error has the message, and where there is one, a hint and the exact next commands (never
repeating the hint). `refused` is a scope rule saying no, and its message names the rule; a
name that does not exist is `not-found`, never `refused`. Every `refused` is written to the
daemon's log with who asked and the rule. A second run while one goes is `exists`; stopping a
run that ended is `not-running`. `wait` timing out is not an error (its reply says
`timed_out`; `pondlet wait` exits 5).

## Streams

Six requests turn the connection into a stream for good, right after their `ok` reply
(`preview` was added at step 6, `mod-panel` with `watch` at step 6, mods, `screen` at step 7).

**`subscribe`** — the daemon pushes an event whenever something on a subscribed topic changes:

```json
{"t":"event","topic":"agents"}
{"t":"event","topic":"board","workspace":"ws-7qk2m9xb"}
{"t":"event","topic":"reports","workspace":"ws-7qk2m9xb"}
{"t":"event","topic":"runs","workspace":"ws-7qk2m9xb"}
```

Events carry no data: they say "refetch". Repeats a slow reader has not read yet are coalesced.
An agent's or a mod's subscription is told of events of its own workspace and of those that name
none (a topic alone; what it then reads is decided by its scope), never of another team's.
The client sends nothing more; closing the connection ends the subscription (the daemon notices
at once, not on a timer). Nobody polls: `ls --watch` and `status --watch` are this plus a
refetch per event.

**`follow-log`** — `{"t":"log","line":"…"}` per daemon log line, until the client closes. *(step 7)*
The reply is `{"log": <path>}`. The user's alone: the log is every workspace's (mods' stderr, the
conductor's reasons, refusals). A follower that stops reading is held to 1,024 lines: past them
lines are skipped, and when it reads again one line says how many (`(N log line(s) skipped: this
follower fell more than 1024 lines behind)`) - the daemon's memory does not grow with it.

**`attach`** — the agent's terminal:

| Direction | Frame |
|---|---|
| daemon → client | `{"t":"out","data":"<base64>"}` (the first one is the recent output, replayed), `{"t":"exit","exit":{code,signal,killed}}` when the program ends, `{"t":"end","reason":"…"}` when the stream ends otherwise (detached, the daemon stopping, the client too far behind) |
| client → daemon | `{"t":"in","data":"<base64>"}`, `{"t":"resize","cols":…,"rows":…}`, `{"t":"detach"}` |

Attaching sets the agent's terminal to the client's size - as every size a client sends, clamped
to 2-1000 columns and 2-500 rows, the page's `resize` limits, so no client can make a screen of
billions of cells - and counts as the user having seen the
agent (`done` → `idle`); typing answers a held `blocked`. `pondlet attach` detaches on Ctrl-]
(`0x1d`), which is not sent to the agent.

**`preview`** *(step 6)* — the agent's terminal output, for a screen that shows it without
attaching (the TUI's `terminal` panel). The reply is `{"agent","terminal","cols","rows"}`: the
terminal's size, which the output is drawn for. Then:

| Direction | Frame |
|---|---|
| daemon → client | `{"t":"out","data":"<base64>"}` (the first one is the recent output, replayed), `{"t":"resized","cols":…,"rows":…}` before the output drawn for a new size (someone attached), `{"t":"exit","exit":null}` when the program ends, `{"t":"end","reason":"…"}` when the client fell too far behind |

Unlike `attach` it does not resize the terminal, takes no input, and is not "seen" (design 5.2:
a wall of previews is not a person looking at each agent). The client sends nothing and closes
the connection to stop; the daemon notices at the next output, or within 30 s of quiet - so an
idle preview costs the daemon one wake per 30 s. The TUI interprets the bytes with
`pondlet_term::screen::Screen`, so an agent's escape sequences never reach the user's terminal.

**`mod-panel`** with `watch: true` *(step 6, mods)* — a mod's panel, for a screen that shows it
(the TUI's `<mod>/<panel>`, the page, `pondlet mod panel`). The reply is the `PanelView` as it
is; then `{"t":"panel","panel":PanelView}` each time it changes (a run starts, a run ends). The
stream is what "looked at" means: while at least one is open, a panel with `refresh =
"interval:N"` runs every N seconds (and once at opening if it never ran or is older than N);
with none open there is no ticker and nothing runs. The client closes the connection to stop;
the daemon notices at once. *(step 12)* The one frame a client sends is
`{"t":"resize","cols":…,"rows":…}`: it shows the panel at a new size. The panel runs with
`COLUMNS` and `LINES` of the largest of its watchers (each dimension on its own; 80 × 24 for a
watcher that said none); when the widest width is no longer the one it last ran at - a watcher
resized, came or went - it runs again once, after the width has held for 800 ms and after a run
going ends. Rows alone run nothing. To refresh, send `mod-refresh` on another
connection. A stream on a panel whose mod is not installed (or cannot run) stays open, its
`problem` saying why; after a `mod-reload` it is sent the panel's new state, and runs once the
mod can.

**`screen`** *(step 7)* — the agent's terminal as the daemon's screen model sees it, for a
client with no terminal emulator (the page). The reply is `{"agent","terminal","cols","rows"}`.
Then:

```json
{"t":"screen","cols":80,"rows":24,"full":true,"cursor":[3,12],"lines":[[0,[["plain"],["red",1],["完成",null,"#0102ff",65]]],[1,[]]]}
{"t":"screen","cols":80,"rows":24,"full":false,"cursor":[4,0],"lines":[[3,[["$ ls"]]],[4,[]]]}
{"t":"exit","exit":null}
```

A row is a list of runs; a run is `[text, fg?, bg?, flags?]` with trailing defaults left out. A
colour is `null` (the terminal's own), 0-255 (the 256-colour palette, 0-15 the named colours),
or `"#rrggbb"`. `flags`: bold 1, dim 2, italic 4, underline 8, inverse 16, strike 32, wide 64
(each character of the run takes two cells). The first frame, one after a resize and one after
the client fell behind are `full`; the others carry only the rows that changed since the last
frame sent. A resize sends its full frame at once, whether or not the program draws itself
again, with the screen's content kept as a terminal keeps it (rows cut or padded at the right;
rows off the top when the cursor would fall below the new bottom). `cursor` (`[row, col]`) is absent while the program hides it. Frames are composed
when they can be sent, at most one per 16 ms per terminal, so a flood sends the latest screen,
not a backlog. It does not resize the terminal and is not "seen"; like `preview`, an idle stream
costs the daemon one wake per 30 s of quiet. `exit` / `end` end it.

**A `wait` request** is answered when its report arrives, not polled for: the request's own
connection sleeps on the daemon's change signal, which every report and authoritative state
change raises. Its reply is an ordinary `reply`; no frame was added.

## The page's WebSocket *(step 7)*

The page (design 6.6) speaks this protocol over one WebSocket at `ws://127.0.0.1:<port>/ws`
(signed in, same `Origin`), one JSON message per text frame: `hello` first (no token - the page
is the user), then `req` frames, answered by `reply` frames, handled by the same code as the
pipe's with the user's scope. *(review)* The page's hello carries its session's secret:
`{"t":"hello","protocol":1,"client":"pondlet-page/…","secret":"<64 hex>"}`, the body of the
sign-in's `200`. A hello without it, or with one no session of the socket's cookie holds, is
answered `refused` (`unknown-credential`) and the socket closed with 1008: the cookie alone
(which a browser sends to every port of the host) opens nothing. A socket that sends no hello
within 10 s is closed. Several streams share the socket: each frame of a stream has
`"s"`, the id of the request that opened it, and the page sends `{"t":"cancel","s":<id>}` to
end one. *(review)* A request whose `id` is that of a stream still open is refused (`invalid`);
the stream goes on, and its `cancel` still ends it. `subscribe`, `follow-log`, `screen` and *(merge)* `mod-panel` with `watch` are streams
there; `follow-log` begins with the log's last 200 lines, and a `mod-panel` stream's frames are
`{"t":"panel","panel":PanelView,"s":<id>}` (cancelling it ends the watch, as closing the pipe
does; *(step 12)* `{"t":"resize","s":<id>,"cols":…,"rows":…}` says a new size, as on the pipe).
*(step 12)* `mod-run` is answered when its command ends, on a thread of its own: replies to the
page's later requests may come before it (the page matches replies by `id`), and at most 4 run
at once per page (`exists` past that). A token in the page's `hello` is refused (`unknown-credential`) and the socket closed:
neither an agent's nor a mod's credential can make the page anyone but the signed-in user. `attach` and `preview` are `unsupported` (a page watches with `screen` and
types with `send-raw`), and so are `page-start` / `page-stop`. A page that does not read for
5 s, or falls 4 MiB / 4,096 frames behind, is closed (1008 for the latter) and reconnects for
the current state. `page stop` and the daemon stopping close every page with 1001.

## The daemon's files

- `<config>/serve.json` — the state file (pid, endpoint, version, log path, start time,
  on-demand). Written once the endpoint listens; removed when the daemon exits. Never used for
  liveness: `serve status` connects, and a state file nothing answers for is stale (exit 4,
  removed, and said so). It - and on Unix the socket - is removed only when provably stale: under
  the daemon lock (a daemon holds it from before it writes either file until it exits; a lock
  someone holds means a daemon is starting or stopping, and nothing is removed: `serve status`
  says `starting`, exit 3) and only while the state file is still the one read before the failed
  connection.
- `<config>/serve.log` — the log, rotated to `serve.log.1` at 1 MiB.
- `<config>/run/serve.lock` — held by the daemon for its life.
- `<config>/workspaces.json` — every workspace the daemon has brought up (id, folder, name).
- `<config>/workspaces/<id>/board.md` — the board (at most 256 KiB).
- `<config>/workspaces/<id>/events.jsonl` — every agent state change, rotated to
  `events.jsonl.1` at 1 MiB.
- `<config>/run/page-open.html` — while the page is served, the file that opens your browser
  with a sign-in key (yours alone; removed at sign-in, when the key expires and at `page stop`).
- `<config>/workspaces/<id>/mail.jsonl` — every message and report and each status change,
  appended (records in `pondlet_core::mail`); what survives a restart.
- `<config>/workspaces/<id>/runs/<run>.jsonl` — a run's log.
- *(step 9)* `<config>/workspaces/<id>/hooks/<agent>/` — what the daemon hands one agent's run
  through its CLI's per-run door: `claude-settings.json`, `droid-settings.json`,
  `gemini-system-settings.json` or `qwen-system-settings.json`. Rewritten at each start of the
  agent; nothing is ever written into the user's own settings.

## Versioning

The protocol is still 1. Every step since 3 has only added:

- step 4: requests, topics and optional fields; no frame changed;
- *(step 5)* optional fields (`WorkspaceView.run`, `RunView.question`, `RunView.consulting`,
  `SendData.finish_of`, `Wakes.conductor`, `Wakes.brain_calls`), run-log record kinds, the
  `blocked` run state and the `for-conductor` mail status;
- *(step 6)* one request (`preview`) and one frame (`resized`), which is sent only on a
  `preview` stream - so no client that does not ask for a preview ever sees it;
- *(step 9)* one request (`hook`), which only an agent's credential may make, and the optional
  `AgentView.hooks`;
- *(step 6, mods)* five requests (`mod-list`, `mod-run`, `mod-panel`, `mod-refresh`,
  `mod-reload`), one frame (`panel`, sent only on a `mod-panel` stream), one scope kind (`mod`,
  given only to a mod's own credential), the refusal rules `permission` and `workspace`, and
  five optional `Wakes` fields;
- *(step 12)* one request (`layout-apply`, the user's), optional arguments (`mod-panel`'s
  `cols`/`rows`), optional fields (`PanelView.cols`, `.rows`, `.runs`, `mod-list`'s `keys`,
  `layouts`' `templates`), and the client's `resize` frame also on a `mod-panel` stream (a
  daemon from before ignores it; a client from before sends none and counts as 80 × 24);
- *(wp23)* one request (`run-let-through`), one optional argument (`run-stop`'s `reason`),
  optional fields (`RunView.waiting_on`, `RunView.held`, the `resumed` record's `how`), one
  run-log record kind (`held`) and the refusal rule `top-agent`.

A step-3 client and a later daemon understand each other's frames; an older client simply
cannot ask for what it does not know. The TUI *(step 6)* is an ordinary client: `subscribe`
(`agents`, `workspaces`, `board`, `reports`, `runs`) and a refetch of exactly the topic and
workspace an event names, one connection for its requests, `follow-log`, `preview` per agent
on show (never for the built-in top agent, which has no terminal), and `attach`.

The protocol version changes when a frame or a request changes incompatibly. Adding an optional
field does not change it; both sides ignore fields they do not know (serde's default). A client
and a daemon of different versions refuse each other at the hello with `protocol`, whose next
command restarts the daemon.
