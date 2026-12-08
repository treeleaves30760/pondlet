//! *(step 5)* The built-in top agent (design 6.3, way 2): a root with no
//! `run` and `conductor = { brain = [...], timeout = "5m" }`.
//!
//! The daemon runs it; it has no terminal. Without a brain it is the
//! deterministic half in [`super::runs`] and [`super::topology`]: wires
//! route, a report no wire routes goes to the user and the run waits on
//! them. With a brain it is consulted - only while a workflow run goes -
//! at three moments:
//!
//! 1. a report for it arrives that no wire routes ([`Trigger::Report`]);
//! 2. *(polish)* the user writes to it, `send <conductor> "…"`
//!    ([`Trigger::Human`]; this also resumes a run that waits on them);
//! 3. the run has stalled: every running agent idle or done, none of the
//!    run's mail waiting or being typed, nothing being typed, the brain not
//!    already thinking, and the run not waiting on the user
//!    ([`Trigger::Stalled`]). This is looked at when an agent's state
//!    changes and when a delivery ends - never on a timer - and acted on
//!    once per change in the run (its log growing), so a team that stays
//!    stalled asks once.
//!
//! A consultation is one process - the brain's argv, no shell - on a thread
//! of its own, never on a request's path: the prompt on stdin, one JSON
//! object expected on stdout (capped at [`MAX_REPLY`]), a timeout, and the
//! whole process tree ended on the timeout, when the run ends, on `down`,
//! and when the daemon stops. It is stateless: everything it is told is in
//! its prompt, and the prompt and the reply are written to the run log, so
//! a run can be replayed from its log. Each call counts as a round.
//!
//! The reply's actions are checked one by one against the scope rules as
//! the conductor's own identity (the root: privileged over the agents below
//! it, sending on the channels its `can_send` lists). A refused action is
//! logged - in the run log and, with its rule, in the daemon's log - and not
//! performed; the others are. A reply that cannot be read is asked again
//! once with the error appended; a second failure sets the run `blocked`
//! with the raw reply in the log, and the run waits on the user. The same
//! decision twice in a row on an unchanged situation ends the run as
//! `out-of-rounds` (the brain's loop guard).

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pondlet_core::mail::{Mail, MailStatus, Via};
use pondlet_core::team::{BRAIN_TIMEOUT, Role, Start};
use pondlet_core::{APP, Action, AgentState, RunOutcome, RunRecord, Scope, env_var, may, now_ms};
use pondlet_term::tree::ProcessTree;
use serde_json::{Value, json};

use super::{Caller, Daemon, ErrorBody, Key, Ws, code, lock, runs, spawn, state_key};

/// The most of a brain's stdout that is read.
pub const MAX_REPLY: usize = 256 * 1024;

/// The most of a report's text put into a prompt.
pub const MAX_TRIGGER: usize = 8 * 1024;

/// How many lines of the run log a prompt carries.
pub const LOG_LINES: usize = 20;

/// The most actions one decision may take.
pub const MAX_ACTIONS: usize = 3;

/// The longest message or question an action may carry.
const MAX_TEXT: usize = 64 * 1024;

/// Why the brain is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Trigger {
    /// A report for the conductor that no wire routes.
    Report { from: String, text: String },
    /// Every agent idle, nothing in flight.
    Stalled,
    /// *(polish)* The user wrote to the conductor (`send <conductor>`).
    Human { text: String },
    /// *(wp23)* The loop guard held a message (`from` sent `to` the same
    /// `text` twice): the run waits on the conductor to step in.
    Loop {
        from: String,
        to: String,
        text: String,
    },
}

impl Trigger {
    fn kind(&self) -> &'static str {
        match self {
            Self::Report { .. } => "report",
            Self::Stalled => "stalled",
            Self::Human { .. } => "human",
            Self::Loop { .. } => "loop",
        }
    }
}

/// *(polish)* `send <conductor> "<text>"` from the user, under the registry
/// lock: accepted while a run goes and the conductor has a brain. It
/// resumes a run that waits on the user, is written to the run's log, and
/// waits as the brain's next trigger (the caller then asks it). Returns the
/// run's id.
pub(super) fn accept_human(
    ws: &mut Ws,
    conductor: &str,
    caller: &Caller,
    text: &str,
) -> Result<String, ErrorBody> {
    if *caller != Caller::User {
        return Err(not_a_terminal(conductor, "sent a message by an agent"));
    }
    let refusal = crate::protocol::conductor_refusal(
        conductor,
        brain_of(ws, conductor).is_some(),
        ws.run.is_some(),
    );
    if let Some((code::UNSUPPORTED, message)) = &refusal {
        return Err(ErrorBody::new(code::UNSUPPORTED, message.clone())
        .hint(format!(
            "give it one in {}.toml: conductor = {{ brain = [\"<cli>\", \"<one-shot flag>\"] }}",
            APP
        ))
        .next(format!("{APP} send <worker> \"<message>\"")));
    }
    let workflow = ws
        .team
        .workflows
        .first()
        .map(|workflow| workflow.name.clone());
    let Some(run) = ws.run.as_mut() else {
        let message = refusal.map_or_else(String::new, |(_, message)| message);
        let mut error = ErrorBody::new(code::NOT_RUNNING, message);
        error = match workflow {
            Some(name) => error
                .hint("start a run; your task goes where the workflow enters")
                .next(format!("{APP} run {name} \"<task>\"")),
            None => error
                .hint(format!(
                    "the team has no [[workflow]]; add one to {APP}.toml, or message a worker"
                ))
                .next(format!("{APP} send <worker> \"<message>\"")),
        };
        return Err(error);
    };
    let _ = runs::resume(run, "user");
    let run_id = run.id.clone();
    // *(wp23)* The person's message goes on with a run the loop guard held.
    runs::unhold(ws, "user", false);
    let Some(run) = ws.run.as_mut().filter(|run| run.id == run_id) else {
        return Ok(run_id);
    };
    runs::record(
        run,
        &RunRecord::Posted {
            at_ms: now_ms(),
            to: conductor.to_owned(),
            from: Some("user".to_owned()),
            text: text.to_owned(),
        },
    );
    run.brain.pending.push_back(Trigger::Human {
        text: text.to_owned(),
    });
    Ok(run.id.clone())
}

/// The conductor's bookkeeping for one run.
#[derive(Debug, Default)]
pub(crate) struct RunBrain {
    /// Decisions asked for so far (each may take two calls).
    pub calls: u32,
    /// The decision being asked for now.
    pub in_flight: Option<u32>,
    /// Reports that arrived while the brain was thinking.
    pub(super) pending: VecDeque<Trigger>,
    /// The run's activity (its log's length) when the brain last decided:
    /// a stall at the same activity is not asked about again.
    pub stall_seen: Option<u64>,
    /// The last decision: the situation it was made on, and its actions.
    last: Option<(u64, String)>,
}

/// A brain process in flight, so it can be ended from elsewhere.
pub(crate) struct Call {
    run: String,
    pid: AtomicU32,
    tree: Mutex<Option<ProcessTree>>,
    /// The brain's own process, ended directly when it has no tree (putting
    /// it in one failed): a timeout must end it either way.
    own: Mutex<Option<OwnProcess>>,
    cancelled: AtomicBool,
}

impl Call {
    fn kill(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(tree) = lock(&self.tree).as_ref() {
            let _ = tree.kill();
            return;
        }
        if let Some(own) = lock(&self.own).as_ref() {
            own.kill();
        }
    }
}

/// How long a killed brain may take to be gone before it is abandoned.
const KILL_GRACE: Duration = Duration::from_secs(10);

/// How long the brain's output is read after it exited: a process it left
/// behind may hold its stdout open, and the reply is whatever was read by
/// then.
const READ_GRACE: Duration = Duration::from_secs(2);

