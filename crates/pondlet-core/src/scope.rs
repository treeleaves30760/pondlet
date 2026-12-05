//! Who may do what: the hierarchy rule as a pure function.
//!
//! Every caller of the daemon has a [`Scope`]: the user, who may do
//! everything, or one agent. An agent may always report, read its own inbox,
//! write the board, and send on the channels its `can_send` lists. A
//! *privileged* agent may also act on the agents **below** it - add and
//! remove them, send them a message, read their reports and state, stop
//! them - and on nothing else: not on itself, not on its parent, not on a
//! sibling. Control flows down; reports flow up.
//!
//! This module only decides. Enforcing it is the daemon's job; every refusal
//! names the rule that refused, so the agent (and the human reading its
//! terminal) can tell what to do instead.
//!
//! *(step 6, mods)* A third kind of caller: a **mod**'s command, holding a
//! credential that carries only the permissions its manifest lists
//! ([`crate::mods::Permission`]). It is neither the user nor an agent: the
//! hierarchy does not apply to it, and its permissions decide everything -
//! checked before anything else, so a mod without `read` cannot even learn
//! which agents exist. What is the user's alone (operating the team, typing
//! into a terminal, attaching, stopping the daemon, running a mod) and what
//! is an agent's alone (reporting) it may never do, whatever it holds.

use std::collections::BTreeMap;
use std::fmt;

use crate::mods::Permission;
use crate::team::Team;

/// Who is asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// The human: every action on every agent.
    User,
    /// An agent, by name.
    Agent(String),
    /// *(step 6, mods)* A mod's command: exactly its manifest's permissions.
    Mod(ModGrant),
}

/// What a mod's credential carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModGrant {
    /// The mod's id.
    pub id: String,
    pub permissions: Vec<Permission>,
}

impl ModGrant {
    fn holds(&self) -> String {
        if self.permissions.is_empty() {
            "no permissions".to_owned()
        } else {
            format!(
                "only {}",
                self.permissions
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    }
}

/// What is being asked, with its target where it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Hand a report upward / set one's own state.
    Report,
    /// Read one's own inbox.
    ReadInbox,
    /// Write the workspace's board.
    WriteBoard,
    /// Post on a channel.
    SendOn { channel: String },
    /// Add an agent with this parent.
    Add { parent: String },
    /// Remove this agent.
    Remove { agent: String },
    /// Send this agent a message directly.
    Message { agent: String },
    /// Read this agent's reports.
    ReadReports { agent: String },
    /// Read this agent's state.
    ReadState { agent: String },
    /// Stop this agent.
    Stop { agent: String },
    /// Start this (stopped) agent again.
    Start { agent: String },
    /// Read this agent's screen (`peek`). The read rule: as reading its
    /// state.
    Peek { agent: String },
    /// Start or stop a workflow run. `what` names it for the refusal.
    Workflow { what: String },
    /// Something only the human does: start or stop the team, type raw
    /// bytes into a terminal, attach to one, stop the daemon. `what` names
    /// it for the refusal ("typing raw input into a terminal").
    Operate { what: String },
    /// *(step 6, mods)* Read the team as a whole: `ls`, `status`, the
    /// reports, runs and their logs, the board, push events. Anyone may,
    /// but a mod only with `read`.
    Read { what: String },
}

impl Action {
    /// What a refusal or a log line calls it.
    pub fn what(&self) -> String {
        match self {
            Self::Report => "reporting".to_owned(),
            Self::ReadInbox => "reading an inbox".to_owned(),
            Self::WriteBoard => "writing the board".to_owned(),
            Self::SendOn { channel } => format!("sending on #{channel}"),
            Self::Add { parent } => format!("adding an agent below '{parent}'"),
            Self::Remove { agent } => format!("removing '{agent}'"),
            Self::Message { agent } => format!("sending '{agent}' a message"),
            Self::ReadReports { agent } => format!("reading the reports of '{agent}'"),
            Self::ReadState { agent } => format!("reading the state of '{agent}'"),
            Self::Stop { agent } => format!("stopping '{agent}'"),
            Self::Start { agent } => format!("starting '{agent}'"),
            Self::Peek { agent } => format!("reading the screen of '{agent}'"),
            Self::Workflow { what } | Self::Operate { what } | Self::Read { what } => what.clone(),
        }
    }

