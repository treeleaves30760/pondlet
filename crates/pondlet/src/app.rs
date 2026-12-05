//! Running a parsed command: the context every command shares, the
//! commands themselves, and how their results and errors are printed.

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use pondlet_core::board::BoardMode;
use pondlet_core::team::{Finding, Severity};
use pondlet_core::{APP, Team, env_var, team_file_name};
use serde_json::{Value, json};

use crate::cli::{
    AgentCommand, BoardCommand, Cli, Command, RunCommand, ServeCommand, SkillCommand,
};
use crate::client::{Client, ClientError};
use crate::endpoint::{self, Endpoint};
use crate::output::{self, Paint, Style, Table, ago, render_error, state_paint, truncate};
use crate::protocol::{
    AgentView, BoardData, DownData, ErrorBody, LsData, RawData, ReportData, Request, SendData,
    ServerFrame, UpData, WorkspaceView, code,
};
use crate::util::{b64_encode, escape_for_terminal, unescape};

/// A failed command: what to print, and the exit code.
#[derive(Debug)]
pub struct CliError {
    pub body: ErrorBody,
    pub exit: u8,
}

impl CliError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            body: ErrorBody::new(code, message),
            exit: 1,
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.body.hint = Some(hint.into());
        self
    }

    pub fn next(mut self, command: impl Into<String>) -> Self {
        self.body.next.push(command.into());
        self
    }
}

impl From<ErrorBody> for CliError {
    fn from(body: ErrorBody) -> Self {
        Self { body, exit: 1 }
    }
}

impl From<ClientError> for CliError {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Daemon(body) => body.into(),
            ClientError::NotRunning => not_running(),
            ClientError::Io(error) => CliError::new(code::IO, error.to_string())
                .hint("the daemon may have stopped or restarted")
                .next(format!("{APP} serve status")),
        }
    }
}

pub fn not_running() -> CliError {
    CliError::new(code::NOT_RUNNING, "the daemon is not running")
        .hint("an agent's command does not start one; the user's commands do")
        .next(format!("{APP} serve start"))
}

/// A finished command: its JSON twin, its text, its exit code.
pub struct Done {
    pub json: Value,
    pub text: String,
    pub exit: u8,
}

impl Done {
    pub fn new(json: Value, text: impl Into<String>) -> Self {
        Self {
            json,
            text: text.into(),
            exit: 0,
        }
    }
}

/// What every command shares.
pub struct Ctx {
    pub json: bool,
    pub style: Style,
    pub width: usize,
    pub config_dir: PathBuf,
    pub dir_flag: Option<PathBuf>,
    /// An agent's credential, from its environment.
    pub token: Option<String>,
    pub main_started: Instant,
}

impl Ctx {
    pub fn from_cli(cli: &Cli, main_started: Instant) -> Result<Self, CliError> {
        let env = |name: &str| std::env::var(name).ok();
        let config_dir = pondlet_core::paths::config_dir(cli.global.config_dir.as_deref())
            .map_err(|error| CliError::new(code::INVALID, error.to_string()))?;
        Ok(Self {
            json: cli.global.json,
            style: Style {
                color: output::color_enabled(cli.global.no_color, env),
            },
            width: output::terminal_width(env),
            config_dir,
            dir_flag: cli.global.dir.clone(),
            token: std::env::var(env_var("TOKEN"))
                .ok()
                .filter(|token| !token.is_empty()),
            main_started,
        })
    }

    /// The folder the command is about: `-C`, else the nearest folder
    /// upward that has a team file, else the current one.
    pub fn workspace_dir(&self) -> Result<PathBuf, CliError> {
        let base = match &self.dir_flag {
            Some(dir) => dir.clone(),
            None => std::env::current_dir()
                .map_err(|error| CliError::new(code::IO, error.to_string()))?,
        };
        let base = pondlet_core::paths::canonical(&base).map_err(|error| {
            CliError::new(code::INVALID, format!("{}: {error}", base.display()))
        })?;
        if self.dir_flag.is_none() {
            let mut current = Some(base.as_path());
            while let Some(dir) = current {
                if dir.join(team_file_name()).is_file() {
                    return Ok(dir.to_owned());
                }
                current = dir.parent();
            }
        }
        Ok(base)
    }

    pub fn dir_string(&self) -> Result<String, CliError> {
        Ok(self.workspace_dir()?.to_string_lossy().into_owned())
    }

    /// The endpoint, creating the config directory so every process agrees
    /// on its canonical name. *(Unix)* The directory is the user's alone
    /// (`0700`), and one owned by someone else is refused.
    pub fn endpoint(&self) -> Result<Endpoint, CliError> {
        pondlet_core::fs_util::private_dir(&self.config_dir)
            .map_err(|message| CliError::new(code::IO, message))?;
        endpoint::endpoint_for(&self.config_dir)
            .map_err(|error| CliError::new(code::IO, error.to_string()))
    }

