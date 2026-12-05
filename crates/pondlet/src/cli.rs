//! The command line, as `clap` parses it. Every command has a `--json`
//! twin (a global flag) and examples in its `--help`; a test walks the whole
//! tree to keep it so.
//!
//! `--version` and `--help` are answered here alone: no file is read, no
//! daemon contacted, nothing spawned.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

/// The small terrarium for the coding agents you already have.
///
/// A team of agent CLIs (Claude Code, Codex, OpenCode, ...) described in a
/// committed team file, `pondlet.toml`, run by a per-user daemon that keeps
/// their terminals, their states and the rules of who may do what.
#[derive(Debug, Parser)]
#[command(
    name = "pondlet",
    // The Usage line says `pondlet`, not the file it was started as
    // (`pondlet.exe` on Windows).
    bin_name = "pondlet",
    version,
    about,
    arg_required_else_help = true,
    max_term_width = 80,
    after_help = "Examples:\n  pondlet init                 write a starter team file here\n  pondlet up                   start the team in this folder\n  pondlet ls                   who is doing what\n  pondlet attach lead          watch and type into an agent (Ctrl-] detaches)\n  pondlet serve status         is the daemon running?"
)]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub command: Command,
}

impl Cli {
    /// Free text takes every word after its start, including ones that
    /// begin with `-` (design 6.5) - and so, as clap parses it, also a flag
    /// written after the text (`pondlet send lead "fix it" --json`). This
    /// gives such flags back: the words at the very end of a text that are
    /// exactly one of the command's flags (`--json`, `--no-color`, and
    /// `send`'s `--raw`, `--enter`, `--escapes`, `report`'s `--blocked`)
    /// are taken as the flags. A text that must end in one of those words
    /// is given on stdin (`-`).
    pub fn lift_trailing_flags(mut self) -> Result<Self, String> {
        let global = &mut self.global;
        let mut take = |text: &mut Vec<String>, own: &mut [(&str, &mut bool)]| {
            while text.len() > 1 {
                let Some(last) = text.last() else { break };
                let word = last.as_str();
                if word == "--json" {
                    global.json = true;
                } else if word == "--no-color" {
                    global.no_color = true;
                } else if let Some((_, flag)) = own.iter_mut().find(|(name, _)| *name == word) {
                    **flag = true;
                } else {
                    break;
                }
                text.pop();
            }
        };
        match &mut self.command {
            Command::Send {
                agent,
                text,
                raw,
                enter,
                escapes,
                channel,
            } => {
                // *(step 12)* `--channel review` is `"#review"`: every word
                // after it is the message (the first one landed where an
                // agent's name goes).
                let on_channel = channel.is_some();
                if let Some(name) = channel.take() {
                    let name = name.strip_prefix('#').unwrap_or(&name).trim().to_owned();
                    if name.is_empty() {
                        return Err("--channel needs a channel's name: --channel review".to_owned());
                    }
                    let words: Vec<String> =
                        agent.take().into_iter().chain(text.drain(..)).collect();
                    if words.is_empty() {
                        return Err(format!(
                            "a message is needed: send --channel {name} <TEXT>, or - for stdin"
                        ));
                    }
                    *text = words;
                    *agent = Some(format!("#{name}"));
                }
                take(
                    text,
                    &mut [("--raw", raw), ("--enter", enter), ("--escapes", escapes)],
                );
                if (*enter || *escapes) && !*raw {
                    return Err("--enter and --escapes go with --raw".to_owned());
                }
                if on_channel && *raw {
                    return Err(
                        "--raw types into one agent's terminal; it does not go with --channel"
                            .to_owned(),
                    );
                }
            }
            Command::Report { text, blocked } => take(text, &mut [("--blocked", blocked)]),
            Command::Board(BoardCommand::Set { text } | BoardCommand::Append { text }) => {
                take(text, &mut []);
            }
            Command::Run { task, .. } => take(task, &mut []),
            _ => {}
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Args)]
pub struct Global {
    /// Print JSON instead of text: one object (or, with --watch, one per
    /// line). Errors are JSON too.
    #[arg(long, global = true)]
    pub json: bool,
    /// No colour. `NO_COLOR` does the same.
    #[arg(long = "no-color", global = true)]
    pub no_color: bool,
    /// The config directory (default: `PONDLET_CONFIG_DIR`, else the
    /// platform's).
    #[arg(long = "config-dir", global = true, value_name = "DIR")]
    pub config_dir: Option<PathBuf>,
    /// The workspace folder (default: the nearest folder upward with a
    /// `pondlet.toml`, else this one).
    #[arg(short = 'C', long = "dir", global = true, value_name = "DIR")]
    pub dir: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Write a starter `pondlet.toml` here. Never overwrites one.
    #[command(
        after_help = "Examples:\n  pondlet init\n  pondlet init --name review-team\n  pondlet init --list                  the example teams to start from\n  pondlet init --template review-team\n  pondlet -C ../other init\n\nA template is one of the example teams (examples/teams/ in pondlet's\nrepository). Its `run` lines name the agent CLIs it was written for: change\nthem to the ones you have, then `pondlet check`."
    )]
    Init {
        /// The workspace's name (default: the folder's name).
        #[arg(long)]
        name: Option<String>,
        /// Start from an example team instead of the two-agent starter.
        #[arg(long, value_name = "NAME", conflicts_with = "list")]
        template: Option<String>,
        /// List the example teams `--template` takes; writes nothing.
        #[arg(long)]
        list: bool,
    },
    /// Validate a team file and print every finding.
    #[command(
        after_help = "Examples:\n  pondlet check\n  pondlet check path/to/pondlet.toml\n  pondlet check --json"
    )]
    Check {
        /// The team file, or a folder holding one (default: the workspace's).
        path: Option<PathBuf>,
    },
    /// Start the team in this folder: every agent that is not running.
    #[command(after_help = "Examples:\n  pondlet up\n  pondlet -C ~/src/project up --json")]
    Up,
    /// Stop every agent of the team in this folder.
    #[command(after_help = "Examples:\n  pondlet down\n  pondlet down --json")]
    Down,
    /// The team's agents: state, inbox, last report, one line each.
    #[command(
        after_help = "Examples:\n  pondlet ls\n  pondlet ls --all\n  pondlet ls --watch --json     one JSON line per change, pushed"
    )]
    Ls {
        /// Every workspace that is up, not only this folder's.
        #[arg(long)]
        all: bool,
        /// Print again on every change (pushed by the daemon; no polling).
        #[arg(long)]
        watch: bool,
    },
    /// The workspace, or one agent, in detail.
    #[command(
        after_help = "Examples:\n  pondlet status\n  pondlet status lead\n  pondlet status --watch --json"
    )]
    Status {
        /// One agent.
        agent: Option<String>,
        /// Print again on every change (pushed by the daemon; no polling).
        #[arg(long)]
        watch: bool,
    },
    /// An agent's live terminal in yours. Ctrl-] detaches.
    #[command(
        after_help = "Examples:\n  pondlet attach lead\n\nCtrl-] (0x1d) detaches and leaves the agent running. Your terminal is put\nback as it was on every way out: detach, the agent exiting, the daemon\nstopping, an error."
    )]
    Attach {
        /// The agent whose terminal to show.
        agent: String,
    },
    /// Put a message in an agent's inbox (or a channel's); with --raw, type
    /// into its terminal now.
    #[command(
        after_help = "Examples:\n  pondlet send developer fix the failing test in parser.rs\n  pondlet send \"#review\" \"- parser.rs: done\"\n  pondlet send --channel review parser.rs is done   the same, no quotes\n  git diff | pondlet send reviewer -\n  pondlet send --raw lead y --enter      answer a prompt now\n  pondlet send --raw lead --escapes \"\\e[A\\r\"   arrow up, Enter\n\nWithout --raw the message waits in the inbox (ls and status show it) until the\ndelivery rule can type it safely: the agent idle, its terminal quiet. A text may\nstart with '-'; several words are joined with spaces; '-' alone reads stdin.\n--raw is the user's escape hatch: it writes the bytes at once (while a message\nis being delivered, right after that message's Enter).\n\nThe built-in top agent (a root with `conductor = { brain = [...] }`) has no\ninbox: while a workflow run goes, `pondlet send <conductor> <text>` hands your\ntext to its brain as the next thing to decide, and answers a run that waits on\nyou. With no run going it is refused: start one with `pondlet run`."
    )]
    Send {
        /// The agent, or "#channel" (every listener but you).
        #[arg(
            required_unless_present = "channel",
            allow_hyphen_values = true,
            value_name = "AGENT"
        )]
        agent: Option<String>,
        /// The message: words, or '-' for stdin.
        #[arg(
            required_unless_present = "channel",
            num_args = 1..,
            allow_hyphen_values = true,
            value_name = "TEXT"
        )]
        text: Vec<String>,
        /// Post on this channel instead of naming an agent: review or #review.
        #[arg(long, value_name = "NAME", conflicts_with = "raw")]
        channel: Option<String>,
        /// Write the text to the terminal now, as keystrokes (user only).
        #[arg(long)]
        raw: bool,
        /// With --raw: press Enter after the text.
        #[arg(long)]
        enter: bool,
        /// With --raw: interpret \r \n \t \e \0 \\ \xNN.
        #[arg(long)]
        escapes: bool,
    },
    /// Hand a report up to your parent (agents run this).
    #[command(
        after_help = "Examples:\n  pondlet report \"tests pass; changed parser.rs; next: review\"\n  pondlet report - built the parser, 14 tests pass\n  pondlet report --blocked \"which database should the migration target?\"\n\nRun inside an agent's terminal: pondlet knows the agent by PONDLET_TOKEN,\nwhich it sets when it starts the agent. A report goes to your parent's prompt\nas [report from <you>] (to the user when you have none). It fires your wires\nat once - unless your CLI's hooks are installed: then they fire when your\nturn ends, carrying its final message. It marks you done; --blocked marks you\nblocked until someone answers. '-' alone reads the report from stdin."
    )]
    Report {
        /// The report: words, or '-' for stdin.
        #[arg(required = true, num_args = 1.., allow_hyphen_values = true, value_name = "TEXT")]
        text: Vec<String>,
        /// Ask for help: the agent shows as blocked until answered.
        #[arg(long)]
        blocked: bool,
    },
    /// The workspace's status board.
    #[command(
        subcommand,
        after_help = "Examples:\n  pondlet board show\n  pondlet board set \"# Goal\"\n  echo \"- done: parser\" | pondlet board append -"
    )]
    Board(BoardCommand),
    /// Agents at run time: add, rm, stop, start.
    #[command(
        subcommand,
        after_help = "Examples:\n  pondlet agent add tester --like worker\n  pondlet agent add scratch -- my-agent --flag\n  pondlet agent stop worker\n  pondlet agent start worker"
    )]
    Agent(AgentCommand),
    /// Wait until a report arrives (from these agents, or any you may read).
    #[command(
        after_help = "Examples:\n  pondlet wait\n  pondlet wait worker tester --timeout 9m\n  pondlet wait --json; echo $?\n\nWoken by the report itself; nothing polls. Exit 0 with the reports, or 5 when\nthe timeout passed with none (not a failure: --json says timed_out). An agent's\nown reports handed to it this way are marked read, not typed in again."
    )]
    Wait {
        /// Only reports from these agents.
        agents: Vec<String>,
        /// How long to wait: 30s, 9m, 1h.
        #[arg(long, default_value = "10m", value_name = "DUR")]
        timeout: String,
    },
    /// The reports handed up, newest last.
    #[command(
        after_help = "Examples:\n  pondlet reports\n  pondlet reports worker\n  pondlet reports --json"
    )]
    Reports {
        /// Only this agent's.
        agent: Option<String>,
    },
    /// An agent's recent screen as plain text, without attaching.
    #[command(
        after_help = "Examples:\n  pondlet peek worker\n  pondlet peek worker --lines 80\n\nThe terminal's recent output, interpreted the way a terminal would (cursor\nmoves, redraws, the alternate screen), so what comes out is what a person\nwould read. For a worker that is stuck or silent; reports are the way up."
    )]
    Peek {
        /// The agent whose screen to print.
        agent: String,
        /// How many lines (default: the screen's height).
        #[arg(short = 'n', long)]
        lines: Option<usize>,
    },
    /// Run a workflow: post a task at its `enter`; status, stop, log,
    /// let-through.
    #[command(
        args_conflicts_with_subcommands = true,
        subcommand_negates_reqs = true,
        after_help = "Examples:\n  pondlet run review fix the flaky test in parser.rs\n  pondlet run status\n  pondlet run log\n  pondlet run stop run-7qk2m9xb\n  pondlet run let-through\n\nOne run at a time per workspace. It ends as finished (something reached its\nfinish channel), stopped, timed-out, out-of-rounds or failed (an agent died).\nA message the loop guard caught (the same text from the same sender to the\nsame agent twice) is held: the run waits on the top agent, then on you."
    )]
    Run {
        #[command(subcommand)]
        command: Option<RunCommand>,
        /// The workflow (a [[workflow]] of the team file).
        #[arg(required = true)]
        workflow: Option<String>,
        /// The task: words, or '-' for stdin.
        #[arg(required = true, num_args = 1.., allow_hyphen_values = true, value_name = "TASK")]
        task: Vec<String>,
    },
    /// The skill that teaches an agentic tool to lead or work in a team.
    #[command(
        subcommand,
        after_help = "Examples:\n  pondlet skill print\n  pondlet skill install\n  pondlet skill install --tool claude"
    )]
    Skill(SkillCommand),
    /// The daemon: start, status, stop, restart, logs.
    #[command(
        subcommand,
        after_help = "Examples:\n  pondlet serve start\n  pondlet serve status     exit 0 running, 3 stopped, 4 stale\n  pondlet serve logs -f"
    )]
    Serve(ServeCommand),
    /// Turn the team into a KohakuTerrarium package (no daemon, no network).
    #[command(
        after_help = "Examples:\n  pondlet graduate --to kt\n  pondlet graduate --to kt --out kt/review-team --force\n  pondlet graduate --to kt --json\n\nReads pondlet.toml (it must pass `pondlet check`) and writes a package:\nkohaku.yaml, terrariums/<team>/terrarium.yaml, creatures/<agent>/, and\nGRADUATION.md, which lists what was lost or changed and the commands to run\nnext. The default --out is graduate/kt/<team> inside the workspace; --out must\nstay inside the workspace. A folder that is not empty is refused unless\n--force, which writes over files of the same name and deletes nothing.\nKohakuTerrarium need not be installed."
    )]
    Graduate {
        /// The target: `kt` (KohakuTerrarium), the only one.
        #[arg(long, value_name = "TARGET")]
        to: String,
        /// The package folder (default: graduate/kt/<team> in the workspace).
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
        /// Write into a folder that is not empty.
        #[arg(long)]
        force: bool,
    },
    /// Developer check: run a program in the built-in PTY backend.
    #[command(
        name = "dev-pty",
        hide = true,
        after_help = "Examples:\n  pondlet dev-pty -- cmd /c echo hi"
    )]
    DevPty {
        /// How long to let it run.
        #[arg(long, default_value_t = 5)]
        seconds: u64,
        /// Type this into it once it started.
        #[arg(long)]
        send: Option<String>,
        /// The program and its arguments, after --.
        #[arg(required = true, last = true)]
        argv: Vec<String>,
    },
    /// The team on one screen: agents, their screens, mail, runs, the
    /// board, the log. Bare `pondlet` in a terminal opens it too.
    #[command(
        after_help = "Examples:\n  pondlet tui\n  pondlet tui --layout wall\n  pondlet tui --snapshot --size 80x24          one frame as text, no terminal\n  pondlet tui --snapshot --ansi --press x       with colour, after pressing x\n\nKeys are on the screen: every highlighted letter in a border is a button.\n? lists them. q quits; the agents keep running. PONDLET_TUI_GLYPHS=ascii\ndraws ASCII instead of the box and state glyphs (unicode: the usual ones)."
    )]
    Tui(TuiArgs),
    /// Layouts: how the TUI (and the page) arrange their panels.
    #[command(
        subcommand,
        after_help = "Examples:\n  pondlet layout list\n  pondlet layout show overview\n  pondlet layout export overview --out mine.json\n  pondlet layout import mine.json\n  pondlet layout apply mine\n\nA layout is JSON: {id, name, description, tabs:[{id, title, root}]}; a node is\n{type:\"split\", dir:\"row\"|\"column\", sizes:[percent...], children:[...]} or\n{type:\"pane\", panels:[{panel, params}], active}. Panels: tree, terminal\n(params.agent: @selected, @root, @1..@12 or a name), inbox, runs, board,\nlog, <mod>/<panel>. A workspace's .pondlet/layouts/ wins over yours\n(<config>/layouts/), which wins over the built-in ones.\n\nTemplates (focus, pair, review, dashboard) are listed apart and are not in\nthe L cycle: `layout apply <template>` copies one into yours and makes it\nactive; `tui --layout <template>` tries one without copying it."
    )]
    Layout(LayoutCommand),
    /// Mods: panels, actions and event hooks, as commands
    /// run with a credential that carries only what they declare.
    #[command(
        subcommand,
        after_help = "Examples:
  pondlet mod new my-mod                 a small working example
  pondlet mod install ./my-mod           shows what it runs and asks
  pondlet mod install owner/repo@v1.0.0  fetched with git
  pondlet mod list
  pondlet mod run my-mod/hello
  pondlet mod panel my-mod/team

