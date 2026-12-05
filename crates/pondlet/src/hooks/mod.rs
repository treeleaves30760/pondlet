//! *(step 9)* Hook state sources, installed per run.
//!
//! When the daemon starts a known agent CLI it hands that one process a hook
//! configuration through the CLI's own per-run door - a flag naming a file
//! the daemon wrote under its own config directory, or a `-c` override -
//! never by editing a settings file the user owns. The hooks run `pondlet
//! hook <tool> <event>`, which reads the tool's payload, sends one `hook`
//! request with the agent's own credential and exits 0 ([`client`]).
//!
//! Each tool is an [`Adapter`]: the events it hooks, how a launch is
//! adjusted ([`install`]), and how its payloads read ([`client::signal`]).
//! A tool with no per-run door gets no hook source; `status` says why.
//!
//! What each tool offers was read from its own documentation on
//! 2026-12-04 (design 5.2, the table); nothing here has been run against a
//! real agent CLI - the tests use stub programs that read the configuration
//! the way the documentation says the tool does.

pub mod claude;
pub mod client;
pub mod codex;
pub mod droid;
pub mod gemini;
pub mod qwen;
pub mod settings;

use std::path::{Path, PathBuf};

use pondlet_core::team::Hooks;
use pondlet_core::{APP, AgentSpec, AgentState};

use crate::launchers::Planned;
use crate::protocol::HooksView;

/// What a hook event means for the agent's state, as `pondlet hook` sends
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signal {
    pub state: AgentState,
    /// Why it is blocked, when the tool says.
    pub message: Option<String>,
    /// The turn's final assistant message, at a turn end.
    pub final_message: Option<String>,
    /// The event ends a turn.
    pub ends_turn: bool,
    /// *(step 17)* The tool's own id of the turn that ended, when it gives
    /// one (Codex's `turn-id`): the daemon applies a turn end once per id.
    pub turn: Option<String>,
}

impl Signal {
    pub fn new(state: AgentState) -> Self {
        Self {
            state,
            message: None,
            final_message: None,
            ends_turn: false,
            turn: None,
        }
    }
}

/// How a tool takes a per-run hook configuration.
#[derive(Debug, Clone, Copy)]
pub enum Door {
    /// A settings file with a `hooks` object, pointed at by a flag or an
    /// environment variable ([`settings`]): Claude Code, Droid, Gemini CLI,
    /// Qwen Code.
    Settings(settings::SettingsDoor),
    /// Codex: `-c notify=[argv…]`, its turn-complete program ([`codex`]).
    CodexNotify,
    /// No per-run door pondlet uses; the reason is said in `status`.
    None { why: &'static str },
}

/// One agent CLI pondlet knows how to hook (or knows it cannot).
#[derive(Debug, Clone, Copy)]
pub struct Adapter {
    /// The name `hooks = "<tool>"` and `pondlet hook <tool>` use.
    pub name: &'static str,
    /// Program names (file stems) that mean this tool.
    pub programs: &'static [&'static str],
    pub door: Door,
    /// Whether the door still reaches the agent when alc starts it, and why
    /// not when it does not (alc 3.2.0, read from its source).
    pub through_alc: Result<(), &'static str>,
}

const NOT_AN_ALC_AGENT: Result<(), &str> = Err("alc does not launch this tool");

