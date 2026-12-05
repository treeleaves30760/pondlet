//! The delivery rule at run time (design 6.2): the gate is evaluated when
//! something it depends on changes, and an open gate starts one delivery,
//! on a thread of its own, that writes, submits and confirms.
//!
//! What wakes the gate: mail arriving, an authoritative state change, a
//! delivery finishing, and the clock - only at a time the gate itself asked
//! for (the end of the 800 ms quiet period). With mail waiting for a busy
//! agent nothing runs at all until the agent says it is free. And, for an
//! agent judged by its terminal's activity alone, its output while its gate
//! is closed with no clock time asked for (`output_kick`).

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use pondlet_core::delivery::{
    CONFIRM_MS, Compose, Echo, Gate, GateInput, NOT_READY_MS, NOT_SEEN_MS, SEEN_MAX_MS,
    SEEN_QUIET_MS, coalesce, compose, gate, read_pointer, sanitize,
};
use pondlet_core::mail::{Mail, MailStatus};
use pondlet_core::run::{Part, Refused, Reservation};
use pondlet_core::{AgentState, Deliver, RunOutcome, RunRecord, Source, StateView, now_ms};

use super::{AgentRt, Daemon, Key, Ordering, StuckWake, lock, spawn, state_key};

/// A generation counter and a condition variable: waiters sleep until
/// something changed, then look again. Nothing polls.
#[derive(Default)]
pub(super) struct Notifier {
    generation: Mutex<u64>,
    ready: Condvar,
}

impl Notifier {
    pub(super) fn notify(&self) {
        *lock(&self.generation) += 1;
        self.ready.notify_all();
    }

    /// Waits until `done` holds or `deadline` passes; `done` is looked at
    /// once at the start and once after each change, never under the lock.
    pub(super) fn wait_until(&self, deadline: Instant, mut done: impl FnMut() -> bool) -> bool {
        loop {
            let seen = *lock(&self.generation);
            if done() {
                return true;
            }
            let mut generation = lock(&self.generation);
            while *generation == seen {
                let now = Instant::now();
                if now >= deadline {
                    drop(generation);
                    return done();
                }
                generation = self
                    .ready
                    .wait_timeout(generation, deadline - now)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
            }
        }
    }
}

/// Everything one delivery needs, taken under the registry lock.
struct Prepared {
    terminal: pondlet_core::TerminalId,
    modes: Arc<super::Modes>,
    parts: Vec<Mail>,
    text: String,
    /// The agent has an authoritative source that can confirm.
    confirmable: bool,
    /// It is the agent's briefing, typed alone (design 6.2).
    briefing: bool,
    /// *(wp22a)* The gate opened on the activity source alone (`deliver =
    /// "unconfirmed"`, no hook or OSC 7501 has spoken): output after the
    /// text went in is its echo unless it outlasts the echo wait.
    activity_only: bool,
    /// The terminal's last output when the gate opened.
    output_at_gate_ms: u64,
    /// The run's round this delivery holds, if it carries the run's mail.
    round: Option<RoundClaim>,
}

/// A delivery's round in a run (design 6.4): held from step 2, counted -
/// with the loop guard's record and the run log's `round` and `delivered`
/// lines - once the text was typed, given back when it could not be, so a
/// retry costs one round in all and is never a loop on its own text.
struct RoundClaim {
    run: String,
    reservation: Reservation,
    /// The sender of each of the run's messages in the delivery.
    senders: Vec<String>,
}

impl Daemon {
    /// The gate's inputs for one agent.
    fn gate_input(&self, key: &Key, rt: &AgentRt) -> GateInput {
        let cell = self.states.cell(&state_key(&key.0, &key.1));
        let now = now_ms();
        let view = cell.view_at(now);
        let turn = cell.turn();
        let (last_output_ms, last_typed_ms) = rt.run.as_ref().map_or((0, 0), |run| {
            (
                // *(wp22a)* The terminal's watcher and the activity source
                // are two threads: whichever saw the output first counts,
                // so a gate looked at on an activity observation never
                // reads an output older than the one that woke it.
                run.modes
                    .last_output_ms
                    .load(Ordering::SeqCst)
                    .max(cell.last_output_ms()),
                run.modes.last_typed_ms.load(Ordering::SeqCst),
            )
        });
        // *(wp22a)* With the activity source alone, "nothing typed since its
        // last output" is decided by order, not by two times that can be
        // the same millisecond (Enter and the shell's echo of it).
        let last_typed_ms = match rt.run.as_ref() {
            Some(run)
                if turn.last.is_none()
                    && last_typed_ms >= last_output_ms
                    && last_output_ms > 0
                    && run.modes.output_since_typed.load(Ordering::SeqCst) =>
            {
                last_output_ms - 1
            }
            _ => last_typed_ms,
        };
        GateInput {
            now_ms: now,
            running: rt.run.is_some(),
            state: view.state,
            source: view.source,
            turn: turn.last,
            ready_once: turn.ready_once,
            deliver: rt.spec.deliver,
            last_output_ms,
            last_typed_ms,
            bracketed_paste: rt
                .run
                .as_ref()
                .is_some_and(|run| run.modes.bracketed_paste.load(Ordering::SeqCst)),
        }
    }

