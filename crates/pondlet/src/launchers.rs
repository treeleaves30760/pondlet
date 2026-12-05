//! *(step 9)* Choosing and running a launcher, and the launchers that live
//! outside the core: `alc`.
//!
//! A launcher only builds an argument vector (design 5.2): nothing here
//! starts, links or asks the program it names. The core has the trait and the
//! raw launcher; the core may not name alc, so its launcher is here.
//!
//! [`plan`] is what the daemon calls to start an agent. Besides the launch it
//! says which tool the entry runs (for the hook adapters, [`crate::hooks`])
//! and where the agent's own arguments begin, so a hook adapter can put its
//! per-run flag where the agent - not a launcher in front of it - reads it.

use std::path::{Path, PathBuf};

use pondlet_core::launcher::identity_env;
use pondlet_core::team::{EntryKind, EntryRef, Finding, Hooks, Severity, Start};
use pondlet_core::{
    AgentSpec, Launch, LaunchError, Launcher, RawLauncher, Team, Workspace, env_var, team_file_name,
};
use toml::Value;

/// A launch, and what the hook adapters need to know about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub launch: Launch,
    /// The agent CLI the entry runs, by the name the hook adapters use
    /// (`claude`, `codex`, ...), when it can be told: the program's file name
    /// for `run`, the `agent` for the alc launcher. Unknown names are kept;
    /// the hook adapters decide whether they know them.
    pub tool: Option<String>,
    /// Where in `launch.argv` the agent's own arguments begin: after the
    /// program for `run`; after alc's `--` for the alc launcher.
    pub args_at: usize,
    /// The launcher standing between the daemon and the agent CLI, if any.
    pub via: Option<&'static str>,
}

/// Builds the launch for an agent entry.
pub fn plan(spec: &AgentSpec, workspace: &Workspace) -> Result<Planned, LaunchError> {
    match &spec.start {
        Start::Launcher { launcher, .. } if launcher == AlcLauncher::NAME => {
            let alc = AlcLauncher::from_env();
            let launch = alc.resolve(spec, workspace)?;
            let args_at = launch
                .argv
                .iter()
                .position(|arg| arg == "--")
                .map_or(launch.argv.len(), |at| at + 1);
            let tool = match &spec.start {
                Start::Launcher { launch, .. } => launch
                    .get("agent")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                _ => None,
            };
            Ok(Planned {
                launch,
                tool,
                args_at,
                via: Some(AlcLauncher::NAME),
            })
        }
        Start::Launcher { launcher, .. } => Err(LaunchError::Invalid {
            agent: spec.name.clone(),
            message: unknown_launcher(launcher),
        }),
        _ => {
            let launch = RawLauncher.resolve(spec, workspace)?;
            let tool = launch
                .argv
                .first()
                .and_then(|program| program_tool(program));
            Ok(Planned {
                launch,
                tool,
                args_at: 1,
                via: None,
            })
        }
    }
}

fn unknown_launcher(name: &str) -> String {
    format!(
        "there is no launcher named '{name}'; this build has `run` (the raw launcher) and \
         launcher = \"{}\"",
        AlcLauncher::NAME
    )
}

/// The tool a program path names: its file name without the extension, in
/// lower case (`C:\bin\Claude.exe` → `claude`). Hook adapters map aliases.
pub fn program_tool(program: &str) -> Option<String> {
    // Both separators, whatever the platform: a team file is shared.
    let name = program.rsplit(['/', '\\']).next()?;
    let stem = Path::new(name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase())?;
    (!stem.is_empty()).then_some(stem)
}

/// The findings the launchers and hook adapters add to a team the core
/// accepted: an unknown launcher, a bad `launch` table, an unknown `hooks`
/// tool. Every one names the file, the entry and the field.
pub fn check_team(team: &Team) -> Vec<Finding> {
    let file = team.dir.join(team_file_name());
    let mut findings = Vec::new();
    let mut error = |agent: &str, field: &str, message: String| {
        findings.push(Finding {
            severity: Severity::Error,
            file: file.clone(),
            entry: Some(EntryRef {
                kind: EntryKind::Agent,
                name: agent.to_owned(),
            }),
            field: Some(field.to_owned()),
            message,
        });
    };
    for agent in &team.agents {
        if let Start::Launcher { launcher, launch } = &agent.start {
            if launcher == AlcLauncher::NAME {
                for (field, message) in AlcLaunch::parse(launch).err().unwrap_or_default() {
                    error(&agent.name, &field, message);
                }
            } else {
                error(&agent.name, "launcher", unknown_launcher(launcher));
            }
        }
        if let Hooks::Tool(tool) = &agent.hooks
            && crate::hooks::adapter(tool).is_none()
        {
            error(
                &agent.name,
                "hooks",
                format!(
                    "pondlet has no hooks for '{tool}'; it has hooks for {} (or say \"auto\" or \"none\")",
                    crate::hooks::hooked_tools().join(", ")
                ),
            );
        }
    }
    findings
}