/// Every tool, in the order `known_tools` lists them. The per-tool table in
/// the design (5.2) is this list, with its sources.
pub static ADAPTERS: &[Adapter] = &[
    Adapter {
        name: "claude",
        programs: &["claude"],
        door: Door::Settings(claude::DOOR),
        // alc takes a `--settings` from the agent's arguments and folds it
        // into the settings document it hands Claude Code; `hooks` is not a
        // key alc writes, so ours arrives whole.
        through_alc: Ok(()),
    },
    Adapter {
        name: "codex",
        programs: &["codex"],
        door: Door::CodexNotify,
        // alc passes the agent's arguments to Codex unchanged and sets no
        // `notify` of its own.
        through_alc: Ok(()),
    },
    Adapter {
        name: "gemini",
        programs: &["gemini"],
        door: Door::Settings(gemini::DOOR),
        through_alc: NOT_AN_ALC_AGENT,
    },
    Adapter {
        name: "qwen",
        programs: &["qwen"],
        door: Door::Settings(qwen::DOOR),
        // alc passes its environment on and sets no Qwen settings path.
        through_alc: Ok(()),
    },
    Adapter {
        name: "droid",
        programs: &["droid"],
        door: Door::Settings(droid::DOOR),
        through_alc: NOT_AN_ALC_AGENT,
    },
    Adapter {
        name: "opencode",
        programs: &["opencode"],
        door: Door::None {
            why: "OpenCode has no command hooks; its per-run door (OPENCODE_CONFIG_CONTENT) loads JavaScript plugins, whose API differs between OpenCode 1 and 2, and a shared OpenCode 2 server does not see one launch's environment",
        },
        through_alc: Err("alc replaces OPENCODE_CONFIG_CONTENT with its own"),
    },
    Adapter {
        name: "goose",
        programs: &["goose"],
        door: Door::None {
            why: "Goose reads hooks only from plugin folders in the home and project directories; moving its root (GOOSE_PATH_ROOT) would hide the user's own configuration and sessions",
        },
        through_alc: Err("no per-run door"),
    },
    Adapter {
        name: "copilot",
        programs: &["copilot"],
        door: Door::None {
            why: "whether Copilot CLI loads hooks from a --plugin-dir plugin is not documented, and its stop hook carries no final message",
        },
        through_alc: Err("no per-run door"),
    },
    Adapter {
        name: "amp",
        programs: &["amp"],
        door: Door::None {
            why: "Amp has no command hooks, only TypeScript plugins, and the one per-run place for them (XDG_CONFIG_HOME) hides the user's own plugins",
        },
        through_alc: NOT_AN_ALC_AGENT,
    },
    Adapter {
        name: "cursor",
        programs: &["cursor-agent", "grok"],
        door: Door::None {
            why: "Cursor's CLI (now Grok Build) documents no per-run door; GROK_HOME moves the login too",
        },
        through_alc: NOT_AN_ALC_AGENT,
    },
    Adapter {
        name: "antigravity",
        programs: &["agy", "antigravity"],
        door: Door::None {
            why: "Antigravity reads hooks only from the home and project folders; no flag or variable is documented",
        },
        through_alc: Err("no per-run door"),
    },
    Adapter {
        name: "kiro",
        programs: &["kiro-cli", "kiro"],
        door: Door::None {
            why: "Kiro takes hooks from an agent profile chosen by name in the user's or the project's folders; KIRO_HOME moves the sign-in too",
        },
        through_alc: NOT_AN_ALC_AGENT,
    },
];

/// The adapter called `name` (or whose program is called `name`).
pub fn adapter(name: &str) -> Option<&'static Adapter> {
    ADAPTERS
        .iter()
        .find(|adapter| adapter.name == name || adapter.programs.contains(&name))
}

/// The tool names `hooks = "…"` accepts, besides `auto` and `none`: every
/// tool pondlet knows, hooks or not (`status` then says why not).
pub fn known_tools() -> Vec<&'static str> {
    ADAPTERS.iter().map(|adapter| adapter.name).collect()
}

/// The tools pondlet really installs hooks for: those with a per-run door.
/// What a message suggesting a `hooks = "<tool>"` may name.
pub fn hooked_tools() -> Vec<&'static str> {
    ADAPTERS
        .iter()
        .filter(|adapter| !matches!(adapter.door, Door::None { .. }))
        .map(|adapter| adapter.name)
        .collect()
}

/// Why a tool pondlet knows has no hooks, said plainly: `None` for a tool
/// it hooks, or one it does not know.
pub fn no_door(name: &str) -> Option<String> {
    let adapter = adapter(name)?;
    match adapter.door {
        Door::None { why } => Some(format!(
            "{APP} knows {} but has no hooks for it: {why}",
            adapter.name
        )),
        _ => None,
    }
}