    /// *(step 6, mods)* The permission a mod needs for it; `None`: no mod
    /// may, whatever it holds.
    pub fn permission(&self) -> Option<Permission> {
        match self {
            Self::Read { .. }
            | Self::ReadInbox
            | Self::ReadReports { .. }
            | Self::ReadState { .. } => Some(Permission::Read),
            Self::Peek { .. } => Some(Permission::Screens),
            Self::WriteBoard => Some(Permission::BoardWrite),
            Self::SendOn { .. } | Self::Message { .. } => Some(Permission::Send),
            Self::Workflow { .. } => Some(Permission::Runs),
            Self::Add { .. } | Self::Remove { .. } | Self::Stop { .. } | Self::Start { .. } => {
                Some(Permission::Agents)
            }
            Self::Report | Self::Operate { .. } => None,
        }
    }
}

/// Why an action was refused. Each names its rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The caller is not an agent of this team.
    UnknownCaller { caller: String },
    /// The target agent does not exist.
    UnknownAgent { agent: String },
    /// The channel does not exist.
    UnknownChannel { channel: String },
    /// The channel is not in the caller's `can_send`.
    NotInCanSend { caller: String, channel: String },
    /// Only privileged agents act on other agents.
    NotPrivileged { caller: String },
    /// A privileged agent acts only on agents below it.
    NotBelow { caller: String, agent: String },
    /// Only the user operates the team itself.
    UserOnly { caller: String, what: String },
    /// The caller presented a credential no running agent holds.
    UnknownCredential,
    /// *(step 6, mods)* A mod's credential does not carry the permission,
    /// or (`needs: None`) no mod may do this at all.
    NotPermitted {
        caller: String,
        what: String,
        needs: Option<Permission>,
        holds: String,
    },
    /// *(step 6, mods)* A mod's command acts only on the workspace it runs
    /// for; in the global context (`own: None`) it has none, and may name
    /// none. `asked` is the other workspace's id, when the request named
    /// one.
    OtherWorkspace {
        caller: String,
        own: Option<String>,
        asked: Option<String>,
    },
}

/// *(step 6, mods)* What a request says about a workspace, for the
/// workspace rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceAim<'a> {
    /// It is not about a workspace (`ping`, `info`).
    Nothing,
    /// It is about a workspace and names none, or a folder that is no
    /// workspace: the caller's own is meant.
    Own,
    /// It names this workspace (by its folder, resolved to its id).
    Named(&'a str),
}

/// *(step 6, mods)* The workspace rule: a mod running for workspace `own`
/// may name only that one; a mod running in the global context (`own:
/// None`) has no workspace and may make no request that is about one.
pub fn workspace_rule(mod_id: &str, own: Option<&str>, aim: WorkspaceAim) -> Result<(), Refusal> {
    let refuse = |asked: Option<&str>| Refusal::OtherWorkspace {
        caller: mod_id.to_owned(),
        own: own.map(str::to_owned),
        asked: asked.map(str::to_owned),
    };
    match (own, aim) {
        (_, WorkspaceAim::Nothing) => Ok(()),
        (None, WorkspaceAim::Own) => Err(refuse(None)),
        (None, WorkspaceAim::Named(asked)) => Err(refuse(Some(asked))),
        (Some(_), WorkspaceAim::Own) => Ok(()),
        (Some(own), WorkspaceAim::Named(asked)) if asked == own => Ok(()),
        (Some(_), WorkspaceAim::Named(asked)) => Err(refuse(Some(asked))),
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCaller { caller } => {
                write!(f, "refused: '{caller}' is not an agent of this team")
            }
            Self::UnknownAgent { agent } => write!(f, "there is no agent '{agent}' in this team"),
            Self::UnknownChannel { channel } => {
                write!(f, "there is no channel '#{channel}' in this team")
            }
            Self::NotInCanSend { caller, channel } => write!(
                f,
                "refused by the can_send rule: '{caller}' may send only on the channels its \
                 can_send lists, and '#{channel}' is not one of them"
            ),
            Self::NotPrivileged { caller } => write!(
                f,
                "refused by the privilege rule: '{caller}' is not privileged, so it may only \
                 report, read its inbox, write the board and send on its channels"
            ),
            Self::NotBelow { caller, agent } => write!(
                f,
                "refused by the hierarchy rule: '{caller}' may act only on agents below it, and \
                 '{agent}' is not (control flows down, reports flow up)"
            ),
            Self::UserOnly { caller, what } => write!(
                f,
                "refused by the user-only rule: '{caller}' is an agent, and {what} is for the user alone; an agent reports, sends and writes the board"
            ),
            Self::UnknownCredential => write!(
                f,
                "refused by the credential rule: the credential presented belongs to no running agent (an agent gets its own in {} when it starts; the user presents none)",
                crate::env_var("TOKEN")
            ),
            Self::NotPermitted {
                caller,
                what,
                needs: Some(needs),
                holds,
            } => write!(
                f,
                "refused by the permission rule: mod '{caller}' holds {holds}, and {what} needs '{needs}', which its manifest does not ask for"
            ),
            Self::NotPermitted {
                caller,
                what,
                needs: None,
                ..
            } => write!(
                f,
                "refused by the permission rule: mod '{caller}' may never do {what}, whatever its permissions: that is the user's (or an agent's) alone"
            ),
            Self::OtherWorkspace {
                caller,
                own: Some(own),
                asked,
            } => write!(
                f,
                "refused by the workspace rule: mod '{caller}' runs for workspace '{own}' and acts only on it; this request is about '{}'",
                asked.as_deref().unwrap_or("another workspace")
            ),
            Self::OtherWorkspace {
                caller,
                own: None,
                asked,
            } => write!(
                f,
                "refused by the workspace rule: mod '{caller}' ran in the global context; it has no workspace, so it may make no request about one{}",
                asked
                    .as_deref()
                    .map(|asked| format!(" (this one is about '{asked}')"))
                    .unwrap_or_default()
            ),
        }
    }
}