/// The agent CLIs `alc` launches (its own subcommands, `alc --help`, 3.2.0).
pub const ALC_AGENTS: [&str; 9] = [
    "claude", "codex", "opencode", "pi", "copilot", "goose", "qwen", "kimi", "agy",
];

/// The keys of `launch` for `launcher = "alc"`.
const ALC_KEYS: [&str; 6] = ["agent", "provider", "model", "effort", "context", "args"];

/// `alc claude --effort` values (alc 3.2.0).
const ALC_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// `alc claude --context` values (alc 3.2.0).
const ALC_CONTEXTS: [&str; 2] = ["standard", "max"];

/// `launch = { … }` for the alc launcher, checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlcLaunch {
    /// The alc subcommand: one of [`ALC_AGENTS`].
    pub agent: String,
    /// `--provider <profile>`: a provider profile of the user's alc config.
    pub provider: Option<String>,
    /// `alc claude --model`, `--effort`, `--context` (Claude Code on alc's
    /// Codex route); alc's other agents have no such options.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub context: Option<String>,
    /// Passed to the agent unchanged, after `--`.
    pub args: Vec<String>,
}

impl AlcLaunch {
    /// Reads `launch`. Every problem is `(field, message)`, the field
    /// dotted from the entry (`launch.agent`).
    pub fn parse(table: &toml::Table) -> Result<Self, Vec<(String, String)>> {
        let mut problems = Vec::new();
        let mut problem = |key: &str, message: String| {
            problems.push((format!("launch.{key}"), message));
        };
        for key in table.keys() {
            if !ALC_KEYS.contains(&key.as_str()) {
                problem(
                    key,
                    format!(
                        "is not a key of the alc launcher; it takes {}",
                        ALC_KEYS.join(", ")
                    ),
                );
            }
        }
        let mut text = |key: &str| -> Option<String> {
            match table.get(key)? {
                Value::String(text) if !text.trim().is_empty() && !text.contains('\0') => {
                    Some(text.clone())
                }
                Value::String(_) => {
                    problem(key, "cannot be empty".to_owned());
                    None
                }
                other => {
                    problem(key, format!("must be a string, not {}", other.type_str()));
                    None
                }
            }
        };
        let agent = text("agent");
        let provider = text("provider");
        let model = text("model");
        let effort = text("effort");
        let context = text("context");
        let args = match table.get("args") {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                let mut args = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    match item {
                        Value::String(text) if !text.contains('\0') => args.push(text.clone()),
                        Value::String(_) => problems.push((
                            format!("launch.args[{index}]"),
                            "an argument cannot contain a NUL character".to_owned(),
                        )),
                        other => problems.push((
                            format!("launch.args[{index}]"),
                            format!("must be a string, not {}", other.type_str()),
                        )),
                    }
                }
                args
            }
            Some(other) => {
                problems.push((
                    "launch.args".to_owned(),
                    format!("must be an array of strings, not {}", other.type_str()),
                ));
                Vec::new()
            }
        };
        let mut problem = |key: &str, message: String| {
            problems.push((format!("launch.{key}"), message));
        };
        match agent.as_deref() {
            None if !table.contains_key("agent") => problem(
                "agent",
                format!(
                    "is required: the agent alc starts, one of {}",
                    ALC_AGENTS.join(", ")
                ),
            ),
            Some(name) if !ALC_AGENTS.contains(&name) => problem(
                "agent",
                format!(
                    "'{name}' is not an agent alc launches; use one of {}",
                    ALC_AGENTS.join(", ")
                ),
            ),
            _ => {}
        }
        if let Some(provider) = &provider
            && provider.starts_with('-')
        {
            problem(
                "provider",
                format!("'{provider}' is not a provider profile name"),
            );
        }
        let is_claude = agent.as_deref() == Some("claude");
        for (key, value) in [
            ("model", &model),
            ("effort", &effort),
            ("context", &context),
        ] {
            if value.is_some() && agent.is_some() && !is_claude {
                problem(
                    key,
                    format!(
                        "only `alc claude` takes --{key}; for another agent put its own flag in \
                         `args`"
                    ),
                );
            }
        }
        if let Some(effort) = &effort
            && !ALC_EFFORTS.contains(&effort.as_str())
        {
            problem(
                "effort",
                format!("'{effort}' is not one of {}", ALC_EFFORTS.join(", ")),
            );
        }
        if let Some(context) = &context
            && !ALC_CONTEXTS.contains(&context.as_str())
        {
            problem(
                "context",
                format!("'{context}' is not one of {}", ALC_CONTEXTS.join(", ")),
            );
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        Ok(Self {
            agent: agent.unwrap_or_default(),
            provider,
            model,
            effort,
            context,
            args,
        })
    }

    /// The argv after alc's own program name:
    /// `--no-share <agent> [--provider P] [--model M] [--effort E]
    /// [--context C] -- <args…>`.
    ///
    /// `--no-share`: pondlet owns the agent's terminal. A shared alc session
    /// (`ALC_SHARE`, or alc's share-by-default setting) would move the agent
    /// under alc's hub, away from this terminal and from the environment that
    /// carries the agent's credential. `--` is alc's unambiguous form: every
    /// word after it is the agent's, including flags alc has a name for.
    pub fn arguments(&self) -> Vec<String> {
        let mut argv = vec!["--no-share".to_owned(), self.agent.clone()];
        for (flag, value) in [
            ("--provider", &self.provider),
            ("--model", &self.model),
            ("--effort", &self.effort),
            ("--context", &self.context),
        ] {
            if let Some(value) = value {
                argv.push(flag.to_owned());
                argv.push(value.clone());
            }
        }
        argv.push("--".to_owned());
        argv.extend(self.args.iter().cloned());
        argv
    }
}