    /// Looks at one agent's gate, if it has mail waiting: starts a delivery,
    /// asks the clock to come back, or notes why not.
    pub(super) fn kick(self: &Arc<Self>, key: &Key) {
        let decision = {
            let mut registry = lock(&self.registry);
            let Some(ws) = registry.workspaces.get_mut(&key.0) else {
                return;
            };
            // *(wp23)* A run the loop guard held types nothing of its own
            // but into the top agent it waits on.
            let held = runs::held_for(ws, &key.1);
            let is_held = |mail: &Mail| held.is_some() && mail.run == held;
            let waiting = ws
                .mail
                .inbox(&key.1)
                .any(|mail| mail.status == MailStatus::Undelivered && !is_held(mail));
            let input = match ws.agents.get(&key.1) {
                Some(rt) if waiting && !rt.delivering => self.gate_input(key, rt),
                Some(_) => {
                    let note = ws
                        .mail
                        .inbox(&key.1)
                        .any(|mail| mail.status == MailStatus::Undelivered && is_held(mail))
                        .then(|| "the run is held (the loop guard); it waits".to_owned());
                    if !waiting && let Some(rt) = ws.agents.get_mut(&key.1) {
                        rt.gate = note;
                        rt.not_ready = None;
                    }
                    return;
                }
                None => return,
            };
            self.wakes_gate.fetch_add(1, Ordering::Relaxed);
            let mut decision = gate(&input);
            let Some(rt) = ws.agents.get_mut(&key.1) else {
                return;
            };
            let before = (rt.gate.clone(), rt.not_ready.clone());
            // *(step 17)* Hooks installed and never heard from: the gate is
            // closed because nothing says the prompt is free, and after
            // `NOT_READY_MS` the person is told why it may not be (design
            // 6.2). The clock comes back at that time; nothing polls.
            let mut ready_wake = None;
            rt.not_ready = None;
            if let (Gate::Closed { why }, Some(run), Some(hooks)) =
                (&mut decision, rt.run.as_ref(), rt.hooks.as_ref())
                && hooks.installed
                && !hooks.heard
                && input.turn.is_none()
            {
                let at = run.started_ms + NOT_READY_MS;
                if input.now_ms < at {
                    *why = "waiting for its hooks to say it is ready (not heard from since it \
                            started)"
                        .to_owned();
                    ready_wake = Some(at);
                } else {
                    let codex = hooks.tool.as_deref() == Some(crate::hooks::codex::TOOL);
                    let text = format!(
                        "the agent has not said it is ready; it may be showing a question: \
                         `{app} attach {agent}`{}",
                        if codex {
                            ". (Codex says nothing until a turn ends: with deliver = \
                             \"unconfirmed\" its first message is typed once its screen is quiet)"
                        } else {
                            ""
                        },
                        app = pondlet_core::APP,
                        agent = key.1,
                    );
                    *why = text.clone();
                    rt.not_ready = Some(text);
                }
            }
            // *(wp22a)* A gate on the activity source alone that output can
            // open ("it has drawn nothing yet", "something was typed into it
            // since its last output") is looked at again on the terminal's
            // next output (`watch`), which is no authoritative change.
            let armed = match (&decision, rt.run.as_ref()) {
                (Gate::Closed { .. }, Some(run))
                    if input.turn.is_none()
                        && input.deliver == Deliver::Unconfirmed
                        && !matches!(input.state, AgentState::Working | AgentState::Blocked) =>
                {
                    Some((Arc::clone(&run.modes), input.last_output_ms))
                }
                _ => None,
            };
            match &decision {
                Gate::Open => {
                    rt.delivering = true;
                    rt.gate = Some("typing it now".to_owned());
                }
                Gate::WaitUntil { why, .. } | Gate::Closed { why } => rt.gate = Some(why.clone()),
            }
            let changed = before != (rt.gate.clone(), rt.not_ready.clone());
            (decision, changed, armed, ready_wake)
        };
        let (decision, changed, armed, ready_wake) = decision;
        if let Some((modes, seen)) = armed {
            modes.kick_on_output.store(true, Ordering::SeqCst);
            // Output that came between reading the gate's input and arming
            // it would wake nothing: look again now.
            if modes.last_output_ms.load(Ordering::SeqCst) > seen
                && modes.kick_on_output.swap(false, Ordering::SeqCst)
            {
                self.kick(key);
                return;
            }
        }
        match decision {
            Gate::Open => {
                lock(&self.gate_due).remove(key);
                let daemon = Arc::clone(self);
                let key = key.clone();
                spawn("deliver", move || daemon.deliver(&key));
            }
            Gate::WaitUntil { at_ms, .. } => {
                lock(&self.gate_due).insert(key.clone(), at_ms);
                self.clock.wake_at(at_ms);
            }
            Gate::Closed { .. } => {
                lock(&self.gate_due).remove(key);
            }
        }
        if let Some(at) = ready_wake {
            lock(&self.gate_due).insert(key.clone(), at);
            self.clock.wake_at(at);
        }
        if changed {
            self.publish_agents();
        }
    }