    /// A connection as this caller, starting the daemon when the user needs
    /// one and none runs. An agent's command never starts one.
    pub fn client(&self) -> Result<Client, CliError> {
        let endpoint = self.endpoint()?;
        match Client::connect(&endpoint, self.token.as_deref()) {
            Ok(client) => Ok(client),
            Err(ClientError::NotRunning) if self.token.is_none() => {
                crate::serve::spawn_daemon(&self.config_dir, true)?;
                Ok(Client::connect(&endpoint, None)?)
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn paint(&self, paint: Paint, text: &str) -> String {
        self.style.paint(paint, text)
    }
}

/// Runs a parsed command and prints its outcome. The exit code: 0 success,
/// 1 an error, 2 bad usage (from the parser), 3 / 4 `serve status` stopped
/// / stale.
pub fn run(cli: Cli, main_started: Instant) -> ExitCode {
    // *(step 9)* An agent CLI's hook needs no context and prints nothing.
    if let Command::Hook {
        tool,
        event,
        payload,
    } = &cli.command
    {
        let mut args = vec![tool.clone(), event.clone()];
        args.extend(payload.iter().cloned());
        return crate::hooks::client::run(&args);
    }
    let cli = match cli.lift_trailing_flags() {
        Ok(cli) => cli,
        Err(problem) => {
            eprint!(
                "{}",
                render_error(
                    &ErrorBody::new(code::INVALID, problem),
                    Style { color: false }
                )
            );
            return ExitCode::from(2);
        }
    };
    let ctx = match Ctx::from_cli(&cli, main_started) {
        Ok(ctx) => ctx,
        Err(error) => {
            let style = Style { color: false };
            eprint!("{}", render_error(&error.body, style));
            return ExitCode::from(error.exit);
        }
    };
    let result = dispatch(&ctx, cli.command);
    finish(&ctx, result)
}

fn finish(ctx: &Ctx, result: Result<Done, CliError>) -> ExitCode {
    let mut out = std::io::stdout().lock();
    match result {
        Ok(done) => {
            if ctx.json {
                let _ = writeln!(
                    out,
                    "{}",
                    serde_json::to_string_pretty(&done.json).unwrap_or_default()
                );
            } else if !done.text.is_empty() {
                let _ = write!(out, "{}", done.text);
                if !done.text.ends_with('\n') {
                    let _ = writeln!(out);
                }
            }
            ExitCode::from(done.exit)
        }
        Err(error) => {
            if ctx.json {
                // A struct, not a `Value`, so the keys keep the designed
                // order: code, message, hint, next.
                #[derive(serde::Serialize)]
                struct Failed<'a> {
                    error: &'a ErrorBody,
                }
                let _ = writeln!(
                    out,
                    "{}",
                    serde_json::to_string_pretty(&Failed { error: &error.body })
                        .unwrap_or_default()
                );
            } else {
                drop(out);
                eprint!("{}", render_error(&error.body, ctx.style));
            }
            ExitCode::from(error.exit.max(1))
        }
    }
}

fn dispatch(ctx: &Ctx, command: Command) -> Result<Done, CliError> {
    match command {
        Command::Init {
            name,
            template,
            list,
        } => {
            if list {
                Ok(init_list(ctx))
            } else {
                init(ctx, name.as_deref(), template.as_deref())
            }
        }
        Command::Check { path } => check(ctx, path.as_deref()),
        Command::Up => up(ctx),
        Command::Down => down(ctx),
        Command::Ls { all, watch } => {
            if watch {
                watch_loop(ctx, || ls(ctx, all))
            } else {
                ls(ctx, all)
            }
        }
        Command::Status { agent, watch } => {
            if watch {
                watch_loop(ctx, || status(ctx, agent.as_deref(), false))
            } else {
                // Printed as text for a person: that person has seen it.
                status(ctx, agent.as_deref(), !ctx.json)
            }
        }
        Command::Attach { agent } => crate::attach::attach(ctx, &agent),
        Command::Send {
            agent,
            text,
            raw,
            enter,
            escapes,
            // `--channel` was made `#<name>` when the command line was read
            // (`Cli::lift_trailing_flags`).
            ..
        } => send(
            ctx,
            agent.as_deref().unwrap_or_default(),
            &free_text(&text)?,
            raw,
            enter,
            escapes,
        ),
        Command::Report { text, blocked } => report(ctx, &free_text(&text)?, blocked),
        Command::Board(board) => match board {
            BoardCommand::Show => board_show(ctx),
            BoardCommand::Set { text } => board_write(ctx, BoardMode::Set, &free_text(&text)?),
            BoardCommand::Append { text } => {
                board_write(ctx, BoardMode::Append, &free_text(&text)?)
            }
        },
        Command::Agent(agent) => match agent {
            AgentCommand::Add {
                name,
                like,
                parent,
                argv,
            } => crate::topology::agent_add(ctx, &name, like, parent, argv),
            AgentCommand::Rm { name } => crate::topology::agent_rm(ctx, &name),
            AgentCommand::Stop { name } => crate::topology::agent_stop(ctx, &name),
            AgentCommand::Start { name } => crate::topology::agent_start(ctx, &name),
        },
        Command::Wait { agents, timeout } => crate::topology::wait(ctx, agents, &timeout),
        Command::Reports { agent } => crate::topology::reports(ctx, agent),
        Command::Peek { agent, lines } => crate::topology::peek(ctx, &agent, lines),
        Command::Run {
            command,
            workflow,
            task,
        } => match command {
            Some(RunCommand::Status { run }) => crate::topology::run_status(ctx, run),
            Some(RunCommand::Stop { run, reason }) => crate::topology::run_stop(ctx, run, reason),
            Some(RunCommand::LetThrough { run }) => crate::topology::run_let_through(ctx, run),
            Some(RunCommand::Log { run }) => crate::topology::run_log(ctx, run),
            None => crate::topology::run_start(
                ctx,
                workflow.as_deref().unwrap_or_default(),
                &free_text(&task)?,
            ),
        },
        Command::Skill(skill) => match skill {
            SkillCommand::Print { tool } => crate::skill::print(ctx, tool.as_deref()),
            SkillCommand::Install { tool, global } => {
                crate::skill::install(ctx, tool.as_deref(), global)
            }
        },
        Command::Serve(serve) => match serve {
            ServeCommand::Start => crate::serve::start(ctx),
            ServeCommand::Status => crate::serve::status(ctx),
            ServeCommand::Stop { timeout } => crate::serve::stop(ctx, timeout),
            ServeCommand::Restart { timeout } => crate::serve::restart(ctx, timeout),
            ServeCommand::Logs { follow, lines } => crate::serve::logs(ctx, follow, lines),
            ServeCommand::Run { on_demand } => crate::serve::run_daemon(ctx, on_demand),
        },
        Command::Graduate { to, out, force } => {
            crate::graduate::graduate(ctx, &to, out.as_deref(), force)
        }
        Command::DevPty {
            seconds,
            send,
            argv,
        } => crate::serve::dev_pty(argv, seconds, send),
        Command::Tui(args) => crate::tui::tui(
            ctx,
            &crate::tui::Options {
                snapshot: args.snapshot,
                size: args.size,
                layout: args.layout,
                ansi: args.ansi,
                tab: args.tab,
                select: args.select,
                press: args.press,
            },
        ),
        Command::Layout(layout) => match layout {
            crate::cli::LayoutCommand::List => crate::layout::list(ctx),
            crate::cli::LayoutCommand::Show { id } => crate::layout::show(ctx, &id),
            crate::cli::LayoutCommand::Export { id, out } => {
                crate::layout::export(ctx, &id, out.as_deref())
            }
            crate::cli::LayoutCommand::Apply { id } => crate::layout::apply(ctx, &id),
            crate::cli::LayoutCommand::Import {
                file,
                workspace,
                force,
            } => crate::layout::import(ctx, &file, workspace, force),
            crate::cli::LayoutCommand::Rm { id, workspace } => {
                crate::layout::rm(ctx, &id, workspace)
            }
        },
        // Answered in `run` before anything else.
        Command::Mod(command) => crate::mods::cli::dispatch(ctx, command),
        Command::Page(page) => match page.command {
            None => crate::page::cli::page(ctx, page.port, page.no_open),
            Some(crate::cli::PageCommand::Status) => crate::page::cli::status(ctx),
            Some(crate::cli::PageCommand::Stop) => crate::page::cli::stop(ctx),
        },
        Command::Hook { .. } => Ok(Done::new(Value::Null, String::new())),
    }
}

/// Free text as the user wrote it (design 6.5): several words joined with
/// spaces, or `-` alone for stdin. A word may begin with `-`.
pub fn free_text(words: &[String]) -> Result<String, CliError> {
    if let [only] = words
        && only == "-"
    {
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|error| CliError::new(code::IO, error.to_string()))?;
        return Ok(input);
    }
    Ok(words.join(" "))
}

// ------------------------------------------------------------------- init

/// The team file `init` writes: valid as written (a test checks), with the
/// two agent CLIs most people have.
pub fn starter(name: &str) -> String {
    format!(
        r#"# The team file: what pondlet runs in this folder. Commit it.
# Check it with `pondlet check`; start the team with `pondlet up`.
# Each agent's role_text is typed in as its first message when it starts
# (its briefing, with its place in the team); `brief = false` turns that off.

[workspace]
name = "{name}"
root = "lead"                 # the top agent; delete the line for a flat team

[[agent]]
name = "lead"
run = ["claude"]              # the exact argv; no shell
role_text = """
You lead this team. Give each agent below you one precise task and say how it
ends: with `pondlet report "<outcome, evidence, next>"`. Then end your turn;
reports arrive in your prompt.
"""

[[agent]]
name = "worker"
run = ["codex"]
role_text = """
You do the tasks the lead gives you, one at a time, in this folder. Make the
change, check it (build, tests), and say in your report what you changed and
how you checked it.
"""
"#
    )
}

/// *(step 10)* The example teams `init --template` writes: (name, what it is
/// for, the team file). The same bytes are `examples/teams/<name>/pondlet.toml`
/// in the repository; a test compares them, and that each passes `check`.
pub const TEAM_TEMPLATES: [(&str, &str, &str); 4] = [
    (
        "dev-and-reviewer",
        "a developer and a reviewer, no lead; each turn is reviewed",
        include_str!("teams/dev-and-reviewer.toml"),
    ),
    (
        "review-team",
        "lead, developer, reviewer on channels; a review workflow",
        include_str!("teams/review-team.toml"),
    ),
    (
        "conductor",
        "the built-in conductor runs a coder and a tester",
        include_str!("teams/conductor.toml"),
    ),
    (
        "hierarchy",
        "lead > architect > coder, tester; a writer; two wires",
        include_str!("teams/hierarchy.toml"),
    ),
];

fn init_list(ctx: &Ctx) -> Done {
    let mut table = Table::new(&["TEMPLATE", "WHAT IT IS"]);
    for (name, what, _) in TEAM_TEMPLATES {
        table.row(vec![
            (name.to_owned(), Paint::Bold),
            (what.to_owned(), Paint::Plain),
        ]);
    }
    let mut text = table.render(ctx.style, ctx.width);
    text.push_str(&format!("next: {APP} init --template <name>\n"));
    Done::new(
        json!({ "templates": TEAM_TEMPLATES.iter().map(|(name, what, _)| json!({ "name": name, "what": what })).collect::<Vec<_>>() }),
        text,
    )
}

/// A template's team file, named `name` when one is given (else the
/// workspace takes the folder's name, as the template leaves it out).
fn team_template(template: &str, name: Option<&str>) -> Result<String, CliError> {
    let (_, _, text) = TEAM_TEMPLATES
        .iter()
        .find(|(known, _, _)| *known == template)
        .ok_or_else(|| {
            CliError::new(
                code::NOT_FOUND,
                format!("there is no team template '{template}'"),
            )
            .hint(format!(
                "the templates are {}",
                TEAM_TEMPLATES
                    .iter()
                    .map(|(name, _, _)| *name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
            .next(format!("{APP} init --list"))
        })?;
    Ok(match name {
        Some(name) => text.replacen(
            "[workspace]\n",
            &format!("[workspace]\nname = \"{name}\"\n"),
            1,
        ),
        None => (*text).to_owned(),
    })
}

fn init(ctx: &Ctx, name: Option<&str>, template: Option<&str>) -> Result<Done, CliError> {
    let dir = match &ctx.dir_flag {
        Some(dir) => dir.clone(),
        None => {
            std::env::current_dir().map_err(|error| CliError::new(code::IO, error.to_string()))?
        }
    };
    let dir = pondlet_core::paths::canonical(&dir)
        .map_err(|error| CliError::new(code::INVALID, format!("{}: {error}", dir.display())))?;
    let file = dir.join(team_file_name());
    if file.exists() {
        return Err(
            CliError::new(code::EXISTS, format!("{} already exists", file.display()))
                .hint("init never overwrites a team file; edit it, or check it")
                .next(format!("{APP} check")),
        );
    }
    let given = name.is_some();
    let name = match name {
        Some(name) => name.trim().to_owned(),
        None => pondlet_core::store::default_name(&dir.to_string_lossy()),
    };
    if let Some(problem) = pondlet_core::store::name_problem(&name) {
        return Err(CliError::new(code::INVALID, problem).next(format!("{APP} init --name <name>")));
    }
    let name = name.replace(['\\', '"'], "");
    let text = match template {
        // A template names no workspace: the folder's name is its default.
        Some(template) => team_template(template, given.then_some(name.as_str()))?,
        None => starter(&name),
    };
    // What init writes always passes check.
    Team::parse(&text, &file, &dir)
        .map_err(|errors| CliError::new(code::FAILED, errors.to_string()))?;
    let mut created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                CliError::new(code::EXISTS, format!("{} already exists", file.display()))
                    .next(format!("{APP} check"))
            } else {
                CliError::new(code::IO, format!("{}: {error}", file.display()))
            }
        })?;
    created
        .write_all(text.as_bytes())
        .map_err(|error| CliError::new(code::IO, error.to_string()))?;
    Ok(Done::new(
        json!({ "file": file, "name": name, "template": template }),
        format!(
            "wrote {}{}\nnext: edit the agents' `run` to the CLIs you have, then\n  {APP} check\n  {APP} up\n",
            file.display(),
            template
                .map(|template| format!(" from the template {template}"))
                .unwrap_or_default()
        ),
    ))
}

// ------------------------------------------------------------------ check

fn finding_json(finding: &Finding) -> Value {
    json!({
        "severity": if finding.severity == Severity::Error { "error" } else { "warning" },
        "file": finding.file,
        "entry": finding.entry.as_ref().map(ToString::to_string),
        "field": finding.field,
        "message": finding.message,
    })
}

fn check(ctx: &Ctx, path: Option<&Path>) -> Result<Done, CliError> {
    let (file, dir) = match path {
        Some(path) if path.is_dir() => (path.join(team_file_name()), path.to_owned()),
        Some(path) => (
            path.to_owned(),
            path.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map_or_else(|| PathBuf::from("."), Path::to_owned),
        ),
        None => {
            let dir = ctx.workspace_dir()?;
            (dir.join(team_file_name()), dir)
        }
    };
    let text = std::fs::read_to_string(&file).map_err(|error| {
        CliError::new(code::NOT_FOUND, format!("{}: {error}", file.display()))
            .hint("a team file is pondlet.toml in the workspace folder")
            .next(format!("{APP} init"))
    })?;
    let (errors, warnings, team) = match Team::parse(&text, &file, &dir) {
        // *(step 9)* What the launchers and hook adapters (outside the
        // core) find wrong is an error like any other.
        Ok(loaded) => match crate::launchers::check_team(&loaded.team) {
            found if found.is_empty() => (Vec::new(), loaded.warnings, Some(loaded.team)),
            found => (found, loaded.warnings, None),
        },
        Err(failed) => (failed.errors, failed.warnings, None),
    };
    let mut lines = String::new();
    for finding in errors.iter().chain(&warnings) {
        let paint = if finding.severity == Severity::Error {
            Paint::Red
        } else {
            Paint::Yellow
        };
        lines.push_str(&ctx.paint(paint, &escape_for_terminal(&finding.to_string())));
        lines.push('\n');
    }
    // *(step 17)* What pondlet adds to an agent's start (Codex: no update
    // prompt), said where the team file is checked.
    let notes: Vec<String> = team
        .as_ref()
        .map(|team| {
            team.agents
                .iter()
                .filter_map(crate::hooks::start_note)
                .collect()
        })
        .unwrap_or_default();
    let json = json!({
        "file": file,
        "valid": errors.is_empty(),
        "errors": errors.iter().map(finding_json).collect::<Vec<_>>(),
        "warnings": warnings.iter().map(finding_json).collect::<Vec<_>>(),
        "notes": notes,
    });
    match team {
        Some(team) => {
            for note in &notes {
                lines.push_str(&format!(
                    "{} {}\n",
                    ctx.paint(Paint::Dim, "note:"),
                    escape_for_terminal(note)
                ));
            }
            lines.push_str(&format!(
                "{} {}: {} agent(s), {} channel(s), {} wire(s), {} workflow(s){}\n",
                ctx.paint(Paint::Green, "ok"),
                file.display(),
                team.agents.len(),
                team.channels.len(),
                team.wires.len(),
                team.workflows.len(),
                if warnings.is_empty() {
                    String::new()
                } else {
                    format!(", {} warning(s)", warnings.len())
                }
            ));
            Ok(Done::new(json, lines))
        }
        None => {
            if ctx.json {
                // The JSON twin carries every finding; the exit code says
                // it failed.
                return Ok(Done {
                    json,
                    text: String::new(),
                    exit: 1,
                });
            }
            print!("{lines}");
            Err(CliError::new(
                code::TEAM_INVALID,
                format!("{} has {} error(s)", file.display(), errors.len()),
            )
            .hint("each line above names the entry and the field")
            .next(format!("{APP} check")))
        }
    }
}

// ------------------------------------------------------------- up / down

fn up(ctx: &Ctx) -> Result<Done, CliError> {
    let dir = ctx.dir_string()?;
    let mut client = ctx.client()?;
    let data: UpData = client.call(&Request::Up { dir })?;
    let mut text = String::new();
    let ws = &data.workspace;
    if data.started.is_empty() && data.already_running.is_empty() {
        text.push_str(&format!("{} ({}): nothing started\n", ws.name, ws.id));
    } else {
        if !data.started.is_empty() {
            text.push_str(&format!("started {}\n", data.started.join(", ")));
        }
        if !data.already_running.is_empty() {
            text.push_str(&format!(
                "already running {}\n",
                data.already_running.join(", ")
            ));
        }
    }
    for skipped in &data.not_started {
        text.push_str(&format!(
            "{} {}: {}\n",
            ctx.paint(Paint::Yellow, "not started"),
            skipped.agent,
            skipped.reason
        ));
    }
    for warning in &data.warnings {
        text.push_str(&format!(
            "{} {warning}\n",
            ctx.paint(Paint::Yellow, "warning:")
        ));
    }
    for line in ended_right_away(&data) {
        text.push_str(&format!("{} {line}\n", ctx.paint(Paint::BoldRed, "ended:")));
    }
    text.push('\n');
    text.push_str(&workspace_table(ctx, ws));
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        text,
    ))
}

