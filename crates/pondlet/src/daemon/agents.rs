//! Agents at run time (design 6.3, KohakuTerrarium's `group_add_node`,
//! `group_remove_node`, `group_stop_node`, `group_start_node`): the user
//! may do each to any agent; a privileged agent only to agents below it
//! (6.1). Agents added at run time live until the workspace's next `up`
//! that finds them stopped; they are not written into the team file.

use std::sync::Arc;
use std::time::Instant;

use pondlet_core::mail::MailStatus;
use pondlet_core::scope::Member;
use pondlet_core::team::{AgentSpec, ROOT_WORD, Start, is_name};
use pondlet_core::{APP, Action, BackendEvent, Refusal, TerminalId, may, now_ms};

use super::{
    AgentRt, Caller, Daemon, ErrorBody, TERMINAL_GRACE, Ws, code, invalid, lock, refusal_error,
};
use crate::protocol::AgentData;

impl Daemon {
    fn agent_data(&self, workspace: &str, name: &str, done: &str) -> Result<AgentData, ErrorBody> {
        let view = self
            .workspace_view(&Caller::User, workspace, Some(name))
            .and_then(|view| view.agents.into_iter().next())
            .ok_or_else(|| {
                refusal_error(&Refusal::UnknownAgent {
                    agent: name.to_owned(),
                })
            })?;
        Ok(AgentData {
            agent: view,
            done: done.to_owned(),
        })
    }

