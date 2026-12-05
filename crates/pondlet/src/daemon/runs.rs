//! Workflow runs (design 6.4) with the deterministic half of the built-in
//! top agent (6.3): the task is posted at the workflow's `enter`, wires and
//! channels carry it, the run finishes when anything reaches `finish`;
//! `max_rounds` counts deliveries, `timeout` is wall-clock, and the same
//! text delivered to the same agent twice ends it as `out-of-rounds`.
//!
//! One run at a time per workspace: mail carries no run of its own on the
//! wire into an agent's prompt, so two runs through the same agents could
//! not be told apart. Every message queued while a run goes belongs to it;
//! when the run ends, its mail still waiting is cancelled, so the team goes
//! quiet instead of carrying on.
//!
//! The log is `<config>/workspaces/<id>/runs/<run>.jsonl` (records in
//! [`pondlet_core::run`]); a run's view after it ended is read back from it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use pondlet_core::event_log::JsonlFile;
use pondlet_core::mail::MailStatus;
use pondlet_core::run::{RunLimits, generate_run_id, is_run_id, run_log, run_log_path};
use pondlet_core::team::Workflow;
use pondlet_core::{Action, RunOutcome, RunRecord, now_ms};

use super::{Caller, Daemon, ErrorBody, Ws, code, invalid, lock};
use crate::protocol::{RunLogData, RunView};

/// The run going in a workspace.
pub(crate) struct RunRt {
    pub id: String,
    pub workflow: Workflow,
    pub task: String,
    pub by: String,
    pub started_at_ms: u64,
    pub limits: RunLimits,
    pub holder: Option<String>,
    pub waiting_on_you: bool,
    /// *(step 5)* What the run waits on the user for.
    pub question: Option<String>,
    /// *(step 5)* The conductor's brain failed twice; waits on the user.
    pub blocked: bool,
    /// *(step 5)* The conductor's bookkeeping for this run.
    pub brain: super::conductor::RunBrain,
    log: JsonlFile,
    /// Lines written to the log: what changed, as the conductor's stall
    /// check counts it.
    records: AtomicU64,
}

impl RunRt {
    /// The last `count` records of the log.
    pub fn records_tail(&self, count: usize) -> Vec<RunRecord> {
        let mut records: Vec<RunRecord> = self.log.read().unwrap_or_default();
        let skip = records.len().saturating_sub(count);
        records.split_off(skip)
    }

    /// How many records the log has had: grows with everything that
    /// happens in the run.
    pub fn activity(&self) -> u64 {
        self.records.load(Ordering::SeqCst)
    }
}

/// Appends one record to the run's log. A log that cannot be written is
/// not a reason to stop the team; it is said in the daemon's log instead
/// (by the caller's next look, `run log` shows the gap).
pub(super) fn record(run: &RunRt, record: &RunRecord) {
    run.records.fetch_add(1, Ordering::SeqCst);
    let _ = run.log.append(record);
}

/// *(step 5)* The user sent something while the run waited on them: it
/// goes on. *(step 7)* True when it was waiting (the caller publishes
/// `runs`, so a TUI or a page stops showing the wait).
pub(super) fn resume(run: &mut RunRt, by: &str) -> bool {
    let waited = run.waiting_on_you || run.blocked || run.question.is_some();
    run.waiting_on_you = false;
    run.blocked = false;
    run.question = None;
    if waited {
        record(
            run,
            &RunRecord::Resumed {
                at_ms: now_ms(),
                by: by.to_owned(),
            },
        );
    }
    waited
}