/// *(step 5)* The agents `up` started that had already ended by the time
/// it answered (a wrong argv, a missing interpreter, a crash at start),
/// each with how to look. Only what is known then: nothing waits to find
/// out.
pub fn ended_right_away(data: &UpData) -> Vec<String> {
    data.workspace
        .agents
        .iter()
        .filter(|agent| data.started.contains(&agent.name) && !agent.running)
        .map(|agent| {
            let how = match agent.exit.as_ref().and_then(|exit| exit.code) {
                Some(code) => format!("exited with code {code}"),
                None => "has already ended".to_owned(),
            };
            format!(
                "{} {how} right after it started\n  look: {APP} status {}, {APP} peek {}",
                agent.name, agent.name, agent.name
            )
        })
        .collect()
}

fn down(ctx: &Ctx) -> Result<Done, CliError> {
    let dir = ctx.dir_string()?;
    let mut client = ctx.client()?;
    let data: DownData = client.call(&Request::Down { dir })?;
    let text = if data.stopped.is_empty() {
        "nothing was running\n".to_owned()
    } else {
        format!("stopped {}\n", data.stopped.join(", "))
    };
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        text,
    ))
}

// ------------------------------------------------------------ ls / status

fn ls(ctx: &Ctx, all: bool) -> Result<Done, CliError> {
    let dir = if all { None } else { Some(ctx.dir_string()?) };
    let mut client = ctx.client()?;
    let data: LsData = client.call(&Request::Ls { dir, all })?;
    let mut text = String::new();
    for (index, ws) in data.workspaces.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(&workspace_table(ctx, ws));
        if let Some(run) = &ws.run {
            text.push_str(&crate::topology::run_brief(ctx, run));
        }
    }
    if data.workspaces.is_empty() {
        text.push_str(&format!("no team is up; start one with `{APP} up`\n"));
    }
    // Every line within the width, as the table rows keep to it.
    let text = output::fit_lines(&text, ctx.width);
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        text,
    ))
}

