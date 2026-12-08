# The top agent

The top agent manages the team for you: it hands out work, reads the reports that come up, and
asks you when a person is needed. pondlet offers two ways to have one, and a team can also have
none (a flat team, driven by you and its wires and workflows).

| | An agent CLI with the skill | The built-in top agent (conductor) |
|---|---|---|
| What it is | Any agentic tool (Claude Code, Codex, …) as the root, taught by a `SKILL.md` | A root written `conductor = { … }`, run by the daemon itself; no terminal |
| How it decides | in its own turns, with its whole conversation | without a brain: fixed rules (wires, workflow `finish`). With a brain: one stateless question to an agent CLI's one-shot mode per decision |
| When it acts | whenever it has a turn: a report typed into its prompt, your message | only during a workflow run: on a report no wire routes, on a stall, and on your message |
| What it costs | a running agent CLI, all the time | nothing while idle; one process per decision |
| You talk to it | `pondlet send lead "…"`, or `attach` | `pondlet send conductor "…"` during a run |
| Pick it when | the work needs judgement between steps and a conversation | the work is a fixed pipeline, or you want each decision small, logged and reproducible |

## The skill

The skill is one Markdown file that tells an agent CLI how to work in a pondlet team, as a worker
and as a lead. It is written for every agent, not only the top one: the workers learn from it
how to report.

```console
$ pondlet skill install
created C:\src\review-team\.agents\skills\pondlet\SKILL.md
  read by codex, opencode, gemini, goose, qwen, copilot, amp, antigravity, droid
created C:\src\review-team\.claude\skills\pondlet\SKILL.md
  read by claude
```

It writes only inside the workspace folder, says which files it wrote, and changes nothing when
they are current. `--global` installs under your home directory instead; `--tool <name>` installs
only where one tool reads. `pondlet skill print` shows it.

What it teaches, in short:

- **As a worker:** do the one task you were given; when done, `pondlet report "<outcome,
  evidence, next>"` and end your turn; when only a person can unblock you,
  `pondlet report --blocked "<question>"`; never `send` to your parent or siblings, never sleep
  and poll, never put a secret in a report.
- **As the lead:** the table below; give each worker one precise task and say how it ends; after
  delegating, end your turn (reports are typed into your prompt as `[report from <agent>]`); use
  `pondlet wait` only when you must stay in the turn; `peek` a silent worker rather than typing
  into it.

The lead's commands map one to one onto KohakuTerrarium's root tools, so a team keeps its habits
when it [graduates](graduate.md):

| To | pondlet | KohakuTerrarium |
|---|---|---|
| see the team | `pondlet status` | `group_status` |
| add a worker | `pondlet agent add tester --like worker` | `group_add_node` |
| remove one | `pondlet agent rm tester` | `group_remove_node` |
| stop / start one | `pondlet agent stop tester`, `pondlet agent start tester` | `group_stop_node` / `group_start_node` |
| give a worker a task | `pondlet send worker "<task>"` | `group_send` |
| post on a channel | `pondlet send "#review" "<message>"` | `send_channel` |
| block until a report | `pondlet wait worker --timeout 10m` | - |
| read reports | `pondlet reports worker` | - |
| look at a silent worker | `pondlet peek worker --lines 40` | - |
| start a workflow | `pondlet run review "<task>"` | - |
| keep the human informed | `pondlet board append "- parser: done"` | - |

### Which folder each tool reads

Without `--tool`, `skill install` writes `.agents/skills/pondlet/SKILL.md` and
`.claude/skills/pondlet/SKILL.md`, which between them every tool below reads except Cursor and
Kiro. These folders were read from each tool's own documentation; no tool was run to confirm
them.

<!-- keys: skill-tools -->
| `--tool` | Folder | Notes |
|---|---|---|
| `claude` | `.claude/skills` | Claude Code does not read `.agents/skills`. |
| `codex` | `.agents/skills` | |
| `opencode` | `.agents/skills` | its own folder is `.opencode/skills` |
| `gemini` | `.agents/skills` | its own folder is `.gemini/skills` |
| `goose` | `.agents/skills` | |
| `qwen` | `.agents/skills` | its own folder is `.qwen/skills` |
| `copilot` | `.agents/skills` | its own folder is `.github/skills` |
| `cursor` | `.cursor/skills` | unconfirmed: its documentation page now redirects elsewhere |
| `amp` | `.agents/skills` | |
| `antigravity` | `.agents/skills` | |
| `kiro` | `.kiro/skills` | reads `.agents/skills` from its CLI 3.7.1 |
| `droid` | `.agents/skills` | |