/// At the daemon's first `up` of a workspace: a run the previous daemon
/// left going ended when that daemon did. Returns the latest run's id.
pub(super) fn recover(daemon: &Daemon, workspace: &str) -> Option<String> {
    let dir = daemon
        .config_dir
        .join("workspaces")
        .join(workspace)
        .join("runs");
    let mut latest: Option<(u64, String)> = None;
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".jsonl") else {
            continue;
        };
        if !is_run_id(id) {
            continue;
        }
        let Ok(log) = run_log(&daemon.config_dir, workspace, id) else {
            continue;
        };
        let records: Vec<RunRecord> = log.read().unwrap_or_default();
        let started = records.iter().find_map(|record| match record {
            RunRecord::Started { at_ms, .. } => Some(*at_ms),
            _ => None,
        });
        let ended = records
            .iter()
            .any(|record| matches!(record, RunRecord::Ended { .. }));
        if !ended && started.is_some() {
            let _ = log.append(&RunRecord::Ended {
                at_ms: now_ms(),
                outcome: RunOutcome::Failed,
                reason: Some("the daemon stopped while it ran".to_owned()),
            });
            daemon.log(&format!(
                "{workspace}: {id} was cut short by the daemon stopping; marked failed"
            ));
        }
        if let Some(at) = started
            && latest.as_ref().is_none_or(|(best, _)| at >= *best)
        {
            latest = Some((at, id.to_owned()));
        }
    }
    latest.map(|(_, id)| id)
}

/// What a run waits on the user for when a report no wire routes went to
/// them.
pub(super) fn to_user_question(agent: &str, text: &str) -> String {
    format!(
        "{agent} reported, and no wire routes it: {}",
        pondlet_core::state::one_line(text, 300)
    )
}

/// A run's view from its log (an ended run, or for `run log`).
fn view_from_log(id: &str, records: &[RunRecord], workflow: Option<&Workflow>) -> RunView {
    let mut view = RunView {
        id: id.to_owned(),
        workflow: String::new(),
        task: String::new(),
        by: String::new(),
        state: "running".to_owned(),
        started_at_ms: 0,
        ended_at_ms: None,
        reason: None,
        rounds: 0,
        max_rounds: workflow.and_then(|w| w.max_rounds),
        time_left_ms: None,
        holder: None,
        waiting: Vec::new(),
        waiting_on_you: false,
        question: None,
        consulting: false,
        enter: workflow
            .map(|w| format!("#{}", w.enter))
            .unwrap_or_default(),
        finish: workflow
            .map(|w| format!("#{}", w.finish))
            .unwrap_or_default(),
    };
    for record in records {
        match record {
            RunRecord::Started {
                at_ms,
                workflow,
                task,
                by,
                ..
            } => {
                view.started_at_ms = *at_ms;
                view.workflow.clone_from(workflow);
                view.task.clone_from(task);
                view.by.clone_from(by);
            }
            RunRecord::Round { round, .. } => view.rounds = *round,
            RunRecord::Delivered { agent, .. } => view.holder = Some(agent.clone()),
            RunRecord::ToUser { agent, text, .. } => {
                view.waiting_on_you = true;
                view.question = Some(to_user_question(agent, text));
            }
            RunRecord::Asked {
                question, blocked, ..
            } => {
                view.waiting_on_you = true;
                view.question = Some(question.clone());
                if *blocked {
                    view.state = "blocked".to_owned();
                }
            }
            RunRecord::Resumed { .. } => {
                view.waiting_on_you = false;
                view.question = None;
                view.state = "running".to_owned();
            }
            RunRecord::Ended {
                at_ms,
                outcome,
                reason,
            } => {
                view.state = outcome.as_str().to_owned();
                view.ended_at_ms = Some(*at_ms);
                view.reason.clone_from(reason);
                view.waiting_on_you = false;
                view.question = None;
            }
            _ => {}
        }
    }
    view
}

