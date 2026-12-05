//! Messages, channels, reports and wires (design 6.2), and the read side:
//! `reports`, `wait`, `peek`.
//!
//! Everything here queues mail and returns; typing it is the delivery
//! rule's job ([`super::delivery`]), woken by the queueing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use pondlet_core::bus::{Event, Topic};
use pondlet_core::mail::{Mail, MailBook, MailStatus, Report, Via};
use pondlet_core::state::one_line;
use pondlet_core::team::{Start, WireTarget};
use pondlet_core::{
    APP, Action, AgentState, Observation, Refusal, RunOutcome, RunRecord, Source, env_var, may,
    now_ms,
};

use super::{Caller, Daemon, ErrorBody, Key, Ws, code, invalid, lock, refusal_error, runs};
use crate::protocol::{
    PeekData, Recipient, ReportData, ReportView, ReportsData, SendData, WaitData,
};

/// The most a `wait` may block.
pub const MAX_WAIT: Duration = Duration::from_secs(24 * 3600);

/// A report as the protocol shows it.
pub(super) fn report_view(book: &MailBook, report: &Report) -> ReportView {
    ReportView {
        id: report.id,
        from: report.from.clone(),
        to: report.to.clone(),
        text: report.text.clone(),
        blocked: report.blocked,
        at_ms: report.at_ms,
        status: book.report_status(report),
        run: report.run.clone(),
    }
}

/// A new message, before the book gives it an id.
fn mail(to: &str, from: &str, via: Via, text: &str) -> Mail {
    Mail {
        id: 0,
        to: to.to_owned(),
        from: from.to_owned(),
        via,
        text: text.to_owned(),
        at_ms: now_ms(),
        status: MailStatus::Undelivered,
        status_at_ms: None,
        note: None,
        run: None,
    }
}

/// The prefix of a refusal by the waiting-mail rule (`mail::MAX_WAITING`).
const FULL: &str = "refused by the waiting-mail rule: ";

fn io_error(error: &std::io::Error) -> ErrorBody {
    if pondlet_core::mail::is_full(error) {
        return full_error(&error.to_string());
    }
    ErrorBody::new(code::IO, format!("cannot write the mail file: {error}"))
}

/// Too much mail waits for the recipient: the sender is refused, and told
/// what to do; nothing is queued.
fn full_error(why: &str) -> ErrorBody {
    ErrorBody::new(code::REFUSED, format!("{FULL}{why}"))
}

/// Queues `mail` in the workspace, tagged with the run going (if any), and
/// says so in the run's log.
pub(super) fn queue(ws: &mut Ws, mut mail: Mail) -> Result<u64, ErrorBody> {
    if let Some(run) = &ws.run {
        mail.run = Some(run.id.clone());
    }
    let to = mail.to.clone();
    let from = mail.from.clone();
    let text = mail.text.clone();
    let id = ws.mail.queue(mail).map_err(|error| io_error(&error))?;
    if let Some(run) = ws.run.as_mut() {
        runs::record(
            run,
            &RunRecord::Posted {
                at_ms: now_ms(),
                to,
                from: Some(from),
                text,
            },
        );
    }
    Ok(id)
}

/// The agents that listen on `channel`, but not `sender`.
pub(super) fn listeners(ws: &Ws, channel: &str, sender: &str) -> Vec<String> {
    ws.agents
        .iter()
        .filter(|(name, rt)| *name != sender && rt.spec.listen.iter().any(|c| c == channel))
        .map(|(name, _)| name.clone())
        .collect()
}

/// What posting on a channel did.
pub(super) struct Posted {
    pub recipients: Vec<Recipient>,
    pub finished_run: Option<String>,
}

impl Daemon {
    /// A refusal by the waiting-mail rule is written to the daemon's log,
    /// as every refusal is, with who asked; any other error passes as it is.
    fn log_full(&self, workspace: &str, caller: &Caller, error: ErrorBody) -> ErrorBody {
        if error.message.starts_with(FULL) {
            self.log(&format!(
                "{workspace}: {} was {}",
                caller.name(),
                error.message
            ));
        }
        error
    }