    /// *(wp22a)* The terminal of `terminal` printed while its gate was
    /// armed by [`Daemon::kick`]: the gate is looked at again. Costs the
    /// output path one atomic swap per chunk, and this only once per arming.
    pub(super) fn output_kick(self: &Arc<Self>, terminal: &pondlet_core::TerminalId) {
        let key = lock(&self.registry).terminals.get(terminal).cloned();
        if let Some(key) = key {
            self.kick(&key);
        }
    }

    /// The clock's part: gates that asked to be looked at by now.
    pub(super) fn gates_due(self: &Arc<Self>, now: u64) {
        let due: Vec<Key> = {
            let mut gates = lock(&self.gate_due);
            let due: Vec<Key> = gates
                .iter()
                .filter(|(_, at)| **at <= now)
                .map(|(key, _)| key.clone())
                .collect();
            for key in &due {
                gates.remove(key);
            }
            if let Some(next) = gates.values().min() {
                self.clock.wake_at(*next);
            }
            due
        };
        for key in due {
            self.kick(&key);
        }
    }

    /// One delivery, then a look at the gate again (more mail may have come).
    fn deliver(self: &Arc<Self>, key: &Key) {
        self.deliver_once(key);
        if let Some(rt) = lock(&self.registry)
            .workspaces
            .get_mut(&key.0)
            .and_then(|ws| ws.agents.get_mut(&key.1))
        {
            rt.delivering = false;
            rt.gate = None;
        }
        self.publish_agents();
        self.kick(key);
        // *(step 5)* A delivery ending is the other moment a run can be seen
        // to have stalled.
        self.stall_check(&key.0);
    }

    /// Steps 1 to 5 for whatever is waiting now.
    fn deliver_once(self: &Arc<Self>, key: &Key) {
        let prepared = match self.prepare(key) {
            Ok(prepared) => prepared,
            Err(None) => return,
            // *(wp23)* The loop guard held the run: tell whom it waits on.
            Err(Some(followup)) => {
                self.publish_runs(&key.0);
                match followup {
                    runs::Followup::Nothing => {}
                    runs::Followup::Kick(top) => self.kick(&top),
                    runs::Followup::Consult => self.consult_next(&key.0),
                }
                return;
            }
        };
        let ids: Vec<u64> = prepared.parts.iter().map(|mail| mail.id).collect();
        let cell = self.states.cell(&state_key(&key.0, &key.1));

        // Step 3: write. *(step 17)* The agent's screen is followed from
        // before the text goes in, so its showing the text can be told from
        // what was there already.
        let bracketed = prepared.modes.bracketed_paste.load(Ordering::SeqCst);
        let (bytes, typed) = match compose(&prepared.text, bracketed) {
            Compose::Inline(bytes) => (bytes, sanitize(&prepared.text)),
            Compose::ViaFile => match self.write_mail_file(key, &ids, &prepared.text) {
                Ok(path) => {
                    let pointer = read_pointer(&path);
                    match compose(&pointer, bracketed) {
                        Compose::Inline(bytes) => (bytes, pointer),
                        Compose::ViaFile => (path.clone().into_bytes(), path),
                    }
                }
                Err(error) => {
                    self.end_round(key, prepared.round, false);
                    self.settle(
                        key,
                        &ids,
                        MailStatus::Undelivered,
                        Some(format!("could not write it to a file: {error}")),
                    );
                    return;
                }
            },
        };
        let Some(mut watch) = Watch::start(&self.backend, &prepared.terminal, &typed) else {
            self.end_round(key, prepared.round, false);
            self.settle(
                key,
                &ids,
                MailStatus::Undelivered,
                Some("its terminal could not be followed".to_owned()),
            );
            return;
        };
        // *(wp22a)* Output between the gate opening and the text going in
        // cannot be the echo of it.
        let output_before_text =
            prepared.modes.last_output_ms.load(Ordering::SeqCst) > prepared.output_at_gate_ms;
        // Steps 3 and 4 are one unit with respect to every other writer to
        // this terminal: what a person or `send --raw` types between the
        // paste and the Enter is held and written after the Enter.
        let unit = match prepared
            .modes
            .begin_delivery(&self.backend, &prepared.terminal, &bytes)
        {
            Ok(unit) => unit,
            Err(error) => {
                self.end_round(key, prepared.round, false);
                self.settle(
                    key,
                    &ids,
                    MailStatus::Undelivered,
                    Some(format!("could not type it: {error}")),
                );
                return;
            }
        };
        let typed_ms = prepared.modes.last_typed_ms.load(Ordering::SeqCst);
        // The text is in the terminal: the run's round is spent, whatever
        // happens to the Enter (a message is never typed twice).
        self.end_round(key, prepared.round, true);

        // Step 4: submit - only once the screen shows the text, and its
        // output has then paused (`settled`), counted from its own output.
        let shown = watch.until_seen(&self.backend, &prepared.terminal, NOT_SEEN_MS);
        // When the text showed, for the log: what step 4 waited for.
        let mut shown_ms = now_ms();
        let entered = match shown {
            Shown::Seen => {
                let settled = watch.pause(&self.backend, &prepared.terminal);
                // Step 6 again: whatever it is doing now, Enter is not
                // pressed into a program that turned busy or blocked while
                // the text went in.
                if let Some(why) = turned_busy(
                    prepared.activity_only,
                    &cell.view(),
                    settled,
                    output_before_text,
                ) {
                    drop(unit);
                    self.settle(
                        key,
                        &ids,
                        MailStatus::Unconfirmed,
                        Some(format!(
                            "the text was typed, but {why} before Enter; Enter was not pressed"
                        )),
                    );
                    return;
                }
                // From the Enter on, a report from the agent settles these
                // (see `topology::hand_up`), so they are marked before it.
                self.mark_submitted(key, &ids, prepared.briefing);
                let entered = now_ms();
                if let Err(error) = unit.finish(true) {
                    self.end_briefing_mark(key);
                    self.settle(
                        key,
                        &ids,
                        MailStatus::Unconfirmed,
                        Some(format!("the text was typed but Enter failed: {error}")),
                    );
                    return;
                }
                entered
            }
            Shown::Ended => {
                drop(unit);
                self.settle(
                    key,
                    &ids,
                    MailStatus::Undelivered,
                    Some("typed, but it ended before its screen showed the text".to_owned()),
                );
                return;
            }
            Shown::NotYet => {
                // Not seen: no Enter. The agent's input is the person's now
                // (what they typed meanwhile goes in); nothing else is typed
                // into it until this is resolved.
                drop(unit);
                match self.stuck(
                    key,
                    &ids,
                    (&prepared.modes, &prepared.terminal, prepared.briefing),
                    &mut watch,
                    typed_ms,
                ) {
                    Some(entered) => {
                        shown_ms = entered;
                        entered
                    }
                    None => return,
                }
            }
        };
        self.deliveries.fetch_add(1, Ordering::Relaxed);
        if prepared.briefing {
            self.stamp_briefing(key, prepared.modes.last_typed_ms.load(Ordering::SeqCst));
        }

        // Step 5: confirm - the agent says `working`, or reports (which it
        // can only do in a turn) after the Enter.
        let confirmed = prepared.confirmable
            && self
                .changes
                .wait_until(Instant::now() + Duration::from_millis(CONFIRM_MS), || {
                    cell.turn().working_at_ms >= entered || !self.still_submitted(key, &ids)
                });
        let (status, note) = if confirmed {
            (MailStatus::Delivered, None)
        } else if prepared.confirmable {
            (
                MailStatus::Unconfirmed,
                Some(format!(
                    "typed, but it did not say working within {} s; it is not typed again",
                    CONFIRM_MS / 1000
                )),
            )
        } else {
            (
                MailStatus::Unconfirmed,
                Some(
                    "typed without confirmation (deliver = \"unconfirmed\": nothing reports its state)"
                        .to_owned(),
                ),
            )
        };
        self.settle(key, &ids, status, note);
        self.log(&format!(
            "{}/{}: {} message(s) {:?} {} ({} bytes{}; the text showed {} ms after it was \
             typed, Enter {} ms after)",
            key.0,
            key.1,
            ids.len(),
            ids,
            status,
            bytes.len(),
            if bracketed { ", bracketed paste" } else { "" },
            shown_ms.saturating_sub(typed_ms),
            entered.saturating_sub(typed_ms)
        ));
    }