impl Daemon {
    /// Ends the run going in `ws`: the last line of its log, its waiting
    /// mail cancelled. Called under the registry lock.
    pub(super) fn end_run(&self, ws: &mut Ws, outcome: RunOutcome, reason: String) {
        let Some(run) = ws.run.take() else {
            return;
        };
        // A brain still thinking about this run is ended with it.
        self.cancel_brain(&ws.workspace.id, &run.id);
        record(
            &run,
            &RunRecord::Ended {
                at_ms: now_ms(),
                outcome,
                reason: Some(reason.clone()),
            },
        );
        let now = now_ms();
        let waiting: Vec<u64> = ws
            .mail
            .all_mail()
            .filter(|mail| {
                mail.status == MailStatus::Undelivered && mail.run.as_deref() == Some(&run.id)
            })
            .map(|mail| mail.id)
            .collect();
        for id in &waiting {
            let _ = ws.mail.set_status(
                *id,
                MailStatus::Cancelled,
                now,
                Some(format!("{} ended ({outcome})", run.id)),
            );
        }
        ws.last_run = Some(run.id.clone());
        self.log(&format!(
            "{}: {} {outcome}: {reason}; {} waiting message(s) cancelled",
            ws.workspace.id,
            run.id,
            waiting.len()
        ));
        self.changes.notify();
        self.bus.publish(pondlet_core::bus::Event::for_workspace(
            pondlet_core::bus::Topic::Runs,
            ws.workspace.id.clone(),
        ));
    }

    /// The clock's part: runs whose timeout has passed.
    pub(super) fn runs_due(&self, now: u64) {
        let mut registry = lock(&self.registry);
        let mut ended = false;
        for ws in registry.workspaces.values_mut() {
            if ws.run.as_ref().is_some_and(|run| run.limits.timed_out(now)) {
                let timeout = ws
                    .run
                    .as_ref()
                    .and_then(|run| run.workflow.timeout)
                    .map_or_else(String::new, |t| format!(" of {} s", t.as_secs()));
                self.end_run(
                    ws,
                    RunOutcome::TimedOut,
                    format!("the workflow's timeout{timeout} passed"),
                );
                ended = true;
            } else if let Some(deadline) = ws.run.as_ref().and_then(|run| run.limits.deadline_ms) {
                // The clock keeps one deadline, the earliest; each tick asks
                // again for the ones still ahead.
                self.clock.wake_at(deadline);
            }
        }
        drop(registry);
        if ended {
            self.publish_agents();
        }
    }

    pub(super) fn live_view(&self, ws: &Ws, run: &RunRt) -> RunView {
        let now = now_ms();
        let mut waiting: Vec<String> = ws
            .mail
            .all_mail()
            .filter(|mail| mail.status.is_waiting() && mail.run.as_deref() == Some(&run.id))
            .map(|mail| mail.to.clone())
            .collect();
        waiting.sort_unstable();
        waiting.dedup();
        RunView {
            id: run.id.clone(),
            workflow: run.workflow.name.clone(),
            task: run.task.clone(),
            by: run.by.clone(),
            state: if run.blocked { "blocked" } else { "running" }.to_owned(),
            started_at_ms: run.started_at_ms,
            ended_at_ms: None,
            reason: None,
            rounds: run.limits.rounds,
            max_rounds: run.limits.max_rounds,
            time_left_ms: run
                .limits
                .deadline_ms
                .map(|deadline| deadline.saturating_sub(now)),
            holder: run.holder.clone(),
            waiting,
            waiting_on_you: run.waiting_on_you,
            enter: format!("#{}", run.workflow.enter),
            finish: format!("#{}", run.workflow.finish),
            question: run.question.clone(),
            consulting: run.brain.in_flight.is_some(),
        }
    }

