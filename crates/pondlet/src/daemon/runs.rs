//! Workflow runs (design 6.4) with the deterministic half of the built-in
//! top agent (6.3): the task is posted at the workflow's `enter`, wires and
//! channels carry it, the run finishes when anything reaches `finish`;
//! `max_rounds` counts deliveries, `timeout` is wall-clock.
//!
//! *(wp23)* The same text from the same sender to the same agent a second
//! time (the loop guard) no longer ends the run: the delivery is not made
//! and the run is *held* ([`Hold`]) - nothing of the run is typed - and
//! waits on the team's top agent, which is told and may let it through
//! once, send another instruction, or stop the run; when the top agent
//! cannot or does not, the run waits on the person instead.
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
use pondlet_core::mail::{Mail, MailStatus, Via};
use pondlet_core::run::{LoopTrip, RunLimits, generate_run_id, is_run_id, run_log, run_log_path};
use pondlet_core::team::{Start, Workflow};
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
    /// *(wp23)* The loop guard held a delivery: the run waits.
    pub hold: Option<Hold>,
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
                how: None,
            },
        );
    }
    waited
}

/// *(wp23)* How long an agent CLI that is the top agent has to act on a loop
/// it was handed (from when the loop was caught) before the run goes to the
/// person. Waited for by the daemon's clock, never by polling.
pub const TOP_AGENT_WAIT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// [`TOP_AGENT_WAIT`] in milliseconds; a test shortens it with
/// `<APP>_TEST_TOP_AGENT_WAIT_MS`.
pub(super) fn top_agent_wait_ms() -> u64 {
    std::env::var(pondlet_core::env_var("TEST_TOP_AGENT_WAIT_MS"))
        .ok()
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(TOP_AGENT_WAIT.as_secs() * 1000)
}

/// *(wp23)* Who a held run waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum On {
    /// The team's top agent (an agent CLI, or the conductor), by name.
    Top(String),
    /// The person.
    Person,
}

/// *(wp23)* A run the loop guard held: the delivery it refused, and who
/// the run waits on to decide.
#[derive(Debug, Clone)]
pub(crate) struct Hold {
    pub trip: LoopTrip,
    pub on: On,
    /// Why it waits on the person (the top agent: "asked to step in").
    pub why: String,
    /// Rounds used when it was held.
    pub round: u32,
    /// The looped message, still waiting in its recipient's inbox.
    pub mail: u64,
    /// The message that told an agent top agent, until it is typed.
    pub notice: Option<u64>,
    /// When it was held.
    pub since_ms: u64,
    /// When the top agent's time to act is up.
    pub deadline_ms: Option<u64>,
}

/// What to do once the registry lock is let go, after a loop was held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Followup {
    Nothing,
    /// Look at the top agent's gate: its notice is waiting.
    Kick(super::Key),
    /// Ask the conductor's brain: the loop is its next trigger.
    Consult,
}

/// `ms` as a person reads a wait: "40 s", "10 min".
pub(super) fn wait_words(ms: u64) -> String {
    if ms < 120_000 {
        format!("{} s", ms.div_ceil(1000))
    } else {
        format!("{} min", ms / 60_000)
    }
}

/// What an agent CLI that is the top agent is told about a loop: what
/// looped, and the exact commands to let it through, redirect, or stop.
pub(super) fn notice_text(run: &str, trip: &LoopTrip, rounds: u32, max: Option<u32>) -> String {
    let app = pondlet_core::APP;
    let (text, cut) = match trip.text.char_indices().nth(2000) {
        Some((at, _)) => (&trip.text[..at], "…"),
        None => (trip.text.as_str(), ""),
    };
    let used = match max {
        Some(max) => format!("{rounds} of {max} rounds used"),
        None => format!("{rounds} rounds used"),
    };
    format!(
        "The loop guard held a message in {run}: '{from}' sent '{to}' the same text twice, so it \
         was not typed again. The text:\n{text}{cut}\n\
         The run waits on you, its top agent ({used}). Within {wait}, do one:\n\
         - let it through once: `{app} run let-through`\n\
         - send another instruction instead (the repeated message is dropped): `{app} send \
         <agent> \"<message>\"`\n\
         - stop the run: `{app} run stop --reason \"<why>\"`\n\
         If you do none of these, or report instead, the run goes to the person.",
        from = trip.from,
        to = trip.to,
        wait = wait_words(top_agent_wait_ms()),
    )
}