    /// Step 1 again under the lock, then step 2, the run's limits, and the
    /// messages marked `typing`. `Err(Some(_))`: the loop guard held the
    /// run, and what to do about it once the lock is let go.
    fn prepare(&self, key: &Key) -> Result<Prepared, Option<runs::Followup>> {
        let mut registry = lock(&self.registry);
        let ws = registry.workspaces.get_mut(&key.0).ok_or(None)?;
        let rt = ws.agents.get(&key.1).ok_or(None)?;
        let input = self.gate_input(key, rt);
        if gate(&input) != Gate::Open {
            return Err(None);
        }
        let run = rt.run.as_ref().ok_or(None)?;
        let terminal = run.terminal.clone();
        let modes = Arc::clone(&run.modes);
        let confirmable = input.turn.is_some() || rt.spec.deliver == Deliver::Confirmed;
        let activity_only = input.turn.is_none() && input.source == Source::Activity;
        let output_at_gate_ms = input.last_output_ms;
        // A briefing waiting is typed alone and first; what else waits goes
        // in the next delivery. It is no run's: no round, no holder.
        let briefing = super::briefing::waiting(ws, &key.1);

        // A run counts each delivery as a round and guards against loops:
        // the round is held here and counted once the text is typed
        // (`end_round`). The guard's key is (sender, recipient, text); what
        // the user sent is never a loop.
        let held = runs::held_for(ws, &key.1);
        let run_id = ws.run.as_ref().map(|run| run.id.clone());
        let mut round = None;
        if let Some(run_id) = run_id
            .as_ref()
            .filter(|_| briefing.is_none() && held.is_none())
        {
            let waiting = ws.mail.waiting(&key.1);
            let ours: Vec<&Mail> = waiting
                .iter()
                .filter(|mail| mail.run.as_deref() == Some(run_id))
                .collect();
            // `user` is the person, unless the team has an agent of that name.
            let user_is_agent = ws.agents.contains_key("user");
            let parts: Vec<Part<'_>> = ours
                .iter()
                .map(|mail| Part {
                    from: (mail.from != "user" || user_is_agent).then_some(mail.from.as_str()),
                    text: mail.text.as_str(),
                })
                .collect();
            if !parts.is_empty() {
                let verdict = ws
                    .run
                    .as_mut()
                    .map(|run| run.limits.reserve(&key.1, &parts));
                match verdict {
                    Some(Ok(reservation)) => {
                        round = Some(RoundClaim {
                            run: run_id.clone(),
                            reservation,
                            senders: ours.iter().map(|mail| mail.from.clone()).collect(),
                        });
                    }
                    Some(Err(Refused::Rounds(reason))) => {
                        self.end_run(ws, RunOutcome::OutOfRounds, reason);
                    }
                    // *(wp23)* A loop: nothing is typed, the run is held and
                    // waits on its top agent (or the person).
                    Some(Err(Refused::Loop(trip))) => {
                        let mail = ours.get(trip.part).map_or(0, |mail| mail.id);
                        return Err(Some(self.hold_loop(ws, *trip, mail)));
                    }
                    None => {}
                }
            }
        }
        let is_briefing = briefing.is_some();
        let parts: Vec<Mail> = match briefing {
            Some(briefing) => vec![briefing],
            None => ws
                .mail
                .waiting(&key.1)
                .into_iter()
                .filter(|mail| held.is_none() || mail.run != held)
                .collect(),
        };
        if parts.is_empty() {
            if let Some(claim) = round
                && let Some(run) = ws.run.as_mut().filter(|run| run.id == claim.run)
            {
                run.limits.release(claim.reservation);
            }
            return Err(None);
        }
        let now = now_ms();
        for mail in &parts {
            let _ = ws.mail.set_status(mail.id, MailStatus::Typing, now, None);
        }
        let text = coalesce(&parts);
        Ok(Prepared {
            terminal,
            modes,
            parts,
            text,
            confirmable,
            briefing: is_briefing,
            activity_only,
            output_at_gate_ms,
            round,
        })
    }