A mod is a folder with pondlet-mod.toml. Installing it is the trust decision:
you see every command it can run and every permission its credential gets.
Nothing of it runs at install; event hooks stay off until `mod events ID on`."
    )]
    Mod(ModCommand),
    /// The page: the team in a browser on this machine, the TUI's twin.
    #[command(
        args_conflicts_with_subcommands = true,
        after_help = "Examples:
  pondlet page                 serve it; print and open a sign-in address
  pondlet page --no-open       print the address only
  pondlet page --port 7741     on a port of your choosing
  pondlet page status
  pondlet page stop

It listens on this machine only (127.0.0.1 and ::1). The address signs in once,
within 60 s; the browser then keeps a session until `pondlet page stop` or
`pondlet serve stop`. Run `pondlet page` again for a new address: the page
stays where it is. The daemon serving it does not exit when idle."
    )]
    Page(PageArgs),
    /// What an agent CLI's hook runs; pondlet installs it per run.
    /// Reads the hook's payload, tells the daemon, always exits 0.
    #[command(
        hide = true,
        after_help = "Examples:\n  pondlet hook claude Stop          the payload on stdin\n  pondlet hook codex notify '{\"type\":\"agent-turn-complete\"}'\n\nRun by the agent CLI, never by hand: it needs the agent's PONDLET_TOKEN, prints\nnothing (Gemini CLI gets {}), and exits 0 even when the daemon is gone."
    )]
    Hook {
        /// The hook adapter: claude, codex, gemini, qwen, droid.
        tool: String,
        /// The tool's own event name.
        event: String,
        /// The payload, for a tool that passes it as an argument (Codex).
        #[arg(num_args = 0.., allow_hyphen_values = true, trailing_var_arg = true)]
        payload: Vec<String>,
    },
}

