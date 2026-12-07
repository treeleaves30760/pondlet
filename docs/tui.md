---
title: "The TUI: pondlet in a terminal"
---

# The TUI

`pondlet tui` - or bare `pondlet` at a terminal - shows the team on one screen: the agents as a
tree with their states and mail, the selected agent's screen, its inbox and reports, runs, the
board and the daemon's log. It is kept current by the daemon pushing every change; it never
polls. Quitting it leaves the agents running.

It is written for Windows Terminal, the classic Windows console and Unix terminals (see the last
section for what has been tried). It needs a terminal on stdin and stdout; `pondlet tui --snapshot` prints one frame as text without one (every frame on
this page comes from pondlet's golden-frame tests, drawn with test data).

## The screen

```text
 pondlet  1:agents  2:team  │  ◆ 1  ● 1  ✓ 1  ○ 1  ? 1  ✉ 2 waiting       20:00
╭─┐agents 6┌───────────────────────────────────────────────────────┐up┌─┐down┌─╮
│ name              state    age  last                                         │
│ ◆ review-team     blocked  5/6 up · C:\work\review-team                      │
│   ○ lead          idle     42s                                               │
│▌  ├─ ● developer  working  42s  ✉2 it is working; mail waits until it says…  │
│   │  └─ ✓ tester  done     42s  → developer: - 14 tests pass; parser.rs…     │
│   ├─ ◆ reviewer   blocked  42s  which database should the migration target?  │
╰─┘⏎ attach└─┘message└─┘stop└─┘x remove└───────────────┘↓ 2 more└─┘c #channel└─╯
╭─┐developer ● working┌─────────────────────────────────────────────┐⏎ attach┌─╮
│ state from osc, 42s ago · pid 4009 · ✉ 2 waiting                             │
│                                                                              │
│   Reading crates/parser/src/lib.rs                                           │
│   Running cargo test -p parser                                               │
│     test parse_empty ... ok                                                  │
│     test parse_nested ... FAILED                                             │
│   ● Working (12s · esc to interrupt)                                         │
╰─┘message└────────────────────────────────────────────────────────────────────╯
╭─┐inbox · developer┌─┐w board┌────────────────────────────────────┐v reports┌─╮
│ ✉ 2 messages waiting · 1 unconfirmed (typed, never confirmed) · 4 in all     │
│ waits: it is working; mail waits until it says idle                          │
│ 20s user (undelivered) also bump the version                                 │
╰─┘message└────────────────────────────────────────────┘↓ 2 more└─┘c #channel└─╯
 ✉ 2 messages wait for developer…   ⏎ attach           L layout  ? help  q quit
```

- **The header**: the layout's tabs (`1:agents`), a count per state, the mail waiting, "a run
  waits on you" when one does, the daemon's endpoint when it fits whole, and the time (`HH:MM`).
- **The body**: the panels of the active [layout](layouts.md). Side by side from 110 columns,
  stacked below that. Under 40 × 10 the frame is clipped; nothing scrolls the screen.
- **The footer**: on the left, what the cursor is on and the keys that act on it - or, for 6
  seconds after something happens, a message (dim for information, green when something is done,
  bold red for an error). On the right, the global keys.

Every label in a border (`⏎ attach`, `message`, `up`, `↓ 2 more`) is a button: click it and it
does what its key does. A border offers a button only when its key would act now: no attach for a
stopped agent, no `d` without anything running, no `R` without a run going.

**States** are shown with these glyphs and colours:

| State | Glyph | ASCII stand-in | Colour |
|---|---|---|---|
| `blocked` | ◆ | `!` | bold yellow |
| `working` | ● | `*` | green |
| `done` | ✓ | `+` | cyan |
| `idle` | ○ | `o` | blue |
| `unknown` | ? | `?` | dim |
| the built-in top agent | ▸ | `>` | |
| mail waiting | ✉ | `@` | |

At start the TUI measures how wide each glyph draws; one that takes two
cells is replaced by an ASCII stand-in. `PONDLET_TUI_GLYPHS=ascii` forces the stand-ins for every
glyph and box line; `PONDLET_TUI_GLYPHS=unicode` forces the usual ones.

A **terminal** panel shows an agent's screen without attaching: what it shows is interpreted by
pondlet's own screen model, so nothing an agent prints reaches your terminal raw. Its first line
says where the state came from (`state from osc`, `state from hook`), the process id, the mail
waiting, and `no hooks` (with the reason, when it fits) for an agent whose hooks were not
installed.

A list longer than its box says what is out of view in its border (`↑ 3 more`, `↓ 2 more`;
`earlier` / `later` for a log); that label scrolls a page.

## Keys

`?` shows the keys on screen. Each is also a button where it is shown.

| Key | What it does |
|---|---|
| `↑` `↓`, `j` `k` | move in the tree, or scroll the focused box |
| `PgUp` `PgDn` | a page up or down |
| `Home` `End`, `g` `G` | the top, the end |
| `tab` (`shift-tab`) | the next (previous) box |
| `1`-`9` | switch tab |
| `w` | the next panel in a box that holds several |
| `v` | inbox / reports of the selected agent |
| `L` | the next layout |
| `⏎`, `a` | attach to the selected agent; Ctrl-] comes back |
| `m` | message the selected agent (for the built-in top agent during a run: its brain) |
| `c` | message a `#channel` |
| `s` | stop or start the selected agent (asks first) |
| `x` | remove the selected agent (asks first) |
| `u` | `up`: start the team |
| `d` | `down`: stop the team (asks first) |
| `r` | start a workflow run; on a focused mod panel, run the panel again |
| `R` | stop the run (asks first) |
| `b` | append a line to the board |
| `S` | start or stop the daemon (stopping asks first) |
| `i` | write a starter team file here (when there is none) |
| `M` | the actions of your mods that apply to the selection |
| `q`, Ctrl-C | quit; the agents keep running |

