# Roadmap

What should be built next, in order. Finished work leaves this file; its record is the
development changelog. The design this follows is `docs/design/2026-12-04-pondlet-design.md`.

pondlet is pre-alpha. The source is public; no release is published yet (see "The first
release" below).

## Build order

| Step | What | State |
|---|---|---|
| 1 | Scaffold; core: the team file and its validation (agents, the top agent, hierarchy, channels, wires, workflows), workspace store, state machine, event bus, board, the scope rule | built and accepted |
| 2 | Adapter traits and the raw launcher; the built-in PTY backend | built and accepted |
| 3 | The `serve` daemon, IPC and scopes; `serve start/status/stop/restart/logs`, `init`, `up`, `down`, `ls`, `status`, `attach`, `send`, `report`, `board`; the state sources read from a terminal's own output (OSC 7501, activity) and bracketed-paste tracking; the performance benchmarks | built and accepted; protocol in `docs/ipc.md` |
| 4 | Topology at run time: inbox and the delivery rule, channels, wires, hierarchy enforced, `agent add/rm/stop/start`, `wait`, `reports`, `peek`; workflow runs: `run`, `run status/stop/log`; and what operating step 3 by hand turned up | built and accepted (snapshot tag `step4-accepted`, a tree, not a commit); protocol additions in `docs/ipc.md` |
| 5 | The top agent, two ways: the skill (`skill install/print`) for any agentic tool, and the built-in conductor; and what operating step 4 by hand turned up (local times, what a channel post says, an agent that ends at once) | built and accepted (snapshot tag `step5-accepted`, a tree, not a commit); protocol additions in `docs/ipc.md` |
| 6 | The terminal UI; layouts; mods | built and accepted (snapshot tag `step6b-accepted`): TUI and layouts, then mods; decisions in design 6.5 "As built", permissions in 6.1, protocol additions (`preview`, `resized`, `mod-*`, `panel`, the `mod` scope) in `docs/ipc.md` |
| 7 | The page, drawn from the same layouts; operated end to end in Chrome | built and accepted (snapshot tag `step7-accepted`): built beside mods, merged with them, and operated in Chrome on the merged tree; decisions in design 6.6 "As built", the page's requests for mods in 6.1, protocol additions in `docs/ipc.md` |
| 8 | `graduate --to kt`, pinned by golden files against KohakuTerrarium's loader | built and accepted (the real KohakuTerrarium 2.2.0 loader accepts its packages) and merged; the mapping and what step 8 corrected are in design section 8 |
| 9 | Hook state sources, installed per run and never in a user's global settings; the alc launcher; the pairmux backend | hook sources, `pondlet hook` and the alc launcher (9a) built and accepted (snapshot tag `step9a-accepted`), checked only against stubs that follow each CLI's documentation; the pairmux backend deferred (see Next) |
| 10 | Official layout templates, mod examples, documentation | built and accepted (snapshot tag `step10-accepted`): four layout templates (`layouts/`), four example mods and four example teams (`examples/`), the user documentation (`docs/`) held to the code by `tests/docs.rs` |
| 11 | What a new user's first hour turned up: an agent is told its role when it starts; an agent can always find `pondlet`; the wrong, misleading or missing messages found while writing the documentation | built and accepted (snapshot tag `step11-accepted`): the briefing (design 6.2), `PONDLET_BIN` and the agent's `PATH`, the nineteen first-hour fixes, and a daemon that was killed no longer looking like one for a moment; operated in Chrome on the merged tree |
| 12 | The page and the TUI level with each other: a mod's panel command knows its width, `ansi` panels keep their colours on the page, mod actions and their key bindings on the page, templates in the page's layout chooser, an open TUI following a layout change at once, `send --channel` | built and accepted (snapshot tag `step12-accepted`): `mod-panel` carries the viewer's size and the panel runs at the widest watcher's (`COLUMNS`/`LINES`, 80x24 with none, rerun 0.8 s after the width settles); the daemon hands `ansi` panels to the page as styled runs; `M` and `keys.toml` on the page through `mod-run`; the chooser's templates group and the user-only request `layout-apply`; the TUI re-reads the active layout on a `workspaces` push; `send --channel`. Found in acceptance and fixed: everything `ls`, `status`, `reports` and `run status` print keeps to the width - one-line summaries cut after a whole word against the room their prefix really leaves, detail fields wrapped under their value, table rows cut when the fixed columns alone do not fit; the documentation's console samples regenerated from the binary |
| 13 | The page in every window: a screenshot tool kept in the repository (themes, seven window sizes, the main views), the light theme, a 360 px and a short window made right, and the wide-screen pass of Next 6 (one root size that grows with the window, type and spacing in `rem`, terminals scaled up to 1.5x, a readable measure for prose) | built and accepted (snapshot `step13-accepted`) |
| 14 | The fixes from the review of the whole tree (three read-only reviewers, 32 findings): the page's session no longer rests on a cookie that every loopback port receives; the screen model cannot be panicked by an agent's output; a torn `mail.jsonl` line no longer breaks `up`; event hooks get the integrity check before every run and the digest becomes SHA-256; the loop guard's rule; start, stop and scope gaps in the daemon | built and accepted (snapshot `step14-accepted`) |
| 15 | The fixes from the audit of the documents against the binary (24 findings): `deliver = "unconfirmed"` presses Enter into a program that echoes what is typed, and a waiting delivery is tried again by itself; `mod update` turns event hooks off when a mod's files changed; the `review-team` template's lead may do what its role text tells it to; and the documents' wrong facts | built and accepted (snapshot `step15-accepted`) |
| 16 | The top agent steps in on a loop (the owner's decision of 2026-12-05: keep the loop rule, let the top agent deal with it): the loop guard holds the message instead of ending the run, the run waits on the top agent (an agent CLI told through its prompt, the conductor through a `loop` trigger), which lets it through once (`run let-through`), sends another instruction or stops the run (`run stop --reason`); the person when it cannot or does not, within a bound; shown in `run status`, `run log`, `ls`, the TUI and the page (design 6.3, 6.4) | built and accepted: operated by hand with three shells standing in for agents (the top agent lets a loop through once, the same loop again goes to the person, a worker is refused, a silent top agent's run goes to the person after the bound and finishes once the person lets it through) |
| 17 | What the first run with a real Codex CLI turned up (2026-12-05), and what a public repository needs: an agent's program is found the way a Windows shell finds it (`run = ["codex"]` failed with os error 193 where a folder on `PATH` holds both an extensionless script and `codex.exe`); a `.gitattributes` so a clone on Windows gets the bytes the tests compare; a held run's lines in `run status` read as sentences; Codex's `notify` arriving twice after one turn ended the turn twice (the repeat fired the agent's wires with the briefing's reply), so a turn end with the turn id of the last one applied is heard and not applied; and what the second run with the real Codex turned up: Enter is pressed only once the agent's screen shows the typed text (an Enter chose Codex's "Update now"; under load the text stayed in Codex's input line), a text not shown within 10 s is left unsent and the person told, nothing is typed into a terminal without bracketed paste, Codex is started with `-c check_for_update_on_startup=false`, an agent whose hooks never speak is said to be so after 30 s, and Codex's thread-title turn (a second `notify` with `{"title":"…"}`) is not taken for the agent's | built and accepted (2026-12-05): the gate, and a run with the real Codex CLI 0.174.0 through a team file that says `run = ["codex"]` (two agents, one with hooks and one with `hooks = "none"`: both started on Codex's prompt, each message was typed, submitted and answered as asked) |

Steps 5, 6 (TUI and layouts) and 8 were built side by side from `step4-accepted` and merged
three-way into this tree; so were the polish package (both halves) and step 9a (built from
`step5-accepted`, merged onto `polished-568`).

**Now:** nothing is being built in this tree (stage wrap-up, 2026-12-08). `main` is `648091a`,
green in CI on Windows, Linux and macOS. The documentation site is live from `docs/` at
<https://treeleaves30760.github.io/pondlet/>; the website (`../pondlet-website`) is live at
<https://pondlet.treeleaves30760.com> and is still being worked on. The owner answered the open
questions on 2026-12-05 and 2026-12-07: the decisions made while they were away stand, the
source is public (no release yet: see "The first release"), Codex may be started for simple tests (since 2026-12-08
also in a temporary folder outside the workspace), and the website has its own repository.

**Last: step 17** (accepted) - what two runs with the real Codex CLI turned up. The one that
matters most: Enter is pressed only once the agent's screen shows the text pondlet typed. The
old rule pressed it after a pause whether or not the text had arrived, and on 2026-12-05 that
Enter answered Codex's update prompt with its default and upgraded the installed Codex. Before
it, step 16 (accepted): the top agent steps in on a loop.
Not seen: an agent CLI as top agent acting on the notice by itself (stand-in shells were typed
into by hand), and the conductor path outside the tests.

**Before it: step 15** (accepted) - an audit of every document against the built binary
(24 findings; no command or flag was documented and missing) and its fixes. `deliver =
"unconfirmed"` now presses Enter into a program that echoes what is typed and tries a waiting
delivery again by itself (seen with two real shells: the briefing goes in after `up` with no
`send`, two messages arrive as two lines); `mod update` turns a mod's event hooks off when its
files changed; the `review-team` template's lead may do what its role text says, and a test
brings every example team up and has each agent do so; nineteen wrong facts in the documents
are corrected against the binary.

**Before that: step 11** (accepted) - the gaps found by using the product as a new user
would. Each time the daemon starts an agent's terminal it puts a **briefing** in the agent's
inbox: its role, where it sits in the team, how to report (`brief = false` turns it off; no
role, no briefing; never for the conductor). The turn spent on it fires no wire, counts no
round, is no report and wakes no brain; a mod sees it as a message with `briefing: true`.
`PONDLET_BIN` is always set, and the daemon's folder goes in front of an agent's `PATH` only
when the first `pondlet` on it is not the daemon's own. Channel targets are written `"#name"`
wherever a command is shown (single quotes are not quotes in cmd.exe). `mod update` repairs an
edited copy; `mod remove` while a mod's command runs drops what is queued first; the mod event
`message.undelivered` is now `message.queued`; an open page learns of layouts added or removed;
`status <agent>` counts the whole workspace; three tests scan every user-facing string. A
process counts as gone only when its handles are (Windows), so `serve status` right after a
forced stop says "not running" instead of failing.

**Before that: step 10** (accepted). Templates are a separate origin: not in the
`L` cycle until `layout apply <template>` copies one into the user's layouts; `tui --layout
<template>` tries one without copying. `@root` is a terminal panel's "the top agent".
`pondlet mod context` gives a mod's command its context without parsing JSON in a shell. The
example teams are also `pondlet init --template <name>`.

**And before that: the page, merged with mods** (accepted). The page's nine requests
are classified for mods (design 6.1: a mod may make none of them but `team` with `read` and
`screen` with `screens`); the page's socket refuses any credential; a `<mod>/<panel>` on the
page is a watched `mod-panel` stream, drawn as text, pushed on every refresh and `mod-reload`.
The page offers no mod actions (`M`) or key bindings (design 6.6, item 5).

**Earlier: the step 9a merge.** Merged in this tree, uncommitted: hook state sources,
`pondlet hook`, the team file's `hooks` key and the alc launcher, made to work with what was
built beside them - a hooked worker under the conductor asks the brain at its turn's end, once,
and only if no wire took the turn (design 6.3); a hook's turn end settles a submitted message
through the same settle as a report; the TUI says `state from hook` and, when there is room,
why an agent has no hooks; `m` on the conductor writes to its brain during a run.

**Next**, in this order where one depends on another:

1. **The real-CLI checks of each hook door** - *Codex was checked on 2026-12-05 (0.171.0 and
   0.174.0, two agents: the `notify` door sets `done`, a team without hooks reads Codex's own
   terminal signals, messages are typed and submitted, the answers are the ones asked for,
   Codex's own settings file is byte for byte as before). Not seen yet with a real agent: a
   briefing under the new Enter rule, `pondlet report` called by Codex itself, a wire, a
   workflow, and the "typed, not sent" path (stand-ins only: no real prompt was provoked on
   purpose).* The other tools remain:
   only the owner can run them (they start a real
   agent CLI and spend its quota): per tool, the hook fires, `pondlet hook` exits 0 quietly, the
   turn is not altered, and the final message arrives (see "Still to find out").
2. **The hands-on TUI check in a real terminal**: `pondlet tui` operated by a person in Windows
   Terminal and a classic console window (so far only driven through ConPTY by the tests).
3. **What the page has not been seen under** (see "Still to find out"): step 13 made the light
   theme, a 360 px and a short window right, but every size other than 2560 x 1271 was seen
   only in headless screenshots. Still to do by a person: a real phone and touch, a browser
   other than Chrome, a screen reader, IME input.
4. **Fetch a real mod from GitHub once** (`pondlet mod install owner/repo@ref`): the tests use a
   local repository through a debug-only override, so the `https://github.com/` path itself has
   not been run. Only the owner can decide to touch the network.
5. **The website** is its own repository (`../pondlet-website`, deployed since 2026-12-08). It
   must show the real product; its captures still come from stand-in programs, so a capture of
   a team of real agent CLIs is owed to it now that Codex runs (in a neutral temporary folder,
   the output never edited). The site carries the Traditional Chinese.
6. **The documentation site is live** (since 2026-12-08): VitePress over `docs/` (tooling in
   `docs/package.json`, `docs/.vitepress/`; check with `cd docs && npm ci && npm run check`),
   served by GitHub Pages at <https://treeleaves30760.github.io/pondlet/>;
   `.github/workflows/docs.yml` checks pull requests and deploys `main`. Still to do: the
   site is not in Google Search Console (checked on 2026-12-08: the domain property
   `treeleaves30760.com` there does not cover `treeleaves30760.github.io`). It needs a
   URL-prefix property, verified by a file in `docs/public/`, and then `sitemap.xml`
   submitted; the owner decides whether to add it. Bing Webmaster Tools is still to do too
   (see "Later, noted while building the documentation site"). The documentation is English
   only.
7. **Left open by step 17:** a program that never turns bracketed paste on gets nothing typed
   (every agent CLI pondlet has hooks for turns it on; a plain shell as a team member does
   not): decide whether such a program may opt in by name in its team file. An agent with
   `deliver = "unconfirmed"` that sits on a question with a text field would show the typed
   text, and so get its Enter: nothing prevents it, and `docs/concepts.md` does not say so yet. Gemini CLI's update
   notification (`general.enableAutoUpdateNotification`) is not turned off, and no equivalent
   was found for Claude Code, Qwen Code or Droid. The page's inbox draws a line break inside a
   message as a return glyph with no space around it ("the⏎tests"). The TUI's dim greys are
   under 4.5:1 against its background.
8. **The wide-screen pass on the page is built (step 13) and waits for the owner's eye.** It was
   his to decide and was built while he was away: one root size that grows with the window
   (13.5 to 17 px), lengths in `rem`, terminals scaled up to 1.5x, a readable measure for
   prose. Before and after screenshots are kept; say so if it should be undone or tuned.
9. **The pairmux backend** (the rest of step 9) - **deferred.** Nothing built needs it: the
   built-in PTY backend serves every step so far, the TUI and the page included. pairmux would
   add a separately installed tool and its own server to a team's run, and what it brings
   (pairmux's own terminal sessions and hand-over to a person) is worth judging once the page
   and the TUI, which already let a person watch and type into an agent's terminal, are
   accepted. Independent of everything above; can be built beside it.

## The first release

The owner said on 2026-12-08 that pondlet may be published as a release once it is complete.
What "complete" means is the seven lines below: the coordinator proposed them and the owner
confirmed them the same day, with the version, 0.1.0. Until every line is done, no tag is
pushed and no release is published. The same rule as alc holds: a release only after a run
with a real Codex CLI was found right.

1. **A release pipeline.** A tag builds archives for Windows, Linux and macOS (x86_64, and
   aarch64 for macOS) with checksums and release notes, from the commit CI passed on; the
   version leaves `0.0.1` for `0.1.0`. The way to install it is one that was run from a
   clean machine or runner, not only written down.
2. **The packaged binary walks the getting-started page on all three platforms.** A CI job
   takes the archive it built (not `cargo test`), and runs `init`, `check`, `up`, a workflow
   run to its end, `ls`, `down` with stand-in agents, on Windows, Linux and macOS. This stands
   in for "nobody has operated pondlet by hand on Linux or macOS" as far as a machine can; a
   person's pass there is still wanted and its absence is said in the release notes.
3. **A real Codex team, end to end, on the release candidate:** the briefing under the Enter
   rule, `pondlet report` called by Codex itself, a wire, a workflow run to its end, and the
   page and the TUI watching it (every Codex precaution in the workspace rules applies).
4. **The TUI operated by a person in a real terminal window** (Windows Terminal at least).
5. **`pondlet mod install owner/repo@ref` run once against GitHub itself.**
6. **Every entry under "Still to find out" and "Open questions for the owner" is closed or
   written into the release notes as a known limit.**
7. **The documentation and the website change in the same pass:** an install command that
   works, the version, what "pre-alpha" still means; the website's "no install command: there
   is no release" is revisited; nothing is claimed that the release does not do.

## What steps 5 and 6 start from

Step 4 left these in place for them:

- **The top agent's verbs all exist** (design 6.3's table): `status`, `agent add/rm/stop/start`,
  `send <agent>` and `send '#channel'`, `wait`, `reports`, `peek`, `report`, `run`, `run status`,
  `board set/append`. The skill (step 5) only has to teach them; each has `--json` and examples.
  `wait` exits 5 on a timeout. Free text may start with `-` and may be several words.
- **The conductor's deterministic half runs inside the daemon** (`crates/pondlet/src/daemon/
  runs.rs`): posting at `enter`, finishing at `finish`, `max_rounds` counted per delivery, the
  loop guard, the timeout, "waiting on you". Step 5's built-in top agent adds the brain: it is
  consulted where a run now marks "waiting on you" (a report no wire routes) and when a run
  stalls. A root with `conductor = {…}` is still not started; reports addressed to it go to the
  user until it is.
- **Delivery is one function of data** (`pondlet_core::delivery::gate`) plus the daemon's
  timing; the TUI (step 6) can show its answer as is: `AgentView.delivery` says why mail waits,
  `inbox.undelivered` / `inbox.unconfirmed` are the mail badge.
- **Push topics** for the TUI: `agents`, `workspaces`, `board`, `reports`, `runs`. A run's log is
  `run-log`, a record per line (`RunRecord`); `pondlet::topology::trail_line` renders one.
- **`peek`'s screen model** (`pondlet_term::screen::Screen`) is what a TUI `terminal` panel
  could reuse for a preview without attaching.
- **What is still guessed:** for an agent without hooks, a wire carries what the agent passed
  to `report` (with hooks, the turn's final message - step 9). Agents added at run time are not
  persisted.

## What steps 6 to 9 start from (left by step 5)

- **The conductor is in the daemon** (`crates/pondlet/src/daemon/conductor.rs`). A run's view now
  carries `question` (what it waits on the user for), `consulting` (the brain is thinking) and
  the state `blocked`; `WorkspaceView.run` is the run going, so a TUI header or the page can say
  "waiting on you" without a second request. The `runs` topic is pushed on every change of it.
- **The built-in top agent has no terminal.** It is in `agents` with `running: false` and a note
  starting with `protocol::CONDUCTOR_NOTE`; a `terminal` panel must not offer to attach to it.
- **Run-log records** `brain-asked`, `brain-replied`, `conducted`, `asked`, `resumed` exist;
  `pondlet::topology::trail_line` words them. A `RunRecord` match must handle them.
- **Local time:** `pondlet::localtime::local(ms)` gives the wall clock and zone of an instant;
  anything printed for a person uses it, JSON keeps UTC milliseconds.
- **An ended agent's last screen** is kept by the PTY backend (`PtyBackend::final_output`, the
  last 64 KiB of the 32 terminals retired last); `peek` and `status` use it.
- **Struct literals:** `WorkspaceView`, `RunView`, `SendData` and `Wakes` gained optional fields;
  code that builds them with a literal (a golden-frame test, say) adds `run: None`,
  `question: None, consulting: false`, `finish_of: Vec::new()`, or `..Default::default()`.
  `Start::Conductor` gained `timeout`.
- **Graduation (step 8):** a conductor's `brain` and `timeout` have no KohakuTerrarium
  counterpart; its `role`/`role_text` is what becomes the root's system prompt. (Merged:
  `GRADUATION.md` reports both as lost.)

## Later, noted while building the documentation site

- **The documentation is English only.** A Traditional Chinese edition would be a second set of
  pages (VitePress `locales`, served under `/pondlet/zh-TW/`) kept in step with the English by
  hand; `tests/docs.rs` holds only the English to the code. The marketing site carries the
  Traditional Chinese for now. Decide whether the documentation should, and who keeps it current.
- **`robots.txt` at `/pondlet/robots.txt` is not read by crawlers**: they read it only at a
  host's root, and `treeleaves30760.github.io` has no site of its own (its root answers 404,
  which crawlers take as "everything allowed"). The sitemap must be submitted by hand (Search
  Console, Bing Webmaster Tools). If a user site `treeleaves30760.github.io` with a custom domain
  is ever made, GitHub redirects every project site to that domain, and the documentation's
  canonical URLs and sitemap would then name the wrong host: change `SITE` in
  `docs/.vitepress/config.mts` in the same pass.
- **The marketing site is linked before it is live.** The documentation's header, footer and
  JSON-LD, and `README.md`, name <https://pondlet.treeleaves30760.com>, which did not answer on
  2026-12-07.
- **`npm audit` reports esbuild 0.24.2 or older** (GHSA-67mh-4wv8-2f99, moderate), through the
  Vite 5 that VitePress 1.6.4 uses: it concerns `vitepress dev`'s development server, not the
  built site, which is static files. VitePress 2 is still alpha; move to it once it is stable.
- **Text that GitHub hid, found by the site's build:** `"<top agent>"` in `tui.md` and
  `troubleshooting.md`, and two notices in `troubleshooting.md` whose inner code span closed on
  the wrong run of backticks, were read as HTML tags (GitHub drops them; VitePress fails). Fixed
  in markup only. A `tests/docs.rs` check that no `<word>` stands in prose outside code would
  keep it so; not added (no Rust in that package).
- **The site's 404 page is drawn by script** (VitePress renders it in the browser), so without
  script it is blank. It is `noindex` either way.
- **A page without front matter takes its description from its first paragraph** (cut at a
  sentence, 160 characters at most). Rewriting a first paragraph changes the page's search
  snippet; `npm run check` fails a description that is missing, short, too long or repeated.
- **The Codex CLI minimum (0.171.0) is written in two places**, `getting-started.md` and
  `troubleshooting.md`. Raise it in both when pondlet stops working with an older Codex.

## Left by making CI pass on Linux and macOS (branch `wp/ci-green`)

The test suite now passes on Windows, Linux and macOS in CI; what that work found and fixed is
in the changelog. What it left:

- **Nobody has operated pondlet by hand on Linux or macOS.** Only the test suite has run there.
- **A resize keeps the screen without reflow.** The page's screen model now takes a new size at
  once and keeps its content as xterm does (rows cut or padded at the right, rows off the top
  when the cursor would fall below the bottom). Wrapped lines are not re-wrapped to the new
  width, as VTE or Windows Terminal would; a program that redraws on the resize corrects it.
- **During a flood a signed-in browser waits its turn.** No unproven connection younger than
  300 ms (`UNPROVEN_GRACE`) or with a request waiting unread is closed to make room, so when
  every place is young the new connection waits instead of pushing one out. In the test (220
  held sockets and a client opening more as fast as it can) the browser's 12 rounds took
  2.2 s instead of 0.4 s; nothing is refused. If that wait shows up in real use, weigh a
  shorter grace.
- **A failure seen once in many runs is chased with the `repeat` workflow.** Started by hand
  (Actions > repeat > Run workflow, or `gh workflow run repeat.yml -f os=macos-latest -f
  "test=--test topology" -f count=10`). It builds once, runs the test `count` times without
  stopping at a failure, keeps each failing run's output as an artifact, and fails if any run
  failed. Run the whole binary when a test fails only under the load of its neighbours: the
  macOS briefing race failed 1 in 10 that way and 0 in 30 alone.
- **On Windows the other side learns of a shutdown only when the pipe closes.** A
  `Conn::shutdown` now ends this side's reads and writes at once on every platform, but on Unix
  it also tells the peer (it reads end of stream at once). On Windows the peer sees the end only
  when the last handle is closed, which follows as soon as the readers let go of it. Nothing
  relies on the earlier notice so far.
- **A mod's command started as the daemon stops has no test of its own.** A start that came
  after the stop's sweep of running commands now starts nothing (`run_job` looks at
  `stopping` under the registry's lock). Before that, on Unix, such a command outlived the
  daemon. On Windows its job closes with the daemon. The window is too narrow to hit on
  purpose without a test hook. The stop still does not wait for a killed command to be gone
  before the daemon exits: on Unix a kill to the process group is immediate, and on Windows
  the job ends with the daemon.
- **The board write's own time has a bound only in the tests** (p95 1500 ms, against the worst
  seen of 358 ms on GitHub's Linux runner): the daemon does not watch it in use.

## Later, noted while building steps 13 to 15

- **The page's first load has almost no room left in its budget.** 203,625 bytes after step 13
  and 204,543 after step 14, of 204,800 (257 bytes left). The next feature in `web/` must pay for
  itself: split what is rarely needed out of the first load, or decide a new limit with the
  owner. Neither the limit nor its test was touched.
- **Window sizes other than 2560 x 1271 were seen only in headless screenshots** (178 of
  them); a real phone and touch, Firefox, Safari, a screen reader and an input method have not
  been tried at all.
- **A tab in the background does not draw.** A second tab read as empty until it was shown
  (then: 21 rows, live). Older than these steps; worth a look with the hidden-tab work.
- **Unix has run only under the test suite.** The process-group clean-up when an agent exits,
  the `0700`/`0600` config tree, the socket-owner check of the client and the `/proc`
  start-time filter now run in the test suite, which passes on Linux and macOS in CI. Nobody
  has operated pondlet by hand on either; that is still needed before a release.
- **`run-status` hides text by reading sentences.** What an agent may not read is taken out of
  a run's `question` and `reason` by matching the words those are built from (`" reported, and
  no wire routes it: "`, `" posted on #"`); change the wording and the text is shown again. A
  test holds it for now; the view should carry the author and the text as fields.
- **Left open by the review fixes, for the owner:** a mod's action started by a person still
  gets `agent.message` without `read` (only events were limited); `mod update` keeps event
  hooks on when the mod gained nothing, where `docs/mods.md` reads as if it always turns them
  off; on Windows a program running as the user can set a file's times back and, with the size
  unchanged, pass the cached check of a mod's files (the full read at install and update is not
  fooled); no Windows integrity-level check on the daemon's pipe (the risk is written in
  `docs/security.md`); the page's log follower is still unbounded (the IPC one skips lines and
  says how many); `max_agents` stays uncapped by default.