fn agent_state_cell(agent: &AgentView) -> (String, Paint) {
    if agent.running {
        let (word, paint) = state_paint(agent.state);
        (word.to_owned(), paint)
    } else if let Some(exit) = &agent.exit {
        let word = match (exit.killed, exit.code) {
            (true, _) => "stopped".to_owned(),
            (false, Some(code)) => format!("exited {code}"),
            (false, None) => "exited".to_owned(),
        };
        (word, Paint::Dim)
    } else if agent.is_conductor() {
        ("conductor".to_owned(), Paint::Cyan)
    } else if agent.note.is_some() {
        ("not started".to_owned(), Paint::Yellow)
    } else {
        ("stopped".to_owned(), Paint::Dim)
    }
}

fn last_cell(agent: &AgentView) -> String {
    // *(step 17)* What the person must look at comes first.
    if let Some(attention) = &agent.attention {
        return format!("needs you: {attention}");
    }
    if let Some(report) = &agent.last_report {
        let mark = if report.blocked { "blocked" } else { "report" };
        return format!("{mark} → {}: {}", report.to, report.text);
    }
    if let Some(message) = &agent.message {
        return message.clone();
    }
    if let Some(note) = &agent.note {
        return note.clone();
    }
    String::new()
}

/// One workspace as a header line and a table of its agents.
pub fn workspace_table(ctx: &Ctx, ws: &WorkspaceView) -> String {
    workspace_table_at(ctx, ws, pondlet_core::now_ms())
}

