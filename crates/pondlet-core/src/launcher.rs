//! Launchers: turn an agent entry into the exact `{argv, env, cwd}` a
//! [`Backend`](crate::Backend) starts.
//!
//! A launcher only *builds* an argument vector. It never spawns, links or
//! parses the program it names, so a launcher for another tool is a few lines
//! and does not make this crate depend on that tool.

use std::path::PathBuf;

use crate::env_var;
use crate::store::Workspace;
use crate::team::{AgentSpec, Start};

/// What to start: an argument vector (never a shell string), the variables
/// to set on top of the backend's own environment, and the directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    /// The agent asks for a launcher other than this one.
    WrongLauncher { agent: String, wanted: String },
    /// The agent's `launch` parameters do not suit this launcher. The message
    /// names the field.
    Invalid { agent: String, message: String },
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongLauncher { agent, wanted } => {
                write!(f, "agent '{agent}' uses the '{wanted}' launcher")
            }
            Self::Invalid { agent, message } => write!(f, "agent '{agent}': {message}"),
        }
    }
}

impl std::error::Error for LaunchError {}

/// Turns an agent entry into a [`Launch`].
///
/// Object-safe and `Send + Sync`, so the daemon can hold a
/// `Vec<Box<dyn Launcher>>` and pick one by [`name`](Self::name) - the value
/// of the entry's `launcher` field, `"raw"` for `run`.
pub trait Launcher: Send + Sync {
    /// The name an agent entry selects this launcher by.
    fn name(&self) -> &str;

    /// Builds the launch for `agent` in `workspace`. Pure: reads nothing,
    /// starts nothing.
    fn resolve(&self, agent: &AgentSpec, workspace: &Workspace) -> Result<Launch, LaunchError>;
}

/// The default launcher: the entry's `run` argv, verbatim, in the agent's
/// `cwd` under the workspace.
///
/// It adds two variables so whatever runs inside can say who it is when it
/// reports its state: `<APP>_AGENT` (the agent's name) and `<APP>_WORKSPACE`
/// (the workspace id). `role` and `model` are not passed on the command
/// line: `run` is the exact argv the user wrote. The role reaches the agent
/// as its first message, the daemon's briefing (design 6.2), through its
/// prompt like any other message.
/// The built-in top agent (`conductor`) is not launched at all: the daemon
/// runs it.
#[derive(Debug, Clone, Copy, Default)]
pub struct RawLauncher;

impl RawLauncher {
    pub const NAME: &'static str = "raw";
}

impl Launcher for RawLauncher {
    fn name(&self) -> &str {
        Self::NAME
    }

    fn resolve(&self, agent: &AgentSpec, workspace: &Workspace) -> Result<Launch, LaunchError> {
        let argv = match &agent.start {
            Start::Run(argv) => argv.clone(),
            Start::Launcher { launcher, .. } => {
                return Err(LaunchError::WrongLauncher {
                    agent: agent.name.clone(),
                    wanted: launcher.clone(),
                });
            }
            Start::Conductor { .. } => {
                return Err(LaunchError::WrongLauncher {
                    agent: agent.name.clone(),
                    wanted: "conductor (the built-in top agent, run by the daemon)".to_owned(),
                });
            }
        };
        if argv.first().is_none_or(|program| program.is_empty()) {
            return Err(LaunchError::Invalid {
                agent: agent.name.clone(),
                message: "run must name a program".to_owned(),
            });
        }
        Ok(Launch {
            argv,
            env: identity_env(agent, workspace),
            cwd: PathBuf::from(&workspace.cwd).join(&agent.cwd),
        })
    }
}

/// The variables every launcher should set: who this agent is.
pub fn identity_env(agent: &AgentSpec, workspace: &Workspace) -> Vec<(String, String)> {
    vec![
        (env_var("AGENT"), agent.name.clone()),
        (env_var("WORKSPACE"), workspace.id.clone()),
    ]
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

    fn agent(start: Start, cwd: &str) -> AgentSpec {
        AgentSpec {
            name: "lead".to_owned(),
            start,
            role: Some(crate::team::Role::Text("ignored by raw".to_owned())),
            model: None,
            cwd: PathBuf::from(cwd),
            parent: None,
            privileged: false,
            listen: Vec::new(),
            can_send: Vec::new(),
            deliver: crate::team::Deliver::Confirmed,
            mcp: Vec::new(),
            hooks: crate::team::Hooks::Auto,
            brief: true,
        }
    }

    #[test]
    fn raw_passes_the_argv_verbatim_and_joins_the_cwd() {
        let argv = vec![
            "claude".to_owned(),
            "--flag".to_owned(),
            "two words".to_owned(),
            "$HOME;rm".to_owned(),
        ];
        let launch = RawLauncher
            .resolve(&agent(Start::Run(argv.clone()), "pkg"), &workspace())
            .unwrap();
        assert_eq!(launch.argv, argv);
        assert_eq!(launch.cwd, PathBuf::from(&workspace().cwd).join("pkg"));
        assert_eq!(
            launch.env,
            vec![
                (env_var("AGENT"), "lead".to_owned()),
                (env_var("WORKSPACE"), "ws-7qk2m9xb".to_owned()),
            ]
        );
        let root = RawLauncher
            .resolve(&agent(Start::Run(argv), ""), &workspace())
            .unwrap();
        assert_eq!(root.cwd, PathBuf::from(&workspace().cwd));
    }

    #[test]
    fn raw_refuses_an_agent_meant_for_another_launcher() {
        let start = Start::Launcher {
            launcher: "other".to_owned(),
            launch: toml::Table::new(),
        };
        assert_eq!(
            RawLauncher.resolve(&agent(start, ""), &workspace()),
            Err(LaunchError::WrongLauncher {
                agent: "lead".to_owned(),
                wanted: "other".to_owned()
            })
        );
        assert!(
            RawLauncher
                .resolve(&agent(Start::Run(Vec::new()), ""), &workspace())
                .is_err()
        );
        assert!(matches!(
            RawLauncher.resolve(
                &agent(
                    Start::Conductor {
                        brain: None,
                        timeout: None
                    },
                    ""
                ),
                &workspace()
            ),
            Err(LaunchError::WrongLauncher { .. })
        ));
    }

    #[test]
    fn launchers_are_usable_as_trait_objects() {
        let launchers: Vec<Box<dyn Launcher>> = vec![Box::new(RawLauncher)];
        assert_eq!(launchers[0].name(), "raw");
    }
}