- **Behaviour the fixes changed** (design document updated in the same pass): the loop guard
  is keyed on sender, recipient and text, a person's message is never a loop, and a round is
  counted only once its text was typed; starting a run needs the right to send on the
  workflow's `enter`; an event's text reaches only a mod that holds `read` (so `on-blocked` now
  asks for `read`); mail over the waiting limit (500 messages or 16 MiB an agent) refuses the
  sender; mods installed before the SHA-256 digest are not run until installed again.
- **A browser whose storage cannot be written spends its key for nothing.** The trade succeeds,
  the secret cannot be kept, and the page says the daemon is not answering. Say the real cause.
- **`tm_gmtoff` on 32-bit Linux was reasoned, not compiled** (`localtime.rs` widens it through
  `Into<i64>`); x86_64 Linux and macOS are built and tested in CI, 32-bit Linux nowhere.
- **A refused page socket may end in a reset, not a close with 1008** (a probe saw a reset).
  The page acts on the `refused` frame sent before it, so sign-out is right; the one place that
  reads a close code ("fell behind") would then reconnect by back-off instead of at once.
- **`deliver = "unconfirmed"` has not met a real agent CLI.** It was proven with a stub that
  echoes and with real PowerShell. Its rule cannot tell work that starts at once and prints one
  short burst from an echo (Enter is pressed), nor an echo that keeps redrawing for more than a
  second from work (Enter is not pressed); a full-screen CLI that redraws on every keystroke may
  fall on the wrong side. Only the owner can try one (`docs/troubleshooting.md` says the limit).