/// [`workspace_table`], ages counted at `now_ms` (the golden frames draw
/// the example mod's panel with it).
pub fn workspace_table_at(ctx: &Ctx, ws: &WorkspaceView, now_ms: u64) -> String {
    // The workspace's own count (running agents per state), not the rows
    // shown: `status <agent>` shows one row of a team of several.
    let running: usize = ws.counts.values().sum();
    let (word, paint) = match ws.state {
        pondlet_core::state::WorkspaceState::Empty => ("empty", Paint::Dim),
        other => state_paint(match other {
            pondlet_core::state::WorkspaceState::Blocked => pondlet_core::AgentState::Blocked,
            pondlet_core::state::WorkspaceState::Working => pondlet_core::AgentState::Working,
            pondlet_core::state::WorkspaceState::Done => pondlet_core::AgentState::Done,
            pondlet_core::state::WorkspaceState::Idle => pondlet_core::AgentState::Idle,
            _ => pondlet_core::AgentState::Unknown,
        }),
    };
    let header = format!(
        "{}  {}  {}  {} running",
        escape_for_terminal(&ws.name),
        ws.id,
        ctx.paint(paint, word),
        running
    );
    // A long team name can leave no room for the folder; the line is still
    // cut to the width.
    let mut out = format!(
        "{}\n",
        output::fit_line(&truncate_painted(ctx, &header, &ws.dir), ctx.width)
    );
    let mut table = Table::new(&["AGENT", "STATE", "SOURCE", "INBOX", "PASTE", "PID", "LAST"]);
    for agent in &ws.agents {
        let (state, paint) = agent_state_cell(agent);
        let inbox = inbox_cell(agent);
        table.row(vec![
            (agent.name.clone(), Paint::Bold),
            (state, paint),
            (
                if agent.running && agent.source != pondlet_core::Source::None {
                    format!(
                        "{} {}",
                        agent.source,
                        output::ago_at(agent.since_ms, now_ms)
                    )
                } else {
                    "-".to_owned()
                },
                Paint::Dim,
            ),
            inbox,
            (
                if agent.bracketed_paste { "on" } else { "-" }.to_owned(),
                Paint::Dim,
            ),
            (
                agent
                    .pid
                    .map_or_else(|| "-".to_owned(), |pid| pid.to_string()),
                Paint::Dim,
            ),
            (escape_for_terminal(&last_cell(agent)), Paint::Plain),
        ]);
    }
    out.push_str(&table.render(ctx.style, ctx.width));
    out
}

/// The INBOX cell: mail waiting, and mail typed but never confirmed.
fn inbox_cell(agent: &AgentView) -> (String, Paint) {
    let mut parts = Vec::new();
    if agent.inbox.undelivered > 0 {
        parts.push(format!("{} new", agent.inbox.undelivered));
    }
    if agent.inbox.unconfirmed > 0 {
        parts.push(format!("{} unconf", agent.inbox.unconfirmed));
    }
    if parts.is_empty() {
        ("-".to_owned(), Paint::Dim)
    } else {
        (parts.join(", "), Paint::BoldYellow)
    }
}