    pub(super) fn run_start(
        self: &Arc<Self>,
        caller: &Caller,
        workspace: &str,
        workflow: &str,
        task: &str,
    ) -> Result<RunView, ErrorBody> {
        self.check(
            caller,
            &Action::Workflow {
                what: format!("starting a run of '{workflow}'"),
            },
            Some(workspace),
        )?;
        if task.trim().is_empty() {
            return Err(invalid("the task is empty"));
        }
        let (view, recipients) = {
            let mut registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get_mut(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            let Some(spec) = ws.team.workflow(workflow).cloned() else {
                let names: Vec<&str> = ws.team.workflows.iter().map(|w| w.name.as_str()).collect();
                return Err(ErrorBody::new(
                    code::NOT_FOUND,
                    format!("there is no workflow '{workflow}' in this team"),
                )
                .hint(if names.is_empty() {
                    "the team file has no [[workflow]]; send messages by hand meanwhile".to_owned()
                } else {
                    format!("the workflows are: {}", names.join(", "))
                })
                .next(format!("{} check", pondlet_core::APP)));
            };
            // Starting a run posts its task on the workflow's `enter`: an
            // agent or a mod needs the right to send there, decided as
            // `send --channel` would decide it (the can_send rule for an
            // agent, `send` for a mod). The user is unrestricted.
            if !matches!(caller, Caller::User) {
                let action = Action::SendOn {
                    channel: spec.enter.clone(),
                };
                let topology = ws.topology.clone();
                if let Err(refusal) = pondlet_core::may(&caller.scope(), &action, &topology) {
                    self.log_refusal(caller, &action, &refusal);
                    let error = super::refusal_error(&refusal);
                    return Err(ErrorBody {
                        message: format!(
                            "{} (starting a run of '{workflow}' posts its task on #{}, so it needs the right to send there)",
                            error.message, spec.enter
                        ),
                        ..error
                    });
                }
            }
            if let Some(run) = &ws.run {
                return Err(ErrorBody::new(
                    code::EXISTS,
                    format!("{} of '{}' is still going", run.id, run.workflow.name),
                )
                .hint("one run at a time per workspace; stop it, or wait for it to end")
                .next(format!("{} run stop {}", pondlet_core::APP, run.id)));
            }
            let id = generate_run_id();
            let log = JsonlFile::new(
                run_log_path(&self.config_dir, workspace, &id)
                    .map_err(|error| ErrorBody::new(code::IO, error.to_string()))?,
                u64::MAX,
            );
            let now = now_ms();
            let deadline = spec
                .timeout
                .map(|timeout| now + u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX / 2));
            let run = RunRt {
                id: id.clone(),
                workflow: spec.clone(),
                task: task.to_owned(),
                by: caller.name(),
                started_at_ms: now,
                limits: RunLimits::new(spec.max_rounds, deadline),
                holder: None,
                waiting_on_you: false,
                question: None,
                blocked: false,
                brain: super::conductor::RunBrain::default(),
                log,
                records: AtomicU64::new(0),
            };
            record(
                &run,
                &RunRecord::Started {
                    at_ms: now,
                    run: id.clone(),
                    workflow: spec.name.clone(),
                    task: task.to_owned(),
                    by: caller.name(),
                },
            );
            ws.run = Some(run);
            ws.last_run = Some(id.clone());
            if let Some(deadline) = deadline {
                self.clock.wake_at(deadline);
            }
            let posted = self.post(ws, &caller.name(), &spec.enter, task)?;
            let view = match &ws.run {
                Some(run) => self.live_view(ws, run),
                None => self.run_view(ws, &id)?,
            };
            (view, posted.recipients)
        };
        self.log(&format!(
            "{workspace}: {} of '{workflow}' started by {}; the task is at {} for {} listener(s)",
            view.id,
            caller.name(),
            view.enter,
            recipients.len()
        ));
        self.bus.publish(pondlet_core::bus::Event::for_workspace(
            pondlet_core::bus::Topic::Runs,
            workspace.to_owned(),
        ));
        self.publish_agents();
        for recipient in recipients {
            self.kick(&(workspace.to_owned(), recipient.agent));
        }
        // *(step 5)* A task nobody listens for is a stall from the start.
        self.stall_check(workspace);
        Ok(view)
    }

    /// A run's view: live if it is the one going, else from its log.
    fn run_view(&self, ws: &Ws, id: &str) -> Result<RunView, ErrorBody> {
        if let Some(run) = ws.run.as_ref().filter(|run| run.id == id) {
            return Ok(self.live_view(ws, run));
        }
        let records = self.run_records(&ws.workspace.id, id)?;
        let workflow = records.iter().find_map(|record| match record {
            RunRecord::Started { workflow, .. } => ws.team.workflow(workflow),
            _ => None,
        });
        Ok(view_from_log(id, &records, workflow))
    }

