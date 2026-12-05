//! Workflow runs, as data: the id, how a run ends, and the records written
//! to `<config>/workspaces/<id>/runs/<run id>.jsonl`.
//!
//! Executing a run - posting the task, carrying it along wires and channels,
//! counting rounds, timing out - is the daemon's job. This module fixes the
//! shapes it writes, so the log is readable (`run log`) and stable from the
//! first run on.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::event_log::JsonlFile;
use crate::store::is_id;

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunOutcome {
    /// Something reached the workflow's `finish`.
    Finished,
    /// Stopped by the user or a privileged agent.
    Stopped,
    /// The workflow's `timeout` passed.
    TimedOut,
    /// The workflow's `max_rounds` were used up.
    OutOfRounds,
    /// An agent the run needed died.
    Failed,
}

impl RunOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Stopped => "stopped",
            Self::TimedOut => "timed-out",
            Self::OutOfRounds => "out-of-rounds",
            Self::Failed => "failed",
        }
    }
}

impl std::fmt::Display for RunOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(self.as_str())
    }
}

/// `run-` and eight lower-case Crockford characters, like a workspace id.
pub fn generate_run_id() -> String {
    format!("run-{}", &crate::store::generate_id()[3..])
}

/// Whether `id` has the shape of a run id. Checked before an id from a
/// client becomes a path.
pub fn is_run_id(id: &str) -> bool {
    id.strip_prefix("run-")
        .is_some_and(|suffix| is_id(&format!("ws-{suffix}")))
}

/// One line of a run log. `at_ms` is milliseconds since the unix epoch; an
/// agent or channel is written as a target: `name` or `#name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RunRecord {
    /// The first line.
    Started {
        at_ms: u64,
        run: String,
        workflow: String,
        task: String,
        /// Who started it: `user` or an agent's name.
        by: String,
    },
    /// A message was put in an agent's inbox or on a channel.
    Posted {
        at_ms: u64,
        to: String,
        from: Option<String>,
        text: String,
    },
    /// A message was typed into an agent's terminal.
    Delivered {
        at_ms: u64,
        agent: String,
        from: Option<String>,
    },
    /// An agent finished a turn and handed a report up.
    Reported {
        at_ms: u64,
        agent: String,
        text: String,
    },
    /// A wire carried a report.
    WireFired {
        at_ms: u64,
        from: String,
        to: String,
    },
    /// A wire had nothing to carry and did not fire.
    WireSkipped {
        at_ms: u64,
        from: String,
        to: String,
        reason: String,
    },
    /// A new round began (counted against `max_rounds`).
    Round { at_ms: u64, round: u32 },
    /// A report no wire routes went to the user: the run waits on them.
    ToUser {
        at_ms: u64,
        agent: String,
        text: String,
    },
    /// *(step 5)* The conductor's brain was asked: the whole prompt as it
    /// went to the brain's stdin, so a run can be replayed from its log.
    /// `trigger` is `report` (a report no wire routes) or `stalled`.
    BrainAsked {
        at_ms: u64,
        call: u32,
        attempt: u32,
        trigger: String,
        prompt: String,
    },
    /// *(step 5)* What the brain answered (stdout, capped), and whether it
    /// was a valid decision; `error` says why not.
    BrainReplied {
        at_ms: u64,
        call: u32,
        attempt: u32,
        reply: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        took_ms: u64,
    },
    /// *(step 5)* One action of a decision: performed, or refused (with the
    /// rule), or ignored. `action` is the action as JSON.
    Conducted {
        at_ms: u64,
        call: u32,
        action: String,
        outcome: String,
    },
    /// *(step 5)* The run waits on the user: the conductor asked a question
    /// (`ask_human`), or its brain failed twice (`blocked`).
    Asked {
        at_ms: u64,
        question: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        blocked: bool,
    },
    /// *(step 5)* The user answered (sent something): the run goes on.
    Resumed { at_ms: u64, by: String },
    /// The last line.
    Ended {
        at_ms: u64,
        outcome: RunOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// The deterministic half of a run's bookkeeping (design 6.3, 6.4): rounds
/// counted against `max_rounds` (a round is one delivery that was typed),
/// the loop guard (the same text from the same sender typed into the same
/// agent twice; what the user sent is never checked), and the wall clock.
///
/// A delivery is asked about before it is typed ([`RunLimits::reserve`]),
/// which holds its round, and counted once it was typed
/// ([`RunLimits::commit`]); one that could not be typed gives its round back
/// ([`RunLimits::release`]) and is retried later as if it had never been
/// tried: one round in all, and never a loop on its own text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunLimits {
    pub max_rounds: Option<u32>,
    /// Milliseconds since the epoch; `None` for no timeout.
    pub deadline_ms: Option<u64>,
    /// Rounds used: deliveries typed and brain calls made.
    pub rounds: u32,
    /// Deliveries reserved and not yet committed or released.
    in_flight: u32,
    /// (sender, recipient, text hash) of every text typed in this run.
    delivered: std::collections::BTreeSet<GuardKey>,
}