/// The header line with the folder appended, cut to the width.
fn truncate_painted(ctx: &Ctx, painted: &str, dir: &str) -> String {
    // The painted part is short; the folder is what gets cut.
    let plain_width = output::width(&output::strip_sgr(painted));
    let room = ctx.width.saturating_sub(plain_width + 2);
    if room < 8 {
        return painted.to_owned();
    }
    format!(
        "{painted}  {}",
        ctx.paint(Paint::Dim, &shorten_path(dir, room))
    )
}

/// A folder cut to `room` cells from the left, at a path separator, so the
/// last component - the folder's own name - stays whole: `…\src\project`.
/// Only a last component longer than the room is itself cut.
pub fn shorten_path(dir: &str, room: usize) -> String {
    if output::width(dir) <= room {
        return dir.to_owned();
    }
    let separator = if dir.contains('\\') { '\\' } else { '/' };
    let parts: Vec<&str> = dir.split(separator).collect();
    let mut kept: Vec<&str> = Vec::new();
    // `…` + separator + the components kept.
    let mut used = 1;
    for part in parts.iter().rev() {
        let cost = output::width(part) + 1;
        if used + cost > room && !kept.is_empty() {
            break;
        }
        used += cost;
        kept.push(part);
    }
    kept.reverse();
    let tail = kept.join(&separator.to_string());
    let short = format!("…{separator}{tail}");
    if output::width(&short) <= room {
        short
    } else {
        truncate(&short, room)
    }
}

fn status(ctx: &Ctx, agent: Option<&str>, seen: bool) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let ws: WorkspaceView = client.call(&Request::Status {
        dir,
        agent: agent.map(str::to_owned),
        seen: seen && agent.is_some(),
    })?;
    let mut text = workspace_table(ctx, &ws);
    if let Some(run) = &ws.run {
        text.push_str(&crate::topology::run_brief(ctx, run));
    }
    for agent in &ws.agents {
        text.push('\n');
        text.push_str(&agent_detail(ctx, agent));
        // *(step 5)* What an agent that ended on its own left on its
        // screen: one more request on the same connection, no process.
        if !ctx.json && !agent.running && agent.exit.as_ref().is_some_and(|exit| !exit.killed) {
            let screen: Result<crate::protocol::PeekData, _> = client.call(&Request::Peek {
                dir: Some(ctx.dir_string()?),
                agent: agent.name.clone(),
                lines: Some(6),
            });
            if let Ok(screen) = screen {
                let lines: Vec<&String> = screen
                    .lines
                    .iter()
                    .filter(|line| !line.trim().is_empty())
                    .collect();
                if !lines.is_empty() {
                    text.push_str("  last screen:\n");
                    for line in lines {
                        text.push_str(&format!(
                            "    {}\n",
                            truncate(&escape_for_terminal(line), ctx.width.saturating_sub(4))
                        ));
                    }
                }
            }
        }
    }
    // Every line within the width: the fields below the table (what an
    // agent says, a hook's reason, a note) are cut after a word like the
    // table's LAST column.
    let text = output::fit_lines(&text, ctx.width);
    Ok(Done::new(
        serde_json::to_value(&ws).unwrap_or_default(),
        text,
    ))
}

/// The most lines `status <agent>` gives the agent's latest report.
const REPORT_LINES: usize = 6;

/// The fewest cells a pending message's text gets beside its prefix;
/// less, and it goes on the line below.
const MIN_SUMMARY: usize = 12;

