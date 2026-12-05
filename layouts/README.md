# Layout templates

Official layouts for ways of working the three built-in ones (`overview`, `runs`, `wall`) do
not cover. They are compiled into `pondlet` too; these files are the same bytes, to read and
copy.

| Template | For |
|---|---|
| `focus` | Working with one agent: its terminal as large as it gets beside a slim tree; tab 2 is the terminal alone. The tree sits in a column of its own so that it keeps its 28% instead of widening to fit its columns. |
| `pair` | Watching a lead hand out work: the top agent's terminal (`@root`) beside the selected agent's, the tree below. |
| `review` | Reviewing: the selected agent's mail at full height (`v` switches to the reports handed up), the tree and the board's checklist beside it. |
| `dashboard` | The tree beside two mod panels, `digest/team` and `changes/files` from `examples/mods/`. Without those mods installed each box says so and how to install it. |

Templates are not in the `L` (next layout) cycle and never active until you ask:

```sh
pondlet layout list                 # the templates are listed apart
pondlet tui --layout focus          # try one without copying it
pondlet layout apply focus          # copy it into your layouts and make it active
pondlet layout rm focus             # remove your copy again
```

After `apply` it is one of your layouts (`<config>/layouts/focus.json`): edit it there.

Checked on: Windows 11 (TUI golden frames at 80×24, 110×30 and 39×9; the page's layout in
`web/templates.test.js`). The same files are drawn on macOS and Linux, which were not run.
