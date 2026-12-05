//! *(step 9)* The `hook` request: an agent CLI's own hook saying where its
//! turn is, and the wires that fire when a hooked agent's turn ends.
//!
//! A hook event is one request in and a state change out: no process, no
//! clock, no polling (design 7). It goes through the same state machine as
//! every source, with source `hook`, so precedence, `done` → `idle` once
//! seen, and a self-reported `blocked` holding all keep working.

use std::sync::Arc;

use pondlet_core::mail::Via;
use pondlet_core::state::one_line;
use pondlet_core::team::{Start, WireTarget};
use pondlet_core::{AgentState, Observation, RunRecord, Source, now_ms};

use super::{Caller, Daemon, ErrorBody, Key, Ws, code, invalid, lock, runs, state_key, topology};
use crate::protocol::HookData;

/// The longest final message a wire carries, in bytes; longer is cut on a
/// character boundary and says so. A report has no cap of its own but the
/// frame's; a final message is the CLI's whole last reply, so it gets one.
pub const MAX_FINAL: usize = 64 * 1024;

/// One `hook` request's content.
#[derive(Debug, Clone)]
pub(super) struct HookEvent {
    pub tool: String,
    pub event: String,
    pub state: AgentState,
    pub message: Option<String>,
    pub final_message: Option<String>,
    pub ends_turn: bool,
    /// The tool's id of the turn that ended, when it gives one.
    pub turn: Option<String>,
    /// When the hook's own process was created, as it says.
    pub started_ms: Option<u64>,
}

/// A final message as a wire carries it: control characters other than
/// newline and tab removed (delivery removes them again when it types), cut
/// at [`MAX_FINAL`].
pub fn clean_final(text: &str) -> Option<String> {
    let text: String = text
        .replace("\r\n", "\n")
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect();
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.len() <= MAX_FINAL {
        return Some(text.to_owned());
    }
    let mut end = MAX_FINAL;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Some(format!(
        "{}\n[cut at {} KiB]",
        &text[..end],
        MAX_FINAL / 1024
    ))
}