fn agent_detail(ctx: &Ctx, agent: &AgentView) -> String {
    let (state, paint) = agent_state_cell(agent);
    let mut lines = vec![format!(
        "{}  {}{}",
        ctx.paint(Paint::Bold, &agent.name),
        ctx.paint(paint, &state),
        if agent.running {
            format!(" ({}, {} ago)", agent.source, ago(agent.since_ms))
        } else {
            String::new()
        }
    )];
    // Wrapped at words under the value's column when wider than the width.
    let field =
        |name: &str, value: String| output::field(ctx.style, name, &value, Paint::Plain, ctx.width);
    if let Some(parent) = &agent.parent {
        lines.push(field("parent", parent.clone()));
    }
    if agent.privileged {
        lines.push(field("rights", "privileged".to_owned()));
    }
    if let Some(message) = &agent.message {
        lines.push(field("says", escape_for_terminal(message)));
    }
    if agent.running {
        lines.push(field(
            "process",
            format!(
                "pid {}  {}  output {} ago",
                agent
                    .pid
                    .map_or_else(|| "-".to_owned(), |pid| pid.to_string()),
                agent.terminal.as_deref().unwrap_or("-"),
                ago(agent.last_output_ms)
            ),
        ));
        lines.push(field(
            "paste",
            if agent.bracketed_paste {
                "bracketed paste on (?2004)".to_owned()
            } else {
                "bracketed paste off".to_owned()
            },
        ));
    }
    if let Some(note) = &agent.note {
        lines.push(field("note", escape_for_terminal(note)));
    }
    // *(step 9)* Whether the CLI's own hooks report its state, and if not,
    // why.
    if let Some(hooks) = &agent.hooks {
        let tool = hooks.tool.as_deref().unwrap_or("-");
        let via = hooks
            .via
            .as_ref()
            .map(|via| format!(" (through {via})"))
            .unwrap_or_default();
        let text = match (&hooks.reason, hooks.installed) {
            (_, true) if hooks.heard => format!(
                "{tool}{via}, installed; last heard: {}",
                hooks.last_event.as_deref().unwrap_or("-")
            ),
            (_, true) => format!("{tool}{via}, installed; not heard from yet"),
            (Some(reason), false) => format!("not installed: {reason}"),
            (None, false) => "not installed".to_owned(),
        };
        lines.push(field("hooks", escape_for_terminal(&text)));
    }
    // Whether its latest start was briefed (design 6.2), and when.
    if let Some(briefing) = &agent.briefing {
        let id = briefing
            .id
            .map(|id| format!(" (message #{id})"))
            .unwrap_or_default();
        let text = match briefing.status.as_str() {
            "off" => "off (brief = false)".to_owned(),
            "no-role" => "none: it has no role".to_owned(),
            "undelivered" | "typing" => {
                format!("waiting since {} ago{id}", ago(briefing.queued_ms))
            }
            "delivered" => format!("briefed {} ago{id}", ago(briefing.at_ms)),
            "unconfirmed" => format!("typed {} ago, not confirmed{id}", ago(briefing.at_ms)),
            other => format!(
                "{other}{}{id}",
                briefing
                    .note
                    .as_deref()
                    .map(|note| format!(": {note}"))
                    .unwrap_or_default()
            ),
        };
        lines.push(field("briefing", escape_for_terminal(&text)));
    }
    lines.push(field(
        "inbox",
        format!(
            "{} waiting, {} unconfirmed, {} in all",
            agent.inbox.undelivered, agent.inbox.unconfirmed, agent.inbox.total
        ),
    ));
    if let Some(attention) = &agent.attention {
        lines.push(field("needs you", escape_for_terminal(attention)));
    }
    if let Some(why) = agent
        .delivery
        .as_ref()
        .filter(|why| agent.attention.as_ref() != Some(*why))
    {
        lines.push(field("delivery", format!("waits: {why}")));
    }
    for message in agent
        .inbox
        .messages
        .iter()
        .filter(|m| matches!(m.status.as_str(), "undelivered" | "typing" | "unconfirmed"))
    {
        let from = match &message.channel {
            Some(channel) => format!("#{channel} · {}", message.from),
            None if message.via == "wire" => format!("wire from {}", message.from),
            None if message.via == "report" => format!("report from {}", message.from),
            None if message.via == "briefing" => format!("briefing from {}", message.from),
            None => message.from.clone(),
        };
        // A list of one-line summaries: the text gets the room its prefix
        // leaves, cut after a word; where that leaves too little to say
        // anything, the text goes on the next line, indented.
        let prefix = format!("    #{} {} ({}):", message.id, from, message.status);
        let text = escape_for_terminal(&message.text.replace('\n', " "));
        let room = ctx.width.saturating_sub(output::width(&prefix) + 1);
        if room >= MIN_SUMMARY {
            lines.push(format!("{prefix} {}", output::truncate_words(&text, room)));
        } else {
            lines.push(prefix);
            lines.push(format!(
                "      {}",
                output::truncate_words(&text, ctx.width.saturating_sub(6))
            ));
        }
    }
    if let Some(report) = &agent.last_report {
        // The latest report, whole: a detail is read whole. Its head, then
        // its text, wrapped under the value's column; a very long one stops
        // after `REPORT_LINES` lines (`reports --json` has all of it).
        let value = format!(
            "{}→ {} ({}, {} ago): {}",
            if report.blocked { "blocked " } else { "" },
            report.to,
            report.status,
            ago(Some(report.at_ms)),
            escape_for_terminal(&report.text.replace('\n', " "))
        );
        lines.push(output::field_capped(
            ctx.style,
            "report",
            &value,
            Paint::Plain,
            ctx.width,
            REPORT_LINES,
        ));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Prints `fetch()` now and again after every change the daemon pushes.
fn watch_loop(ctx: &Ctx, fetch: impl Fn() -> Result<Done, CliError>) -> Result<Done, CliError> {
    let stream = ctx.client()?;
    let mut events = stream.subscribe(&["agents", "workspaces"])?;
    let mut out = std::io::stdout();
    let mut print = |done: Done| {
        let text = if ctx.json {
            format!(
                "{}\n",
                serde_json::to_string(&done.json).unwrap_or_default()
            )
        } else {
            format!(
                "{}\n{}",
                ctx.paint(Paint::Dim, &{
                    let now = crate::localtime::local(pondlet_core::now_ms());
                    format!("── {} {}", now.date_time(), now.zone())
                }),
                done.text
            )
        };
        out.write_all(text.as_bytes()).is_ok() && out.flush().is_ok()
    };
    if !print(fetch()?) {
        return Ok(Done::new(Value::Null, ""));
    }
    loop {
        match events.next_frame() {
            Ok(Some(ServerFrame::Event { .. })) => {
                if !print(fetch()?) {
                    break;
                }
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => {
                return Err(CliError::new(code::NOT_RUNNING, "the daemon stopped")
                    .next(format!("{APP} serve status")));
            }
        }
    }
    Ok(Done::new(Value::Null, ""))
}

// ---------------------------------------------------- send, report, board

fn send(
    ctx: &Ctx,
    agent: &str,
    text: &str,
    raw: bool,
    enter: bool,
    escapes: bool,
) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    if raw {
        let mut bytes = if escapes {
            unescape(text).map_err(|problem| {
                CliError::new(code::INVALID, problem)
                    .hint("the escapes are \\r \\n \\t \\e \\0 \\\\ \\xNN")
            })?
        } else {
            text.as_bytes().to_vec()
        };
        if enter {
            bytes.push(b'\r');
        }
        let data: RawData = client.call(&Request::SendRaw {
            dir,
            agent: agent.to_owned(),
            data: b64_encode(&bytes),
        })?;
        return Ok(Done::new(
            serde_json::to_value(&data).unwrap_or_default(),
            format!("typed {} byte(s) into {}\n", data.bytes, data.agent),
        ));
    }
    let data: SendData = client.call(&Request::Send {
        dir,
        agent: agent.to_owned(),
        text: text.to_owned(),
    })?;
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        send_text(&data),
    ))
}