    /// The delivery's round, once its text was typed (`typed`: counted, the
    /// run's holder is this agent, and the run log has its `round` and a
    /// `delivered` line per message of the run) or could not be (given
    /// back). Nothing when the run ended meanwhile.
    fn end_round(&self, key: &Key, claim: Option<RoundClaim>, typed: bool) {
        let Some(claim) = claim else {
            return;
        };
        let mut registry = lock(&self.registry);
        let Some(run) = registry
            .workspaces
            .get_mut(&key.0)
            .and_then(|ws| ws.run.as_mut())
            .filter(|run| run.id == claim.run)
        else {
            return;
        };
        if !typed {
            run.limits.release(claim.reservation);
            return;
        }
        let round = run.limits.commit(claim.reservation);
        run.holder = Some(key.1.clone());
        let now = now_ms();
        runs::record(run, &RunRecord::Round { at_ms: now, round });
        for from in claim.senders {
            runs::record(
                run,
                &RunRecord::Delivered {
                    at_ms: now,
                    agent: key.1.clone(),
                    from: Some(from),
                },
            );
        }
    }

    /// The Enter of these messages is about to be pressed. For a briefing,
    /// the agent's briefing turn begins (its time is set once the Enter is
    /// written, [`Daemon::stamp_briefing`]); any other delivery ends one.
    fn mark_submitted(&self, key: &Key, ids: &[u64], briefing: bool) {
        if let Some(rt) = lock(&self.registry)
            .workspaces
            .get_mut(&key.0)
            .and_then(|ws| ws.agents.get_mut(&key.1))
        {
            rt.submitted = ids.to_vec();
            rt.briefing_turn = briefing.then_some(u64::MAX);
        }
    }

    /// The briefing's Enter is written: its turn is the one that starts now,
    /// and anything typed after `typed_ms` starts something else. Unless
    /// that turn already ended (a fast agent), which cleared the mark.
    fn stamp_briefing(&self, key: &Key, typed_ms: u64) {
        if let Some(rt) = lock(&self.registry)
            .workspaces
            .get_mut(&key.0)
            .and_then(|ws| ws.agents.get_mut(&key.1))
            && rt.briefing_turn == Some(u64::MAX)
        {
            rt.briefing_turn = Some(typed_ms);
        }
    }

    /// The briefing's Enter failed: no turn follows it.
    fn end_briefing_mark(&self, key: &Key) {
        if let Some(rt) = lock(&self.registry)
            .workspaces
            .get_mut(&key.0)
            .and_then(|ws| ws.agents.get_mut(&key.1))
        {
            rt.briefing_turn = None;
        }
    }

    /// Whether these messages still wait for their confirmation: a report
    /// from the agent takes them (and settles them) first.
    fn still_submitted(&self, key: &Key, ids: &[u64]) -> bool {
        lock(&self.registry)
            .workspaces
            .get(&key.0)
            .and_then(|ws| ws.agents.get(&key.1))
            .is_some_and(|rt| ids.iter().any(|id| rt.submitted.contains(id)))
    }