    pub(super) fn agent_add(
        self: &Arc<Self>,
        caller: &Caller,
        workspace: &str,
        name: &str,
        like: Option<&str>,
        parent: Option<&str>,
        argv: Vec<String>,
    ) -> Result<AgentData, ErrorBody> {
        if !is_name(name) || name == ROOT_WORD {
            return Err(invalid(format!(
                "'{name}' is not a valid agent name; use 1-32 of a-z, 0-9, '_' and '-', \
                 starting with a letter or digit (and not 'root')"
            )));
        }
        let parent = match (parent, caller) {
            (Some(parent), _) => Some(parent.to_owned()),
            (None, Caller::Agent { agent, .. }) => Some(agent.clone()),
            (None, Caller::User | Caller::Mod { .. }) => lock(&self.registry)
                .workspaces
                .get(workspace)
                .and_then(|ws| ws.team.root.clone()),
        };
        if let Some(parent) = &parent {
            self.check(
                caller,
                &Action::Add {
                    parent: parent.clone(),
                },
                Some(workspace),
            )?;
        } else if *caller != Caller::User {
            return Err(invalid("name the new agent's parent"));
        }
        // Serialised with every other start and with `up` and `down`.
        let _life = self.lifecycle_for(workspace)?;
        let (spec, workspace_rec) = {
            let mut registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get_mut(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            if ws.agents.contains_key(name) {
                return Err(ErrorBody::new(
                    code::EXISTS,
                    format!("there is already an agent '{name}'"),
                )
                .next(format!("{APP} ls")));
            }
            let added = ws.agents.values().filter(|rt| rt.added).count();
            let cap = ws.team.max_agents as usize;
            if cap > 0 && added >= cap {
                return Err(ErrorBody::new(
                    code::INVALID,
                    format!("the team's max_agents ({cap}) are all added already"),
                )
                .hint("remove one first, or raise max_agents in the team file")
                .next(format!("{APP} agent rm <name>")));
            }
            let mut spec = match like {
                Some(like) => {
                    let spec = ws
                        .agents
                        .get(like)
                        .map(|rt| rt.spec.clone())
                        .ok_or_else(|| {
                            refusal_error(&Refusal::UnknownAgent {
                                agent: like.to_owned(),
                            })
                        })?;
                    self.copy_rule(caller, ws, like, &spec)?;
                    spec
                }
                None if !argv.is_empty() => AgentSpec {
                    name: String::new(),
                    start: Start::Run(Vec::new()),
                    role: None,
                    model: None,
                    cwd: std::path::PathBuf::new(),
                    parent: None,
                    privileged: false,
                    listen: Vec::new(),
                    can_send: Vec::new(),
                    deliver: pondlet_core::Deliver::Confirmed,
                    mcp: Vec::new(),
                    hooks: pondlet_core::team::Hooks::Auto,
                    brief: true,
                },
                None => {
                    return Err(invalid("say what to run: --like <agent>, or -- <argv...>")
                        .next(format!("{APP} agent add {name} --like <agent>")));
                }
            };
            if matches!(spec.start, Start::Conductor { .. }) && argv.is_empty() {
                return Err(invalid(
                    "the built-in top agent cannot be copied; give an argv after --",
                ));
            }
            spec.name = name.to_owned();
            spec.parent.clone_from(&parent);
            spec.privileged = false;
            if !argv.is_empty() {
                spec.start = Start::Run(argv);
            }
            // *(step 9)* A launcher's agent can be copied too, now that the
            // launchers are built.
            if !matches!(spec.start, Start::Run(_) | Start::Launcher { .. }) {
                return Err(invalid(
                    "only an agent with `run` or a launcher can be added",
                ));
            }
            ws.topology.add(
                name.to_owned(),
                Member {
                    parent: parent.clone(),
                    privileged: false,
                    can_send: spec.can_send.clone(),
                },
            );
            let mut rt = AgentRt::new(spec.clone());
            rt.added = true;
            ws.agents.insert(name.to_owned(), rt);
            (spec, ws.workspace.clone())
        };
        match self.start_agent(&workspace_rec, &spec) {
            Ok(running) => self.register(workspace, name, running),
            Err(reason) => {
                // Not started: it is not kept either.
                let mut registry = lock(&self.registry);
                if let Some(ws) = registry.workspaces.get_mut(workspace) {
                    ws.agents.remove(name);
                    ws.topology.remove(name);
                }
                return Err(ErrorBody::new(
                    code::FAILED,
                    format!("'{name}' did not start: {reason}"),
                ));
            }
        }
        self.log(&format!(
            "{workspace}/{name}: added by {} below {}",
            caller.name(),
            parent.as_deref().unwrap_or("nobody")
        ));
        self.publish_agents();
        self.agent_data(workspace, name, "added")
    }

    /// The **copy rule** for `agent add --like <agent>`: the user (and a mod,
    /// which acts as the user would) may copy any agent; an agent may copy
    /// only one it could act on itself - below it - and the copy may not
    /// carry a channel right (`can_send`, `listen`) the caller does not hold
    /// itself, or adding an agent would be a way to post on or read a
    /// channel it may not.
    fn copy_rule(
        &self,
        caller: &Caller,
        ws: &Ws,
        like: &str,
        spec: &AgentSpec,
    ) -> Result<(), ErrorBody> {
        let Caller::Agent { agent: me, .. } = caller else {
            return Ok(());
        };
        let refuse = |why: String| {
            self.log(&format!(
                "refused {}/{me} by the copy rule: adding an agent like '{like}': {why}",
                ws.workspace.id
            ));
            ErrorBody::new(code::REFUSED, format!("refused by the copy rule: {why}"))
                .hint(
                    "--like copies an agent below you, and only channel rights you hold \
                     yourself; or give the new agent's argv after --",
                )
                .next(format!("{APP} agent add <name> -- <argv...>"))
        };
        if may(
            &caller.scope(),
            &Action::Stop {
                agent: like.to_owned(),
            },
            &ws.topology,
        )
        .is_err()
        {
            return Err(refuse(format!(
                "'{like}' is not below '{me}', so '{me}' may not copy it"
            )));
        }
        let mine = ws.agents.get(me).map(|rt| &rt.spec);
        let holds = |list: fn(&AgentSpec) -> &Vec<String>, channel: &String| {
            mine.is_some_and(|mine| list(mine).contains(channel))
        };
        let gained: Vec<String> = spec
            .can_send
            .iter()
            .filter(|channel| !holds(|spec| &spec.can_send, channel))
            .map(|channel| format!("can_send #{channel}"))
            .chain(
                spec.listen
                    .iter()
                    .filter(|channel| !holds(|spec| &spec.listen, channel))
                    .map(|channel| format!("listen #{channel}")),
            )
            .collect();
        if !gained.is_empty() {
            return Err(refuse(format!(
                "a copy of '{like}' would have {}, which '{me}' does not",
                gained.join(", ")
            )));
        }
        Ok(())
    }

    /// Kills the agent's terminal and waits for it to be gone.
    fn stop_terminal(&self, terminal: &TerminalId) -> Result<(), ErrorBody> {
        let events = pondlet_core::Backend::events(&*self.backend)
            .map_err(|error| ErrorBody::new(code::FAILED, error.to_string()))?;
        if pondlet_core::Backend::kill(&*self.backend, terminal).is_err() {
            self.retire(terminal, None);
            return Ok(());
        }
        let deadline = Instant::now() + TERMINAL_GRACE;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(
                    ErrorBody::new(code::FAILED, "the terminal did not end in time")
                        .hint("its process may still be running")
                        .next(format!("{APP} ls")),
                );
            }
            match events.recv_timeout(left) {
                Ok(BackendEvent::Removed { id, exit, .. }) if id == *terminal => {
                    self.retire(&id, exit);
                    return Ok(());
                }
                Ok(_) => {}
                Err(_) => return Ok(()),
            }
        }
    }

    pub(super) fn agent_stop(
        &self,
        caller: &Caller,
        workspace: &str,
        name: &str,
    ) -> Result<AgentData, ErrorBody> {
        self.check(
            caller,
            &Action::Stop {
                agent: name.to_owned(),
            },
            Some(workspace),
        )?;
        let terminal = self.running_terminal(workspace, name)?;
        self.stop_terminal(&terminal)?;
        if let Some(rt) = lock(&self.registry)
            .workspaces
            .get_mut(workspace)
            .and_then(|ws| ws.agents.get_mut(name))
        {
            rt.note = Some(format!("stopped by {}", caller.name()));
        }
        self.log(&format!("{workspace}/{name}: stopped by {}", caller.name()));
        self.publish_agents();
        self.agent_data(workspace, name, "stopped")
    }

    pub(super) fn agent_start(
        self: &Arc<Self>,
        caller: &Caller,
        workspace: &str,
        name: &str,
    ) -> Result<AgentData, ErrorBody> {
        self.check(
            caller,
            &Action::Start {
                agent: name.to_owned(),
            },
            Some(workspace),
        )?;
        // Serialised with every other start and with `up` and `down`: the
        // check below and the registration after the start are one step, so
        // two starts at once never leave a second, unreachable process.
        let _life = self.lifecycle_for(workspace)?;
        let (spec, workspace_rec) = {
            let registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            let rt = ws.agents.get(name).ok_or_else(|| {
                refusal_error(&Refusal::UnknownAgent {
                    agent: name.to_owned(),
                })
            })?;
            if rt.run.is_some() {
                return Err(ErrorBody::new(
                    code::EXISTS,
                    format!("agent '{name}' is already running"),
                )
                .next(format!("{APP} status {name}")));
            }
            if matches!(rt.spec.start, Start::Conductor { .. }) {
                return Err(super::conductor::not_a_terminal(name, "started or stopped"));
            }
            (rt.spec.clone(), ws.workspace.clone())
        };
        let running = self.start_agent(&workspace_rec, &spec).map_err(|reason| {
            ErrorBody::new(code::FAILED, format!("'{name}' did not start: {reason}"))
        })?;
        self.register(workspace, name, running);
        self.log(&format!("{workspace}/{name}: started by {}", caller.name()));
        self.publish_agents();
        self.agent_data(workspace, name, "started")
    }

    pub(super) fn agent_rm(
        &self,
        caller: &Caller,
        workspace: &str,
        name: &str,
    ) -> Result<AgentData, ErrorBody> {
        self.check(
            caller,
            &Action::Remove {
                agent: name.to_owned(),
            },
            Some(workspace),
        )?;
        let (terminal, children) = {
            let registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            let children: Vec<String> = ws
                .agents
                .iter()
                .filter(|(_, rt)| rt.spec.parent.as_deref() == Some(name))
                .map(|(child, _)| child.clone())
                .collect();
            let terminal = ws
                .agents
                .get(name)
                .and_then(|rt| rt.run.as_ref())
                .map(|run| run.terminal.clone());
            (terminal, children)
        };
        if !children.is_empty() {
            return Err(invalid(format!(
                "'{name}' has agents below it ({}); remove them first",
                children.join(", ")
            )));
        }
        let mut data = self.agent_data(workspace, name, "removed")?;
        if let Some(terminal) = terminal {
            self.stop_terminal(&terminal)?;
            data.agent.running = false;
        }
        {
            let mut registry = lock(&self.registry);
            if let Some(ws) = registry.workspaces.get_mut(workspace) {
                ws.agents.remove(name);
                ws.topology.remove(name);
                let now = now_ms();
                let waiting: Vec<u64> = ws
                    .mail
                    .inbox(name)
                    .filter(|mail| mail.status == MailStatus::Undelivered)
                    .map(|mail| mail.id)
                    .collect();
                for id in waiting {
                    let _ = ws.mail.set_status(
                        id,
                        MailStatus::Cancelled,
                        now,
                        Some(format!("'{name}' was removed")),
                    );
                }
            }
        }
        self.states.remove(&super::state_key(workspace, name));
        self.log(&format!("{workspace}/{name}: removed by {}", caller.name()));
        self.publish_agents();
        Ok(data)
    }
}