/// Test hook: `<APP>_TEST_BRAIN_NO_TREE=1` makes putting the brain in a
/// process tree of its own fail, as it can on a real machine.
fn tree_fails_for_test() -> bool {
    std::env::var(env_var("TEST_BRAIN_NO_TREE")).is_ok_and(|value| value == "1")
}

/// A handle on the brain's own process that keeps its pid from being reused
/// for as long as it is held, so a later kill cannot reach another process.
pub(crate) struct OwnProcess {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(unix)]
    pid: libc::pid_t,
    /// Unix: set once the brain is reaped, after which its pid may be reused.
    #[cfg(unix)]
    reaped: Arc<AtomicBool>,
}

// SAFETY: a process handle may be used and closed from any thread.
#[cfg(windows)]
unsafe impl Send for OwnProcess {}

impl OwnProcess {
    #[cfg(windows)]
    fn open(pid: u32) -> Option<Self> {
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE};
        // SAFETY: plain call; the result is checked and closed on drop.
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        (!handle.is_null()).then_some(Self { handle })
    }

    #[cfg(unix)]
    fn open(pid: u32, reaped: Arc<AtomicBool>) -> Option<Self> {
        Some(Self {
            pid: libc::pid_t::try_from(pid).ok()?,
            reaped,
        })
    }

    fn kill(&self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::TerminateProcess;
            // SAFETY: a handle this owns, opened with PROCESS_TERMINATE.
            unsafe { TerminateProcess(self.handle, 1) };
        }
        #[cfg(unix)]
        {
            if !self.reaped.load(Ordering::SeqCst) {
                // SAFETY: plain signals to the brain's own group (it was
                // started in one of its own) and to the brain, not reaped.
                unsafe {
                    libc::kill(-self.pid, libc::SIGKILL);
                    libc::kill(self.pid, libc::SIGKILL);
                }
            }
        }
    }
}

#[cfg(windows)]
impl Drop for OwnProcess {
    fn drop(&mut self) {
        // SAFETY: owned, closed exactly once.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
    }
}

/// The in-flight brain call of each workspace.
pub(crate) type Calls = Mutex<std::collections::HashMap<String, Arc<Call>>>;

/// One action of a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Act {
    Send { to: String, message: String },
    Finish { summary: String },
    AskHuman { question: String },
    Wait,
}

impl Act {
    fn json(&self) -> String {
        let value = match self {
            Self::Send { to, message } => json!({ "send": { "to": to, "message": message } }),
            Self::Finish { summary } => json!({ "finish": { "summary": summary } }),
            Self::AskHuman { question } => json!({ "ask_human": { "question": question } }),
            Self::Wait => json!({ "wait": {} }),
        };
        value.to_string()
    }
}

/// A decision read from a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Decision {
    acts: Vec<Act>,
    why: Option<String>,
}

/// Everything one brain call needs, taken under the registry lock.
struct Job {
    workspace: String,
    run: String,
    conductor: String,
    argv: Vec<String>,
    cwd: PathBuf,
    timeout: Duration,
    call: u32,
    attempt: u32,
    trigger: Trigger,
    prompt: String,
    /// A hash of what the brain was shown that matters for the loop guard.
    situation: u64,
}

/// The error for anything that would type into, attach to or look at the
/// built-in top agent's terminal: it has none.
pub(super) fn not_a_terminal(agent: &str, what: &str) -> ErrorBody {
    ErrorBody::new(
        code::UNSUPPORTED,
        format!(
            "'{agent}' is {}: the daemon runs it, so it has no terminal and cannot be {what}",
            crate::protocol::CONDUCTOR_NOTE
        ),
    )
    .hint(
        "it reads the reports no wire routes and decides the next step of a run; \
         talk to the team through a worker or a channel",
    )
    .next(format!("{APP} run status"))
    .next(format!("{APP} send <worker> \"<message>\""))
}

/// The conductor `name`'s brain and timeout, if it is one and has one.
pub(super) fn brain_of(ws: &Ws, name: &str) -> Option<(Vec<String>, Duration)> {
    match &ws.agents.get(name)?.spec.start {
        Start::Conductor {
            brain: Some(argv),
            timeout,
        } => Some((argv.clone(), timeout.unwrap_or(BRAIN_TIMEOUT))),
        _ => None,
    }
}

/// The note `ls` and `status` show for the conductor.
pub(super) fn note(brain: Option<&[String]>) -> String {
    match brain {
        Some(argv) => format!(
            "{}, run by the daemon; its brain is {:?}, asked on reports no wire routes, on your \
             messages while a run goes, and when a run stalls",
            crate::protocol::CONDUCTOR_NOTE,
            argv
        ),
        None => format!(
            "{}, run by the daemon{}: reports no wire routes go to you",
            crate::protocol::CONDUCTOR_NOTE,
            crate::protocol::CONDUCTOR_NO_BRAIN
        ),
    }
}