Every key that destroys something asks first and says what will happen; `y` confirms, and `Esc`,
`n` or `q` cancel with a "cancelled" message:

```text
╭─┐developer ● ╭─┐stop developer?┌──────────────────────────────╮ ──┐⏎ attach┌─╮
│ state from o │ developer's terminal (pid 4009) will be ended. │              │
│              │ It stays in the team; s starts it again.       │              │
│   Reading cr │ Mail waiting for it stays in its inbox.        │              │
│   Running ca ╰─┘yes└─┘no└─────────────────────────────────────╯              │
```

An input line (`m`, `c`, `b`, `r`) takes `Enter` to send, `Esc` to cancel, `Backspace`, and
Ctrl-U to clear.

Moving the selection onto an agent counts as you having seen it (`done` becomes `idle`); showing
its screen in a panel or a wall does not.

## Attaching from the TUI

`⏎` or `a` hands the whole terminal to the selected agent, as `pondlet attach` does. Ctrl-]
returns to the TUI with the same agent selected. The built-in top agent has no terminal: on it
the agent keys say why instead of acting.

## Without a daemon

The TUI never starts the daemon by itself. Without one it says so and offers `S`:

```text
 pondlet  1:agents  2:team  │  daemon not running                         20:00
╭─┐agents┌─────────────────────────────────────────────────────────────────────╮
│ the daemon is not running                                                    │
│ S starts it                                                                  │
│                                                                              │
│ then u starts review-team                                                    │
│                                                                              │
│                                                                              │
╰──────────────────────────────────────────────────────────────────────────────╯
```

(The top of an 80 × 24 frame.)

## A run that waits on you

A question from the conductor, a `blocked` brain, or a report no wire routes is said in the
header ("a run waits on you"), in the footer (the run and the question), and in the `runs` panel:

```text
 pondlet  1:agents  2:team  │  ✓ 1 done  ○ 1 idle  ◆ a run waits on you   20:00
╭─┐agents 3┌───────────────────────────────────────────────────────┐up┌─┐down┌─╮
│ name           state    age  last                                            │
│ ○ build-loop   idle     3/3 up · C:\work\build-loop                          │
│▌  ▸ conductor  conductor     its brain is ["claude", "-p"], asked on…        │
│   ├─ ○ coder   idle     42s                                                  │
│   └─ ✓ tester  done     42s  → conductor: 3 tests fail in parser.rs          │
```

(The top of the frame; its footer reads `◆ run-8c2kq4fz waits on you: postgres or sqlite…`.)

Your next message (`m` to an agent or the conductor, `c` to a channel) resumes it.

A run whose message the loop guard held waits first on its top agent: the `runs` panel says
"waiting on \<top agent>: …" and its log has a `held` line; the header and footer stay quiet,
since nothing is asked of you yet. If the top agent cannot or does not step in, the run waits on
you as above ([top-agent.md](top-agent.md#when-the-loop-guard-holds-a-message)).

## Keys for mod actions

`M` lists the actions of your [mods](mods.md) whose context fits the selection (an agent, its
run, its workspace, or none); a digit or `Enter` runs one. To give an action a key of its own,
write `<config>/mods/keys.toml`:

```toml
[keys]
P = "git-tools/commit"
```

A binding is one character naming `"<mod>/<action>"`. Keys the TUI uses itself
(`q Q ? k j g G L w v a m c s x u d r R b S i M n`, the digits 1-9 and space) cannot be bound;
such a line is reported and left out. A manifest cannot bind a key. The same bindings, and the
same `M` list, work on the [page](page.md#what-is-on-it).

## Restoring your terminal

The terminal is put back as it was when the TUI quits, panics, gets Ctrl-C, or its console is
closed, and on logoff, shutdown, Ctrl-Break, and SIGTERM / SIGHUP on Unix. A process killed
outright cannot restore anything; the daemon and the agents are not affected.

## Trying a layout template

`pondlet tui --layout focus` (or `pair`, `review`, `dashboard`) draws a
[layout template](layouts.md#templates) without copying it into your layouts; it is not in the `L` cycle. A box naming a mod's panel whose mod is not installed says
so, and names `pondlet mod install`. The TUI's `L` cycles through your layouts; it has no
chooser, so it does not list templates (the page's chooser does).

A layout made active elsewhere - `pondlet layout apply` in another terminal, or **add to my
layouts** on the page - reaches an open TUI at once: the daemon pushes it, and the TUI switches
and flashes `layout <id> - <name> (applied elsewhere)`. With no daemon running it notices at its
next minute or when its window gets the focus back.

## Snapshots

`pondlet tui --snapshot` prints one frame from live data and exits: no terminal needed, no
daemon started, nothing sent, and it counts as nobody looking. `--size`, `--layout`, `--tab`,
`--select`, `--press` (keys to press first, nothing they would do is sent) and `--ansi` (with
colour) shape it ([cli.md](cli.md#pondlet-tui)).

```console
$ pondlet tui --snapshot --size 80x24 --select developer
$ pondlet tui --snapshot --press "?"
```

The TUI was driven through a pseudo console by its tests; it has not yet been operated by a
person in Windows Terminal, in a classic console window, or on Unix.