/// What a held run waits on its top agent for, or the person for: whole
/// sentences, each ending with a full stop, since `run status` puts a line
/// after it.
pub(crate) fn held_question(from: &str, to: &str, text: &str, on: &str, why: &str) -> String {
    let what = format!(
        "'{from}' sent '{to}' the same text twice; the loop guard held it: \"{}\"",
        pondlet_core::state::one_line(text, 200)
    );
    if on == "user" {
        format!(
            "{what}. It came to you: {why}. Let it through once (`{APP} run let-through`), send \
             another instruction (your next `{APP} send`; the repeat is dropped), or `{APP} run \
             stop`.",
            APP = pondlet_core::APP
        )
    } else {
        format!("{what}. The top agent, {on}, decides.")
    }
}

/// The run held for `agent`: its id, when the run's mail for `agent` may
/// not be typed now. Nothing of a held run is typed except into the top
/// agent it waits on.
pub(super) fn held_for(ws: &Ws, agent: &str) -> Option<String> {
    let run = ws.run.as_ref()?;
    let hold = run.hold.as_ref()?;
    (hold.on != On::Top(agent.to_owned())).then(|| run.id.clone())
}

/// The run's hold moves to the person (or, `hold` given, the run is held
/// on the person from the start): it waits on them with the loop and `why`
/// as its question; the top agent's notice, if not typed yet, is dropped.
/// Returns whether it changed anything.
pub(super) fn hold_on_person(ws: &mut Ws, hold: Option<Hold>, why: &str) -> bool {
    let Some(run) = ws.run.as_mut() else {
        return false;
    };
    let Some(mut hold) = hold.or_else(|| run.hold.take()) else {
        return false;
    };
    hold.on = On::Person;
    why.clone_into(&mut hold.why);
    hold.deadline_ms = None;
    let notice = hold.notice.take();
    run.waiting_on_you = true;
    run.question = Some(held_question(
        &hold.trip.from,
        &hold.trip.to,
        &hold.trip.text,
        "user",
        why,
    ));
    record(
        run,
        &RunRecord::Held {
            at_ms: now_ms(),
            from: hold.trip.from.clone(),
            to: hold.trip.to.clone(),
            text: hold.trip.text.clone(),
            round: run.limits.rounds,
            on: "user".to_owned(),
            why: why.to_owned(),
        },
    );
    let run_id = run.id.clone();
    run.hold = Some(hold);
    if let Some(id) = notice {
        cancel_waiting(ws, id, &format!("{run_id} went to the person: {why}"));
    }
    true
}

/// A message still waiting is cancelled, with why.
fn cancel_waiting(ws: &mut Ws, id: u64, why: &str) {
    if ws
        .mail
        .get(id)
        .is_some_and(|mail| mail.status == MailStatus::Undelivered)
    {
        let _ = ws
            .mail
            .set_status(id, MailStatus::Cancelled, now_ms(), Some(why.to_owned()));
    }
}

/// The held run goes on: `by` let the looped message through once
/// (`let_through`), or sent another instruction (the looped message is
/// dropped). Returns whether the run was held.
pub(super) fn unhold(ws: &mut Ws, by: &str, let_through: bool) -> bool {
    let Some(run) = ws.run.as_mut() else {
        return false;
    };
    let Some(hold) = run.hold.take() else {
        return false;
    };
    if hold.on == On::Person {
        run.waiting_on_you = false;
        run.question = None;
    }
    let how = if let_through {
        run.limits.let_through(&hold.trip);
        "let it through once".to_owned()
    } else {
        "sent another instruction; the repeated message was dropped".to_owned()
    };
    record(
        run,
        &RunRecord::Resumed {
            at_ms: now_ms(),
            by: by.to_owned(),
            how: Some(how),
        },
    );
    let run_id = run.id.clone();
    if !let_through {
        cancel_waiting(
            ws,
            hold.mail,
            &format!("the loop guard held it; {by} sent another instruction"),
        );
    }
    if let Some(id) = hold.notice {
        cancel_waiting(ws, id, &format!("{run_id} went on: {by} stepped in"));
    }
    true
}