    fn run_records(&self, workspace: &str, id: &str) -> Result<Vec<RunRecord>, ErrorBody> {
        if !is_run_id(id) {
            return Err(invalid(format!(
                "'{id}' is not a run id (they look like run-7qk2m9xb)"
            )));
        }
        let log = run_log(&self.config_dir, workspace, id)
            .map_err(|error| ErrorBody::new(code::IO, error.to_string()))?;
        let records: Vec<RunRecord> = log
            .read()
            .map_err(|error| ErrorBody::new(code::IO, error.to_string()))?;
        if records.is_empty() {
            return Err(ErrorBody::new(
                code::NOT_FOUND,
                format!("there is no run '{id}' in this workspace"),
            )
            .next(format!("{} run status", pondlet_core::APP)));
        }
        Ok(records)
    }

    /// The run asked for, else the one going, else the latest.
    fn which_run(ws: &Ws, run: Option<&str>) -> Result<String, ErrorBody> {
        run.map(str::to_owned)
            .or_else(|| ws.run.as_ref().map(|run| run.id.clone()))
            .or_else(|| ws.last_run.clone())
            .ok_or_else(|| {
                ErrorBody::new(code::NOT_FOUND, "no run has been started in this workspace")
                    .hint("a run starts a workflow from the team file")
                    .next(format!("{} run <workflow> \"<task>\"", pondlet_core::APP))
            })
    }

    pub(super) fn run_status(
        &self,
        workspace: &str,
        run: Option<&str>,
    ) -> Result<RunView, ErrorBody> {
        let registry = lock(&self.registry);
        let ws = registry
            .workspaces
            .get(workspace)
            .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
        let id = Self::which_run(ws, run)?;
        self.run_view(ws, &id)
    }