/// FNV-1a.
fn hash(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// `text` cut to at most `max` bytes at a character boundary.
fn cut(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

/// The first line of a role worth reading, cut to a line.
fn role_line(ws: &Ws, role: Option<&Role>) -> Option<String> {
    let text = match role? {
        Role::Text(text) => text.clone(),
        Role::Path(path) => {
            let full = ws.team.dir.join(path);
            let mut buffer = Vec::new();
            std::fs::File::open(full)
                .ok()?
                .take(4096)
                .read_to_end(&mut buffer)
                .ok()?;
            String::from_utf8_lossy(&buffer).into_owned()
        }
    };
    text.lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .map(|line| pondlet_core::state::one_line(line, 160))
}

/// The conductor's whole role, for its own prompt (cut at 4 KiB).
fn role_text(ws: &Ws, role: Option<&Role>) -> Option<String> {
    let text = match role? {
        Role::Text(text) => text.clone(),
        Role::Path(path) => std::fs::read_to_string(ws.team.dir.join(path)).ok()?,
    };
    Some(cut(text.trim(), 4096).0.to_owned())
}

const INSTRUCTIONS: &str = r##"You are the conductor of the @APP@ team "@TEAM@": the top agent that keeps a workflow run moving. You do not do the work yourself; you decide what happens next. You are asked only when a report reaches you that no wire routes, when the person you work for writes to you (trigger kind "human": their answer or instruction, to act on), when the loop guard held a message that was sent twice (trigger kind "loop": see its note), or when the run has stalled (every agent idle, nothing in flight). You remember nothing between calls: everything you know is below.

Reply with exactly one JSON object and nothing else:
{"actions":[ACTION, ...],"why":"<one sentence>"}
with one to three actions, each one of:
  {"send":{"to":"<agent>","message":"<one precise task>"}}
  {"send":{"to":"#<channel>","message":"<message>"}}
  {"finish":{"summary":"<what was achieved>"}}    ends the run; must be the last action
  {"ask_human":{"question":"<what only a person can answer>"}}
  {"wait":{}}    do nothing now
Rules: send only to the agents and channels listed under "allowed". Give a worker one precise task and say how it ends: by running `@APP@ report "<outcome, evidence, next>"`. Never put a secret in a message. Ask the human only for what an agent cannot decide."##;

impl Daemon {
    /// The situation the brain is shown, and its loop-guard hash.
    fn situation(
        &self,
        ws: &Ws,
        conductor: &str,
        trigger: &Trigger,
        run: &runs::RunRt,
    ) -> (Value, u64) {
        let now = now_ms();
        let mut roster = Vec::new();
        let mut fingerprint = String::new();
        for (name, rt) in &ws.agents {
            if name == conductor {
                continue;
            }
            let state = if rt.run.is_some() {
                self.states
                    .cell(&state_key(&ws.workspace.id, name))
                    .view_at(now)
                    .state
                    .to_string()
            } else {
                match &rt.exit {
                    Some(exit) if !exit.killed => match exit.code {
                        Some(code) => format!("exited {code}"),
                        None => "exited".to_owned(),
                    },
                    _ => "stopped".to_owned(),
                }
            };
            // Waiting: not yet submitted. A message whose Enter was pressed
            // and that only waits for its confirmation is not counted.
            let inbox = ws
                .mail
                .inbox(name)
                .filter(|mail| mail.status.is_waiting() && !rt.submitted.contains(&mail.id))
                .count();
            fingerprint.push_str(&format!("{name}={state}/{inbox};"));
            roster.push(json!({
                "name": name,
                "role": role_line(ws, rt.spec.role.as_ref()),
                "parent": rt.spec.parent,
                "state": state,
                "inbox": inbox,
            }));
        }
        let trigger_json = match trigger {
            Trigger::Report { from, text } => {
                let (kept, truncated) = cut(text, MAX_TRIGGER);
                fingerprint.push_str(&format!("report:{from}:{text}"));
                json!({
                    "kind": "report",
                    "from": from,
                    "text": kept,
                    "truncated": truncated,
                    "bytes": text.len(),
                })
            }
            Trigger::Human { text } => {
                let (kept, truncated) = cut(text, MAX_TRIGGER);
                fingerprint.push_str(&format!("human:{text}"));
                json!({
                    "kind": "human",
                    "from": "user",
                    "text": kept,
                    "truncated": truncated,
                    "bytes": text.len(),
                })
            }
            Trigger::Loop { from, to, text } => {
                let (kept, truncated) = cut(text, MAX_TRIGGER);
                fingerprint.push_str(&format!("loop:{from}:{to}:{text}"));
                json!({
                    "kind": "loop",
                    "from": from,
                    "to": to,
                    "text": kept,
                    "truncated": truncated,
                    "bytes": text.len(),
                    "note": format!(
                        "the loop guard held this message: '{from}' sent '{to}' the same text \
                         twice, so it was not typed again, and the run waits on you. Send \
                         someone another instruction (the held message is dropped), finish the \
                         run, or ask the human. To have the same words typed once more, send \
                         them yourself. A wait hands the run to the human."
                    ),
                })
            }
            Trigger::Stalled => {
                fingerprint.push_str("stalled");
                json!({
                    "kind": "stalled",
                    "note": "every agent is idle and nothing is in flight",
                })
            }
        };
        let records = run.records_tail(LOG_LINES);
        let recent: Vec<String> = records
            .iter()
            .map(|record| {
                let (_, kind, what) = crate::topology::trail_line(record);
                pondlet_core::state::one_line(&format!("{kind}: {what}"), 300)
            })
            .collect();
        let me = Scope::Agent(conductor.to_owned());
        let send_to: Vec<&String> = ws
            .agents
            .keys()
            .filter(|name| {
                may(
                    &me,
                    &Action::Message {
                        agent: (*name).clone(),
                    },
                    &ws.topology,
                )
                .is_ok()
            })
            .collect();
        let send_on: Vec<String> = ws
            .agents
            .get(conductor)
            .map(|rt| {
                rt.spec
                    .can_send
                    .iter()
                    .map(|channel| format!("#{channel}"))
                    .collect()
            })
            .unwrap_or_default();
        let rounds_left = run
            .limits
            .max_rounds
            .map(|max| max.saturating_sub(run.limits.rounds));
        let value = json!({
            "team": ws.workspace.name,
            "conductor": conductor,
            "workflow": {
                "name": run.workflow.name,
                "task": run.task,
                "enter": format!("#{}", run.workflow.enter),
                "finish": format!("#{}", run.workflow.finish),
                "rounds_used": run.limits.rounds,
                "rounds_left": rounds_left,
                "time_left_s": run.limits.deadline_ms.map(|deadline| deadline.saturating_sub(now) / 1000),
            },
            "trigger": trigger_json,
            "roster": roster,
            "recent_log": recent,
            "allowed": {
                "send_to": send_to,
                "send_on": send_on,
                "actions": ["send", "finish", "ask_human", "wait"],
                "max_actions": MAX_ACTIONS,
            },
        });
        (value, hash(&fingerprint))
    }

    /// The whole prompt.
    fn prompt(&self, ws: &Ws, conductor: &str, situation: &Value) -> String {
        let mut prompt = INSTRUCTIONS
            .replace("@APP@", APP)
            .replace("@TEAM@", &ws.workspace.name);
        if let Some(role) = role_text(
            ws,
            ws.agents
                .get(conductor)
                .and_then(|rt| rt.spec.role.as_ref()),
        ) {
            prompt.push_str("\n\nYour standing role:\n");
            prompt.push_str(&role);
        }
        prompt.push_str("\n\nThe situation:\n```json\n");
        prompt.push_str(&serde_json::to_string_pretty(situation).unwrap_or_default());
        prompt.push_str("\n```\n");
        prompt
    }

    /// Counts a round and builds one call, under the lock. `None` when the
    /// run ended instead (out of rounds) or is gone.
    fn prepare_call(
        &self,
        ws: &mut Ws,
        trigger: Trigger,
        call: Option<u32>,
        retry: Option<(&str, &str)>,
    ) -> Option<Job> {
        let conductor = ws.team.root.clone()?;
        let (argv, timeout) = brain_of(ws, &conductor)?;
        let spent = ws.run.as_mut()?.limits.spend();
        let round = match spent {
            Ok(round) => round,
            Err(reason) => {
                self.end_run(
                    ws,
                    RunOutcome::OutOfRounds,
                    format!("{reason}; the conductor's brain was not asked"),
                );
                return None;
            }
        };
        let run = ws.run.as_ref()?;
        let (situation, fingerprint) = self.situation(ws, &conductor, &trigger, run);
        let mut prompt = self.prompt(ws, &conductor, &situation);
        let attempt = if let Some((error, reply)) = retry {
            prompt.push_str(&format!(
                "\nYour previous reply could not be used: {error}.\nIt began:\n{}\n\
                 Reply again with exactly one JSON object as described above.\n",
                cut(reply, 1024).0
            ));
            2
        } else {
            1
        };
        let cwd = ws
            .agents
            .get(&conductor)
            .map_or_else(|| ws.team.dir.clone(), |rt| ws.team.dir.join(&rt.spec.cwd));
        let run = ws.run.as_mut()?;
        let call = call.unwrap_or_else(|| {
            run.brain.calls += 1;
            run.brain.calls
        });
        run.brain.in_flight = Some(call);
        runs::record(
            run,
            &RunRecord::Round {
                at_ms: now_ms(),
                round,
            },
        );
        runs::record(
            run,
            &RunRecord::BrainAsked {
                at_ms: now_ms(),
                call,
                attempt,
                trigger: trigger.kind().to_owned(),
                prompt: prompt.clone(),
            },
        );
        Some(Job {
            workspace: ws.workspace.id.clone(),
            run: run.id.clone(),
            conductor,
            argv,
            cwd,
            timeout,
            call,
            attempt,
            trigger,
            prompt,
            situation: fingerprint,
        })
    }

    /// Asks the brain, if the workspace's conductor has one and a run goes.
    pub(super) fn consult(self: &Arc<Self>, workspace: &str, trigger: Trigger) {
        if let Some(run) = lock(&self.registry)
            .workspaces
            .get_mut(workspace)
            .and_then(|ws| ws.run.as_mut())
        {
            run.brain.pending.push_back(trigger);
        }
        self.consult_next(workspace);
    }

    /// Asks the brain about the next trigger waiting, unless it is thinking
    /// already (then the trigger waits for that decision).
    pub(super) fn consult_next(self: &Arc<Self>, workspace: &str) {
        let job = {
            let mut registry = lock(&self.registry);
            let Some(ws) = registry.workspaces.get_mut(workspace) else {
                return;
            };
            let Some(run) = ws.run.as_mut() else {
                return;
            };
            if run.brain.in_flight.is_some() {
                return;
            }
            let Some(trigger) = run.brain.pending.pop_front() else {
                return;
            };
            if run.waiting_on_you && matches!(trigger, Trigger::Loop { .. }) {
                // *(wp23)* The person is being asked already: the loop
                // goes to them too.
                self.top_gave_up(ws, "the run already waits on you");
                return;
            }
            if run.waiting_on_you && matches!(trigger, Trigger::Human { .. }) {
                // The person's own message answers the wait (it was asked
                // again while their message waited for a decision).
                let _ = runs::resume(run, "user");
            } else if run.waiting_on_you {
                // The user is being waited on already: a report joins what
                // they are shown, and their next `send` resumes the run.
                if let Trigger::Report { from, text } = &trigger {
                    runs::record(
                        run,
                        &RunRecord::ToUser {
                            at_ms: now_ms(),
                            agent: from.clone(),
                            text: text.clone(),
                        },
                    );
                    let more = runs::to_user_question(from, text);
                    run.question = Some(match run.question.take() {
                        Some(question) => format!("{question}\nand {more}"),
                        None => more,
                    });
                }
                return;
            }
            self.prepare_call(ws, trigger, None, None)
        };
        self.publish_runs(workspace);
        if let Some(job) = job {
            let daemon = Arc::clone(self);
            spawn("brain", move || daemon.think(job));
        } else {
            self.publish_agents();
        }
    }

    pub(super) fn publish_runs(&self, workspace: &str) {
        self.bus.publish(pondlet_core::bus::Event::for_workspace(
            pondlet_core::bus::Topic::Runs,
            workspace.to_owned(),
        ));
    }

    /// The stall check: called when an agent's state changes and when a
    /// delivery ends. Cheap when there is no run or no brain.
    pub(super) fn stall_check(self: &Arc<Self>, workspace: &str) {
        self.wakes_conductor.fetch_add(1, Ordering::Relaxed);
        let stalled = {
            let registry = lock(&self.registry);
            let Some(ws) = registry.workspaces.get(workspace) else {
                return;
            };
            let Some(run) = ws.run.as_ref() else {
                return;
            };
            let Some(conductor) = ws.team.root.as_deref() else {
                return;
            };
            if brain_of(ws, conductor).is_none()
                || run.waiting_on_you
                || run.blocked
                // *(wp23)* A held run is not stalled: it waits on whoever
                // decides about the loop.
                || run.hold.is_some()
                || run.brain.in_flight.is_some()
                || !run.brain.pending.is_empty()
                || run.brain.stall_seen == Some(run.activity())
            {
                return;
            }
            let in_flight = ws
                .mail
                .all_mail()
                .any(|mail| mail.run.as_deref() == Some(&run.id) && mail.status.is_waiting());
            let now = now_ms();
            let quiet = ws.agents.iter().all(|(name, rt)| {
                if name == conductor || rt.run.is_none() {
                    return true;
                }
                let state = self
                    .states
                    .cell(&state_key(workspace, name))
                    .view_at(now)
                    .state;
                // A hooked agent that reported in a turn not yet ended has
                // something in flight: its wires (and, for a report to the
                // conductor, the brain) wait for that end.
                let turn_pending = rt.hooked && rt.turn_report.is_some();
                // An agent whose briefing is about to be typed is not quiet:
                // the brain is never asked about a situation the briefing is
                // still changing (while it is typed, `delivering` says so,
                // and in the turn after it, the agent's state). A briefing
                // that can never be typed (nothing tells when the agent's
                // prompt is free, and no opt-in) holds nothing up.
                let typeable = self
                    .states
                    .cell(&state_key(workspace, name))
                    .turn()
                    .last
                    .is_some()
                    || rt.spec.deliver == pondlet_core::Deliver::Unconfirmed;
                let briefing = typeable && super::briefing::waiting(ws, name).is_some();
                !rt.delivering
                    && !turn_pending
                    && !briefing
                    && matches!(state, AgentState::Idle | AgentState::Done)
            });
            !in_flight && quiet
        };
        if stalled {
            self.log(&format!(
                "{workspace}: the run has stalled (every agent idle, nothing in flight); \
                 asking the conductor's brain"
            ));
            self.consult(workspace, Trigger::Stalled);
        }
    }

    /// Ends the brain call of `run` in `workspace`, if one is in flight.
    pub(super) fn cancel_brain(&self, workspace: &str, run: &str) {
        let call = lock(&self.brains).get(workspace).cloned();
        if let Some(call) = call
            && call.run == run
        {
            call.kill();
            self.log(&format!(
                "{workspace}: {run} ended while its brain was thinking; the brain (pid {}) was ended",
                call.pid.load(Ordering::SeqCst)
            ));
        }
    }

    /// How many brain calls are still in flight (registered: about to start
    /// their process, waiting on it, or recording what it came to), for a
    /// stop to wait on after it ended them.
    pub(super) fn brain_calls_left(&self) -> impl Fn() -> usize + Send + 'static {
        let brains = Arc::clone(&self.brains);
        move || lock(&brains).len()
    }

    /// Ends every brain call (the daemon is stopping). `stopping` is set
    /// already, so no call starts a process after this sweep.
    pub(super) fn cancel_all_brains(&self) {
        let calls: Vec<Arc<Call>> = lock(&self.brains).values().cloned().collect();
        for call in calls {
            call.kill();
        }
    }

    /// One decision: a call, a second one if the first reply was unusable,
    /// then the decision applied. Runs on its own thread.
    fn think(self: Arc<Self>, mut job: Job) {
        // Whatever ends this thread - a decision, a dropped answer, a panic
        // - the run's `in_flight` does not stay set for this call: a stuck
        // one would keep the run from ever being consulted again.
        let mut guard = InFlight {
            daemon: Arc::clone(&self),
            workspace: job.workspace.clone(),
            run: job.run.clone(),
            call: job.call,
        };
        loop {
            guard.call = job.call;
            let started = Instant::now();
            // Held until this attempt's outcome is recorded and logged: a
            // stop waits for it, so what the run's record says is written
            // before the daemon exits.
            let (outcome, _registered) = self.run_brain(&job);
            let took_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let decision = match outcome.failure.clone() {
                Some(failure) => Err(failure),
                None => read_reply(&outcome.stdout),
            };
            let next = {
                let mut registry = lock(&self.registry);
                let Some(ws) = registry.workspaces.get_mut(&job.workspace) else {
                    return;
                };
                let current = ws
                    .run
                    .as_ref()
                    .is_some_and(|run| run.id == job.run && run.brain.in_flight == Some(job.call));
                if !current {
                    drop(registry);
                    self.log(&format!(
                        "{}: the brain's answer to call {} came after {} ended; dropped",
                        job.workspace, job.call, job.run
                    ));
                    return;
                }
                let Some(run) = ws.run.as_mut() else { return };
                if outcome.cut_short {
                    // Not an unusable reply: the daemon is stopping (a run
                    // that ended is not current, above). Asking again would
                    // start a brain the stop has already swept for.
                    let reason = outcome.failure.clone().unwrap_or_default();
                    runs::record(
                        run,
                        &RunRecord::BrainReplied {
                            at_ms: now_ms(),
                            call: job.call,
                            attempt: job.attempt,
                            reply: outcome.stdout.clone(),
                            ok: false,
                            error: Some(reason.clone()),
                            took_ms,
                        },
                    );
                    run.brain.in_flight = None;
                    drop(registry);
                    self.log(&format!(
                        "{}: brain call {} of {} was {reason}; it is not asked again",
                        job.workspace, job.call, job.run
                    ));
                    return;
                }
                runs::record(
                    run,
                    &RunRecord::BrainReplied {
                        at_ms: now_ms(),
                        call: job.call,
                        attempt: job.attempt,
                        reply: outcome.stdout.clone(),
                        ok: decision.is_ok(),
                        // The record names the file with the whole stderr.
                        error: decision
                            .as_ref()
                            .err()
                            .map(|error| match &outcome.stderr_file {
                                Some(path) => format!("{error} (its whole stderr: {path})"),
                                None => error.clone(),
                            }),
                        took_ms,
                    },
                );
                match decision {
                    Ok(decision) => {
                        let kicks = self.perform(ws, &job, &decision);
                        Next::Done(kicks)
                    }
                    Err(error) if job.attempt == 1 => {
                        self.log(&format!(
                            "{}: the brain's reply to call {} could not be used ({error}); asking again{}",
                            job.workspace,
                            job.call,
                            stderr_note(&outcome)
                        ));
                        match self.prepare_call(
                            ws,
                            job.trigger.clone(),
                            Some(job.call),
                            Some((&error, &outcome.stdout)),
                        ) {
                            Some(retry) => Next::Retry(Box::new(retry)),
                            None => {
                                if let Some(run) = ws.run.as_mut()
                                    && run.brain.in_flight == Some(job.call)
                                {
                                    run.brain.in_flight = None;
                                }
                                Next::Done(Vec::new())
                            }
                        }
                    }
                    Err(error) => {
                        if let Some(run) = ws.run.as_mut() {
                            let question = format!(
                                "the conductor's brain gave no usable reply twice ({error}); its \
                                 raw reply is in `{APP} run log`. Tell the conductor what to do \
                                 (`{APP} send {} <text>`), send a worker or a channel the next step, or \
                                 stop the run",
                                job.conductor
                            );
                            run.blocked = true;
                            run.waiting_on_you = true;
                            run.question = Some(question.clone());
                            run.brain.in_flight = None;
                            run.brain.pending.clear();
                            runs::record(
                                run,
                                &RunRecord::Asked {
                                    at_ms: now_ms(),
                                    question,
                                    blocked: true,
                                },
                            );
                        }
                        self.log(&format!(
                            "{}: {} is blocked: the brain's reply could not be used twice ({error}){}",
                            job.workspace,
                            job.run,
                            stderr_note(&outcome)
                        ));
                        // *(wp23)* A loop held for it goes to the person
                        // with the rest.
                        self.top_gave_up(ws, "the conductor's brain gave no usable reply twice");
                        Next::Done(Vec::new())
                    }
                }
            };
            match next {
                Next::Retry(retry) => {
                    self.publish_runs(&job.workspace);
                    job = *retry;
                }
                Next::Done(kicks) => {
                    self.finish_decision(&job.workspace, &kicks);
                    return;
                }
            }
        }
    }
}

/// A brain call in the daemon's registry of calls in flight, which a stop
/// sweeps and then waits on; dropping it takes the call out.
struct Registered {
    daemon: Arc<Daemon>,
    workspace: String,
    call: Arc<Call>,
}

impl Drop for Registered {
    fn drop(&mut self) {
        let mut brains = lock(&self.daemon.brains);
        if brains
            .get(&self.workspace)
            .is_some_and(|call| Arc::ptr_eq(call, &self.call))
        {
            brains.remove(&self.workspace);
        }
    }
}

/// [`Daemon::think`]'s promise that the run's `in_flight` is cleared for
/// its call however the thread ends. On the ordinary paths the decision has
/// cleared it already and this finds nothing to do.
struct InFlight {
    daemon: Arc<Daemon>,
    workspace: String,
    run: String,
    call: u32,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let cleared = {
            let mut registry = lock(&self.daemon.registry);
            registry
                .workspaces
                .get_mut(&self.workspace)
                .and_then(|ws| ws.run.as_mut())
                .filter(|run| run.id == self.run && run.brain.in_flight == Some(self.call))
                .map(|run| run.brain.in_flight = None)
                .is_some()
        };
        if cleared {
            self.daemon.log(&format!(
                "{}: brain call {} of {} ended without a decision{}; the run can be consulted again",
                self.workspace,
                self.call,
                self.run,
                if std::thread::panicking() {
                    " (its thread panicked)"
                } else {
                    ""
                }
            ));
        }
    }
}