    /// Records how a delivery ended, in the mail file and the run log.
    fn settle(&self, key: &Key, ids: &[u64], status: MailStatus, note: Option<String>) {
        let mut registry = lock(&self.registry);
        let Some(ws) = registry.workspaces.get_mut(&key.0) else {
            return;
        };
        if let Some(rt) = ws.agents.get_mut(&key.1) {
            rt.submitted.retain(|id| !ids.contains(id));
        }
        let now = now_ms();
        for id in ids {
            // Settled already, by a report after the Enter.
            if ws
                .mail
                .get(*id)
                .is_some_and(|mail| mail.status == MailStatus::Delivered)
            {
                continue;
            }
            if let Err(error) = ws.mail.set_status(*id, status, now, note.clone()) {
                self.log(&format!(
                    "{}: cannot record message {id} as {status}: {error}",
                    key.0
                ));
            }
        }
        drop(registry);
        self.bus.publish(pondlet_core::bus::Event::for_workspace(
            pondlet_core::bus::Topic::Reports,
            key.0.clone(),
        ));
    }

    /// Step 3's file: the whole text in the workspace's state directory.
    fn write_mail_file(&self, key: &Key, ids: &[u64], text: &str) -> std::io::Result<String> {
        let first = ids.first().copied().unwrap_or(0);
        let last = ids.last().copied().unwrap_or(first);
        let name = if first == last {
            format!("message-{first}.md")
        } else {
            format!("message-{first}-{last}.md")
        };
        let path = self
            .config_dir
            .join("workspaces")
            .join(&key.0)
            .join("mail")
            .join(name);
        pondlet_core::fs_util::atomic_write(&path, text.as_bytes())?;
        Ok(path.to_string_lossy().into_owned())
    }
}

impl Daemon {
    /// *(step 17)* A delivery whose text did not show on the agent's screen
    /// within [`NOT_SEEN_MS`]: Enter was not pressed. The person is told;
    /// the delivery stays (nothing else is typed into the agent) until it
    /// is resolved, following the terminal's output - no clock, no poll:
    ///
    /// - the text shows and nothing was typed meanwhile: Enter is pressed
    ///   now, and the delivery goes on to its confirmation (`Some` time);
    /// - anyone typed into the terminal (a person attached, `send --raw`):
    ///   it is theirs - `unconfirmed`, never typed again;
    /// - the agent ended: `undelivered`, typed again at its next start.
    fn stuck(
        &self,
        key: &Key,
        ids: &[u64],
        (modes, terminal, briefing): (&super::Modes, &pondlet_core::TerminalId, bool),
        watch: &mut Watch,
        typed_ms: u64,
    ) -> Option<u64> {
        let told = format!(
            "typed, not sent: its screen did not show the text within {} s, so Enter was not \
             pressed (it may be showing a question). Look with `{} attach {}`: press Enter \
             there to send it, or clear it; nothing else is typed into it until then",
            NOT_SEEN_MS / 1000,
            pondlet_core::APP,
            key.1
        );
        self.set_stuck(key, Some(told), ids);
        self.log(&format!(
            "{}/{}: message(s) {ids:?} typed; its screen did not show the end of the text \
             ({:?}) or a paste placeholder within {} s: Enter not pressed; waiting for it to \
             show, for someone to type into it, or for it to end",
            key.0,
            key.1,
            watch.echo.needle(),
            NOT_SEEN_MS / 1000
        ));
        let typed_by_other = || modes.last_typed_ms.load(Ordering::SeqCst) > typed_ms;
        // From here the terminal's output comes through a channel that
        // typing wakes too (`Modes::type_in`): a person typing into a
        // screen that shows nothing of it still resolves this.
        let (wake, wakes) = std::sync::mpsc::channel();
        *lock(&modes.stuck_wake) = Some(wake.clone());
        watch.follow_into(&self.backend, terminal, wake);
        let outcome = loop {
            if typed_by_other() {
                break Err((
                    MailStatus::Unconfirmed,
                    "typed; Enter was not pressed (its screen did not show the text), then \
                     someone typed into it: it is theirs",
                ));
            }
            if watch.seen() {
                // Its output pauses first, as when it was seen in time.
                let cap = Instant::now() + Duration::from_millis(SEEN_MAX_MS);
                let mut gone = false;
                loop {
                    let left = cap.saturating_duration_since(Instant::now());
                    let wait = left.min(Duration::from_millis(SEEN_QUIET_MS));
                    if wait.is_zero() {
                        break;
                    }
                    match wakes.recv_timeout(wait) {
                        Ok(woke) => gone = !watch.take(woke),
                        Err(_) => break,
                    }
                    if gone {
                        break;
                    }
                }
                if !gone {
                    self.mark_submitted(key, ids, briefing);
                    let entered = now_ms();
                    match modes.enter_if_untouched(&self.backend, terminal, typed_ms) {
                        Ok(true) => break Ok(entered),
                        Ok(false) => {
                            self.end_briefing_mark(key);
                            continue;
                        }
                        Err(_) => {
                            self.end_briefing_mark(key);
                            break Err((
                                MailStatus::Unconfirmed,
                                "typed; its text showed late, and Enter could not be written",
                            ));
                        }
                    }
                }
            }
            let alive = match wakes.recv() {
                Ok(woke) => watch.take(woke),
                Err(_) => false,
            };
            if !alive {
                break Err((
                    MailStatus::Undelivered,
                    "typed, but Enter was never pressed (its screen did not show the text) \
                     and it ended",
                ));
            }
        };
        lock(&modes.stuck_wake).take();
        self.set_stuck(key, None, ids);
        match outcome {
            Ok(entered) => {
                self.log(&format!(
                    "{}/{}: message(s) {ids:?}: the text showed late; Enter pressed",
                    key.0, key.1
                ));
                Some(entered)
            }
            Err((status, note)) => {
                self.settle(key, ids, status, Some(note.to_owned()));
                self.log(&format!(
                    "{}/{}: message(s) {ids:?} {status}: {note}",
                    key.0, key.1
                ));
                None
            }
        }
    }