    pub(super) fn run_stop(
        &self,
        caller: &Caller,
        workspace: &str,
        run: Option<&str>,
    ) -> Result<RunView, ErrorBody> {
        self.check(
            caller,
            &Action::Workflow {
                what: "stopping a run".to_owned(),
            },
            Some(workspace),
        )?;
        let view = {
            let mut registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get_mut(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            let id = Self::which_run(ws, run)?;
            if ws.run.as_ref().is_none_or(|going| going.id != id) {
                let view = self.run_view(ws, &id)?;
                return Err(ErrorBody::new(
                    code::NOT_RUNNING,
                    format!("{id} is not going; it ended as {}", view.state),
                )
                .next(format!("{} run log {id}", pondlet_core::APP)));
            }
            self.end_run(
                ws,
                RunOutcome::Stopped,
                format!("stopped by {}", caller.name()),
            );
            self.run_view(ws, &id)?
        };
        self.publish_agents();
        Ok(view)
    }

    /// `run-status`: the run's view, as much of it as `caller` may read
    /// ([`Self::readable_view`]).
    pub(super) fn run_status_for(
        &self,
        caller: &Caller,
        workspace: &str,
        run: Option<&str>,
    ) -> Result<RunView, ErrorBody> {
        let registry = lock(&self.registry);
        let ws = registry
            .workspaces
            .get(workspace)
            .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
        let id = Self::which_run(ws, run)?;
        let view = self.run_view(ws, &id)?;
        Ok(readable_view(caller, ws, view))
    }

    /// `run-log`: the run's records, as many of them as `caller` may read
    /// ([`readable_record`]). The user, and a mod (which needs `read` to ask
    /// at all), read every one; an agent reads what the `reports` request
    /// would give it, and the messages it sent, got or may read below it.
    pub(super) fn run_log(
        &self,
        caller: &Caller,
        workspace: &str,
        run: Option<&str>,
    ) -> Result<RunLogData, ErrorBody> {
        let registry = lock(&self.registry);
        let ws = registry
            .workspaces
            .get(workspace)
            .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
        let id = Self::which_run(ws, run)?;
        let view = readable_view(caller, ws, self.run_view(ws, &id)?);
        let records = self
            .run_records(workspace, &id)?
            .into_iter()
            .filter(|record| readable_record(caller, ws, &id, record))
            .collect();
        Ok(RunLogData { run: view, records })
    }
}

/// Whether an agent may read what `author` wrote, by the rule the
/// `reports` request uses: its own, and (privileged) that of an agent below
/// it. The user and a mod: always (a mod's `read` was checked before).
fn may_read_from(caller: &Caller, ws: &Ws, author: &str) -> bool {
    match caller {
        Caller::User | Caller::Mod { .. } => true,
        Caller::Agent { agent, .. } => {
            agent == author
                || pondlet_core::may(
                    &caller.scope(),
                    &Action::ReadReports {
                        agent: author.to_owned(),
                    },
                    &ws.topology,
                )
                .is_ok()
        }
    }
}

/// Whether `caller` may read one record of run `run`'s log (design 6.1,
/// the `reports` rule, as `topology.rs` `may_read_report` decides it):
///
/// - a report (`reported`, and `to-user`, a report to the user): its
///   author's own, the one it was handed to, and an agent above it that is
///   privileged;
/// - a message (`posted`): its sender, whoever it was for (the agent, or a
///   listener of the channel), and a privileged agent above its sender;
/// - what the conductor's brain was asked and answered, and what it did
///   (`brain-asked`, `brain-replied`, `conducted`): the whole team's
///   reports and messages are in them, so the user's and a mod's alone.
///
/// Everything else (the run starting with its task, rounds, deliveries,
/// wires, the user asked, resumed, the end) holds nobody's report.
fn readable_record(caller: &Caller, ws: &Ws, run: &str, record: &RunRecord) -> bool {
    let Caller::Agent { agent: me, .. } = caller else {
        return true;
    };
    match record {
        RunRecord::Reported { agent, text, .. } => {
            may_read_from(caller, ws, agent)
                || ws.mail.reports().iter().any(|report| {
                    report.from == *agent
                        && report.to == *me
                        && report.text == *text
                        && report.run.as_deref() == Some(run)
                })
        }
        RunRecord::ToUser { agent, .. } => may_read_from(caller, ws, agent),
        RunRecord::Posted { to, from, .. } => {
            let for_me = match to.strip_prefix('#') {
                Some(channel) => ws
                    .agents
                    .get(me)
                    .is_some_and(|rt| rt.spec.listen.iter().any(|c| c == channel)),
                None => to == me,
            };
            for_me
                || from
                    .as_deref()
                    .is_some_and(|from| may_read_from(caller, ws, from))
        }
        RunRecord::BrainAsked { .. }
        | RunRecord::BrainReplied { .. }
        | RunRecord::Conducted { .. } => false,
        RunRecord::Started { .. }
        | RunRecord::Delivered { .. }
        | RunRecord::WireFired { .. }
        | RunRecord::WireSkipped { .. }
        | RunRecord::Round { .. }
        | RunRecord::Asked { .. }
        | RunRecord::Resumed { .. }
        | RunRecord::Ended { .. } => true,
    }
}

/// A run's view as `caller` may read it: an agent is not given the text of
/// a report it may not read through the run's question (a report to the
/// user is quoted there), nor the text a message on `finish` carried
/// through the reason the run ended.
fn readable_view(caller: &Caller, ws: &Ws, mut view: RunView) -> RunView {
    if !matches!(caller, Caller::Agent { .. }) {
        return view;
    }
    if let Some(question) = &view.question
        && let Some((author, _)) = question.split_once(" reported, and no wire routes it: ")
        && !may_read_from(caller, ws, author)
    {
        view.question = Some(format!(
            "{author} reported to the user (a report you may not read)"
        ));
    }
    if let Some(reason) = &view.reason
        && let Some((author, rest)) = reason.split_once(" posted on #")
        && let Some((channel, _)) = rest.split_once(": ")
    {
        let listens = match caller {
            Caller::Agent { agent, .. } => ws
                .agents
                .get(agent)
                .is_some_and(|rt| rt.spec.listen.iter().any(|c| c == channel)),
            _ => true,
        };
        if !listens && !may_read_from(caller, ws, author) {
            view.reason = Some(format!("{author} posted on #{channel}"));
        }
    }
    view
}