impl Daemon {
    /// After a decision: kick whoever got mail, publish, and ask about the
    /// next report that waited, if any.
    fn finish_decision(self: &Arc<Self>, workspace: &str, kicks: &[Key]) {
        let pending = lock(&self.registry)
            .workspaces
            .get(workspace)
            .and_then(|ws| ws.run.as_ref())
            .is_some_and(|run| run.brain.in_flight.is_none() && !run.brain.pending.is_empty());
        self.publish_runs(workspace);
        self.publish_agents();
        self.changes.notify();
        for key in kicks {
            self.kick(key);
        }
        if pending {
            self.consult_next(workspace);
        } else {
            self.stall_check(workspace);
        }
    }

    /// Performs a decision's actions, under the lock. Returns the agents to
    /// kick.
    fn perform(&self, ws: &mut Ws, job: &Job, decision: &Decision) -> Vec<Key> {
        let actions: String = decision
            .acts
            .iter()
            .map(Act::json)
            .collect::<Vec<_>>()
            .join(",");
        let mut kicks = Vec::new();
        let Some(run) = ws.run.as_mut() else {
            return kicks;
        };
        run.brain.in_flight = None;
        if run.brain.last.as_ref() == Some(&(job.situation, actions.clone())) {
            self.end_run(
                ws,
                RunOutcome::OutOfRounds,
                "the conductor's brain made the same decision twice on an unchanged situation \
                 (the brain's loop guard)"
                    .to_owned(),
            );
            return kicks;
        }
        run.brain.last = Some((job.situation, actions));
        if let Some(why) = &decision.why {
            self.log(&format!(
                "{}: the conductor decides (call {}): {}",
                job.workspace,
                job.call,
                pondlet_core::state::one_line(why, 300)
            ));
        }
        let me = Scope::Agent(job.conductor.clone());
        let caller = Caller::Agent {
            workspace: job.workspace.clone(),
            agent: job.conductor.clone(),
        };
        let mut performed = 0;
        let mut sent = 0;
        let mut asked = None;
        let mut refused = Vec::new();
        for act in &decision.acts {
            let Some(run) = ws.run.as_ref() else {
                self.log(&format!(
                    "{}: {} ignored: the run had ended",
                    job.workspace,
                    act.json()
                ));
                continue;
            };
            let conducted = |run: &runs::RunRt, outcome: String| {
                runs::record(
                    run,
                    &RunRecord::Conducted {
                        at_ms: now_ms(),
                        call: job.call,
                        action: act.json(),
                        outcome,
                    },
                );
            };
            match act {
                Act::Send { to, message } => {
                    let (action, channel) = match to.strip_prefix('#') {
                        Some(channel) => (
                            Action::SendOn {
                                channel: channel.to_owned(),
                            },
                            Some(channel),
                        ),
                        None => (Action::Message { agent: to.clone() }, None),
                    };
                    if let Err(refusal) = may(&me, &action, &ws.topology) {
                        self.log_refusal(&caller, &action, &refusal);
                        conducted(run, format!("not performed: {refusal}"));
                        refused.push(format!("{to}: {refusal}"));
                        continue;
                    }
                    performed += 1;
                    sent += 1;
                    match channel {
                        Some(channel) => {
                            let listeners = super::topology::listeners(ws, channel, &job.conductor);
                            conducted(
                                run,
                                format!(
                                    "posted on #{channel} for {} listener(s){}",
                                    listeners.len(),
                                    if run.workflow.finish == channel {
                                        "; it is the workflow's finish"
                                    } else {
                                        ""
                                    }
                                ),
                            );
                            match self.post(ws, &job.conductor, channel, message) {
                                Ok(posted) => kicks.extend(
                                    posted
                                        .recipients
                                        .into_iter()
                                        .map(|r| (job.workspace.clone(), r.agent)),
                                ),
                                Err(error) => self.log(&format!(
                                    "{}: the conductor could not post on #{channel}: {}",
                                    job.workspace, error.message
                                )),
                            }
                        }
                        None => {
                            let mail = Mail {
                                id: 0,
                                to: to.clone(),
                                from: job.conductor.clone(),
                                via: Via::Direct,
                                text: message.clone(),
                                at_ms: now_ms(),
                                status: MailStatus::Undelivered,
                                status_at_ms: None,
                                note: None,
                                run: None,
                            };
                            conducted(run, format!("queued for {to}"));
                            match super::topology::queue(ws, mail) {
                                Ok(_) => kicks.push((job.workspace.clone(), to.clone())),
                                Err(error) => self.log(&format!(
                                    "{}: the conductor's message for {to} was not queued: {}",
                                    job.workspace, error.message
                                )),
                            }
                        }
                    }
                }
                Act::Finish { summary } => {
                    performed += 1;
                    conducted(run, "the run is finished".to_owned());
                    self.end_run(
                        ws,
                        RunOutcome::Finished,
                        format!(
                            "the conductor finished it: {}",
                            pondlet_core::state::one_line(summary, 300)
                        ),
                    );
                }
                Act::AskHuman { question } => {
                    performed += 1;
                    asked = Some(question.clone());
                    conducted(run, "the run waits on you".to_owned());
                    if let Some(run) = ws.run.as_mut() {
                        run.waiting_on_you = true;
                        run.question = Some(question.clone());
                        runs::record(
                            run,
                            &RunRecord::Asked {
                                at_ms: now_ms(),
                                question: question.clone(),
                                blocked: false,
                            },
                        );
                    }
                }
                Act::Wait => {
                    performed += 1;
                    conducted(run, "nothing done now (wait)".to_owned());
                }
            }
        }
        // *(wp23)* The run held for it on a loop: another instruction goes
        // on with it (the held message is dropped); anything else - a
        // question, a wait, only refusals - hands it to the person.
        let held_for_me = ws
            .run
            .as_ref()
            .and_then(|run| run.hold.as_ref())
            .is_some_and(|hold| hold.on == runs::On::Top(job.conductor.clone()));
        if held_for_me && matches!(job.trigger, Trigger::Loop { .. }) {
            if sent > 0 {
                runs::unhold(ws, &job.conductor, false);
                for name in ws.agents.keys() {
                    kicks.push((job.workspace.clone(), name.clone()));
                }
            } else {
                let why = match &asked {
                    Some(question) => format!(
                        "{} asked you: {}",
                        job.conductor,
                        pondlet_core::state::one_line(question, 300)
                    ),
                    None if performed == 0 => format!(
                        "{} asked only for what the rules refuse ({})",
                        job.conductor,
                        refused.join("; ")
                    ),
                    None => format!("{} did not act on it (it waited)", job.conductor),
                };
                self.top_gave_up(ws, &why);
            }
            if let Some(run) = ws.run.as_mut() {
                run.brain.stall_seen = Some(run.activity());
            }
            return kicks;
        }
        if let Some(run) = ws.run.as_mut() {
            if performed == 0 {
                // Everything it asked for was refused: nothing would move.
                let question = format!(
                    "the conductor's brain asked only for what the rules refuse ({}); send a \
                     worker or a channel the next step, or stop the run",
                    refused.join("; ")
                );
                run.waiting_on_you = true;
                run.question = Some(question.clone());
                runs::record(
                    run,
                    &RunRecord::Asked {
                        at_ms: now_ms(),
                        question,
                        blocked: false,
                    },
                );
            }
            run.brain.stall_seen = Some(run.activity());
        }
        kicks
    }