impl Daemon {
    /// `hook`: the caller's own state, from its CLI's hook. Agents only.
    pub(super) fn hook(
        self: &Arc<Self>,
        caller: &Caller,
        hook: &HookEvent,
    ) -> Result<HookData, ErrorBody> {
        let Caller::Agent { workspace, agent } = caller else {
            return Err(invalid(
                "`hook` is what an agent CLI's hook runs; it names the agent by its credential",
            ));
        };
        if hook.state == AgentState::Unknown {
            return Err(invalid(
                "a hook says working, blocked, done or idle - not unknown",
            ));
        }
        let key: Key = (workspace.clone(), agent.clone());
        let cell = state_key(workspace, agent);
        let (stale, repeated) = {
            let mut registry = lock(&self.registry);
            let rt = registry
                .workspaces
                .get_mut(workspace)
                .and_then(|ws| ws.agents.get_mut(agent))
                .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, "the agent is not up"))?;
            // Each hook is a process of its own, and creating one can take
            // seconds: a `Notification` started before a `Stop` can arrive
            // after it. Hooks are ordered by when their process started -
            // a time the hook says, trusted no further than "not in the
            // future, not before this run began" - and one that started
            // before the latest applied is heard but changes nothing.
            let now = now_ms();
            let since = rt.run.as_ref().map_or(0, |run| run.started_ms);
            let at = hook.started_ms.map_or(now, |at| at.max(since).min(now));
            let stale = at < rt.last_hook_ms;
            // *(step 17)* The end of a turn already ended, heard again
            // (Codex 0.171.0 has run `notify` twice for one turn): ending it
            // again would fire its wires a second time - after a briefing,
            // with the briefing's reply - and settle as delivered a message
            // typed since. Heard, not applied.
            let repeated =
                !stale && hook.ends_turn && hook.turn.is_some() && hook.turn == rt.last_turn_end;
            let applied = !stale && !repeated;
            if applied {
                rt.last_hook_ms = at;
                if hook.ends_turn && hook.turn.is_some() {
                    rt.last_turn_end.clone_from(&hook.turn);
                }
            }
            rt.hooked = true;
            let view = rt.hooks.get_or_insert_with(Default::default);
            view.heard = true;
            if applied {
                view.last_event = Some(one_line(&hook.event, 64));
            }
            if view.tool.is_none() {
                view.tool = Some(one_line(&hook.tool, 32));
            }
            if hook.ends_turn && applied {
                rt.turn_final = hook.final_message.as_deref().and_then(clean_final);
            }
            (stale, repeated)
        };
        if stale || repeated {
            let why = if stale {
                "started before one already applied".to_owned()
            } else {
                format!(
                    "repeats the end of turn {}",
                    one_line(hook.turn.as_deref().unwrap_or_default(), 64)
                )
            };
            self.log(&format!(
                "{workspace}/{agent}: hook {} {} -> {} {why}; heard, not applied",
                one_line(&hook.tool, 32),
                one_line(&hook.event, 64),
                hook.state
            ));
            let view = self.states.cell(&cell).view();
            return Ok(HookData {
                agent: agent.clone(),
                state: view.state,
                source: view.source,
            });
        }
        // The turn's id and the start of its final message: what tells one
        // turn end from another in the log (step 17: Codex has ended two
        // turns, with two ids, after one message).
        self.log(&format!(
            "{workspace}/{agent}: hook {} {} -> {}{}{}",
            one_line(&hook.tool, 32),
            one_line(&hook.event, 64),
            hook.state,
            hook.turn
                .as_deref()
                .map(|turn| format!(" (turn {})", one_line(turn, 64)))
                .unwrap_or_default(),
            hook.final_message
                .as_deref()
                .map(|text| format!(" final: {:?}", one_line(text, 60)))
                .unwrap_or_default()
        ));
        // A tool whose only hook is its turn end (Codex's `notify`) never
        // said the turn began, so the state machine sees no working → done:
        // the turn is ended here, before the state is applied, so a run's
        // stall check sees the wires' mail.
        let was_working = self
            .states
            .cell(&cell)
            .turn()
            .last
            .is_some_and(|turn| turn.state == AgentState::Working);
        if hook.ends_turn && !was_working {
            self.end_turn(&key);
        }
        let mut observation = Observation::new(String::new(), hook.state, Source::Hook);
        observation.message = hook.message.clone();
        self.apply(&key, observation);
        self.publish_agents();
        let view = self.states.cell(&cell).view();
        Ok(HookData {
            agent: agent.clone(),
            state: view.state,
            source: view.source,
        })
    }

    /// The wires of a hooked agent whose turn just ended, under the lock.
    /// Each carries the turn's final message from its hook, else the text
    /// of the turn's report, else nothing - and then does not fire, and says
    /// so. A wire to where the turn's report already went, with no final
    /// message to add, does not fire either: the report is there. Answers
    /// the agents to kick.
    pub(super) fn fire_turn_wires(
        &self,
        ws: &mut Ws,
        agent: &str,
        (final_message, report): (Option<String>, Option<(String, String)>),
    ) -> Vec<Key> {
        let is_conductor = |ws: &Ws, name: &str| {
            ws.agents
                .get(name)
                .is_some_and(|rt| matches!(rt.spec.start, Start::Conductor { .. }))
        };
        let wires: Vec<(String, Option<String>, bool, Option<String>)> = ws
            .team
            .wires
            .iter()
            .filter(|wire| wire.from == agent)
            .map(|wire| {
                let target = match &wire.to {
                    WireTarget::Agent(name) => Some(name.clone()),
                    WireTarget::Root => ws.team.root.clone(),
                };
                (
                    wire.to.to_string(),
                    target,
                    wire.with_content,
                    wire.prompt.clone(),
                )
            })
            .collect();
        let mut kicks = Vec::new();
        for (named, target, with_content, prompt) in wires {
            let skip = |ws: &mut Ws, reason: String| {
                self.log(&format!(
                    "{}/{agent}: wire to {named} did not fire: {reason}",
                    ws.workspace.id
                ));
                if let Some(run) = ws.run.as_mut() {
                    runs::record(
                        run,
                        &RunRecord::WireSkipped {
                            at_ms: now_ms(),
                            from: agent.to_owned(),
                            to: named.clone(),
                            reason,
                        },
                    );
                }
            };
            let Some(target) = target.filter(|target| ws.agents.contains_key(target)) else {
                skip(ws, "it names no running team member".to_owned());
                continue;
            };
            if is_conductor(ws, &target) {
                // The conductor is handed reports, never turn ends (6.3).
                skip(
                    ws,
                    "the built-in top agent takes reports, not turn ends".to_owned(),
                );
                continue;
            }
            let carried = match (&final_message, &report) {
                (Some(text), _) => text.clone(),
                (None, Some((_, to))) if *to == target => {
                    skip(ws, format!("its report this turn already went to {target}"));
                    continue;
                }
                (None, Some((text, _))) => text.clone(),
                (None, None) => {
                    skip(
                        ws,
                        "its turn ended with nothing to carry (no final message from its hook, \
                         no report)"
                            .to_owned(),
                    );
                    continue;
                }
            };
            let mut body = String::new();
            if let Some(prompt) = &prompt {
                body.push_str(prompt.trim_end());
            }
            if with_content {
                if !body.is_empty() {
                    body.push_str("\n\n");
                }
                body.push_str(&carried);
            }
            if body.is_empty() {
                body.push_str("(its turn ended)");
            }
            let mail = pondlet_core::mail::Mail {
                id: 0,
                to: target.clone(),
                from: agent.to_owned(),
                via: Via::Wire,
                text: body,
                at_ms: now_ms(),
                status: pondlet_core::mail::MailStatus::Undelivered,
                status_at_ms: None,
                note: None,
                run: None,
            };
            match topology::queue(ws, mail) {
                Ok(_) => {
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
                    self.log(&format!(
                        "{}/{agent}: wire to {target} fired at the end of its turn ({})",
                        ws.workspace.id,
                        if final_message.is_some() {
                            "the final message"
                        } else {
                            "its report"
                        }
                    ));
                    kicks.push((ws.workspace.id.clone(), target));
                }
                Err(error) => skip(ws, error.message),
            }
        }
        kicks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_final_message_is_cleaned_and_capped() {
        assert_eq!(
            clean_final("  done\r\n\x1b[31mred\x07\tok  ").as_deref(),
            Some("done\n[31mred\tok")
        );
        assert_eq!(clean_final(" \n "), None);
        let long = clean_final(&"é".repeat(MAX_FINAL)).unwrap();
        assert!(long.ends_with("[cut at 64 KiB]"));
        assert!(long.len() <= MAX_FINAL + 20);
    }
}
