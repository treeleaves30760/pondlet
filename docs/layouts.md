# Layouts

A **layout** is a named arrangement of panels: tabs, each a tree of splits ending in panes, each
pane holding one or more panels. The [TUI](tui.md) and the [page](page.md) draw the same layout
files. Applying a layout only changes what you see: it never stops, restarts, resizes or signals
an agent's terminal.

## Where layouts come from

| Where | Who it is for |
|---|---|
| built in | `overview`, `runs`, `wall` |
| `<config>/layouts/<id>.json` | yours, in every workspace |
| `<workspace>/.pondlet/layouts/<id>.json` | the team's: committed with the team file, shared by everyone who works there |
| templates | `focus`, `pair`, `review`, `dashboard`: ready-made layouts you take when you want them ([below](#templates)) |

The same id in several places: the workspace's wins, then yours, then the built-in one.
`pondlet layout list` shows what each one shadows. A file whose `id` is not its file name is
reported and skipped. Templates stand apart: they are not among the layouts you cycle through
until you copy one into yours.

The **active** layout is the id `pondlet layout apply` wrote to `<config>/layouts/active`, else
`overview`. An open TUI switches with `L`, and follows an `apply` made elsewhere at once: the
daemon, if one runs, is told and pushes it (with no daemon, the TUI notices at its next minute
tick or when its window gets the focus back). On the page, `L` or the layout button picks one
for that browser tab only; a layout imported, removed or copied from a template in a terminal
reaches an open page at once (a tab showing a layout that was removed falls back to the active
one, and says so).

## The built-in layouts

`overview` (the default):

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
```

| Id | Tabs | What it shows |
|---|---|---|
| `overview` | `agents`, `team` | The tree, the selected agent's screen, its inbox and the board; then runs, the board and the daemon's log. |
| `runs` | `run` | A workflow run as it goes: the tree and the board on the left, the run and its log, and the daemon's log and inbox, on the right. |
| `wall` | `wall`, `pick` | The screens of the first four agents of the selected team; a second tab with the tree to pick the team. |

`pondlet layout export <id>` prints any of them as a file to start from.

## Templates

Four more layouts come with pondlet for ways of working the built-in ones do not cover. They are
compiled into `pondlet`, and the same files are in the [`layouts/`](../layouts) folder of its
source ([its README](../layouts/README.md)), to read and copy.

A template is **not** one of your layouts until you ask for it: it is not in the `L` cycle of
the TUI or the page's layout list, and never active by itself. `layout list` shows the
templates in a table of their own:

```console
$ pondlet layout list
   ID        FROM      TABS  NAME
*  overview  built-in  2     Overview - The team as a tree, the selected…
   runs      built-in  1     Runs - A workflow run as it goes: the tree and the…
   wall      built-in  2     Wall - Four agents' screens at once (the first…
* the active layout; change it with `pondlet layout apply <id>`

   TEMPLATE   TABS  NAME
   focus      2     Focus - One agent's terminal as large as it gets beside a…
   pair       1     Pair - The top agent's terminal beside the selected agent's…
   review     1     Review - For the person reviewing: the selected agent's…
   dashboard  1     Dashboard - The tree beside two mod panels: the example…
templates are not in the L cycle until applied: `pondlet layout apply <id>`
copies one into yours and makes it active (+ already copied);
`pondlet tui --layout <id>` tries one without copying it
```

Three ways to use one:

1. **Try it:** `pondlet tui --layout focus` draws it without copying anything. On the page,
   the layout chooser (`L`, or the layout button) lists the templates in a group of their own,
   marked `template`: choosing one draws it in that browser tab, without copying it.
2. **Take it:** `pondlet layout apply focus` copies it to `<config>/layouts/focus.json` and
   makes it active. From then on it is one of your layouts: edit it there, cycle to it with
   `L`, remove it with `layout rm`. (If you already have a layout called `focus`, `apply` uses
   yours and copies nothing.) On the page, a template's **add to my layouts** button does the
   same.
3. **Read it:** `pondlet layout show focus` and `pondlet layout export focus`.

```console
$ pondlet layout apply focus
copied the template focus to C:\src\config\layouts\focus.json: it is one of your layouts now
(edit it there; `pondlet layout rm focus` removes it)
focus is the active layout (Focus). An open TUI switches to it at once; no agent's terminal was touched.
$ pondlet layout rm focus
removed C:\src\config\layouts\focus.json
```

`layout rm` on a template you have not copied explains instead:

```console
$ pondlet layout rm focus
error[not-found]: there is no user layout 'focus' to remove
hint: templates are part of pondlet; only a copy `layout apply` made can be removed, and there is none
next:
  pondlet layout list
```

The frames below are from pondlet's golden-frame tests, drawn at 80 × 24 with test data.

<!-- keys: templates -->
| Template | For |
|---|---|
| `focus` | working with one agent |
| `pair` | watching a lead hand out work |
| `review` | reviewing what came back |
| `dashboard` | the team and its folder at a glance, through two example mods |

### `focus`

One agent's terminal as large as it gets beside a slim tree; tab 2 (`full`) is the terminal
alone. The tree sits in a column of its own, so it keeps its 28% instead of widening to fit
its columns. At 80 columns the row is stacked:

```text
 pondlet  1:focus  2:full  │  ◆ 1  ● 1  ✓ 1  ○ 1  ? 1  ✉ 2 waiting        20:00
╭─┐agents 6┌───────────────────────────────────────────────────────┐up┌─┐down┌─╮
│ name              state    age  last                                         │
│ ◆ review-team     blocked  5/6 up · C:\work\review-team                      │
│   ○ lead          idle     42s                                               │
│▌  ├─ ● developer  working  42s  ✉2 it is working; mail waits until it says…  │
│   │  └─ ✓ tester  done     42s  → developer: - 14 tests pass; parser.rs…     │
╰─┘⏎ attach└─┘message└─┘stop└─┘x remove└───────────────┘↓ 3 more└─┘c #channel└─╯
╭─┐developer ● working┌─────────────────────────────────────────────┐⏎ attach┌─╮
│ state from osc, 42s ago · pid 4009 · ✉ 2 waiting                             │
│ > fix the failing test in parser.rs                                          │
│                                                                              │
│   Reading crates/parser/src/lib.rs                                           │
│   Running cargo test -p parser                                               │
│     test parse_empty ... ok                                                  │
│     test parse_nested ... FAILED                                             │
│   ● Working (12s · esc to interrupt)                                         │
│                                                                              │
│                                                                              │
│                                                                              │
│                                                                              │
│                                                                              │
╰─┘message└────────────────────────────────────────────────────────────────────╯
 ✉ 2 messages wait for developer…   ⏎ attach           L layout  ? help  q quit
```

### `pair`

The top agent's terminal (`@root`) beside the selected agent's, the tree below: watch a lead
hand out work and a worker do it.

```text
 pondlet  pair  │  ◆ 1  ● 1  ✓ 1  ○ 1  ? 1  ✉ 2 waiting                   20:00
╭─┐lead ○ idle┌─────────────────────────────────────────────────────┐⏎ attach┌─╮
│ state from osc, 42s ago · pid 4004                                           │
│ > waiting for reports                                                        │
│   2 agents working below me                                                  │
│                                                                              │
│                                                                              │
│                                                                              │
╰─┘message└────────────────────────────────────────────────────────────────────╯
╭─┐developer ● working┌─────────────────────────────────────────────┐⏎ attach┌─╮
│ state from osc, 42s ago · pid 4009 · ✉ 2 waiting                             │
│   Running cargo test -p parser                                               │
│     test parse_empty ... ok                                                  │
│     test parse_nested ... FAILED                                             │
│   ● Working (12s · esc to interrupt)                                         │
╰─┘message└────────────────────────────────────────────────────────────────────╯
╭─┐agents 6┌───────────────────────────────────────────────────────┐up┌─┐down┌─╮
│ name              state    age  last                                         │
│ ◆ review-team     blocked  5/6 up · C:\work\review-team                      │
│   ○ lead          idle     42s                                               │
│▌  ├─ ● developer  working  42s  ✉2 it is working; mail waits until it says…  │
│   │  └─ ✓ tester  done     42s  → developer: - 14 tests pass; parser.rs…     │
╰─┘⏎ attach└─┘message└─┘stop└─┘x remove└───────────────┘↓ 3 more└─┘c #channel└─╯
 ✉ 2 messages wait for developer…   ⏎ attach           L layout  ? help  q quit
```

In a team with no root, the first box says `<team> has no top agent (no root)`; for a team led
by the built-in top agent it shows what the conductor shows anywhere (it has no terminal).

### `review`

For the person reviewing: the selected agent's mail at full height (`v` switches to the reports
handed up), the tree and the board's checklist beside it.

```text
 pondlet  review  │  ◆ 1  ● 1  ✓ 1  ○ 1  ? 1  ✉ 2 waiting                 20:00
╭─┐agents 6┌───────────────────────────────────────────────────────┐up┌─┐down┌─╮
│ name              state    age  last                                         │
│ ◆ review-team     blocked  5/6 up · C:\work\review-team                      │
│   ○ lead          idle     42s                                               │
│▌  ├─ ● developer  working  42s  ✉2 it is working; mail waits until it says…  │
│   │  └─ ✓ tester  done     42s  → developer: - 14 tests pass; parser.rs…     │
╰─┘⏎ attach└─┘message└─┘stop└─┘x remove└───────────────┘↓ 3 more└─┘c #channel└─╯
╭─┐board · review-team┌─────────────────────────────────────────────┐b append┌─╮
│ # Goal: ship the parser                                                      │
│ - [x] failing test found                                                     │
╰───────────────────────────────────────────────────────────────────┘↓ 2 more└─╯
╭─┐inbox · developer┌──────────────────────────────────────────────┐v reports┌─╮
│ ✉ 2 messages waiting · 1 unconfirmed (typed, never confirmed) · 4 in all     │
│ waits: it is working; mail waits until it says idle                          │
│ 20s user (undelivered) also bump the version                                 │
│  1m #review · reviewer (unconfirmed) a \x1b[31mred\x1b[0m line from an agent │
│  5m lead (delivered) fix the failing test in parser.rs                       │
│                                                                              │
│                                                                              │
│                                                                              │
│                                                                              │
╰─┘message└───────────────────────────────────────────────────────┘c #channel└─╯
 ✉ 2 messages wait for developer…   ⏎ attach           L layout  ? help  q quit
```

(The `\x1b[31m` is text an agent wrote, shown escaped rather than obeyed.)

### `dashboard`

The tree beside two mod panels: `digest/team` (the whole team at once) and `changes/files`
(`git status` of the team's folder), from the [example mods](mods.md#example-mods). With both
installed:

```text
 pondlet  dashboard  │  ◆ 1  ● 1  ✓ 1  ○ 1  ? 1  ✉ 2 waiting              20:00
╭─┐agents 6┌───────────────────────────────────────────────────────┐up┌─┐down┌─╮
│ name              state    age  last                                         │
│ ◆ review-team     blocked  5/6 up · C:\work\review-team                      │
│   ○ lead          idle     42s                                               │
│▌  ├─ ● developer  working  42s  ✉2 it is working; mail waits until it says…  │
│   │  └─ ✓ tester  done     42s  → developer: - 14 tests pass; parser.rs…     │
│   ├─ ◆ reviewer   blocked  42s  which database should the migration target?  │
╰─┘⏎ attach└─┘message└─┘stop└─┘x remove└───────────────┘↓ 2 more└─┘c #channel└─╯
╭─┐The team at a glance 19:59┌───────────────────────────────────────┐refresh┌─╮
│ review-team  ws-7qk2m9xb  blocked  5 running                                 │
│ AGENT      STATE    INBOX  LAST                                              │
│ lead       idle     -                                                        │
│ developer  working  2 new  report → lead: parser fixed; the review is next   │
│ reviewer   blocked  -      which database should the migration target?       │
│ tester     done     -      report → developer: - 14 tests pass               │
╰───────────────────────────────────────────────────────────────────┘↓ 4 more└─╯
╭─┐Changes in this folder 19:59┌─────────────────────────────────────┐refresh┌─╮
│ review-team: git status in C:\work\review-team                               │
│ ## main...origin/main [ahead 1]                                              │
│  M crates/parser/src/lib.rs                                                  │
│ ?? notes.md                                                                  │
╰──────────────────────────────────────────────────────────────────────────────╯
 ✉ 2 messages wait for developer…   ⏎ attach           L layout  ? help  q quit
```

(The panels' text here is the test's stand-in output; [mods.md](mods.md#example-mods) shows what
the real `digest` and `changes` print.)

Without the mods, each box says what is missing and how to install it:

```text
╭─┐The team at a glance┌───────────────────────────────────────────────────────╮
│ ✕ not run: no mod 'digest' is installed                                      │
│                                                                              │
│ a layout names this panel (digest/team); `pondlet mod install <folder |      │
│ owner/repo>` installs its mod and it shows here                              │
```

Install them from pondlet's source folder with
`pondlet mod install examples/mods/digest` and `pondlet mod install examples/mods/changes`.

## The file

A layout is one JSON object, at most 64 KiB. Every key outside the schema is an error, and every
error names the file and the JSON path (`tabs[0].root.children[1].panels[0].panel: …`).

```json layout
{
  "id": "with-mod",
  "name": "With a mod",
  "description": "The tree beside the example mod's panel",
  "tabs": [
    {
      "id": "main",
      "title": "main",
      "root": {
        "type": "split",
        "dir": "row",
        "sizes": [40, 60],
        "children": [
          { "type": "pane", "panels": [{ "panel": "tree" }] },
          { "type": "pane", "panels": [{ "panel": "my-mod/team" }, { "panel": "board" }] }
        ]
      }
    }
  ]
}
```

Drawn by the TUI, with the example mod of [mods.md](mods.md) installed:

```text
 pondlet  with-mod  │  ✓ 3 done                                       \\.\pipe\pondlet-e09ec49da0973562 21:46
╭─┐agents 3┌──────────────────────────────┐up┌─┐down┌─╮╭─┐my-mod/team 21:46┌─┐w board┌─────────────┐refresh┌─╮
│ name              state    age  last                ││ hello from my-mod - the team, as ls says it:        │
│ ✓ review-team     done     3/3 up · …\review-team   ││ review-team  ws-dhrv5px7  done  3 running…          │
│▌  ✓ lead          done     5s   → user              ││ AGENT      STATE  SOURCE   INBOX  PASTE  PID…       │
│   ├─ ✓ developer  done     51s                      ││ developer  done   osc 40s  -      -      34116      │
│   └─ ✓ reviewer   done     40s                      ││ lead       done   osc 59s  -      -      29164…     │
│                                                     ││ reviewer   done   osc 28s  -      -      32976      │
│                                                     ││                                                     │
╰─┘⏎ attach└─┘message└─┘stop└─┘x remove└─┘c #channel└─╯╰─────────────────────────────────────────────────────╯
 ✓ lead is done; its report went to user   ⏎ attach · m message · s stop             L layout  ? help  q quit
```

(`pondlet tui --snapshot --size 110x20 --layout with-mod`, with the empty rows in the middle left
out.)

### The layout

<!-- keys: layout -->
| Key | Type | What it is |
|---|---|---|
| `id` | string, required | 1 to 40 of `a-z`, `0-9` and `-`, not starting with `-`. The file is `<id>.json`. |
| `name` | string, required | Shown in lists; at most 60 characters. |
| `description` | string | At most 400 characters. |
| `tabs` | array, required | 1 to 12 tabs. |

### A tab

<!-- keys: tab -->
| Key | Type | What it is |
|---|---|---|
| `id` | string, required | As a layout's id; unique within the layout. |
| `title` | string, required | Shown in the header (`1:agents`); at most 32 characters. |
| `root` | node, required | A split or a pane. |

### A split

<!-- keys: split -->
| Key | Type | What it is |
|---|---|---|
| `type` | `"split"` | |
| `dir` | `"row"` or `"column"` | `row`: children side by side; `column`: stacked. |
| `sizes` | array of integers | One whole percent (1-100) per child. Sizes that do not add up to 100 are taken as shares. Without it the children share equally. |
| `children` | array of nodes | At least one. |

A `row` split is drawn side by side from 110 columns of width; below that its children are
stacked. A `tree` panel directly in a row split takes the width its columns want, at least its
share and at most half the row, within 42-84 columns. In the TUI, when a pane would be smaller
than 12 × 3 the body falls back to the tree over the focused pane.

### A pane

<!-- keys: pane -->
| Key | Type | What it is |
|---|---|---|
| `type` | `"pane"` | |
| `panels` | array of panels | 1 to 12. With more than one, `w` cycles through them and the border names the others. |
| `active` | integer | The index of the panel shown first (default 0). |

### A panel

<!-- keys: panel-ref -->
| Key | Type | What it is |
|---|---|---|
| `panel` | string, required | A panel kind from the table below. |
| `params` | object of strings | Parameters. Only `terminal` takes one, `agent`; any other is an error. |

Bounds over the whole layout: nesting at most 6 deep (the root is depth 1), at most 64 nodes.

## Panel kinds

<!-- keys: panels -->
| Panel | What it shows |
|---|---|
| `tree` | The workspaces and their agents as a tree, with state, age and the last word: a report, a question, or why mail waits. |
| `terminal` | An agent's screen, live, without attaching (`params.agent`, below). Its head line says where the state came from, the process id and the mail waiting. |
| `inbox` | The selected agent's mail (`v` switches to its reports). |
| `runs` | The workflow run going (or the latest): its state, rounds, time left, who it waits on (you, or its top agent after the loop guard held a message) and for what, and its log. |
| `board` | The workspace's board, as Markdown. |
| `log` | The daemon's log, following. |
| `<mod>/<panel>` | A mod's panel: the output of its command, by its `render` kind ([mods.md](mods.md#panels)). A mod that is not installed is said in the box, with the command that installs it. |

`terminal`'s `agent` is one of:

| Value | The agent shown |
|---|---|
| `@selected` | the one selected in the tree |
| `@root` | the selected team's top agent (its team file's `root`); a team without one says so, and for the built-in top agent the box shows what the conductor shows anywhere |
| `@1` … `@12` | the n-th agent of the selected team, in tree order |
| a name | that agent of the selected team |

## The commands

```console
$ pondlet layout list
$ pondlet layout show overview
$ pondlet layout export overview --out mine.json
$ pondlet layout import mine.json
$ pondlet layout import mine.json --workspace
$ pondlet layout apply mine
$ pondlet layout rm mine
```

`import` checks the file and copies it into your layouts (or, with `--workspace`, the
workspace's), never over one of the same id without `--force`. `rm` removes only those, never a
built-in. `show`, `export` and `apply` also take a template's id, and `tui --layout` draws one
without copying it ([Templates](#templates)). Each command, with its output, is in
[cli.md](cli.md#layouts).

On the page, dragging a split changes it for that browser tab only, and "Save this arrangement
as…" writes the result, sizes and all, into your layouts folder.