- **`mod update` now turns event hooks off whenever the mod's files changed** (the reinstall
  rule; decided while the owner was away). A mod with hooks needs `pondlet mod events <id> on`
  after each update that changed it.
- **Seven of the nine corrected documents were not re-read sentence by sentence by the
  reviewer** (the auditor checked each against the binary; `security.md` and `concepts.md` were
  read in full). A second audit before the website is cheap and worth doing.
- **`serve` commands do not all present an agent's credential.** `serve stop` does; `serve
  logs -f`, `serve start` and `serve status` connect without it, so in an agent's terminal the
  log can be followed and `serve start` sends `keep` (the on-demand daemon stops exiting on
  idleness). Not a hole - a scope is a guard rail, an agent runs as the user (`docs/security.md`)
  - but the rail has a gap. If they are made to present it, `docs/cli.md`, `concepts.md` and
  `security.md` go back to saying that following the log is refused to an agent.
- **`owner/repo` installs may open a credential helper's window.** Only git's terminal prompt
  is turned off. Not seen (no network was used); the documents now say so.
- **Tests that could not be shown failing on the old code on this machine:** the two races
  (a `down` against a start; a state said in the first microseconds), which did not happen at
  an 8 ms process start, and the brain-hang cases, which need Unix or a failed job adoption.

## Later, noted while building step 12

- **A panel reruns 0.8 s after its width stops changing.** Chosen by eye on an idle machine;
  on a loaded one a drag that pauses longer reruns twice. The rerun is one process either way.
- **The page estimates a panel's columns from its pixel width and one measured cell.** In the
  Chrome pass the estimate was exact (99 columns at 752 px). Not checked at other browser zoom
  levels or with a fallback font of another width.
- **At most four mod actions run at once per page**; a fifth is refused and says so. No queue.
- **Edits to `mods/keys.toml` reach an open page or TUI only when it next reads the file** (a
  reload, or the next `workspaces` push); they are not pushed by themselves.
- **The TUI draws an `ansi` panel from the daemon's styled runs, mapping 24-bit colours to the
  nearest of 256.** A terminal that has true colour could be given it.
- **The TUI has no layout chooser** (`L` only cycles), so templates are offered on the page and
  through `pondlet layout apply` only.
- **Errors on stderr are not cut to the width**, their `next:` lines least of all: a command
  meant to be copied must stay whole. `layout list`'s fixed sentences under its tables are
  still wider than 60 columns.
- **A table whose fixed columns do not fit is cut row by row after a word**, so in a narrow
  mod panel (the dashboard template at 110 columns) rows end at different places and the last
  columns are lost. A table that drops whole columns by priority would read better there.
- **A report longer than six lines is cut in `status <agent>`**; `reports --json` has it whole.
  There is no command that prints one report whole as text.
- **Scripts that start the daemon and are themselves captured must not hand it their output
  handle** (Windows): the caller then waits for the daemon. The acceptance demo starts it with
  `Start-Process`; the documented commands (`pondlet up`, `serve start`) do not have the problem.
- **Not seen by a person:** the TUI following `layout apply` in a real terminal (tests only).

## Later, noted while building step 11

- **How a real agent CLI takes its briefing is not known.** Only stubs were run: whether Claude
  Code or Codex treats "no reply is needed" as that, how long the briefing turn lasts and what
  it costs in context. Part of the owner's real-CLI check (Next, 1). If a CLI answers at length,
  shorten the generated part or teach the skill the `[briefing from pondlet]` header.
- **An agent is briefed only when it starts.** A parent is not told when an agent is added
  under it later, nor a listener when the team file's channels change. Decided against for
  now: every briefing costs context.
- **The TUI's 50 ms change-to-screen budget is close under load**: with 48 CPU burners the
  medians were 47 ms and 27 ms (budget unchanged). Record a loaded-machine baseline beside it.
- **`layouts-changed` reuses the `workspaces` topic** rather than adding one: a page reads its
  layout list again on every `workspaces` push. Fine at this size; a topic of its own if the
  list ever becomes expensive.
- **Connecting retries for 1.5 s when a daemon closes the connection before its hello** (a
  daemon killed from outside). A hook or `report` run in that moment waits that long before
  it says there is no daemon.
- **`a_stuck_stop_ends_the_process_tree` failed once and was not reproduced** (25 loaded runs).
  Its cause was shown another way - a probe that connected right after the kill failed 15 of
  15 before the fix and 0 of 15 after - and the test now prints `status`'s output when it is
  not 3.

## Later, noted while building step 10

- **The dashboard template's mods come from a clone of this repository**
  (`pondlet mod install examples/mods/digest`). Once the repository is public, an
  `owner/repo` path into a subfolder would let `layout apply dashboard` say one command.
- **The `.sh` halves of the example mods** run in `tests/examples.rs`: under Git for Windows'
  `sh` here, and as the mods' own commands on Linux and macOS in CI. Not run by hand outside
  the tests. Each README's "Checked on" line says so.
- **No template for watching workflows**: it would repeat the built-in `runs`.
- **One stall on the page was seen and not explained**: during the Chrome pass on the
  templates, with three builds running on the machine, a 200 ms timer in the page once took
  4.8 s just after `layout apply` in a terminal. Measured again across two more `layout apply`
  calls: no long task, no timer gap over 150 ms in 15 s. Not reproduced; watch for it.
- **The still-unseen:** the TUI operated by a person in Windows Terminal or a classic console
  window; Linux and macOS operated by hand (the test suite passes there in CI).

## Later, noted while merging the page with mods

- **`topology::workflow_runs_route_and_end` failed once under load** (a stub's `report`
  landing after its own idle timer) and has not been seen since; `tui_bench`, which failed the
  same day, now measures the frame that shows the change (step 11) and is no longer a suspect.

## Later, noted while building mods

- **A mod's credential is a guardrail, like an agent's** (step 3's note): its process runs as
  the user and could drop `PONDLET_TOKEN`. The digest check stops an *edited* mod from running,
  not a mod that was malicious when it was trusted; install is the trust decision, and it says
  so.
- **No signature or registry.** `owner/repo` is GitHub over HTTPS at a ref; the lock records the
  commit, and `update` re-fetches the recorded ref. A pinned-commit `update --to <sha>` may be
  wanted.
- **Events from an agent's own changes only.** `workspace.opened` is sent when `up` brings a
  workspace up; nothing yet for a workspace closing, a board change or a layout change.
- **A permission to act across workspaces.** A mod's command acts only on the workspace it is
  run for, and in the global context on none (the workspace rule, design 6.1). A mod that
  should see or act on every team (a dashboard of all teams) would need its own permission,
  named on the install screen; not built.
- **An agent's `-C` is ignored, silently.** An agent's requests are always about its own
  workspace, whatever folder it names, so `pondlet -C <other team> agent stop dev` from an agent
  acts on its *own* team's `dev` and says ok. Mods are refused instead now; for agents (whose
  working folder legitimately varies) a refusal when the folder is another team's may be
  wanted.
- **Unix run only by the tests**: process groups, `sh` scripts and the executable bit run in
  the test suite on Linux and macOS in CI; not operated by hand.

## Still to find out

- **The page in the other conditions** *(step 7)*: it was operated in Chrome on Windows, dark
  theme, a wide window. Not yet seen: the light theme, a 360 px window (its layout is unit-tested
  by `web/layout.test.js`), reduced motion, Firefox and Safari, a screen reader, a touch screen
  (typing into a terminal from a phone keyboard goes through the input event, untested), and an
  IME composing into a terminal.

- Whether each agent CLI's first-run screens (theme, login, trust) can be detected rather than
  only waited out — the delivery rule refuses to type until an agent has been seen idle once,
  which is safe but leaves a new user looking at a team that does not start. Step 4 shows the
  reason in `status` (`delivery: waits: …`) but does not detect the screens.
- Whether the real agent CLIs accept a bracketed paste through ConPTY the way the recording
  stub does (`ESC[200~` arrives intact in virtual-terminal input mode; checked on Windows 11
  only, with stubs - no real CLI may be launched in the tests).
- Whether the real agent CLIs run the per-run hooks the way their documentation says (step 9).
  Every hook source is tested only with stubs that read the configuration as documented; no real
  CLI was run. The first real-CLI check, per tool: the hook fires, `pondlet hook` exits 0 quietly,
  and the turn is not altered. Gemini CLI in particular: that empty stdout would be neutral
  (`{}` is printed), the system-file locations, trusted folders, and whether its environment
  redaction strips `PONDLET_TOKEN`. Qwen Code: its system-file locations.
- Whether a tool's `.cmd` shim on Windows (an npm-installed `codex.cmd`) passes a `-c
  notify=[…]` value with quotes through intact.
- herdr's split-ratio meaning, if importing a herdr layout is ever wanted (not planned).

## Open questions for the owner

- Is `serve start/status/stop` "as polished as pairmux's TUI" about pondlet's own `serve`
  (assumed), or a request to change KohakuTerrarium's?
- Is the built-in top agent a small loop that borrows its judgement from an agent CLI's
  one-shot mode (assumed, and built that way in step 5), or should pondlet call model APIs
  itself?
- Should the conductor's brain also be asked outside a workflow run (step 5 asks it only while
  a run goes; outside one, reports for it go to the user)?

## Later, noted while building step 3

- **Bind a connection to the terminal it comes from.** An agent's process runs as the user, so
  one that drops `PONDLET_TOKEN` connects as the user; the scope is a guardrail, not a
  boundary. Checking the peer pid against the agent's job object (Windows) or session (Unix)
  would make it one. *(step 6, mods)* The same holds for a mod's command, which runs in a job
  object (or process group) of the daemon's: checking the peer against it would make a mod's
  permissions a boundary too.
- **Agents inherit the daemon's environment**, which is the environment of whichever command
  started the daemon on demand. tmux behaves the same; a team-file `env` table may be wanted.
- **The attach stream wakes twice a second while attached** to notice a detach; idle with
  nobody attached it costs nothing.

## Later, noted while building step 4

- **Unix and macOS run only in CI.** The recording stub's raw mode (`cfmakeraw`) and the
  restart test's `SIGKILL` run in the test suite on Linux and macOS in CI.
- **One run at a time per workspace.** Two runs would need a run id carried into the prompt;
  not worth it before a brain exists to tell them apart.
- **Unconfirmed mail has no "retype" verb.** It is shown, never retyped; the user can copy it
  with `send` again. A `mail retry <id>` may be wanted once people use it.

## Later, noted while building step 5

- **Real one-shot CLIs were not run.** The brain is tested with a stub that answers from a
  script, hangs, exits non-zero or prints prose; what `claude -p`, `codex exec` or `gemini -p`
  print in practice (an envelope such as `--output-format json`'s, a preamble) was not tried.
  Text output with one JSON object, fenced or not, is what is tolerated.
- **A brain killed with the daemon on Unix.** On Windows a job object ends it; on Unix a
  `SIGKILL`ed daemon leaves the brain to finish on its own (its answer is never read).
  `PR_SET_PDEATHSIG` (Linux) would close that.
- **Cursor's skills folder is unconfirmed**: its documentation page redirects elsewhere, and
  users report `.agents/skills` not loading; `skill install --tool cursor` writes
  `.cursor/skills`.
- **A report that arrives while the brain thinks** waits for the decision, then is asked about
  in turn; with three actions per decision, a busy team may queue several. A cap may be wanted.
  *(polish)* So does a message from the user to the conductor.

## Later, noted in the polish package

- **In-process requests in the tests have no deadline.** Stream waits (`subscribe`, `attach`)
  now go through `support::Frames` with one, and commands through `run_command`'s; a call on
  a `Client` (`request`, `call`) still blocks for as long as the daemon takes to answer. A read
  timeout on the client's connection would close that, for the TUI as well.
- **A person's keystrokes during a delivery wait up to a second** (the paste-echo wait) and
  are then written in order after its Enter; Ctrl-C is held the same way. Writing control
  bytes through at once would reopen the race for anything they edit, so it was not done.
- **A rare failure in `tests/conductor.rs`, `the_conductor_has_no_terminal_and_a_restart_ends_its_brain`,
  is not explained.** Seen twice in about 100 runs of it on a healthy machine, never on the
  pristine merged tree in 30 (too few to call it new): once the second brain's child never
  appeared, once the brain and its child outlived a daemon killed outright (which its job
  object should prevent). Both are in the "killed outright" half. The daemon now logs a brain
  it could not put in a job, and the test's waits print the brain folder and the daemon's log
  when they fail, so the next occurrence says more. On the tree with step 9a merged it passed
  50 runs of 50 (2026-12-04), so it is still unexplained and still open.
- **The conductor answers the user only during a run.** Outside one, `send <conductor>` is
  refused; whether the brain should also be asked outside a run is still the owner's open
  question below.

## Later, noted while building step 8

- **`kt install` and `kt run` were not run on a graduated package** (that would install into
  the user's KohakuTerrarium and call a model). The installed loader (2.2.0) parsed all four
  golden packages from a scratch folder with no warning; the step after that is unproven.
- **A graduated creature has no tools** until the user gives its config a `base_config` such as
  `@kt-biome/creatures/swe`; `GRADUATION.md` says so. Offering that as a flag
  (`--base @kt-biome/creatures/swe`) may be wanted once people graduate real teams.
- **Only the first workflow's limits become the root's `termination`**; KohakuTerrarium has one
  per agent. A termination plugin could carry the rest, and "finished when a channel is
  reached", if KohakuTerrarium's plugin API is the right door.

## What later steps need to know (left by step 9)

- **New request and field.** `hook` (agents only) and `AgentView.hooks` (`HooksView`), both
  additive; protocol 1. The TUI's terminal panel shows the state's source (`hook`) and, when
  there is room, "no hooks" with the reason; the page can do the same.
- **Struct literals:** `AgentSpec` gained `hooks: Hooks` (`pondlet_core::team::Hooks::Auto` in a
  literal); `AgentView` gained `hooks: Option<HooksView>` (`hooks: None`). The CLI's `Command`
  gained a hidden `Hook` variant and `Request` a `Hook` variant: an exhaustive match adds them.
  The `pondlet hook` words are answered in `main.rs` before the argument parser.
- **Launch path:** the daemon starts every agent through `launchers::plan` (raw or alc) and then
  `hooks::install`; a launcher a valid team names is always built now, so `up` no longer reports
  "not in this build" for one, and `agent add --like` / `agent start` work for launcher agents.
- **Delivery to Codex** is on its turn ends only (no turn-start signal without trusting Codex's
  own hooks): a delivery is confirmed when the turn it started ends within the confirmation
  window (5 s), else it stays `unconfirmed`. Trusting pondlet's hooks once (Codex's `/hooks`)
  would give it a turn start; not done, since that is a write into the user's Codex state.
- **A hooked agent's turn end is load-bearing.** Its wires, and the brain for a report it made
  to the conductor in a turn, wait for that end; the stall check counts such a turn as in
  flight. If a CLI's turn-end hook never fires (a crash mid-turn, a hook the CLI skipped), the
  wires do not fire and the brain hears of the run only when the agent exits and the run
  stalls. For a report made outside a turn the brain is decided on at once, but its wires
  still wait for the next turn's end, which starts with the report forgotten: they carry that
  turn's final message, not the report. Rare (a report is run inside a turn); not changed.
- **A permission `blocked` from a hook** lasts until the next hook event; a "tool finished" hook
  would end it sooner at one process per tool call. Revisit if cards stay `blocked` too long.
- **The pairmux backend** (the rest of step 9) is not started; deferred, with the reason, in
  "Next".

## Decided against

- **Codex's own hooks through `-c` with `--dangerously-bypass-hook-trust`.** It would give a
  turn start, but the flag also runs every other untrusted hook of the user's for that run.
  `notify` needs no trust.
- **An OpenCode plugin through `OPENCODE_CONFIG_CONTENT`.** OpenCode has no command hooks; a
  JavaScript plugin would need two implementations (OpenCode 1 and 2 differ), could not be
  tested without OpenCode, and an OpenCode 2 shared server would not see it. Through alc the
  variable is alc's own anyway.
- **Home or config-root overrides as a hook door** (`GOOSE_PATH_ROOT`, `XDG_CONFIG_HOME` for Amp,
  `GROK_HOME`, `KIRO_HOME`, `COPILOT_HOME`): each hides the user's own configuration, plugins or
  login for the run.
- **Reading a transcript file for the final message** (Droid, Copilot, Antigravity give only a
  path): the formats are undocumented; their wires carry the report.

- **An LLM loop, tools or a provider stack of pondlet's own.** That is KohakuTerrarium's ground
  (and alc's, for providers). pondlet composes agent products; staying small is what makes
  graduating a step up.
- **Requiring alc or pairmux.** Both are adapters; the core may not even name them.
- **A subprocess per request, poll or keystroke.** The alc branch this grew from did that for
  its pairmux panel; on Windows it cost up to seconds per action.
- **A marketplace for mods and layouts.** They are files and repositories people share.
- **A conversation with the brain.** Each call is one process and stateless; its memory is the
  run log it is shown. A long-lived brain process would be an agent loop of pondlet's own.
- **The skill in a user's global configuration by default.** `skill install` writes into the
  project; `--global` is the explicit exception.
- **Channel kinds (`queue` / `broadcast`).** KohakuTerrarium's channels are always broadcast
  and ignore the key; a kind it lacks would make graduating lossy. One task to one worker is
  the top agent's job.
- **A wire that targets a channel.** Not valid in KohakuTerrarium; channels are for traffic an
  agent decides on, wires for fixed edges.
- **A mod's build or start-up command, link handlers, in-page JavaScript mods.** herdr has
  them, unsandboxed; pondlet's mods are commands run with a scoped credential and nothing else.
- **Applying a layout by rebuilding terminals** (herdr's `layout.apply` kills them). A layout
  only arranges views.
- **Stripping escape sequences for `peek`.** Agent CLIs and ConPTY redraw in place, so the
  stripped output is every frame run together; `peek` interprets the output instead.
- **A process or a timer per waiting message.** Delivery wakes on the agent's own state change
  and on the one deadline its gate asks for; `wait` sleeps on the daemon's change signal.

## After 0.1

- A tmux backend (control mode).
- Remote and phone access to the page.
- Deeper hierarchy on graduation, if KohakuTerrarium gains a recipe form for it.
