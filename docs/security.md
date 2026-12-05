# Trust boundaries

What protects what, in one place. In short: **your OS account is the boundary.** Everything
pondlet checks inside it - scopes, mod permissions - is a guardrail for programs that cooperate,
because every agent and every mod command runs as you.

## The daemon

- The daemon listens on a named pipe (Windows) or a Unix socket that only your OS account can
  open: on Windows the pipe admits your user's SID alone and refuses remote clients, and a client
  checks that the server runs as its own user before sending anything; on Unix the socket's
  folder is `0700`, the socket `0600`, and the daemon checks each peer's uid - and a client
  checks, before it sends anything (its credential, a message, keystrokes), that the folder is
  its own user's and `0700` and that the peer runs as its own uid, since the fallback folder in
  `/tmp` has a name another local user could take first. (That client check is type-checked for
  Linux; it has not been run on Unix.) The details are in [ipc.md](ipc.md#the-endpoint).
- **What the Windows check does not cover: integrity levels.** A client checks the pipe server's
  user, not its integrity level. A low-integrity process of the same user (a sandboxed browser
  tab's renderer, say) cannot open the daemon's pipe - the pipe has no label that lets it write
  up - but it can create a pipe of the same name before the daemon starts: the daemon's start
  then fails (`exists`), and your commands would talk to that process, sending it what they send
  the daemon, an agent's `PONDLET_TOKEN` among it. Comparing the server's integrity level with
  the client's would close it; it is not done, because it is not certain what the right rule is
  for an elevated client and a medium daemon. Code that can run as you at low integrity is
  already inside your account; see "What a scope is not" below.
- No network port is opened except the [page](#the-page)'s, on loopback, while you serve it.
- One daemon serves one config directory. Tests and experiments use their own
  (`PONDLET_CONFIG_DIR`), and with it their own daemon.
- On Unix the config directory itself is `0700` and the files pondlet writes in it `0600`: mail,
  run logs (with the conductor's prompts), the board and the daemon's log are yours alone. An
  existing directory that is more open is tightened when a command first needs it; one that
  belongs to another user is refused. On Windows the files take your profile's permissions.

## Scopes

Every request is decided by the caller's scope ([concepts.md](concepts.md#scopes-who-may-do-what)):

- **You** (no credential): everything.
- **An agent** (its `PONDLET_TOKEN`): control flows down, reports flow up. A privileged agent acts
  on the agents below it only, never on itself, its parent or its siblings. Operating the team -
  `up`, `down`, raw input, `attach`, stopping the daemon, following its log through the daemon -
  is yours alone. The log itself is not protected: anything running as you can read the file,
  agents included, and `pondlet serve logs` (`-f` too) works in an agent's terminal. A
  credential no running agent holds is refused at the first message, and a connection whose
  credential stopped being valid (its agent ended) is closed at its next request. An agent's
  subscription hears of its own workspace only. `agent add --like` copies only an agent below
  the caller and never a channel right the caller lacks (the copy rule).
- **A mod's command**: only its manifest's permissions, only in the workspace it runs for.

Every refusal names the rule and is written to the daemon's log with who asked
(`pondlet serve logs`).

**What a scope is not:** an agent's process runs as you. One that drops its `PONDLET_TOKEN` and
connects without it is, to the daemon, you. Scopes stop an agent that follows its instructions
from overreaching; they do not contain one that is hostile. (Tying a connection to the terminal
it comes from would make them a boundary; that is not built.)

An agent also inherits the environment of the command that started the daemon. Do not start
the daemon from a shell holding secrets you would not give every agent.

## Agents

- An agent is exactly the command line in the team file, run without a shell, in a folder inside
  the workspace.
- Text typed into an agent's prompt has its control characters removed, so a message cannot
  carry an escape sequence or end a bracketed paste early.
- Text from agents is escaped before the TUI draws it and inserted as text on the page; the CLI
  escapes it too where it prints it (`reports`, `status`, `board show`), as it does a mod's
  failure line in `mod run` and `mod panel`.

## Hooks

- pondlet never edits your settings files - global, project or local - to install hooks. It hands
  each run a file in its own config directory through the CLI's per-run door
  ([state-sources.md](state-sources.md#hooks)); a settings flag of your own is read and merged,
  never written.
- A hook sets only its own agent's state: the credential names the agent.
- `pondlet hook` never blocks or steers a turn: it exits 0, prints only the tool's neutral answer,
  and gives up after 2 seconds.

## Mods

- **Installing is the decision.** The install screen shows every command line the mod can run on
  each platform and every permission; nothing runs at install, and event hooks stay off until you
  turn them on ([mods.md](mods.md#installing-is-the-trust-decision)).
- A mod is copied, never linked, and its files are compared with what you installed (a SHA-256
  of every file's path, executable bit, size and contents) before every run - an action, a panel
  and each event; a changed mod is not run. The check is made when the command starts: a file
  changed during the run, or one its interpreter loads from elsewhere, is not seen by it
  ([mods.md](mods.md#running)).
- An event hands a mod what an agent or you wrote (a report's text, a run's task, an agent's
  message) only when it holds `read`.
- Reinstalling or updating a mod keeps its event hooks on only when nothing of it changed: any
  change to its files turns them off until you turn them on again.
- A mod's credential carries only its declared permissions within one workspace, and no permission
  reaches `up`, `down`, raw input, `attach`, the page's sign-in, your layouts, or installing mods.
- **Not a sandbox:** a mod's commands run as you and could ignore their credential. The
  permissions govern requests to the daemon, not your files: whatever it holds, a mod's command
  can read and write what you can, and the `pondlet` commands that only write files (`layout
  apply`, `init`, `mod new`) work under its credential. Install only what you would run yourself.
- `owner/repo` is cloned over HTTPS from GitHub at a ref, with git's terminal prompt turned off (a
  credential helper you configured can still ask); the commit is recorded. There is no signature
  and no registry.

## The page

- Loopback only (`127.0.0.1` and `[::1]`); no flag listens elsewhere.
- A one-time key (in the address's fragment, 60 seconds, single use, from the system's random
  source and nothing else) is traded for an `HttpOnly`, `SameSite=Strict` session cookie and a
  second secret, both held in the daemon's memory. The page keeps the secret in its origin's
  storage and must say it in its WebSocket's first message.
- Why: a browser sends the cookie to every port of `127.0.0.1`, so a server on any other
  loopback port your browser visits (another user's, a dev server, one an agent started) can
  hold it. The cookie alone gets the page's static files and the `/session` probe; its
  WebSocket is refused. Such a server can still sign your browser out (by setting a cookie of
  the same name over yours) and can hold the connection places kept for signed-in browsers;
  it cannot read or do anything as you. [page.md](page.md#what-it-refuses) says what holds.
- The `Host` header must name loopback (against DNS rebinding); a WebSocket upgrade and every
  change need a matching `Origin`; there is no CORS.
- Connections without a session have a budget of their own, so however many such a client
  holds, a signed-in browser still gets in; refusals are logged at most 20 a minute, then
  counted.
- The file that opens your browser holds the key: readable by you alone (mode 0600 on Unix, an
  owner-only access list on Windows), removed at sign-in, when the key expires and at
  `page stop`.
- A strict content security policy, no framing, no resource from another origin.
- No agent's or mod's credential is accepted on its socket.
- [page.md](page.md#what-it-refuses) has the table.

## What pondlet keeps

Everything is under your config directory and the workspace: mail and reports
(`mail.jsonl`), run logs (including a brain's prompts and replies), the board, the daemon's log.
Agents are told never to put a secret in a report; if one does, it is in those files.