    /// `send`: to an agent's inbox, or to every listener of a channel.
    pub(super) fn send(
        self: &Arc<Self>,
        caller: &Caller,
        workspace: &str,
        agent: &str,
        text: &str,
    ) -> Result<SendData, ErrorBody> {
        if text.trim().is_empty() {
            return Err(invalid("the message is empty"));
        }
        if let Some(channel) = agent.strip_prefix('#') {
            return self.send_channel(caller, workspace, channel, text);
        }
        self.check(
            caller,
            &Action::Message {
                agent: agent.to_owned(),
            },
            Some(workspace),
        )?;
        let resumed;
        let id = {
            let mut registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get_mut(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            let Some(rt) = ws.agents.get(agent) else {
                return Err(refusal_error(&Refusal::UnknownAgent {
                    agent: agent.to_owned(),
                }));
            };
            if matches!(rt.spec.start, Start::Conductor { .. }) {
                // *(polish)* The person talks to the top agent: during a
                // run, their message is the brain's next trigger.
                let run = super::conductor::accept_human(ws, agent, caller, text)?;
                drop(registry);
                self.log(&format!(
                    "{workspace}/{agent}: a message from {} for the conductor's brain ({run})",
                    caller.name()
                ));
                self.bus
                    .publish(Event::for_workspace(Topic::Runs, workspace.to_owned()));
                self.consult_next(workspace);
                return Ok(SendData {
                    agent: agent.to_owned(),
                    id: 0,
                    status: "for-conductor".to_owned(),
                    recipients: Vec::new(),
                    finished_run: None,
                    finish_of: Vec::new(),
                });
            }
            let id = queue(ws, mail(agent, &caller.name(), Via::Direct, text))
                .map_err(|error| self.log_full(workspace, caller, error))?;
            // The user's message resumes a run that waits on them; it, or
            // the top agent's while a held run waits on it, goes on with a
            // run the loop guard held (wp23).
            resumed = runs::resume_by(ws, caller);
            id
        };
        self.log(&format!(
            "{workspace}/{agent}: message {id} from {} queued",
            caller.name()
        ));
        self.publish_agents();
        if resumed {
            self.bus
                .publish(Event::for_workspace(Topic::Runs, workspace.to_owned()));
            self.kick_waiting(workspace);
        }
        self.kick(&(workspace.to_owned(), agent.to_owned()));
        Ok(SendData {
            agent: agent.to_owned(),
            id,
            status: MailStatus::Undelivered.as_str().to_owned(),
            recipients: Vec::new(),
            finished_run: None,
            finish_of: Vec::new(),
        })
    }

    fn send_channel(
        self: &Arc<Self>,
        caller: &Caller,
        workspace: &str,
        channel: &str,
        text: &str,
    ) -> Result<SendData, ErrorBody> {
        self.check(
            caller,
            &Action::SendOn {
                channel: channel.to_owned(),
            },
            Some(workspace),
        )?;
        let resumed;
        let posted = {
            let mut registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get_mut(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            let finish_of: Vec<String> = ws
                .team
                .workflows
                .iter()
                .filter(|workflow| workflow.finish == channel)
                .map(|workflow| workflow.name.clone())
                .collect();
            let posted = self
                .post(ws, &caller.name(), channel, text)
                .map_err(|error| self.log_full(workspace, caller, error))?;
            resumed = runs::resume_by(ws, caller);
            (posted, finish_of)
        };
        let (posted, finish_of) = posted;
        self.log(&format!(
            "{workspace}: #{channel} from {} to {} listener(s){}",
            caller.name(),
            posted.recipients.len(),
            posted
                .finished_run
                .as_ref()
                .map(|run| format!("; {run} finished"))
                .unwrap_or_default()
        ));
        self.publish_agents();
        if resumed {
            self.bus
                .publish(Event::for_workspace(Topic::Runs, workspace.to_owned()));
            self.kick_waiting(workspace);
        }
        for recipient in &posted.recipients {
            self.kick(&(workspace.to_owned(), recipient.agent.clone()));
        }
        Ok(SendData {
            agent: format!("#{channel}"),
            id: posted.recipients.first().map_or(0, |r| r.id),
            status: MailStatus::Undelivered.as_str().to_owned(),
            recipients: posted.recipients,
            finished_run: posted.finished_run,
            finish_of,
        })
    }

    /// Posts on a channel under the registry lock: every listener but the
    /// sender gets it; reaching the run's `finish` finishes the run first.
    /// The caller kicks the recipients once the lock is let go.
    pub(super) fn post(
        &self,
        ws: &mut Ws,
        from: &str,
        channel: &str,
        text: &str,
    ) -> Result<Posted, ErrorBody> {
        // Every listener gets it, or none does (the waiting-mail rule).
        let listening = listeners(ws, channel, from);
        for listener in &listening {
            ws.mail
                .room_for(listener, text.len())
                .map_err(|why| full_error(&why))?;
        }
        let mut finished_run = None;
        if let Some(run) = ws.run.as_mut() {
            runs::record(
                run,
                &RunRecord::Posted {
                    at_ms: now_ms(),
                    to: format!("#{channel}"),
                    from: Some(from.to_owned()),
                    text: text.to_owned(),
                },
            );
            if run.workflow.finish == channel {
                finished_run = Some(run.id.clone());
                self.end_run(
                    ws,
                    RunOutcome::Finished,
                    format!("{from} posted on #{channel}: {}", one_line(text, 200)),
                );
            }
        }
        let mut recipients = Vec::new();
        for listener in listening {
            let message = mail(
                &listener,
                from,
                Via::Channel {
                    channel: channel.to_owned(),
                },
                text,
            );
            // Posted once for the channel above, not again per listener.
            let id = match &ws.run {
                Some(run) => {
                    let mut message = message;
                    message.run = Some(run.id.clone());
                    ws.mail.queue(message).map_err(|error| io_error(&error))?
                }
                None => ws.mail.queue(message).map_err(|error| io_error(&error))?,
            };
            recipients.push(Recipient {
                agent: listener,
                id,
            });
        }
        Ok(posted_with(recipients, finished_run))
    }

    /// `report`: the way up. To the parent's inbox as `[report from X]`
    /// (the user's, when there is no parent), through the agent's wires,
    /// and the agent is `done` (or `blocked`) with source `report`.
    pub(super) fn report(
        self: &Arc<Self>,
        caller: &Caller,
        text: &str,
        blocked: bool,
    ) -> Result<ReportData, ErrorBody> {
        let Caller::Agent { workspace, agent } = caller else {
            return Err(invalid(
                "`report` is what an agent runs; it names the agent by its credential",
            )
            .hint(format!(
                "{APP} sets {} in each agent's environment when it starts it",
                env_var("TOKEN")
            ))
            .next(format!("{APP} board append \"<your note>\"")));
        };
        if text.trim().is_empty() {
            return Err(invalid("the report is empty"));
        }
        self.check(caller, &Action::Report, Some(workspace))?;
        let state = if blocked {
            AgentState::Blocked
        } else {
            AgentState::Done
        };
        let (to, kicks, consult) = {
            let mut registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get_mut(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            // A report in the turn the agent spends on its briefing answers
            // the briefing, not a task: it confirms the briefing and goes
            // nowhere - no report is recorded (so no `wait` returns for it),
            // no wire fires, no brain is asked, its state is left to its
            // turn's own end (design 6.2).
            if ws
                .agents
                .get(agent)
                .is_some_and(super::AgentRt::in_briefing)
            {
                settle_submitted(ws, agent, "it reported after its briefing's Enter");
                drop(registry);
                self.log(&format!(
                    "{workspace}/{agent}: a report in its briefing turn, taken as the briefing's \
                     acknowledgement and not passed on: {}",
                    one_line(text, 200)
                ));
                self.changes.notify();
                self.publish_agents();
                return Ok(ReportData {
                    agent: agent.clone(),
                    to: APP.to_owned(),
                    state: self
                        .states
                        .cell(&super::state_key(workspace, agent))
                        .view()
                        .state,
                });
            }
            self.hand_up(ws, agent, text, blocked)
                .map_err(|error| self.log_full(workspace, caller, error))?
        };
        let observation = Observation::new(String::new(), state, Source::Report)
            .with_message(one_line(text, 200));
        self.apply(&(workspace.clone(), agent.clone()), observation);
        self.log(&format!(
            "{workspace}/{agent}: {} for {to}",
            if blocked { "blocked report" } else { "report" }
        ));
        self.changes.notify();
        self.bus
            .publish(Event::for_workspace(Topic::Reports, workspace.clone()));
        self.publish_agents();
        for key in kicks {
            self.kick(&key);
        }
        // *(step 5)* The report's trigger was queued under the lock, so the
        // stall check the state change above ran left it alone; the brain
        // sees the reporter as it now is.
        if consult {
            self.consult_next(workspace);
        }
        Ok(ReportData {
            agent: agent.clone(),
            to,
            state,
        })
    }

    /// The bookkeeping of a report, under the lock: the report, the
    /// message to the parent, the wires. Returns who it went to, the
    /// agents to kick, and - *(step 5)* - what to ask the conductor's
    /// brain, when the report is for it.
    fn hand_up(
        &self,
        ws: &mut Ws,
        agent: &str,
        text: &str,
        blocked: bool,
    ) -> Result<(String, Vec<Key>, bool), ErrorBody> {
        // A message whose Enter was pressed and that waits only for its
        // confirmation is not waiting any more: the agent took a turn after
        // it (a report is run in one). Settled here, under the same lock as
        // the rest of the report, so what the report triggers - the brain's
        // situation, say - never counts it as mail still to be typed.
        settle_submitted(ws, agent, "it reported after the Enter");
        let is_conductor = |ws: &Ws, name: &str| {
            ws.agents
                .get(name)
                .is_some_and(|rt| matches!(rt.spec.start, Start::Conductor { .. }))
        };
        let parent = ws.agents.get(agent).and_then(|rt| rt.spec.parent.clone());
        // *(step 5)* A report for the built-in top agent - its parent, or a
        // wire to it - has no prompt to be typed into. With a brain and a
        // run going (and not a cry for a human), the brain is asked; else
        // it goes to the user, as it did before the conductor ran.
        let conductor = parent
            .clone()
            .filter(|parent| is_conductor(ws, parent))
            .or_else(|| {
                ws.team
                    .wires
                    .iter()
                    .filter(|wire| wire.from == agent)
                    .find_map(|wire| match &wire.to {
                        WireTarget::Agent(name) if is_conductor(ws, name) => Some(name.clone()),
                        WireTarget::Root => {
                            ws.team.root.clone().filter(|root| is_conductor(ws, root))
                        }
                        WireTarget::Agent(_) => None,
                    })
            });
        let thinks = conductor.as_deref().is_some_and(|name| {
            !blocked && ws.run.is_some() && super::conductor::brain_of(ws, name).is_some()
        });
        // An agent whose hooks speak fires its wires at the end of its turn,
        // with the turn's final message (or this report's text); the report
        // itself only goes up. Whether the brain is asked is known only
        // then - when it is known whether a wire took the turn - so a report
        // for the conductor made in such a turn waits for its end
        // ([`Daemon::turn_ended`]). Outside a turn there is no end to wait
        // for, and it is decided now.
        let deferred = ws.agents.get(agent).is_some_and(|rt| rt.hooked);
        let in_turn = self
            .states
            .cell(&super::state_key(&ws.workspace.id, agent))
            .turn()
            .last
            .is_some_and(|turn| turn.state == AgentState::Working);
        let brain_at_turn_end = deferred && in_turn && thinks;
        let to = match (&parent, &conductor) {
            (_, Some(name)) if thinks => name.clone(),
            (Some(parent), _) if !is_conductor(ws, parent) => parent.clone(),
            _ => "user".to_owned(),
        };
        let wires: Vec<(String, String)> = ws
            .team
            .wires
            .iter()
            .filter(|wire| wire.from == agent)
            .filter_map(|wire| {
                let target = match &wire.to {
                    WireTarget::Agent(name) => Some(name.clone()),
                    WireTarget::Root => ws.team.root.clone(),
                }?;
                // The conductor is handed the report itself, below.
                if is_conductor(ws, &target) {
                    return None;
                }
                let mut body = String::new();
                if let Some(prompt) = &wire.prompt {
                    body.push_str(prompt.trim_end());
                }
                if wire.with_content {
                    if !body.is_empty() {
                        body.push_str("\n\n");
                    }
                    body.push_str(text);
                }
                if body.is_empty() {
                    body.push_str("(its turn ended)");
                }
                Some((target, body))
            })
            .collect();
        // Routed by a wire to an agent: the brain is not asked, and the
        // report's copy is the user's.
        let thinks = thinks && (wires.is_empty() || brain_at_turn_end);
        let to = if conductor.as_deref() == Some(to.as_str()) && !thinks {
            "user".to_owned()
        } else {
            to
        };
        let mut kicks = Vec::new();
        let mut carrier = None;
        for (target, body) in wires.iter().filter(|_| !deferred) {
            if !ws.agents.contains_key(target) {
                continue;
            }
            let id = queue(ws, mail(target, agent, Via::Wire, body))?;
            if *target == to {
                carrier = Some(id);
            }
            if let Some(run) = ws.run.as_mut() {
                runs::record(
                    run,
                    &RunRecord::WireFired {
                        at_ms: now_ms(),
                        from: agent.to_owned(),
                        to: target.clone(),
                    },
                );
            }
            kicks.push((ws.workspace.id.clone(), target.clone()));
        }
        // A wire to the parent already carries the report; one copy is
        // enough.
        let mail_id = match carrier {
            Some(id) => Some(id),
            None if to != "user" && !thinks => {
                let id = queue(ws, mail(&to, agent, Via::Report { blocked }, text))?;
                kicks.push((ws.workspace.id.clone(), to.clone()));
                Some(id)
            }
            None => None,
        };
        let run_id = ws.run.as_ref().map(|run| run.id.clone());
        ws.mail
            .report(Report {
                id: 0,
                from: agent.to_owned(),
                to: to.clone(),
                text: text.to_owned(),
                blocked,
                at_ms: now_ms(),
                mail: mail_id,
                run: run_id,
            })
            .map_err(|error| io_error(&error))?;
        if let Some(rt) = ws.agents.get_mut(agent) {
            rt.carried = !wires.is_empty() && !deferred;
            if deferred {
                rt.turn_report = Some((text.to_owned(), to.clone()));
                rt.brain_waits = brain_at_turn_end;
            }
        }
        if let Some(run) = ws.run.as_mut() {
            runs::record(
                run,
                &RunRecord::Reported {
                    at_ms: now_ms(),
                    agent: agent.to_owned(),
                    text: text.to_owned(),
                },
            );
            if to == "user" && wires.is_empty() {
                run.waiting_on_you = true;
                run.question = Some(runs::to_user_question(agent, text));
                runs::record(
                    run,
                    &RunRecord::ToUser {
                        at_ms: now_ms(),
                        agent: agent.to_owned(),
                        text: text.to_owned(),
                    },
                );
            }
        }
        // *(wp23)* The top agent a held run waits on reported instead of
        // stepping in: the run goes to the person.
        if ws
            .run
            .as_ref()
            .and_then(|run| run.hold.as_ref())
            .is_some_and(|hold| hold.on == runs::On::Top(agent.to_owned()))
        {
            self.top_gave_up(
                ws,
                &format!(
                    "{agent}, the top agent, reported instead of stepping in: {}",
                    one_line(text, 200)
                ),
            );
        }
        let consult = thinks && !brain_at_turn_end;
        if consult && let Some(run) = ws.run.as_mut() {
            run.brain
                .pending
                .push_back(super::conductor::Trigger::Report {
                    from: agent.to_owned(),
                    text: text.to_owned(),
                });
        }
        Ok((to, kicks, consult))
    }

    /// A hook or OSC 7501 said a new turn began: a report from before it
    /// (made while the agent was not in a turn) does not count for it.
    pub(super) fn turn_started(&self, key: &Key) {
        if let Some(rt) = lock(&self.registry)
            .workspaces
            .get_mut(&key.0)
            .and_then(|ws| ws.agents.get_mut(&key.1))
        {
            rt.carried = false;
            // What a turn carries starts afresh with the turn.
            rt.turn_report = None;
            rt.turn_final = None;
            rt.brain_waits = false;
        }
    }

    /// An authoritative source said the agent's turn ended (working → idle
    /// or done), or a hook that ends a turn spoke: what the turn submitted
    /// is settled, its wires fire, and - for an agent whose hooks speak -
    /// the brain is asked about the turn's report when no wire took it.
    /// Then the agents the wires reached are kicked.
    pub(super) fn end_turn(self: &Arc<Self>, key: &Key) {
        let ended = self.turn_ended(key);
        for target in ended.kicks {
            self.kick(&target);
        }
        if ended.consult {
            self.consult_next(&key.0);
        }
    }

    /// [`Daemon::end_turn`]'s bookkeeping, under the lock.
    ///
    /// An agent without hooks: a wire carries what the agent passed to
    /// `report`, which fired it at once; a turn that ended with no report
    /// has nothing to carry, so its wires do not fire, and that is said.
    ///
    /// An agent whose hooks speak: the end of the turn is when its wires
    /// fire ([`Daemon::fire_turn_wires`]). A report it made for the
    /// conductor in the turn is handed to the brain now, once, if no wire
    /// fired - so the brain is asked at most once per turn, and never about
    /// a turn a wire routed.
    fn turn_ended(&self, key: &Key) -> TurnEnd {
        let mut registry = lock(&self.registry);
        let Some(ws) = registry.workspaces.get_mut(&key.0) else {
            return TurnEnd::default();
        };
        // A message whose Enter was pressed and that waits for its
        // confirmation was taken: the agent finished a turn after it.
        settle_submitted(ws, &key.1, "its turn ended after the Enter");
        let Some(rt) = ws.agents.get_mut(&key.1) else {
            return TurnEnd::default();
        };
        // The turn the agent spent on its briefing: nothing it said is
        // carried anywhere, and no wire is said to have skipped it - the
        // run's log does not know about briefings (design 6.2).
        let briefed = rt.in_briefing();
        rt.briefing_turn = None;
        if briefed {
            rt.turn_final = None;
            rt.turn_report = None;
            rt.brain_waits = false;
            rt.carried = false;
            self.log(&format!(
                "{}/{}: its briefing turn ended; nothing carried",
                key.0, key.1
            ));
            return TurnEnd::default();
        }
        if rt.hooked {
            let carried = (rt.turn_final.take(), rt.turn_report.take());
            let brain_waits = std::mem::take(&mut rt.brain_waits);
            // A report made before its hooks were first heard from fired
            // the wires already, this turn: once is enough.
            if std::mem::take(&mut rt.carried) {
                return TurnEnd::default();
            }
            let report = carried.1.clone().filter(|_| brain_waits);
            let kicks = self.fire_turn_wires(ws, &key.1, carried);
            let consult = self.brain_after_turn(ws, &key.1, report, !kicks.is_empty());
            return TurnEnd { kicks, consult };
        }
        if std::mem::take(&mut rt.carried) {
            return TurnEnd::default();
        }
        let wires: Vec<String> = ws
            .team
            .wires
            .iter()
            .filter(|wire| wire.from == key.1)
            .map(|wire| wire.to.to_string())
            .collect();
        for to in wires {
            let reason = "its turn ended with nothing to carry (no report this turn)".to_owned();
            self.log(&format!(
                "{}/{}: wire to {to} did not fire: {reason}",
                key.0, key.1
            ));
            if let Some(run) = ws.run.as_mut() {
                runs::record(
                    run,
                    &RunRecord::WireSkipped {
                        at_ms: now_ms(),
                        from: key.1.clone(),
                        to,
                        reason,
                    },
                );
            }
        }
        TurnEnd::default()
    }

    /// A hooked agent's turn ended, and `report` - made in the turn, for
    /// the conductor - waited for it: the brain is handed it unless a wire
    /// took the turn (or the run or the brain is gone meanwhile). Answers
    /// whether to ask it.
    fn brain_after_turn(
        &self,
        ws: &mut Ws,
        agent: &str,
        report: Option<(String, String)>,
        routed: bool,
    ) -> bool {
        let Some((text, to)) = report else {
            return false;
        };
        let for_brain = ws.run.is_some()
            && ws
                .agents
                .get(&to)
                .is_some_and(|rt| matches!(rt.spec.start, Start::Conductor { .. }))
            && super::conductor::brain_of(ws, &to).is_some();
        if !for_brain {
            return false;
        }
        if routed {
            self.log(&format!(
                "{}/{agent}: a wire took its turn; the brain is not asked about its report",
                ws.workspace.id
            ));
            return false;
        }
        if let Some(run) = ws.run.as_mut() {
            run.brain
                .pending
                .push_back(super::conductor::Trigger::Report {
                    from: agent.to_owned(),
                    text,
                });
        }
        true
    }

    /// Whether `caller` may read the reports of `agent`: its own, those
    /// handed to it, and (privileged) those of agents below it.
    fn may_read_report(&self, caller: &Caller, ws: &Ws, report: &Report) -> bool {
        match caller {
            // A mod reads only with `read`, checked before this.
            Caller::User | Caller::Mod { .. } => true,
            Caller::Agent { agent, .. } => {
                report.from == *agent
                    || report.to == *agent
                    || may(
                        &caller.scope(),
                        &Action::ReadReports {
                            agent: report.from.clone(),
                        },
                        &ws.topology,
                    )
                    .is_ok()
            }
        }
    }

    pub(super) fn reports(
        &self,
        caller: &Caller,
        workspace: &str,
        agent: Option<&str>,
    ) -> Result<ReportsData, ErrorBody> {
        if let Some(agent) = agent {
            let own = matches!(caller, Caller::Agent { agent: me, .. } if me == agent);
            if !own {
                self.check(
                    caller,
                    &Action::ReadReports {
                        agent: agent.to_owned(),
                    },
                    Some(workspace),
                )?;
            }
        }
        let registry = lock(&self.registry);
        let ws = registry
            .workspaces
            .get(workspace)
            .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
        let reports = ws
            .mail
            .reports()
            .iter()
            .filter(|report| agent.is_none_or(|agent| report.from == agent))
            .filter(|report| self.may_read_report(caller, ws, report))
            .map(|report| report_view(&ws.mail, report))
            .collect();
        Ok(ReportsData { reports })
    }

    /// `wait`: answers when a report the caller may read (from one of
    /// `agents`, if named) arrives after the request, or when `timeout_ms`
    /// passes. Woken by the report itself, never by a timer that looks.
    /// Reports handed to the waiting agent are marked `read`: it has them,
    /// so they are not typed into its prompt as well.
    pub(super) fn wait(
        &self,
        caller: &Caller,
        workspace: &str,
        agents: &[String],
        timeout_ms: u64,
    ) -> Result<WaitData, ErrorBody> {
        for agent in agents {
            let own = matches!(caller, Caller::Agent { agent: me, .. } if me == agent);
            if !own {
                self.check(
                    caller,
                    &Action::ReadReports {
                        agent: agent.clone(),
                    },
                    Some(workspace),
                )?;
            }
        }
        let started = Instant::now();
        let after = {
            let registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            ws.mail.reports().last().map_or(0, |report| report.id)
        };
        let deadline = started + Duration::from_millis(timeout_ms).min(MAX_WAIT);
        let mut found = Vec::new();
        self.changes.wait_until(deadline, || {
            if self.stopping.load(super::Ordering::SeqCst) {
                return true;
            }
            let mut registry = lock(&self.registry);
            let Some(ws) = registry.workspaces.get_mut(workspace) else {
                return true;
            };
            let fresh: Vec<Report> = ws
                .mail
                .reports()
                .iter()
                .filter(|report| report.id > after)
                .filter(|report| agents.is_empty() || agents.contains(&report.from))
                .filter(|report| self.may_read_report(caller, ws, report))
                .cloned()
                .collect();
            if fresh.is_empty() {
                return false;
            }
            let now = now_ms();
            for report in &fresh {
                if let (Caller::Agent { agent, .. }, Some(id)) = (caller, report.mail)
                    && report.to == *agent
                    && ws
                        .mail
                        .get(id)
                        .is_some_and(|mail| mail.status == MailStatus::Undelivered)
                {
                    let _ = ws.mail.set_status(
                        id,
                        MailStatus::Read,
                        now,
                        Some("handed over by `wait`".to_owned()),
                    );
                }
            }
            found = fresh
                .iter()
                .map(|report| report_view(&ws.mail, report))
                .collect();
            true
        });
        let waited_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(WaitData {
            timed_out: found.is_empty(),
            reports: found,
            waited_ms,
        })
    }

    /// `peek`: the agent's recent screen as plain text, interpreted from
    /// the terminal's replay ([`pondlet_term::screen`]). Not "seen".
    pub(super) fn peek(
        &self,
        caller: &Caller,
        workspace: &str,
        agent: &str,
        lines: Option<usize>,
    ) -> Result<PeekData, ErrorBody> {
        let own = matches!(caller, Caller::Agent { agent: me, .. } if me == agent);
        if !own {
            self.check(
                caller,
                &Action::Peek {
                    agent: agent.to_owned(),
                },
                Some(workspace),
            )?;
        }
        // *(step 5)* An agent that has ended still shows the screen it left,
        // as the backend kept it.
        let (bytes, size) = match self.running_terminal(workspace, agent) {
            Ok(terminal) => {
                let size = pondlet_core::Backend::list(&*self.backend)
                    .ok()
                    .and_then(|list| list.into_iter().find(|info| info.id == terminal))
                    .map_or_else(pondlet_core::Size::default, |info| info.size);
                let stream = pondlet_core::Backend::subscribe(&*self.backend, &terminal)
                    .map_err(|error| ErrorBody::new(code::NOT_RUNNING, error.to_string()))?;
                (stream.replay.clone(), size)
            }
            Err(error) if error.code == code::NOT_RUNNING => lock(&self.registry)
                .workspaces
                .get(workspace)
                .and_then(|ws| ws.agents.get(agent))
                .and_then(|rt| rt.last_terminal.as_ref())
                .and_then(|terminal| self.backend.final_output(terminal))
                .ok_or(error)?,
            Err(error) => return Err(error),
        };
        let mut screen = pondlet_term::screen::Screen::new(size.cols, size.rows);
        screen.feed(&bytes);
        let count = lines
            .unwrap_or(usize::from(size.rows))
            .clamp(1, pondlet_term::screen::MAX_SCROLLBACK);
        Ok(PeekData {
            agent: agent.to_owned(),
            cols: size.cols,
            rows: size.rows,
            lines: screen.lines(count),
        })
    }
}

/// What the end of a turn leaves to do once the lock is released.
#[derive(Debug, Default)]
struct TurnEnd {
    /// The agents the turn's wires queued mail for.
    kicks: Vec<Key>,
    /// The brain has a report to be asked about.
    consult: bool,
}

/// The messages `agent` was submitted - Enter pressed, confirmation not yet
/// seen - are delivered: it took a turn after them (it reported in one, or
/// a hook said one ended). The one settle for both, under the lock, so what
/// they trigger never counts the messages as still to be typed.
pub(super) fn settle_submitted(ws: &mut Ws, agent: &str, why: &str) {
    let submitted = ws
        .agents
        .get_mut(agent)
        .map(|rt| std::mem::take(&mut rt.submitted))
        .unwrap_or_default();
    let now = now_ms();
    for id in submitted {
        if ws
            .mail
            .get(id)
            .is_some_and(|mail| mail.status == MailStatus::Typing)
        {
            let _ = ws
                .mail
                .set_status(id, MailStatus::Delivered, now, Some(why.to_owned()));
        }
    }
}

fn posted_with(recipients: Vec<Recipient>, finished_run: Option<String>) -> Posted {
    Posted {
        recipients,
        finished_run,
    }
}