    /// Starts the brain, feeds it the prompt, reads its answer; ends its
    /// whole process tree when it is done, times out or is cancelled. The
    /// call stays registered (a stop waits for it) until the returned
    /// [`Registered`] is dropped, once its outcome is recorded.
    fn run_brain(self: &Arc<Self>, job: &Job) -> (BrainRun, Option<Registered>) {
        self.wakes_brain.fetch_add(1, Ordering::Relaxed);
        let call = Arc::new(Call {
            run: job.run.clone(),
            pid: AtomicU32::new(0),
            tree: Mutex::new(None),
            own: Mutex::new(None),
            cancelled: AtomicBool::new(false),
        });
        {
            // Under the lock `cancel_all_brains` sweeps with, after a stop
            // has set `stopping`: a call registered before the sweep is
            // ended by it, and one that comes after starts nothing.
            let mut brains = lock(&self.brains);
            if self.stopping.load(Ordering::SeqCst) {
                let run = BrainRun {
                    stdout: String::new(),
                    failure: Some("not started: the daemon is stopping".to_owned()),
                    cut_short: true,
                    stderr_file: None,
                };
                return (run, None);
            }
            brains.insert(job.workspace.clone(), Arc::clone(&call));
        }
        let registered = Registered {
            daemon: Arc::clone(self),
            workspace: job.workspace.clone(),
            call: Arc::clone(&call),
        };
        (self.run_process(job, &call), Some(registered))
    }