/// Where the daemon puts what it hands one agent's run: inside its own
/// config directory, never in the user's tree.
pub fn runtime_dir(config_dir: &Path, workspace: &str, agent: &str) -> PathBuf {
    config_dir
        .join("workspaces")
        .join(workspace)
        .join("hooks")
        .join(agent)
}

/// Reads one of the daemon's environment variables.
pub type EnvReader = std::sync::Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// What the installers need besides the launch.
#[derive(Clone)]
pub struct Context {
    /// The `pondlet` binary the hooks run (the daemon's own executable).
    pub exe: PathBuf,
    /// [`runtime_dir`] for this agent; created when a file is written.
    pub dir: PathBuf,
    /// Reads an environment variable of the daemon (the agent inherits its
    /// environment): `CODEX_HOME`, `HOME`, ... A test supplies its own.
    pub env: EnvReader,
}

impl Context {
    pub fn new(exe: PathBuf, dir: PathBuf) -> Self {
        Self {
            exe,
            dir,
            env: std::sync::Arc::new(|name| {
                std::env::var(name).ok().filter(|value| !value.is_empty())
            }),
        }
    }
}

/// Adds the per-run hook configuration to `planned` when it can, and says
/// what was done. Never fails the launch: anything in the way leaves the
/// launch as it was and is said in the answer.
/// *(step 17)* Whether the entry runs Codex, as far as pondlet can tell: the
/// program (or the alc launcher's `agent`) is `codex`, or `hooks = "codex"`.
pub fn runs_codex(spec: &AgentSpec, tool: Option<&str>) -> bool {
    tool == Some(codex::TOOL) || matches!(&spec.hooks, Hooks::Tool(tool) if tool == codex::TOOL)
}

/// *(step 17)* What pondlet adds to an agent's start whatever its hooks: for
/// Codex, no update prompt ([`codex::quiet_start`]). `None` for any other
/// tool: Claude Code, Gemini CLI, Qwen Code and Droid get nothing (design
/// 6.2: none has a documented per-run switch for a start-up prompt that
/// pondlet could cite).
pub fn start_options(spec: &AgentSpec, planned: &mut Planned) -> Option<String> {
    runs_codex(spec, planned.tool.as_deref()).then(|| codex::quiet_start(planned))
}

/// *(step 17)* What `pondlet check` notes about an agent's start: the
/// options pondlet adds. The tool as [`crate::launchers::plan`] tells it,
/// read from the entry alone.
pub fn start_note(spec: &AgentSpec) -> Option<String> {
    let tool = match &spec.start {
        pondlet_core::team::Start::Run(argv) => argv
            .first()
            .and_then(|program| crate::launchers::program_tool(program)),
        pondlet_core::team::Start::Launcher { launch, .. } => launch
            .get("agent")
            .and_then(toml::Value::as_str)
            .map(str::to_owned),
        pondlet_core::team::Start::Conductor { .. } => None,
    };
    if !runs_codex(spec, tool.as_deref()) {
        return None;
    }
    let own = match &spec.start {
        pondlet_core::team::Start::Run(argv) => {
            codex::own_update_arg(argv.get(1..).unwrap_or_default())
        }
        _ => None,
    };
    Some(match own {
        Some(own) => format!(
            "{}: Codex keeps its own {own} (its update prompt can open; pondlet would press \
             nothing into it, but the agent waits there)",
            spec.name
        ),
        None => format!(
            "{}: Codex is started with -c {} so it opens on its prompt, not on an update \
             prompt (for this run only; config.toml is not written)",
            spec.name,
            codex::NO_UPDATE_CHECK
        ),
    })
}