impl std::error::Error for Refusal {}

impl Refusal {
    /// The scope rule that refused, for the daemon's log; `None` when nothing
    /// was refused but something was not found (an unknown agent or
    /// channel).
    pub fn rule(&self) -> Option<&'static str> {
        match self {
            Self::UnknownAgent { .. } | Self::UnknownChannel { .. } => None,
            Self::UnknownCaller { .. } | Self::UnknownCredential => Some("credential"),
            Self::NotInCanSend { .. } => Some("can_send"),
            Self::NotPrivileged { .. } => Some("privilege"),
            Self::NotBelow { .. } => Some("hierarchy"),
            Self::UserOnly { .. } => Some("user-only"),
            Self::NotPermitted { .. } => Some("permission"),
            Self::OtherWorkspace { .. } => Some("workspace"),
        }
    }
}

/// One agent as the rule needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub parent: Option<String>,
    pub privileged: bool,
    pub can_send: Vec<String>,
}

/// The hierarchy and channels the rule is checked against: the team file's,
/// plus any agents added at run time. Pure data.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Topology {
    members: BTreeMap<String, Member>,
    channels: Vec<String>,
}

impl Topology {
    pub fn from_team(team: &Team) -> Self {
        Self {
            members: team
                .agents
                .iter()
                .map(|agent| {
                    (
                        agent.name.clone(),
                        Member {
                            parent: agent.parent.clone(),
                            privileged: agent.privileged,
                            can_send: agent.can_send.clone(),
                        },
                    )
                })
                .collect(),
            channels: team
                .channels
                .iter()
                .map(|channel| channel.name.clone())
                .collect(),
        }
    }

    /// Records an agent added at run time. Check [`may`] with
    /// [`Action::Add`] first.
    pub fn add(&mut self, name: impl Into<String>, member: Member) {
        self.members.insert(name.into(), member);
    }

    /// Forgets an agent. Its children keep their parent's name and so are
    /// below nobody but the user until re-parented.
    pub fn remove(&mut self, name: &str) {
        self.members.remove(name);
    }

    pub fn member(&self, name: &str) -> Option<&Member> {
        self.members.get(name)
    }

    /// Whether `agent` is strictly below `ancestor`.
    pub fn is_below(&self, agent: &str, ancestor: &str) -> bool {
        let mut current = agent;
        // The walk is bounded by the member count, so a cycle (refused by
        // team validation, but possible through `add`) cannot hang it.
        for _ in 0..=self.members.len() {
            match self.members.get(current).and_then(|m| m.parent.as_deref()) {
                Some(parent) if parent == ancestor => return true,
                Some(parent) => current = parent,
                None => return false,
            }
        }
        false
    }
}