    fn run_process(&self, job: &Job, call: &Arc<Call>) -> BrainRun {
        let failed = |failure: String| BrainRun {
            stdout: String::new(),
            failure: Some(failure),
            cut_short: false,
            stderr_file: None,
        };
        let Some(program) = job.argv.first() else {
            return failed("the brain's argv is empty".to_owned());
        };
        // The only process the daemon starts besides an agent's terminal:
        // one per decision attempt (design 7 allows it; never per request).
        let mut command = std::process::Command::new(program);
        command
            .args(&job.argv[1..])
            .current_dir(&job.cwd)
            .env_remove(env_var("TOKEN"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window for a program started by a detached daemon.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Its own process group, so the whole tree can be ended.
            command.process_group(0);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return failed(format!("cannot start {program:?}: {error}")),
        };
        let pid = child.id();
        call.pid.store(pid, Ordering::SeqCst);
        self.pause_before_job_for_test(&format!("{}: the brain", job.workspace), pid);
        // Its own process, before anything else: the child is not reaped
        // until the waiter below has it, so the pid is still the brain's.
        #[cfg(unix)]
        let reaped = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        let own = OwnProcess::open(pid);
        #[cfg(unix)]
        let own = OwnProcess::open(pid, Arc::clone(&reaped));
        *lock(&call.own) = own;
        let adopted = if tree_fails_for_test() {
            Err(std::io::Error::other("made to fail (test hook)"))
        } else {
            ProcessTree::adopt(pid)
        };
        *lock(&call.tree) = match adopted {
            Ok(tree) => Some(tree),
            Err(error) => {
                // Said, not hidden: without its job the brain can outlive a
                // daemon that is killed outright.
                self.log(&format!(
                    "{}: the brain (pid {pid}) could not be put in a job of its own: {error}",
                    job.workspace
                ));
                None
            }
        };
        self.log(&format!(
            "{}: asking the conductor's brain (call {}, attempt {}, {}; pid {pid}, {} bytes on stdin)",
            job.workspace,
            job.call,
            job.attempt,
            job.trigger.kind(),
            job.prompt.len()
        ));
        if call.cancelled.load(Ordering::SeqCst) {
            call.kill();
        }
        // Every wait below has a deadline: the brain's process tree may be
        // missing (adoption failed) or a process it left behind may hold
        // its pipes open, and a wait without one would leave the run's
        // `in_flight` set for good - never consulted again.
        let stdin = child.stdin.take();
        let prompt = job.prompt.clone();
        // Not waited for: a brain that does not read its stdin, with a
        // process left behind holding it, would block this write for good.
        std::thread::spawn(move || {
            if let Some(mut stdin) = stdin {
                let _ = stdin.write_all(prompt.as_bytes());
            }
        });
        let (read_tx, read_rx) = std::sync::mpsc::channel::<()>();
        let out = Arc::new(Mutex::new((Vec::new(), false)));
        if let Some(mut stdout) = child.stdout.take() {
            let out = Arc::clone(&out);
            let done = read_tx.clone();
            std::thread::spawn(move || {
                let mut buffer = [0_u8; 16 * 1024];
                while let Ok(read) = stdout.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    let mut out = lock(&out);
                    let room = MAX_REPLY.saturating_sub(out.0.len());
                    out.0.extend_from_slice(&buffer[..read.min(room)]);
                    out.1 |= read > room;
                }
                let _ = done.send(());
            });
        } else {
            let _ = read_tx.send(());
        }
        let err = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let err = Arc::clone(&err);
            let done = read_tx.clone();
            std::thread::spawn(move || {
                let mut buffer = [0_u8; 4096];
                while let Ok(read) = stderr.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    let mut tail = lock(&err);
                    tail.extend_from_slice(&buffer[..read]);
                    let excess = tail.len().saturating_sub(MAX_REPLY);
                    tail.drain(..excess);
                }
                let _ = done.send(());
            });
        } else {
            let _ = read_tx.send(());
        }
        drop(read_tx);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        {
            #[cfg(unix)]
            let reaped = Arc::clone(&reaped);
            std::thread::spawn(move || {
                let status = child.wait();
                #[cfg(unix)]
                reaped.store(true, Ordering::SeqCst);
                let _ = done_tx.send(status);
            });
        }
        let mut abandoned = false;
        let (status, timed_out) = match done_rx.recv_timeout(job.timeout) {
            Ok(status) => (status.ok(), false),
            Err(_) => {
                call.kill();
                match done_rx.recv_timeout(KILL_GRACE) {
                    Ok(status) => (status.ok(), true),
                    Err(_) => {
                        abandoned = true;
                        self.log(&format!(
                            "{}: the brain (pid {pid}) was still running {} s after it was \
                             ended; abandoned",
                            job.workspace,
                            KILL_GRACE.as_secs()
                        ));
                        (None, true)
                    }
                }
            }
        };
        // Whatever it left running goes with it.
        if let Some(tree) = lock(&call.tree).take() {
            let _ = tree.kill();
        }
        // Its output: until both pipes end, or a short grace once it has
        // exited - a process it left behind can hold them open for good.
        let read_until = Instant::now()
            + if abandoned {
                Duration::ZERO
            } else {
                READ_GRACE
            };
        let mut ended = 0;
        while ended < 2 {
            let left = read_until.saturating_duration_since(Instant::now());
            match read_rx.recv_timeout(left) {
                Ok(()) => ended += 1,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    self.log(&format!(
                        "{}: the brain (pid {pid}) has exited but its output is still held \
                         open (by a process it left behind?); using what it wrote by then",
                        job.workspace
                    ));
                    break;
                }
            }
        }
        let (stdout, truncated) = std::mem::take(&mut *lock(&out));
        let stderr = std::mem::take(&mut *lock(&err));
        let mut stdout = String::from_utf8_lossy(&stdout).into_owned();
        if truncated {
            stdout.push_str(&format!("\n[cut at {} KiB]", MAX_REPLY / 1024));
        }
        let cut_short = call.cancelled.load(Ordering::SeqCst) && !timed_out;
        let failure = if cut_short {
            Some(
                if self.stopping.load(Ordering::SeqCst) {
                    "cut short: the daemon is stopping"
                } else {
                    "cut short: the run ended"
                }
                .to_owned(),
            )
        } else if timed_out {
            Some(format!(
                "no answer within {} s; the brain was ended",
                job.timeout.as_secs()
            ))
        } else {
            match status {
                Some(status) if status.success() => None,
                Some(status) => Some(format!(
                    "the brain exited with {}{}",
                    status
                        .code()
                        .map_or_else(|| "a signal".to_owned(), |code| format!("code {code}")),
                    last_line(&String::from_utf8_lossy(&stderr), STDERR_LINE)
                        .map(|line| format!(": {line}"))
                        .unwrap_or_default()
                )),
                None => Some("the brain's exit could not be read".to_owned()),
            }
        };
        // *(polish)* A failed call's whole stderr (its last 256 KiB) goes to
        // a file in the run's own folder; what is shown is one line.
        let stderr_file = if failure.is_some() && !stderr.iter().all(u8::is_ascii_whitespace) {
            let path = self
                .config_dir
                .join("workspaces")
                .join(&job.workspace)
                .join("runs")
                .join(&job.run)
                .join(format!("brain-{}-{}.stderr", job.call, job.attempt));
            match pondlet_core::fs_util::atomic_write(&path, &stderr) {
                Ok(()) => Some(path.to_string_lossy().into_owned()),
                Err(error) => {
                    self.log(&format!(
                        "{}: cannot keep the brain's stderr in {}: {error}",
                        job.workspace,
                        path.display()
                    ));
                    None
                }
            }
        } else {
            None
        };
        BrainRun {
            stdout,
            failure,
            cut_short,
            stderr_file,
        }
    }
}