/// *(wp23)* Something `caller` sent while a run goes: the user's message
/// resumes a run that waits on them, and goes on with one held by the loop
/// guard (the looped message is dropped); so does a message from the top
/// agent the held run waits on. Returns whether the run changed (the
/// caller publishes `runs` and looks at every gate again).
pub(super) fn resume_by(ws: &mut Ws, caller: &super::Caller) -> bool {
    let name = caller.name();
    let is_user = *caller == super::Caller::User;
    let waited_on = ws
        .run
        .as_ref()
        .and_then(|run| run.hold.as_ref())
        .is_some_and(|hold| hold.on == On::Top(name.clone()));
    if !is_user && !waited_on {
        return false;
    }
    let mut changed = unhold(ws, &name, false);
    if is_user && let Some(run) = ws.run.as_mut() {
        changed |= resume(run, "user");
    }
    changed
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
        waiting_on: None,
        held: None,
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
            RunRecord::Held {
                from,
                to,
                text,
                round,
                on,
                why,
                ..
            } => {
                let on_you = on == "user";
                view.waiting_on_you = on_you;
                view.waiting_on = (!on_you).then(|| on.clone());
                view.question = Some(held_question(from, to, text, on, why));
                view.held = Some(crate::protocol::HeldView {
                    from: from.clone(),
                    to: to.clone(),
                    text: text.clone(),
                    round: *round,
                    why: on_you.then(|| why.clone()),
                });
            }
            RunRecord::Resumed { .. } => {
                view.waiting_on_you = false;
                view.waiting_on = None;
                view.held = None;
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
                view.waiting_on = None;
                view.held = None;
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
            // *(wp23)* The top agent's time to act on a loop.
            let hold_due = ws
                .run
                .as_ref()
                .and_then(|run| run.hold.as_ref())
                .and_then(|hold| match &hold.on {
                    On::Top(top) => hold
                        .deadline_ms
                        .map(|at| (top.clone(), at, at.saturating_sub(hold.since_ms))),
                    On::Person => None,
                });
            if let Some((top, at, wait)) = hold_due {
                if at <= now {
                    self.top_gave_up(
                        ws,
                        &format!(
                            "{top}, the top agent, did not act within {}",
                            wait_words(wait)
                        ),
                    );
                    ended = true;
                } else {
                    self.clock.wake_at(at);
                }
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
            // While the top agent decides about a loop, the question says
            // what it decides about.
            question: run.question.clone().or_else(|| {
                run.hold.as_ref().and_then(|hold| match &hold.on {
                    On::Top(top) => Some(held_question(
                        &hold.trip.from,
                        &hold.trip.to,
                        &hold.trip.text,
                        top,
                        &hold.why,
                    )),
                    On::Person => None,
                })
            }),
            consulting: run.brain.in_flight.is_some(),
            waiting_on: run.hold.as_ref().and_then(|hold| match &hold.on {
                On::Top(top) => Some(top.clone()),
                On::Person => None,
            }),
            held: run.hold.as_ref().map(|hold| crate::protocol::HeldView {
                from: hold.trip.from.clone(),
                to: hold.trip.to.clone(),
                text: hold.trip.text.clone(),
                round: hold.round,
                why: (hold.on == On::Person).then(|| hold.why.clone()),
            }),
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
                hold: None,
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
        reason: Option<&str>,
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
            // *(wp23)* With why, when the one who stops it says.
            let why = reason
                .map(str::trim)
                .filter(|why| !why.is_empty())
                .map(|why| format!(": {}", pondlet_core::state::one_line(why, 300)))
                .unwrap_or_default();
            self.end_run(
                ws,
                RunOutcome::Stopped,
                format!("stopped by {}{why}", caller.name()),
            );
            self.run_view(ws, &id)?
        };
        self.publish_agents();
        Ok(view)
    }

    /// *(wp23)* `run-let-through`: the run the loop guard held goes on, and
    /// the message it held is typed once more (a round, as every delivery).
    /// The person may, and the workspace's top agent while the run waits on
    /// it; nobody else. When the run waits on the person (the top agent did
    /// not or could not decide, or the same loop came back), only the person
    /// may: the top agent letting the same loop through again and again
    /// would be the loop.
    pub(super) fn run_let_through(
        self: &Arc<Self>,
        caller: &Caller,
        workspace: &str,
        run: Option<&str>,
    ) -> Result<RunView, ErrorBody> {
        let view = {
            let mut registry = lock(&self.registry);
            let ws = registry
                .workspaces
                .get_mut(workspace)
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the workspace is not up"))?;
            let top = ws.team.root.clone();
            let refuse = |why: String| {
                self.log(&format!(
                    "{workspace}: refused {} by the top-agent rule: letting a looped message \
                     through ({why})",
                    caller.name()
                ));
                ErrorBody::new(
                    code::REFUSED,
                    format!(
                        "refused by the top-agent rule: only the person and the top agent may \
                         let a looped message through; {why}"
                    ),
                )
                .next(format!("{} run status", pondlet_core::APP))
            };
            let is_top = match caller {
                Caller::User => false,
                Caller::Agent { agent, .. } if top.as_deref() == Some(agent.as_str()) => true,
                Caller::Agent { agent, .. } => {
                    return Err(refuse(format!(
                        "'{agent}' is not the top agent{}",
                        top.as_deref()
                            .map(|top| format!(" ('{top}' is)"))
                            .unwrap_or_default()
                    )));
                }
                Caller::Mod { mod_id, .. } => {
                    return Err(refuse(format!("mod '{mod_id}' is neither")));
                }
            };
            let id = Self::which_run(ws, run)?;
            let Some(going) = ws.run.as_ref().filter(|going| going.id == id) else {
                let view = self.run_view(ws, &id)?;
                return Err(ErrorBody::new(
                    code::NOT_RUNNING,
                    format!("{id} is not going; it ended as {}", view.state),
                )
                .next(format!("{} run log {id}", pondlet_core::APP)));
            };
            let Some(hold) = going.hold.as_ref() else {
                return Err(ErrorBody::new(
                    code::INVALID,
                    format!("{id} is not held by the loop guard; there is nothing to let through"),
                )
                .next(format!("{} run status", pondlet_core::APP)));
            };
            if is_top && hold.on == On::Person {
                return Err(refuse(format!(
                    "{id} waits on the person now ({})",
                    hold.why
                )));
            }
            unhold(ws, &caller.name(), true);
            self.run_view(ws, &id)?
        };
        self.log(&format!(
            "{workspace}: {} let the looped message of {} through once",
            caller.name(),
            view.id
        ));
        self.publish_runs(workspace);
        self.kick_waiting(workspace);
        Ok(view)
    }

    /// Looks at the gate of every agent with mail waiting: a held run went on.
    pub(super) fn kick_waiting(self: &Arc<Self>, workspace: &str) {
        let keys: Vec<super::Key> = lock(&self.registry)
            .workspaces
            .get(workspace)
            .map(|ws| {
                ws.agents
                    .keys()
                    .filter(|name| {
                        ws.mail
                            .inbox(name)
                            .any(|mail| mail.status == MailStatus::Undelivered)
                    })
                    .map(|name| (workspace.to_owned(), name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for key in keys {
            self.kick(&key);
        }
        self.publish_agents();
    }

    /// *(wp23)* The loop guard refused `mail` (`trip`): the run is held and
    /// waits on its top agent, which is told - an agent CLI by a message in
    /// its prompt, the conductor by its brain's next trigger - unless it
    /// cannot step in (it is part of the loop, not running, blocked, has no
    /// brain), the same loop came back after it stepped in, or the run
    /// already waits on the person: then the person is told. Under the
    /// lock; says what to do once it is let go.
    pub(super) fn hold_loop(&self, ws: &mut Ws, trip: LoopTrip, mail: u64) -> Followup {
        let Some(run) = ws.run.as_ref() else {
            return Followup::Nothing;
        };
        let run_id = run.id.clone();
        let top = ws.team.root.clone();
        let decided: Result<String, String> = if trip.again {
            Err(format!(
                "the same loop came back after {} stepped in",
                top.as_deref().unwrap_or("the top agent")
            ))
        } else if run.waiting_on_you {
            Err("the run already waits on you".to_owned())
        } else {
            match top {
                None => Err("the team has no top agent".to_owned()),
                Some(top) => self.may_step_in(ws, &top, &trip).map(|()| top),
            }
        };
        let hold = Hold {
            round: run.limits.rounds,
            trip,
            on: On::Person,
            why: String::new(),
            mail,
            notice: None,
            since_ms: now_ms(),
            deadline_ms: None,
        };
        let workspace = ws.workspace.id.clone();
        let top = match decided {
            Ok(top) => top,
            Err(why) => {
                self.log(&format!(
                    "{workspace}: {run_id}: {}; it waits on you: {why}",
                    hold.trip.reason()
                ));
                hold_on_person(ws, Some(hold), &why);
                return Followup::Nothing;
            }
        };
        let conductor = super::conductor::brain_of(ws, &top);
        let now = now_ms();
        let deadline = match &conductor {
            // The brain is asked at most twice, each within its timeout;
            // the bound is past both.
            Some((_, timeout)) => {
                now + 2 * u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX / 4)
                    + top_agent_wait_ms()
            }
            None => now + top_agent_wait_ms(),
        };
        let notice = conductor.is_none().then(|| {
            notice_text(
                &run_id,
                &hold.trip,
                ws.run.as_ref().map_or(0, |run| run.limits.rounds),
                ws.run.as_ref().and_then(|run| run.limits.max_rounds),
            )
        });
        let Some(run) = ws.run.as_mut() else {
            return Followup::Nothing;
        };
        run.limits.handed_over(&hold.trip);
        record(
            run,
            &RunRecord::Held {
                at_ms: now,
                from: hold.trip.from.clone(),
                to: hold.trip.to.clone(),
                text: hold.trip.text.clone(),
                round: run.limits.rounds,
                on: top.clone(),
                why: "asked to step in".to_owned(),
            },
        );
        let trigger = super::conductor::Trigger::Loop {
            from: hold.trip.from.clone(),
            to: hold.trip.to.clone(),
            text: hold.trip.text.clone(),
        };
        run.hold = Some(Hold {
            on: On::Top(top.clone()),
            why: "asked to step in".to_owned(),
            deadline_ms: Some(deadline),
            ..hold
        });
        self.clock.wake_at(deadline);
        self.log(&format!(
            "{workspace}: {run_id}: the loop guard held a message; the run waits on {top}, the top \
             agent"
        ));
        let Some(text) = notice else {
            run.brain.pending.push_back(trigger);
            return Followup::Consult;
        };
        let message = Mail {
            id: 0,
            to: top.clone(),
            from: pondlet_core::APP.to_owned(),
            via: Via::Direct,
            text,
            at_ms: now,
            status: MailStatus::Undelivered,
            status_at_ms: None,
            note: None,
            run: None,
        };
        match super::topology::queue(ws, message) {
            Ok(id) => {
                if let Some(hold) = ws.run.as_mut().and_then(|run| run.hold.as_mut()) {
                    hold.notice = Some(id);
                }
                Followup::Kick((workspace, top))
            }
            Err(error) => {
                let why = format!("{top} could not be told: {}", error.message);
                self.log(&format!("{workspace}: {run_id}: it waits on you: {why}"));
                hold_on_person(ws, None, &why);
                Followup::Nothing
            }
        }
    }

    /// Whether `top` can step in on `trip`, or why not.
    fn may_step_in(&self, ws: &Ws, top: &str, trip: &LoopTrip) -> Result<(), String> {
        if trip.from == top || trip.to == top {
            return Err(format!("the top agent '{top}' is part of the loop"));
        }
        let Some(rt) = ws.agents.get(top) else {
            return Err(format!("the top agent '{top}' is not in the team"));
        };
        if matches!(rt.spec.start, Start::Conductor { .. }) {
            if super::conductor::brain_of(ws, top).is_none() {
                return Err(format!("the conductor '{top}' has no brain to ask"));
            }
            if ws.run.as_ref().is_some_and(|run| run.blocked) {
                return Err("the conductor's brain is blocked".to_owned());
            }
            return Ok(());
        }
        if rt.run.is_none() {
            return Err(format!("the top agent '{top}' is not running"));
        }
        let state = self
            .states
            .cell(&super::state_key(&ws.workspace.id, top))
            .view_at(now_ms())
            .state;
        if state == pondlet_core::AgentState::Blocked {
            return Err(format!("the top agent '{top}' is blocked"));
        }
        Ok(())
    }

    /// The run held on the top agent goes to the person, with why. Under
    /// the lock.
    pub(super) fn top_gave_up(&self, ws: &mut Ws, why: &str) {
        let waited_on_top = ws
            .run
            .as_ref()
            .and_then(|run| run.hold.as_ref())
            .is_some_and(|hold| matches!(hold.on, On::Top(_)));
        if waited_on_top && hold_on_person(ws, None, why) {
            self.log(&format!(
                "{}: the held run waits on you now: {why}",
                ws.workspace.id
            ));
            self.changes.notify();
            self.bus.publish(pondlet_core::bus::Event::for_workspace(
                pondlet_core::bus::Topic::Runs,
                ws.workspace.id.clone(),
            ));
        }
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
        // *(wp23)* A held message: as the message itself.
        RunRecord::Held { from, to, .. } => to == me || may_read_from(caller, ws, from),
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
    let Caller::Agent { agent: me, .. } = caller else {
        return view;
    };
    // *(wp23)* The held message's text, as the message's own rule.
    if let Some(held) = view.held.as_mut()
        && held.to != *me
        && !may_read_from(caller, ws, &held.from)
    {
        "(a message you may not read)".clone_into(&mut held.text);
        let on = view.waiting_on.as_deref().unwrap_or("user");
        view.question = Some(held_question(
            &held.from,
            &held.to,
            &held.text,
            on,
            held.why.as_deref().unwrap_or_default(),
        ));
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