/// *(step 5)* What a `send` did, in words: for an agent, the message in its
/// inbox; for a channel, who will get it - or that nobody listens - and
/// whether it finished a run.
pub fn send_text(data: &SendData) -> String {
    if data.status == "for-conductor" {
        return format!(
            "{} (the built-in top agent) has your message; its brain is asked next \
             (`run status` shows the decision)\n",
            data.agent
        );
    }
    if !data.agent.starts_with('#') {
        return format!(
            "message #{} is in {}'s inbox, waiting to be typed\n",
            data.id, data.agent
        );
    }
    let channel = &data.agent;
    let mut text = match data.recipients.len() {
        0 => format!("posted on {channel}; nobody listens to it, so no agent gets it\n"),
        count => {
            let names: Vec<&str> = data.recipients.iter().map(|r| r.agent.as_str()).collect();
            format!(
                "posted on {channel}; {count} listener(s) will get it: {}\n",
                names.join(", ")
            )
        }
    };
    match (&data.finished_run, data.finish_of.is_empty()) {
        (Some(run), _) => text.push_str(&format!(
            "{channel} is where the workflow finishes: this finished {run}\n"
        )),
        (None, false) => text.push_str(&format!(
            "{channel} is where workflow {} finishes; no run is going, so nothing finished\n",
            data.finish_of.join(", ")
        )),
        (None, true) => {}
    }
    text
}

fn report(ctx: &Ctx, text: &str, blocked: bool) -> Result<Done, CliError> {
    let mut client = ctx.client()?;
    let data: ReportData = client.call(&Request::Report {
        text: text.to_owned(),
        blocked,
    })?;
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        format!(
            "reported to {}; {} is {}\n",
            data.to, data.agent, data.state
        ),
    ))
}

fn board_show(ctx: &Ctx) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: BoardData = client.call(&Request::BoardShow { dir })?;
    // Any agent (and a mod with `board:write`) writes the board: what it
    // wrote is escaped line by line before it reaches the terminal, as
    // `reports` is (an escape sequence there could set the clipboard or
    // redraw the screen). `--json` keeps the markdown exact.
    let text = if data.markdown.is_empty() {
        format!("the board is empty; write it with `{APP} board set \"<markdown>\"`\n")
    } else {
        let mut text = String::with_capacity(data.markdown.len());
        for line in data.markdown.lines() {
            text.push_str(&escape_for_terminal(line));
            text.push('\n');
        }
        text
    };
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        text,
    ))
}

fn board_write(ctx: &Ctx, mode: BoardMode, text: &str) -> Result<Done, CliError> {
    let markdown = if text == "-" {
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|error| CliError::new(code::IO, error.to_string()))?;
        input
    } else {
        text.to_owned()
    };
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: BoardData = client.call(&Request::BoardWrite {
        dir,
        mode,
        markdown,
    })?;
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        format!(
            "board {} ({} bytes)\n",
            if mode == BoardMode::Set {
                "set"
            } else {
                "appended"
            },
            data.markdown.len()
        ),
    ))
}

/// Attaching needs both ends to be a terminal.
pub fn require_terminal() -> Result<(), CliError> {
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        Ok(())
    } else {
        Err(CliError::new(
            code::NEEDS_TERMINAL,
            "attach needs a terminal on stdin and stdout",
        )
        .hint("to type into an agent from a script, send raw input instead")
        .next(format!("{APP} send --raw <agent> \"<text>\" --enter")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_names_an_agent_that_already_ended_and_how_to_look() {
        let agent = |name: &str, running: bool, exit: Value| {
            json!({
                "name": name, "parent": null, "privileged": false, "running": running,
                "pid": null, "terminal": null, "argv": [], "state": "unknown", "source": "none",
                "message": null, "since_ms": null, "bracketed_paste": false,
                "last_output_ms": null, "inbox": {"undelivered": 0, "total": 0, "messages": []},
                "last_report": null, "exit": exit, "note": null
            })
        };
        let data: UpData = serde_json::from_value(json!({
            "workspace": {
                "id": "ws-7qk2m9xb", "name": "t", "dir": "/t", "root": null, "state": "idle",
                "counts": {},
                "agents": [
                    agent("ok", true, Value::Null),
                    agent("crash", false, json!({"code": 3, "signal": null, "killed": false})),
                    agent("old", false, json!({"code": 1, "signal": null, "killed": false})),
                ]
            },
            "started": ["ok", "crash"],
            "already_running": [],
            "not_started": [],
            "warnings": []
        }))
        .unwrap();
        let lines = ended_right_away(&data);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("crash exited with code 3 right after it started"));
        assert!(lines[0].contains("pondlet status crash, pondlet peek crash"));
        for line in lines[0].lines() {
            assert!(line.len() <= 80, "{line}");
        }
    }

    #[test]
    fn a_post_says_who_gets_it_or_that_nobody_listens() {
        let nobody: SendData = serde_json::from_value(json!({
            "agent": "#approved", "id": 0, "status": "undelivered",
            "finish_of": ["review"]
        }))
        .unwrap();
        let text = send_text(&nobody);
        assert!(text.contains("nobody listens"), "{text}");
        assert!(text.contains("where workflow review finishes"), "{text}");
        assert!(!text.contains("#0"), "{text}");
        let two: SendData = serde_json::from_value(json!({
            "agent": "#review", "id": 4, "status": "undelivered",
            "recipients": [{"agent": "a", "id": 4}, {"agent": "b", "id": 5}],
            "finished_run": "run-7qk2m9xb"
        }))
        .unwrap();
        let text = send_text(&two);
        assert!(text.contains("2 listener(s) will get it: a, b"), "{text}");
        assert!(text.contains("this finished run-7qk2m9xb"), "{text}");
    }

    #[test]
    fn a_folder_is_cut_at_a_separator_keeping_its_name() {
        let windows = r"C:\Users\someone\AppData\Local\Temp\.tmpAbC123\work space";
        assert_eq!(shorten_path(windows, 200), windows);
        let short = shorten_path(windows, 30);
        assert!(short.starts_with("…\\"), "{short}");
        assert!(short.ends_with(r"\work space"), "{short}");
        assert!(output::width(&short) <= 30, "{short}");
        assert_eq!(shorten_path(windows, 14), r"…\work space");
        let unix = "/home/someone/src/github.com/team/project";
        assert_eq!(shorten_path(unix, 22), "…/team/project");
        // Only a name longer than the room is itself cut.
        let long = shorten_path("/a/an-extremely-long-folder-name", 12);
        assert!(output::width(&long) <= 12, "{long}");
        assert!(long.starts_with("…/an-"), "{long}");
    }
}