    /// Sets (or clears) what the person is told about a stuck delivery,
    /// with the messages' own note, and publishes it.
    fn set_stuck(&self, key: &Key, told: Option<String>, ids: &[u64]) {
        {
            let mut registry = lock(&self.registry);
            let Some(ws) = registry.workspaces.get_mut(&key.0) else {
                return;
            };
            if told.is_some() {
                let now = now_ms();
                for id in ids {
                    let _ = ws.mail.set_status(
                        *id,
                        MailStatus::Typing,
                        now,
                        Some(
                            "typed; Enter not pressed: the text did not show on its screen"
                                .to_owned(),
                        ),
                    );
                }
            }
            if let Some(rt) = ws.agents.get_mut(&key.1) {
                rt.stuck = told;
            }
        }
        self.publish_agents();
    }
}

/// *(step 17)* The agent's screen, followed through one delivery: built
/// from the terminal's replay before the text goes in, then fed each
/// output. Whether it shows the text is [`Echo`]'s question.
struct Watch {
    /// `None` once [`Watch::follow_into`] handed it to a reader thread.
    stream: Option<pondlet_core::ByteStream>,
    screen: pondlet_term::screen::Screen,
    echo: Echo,
    before: (usize, usize),
    lines: usize,
    size: pondlet_core::Size,
}

/// How the wait for the text ended.
enum Shown {
    Seen,
    NotYet,
    Ended,
}

impl Watch {
    /// Scrollback kept in the count beside the screen itself, so a line
    /// that scrolls off the top still counts as there before.
    const SCROLLBACK: usize = 200;

    fn start(
        backend: &pondlet_term::PtyBackend,
        terminal: &pondlet_core::TerminalId,
        typed: &str,
    ) -> Option<Self> {
        let size = pondlet_core::Backend::list(backend)
            .ok()?
            .into_iter()
            .find(|info| info.id == *terminal)?
            .size;
        let stream = pondlet_core::Backend::subscribe(backend, terminal).ok()?;
        let mut screen = pondlet_term::screen::Screen::new(size.cols, size.rows);
        screen.feed(&stream.replay);
        let echo = Echo::for_text(typed);
        let lines = usize::from(size.rows) + Self::SCROLLBACK;
        let before = echo.count(&screen.lines(lines));
        Some(Self {
            stream: Some(stream),
            screen,
            echo,
            before,
            lines,
            size,
        })
    }

    fn seen(&self) -> bool {
        Echo::seen(self.before, self.echo.count(&self.screen.lines(self.lines)))
    }

    /// Takes the next output, waiting at most `timeout` (`None`: until there
    /// is some). `false`: the terminal is gone. A subscriber that fell
    /// behind starts again from a fresh replay.
    fn next(
        &mut self,
        backend: &pondlet_term::PtyBackend,
        terminal: &pondlet_core::TerminalId,
        timeout: Option<Duration>,
    ) -> bool {
        let Some(stream) = self.stream.as_ref() else {
            return false;
        };
        let got = match timeout {
            Some(timeout) => stream.recv_timeout(timeout),
            None => stream.recv(),
        };
        match got {
            Ok(chunk) => {
                self.screen.feed(&chunk);
                true
            }
            Err(pondlet_core::RecvError::Timeout) => true,
            Err(pondlet_core::RecvError::Lagged) => {
                match pondlet_core::Backend::subscribe(backend, terminal) {
                    Ok(stream) => {
                        let mut screen =
                            pondlet_term::screen::Screen::new(self.size.cols, self.size.rows);
                        screen.feed(&stream.replay);
                        self.screen = screen;
                        self.stream = Some(stream);
                        true
                    }
                    Err(_) => false,
                }
            }
            Err(pondlet_core::RecvError::Closed) => false,
        }
    }

    /// Hands the terminal's output to a thread of its own that sends it to
    /// `wake` (with typing, [`StuckWake::Typed`], on the same channel). The
    /// thread ends with the terminal, or at its next output once nobody
    /// listens.
    fn follow_into(
        &mut self,
        backend: &Arc<pondlet_term::PtyBackend>,
        terminal: &pondlet_core::TerminalId,
        wake: std::sync::mpsc::Sender<StuckWake>,
    ) {
        let Some(mut stream) = self.stream.take() else {
            let _ = wake.send(StuckWake::Gone);
            return;
        };
        let backend = Arc::clone(backend);
        let terminal = terminal.clone();
        spawn("stuck-follow", move || {
            loop {
                let next = match stream.recv() {
                    Ok(chunk) => StuckWake::Output(chunk),
                    Err(pondlet_core::RecvError::Lagged) => {
                        match pondlet_core::Backend::subscribe(&*backend, &terminal) {
                            Ok(fresh) => {
                                let replay = fresh.replay.clone();
                                stream = fresh;
                                StuckWake::Reset(replay)
                            }
                            Err(_) => StuckWake::Gone,
                        }
                    }
                    Err(_) => StuckWake::Gone,
                };
                let gone = matches!(next, StuckWake::Gone);
                if wake.send(next).is_err() || gone {
                    return;
                }
            }
        });
    }