/// What one brain process produced.
struct BrainRun {
    stdout: String,
    failure: Option<String>,
    /// The call was ended (or never started) because its run ended or the
    /// daemon is stopping: not an unusable reply, and never asked again.
    cut_short: bool,
    /// *(polish)* Where a failed call's whole stderr was kept.
    stderr_file: Option<String>,
}

/// "; its whole stderr: <path>" for the daemon's log, when one was kept.
fn stderr_note(outcome: &BrainRun) -> String {
    outcome
        .stderr_file
        .as_ref()
        .map(|path| format!("; its whole stderr: {path}"))
        .unwrap_or_default()
}

/// How wide the one line of a failed brain's stderr is, in characters.
const STDERR_LINE: usize = 160;

/// The last non-empty line of `text`, made one line and cut to `width`
/// characters (with `…` when cut): of a traceback, the error itself.
fn last_line(text: &str, width: usize) -> Option<String> {
    let line = text.lines().map(str::trim).rfind(|line| !line.is_empty())?;
    let mut kept = pondlet_core::state::one_line(line, width);
    if line.chars().count() > width {
        kept.pop();
        kept.push('…');
    }
    Some(kept)
}

/// What `think` does after a reply.
enum Next {
    Retry(Box<Job>),
    Done(Vec<Key>),
}

/// The one JSON object in a reply. Tolerated around it, in this order:
/// the whole reply is the object (surrounding whitespace aside); else the
/// reply has Markdown code fences (```` ``` ```` or ```` ```json ````) and
/// exactly one of the fenced blocks is a JSON object; else exactly one
/// balanced `{...}` in the text parses as a JSON object with an `actions`
/// key. Anything else - none, or more than one - is an error.
pub(crate) fn extract_object(reply: &str) -> Result<Value, String> {
    let trimmed = reply.trim();
    if trimmed.is_empty() {
        return Err("the reply is empty".to_owned());
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return if value.is_object() {
            Ok(value)
        } else {
            Err("the reply is JSON but not an object".to_owned())
        };
    }
    let fenced: Vec<Value> = fences(trimmed)
        .into_iter()
        .filter_map(|block| serde_json::from_str::<Value>(block.trim()).ok())
        .filter(Value::is_object)
        .collect();
    match fenced.len() {
        1 => return Ok(fenced.into_iter().next().unwrap_or_default()),
        0 => {}
        more => {
            return Err(format!(
                "the reply has {more} JSON objects in code fences, not one"
            ));
        }
    }
    let objects: Vec<Value> = balanced(trimmed)
        .into_iter()
        .filter_map(|span| serde_json::from_str::<Value>(span).ok())
        .filter(|value| value.get("actions").is_some())
        .collect();
    match objects.len() {
        1 => Ok(objects.into_iter().next().unwrap_or_default()),
        0 => Err("the reply holds no JSON object with \"actions\"".to_owned()),
        more => Err(format!(
            "the reply holds {more} JSON objects with \"actions\", not one"
        )),
    }
}