// *(step 6, mods)* `pondlet mod ...`.
#[derive(Debug, Subcommand)]
pub enum ModCommand {
    /// Install a mod from a folder or owner/repo[@ref]: shows every command
    /// and permission, then asks.
    #[command(after_help = "Examples:
  pondlet mod install ./my-mod
  pondlet mod install owner/repo@v1.0.0 --yes
  pondlet mod install ./team-mod --workspace    into .pondlet/mods, for here

A folder is copied (never linked: what you said yes to cannot change under
you); owner/repo is fetched with the system's git at the ref, and the lock
file records the commit. With no terminal and no --yes it refuses.")]
    Install {
        /// A folder, or owner/repo[@ref] on GitHub.
        source: String,
        /// For this workspace (`.pondlet/mods/`), which wins over yours.
        #[arg(long)]
        workspace: bool,
        /// Install without asking (you read what it runs first).
        #[arg(long)]
        yes: bool,
    },
    /// The mods installed here (the workspace's, then yours) and their state.
    #[command(after_help = "Examples:
  pondlet mod list
  pondlet mod list --json")]
    List,
    /// Fetch or copy installed mods again; asks when they would run or may
    /// do more than before.
    #[command(after_help = "Examples:
  pondlet mod update
  pondlet mod update my-mod --yes")]
    Update {
        /// The mod (default: every mod installed here).
        id: Option<String>,
        /// Update without asking, also when it would run or do more.
        #[arg(long)]
        yes: bool,
    },
    /// Remove a mod: its files and its lock entry; asks before its state.
    #[command(after_help = "Examples:
  pondlet mod remove my-mod
  pondlet mod remove team-mod --workspace --yes

Its settings folder (PONDLET_MOD_CONFIG_DIR) is kept; its state folder
(PONDLET_MOD_STATE_DIR) is deleted only when you say so or give --yes.")]
    Remove {
        /// The mod to remove.
        id: String,
        /// The workspace's mod of that id, not yours.
        #[arg(long)]
        workspace: bool,
        /// Also delete its state folder, without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Write a small working example mod into a new folder.
    #[command(after_help = "Examples:
  pondlet mod new my-mod
  pondlet mod new mods/notify")]
    New {
        /// A new or empty folder; the mod's id is made from its name.
        dir: PathBuf,
    },
    /// Run a mod's action once and print what it printed.
    #[command(after_help = "Examples:
  pondlet mod run my-mod/hello
  pondlet mod run my-mod/hello --agent worker
  pondlet mod run my-mod/hello --global")]
    Run {
        /// <mod>/<action>.
        target: String,
        /// Run it for this agent (an `agent` context).
        #[arg(long)]
        agent: Option<String>,
        /// Run it for this run (a `run` context; default: the one going).
        #[arg(long)]
        run: Option<String>,
        /// Run it with no workspace (a `global` context).
        #[arg(long)]
        global: bool,
    },
    /// Run a mod's panel once and print its output.
    #[command(after_help = "Examples:
  pondlet mod panel my-mod/team
  pondlet mod panel my-mod/team --json")]
    Panel {
        /// <mod>/<panel>.
        target: String,
        /// Run it with no workspace (a `global` context).
        #[arg(long)]
        global: bool,
    },
    /// Turn a mod's event hooks on or off (off at install).
    #[command(after_help = "Examples:
  pondlet mod events my-mod on
  pondlet mod events team-mod off --workspace")]
    Events {
        /// The mod.
        id: String,
        /// on or off.
        state: String,
        /// The workspace's mod of that id, not yours.
        #[arg(long)]
        workspace: bool,
    },
    /// For a mod's own commands: what they were run for, from
    /// PONDLET_CONTEXT_JSON (and PONDLET_EVENT_JSON as `event`), as a
    /// value, a line, or the arguments of a program it runs.
    #[command(after_help = "Examples:
  pondlet mod context                          the whole context, as JSON
  pondlet mod context agent.name               one value
  pondlet mod context --format \"{agent.name} is {event.state}\"
  pondlet mod context --run -- git -C {workspace.dir} status --short

A {key} is a dotted path into the context; the event's own fields are under
`event`. A missing key is an error for KEY and empty in --format and --run.
--run starts the program directly (no shell), each {key} filled into the
argument it is in, so a value with spaces or quotes stays one argument; the
program itself is taken as written. It exits with the program's exit code.
It talks to no daemon.")]
    Context {
        /// A dotted path (`workspace.dir`); without one, all of it.
        key: Option<String>,
        /// Print this line with each {key} filled in ({{ and }} are braces).
        #[arg(long, value_name = "TEXT", conflicts_with_all = ["key", "run"])]
        format: Option<String>,
        /// Run the program after `--` with each {key} in its arguments
        /// filled in.
        #[arg(long, conflicts_with = "key", requires = "program")]
        run: bool,
        /// The program and its arguments, for --run.
        #[arg(last = true, value_name = "PROGRAM", requires = "run")]
        program: Vec<String>,
    },
}

// *(step 7)* `pondlet page`.
#[derive(Debug, Args)]
pub struct PageArgs {
    #[command(subcommand)]
    pub command: Option<PageCommand>,
    /// Listen on this port (default: the one it had, else one the system
    /// picks).
    #[arg(long, value_name = "N")]
    pub port: Option<u16>,
    /// Print the address; do not open a browser.
    #[arg(long)]
    pub no_open: bool,
}

#[derive(Debug, Subcommand)]
pub enum PageCommand {
    /// Is the page served, where, to how many? Exit 0 served, 3 not.
    #[command(after_help = "Examples:
  pondlet page status
  pondlet page status --json")]
    Status,
    /// Stop serving it: open pages close, sign-ins end, the port is freed.
    #[command(after_help = "Examples:
  pondlet page stop
  pondlet page stop --json")]
    Stop,
}

#[derive(Debug, Clone, Default, Args)]
pub struct TuiArgs {
    /// Print one frame from live data as text and exit (no terminal
    /// needed; never starts the daemon).
    #[arg(long)]
    pub snapshot: bool,
    /// The snapshot's size, COLSxROWS (default 110x30).
    #[arg(long, value_name = "WxH")]
    pub size: Option<String>,
    /// Draw this layout instead of the active one.
    #[arg(long, value_name = "ID")]
    pub layout: Option<String>,
    /// The snapshot with its colours (ANSI escape sequences).
    #[arg(long)]
    pub ansi: bool,
    /// The snapshot's tab of the layout, from 1.
    #[arg(long, value_name = "N")]
    pub tab: Option<usize>,
    /// Select this agent first.
    #[arg(long, value_name = "AGENT")]
    pub select: Option<String>,
    /// The snapshot after these keys (\t tab, \r enter, \e esc); nothing
    /// they would do is sent.
    #[arg(long, value_name = "KEYS")]
    pub press: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum LayoutCommand {
    /// Every layout, where it comes from, which is active.
    #[command(after_help = "Examples:\n  pondlet layout list\n  pondlet layout list --json")]
    List,
    /// One layout: its tabs and panes.
    #[command(
        after_help = "Examples:\n  pondlet layout show overview\n  pondlet layout show wall --json"
    )]
    Show {
        /// The layout's id (`layout list` shows them).
        id: String,
    },
    /// Print a layout as its JSON file (or write it with --out).
    #[command(
        after_help = "Examples:\n  pondlet layout export overview\n  pondlet layout export runs --out my-runs.json"
    )]
    Export {
        /// The layout's id.
        id: String,
        /// Write it to this file (never over one).
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// Make a layout the one the TUI draws. Touches no agent's terminal.
    #[command(
        after_help = "Examples:\n  pondlet layout apply wall\n  pondlet layout apply overview --json\n  pondlet layout apply focus          a template: copied into yours first\n\nIt only records the choice: no agent is stopped, restarted, resized or\nsignalled. An open TUI switches to it at once (with no daemon running, when\nit next wakes: its minute, or its window getting the focus). A template is\ncopied to <config>/layouts/<id>.json first (unless you have a layout of that\nid), and is yours from then on. The page's L chooser tries a template\nwithout copying it, or adds it to your layouts as this does."
    )]
    Apply {
        /// The layout's (or a template's) id.
        id: String,
    },
    /// Check a layout file and add it to yours (or the workspace's).
    #[command(
        after_help = "Examples:\n  pondlet layout import mine.json\n  pondlet layout import team.json --workspace     shared via .pondlet/layouts\n  pondlet layout import mine.json --force         replace one of that id"
    )]
    Import {
        /// The layout's JSON file.
        file: PathBuf,
        /// Into the workspace's `.pondlet/layouts/`, to commit and share.
        #[arg(long)]
        workspace: bool,
        /// Replace a layout of the same id there.
        #[arg(long)]
        force: bool,
    },
    /// Remove one of your layouts (or, with --workspace, the workspace's).
    #[command(
        after_help = "Examples:\n  pondlet layout rm mine\n  pondlet layout rm team --workspace\n\nBuilt-in layouts cannot be removed; one of yours with a built-in's id goes\nback to the built-in."
    )]
    Rm {
        /// The layout's id.
        id: String,
        /// The workspace's layout of that id, not yours.
        #[arg(long)]
        workspace: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum BoardCommand {
    /// Print the board.
    #[command(after_help = "Examples:\n  pondlet board show\n  pondlet board show --json")]
    Show,
    /// Replace the board. `-` reads it from stdin.
    #[command(
        after_help = "Examples:\n  pondlet board set \"# Goal: ship the parser\"\n  pondlet board set - < BOARD.md"
    )]
    Set {
        /// The Markdown: words, or '-' for stdin.
        #[arg(required = true, num_args = 1.., allow_hyphen_values = true, value_name = "TEXT")]
        text: Vec<String>,
    },
    /// Add a line to the end. `-` reads it from stdin.
    #[command(
        after_help = "Examples:\n  pondlet board append - blocked: need the API key\n  pondlet board append \"- [x] parser\""
    )]
    Append {
        /// The Markdown: words, or '-' for stdin.
        #[arg(required = true, num_args = 1.., allow_hyphen_values = true, value_name = "TEXT")]
        text: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Add an agent below you (or below --parent) and start it.
    #[command(
        after_help = "Examples:\n  pondlet agent add tester --like worker\n  pondlet agent add helper --parent dev -- my-agent --yolo\n\n--like copies an agent's argv, role, channels and delivery; an argv after --\nreplaces the argv. A run-time agent is never privileged and is not written\ninto the team file."
    )]
    Add {
        /// The new agent's name.
        name: String,
        /// Copy this agent's settings.
        #[arg(long, value_name = "AGENT")]
        like: Option<String>,
        /// The new agent's parent (default: you; for the user, the root).
        #[arg(long, value_name = "AGENT")]
        parent: Option<String>,
        /// The exact argv to run, after --.
        #[arg(last = true, value_name = "ARGV")]
        argv: Vec<String>,
    },
    /// Stop an agent (if running) and remove it.
    #[command(after_help = "Examples:\n  pondlet agent rm tester")]
    Rm {
        /// The agent to remove.
        name: String,
    },
    /// Stop an agent's terminal; it stays in the team.
    #[command(after_help = "Examples:\n  pondlet agent stop worker")]
    Stop {
        /// The agent to stop.
        name: String,
    },
    /// Start a stopped agent again.
    #[command(after_help = "Examples:\n  pondlet agent start worker")]
    Start {
        /// The agent to start.
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum RunCommand {
    /// Where a run is: who holds it, rounds used, time left.
    #[command(
        after_help = "Examples:\n  pondlet run status\n  pondlet run status run-7qk2m9xb --json"
    )]
    Status {
        /// The run (default: the one going, else the latest).
        run: Option<String>,
    },
    /// Stop a run; the agents stay, idle, and its waiting mail is dropped.
    #[command(
        after_help = "Examples:\n  pondlet run stop\n  pondlet run stop run-7qk2m9xb\n  pondlet run stop --reason \"the reviewer keeps asking the same thing\""
    )]
    Stop {
        /// The run (default: the one going).
        run: Option<String>,
        /// Why: said in how the run ended.
        #[arg(long, value_name = "TEXT")]
        reason: Option<String>,
    },
    /// The run the loop guard held goes on: the held message is typed once
    /// more. For you, and for the top agent while the run waits on it.
    #[command(
        name = "let-through",
        after_help = "Examples:\n  pondlet run let-through\n  pondlet run let-through run-7qk2m9xb --json\n\nTo go on with another instruction instead, send it (`pondlet send`): the\nheld message is dropped. To end the run: `pondlet run stop --reason \"<why>\"`."
    )]
    LetThrough {
        /// The run (default: the one going).
        run: Option<String>,
    },
    /// A run's log as a readable trail.
    #[command(after_help = "Examples:\n  pondlet run log\n  pondlet run log run-7qk2m9xb --json")]
    Log {
        /// The run (default: the one going, else the latest).
        run: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum SkillCommand {
    /// Write the skill (SKILL.md) to stdout.
    #[command(
        after_help = "Examples:\n  pondlet skill print\n  pondlet skill print > SKILL.md\n  pondlet skill print --json"
    )]
    Print {
        /// Also say, on stderr, where this tool reads it (claude, codex,
        /// opencode, gemini, goose, qwen, copilot, cursor, amp, antigravity,
        /// kiro, droid); stdout stays the skill alone.
        #[arg(long, value_name = "NAME")]
        tool: Option<String>,
    },
    /// Put the skill where agent tools read project skills.
    #[command(
        after_help = "Examples:\n  pondlet skill install                 .agents/skills and .claude/skills\n  pondlet skill install --tool claude   .claude/skills only\n  pondlet -C ../project skill install\n\nIt writes inside the workspace folder (-C, else the nearest folder upward with\na team file, else this one) and says exactly which files it wrote. Running it\nagain changes nothing. Only --global writes into your home directory."
    )]
    Install {
        /// Only the folder this tool reads (default: .agents/skills, read by
        /// every tool but Claude Code, and .claude/skills).
        #[arg(long, value_name = "NAME")]
        tool: Option<String>,
        /// Install for your user account instead (under your home
        /// directory), not into the project.
        #[arg(long)]
        global: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ServeCommand {
    /// Start the daemon. Already running is success.
    #[command(
        after_help = "Examples:\n  pondlet serve start\n  pondlet serve start --json\n\nAn explicitly started daemon never exits on idleness; one a command started on\ndemand exits after a quiet period with nothing running."
    )]
    Start,
    /// Is it running? Exit 0 running, 3 stopped, 4 stale (cleaned).
    #[command(
        after_help = "Examples:\n  pondlet serve status\n  pondlet serve status --json; echo $?"
    )]
    Status,
    /// Stop it: every agent is stopped first.
    #[command(after_help = "Examples:\n  pondlet serve stop\n  pondlet serve stop --timeout 10")]
    Stop {
        /// Seconds to wait for a graceful stop before ending the process
        /// tree.
        #[arg(long, default_value_t = 60)]
        timeout: u64,
    },
    /// Stop, then start. Every agent is stopped.
    #[command(after_help = "Examples:\n  pondlet serve restart")]
    Restart {
        /// Seconds to wait for a graceful stop before ending the process
        /// tree.
        #[arg(long, default_value_t = 60)]
        timeout: u64,
    },
    /// The daemon's log.
    #[command(
        after_help = "Examples:\n  pondlet serve logs\n  pondlet serve logs -n 200\n  pondlet serve logs -f      follow (pushed by the daemon)"
    )]
    Logs {
        /// Keep printing new lines as the daemon writes them.
        #[arg(short = 'f', long)]
        follow: bool,
        /// How many lines to print first.
        #[arg(short = 'n', long = "lines", default_value_t = 50)]
        lines: usize,
    },
    /// Run the daemon in this process (what `start` launches).
    #[command(hide = true, after_help = "Examples:\n  pondlet serve run --on-demand")]
    Run {
        /// Started by a command, not by you: exit after a quiet period.
        #[arg(long)]
        on_demand: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("pondlet").chain(args.iter().copied()))
            .unwrap_or_else(|error| panic!("{args:?}: {error}"))
            .lift_trailing_flags()
            .unwrap()
    }

    fn words(text: &[&str]) -> Vec<String> {
        text.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn free_text_may_start_with_a_dash_and_be_several_words() {
        let Command::Report { text, blocked } = parse(&["report", "- built it"]).command else {
            panic!()
        };
        assert_eq!((text, blocked), (words(&["- built it"]), false));
        let Command::Report { text, blocked } =
            parse(&["report", "--blocked", "-", "which", "db?"]).command
        else {
            panic!()
        };
        assert_eq!((text, blocked), (words(&["-", "which", "db?"]), true));
        let Command::Report { text, .. } = parse(&["report", "-"]).command else {
            panic!()
        };
        assert_eq!(text, words(&["-"]));
        let Command::Report { text, .. } = parse(&["report", "-x", "--y", "z"]).command else {
            panic!()
        };
        assert_eq!(text, words(&["-x", "--y", "z"]));

        let Command::Board(BoardCommand::Append { text }) =
            parse(&["board", "append", "- step two"]).command
        else {
            panic!()
        };
        assert_eq!(text, words(&["- step two"]));
        let Command::Board(BoardCommand::Set { text }) =
            parse(&["board", "set", "-", "item"]).command
        else {
            panic!()
        };
        assert_eq!(text, words(&["-", "item"]));

        let cli = parse(&["send", "lead", "- please", "review", "--json"]);
        assert!(
            cli.global.json,
            "a known flag after the text is still a flag"
        );
        let Command::Send { agent, text, .. } = cli.command else {
            panic!()
        };
        assert_eq!(agent.as_deref(), Some("lead"));
        assert_eq!(text, words(&["- please", "review"]));
        let Command::Send {
            agent,
            text,
            raw,
            enter,
            ..
        } = parse(&["send", "--raw", "lead", "y", "--enter"]).command
        else {
            panic!()
        };
        assert_eq!(
            (agent.as_deref(), text, raw, enter),
            (Some("lead"), words(&["y"]), true, true)
        );
        let Command::Send { agent, .. } = parse(&["send", "#review", "x"]).command else {
            panic!()
        };
        assert_eq!(agent.as_deref(), Some("#review"));
        // *(step 12)* `--channel review` (or `#review`) is the same: every
        // word after it is the message, a first word with `-` included.
        for spelling in ["review", "#review"] {
            let cli = parse(&[
                "send",
                "--channel",
                spelling,
                "- parser.rs:",
                "done",
                "--json",
            ]);
            assert!(cli.global.json);
            let Command::Send { agent, text, .. } = cli.command else {
                panic!()
            };
            assert_eq!(agent.as_deref(), Some("#review"));
            assert_eq!(text, words(&["- parser.rs:", "done"]));
        }
        let Command::Send { agent, text, .. } =
            parse(&["send", "--channel", "review", "-"]).command
        else {
            panic!()
        };
        assert_eq!((agent.as_deref(), text), (Some("#review"), words(&["-"])));
        let Command::Send { agent, text, .. } =
            parse(&["send", "hi", "--channel", "review"]).command
        else {
            panic!()
        };
        assert_eq!((agent.as_deref(), text), (Some("#review"), words(&["hi"])));
        // Flags before the agent are still flags.
        let cli = parse(&["send", "--json", "--no-color", "lead", "hi"]);
        assert!(cli.global.json && cli.global.no_color);
        let Command::Send { agent, .. } = cli.command else {
            panic!()
        };
        assert_eq!(agent.as_deref(), Some("lead"));
        for wrong in [
            &["send", "--channel", "review"][..],
            &["send", "--channel", "#", "x"],
            &["send", "--channel", "review", "--raw", "x"],
            &["send", "--channel", "review", "x", "--raw"],
        ] {
            let parsed =
                Cli::try_parse_from(std::iter::once("pondlet").chain(wrong.iter().copied()))
                    .map_err(|error| error.to_string())
                    .and_then(Cli::lift_trailing_flags);
            assert!(parsed.is_err(), "{wrong:?} was taken");
        }
        // A flag word inside the text stays text; only the end is lifted.
        let cli = parse(&["report", "use", "--json", "output", "--no-color"]);
        assert!(cli.global.no_color && !cli.global.json);
        let Command::Report { text, .. } = cli.command else {
            panic!()
        };
        assert_eq!(text, words(&["use", "--json", "output"]));
        // A text of one flag word alone stays text.
        let Command::Report { text, .. } = parse(&["report", "--", "--json"]).command else {
            panic!()
        };
        assert_eq!(text, words(&["--json"]));
        let enter_alone = Cli::try_parse_from(["pondlet", "send", "lead", "x", "--enter"])
            .unwrap()
            .lift_trailing_flags();
        assert!(enter_alone.is_err());
    }

    #[test]
    fn run_takes_a_workflow_and_a_task_or_a_subcommand() {
        let Command::Run {
            command,
            workflow,
            task,
        } = parse(&["run", "review", "fix", "- the parser"]).command
        else {
            panic!()
        };
        assert!(command.is_none());
        assert_eq!(workflow.as_deref(), Some("review"));
        assert_eq!(task, words(&["fix", "- the parser"]));
        for (args, expected) in [
            (&["run", "status"][..], "status"),
            (&["run", "status", "run-7qk2m9xb"], "status"),
            (&["run", "stop"], "stop"),
            (&["run", "log", "run-7qk2m9xb"], "log"),
            (&["run", "stop", "--reason", "looping"], "stop"),
            (&["run", "let-through"], "let-through"),
            (&["run", "let-through", "run-7qk2m9xb"], "let-through"),
        ] {
            let Command::Run { command, .. } = parse(args).command else {
                panic!()
            };
            let name = match command {
                Some(RunCommand::Status { .. }) => "status",
                Some(RunCommand::Stop { .. }) => "stop",
                Some(RunCommand::Log { .. }) => "log",
                Some(RunCommand::LetThrough { .. }) => "let-through",
                None => "none",
            };
            assert_eq!(name, expected, "{args:?}");
        }
        assert!(Cli::try_parse_from(["pondlet", "run", "review"]).is_err());
    }

    #[test]
    fn agent_add_takes_an_argv_after_the_separator() {
        let Command::Agent(AgentCommand::Add {
            name,
            like,
            parent,
            argv,
        }) = parse(&["agent", "add", "t", "--parent", "dev", "--", "x", "--flag"]).command
        else {
            panic!()
        };
        assert_eq!(name, "t");
        assert_eq!(like, None);
        assert_eq!(parent.as_deref(), Some("dev"));
        assert_eq!(argv, words(&["x", "--flag"]));
    }
}