pub fn install(spec: &AgentSpec, planned: &mut Planned, context: &Context) -> HooksView {
    let mut view = HooksView {
        via: planned.via.map(str::to_owned),
        ..HooksView::default()
    };
    let wanted = match &spec.hooks {
        Hooks::None => {
            view.reason = Some("hooks = \"none\" in the team file".to_owned());
            return view;
        }
        Hooks::Tool(tool) => Some(tool.clone()),
        Hooks::Auto => planned.tool.clone(),
    };
    let Some(wanted) = wanted else {
        view.reason = Some("cannot tell which agent CLI it runs; set hooks = \"<tool>\"".into());
        return view;
    };
    let Some(adapter) = adapter(&wanted) else {
        view.reason = Some(format!(
            "{APP} has no hooks for '{wanted}'; it has hooks for {} only: set hooks = \"<tool>\" \
             if the program is one of those under another name",
            hooked_tools().join(", ")
        ));
        return view;
    };
    view.tool = Some(adapter.name.to_owned());
    if let Some(why) = no_door(adapter.name) {
        view.reason = Some(why);
        return view;
    }
    if let (Some(via), Err(why)) = (planned.via, adapter.through_alc) {
        view.reason = Some(format!(
            "started through {via}, where the hooks cannot reach it: {why}"
        ));
        return view;
    }
    let result = match adapter.door {
        Door::Settings(door) => door.install(planned, context),
        Door::CodexNotify => codex::install(planned, context),
        Door::None { .. } => unreachable!("handled above"),
    };
    match result {
        Ok(()) => view.installed = true,
        Err(why) => view.reason = Some(why),
    }
    view
}

/// The hook command `pondlet` runs as, for a tool that takes a command line
/// (run by a shell): the executable quoted for the platform's shell, then
/// `hook <tool> <event>`. `None` when the path has characters a command line
/// cannot carry safely.
pub fn command_line(exe: &Path, tool: &str, event: &str) -> Option<String> {
    let exe = quote_exe(exe)?;
    Some(format!("{exe} hook {tool} {event}"))
}

/// The executable for a command line. On Windows: forward slashes (which
/// `cmd`, PowerShell and Git Bash all take) inside double quotes; refused
/// when it holds a quote or a character any of those shells expands. On
/// Unix: single quotes.
pub fn quote_exe(exe: &Path) -> Option<String> {
    let text = exe.to_string_lossy();
    if text.chars().any(char::is_control) {
        return None;
    }
    if cfg!(windows) {
        if text.contains(['"', '$', '`', '%', '!', '\'']) {
            return None;
        }
        Some(format!("\"{}\"", text.replace('\\', "/")))
    } else {
        Some(format!("'{}'", text.replace('\'', r"'\''")))
    }
}

/// The executable as an argv element (no shell between): forward slashes on
/// Windows, so a TOML or JSON value carries no backslash escapes.
pub fn exe_arg(exe: &Path) -> String {
    let text = exe.to_string_lossy().into_owned();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text
    }
}