    /// Takes one wake into the screen. `false`: the terminal is gone.
    fn take(&mut self, woke: StuckWake) -> bool {
        match woke {
            StuckWake::Output(chunk) => self.screen.feed(&chunk),
            StuckWake::Reset(replay) => {
                let mut screen = pondlet_term::screen::Screen::new(self.size.cols, self.size.rows);
                screen.feed(&replay);
                self.screen = screen;
            }
            StuckWake::Typed => {}
            StuckWake::Gone => return false,
        }
        true
    }

    /// Follows the output until the text shows, at most `bound_ms`.
    fn until_seen(
        &mut self,
        backend: &pondlet_term::PtyBackend,
        terminal: &pondlet_core::TerminalId,
        bound_ms: u64,
    ) -> Shown {
        let deadline = Instant::now() + Duration::from_millis(bound_ms);
        loop {
            if self.seen() {
                return Shown::Seen;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Shown::NotYet;
            }
            if !self.next(backend, terminal, Some(left)) {
                return if self.seen() {
                    Shown::Seen
                } else {
                    Shown::Ended
                };
            }
        }
    }

    /// After the text showed: waits for the output to pause
    /// [`SEEN_QUIET_MS`], at most [`SEEN_MAX_MS`]. `true`: it paused.
    fn pause(
        &mut self,
        backend: &pondlet_term::PtyBackend,
        terminal: &pondlet_core::TerminalId,
    ) -> bool {
        let cap = Instant::now() + Duration::from_millis(SEEN_MAX_MS);
        loop {
            let left = cap.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let wait = left.min(Duration::from_millis(SEEN_QUIET_MS));
            let Some(stream) = self.stream.as_ref() else {
                return false;
            };
            match stream.recv_timeout(wait) {
                Ok(chunk) => self.screen.feed(&chunk),
                Err(pondlet_core::RecvError::Timeout) => {
                    return wait == Duration::from_millis(SEEN_QUIET_MS);
                }
                Err(pondlet_core::RecvError::Lagged) => {
                    if !self.next(backend, terminal, Some(Duration::ZERO)) {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
    }
}

use super::runs;

/// Step 6 again, just before Enter: why Enter must not be pressed, if it
/// must not.
///
/// With a hook or OSC 7501 (or any state but the activity source's), the
/// program's own word decides: `working` or `blocked` now means it turned
/// busy while the text went in. *(wp22a)* With the activity source alone,
/// `working` only means "it printed something in the last 3 s" - and every
/// shell and agent CLI prints the text typed into it. That echo is not the
/// program turning busy: the output counts as busy only when it began
/// before the text went in (after the gate opened), or when it did not
/// pause once the text showed (150 ms of quiet, at most 1 s after it
/// showed, *(step 17)*). What this cannot tell apart: a program that starts work of its
/// own the moment the text arrives and prints only a short burst that ends
/// within the wait looks like an echo (and gets its Enter); an echo that
/// keeps redrawing for over a second looks like work (and does not).
fn turned_busy(
    activity_only: bool,
    view: &StateView,
    settled: bool,
    output_before_text: bool,
) -> Option<String> {
    if activity_only && view.source == Source::Activity {
        if output_before_text {
            return Some("its terminal printed something before the text went in".to_owned());
        }
        if !settled {
            return Some(format!(
                "its terminal was still printing {} s after the text showed (more than an echo)",
                SEEN_MAX_MS / 1000
            ));
        }
        return None;
    }
    matches!(view.state, AgentState::Working | AgentState::Blocked)
        .then(|| format!("it became {}", view.state))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(state: AgentState, source: Source) -> StateView {
        StateView {
            state,
            source,
            message: None,
            at_ms: Some(1),
        }
    }

    #[test]
    fn an_echo_is_not_the_program_turning_busy() {
        let working = view(AgentState::Working, Source::Activity);
        // The activity source alone: the echo settled - Enter.
        assert_eq!(turned_busy(true, &working, true, false), None);
        // Still printing when the wait ran out, or printing before the
        // text went in: busy.
        assert!(turned_busy(true, &working, false, false).is_some());
        assert!(turned_busy(true, &working, true, true).is_some());
        // Any other source keeps the check as it was.
        for source in [Source::Osc, Source::Hook, Source::Report, Source::Backend] {
            for state in [AgentState::Working, AgentState::Blocked] {
                assert_eq!(
                    turned_busy(true, &view(state, source), true, false),
                    Some(format!("it became {state}"))
                );
            }
            assert_eq!(
                turned_busy(true, &view(AgentState::Idle, source), true, false),
                None
            );
        }
        // Not an activity-only delivery: the state decides.
        assert!(turned_busy(false, &working, true, false).is_some());
    }
}