/// Decides whether `scope` may perform `action`.
pub fn may(scope: &Scope, action: &Action, topology: &Topology) -> Result<(), Refusal> {
    // *(step 6, mods)* A mod's permissions first: one without them learns
    // nothing, not even whether a name exists.
    if let Scope::Mod(grant) = scope {
        match action.permission() {
            Some(needs) if grant.permissions.contains(&needs) => {}
            needs => {
                return Err(Refusal::NotPermitted {
                    caller: grant.id.clone(),
                    what: action.what(),
                    needs,
                    holds: grant.holds(),
                });
            }
        }
    }
    let target = match action {
        Action::Add { parent: agent }
        | Action::Remove { agent }
        | Action::Message { agent }
        | Action::ReadReports { agent }
        | Action::ReadState { agent }
        | Action::Stop { agent }
        | Action::Start { agent }
        | Action::Peek { agent } => Some(agent.as_str()),
        Action::Report
        | Action::ReadInbox
        | Action::WriteBoard
        | Action::SendOn { .. }
        | Action::Workflow { .. }
        | Action::Operate { .. }
        | Action::Read { .. } => None,
    };
    if let Some(agent) = target
        && topology.member(agent).is_none()
    {
        return Err(Refusal::UnknownAgent {
            agent: agent.to_owned(),
        });
    }
    if let Action::SendOn { channel } = action
        && !topology.channels.contains(channel)
    {
        return Err(Refusal::UnknownChannel {
            channel: channel.clone(),
        });
    }
    let caller = match scope {
        // A mod's permission was checked above; the hierarchy is the
        // agents' rule, not its.
        Scope::User | Scope::Mod(_) => return Ok(()),
        Scope::Agent(caller) => caller,
    };
    let Some(member) = topology.member(caller) else {
        return Err(Refusal::UnknownCaller {
            caller: caller.clone(),
        });
    };
    match action {
        Action::Report | Action::ReadInbox | Action::WriteBoard | Action::Read { .. } => Ok(()),
        Action::Operate { what } => Err(Refusal::UserOnly {
            caller: caller.clone(),
            what: what.clone(),
        }),
        Action::SendOn { channel } => {
            if member.can_send.contains(channel) {
                Ok(())
            } else {
                Err(Refusal::NotInCanSend {
                    caller: caller.clone(),
                    channel: channel.clone(),
                })
            }
        }
        Action::Workflow { .. } => {
            if member.privileged {
                Ok(())
            } else {
                Err(Refusal::NotPrivileged {
                    caller: caller.clone(),
                })
            }
        }
        Action::Add { parent } => {
            if !member.privileged {
                return Err(Refusal::NotPrivileged {
                    caller: caller.clone(),
                });
            }
            // The new agent lands below `parent`; that is below the caller
            // when `parent` is the caller or below it.
            if parent == caller || topology.is_below(parent, caller) {
                Ok(())
            } else {
                Err(Refusal::NotBelow {
                    caller: caller.clone(),
                    agent: parent.clone(),
                })
            }
        }
        Action::Remove { agent }
        | Action::Message { agent }
        | Action::ReadReports { agent }
        | Action::ReadState { agent }
        | Action::Stop { agent }
        | Action::Start { agent }
        | Action::Peek { agent } => {
            if !member.privileged {
                return Err(Refusal::NotPrivileged {
                    caller: caller.clone(),
                });
            }
            if topology.is_below(agent, caller) {
                Ok(())
            } else {
                Err(Refusal::NotBelow {
                    caller: caller.clone(),
                    agent: agent.clone(),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// lead (root) ─┬─ dev (privileged) ── helper
    ///              └─ reviewer (not privileged)
    fn topology() -> Topology {
        let text = r#"
[workspace]
root = "lead"

[[agent]]
name = "lead"
run = ["x"]

[[agent]]
name = "dev"
run = ["x"]
privileged = true
can_send = ["review"]

[[agent]]
name = "helper"
run = ["x"]
parent = "dev"

[[agent]]
name = "reviewer"
run = ["x"]
listen = ["review"]

[[channel]]
name = "review"
"#;
        let temp = tempfile::tempdir().unwrap();
        let team = Team::parse(text, &temp.path().join("t.toml"), temp.path())
            .unwrap()
            .team;
        Topology::from_team(&team)
    }

    fn agent(name: &str) -> Scope {
        Scope::Agent(name.to_owned())
    }

    fn on(agent: &str) -> [Action; 7] {
        let agent = agent.to_owned();
        [
            Action::Start {
                agent: agent.clone(),
            },
            Action::Peek {
                agent: agent.clone(),
            },
            Action::Remove {
                agent: agent.clone(),
            },
            Action::Message {
                agent: agent.clone(),
            },
            Action::ReadReports {
                agent: agent.clone(),
            },
            Action::ReadState {
                agent: agent.clone(),
            },
            Action::Stop { agent },
        ]
    }

    #[test]
    fn the_user_may_do_anything_to_anything_that_exists() {
        let topology = topology();
        for target in ["lead", "dev", "helper", "reviewer"] {
            for action in on(target) {
                assert_eq!(may(&Scope::User, &action, &topology), Ok(()), "{action:?}");
            }
        }
        assert!(
            may(
                &Scope::User,
                &Action::Add {
                    parent: "helper".into()
                },
                &topology
            )
            .is_ok()
        );
        assert_eq!(
            may(
                &Scope::User,
                &Action::Stop {
                    agent: "ghost".into()
                },
                &topology
            ),
            Err(Refusal::UnknownAgent {
                agent: "ghost".into()
            })
        );
    }

    #[test]
    fn the_root_acts_on_everything_below_it_but_not_on_itself() {
        let topology = topology();
        for target in ["dev", "helper", "reviewer"] {
            for action in on(target) {
                assert_eq!(
                    may(&agent("lead"), &action, &topology),
                    Ok(()),
                    "{action:?}"
                );
            }
        }
        for action in on("lead") {
            assert!(matches!(
                may(&agent("lead"), &action, &topology),
                Err(Refusal::NotBelow { .. })
            ));
        }
        assert!(
            may(
                &agent("lead"),
                &Action::Add {
                    parent: "lead".into()
                },
                &topology
            )
            .is_ok()
        );
        assert!(
            may(
                &agent("lead"),
                &Action::Add {
                    parent: "helper".into()
                },
                &topology
            )
            .is_ok()
        );
    }

    #[test]
    fn a_privileged_mid_level_agent_manages_only_its_own_subtree() {
        let topology = topology();
        for action in on("helper") {
            assert_eq!(may(&agent("dev"), &action, &topology), Ok(()), "{action:?}");
        }
        assert!(
            may(
                &agent("dev"),
                &Action::Add {
                    parent: "dev".into()
                },
                &topology
            )
            .is_ok()
        );
        // Sibling.
        for action in on("reviewer") {
            assert_eq!(
                may(&agent("dev"), &action, &topology),
                Err(Refusal::NotBelow {
                    caller: "dev".into(),
                    agent: "reviewer".into()
                })
            );
        }
        // Upward.
        for action in on("lead") {
            assert!(matches!(
                may(&agent("dev"), &action, &topology),
                Err(Refusal::NotBelow { .. })
            ));
        }
        assert!(matches!(
            may(
                &agent("dev"),
                &Action::Add {
                    parent: "reviewer".into()
                },
                &topology
            ),
            Err(Refusal::NotBelow { .. })
        ));
    }

    #[test]
    fn an_unprivileged_agent_may_only_do_the_basics() {
        let topology = topology();
        for basic in [Action::Report, Action::ReadInbox, Action::WriteBoard] {
            assert_eq!(may(&agent("helper"), &basic, &topology), Ok(()));
        }
        for target in ["lead", "dev", "reviewer"] {
            for action in on(target) {
                assert_eq!(
                    may(&agent("helper"), &action, &topology),
                    Err(Refusal::NotPrivileged {
                        caller: "helper".into()
                    }),
                    "{action:?}"
                );
            }
        }
        assert!(matches!(
            may(
                &agent("reviewer"),
                &Action::Add {
                    parent: "reviewer".into()
                },
                &topology
            ),
            Err(Refusal::NotPrivileged { .. })
        ));
    }

    #[test]
    fn sending_on_a_channel_follows_can_send() {
        let topology = topology();
        let review = Action::SendOn {
            channel: "review".into(),
        };
        assert_eq!(may(&agent("dev"), &review, &topology), Ok(()));
        assert!(matches!(
            may(&agent("reviewer"), &review, &topology),
            Err(Refusal::NotInCanSend { .. })
        ));
        assert_eq!(
            may(
                &agent("dev"),
                &Action::SendOn {
                    channel: "ghost".into()
                },
                &topology
            ),
            Err(Refusal::UnknownChannel {
                channel: "ghost".into()
            })
        );
        assert_eq!(
            may(&agent("intruder"), &Action::Report, &topology),
            Err(Refusal::UnknownCaller {
                caller: "intruder".into()
            })
        );
    }

    #[test]
    fn agents_added_at_run_time_join_the_hierarchy() {
        let mut topology = topology();
        topology.add(
            "temp",
            Member {
                parent: Some("helper".into()),
                privileged: false,
                can_send: Vec::new(),
            },
        );
        assert!(topology.is_below("temp", "dev"));
        assert!(topology.is_below("temp", "lead"));
        assert!(!topology.is_below("temp", "reviewer"));
        assert!(
            may(
                &agent("dev"),
                &Action::Stop {
                    agent: "temp".into()
                },
                &topology
            )
            .is_ok()
        );
        topology.remove("temp");
        assert!(matches!(
            may(
                &agent("dev"),
                &Action::Stop {
                    agent: "temp".into()
                },
                &topology
            ),
            Err(Refusal::UnknownAgent { .. })
        ));
    }

    #[test]
    fn runs_are_started_by_the_user_and_privileged_agents() {
        let topology = topology();
        let run = Action::Workflow {
            what: "starting a run".into(),
        };
        assert_eq!(may(&Scope::User, &run, &topology), Ok(()));
        assert_eq!(may(&agent("lead"), &run, &topology), Ok(()));
        assert_eq!(may(&agent("dev"), &run, &topology), Ok(()));
        assert_eq!(
            may(&agent("helper"), &run, &topology),
            Err(Refusal::NotPrivileged {
                caller: "helper".into()
            })
        );
    }

    #[test]
    fn operating_the_team_is_for_the_user_alone() {
        let topology = topology();
        let operate = Action::Operate {
            what: "stopping the team".into(),
        };
        assert_eq!(may(&Scope::User, &operate, &topology), Ok(()));
        // Not even the root may: privilege is over agents, not over the team.
        for caller in ["lead", "dev", "helper"] {
            assert_eq!(
                may(&agent(caller), &operate, &topology),
                Err(Refusal::UserOnly {
                    caller: caller.into(),
                    what: "stopping the team".into()
                })
            );
        }
    }

    /// *(step 6, mods)* Every action, by every permission set: a mod may do
    /// exactly what its permissions allow, never what is the user's or an
    /// agent's alone, and the hierarchy does not apply to it.
    #[test]
    fn a_mod_may_do_exactly_what_its_permissions_allow() {
        let topology = topology();
        let actions = || -> Vec<Action> {
            let mut all = vec![
                Action::Report,
                Action::ReadInbox,
                Action::WriteBoard,
                Action::SendOn {
                    channel: "review".into(),
                },
                Action::Add {
                    parent: "lead".into(),
                },
                Action::Workflow {
                    what: "starting a run".into(),
                },
                Action::Operate {
                    what: "stopping the team".into(),
                },
                Action::Read {
                    what: "listing the team".into(),
                },
            ];
            all.extend(on("helper"));
            all
        };
        let mut sets: Vec<Vec<Permission>> = vec![Vec::new()];
        sets.extend(Permission::ALL.map(|p| vec![p]));
        sets.push(Permission::ALL.to_vec());
        for set in sets {
            let scope = Scope::Mod(ModGrant {
                id: "probe".into(),
                permissions: set.clone(),
            });
            for action in actions() {
                let result = may(&scope, &action, &topology);
                let allowed = action.permission().is_some_and(|p| set.contains(&p));
                if allowed {
                    assert_eq!(result, Ok(()), "{set:?} {action:?}");
                } else {
                    let refusal = result.expect_err(&format!("{set:?} {action:?}"));
                    assert!(
                        matches!(refusal, Refusal::NotPermitted { .. }),
                        "{set:?} {action:?}: {refusal:?}"
                    );
                    assert_eq!(refusal.rule(), Some("permission"));
                    assert!(refusal.to_string().contains("permission rule"), "{refusal}");
                }
            }
        }
        // Never, whatever it holds: reporting (an agent's) and operating (the
        // user's).
        let all = Scope::Mod(ModGrant {
            id: "probe".into(),
            permissions: Permission::ALL.to_vec(),
        });
        for never in [
            Action::Report,
            Action::Operate {
                what: "attaching to a terminal".into(),
            },
        ] {
            let refusal = may(&all, &never, &topology).unwrap_err();
            assert!(refusal.to_string().contains("may never"), "{refusal}");
        }
        // Without the permission a name's existence is not revealed.
        let none = Scope::Mod(ModGrant {
            id: "probe".into(),
            permissions: Vec::new(),
        });
        assert!(matches!(
            may(
                &none,
                &Action::Stop {
                    agent: "ghost".into()
                },
                &topology
            ),
            Err(Refusal::NotPermitted { .. })
        ));
        // With it, a missing name is not-found, as for the user.
        assert!(matches!(
            may(
                &all,
                &Action::Stop {
                    agent: "ghost".into()
                },
                &topology
            ),
            Err(Refusal::UnknownAgent { .. })
        ));
        // `can_send` and the hierarchy are the agents' rules: a mod with
        // `send` posts on any channel and messages the root.
        assert_eq!(
            may(
                &all,
                &Action::Message {
                    agent: "lead".into()
                },
                &topology
            ),
            Ok(())
        );
    }

    #[test]
    fn every_refusal_names_its_rule() {
        let messages = [
            Refusal::NotBelow {
                caller: "a".into(),
                agent: "b".into(),
            }
            .to_string(),
            Refusal::NotPrivileged { caller: "a".into() }.to_string(),
            Refusal::NotInCanSend {
                caller: "a".into(),
                channel: "c".into(),
            }
            .to_string(),
        ];
        let messages = [
            messages[0].clone(),
            messages[1].clone(),
            messages[2].clone(),
            Refusal::UserOnly {
                caller: "a".into(),
                what: "typing raw input".into(),
            }
            .to_string(),
            Refusal::UnknownCredential.to_string(),
        ];
        for (refusal, rule) in [
            (
                Refusal::NotBelow {
                    caller: "a".into(),
                    agent: "b".into(),
                },
                "hierarchy",
            ),
            (Refusal::NotPrivileged { caller: "a".into() }, "privilege"),
            (Refusal::UnknownCredential, "credential"),
        ] {
            assert_eq!(refusal.rule(), Some(rule));
        }
        // Not finding something is not a refusal, and does not say so.
        let missing = Refusal::UnknownAgent { agent: "x".into() };
        assert_eq!(missing.rule(), None);
        assert!(!missing.to_string().contains("refused"), "{missing}");
        for message in &messages {
            assert!(!message.contains("  "), "a stray run of spaces: {message}");
        }
        for (message, rule) in messages.iter().zip([
            "hierarchy",
            "privilege",
            "can_send",
            "user-only",
            "credential",
        ]) {
            assert!(message.contains(&format!("{rule} rule")), "{message}");
        }
    }

    #[test]
    fn a_mod_names_only_its_own_workspace() {
        use super::{WorkspaceAim, workspace_rule};
        assert_eq!(
            workspace_rule("m", Some("ws-a"), WorkspaceAim::Nothing),
            Ok(())
        );
        assert_eq!(workspace_rule("m", Some("ws-a"), WorkspaceAim::Own), Ok(()));
        assert_eq!(
            workspace_rule("m", Some("ws-a"), WorkspaceAim::Named("ws-a")),
            Ok(())
        );
        let other = workspace_rule("m", Some("ws-a"), WorkspaceAim::Named("ws-b")).unwrap_err();
        assert_eq!(other.rule(), Some("workspace"));
        let text = other.to_string();
        assert!(
            text.contains("mod 'm'") && text.contains("ws-a") && text.contains("ws-b"),
            "{text}"
        );
        // The global context has no workspace at all.
        assert_eq!(workspace_rule("m", None, WorkspaceAim::Nothing), Ok(()));
        let global = workspace_rule("m", None, WorkspaceAim::Own).unwrap_err();
        assert_eq!(global.rule(), Some("workspace"));
        assert!(global.to_string().contains("global context"));
        let named = workspace_rule("m", None, WorkspaceAim::Named("ws-b")).unwrap_err();
        assert!(named.to_string().contains("ws-b"));
    }
}