/// Splits a command line the way a POSIX shell would for the simple lines
/// pondlet writes: words, `'…'` and `"…"` quoting, `\` escapes outside
/// single quotes. Used by the drift test and the stub agents.
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\'' => {
                in_word = true;
                for inner in chars.by_ref() {
                    if inner == '\'' {
                        break;
                    }
                    word.push(inner);
                }
            }
            '"' => {
                in_word = true;
                while let Some(inner) = chars.next() {
                    match inner {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                            word.extend(chars.next());
                        }
                        other => word.push(other),
                    }
                }
            }
            '\\' => {
                in_word = true;
                word.extend(chars.next());
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            other => {
                in_word = true;
                word.push(other);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// Writes `bytes` to `name` in the context's directory (created), and
/// answers the path.
fn write_file(context: &Context, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(&context.dir)
        .map_err(|error| format!("cannot create {}: {error}", context.dir.display()))?;
    let path = context.dir.join(name);
    let partial = context.dir.join(format!("{name}.partial"));
    std::fs::write(&partial, bytes)
        .and_then(|()| std::fs::rename(&partial, &path))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(path)
}

/// The agent's own arguments (after the launcher's, if any).
fn agent_args(planned: &Planned) -> &[String] {
    planned
        .launch
        .argv
        .get(planned.args_at..)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_adapter_is_found_by_name_and_program() {
        for adapter in ADAPTERS {
            assert!(std::ptr::eq(super::adapter(adapter.name).unwrap(), adapter));
            for program in adapter.programs {
                assert!(std::ptr::eq(super::adapter(program).unwrap(), adapter));
            }
        }
        assert!(adapter("vim").is_none());
        assert!(known_tools().contains(&"claude"));
    }

    #[test]
    fn the_command_line_quotes_the_executable() {
        if cfg!(windows) {
            assert_eq!(
                command_line(Path::new(r"C:\Program Files\pondlet.exe"), "claude", "Stop").unwrap(),
                "\"C:/Program Files/pondlet.exe\" hook claude Stop"
            );
            assert!(command_line(Path::new(r"C:\a%b\pondlet.exe"), "claude", "Stop").is_none());
        } else {
            assert_eq!(
                command_line(Path::new("/opt/it's/pondlet"), "claude", "Stop").unwrap(),
                r"'/opt/it'\''s/pondlet' hook claude Stop"
            );
        }
        assert_eq!(
            split_command_line(r#""C:/Program Files/p.exe" hook claude Stop"#),
            ["C:/Program Files/p.exe", "hook", "claude", "Stop"]
        );
        assert_eq!(
            split_command_line(r"'/opt/it'\''s/pondlet' hook x y"),
            ["/opt/it's/pondlet", "hook", "x", "y"]
        );
    }

    /// *(step 17)* Codex gets no update prompt whatever its hooks: the prompt
    /// is there with or without them (E had `hooks = "none"`). Nothing is
    /// added for any other tool.
    #[test]
    fn codex_is_started_without_its_update_prompt_whatever_its_hooks() {
        let text = "[[agent]]\nname = \"a\"\nrun = [\"codex\", \"--yolo\"]\nhooks = \"none\"\n\
                    [[agent]]\nname = \"b\"\nrun = [\"my-wrapper\"]\nhooks = \"codex\"\n\
                    [[agent]]\nname = \"c\"\nrun = [\"claude\"]\n\
                    [[agent]]\nname = \"d\"\nrun = [\"codex\", \"-c\", \"check_for_update_on_startup=true\"]\n";
        let dir = std::env::temp_dir();
        let team = pondlet_core::Team::parse(text, &dir.join("pondlet.toml"), &dir)
            .unwrap()
            .team;
        let planned = |spec: &AgentSpec| Planned {
            launch: pondlet_core::Launch {
                argv: match &spec.start {
                    pondlet_core::team::Start::Run(argv) => argv.clone(),
                    _ => Vec::new(),
                },
                env: Vec::new(),
                cwd: dir.clone(),
            },
            tool: match &spec.start {
                pondlet_core::team::Start::Run(argv) => crate::launchers::program_tool(&argv[0]),
                _ => None,
            },
            args_at: 1,
            via: None,
        };
        let started: Vec<Vec<String>> = team
            .agents
            .iter()
            .map(|spec| {
                let mut plan = planned(spec);
                start_options(spec, &mut plan);
                plan.launch.argv
            })
            .collect();
        assert_eq!(
            started[0],
            ["codex", "-c", codex::NO_UPDATE_CHECK, "--yolo"],
            "hooks = none"
        );
        assert_eq!(started[1], ["my-wrapper", "-c", codex::NO_UPDATE_CHECK]);
        assert_eq!(started[2], ["claude"]);
        assert_eq!(
            started[3],
            ["codex", "-c", "check_for_update_on_startup=true"],
            "their own setting"
        );
        let notes: Vec<Option<String>> = team.agents.iter().map(start_note).collect();
        assert!(
            notes[0]
                .as_deref()
                .unwrap()
                .starts_with("a: Codex is started with -c")
        );
        assert!(notes[1].is_some());
        assert!(notes[2].is_none());
        assert!(notes[3].as_deref().unwrap().contains("keeps its own"));
    }
}