/// `launcher = "alc"`: the owner's `alc` CLI, which starts the agent with the
/// provider it is configured for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlcLauncher {
    /// The program: `alc`, or `<APP>_ALC_BIN` (tests point it at a stub).
    pub program: String,
}

impl AlcLauncher {
    pub const NAME: &'static str = "alc";

    /// The binary's name comes from this one place: `<APP>_ALC_BIN` when it
    /// is set and not empty, else `alc` (found on `PATH` by the backend).
    pub fn from_env() -> Self {
        Self {
            program: std::env::var(Self::bin_var())
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| Self::NAME.to_owned()),
        }
    }

    pub fn bin_var() -> String {
        env_var("ALC_BIN")
    }
}

impl Launcher for AlcLauncher {
    fn name(&self) -> &str {
        Self::NAME
    }

    fn resolve(&self, agent: &AgentSpec, workspace: &Workspace) -> Result<Launch, LaunchError> {
        let Start::Launcher { launcher, launch } = &agent.start else {
            return Err(LaunchError::WrongLauncher {
                agent: agent.name.clone(),
                wanted: match &agent.start {
                    Start::Run(_) => RawLauncher::NAME.to_owned(),
                    _ => "conductor (the built-in top agent, run by the daemon)".to_owned(),
                },
            });
        };
        if launcher != Self::NAME {
            return Err(LaunchError::WrongLauncher {
                agent: agent.name.clone(),
                wanted: launcher.clone(),
            });
        }
        let parsed = AlcLaunch::parse(launch).map_err(|problems| LaunchError::Invalid {
            agent: agent.name.clone(),
            message: problems
                .iter()
                .map(|(field, message)| format!("field '{field}': {message}"))
                .collect::<Vec<_>>()
                .join("; "),
        })?;
        let mut argv = vec![self.program.clone()];
        argv.extend(parsed.arguments());
        Ok(Launch {
            argv,
            env: identity_env(agent, workspace),
            cwd: PathBuf::from(&workspace.cwd).join(&agent.cwd),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> Workspace {
        Workspace {
            id: "ws-7qk2m9xb".to_owned(),
            name: "w".to_owned(),
            cwd: if cfg!(windows) {
                r"C:\repo".to_owned()
            } else {
                "/repo".to_owned()
            },
            created_at: 0,
            last_opened_at: 0,
            pinned: false,
        }
    }

    fn parse_team(agents: &str) -> Result<Team, String> {
        let temp = std::env::temp_dir();
        let text = format!("[workspace]\nname = \"t\"\n{agents}");
        Team::parse(&text, &temp.join("pondlet.toml"), &temp)
            .map(|loaded| loaded.team)
            .map_err(|errors| errors.to_string())
    }

    fn launch(table: &str) -> toml::Table {
        toml::from_str(table).unwrap()
    }

    #[test]
    fn the_alc_argv_is_the_documented_shape() {
        let parsed = AlcLaunch::parse(&launch(
            "agent = \"codex\"\nprovider = \"openai\"\nargs = [\"--yolo\", \"two words\"]",
        ))
        .unwrap();
        assert_eq!(
            parsed.arguments(),
            [
                "--no-share",
                "codex",
                "--provider",
                "openai",
                "--",
                "--yolo",
                "two words"
            ]
        );
        let claude = AlcLaunch::parse(&launch(
            "agent = \"claude\"\nprovider = \"codex\"\nmodel = \"gpt-5.6-terra\"\neffort = \"high\"\ncontext = \"max\"",
        ))
        .unwrap();
        assert_eq!(
            claude.arguments(),
            [
                "--no-share",
                "claude",
                "--provider",
                "codex",
                "--model",
                "gpt-5.6-terra",
                "--effort",
                "high",
                "--context",
                "max",
                "--"
            ]
        );
    }

    #[test]
    fn every_bad_launch_names_its_field() {
        for (table, field) in [
            ("provider = \"x\"", "launch.agent"),
            ("agent = \"vim\"", "launch.agent"),
            ("agent = 3", "launch.agent"),
            ("agent = \"\"", "launch.agent"),
            ("agent = \"codex\"\nmodel = \"m\"", "launch.model"),
            ("agent = \"codex\"\neffort = \"high\"", "launch.effort"),
            ("agent = \"claude\"\neffort = \"huge\"", "launch.effort"),
            ("agent = \"claude\"\ncontext = \"all\"", "launch.context"),
            ("agent = \"codex\"\nargs = \"--yolo\"", "launch.args"),
            ("agent = \"codex\"\nargs = [1]", "launch.args[0]"),
            ("agent = \"codex\"\nprofile = \"x\"", "launch.profile"),
            (
                "agent = \"codex\"\nprovider = \"--evil\"",
                "launch.provider",
            ),
        ] {
            let problems = AlcLaunch::parse(&launch(table)).unwrap_err();
            assert!(
                problems.iter().any(|(at, _)| at == field),
                "{table:?}: {problems:?}"
            );
        }
    }

    #[test]
    fn check_team_reports_file_entry_and_field() {
        let team = parse_team(
            "[[agent]]\nname = \"dev\"\nlauncher = \"alc\"\nlaunch = { agent = \"vim\" }\n\
             [[agent]]\nname = \"kt\"\nlauncher = \"kt\"\nlaunch = {}\n\
             [[agent]]\nname = \"h\"\nrun = [\"x\"]\nhooks = \"notatool\"\n",
        )
        .unwrap();
        let findings: Vec<String> = check_team(&team).iter().map(ToString::to_string).collect();
        assert_eq!(findings.len(), 3, "{findings:#?}");
        assert!(findings[0].contains("pondlet.toml: agent 'dev': field 'launch.agent'"));
        assert!(findings[1].contains("agent 'kt': field 'launcher'"));
        assert!(findings[2].contains("agent 'h': field 'hooks'"));
        let fine = parse_team(
            "[[agent]]\nname = \"dev\"\nlauncher = \"alc\"\nlaunch = { agent = \"codex\", provider = \"openai\" }\nhooks = \"none\"\n",
        )
        .unwrap();
        assert!(check_team(&fine).is_empty());
    }

    #[test]
    fn the_alc_launcher_builds_the_argv_only() {
        let team = parse_team(
            "[[agent]]\nname = \"dev\"\nlauncher = \"alc\"\ncwd = \"pkg\"\nlaunch = { agent = \"codex\", provider = \"openai\", args = [\"--yolo\"] }\n",
        )
        .unwrap();
        let alc = AlcLauncher {
            program: "alc-stub".to_owned(),
        };
        let launch = alc.resolve(&team.agents[0], &workspace()).unwrap();
        assert_eq!(
            launch.argv,
            [
                "alc-stub",
                "--no-share",
                "codex",
                "--provider",
                "openai",
                "--",
                "--yolo"
            ]
        );
        assert_eq!(launch.cwd, PathBuf::from(&workspace().cwd).join("pkg"));
        assert_eq!(
            launch.env,
            vec![
                (env_var("AGENT"), "dev".to_owned()),
                (env_var("WORKSPACE"), "ws-7qk2m9xb".to_owned()),
            ]
        );
        assert_eq!(AlcLauncher::bin_var(), "PONDLET_ALC_BIN");
    }

    #[test]
    fn plan_says_which_tool_and_where_its_arguments_begin() {
        let team = parse_team(
            "[[agent]]\nname = \"a\"\nrun = ['C:\\tools\\Claude.exe', '--x']\n\
             [[agent]]\nname = \"b\"\nlauncher = \"alc\"\nlaunch = { agent = \"codex\", args = [\"--yolo\"] }\n",
        )
        .unwrap();
        let raw = plan(&team.agents[0], &workspace()).unwrap();
        assert_eq!(raw.tool.as_deref(), Some("claude"));
        assert_eq!((raw.args_at, raw.via), (1, None));
        let alc = plan(&team.agents[1], &workspace()).unwrap();
        assert_eq!(alc.tool.as_deref(), Some("codex"));
        assert_eq!(alc.launch.argv[alc.args_at], "--yolo");
        assert_eq!(alc.via, Some("alc"));
        assert_eq!(program_tool("/usr/bin/codex").as_deref(), Some("codex"));
        assert_eq!(program_tool("opencode.cmd").as_deref(), Some("opencode"));
    }
}