/// The contents of Markdown code fences.
fn fences(text: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("```") {
        let after = &rest[open + 3..];
        // The info string (`json`) runs to the end of the line.
        let Some(newline) = after.find('\n') else {
            break;
        };
        let body = &after[newline + 1..];
        let Some(close) = body.find("```") else {
            break;
        };
        blocks.push(&body[..close]);
        rest = &body[close + 3..];
    }
    blocks
}

/// Every top-level balanced `{...}` span, minding JSON strings.
fn balanced(text: &str) -> Vec<&str> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut depth = 0_usize;
    let mut start = 0;
    let mut in_string = false;
    let mut escaped = false;
    for (index, &byte) in bytes.iter().enumerate() {
        if in_string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' if depth > 0 => in_string = true,
            b'{' => {
                if depth == 0 {
                    start = index;
                }
                depth += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    spans.push(&text[start..=index]);
                }
            }
            _ => {}
        }
    }
    spans
}

fn text_field(value: &Value, action: &str, field: &str) -> Result<String, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("\"{action}\" must be an object"))?;
    if let Some(other) = object
        .keys()
        .find(|key| key.as_str() != field && !(action == "send" && key.as_str() == "to"))
    {
        return Err(format!("\"{action}\" has an unknown key \"{other}\""));
    }
    let text = object
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("\"{action}\" needs a string \"{field}\""))?;
    if text.trim().is_empty() {
        return Err(format!("\"{action}.{field}\" is empty"));
    }
    if text.len() > MAX_TEXT {
        return Err(format!(
            "\"{action}.{field}\" is longer than {} KiB",
            MAX_TEXT / 1024
        ));
    }
    Ok(text.to_owned())
}

/// A reply read and checked for shape (not yet for the scope rules).
fn read_reply(reply: &str) -> Result<Decision, String> {
    let value = extract_object(reply)?;
    let object = value.as_object().ok_or("the reply is not an object")?;
    if let Some(other) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "actions" | "why"))
    {
        return Err(format!(
            "unknown key \"{other}\"; the object has \"actions\" and \"why\""
        ));
    }
    let why = match object.get("why") {
        None | Some(Value::Null) => None,
        Some(Value::String(why)) => Some(why.clone()),
        Some(_) => return Err("\"why\" must be a string".to_owned()),
    };
    let actions = object
        .get("actions")
        .and_then(Value::as_array)
        .ok_or("\"actions\" must be an array")?;
    if actions.is_empty() {
        return Err("\"actions\" is empty; use {\"wait\":{}} to do nothing".to_owned());
    }
    if actions.len() > MAX_ACTIONS {
        return Err(format!("{} actions; at most {MAX_ACTIONS}", actions.len()));
    }
    let mut acts = Vec::new();
    for (index, action) in actions.iter().enumerate() {
        let object = action
            .as_object()
            .filter(|object| object.len() == 1)
            .ok_or_else(|| format!("action {} must be an object with one key", index + 1))?;
        let (kind, body) = object.iter().next().ok_or("an empty action")?;
        let act = match kind.as_str() {
            "send" => {
                let message = text_field(body, "send", "message")?;
                let to = body
                    .get("to")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|to| !to.is_empty())
                    .ok_or("\"send\" needs a string \"to\" (an agent or #channel)")?;
                Act::Send {
                    to: to.to_owned(),
                    message,
                }
            }
            "finish" => Act::Finish {
                summary: text_field(body, "finish", "summary")?,
            },
            "ask_human" => Act::AskHuman {
                question: text_field(body, "ask_human", "question")?,
            },
            "wait" => {
                if body.as_object().is_none_or(|object| !object.is_empty()) && !body.is_null() {
                    return Err("\"wait\" takes an empty object: {\"wait\":{}}".to_owned());
                }
                Act::Wait
            }
            other => {
                return Err(format!(
                    "unknown action \"{other}\"; the actions are send, finish, ask_human, wait"
                ));
            }
        };
        acts.push(act);
    }
    if let Some(index) = acts
        .iter()
        .position(|act| matches!(act, Act::Finish { .. }))
        && index + 1 != acts.len()
    {
        return Err("\"finish\" must be the last action".to_owned());
    }
    if acts.iter().any(|act| matches!(act, Act::Finish { .. }))
        && acts.iter().any(|act| matches!(act, Act::AskHuman { .. }))
    {
        return Err(
            "\"finish\" and \"ask_human\" in one decision contradict each other".to_owned(),
        );
    }
    Ok(Decision { acts, why })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_one_json_object_with_what_real_clis_put_around_it() {
        let plain = r#"{"actions":[{"wait":{}}],"why":"nothing yet"}"#;
        assert!(extract_object(plain).is_ok());
        let fenced = format!("Here is my decision:\n\n```json\n{plain}\n```\nGood luck.");
        assert_eq!(extract_object(&fenced).unwrap()["why"], "nothing yet");
        let bare_fence = format!("```\n{plain}\n```");
        assert!(extract_object(&bare_fence).is_ok());
        let prose = format!("I think {plain} is right. {{not json}}");
        assert!(extract_object(&prose).is_ok());
        // Braces inside strings do not confuse the scan.
        let tricky = r#"ok {"actions":[{"send":{"to":"dev","message":"fix } and {"}}]}"#;
        assert!(extract_object(tricky).is_ok());
        for bad in [
            "",
            "no json here",
            "[1, 2]",
            &format!("{plain}\n{plain}"),
            &format!("```json\n{plain}\n```\n```json\n{plain}\n```"),
        ] {
            assert!(extract_object(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_decision_is_checked_for_shape() {
        let ok = read_reply(
            r##"{"actions":[{"send":{"to":"dev","message":"fix it"}},{"send":{"to":"#review","message":"look"}},{"finish":{"summary":"done"}}],"why":"w"}"##,
        )
        .unwrap();
        assert_eq!(ok.acts.len(), 3);
        assert_eq!(ok.why.as_deref(), Some("w"));
        for (bad, needle) in [
            (r#"{"actions":[]}"#, "empty"),
            (
                r#"{"actions":[{"wait":{}},{"wait":{}},{"wait":{}},{"wait":{}}]}"#,
                "at most 3",
            ),
            (r#"{"actions":[{"dance":{}}]}"#, "unknown action"),
            (r#"{"actions":[{"send":{"to":"dev"}}]}"#, "message"),
            (r#"{"actions":[{"send":{"message":"x"}}]}"#, "\"to\""),
            (
                r#"{"actions":[{"send":{"to":"dev","message":"  "}}]}"#,
                "empty",
            ),
            (
                r#"{"actions":[{"finish":{"summary":"x"}},{"wait":{}}]}"#,
                "last",
            ),
            (
                r#"{"actions":[{"ask_human":{"question":"q"}},{"finish":{"summary":"x"}}]}"#,
                "contradict",
            ),
            (r#"{"actions":[{"wait":{}}],"mood":"ok"}"#, "unknown key"),
            (r#"{"actions":[{"wait":{},"send":{}}]}"#, "one key"),
        ] {
            let error = read_reply(bad).unwrap_err();
            assert!(error.contains(needle), "{bad}: {error}");
        }
    }

    #[test]
    fn text_is_cut_at_a_character_boundary() {
        let text = "é".repeat(10);
        let (kept, cut_off) = cut(&text, 5);
        assert!(cut_off);
        assert_eq!(kept, "éé");
        assert_eq!(cut("short", 10), ("short", false));
    }
}