/// The loop guard's key: (sender, recipient, text hash).
type GuardKey = (String, String, u64);

/// One part of a delivery, as the loop guard sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part<'a> {
    /// Who sent it; `None` for the user, whose messages are never a loop
    /// and are not checked.
    pub from: Option<&'a str>,
    pub text: &'a str,
}

/// A delivery's claim on a round, from [`RunLimits::reserve`] until it is
/// committed or released.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a reservation is committed once typed, or released"]
pub struct Reservation {
    keys: Vec<GuardKey>,
}

impl RunLimits {
    pub fn new(max_rounds: Option<u32>, deadline_ms: Option<u64>) -> Self {
        Self {
            max_rounds,
            deadline_ms,
            rounds: 0,
            in_flight: 0,
            delivered: std::collections::BTreeSet::new(),
        }
    }

    fn rounds_left(&self) -> Result<(), String> {
        match self.max_rounds {
            Some(max) if self.rounds.saturating_add(self.in_flight) >= max => {
                Err(format!("all {max} round(s) are used"))
            }
            _ => Ok(()),
        }
    }

    /// Asked before a delivery of `parts` to `agent` is typed: holds a round
    /// for it, or says why the run must end instead (`out-of-rounds`, with
    /// the reason). Nothing is recorded against the loop guard until
    /// [`RunLimits::commit`].
    pub fn reserve(&mut self, agent: &str, parts: &[Part<'_>]) -> Result<Reservation, String> {
        self.rounds_left()?;
        let mut keys = Vec::new();
        for part in parts {
            let Some(from) = part.from else {
                continue;
            };
            let key = (from.to_owned(), agent.to_owned(), text_hash(part.text));
            if self.delivered.contains(&key) {
                return Err(format!(
                    "'{from}' sent '{agent}' the same text twice (the loop guard)"
                ));
            }
            keys.push(key);
        }
        self.in_flight += 1;
        Ok(Reservation { keys })
    }

    /// The reserved delivery was typed: its round is counted and its texts
    /// recorded. Returns the round's number.
    pub fn commit(&mut self, reservation: Reservation) -> u32 {
        self.in_flight = self.in_flight.saturating_sub(1);
        self.delivered.extend(reservation.keys);
        self.rounds += 1;
        self.rounds
    }

    /// The reserved delivery was not typed: its round is given back.
    pub fn release(&mut self, reservation: Reservation) {
        drop(reservation);
        self.in_flight = self.in_flight.saturating_sub(1);
    }

    /// [`RunLimits::reserve`] and [`RunLimits::commit`] at once: a delivery
    /// known to be typed.
    pub fn deliver(&mut self, agent: &str, parts: &[Part<'_>]) -> Result<u32, String> {
        let reservation = self.reserve(agent, parts)?;
        Ok(self.commit(reservation))
    }

    /// *(step 5)* Asked before a brain call: a call is a round too.
    pub fn spend(&mut self) -> Result<u32, String> {
        self.rounds_left()?;
        self.rounds += 1;
        Ok(self.rounds)
    }

    /// Whether the timeout has passed at `now_ms`.
    pub fn timed_out(&self, now_ms: u64) -> bool {
        self.deadline_ms.is_some_and(|deadline| now_ms >= deadline)
    }
}

/// FNV-1a of the text with its whitespace normalised, so a re-typed copy
/// that differs only in spacing still counts as the same.
fn text_hash(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for word in text.split_whitespace() {
        for byte in word.bytes().chain(std::iter::once(b' ')) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// Where a run's log lives. Refuses ids of the wrong shape.
pub fn run_log_path(config_dir: &Path, workspace: &str, run: &str) -> io::Result<PathBuf> {
    if !is_id(workspace) || !is_run_id(run) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("'{workspace}' / '{run}' is not a workspace id and a run id"),
        ));
    }
    Ok(config_dir
        .join("workspaces")
        .join(workspace)
        .join("runs")
        .join(format!("{run}.jsonl")))
}

/// A run's log file. Never rotated: a run's trail is read whole.
pub fn run_log(config_dir: &Path, workspace: &str, run: &str) -> io::Result<JsonlFile> {
    Ok(JsonlFile::new(
        run_log_path(config_dir, workspace, run)?,
        u64::MAX,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes_have_the_designed_names() {
        let all = [
            RunOutcome::Finished,
            RunOutcome::Stopped,
            RunOutcome::TimedOut,
            RunOutcome::OutOfRounds,
            RunOutcome::Failed,
        ];
        let names: Vec<String> = all
            .iter()
            .map(|outcome| serde_json::to_string(outcome).unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "\"finished\"",
                "\"stopped\"",
                "\"timed-out\"",
                "\"out-of-rounds\"",
                "\"failed\""
            ]
        );
        for outcome in all {
            assert_eq!(
                format!("\"{outcome}\""),
                serde_json::to_string(&outcome).unwrap()
            );
        }
    }

    fn from<'a>(sender: &'a str, text: &'a str) -> Part<'a> {
        Part {
            from: Some(sender),
            text,
        }
    }

    fn user(text: &str) -> Part<'_> {
        Part { from: None, text }
    }

    #[test]
    fn rounds_the_loop_guard_and_the_clock() {
        let mut limits = RunLimits::new(Some(2), Some(1_000));
        assert_eq!(limits.deliver("dev", &[from("lead", "fix it")]), Ok(1));
        // The same text to another agent is fine; to the same one from the
        // same sender, a loop.
        let looped = limits
            .deliver("dev", &[from("lead", "fix   it")])
            .unwrap_err();
        assert!(looped.contains("loop guard"), "{looped}");
        assert!(
            looped.contains("'lead'") && looped.contains("'dev'"),
            "{looped}"
        );
        assert_eq!(limits.deliver("reviewer", &[from("lead", "fix it")]), Ok(2));
        let out = limits.deliver("dev", &[from("lead", "new")]).unwrap_err();
        assert!(out.contains("2 round"), "{out}");
        assert!(!limits.timed_out(999));
        assert!(limits.timed_out(1_000));
        let mut unlimited = RunLimits::new(None, None);
        for round in 1..=50 {
            let text = round.to_string();
            assert_eq!(unlimited.deliver("dev", &[from("lead", &text)]), Ok(round));
        }
        assert!(!unlimited.timed_out(u64::MAX));
        let mut brain = RunLimits::new(Some(2), None);
        assert_eq!(brain.deliver("dev", &[from("lead", "x")]), Ok(1));
        assert_eq!(brain.spend(), Ok(2));
        assert!(brain.spend().unwrap_err().contains("2 round"));
    }

    #[test]
    fn two_senders_with_the_same_text_are_not_a_loop() {
        // Two workers each tell their lead "done", in different turns.
        let mut limits = RunLimits::new(Some(10), None);
        assert_eq!(limits.deliver("lead", &[from("dev", "done")]), Ok(1));
        assert_eq!(limits.deliver("lead", &[from("qa", "done")]), Ok(2));
        // The same sender again is.
        let looped = limits.deliver("lead", &[from("dev", "done")]).unwrap_err();
        assert!(looped.contains("loop guard"), "{looped}");
    }

    #[test]
    fn what_the_user_sends_is_never_a_loop() {
        let mut limits = RunLimits::new(Some(10), None);
        assert_eq!(limits.deliver("dev", &[user("continue")]), Ok(1));
        assert_eq!(limits.deliver("dev", &[user("continue")]), Ok(2));
        // Still a round each, and mixed with an agent's part the agent's
        // part is still guarded.
        assert_eq!(
            limits.deliver("dev", &[user("continue"), from("lead", "go")]),
            Ok(3)
        );
        assert!(
            limits
                .deliver("dev", &[user("continue"), from("lead", "go")])
                .is_err()
        );
    }

    #[test]
    fn a_failed_delivery_retried_costs_one_round_and_is_no_loop() {
        let mut limits = RunLimits::new(Some(2), None);
        let first = limits.reserve("lead", &[from("dev", "done")]).unwrap();
        // Typing failed: given back.
        limits.release(first);
        assert_eq!(limits.rounds, 0);
        // The retry is not a loop on its own text, and is round 1.
        let retry = limits.reserve("lead", &[from("dev", "done")]).unwrap();
        assert_eq!(limits.commit(retry), 1);
        assert_eq!(limits.rounds, 1);
        // A round held by a delivery in flight counts against the limit,
        // so two at once cannot pass it.
        let held = limits.reserve("qa", &[from("dev", "a")]).unwrap();
        let over = limits.reserve("rev", &[from("dev", "b")]).unwrap_err();
        assert!(over.contains("2 round"), "{over}");
        assert_eq!(limits.commit(held), 2);
    }

    #[test]
    fn run_ids_are_shaped_and_confined() {
        let id = generate_run_id();
        assert!(is_run_id(&id), "{id}");
        assert_eq!(id.len(), 12);
        assert!(!is_run_id("run-../../x"));
        assert!(!is_run_id("ws-abcdefgh"));
        let temp = tempfile::tempdir().unwrap();
        assert!(run_log_path(temp.path(), "ws-7qk2m9xb", "../x").is_err());
        assert_eq!(
            run_log_path(temp.path(), "ws-7qk2m9xb", &id).unwrap(),
            temp.path()
                .join("workspaces")
                .join("ws-7qk2m9xb")
                .join("runs")
                .join(format!("{id}.jsonl"))
        );
    }

    #[test]
    fn a_run_log_round_trips_one_record_per_line() {
        let temp = tempfile::tempdir().unwrap();
        let id = generate_run_id();
        let log = run_log(temp.path(), "ws-7qk2m9xb", &id).unwrap();
        let records = vec![
            RunRecord::Started {
                at_ms: 1,
                run: id.clone(),
                workflow: "review".into(),
                task: "fix the bug".into(),
                by: "user".into(),
            },
            RunRecord::Posted {
                at_ms: 2,
                to: "#tasks".into(),
                from: None,
                text: "fix the bug".into(),
            },
            RunRecord::WireSkipped {
                at_ms: 3,
                from: "developer".into(),
                to: "#review".into(),
                reason: "no report".into(),
            },
            RunRecord::Ended {
                at_ms: 4,
                outcome: RunOutcome::OutOfRounds,
                reason: None,
            },
        ];
        for record in &records {
            log.append(record).unwrap();
        }
        assert_eq!(log.read::<RunRecord>().unwrap(), records);
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert_eq!(text.lines().count(), 4);
        assert!(text.lines().last().unwrap().contains(r#""kind":"ended""#));
        assert!(text.contains(r#""outcome":"out-of-rounds""#));
    }
}