### A team led by an agent CLI

```toml team
[workspace]
root = "lead"

[[agent]]
name = "lead"
run = ["claude"]

[[agent]]
name = "worker"
run = ["codex"]
```

Install the skill, `pondlet up`, then tell the lead what you want (`pondlet send lead "…"`, or
`pondlet attach lead` and type). It delegates with `pondlet send worker`, ends its turn, and is
woken by `[report from worker]` in its prompt.

## The built-in top agent

A root with `conductor = { … }` instead of `run` is the built-in top agent, the
**conductor**. The daemon runs it; it has no terminal, so `ls` shows its state as `conductor`,
and `attach`, `peek`, `send --raw`, `agent stop` and `agent start` on it answer `unsupported`.

### Without a brain

`conductor = {}` follows fixed rules during a workflow run: wires route each turn's output, the
run finishes when anything reaches its `finish` channel, `max_rounds` counts deliveries,
`timeout` is wall-clock, and the same text from the same sender typed into the same agent
twice is a loop (what you send is never counted as one): the message is held and, with no brain
to ask, the run waits on you ([below](#when-the-loop-guard-holds-a-message)). Reports made to the conductor go to you; one that no wire routes also makes the
run wait on you.

```toml team
[workspace]
name = "build-loop"
root = "conductor"

[[agent]]
name = "conductor"
conductor = {}

[[agent]]
name = "coder"
run = ["codex"]
listen = ["tasks"]

[[agent]]
name = "tester"
run = ["claude"]
can_send = ["done"]

[[channel]]
name = "tasks"

[[channel]]
name = "done"

[[wire]]
from = "coder"
to = "tester"
prompt = "Test this change:"

[[workflow]]
name = "build"
enter = "#tasks"
finish = "#done"
max_rounds = 4
```

A run of it, with stand-in agents (the coder reports, its wire carries the report to the tester,
the tester posts on `#done`):

```console
$ pondlet run build "fix the parser"
started run-4vb3z1mm; the task is posted at #tasks
run-4vb3z1mm  build  running
  task      fix the parser
  route     enters at #tasks, finishes at #done
  rounds    0 of 4
  started   2026-12-05 01:45:23 UTC+08:00 (0s ago) by user
  waiting   mail for coder
$ pondlet run log
run-4vb3z1mm  build  finished  (times are local, UTC+08:00)
01:45:23 started   build by user: fix the parser
01:45:23 posted    user → #tasks: fix the parser
01:45:23 round     1
01:45:23 typed     into coder (from user)
01:45:23 posted    coder → tester: Test this change:  parser.rs fixed; 14 tests pass
01:45:23 wire      coder → tester fired
01:45:23 reported  coder: parser.rs fixed; 14 tests pass
01:45:23 round     2
01:45:23 typed     into tester (from coder)
01:45:24 posted    tester → #done: all tests pass
01:45:24 ended     finished: tester posted on #done: all tests pass
$ pondlet ls
build-loop  ws-byq6djtr  done  2 running  …\src\build-loop
AGENT      STATE      SOURCE  INBOX  PASTE  PID    LAST
coder      done       osc 8s  -      -      16008  report → user: parser.rs…
conductor  conductor  -       -      -      -      the built-in top agent, run…
tester     done       osc 8s  -      -      12036
```

### With a brain

`conductor = { brain = ["claude", "-p"] }` adds judgement: the brain is any agent CLI's one-shot
mode, given as a command line. pondlet has no model access of its own; the brain is somebody
else's CLI. The example team `conductor` (`pondlet init --template conductor`,
[its README](../examples/teams/conductor/README.md)) is a coder and a tester run this way. The
brain is asked **only while a run goes**, and only when:

- a report arrives that no wire routes (for an agent whose hooks speak, decided at the end of the
  turn the report was made in: at most once per turn, and never about a turn a wire took);
- the run has **stalled**: every running agent idle or done, nothing being delivered or waiting,
  the brain not thinking, and the run not waiting on you;
- you write to it ([below](#talking-to-the-conductor)).

A `report --blocked` goes to you even during a run: the worker asked for a person. Outside a run,
reports for the conductor go to you, as without a brain.

**What the brain gets on stdin:** a short instruction (the reply format and the rules), the
conductor's own `role` or `role_text` (cut at 4 KiB), then one JSON block with the team's name,
the conductor's name, the workflow (task, `enter`, `finish`, rounds used and left, seconds left),
the trigger (a report and who sent it, your message, or a stall; text cut at 8 KiB), the roster
(each agent's name, first line of its role, parent, state and waiting mail), the last 20 run-log
lines, and what it may do.

**What it must answer:** one JSON object, alone, in one Markdown code fence, or as the only
balanced `{…}` with an `actions` key in its text:

```json
{"actions":[{"send":{"to":"coder","message":"Fix the failing test first."}}],"why":"the tester reported a failure"}
```

| Action | What it does |
|---|---|
| `{"send": {"to": "<agent or #channel>", "message": "…"}}` | sends as the conductor (`[from conductor]`); to an agent below it, or on a channel in its `can_send` |
| `{"finish": {"summary": "…"}}` | ends the run `finished`; must be last |
| `{"ask_human": {"question": "…"}}` | the run waits on you with the question; not with `finish` |
| `{"wait": {}}` | does nothing, logged |

At most three actions. A refused action is logged with the rule that refused it, and the others
are still performed. A reply that does not parse, a brain that exits non-zero, cannot start or
passes its `timeout` (default 5 minutes, at most 30) is asked once more with the error; a second
failure sets the run `blocked` - it still goes, and waits on you. A call cut short because the
daemon is stopping is not asked again. The same actions twice on an
unchanged situation end the run `out-of-rounds`.

Each brain call counts as a round. Its prompt and reply are in the run log (`pondlet run log`,
or the file with `--json`); a failed call's whole stderr is kept in
`<config>/workspaces/<id>/runs/<run>/brain-<call>-<attempt>.stderr`. The brain process is started
without the daemon's agent credential, in the conductor's `cwd`, with no shell, and its process
tree is ended when it answers, at its timeout, when the run ends and when the daemon stops (a
stopping daemon starts no brain, and waits for the one it ended to be gone before it exits).

The brain has been tested only with a stub that answers from a script. What `claude -p`,
`codex exec` or `gemini -p` print in practice was not tried; a reply wrapped in prose or in a
code fence is tolerated, an envelope such as a JSON output format is not.

### Talking to the conductor

During a run, `pondlet send <conductor> "<text>"` from you writes the text to the run log
(`posted: user → conductor`), resumes a run that waits on you, and asks the brain with your text
as the trigger. In the TUI, `m` on the conductor does the same. Without a run, or without a
brain, it is refused and says why:

```console
$ pondlet send conductor hi
error[unsupported]: 'conductor' is the built-in top agent without a brain: nothing would read the message
hint: give it one in pondlet.toml: conductor = { brain = ["<cli>", "<one-shot flag>"] }
next:
  pondlet send <worker> "<message>"
```

An agent may not send to the conductor: control flows down.

## When the loop guard holds a message

In a run, the same text from the same sender to the same agent a second time is not typed. The
run is held - nothing of it moves - and waits on its top agent:

- **An agent CLI as the top agent** gets a message from `pondlet` (through the ordinary
  delivery, so the gate and its briefing come first) that says who sent whom what, and the
  commands: `pondlet run let-through` (typed once more), `pondlet send <agent> "<another
  instruction>"` (the held message is dropped), `pondlet run stop --reason "<why>"`. The skill
  says the same. It has 10 minutes.
- **The conductor** is asked by its brain with a `loop` trigger (its `from`, `to`, `text`, and a
  note). A `send` goes on with another instruction (the held message is dropped); `finish`
  ends the run; `ask_human`, or only `wait`, hands the run to you. To have the same words
  typed once more, the brain sends them itself (it is another sender, so no loop).

Each costs a round, and `max_rounds` still ends the run. The run waits on **you** instead when
the top agent is the sender or the recipient of the looping message, is not running, is
blocked, is a conductor without a brain, has not acted in time, reports instead, or is stopped
meanwhile - and when the same loop comes back after it stepped in. Then you decide, with the
same three commands (only you may let it through now). `pondlet run log` has a `held` record
for each hand-over, and a `resumed` record that says what was done.

## When a run waits on you

A run waits on you when a report goes to you that no wire routes, when the brain asks
(`ask_human`), when the brain failed twice (`blocked`), or when a message the loop guard held
came to you (above). `pondlet run status`, `pondlet ls`, the
TUI's header and footer and the page all say so, with the question. Your next `send` - to an
agent, a channel, or the conductor - resumes it.
