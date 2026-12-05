//! The briefing (design 6.2): when the daemon starts an agent's terminal it
//! puts one message in the agent's inbox, from pondlet itself - the agent's
//! standing role, then a few plain sentences generated from the team file
//! (its name and team, where its reports go, who works under it, its
//! channels, how to report). A new process remembers nothing, so every start
//! gets one; the built-in top agent (no terminal) and an agent with no role
//! or `brief = false` get none.
//!
//! It is ordinary mail typed by the ordinary delivery rule, with three
//! differences, each so that the turn the agent spends reading it changes
//! nothing in the team's machinery:
//!
//! - It is typed **alone and first**: while one waits, the delivery takes it
//!   and nothing else, without counting a run's round or changing a run's
//!   holder; what else waits is typed in the next delivery, by the rule.
//! - It belongs to **no run**: it is queued without the run's tag and never
//!   written to a run's log, so a run's end does not cancel it and the run
//!   log does not mention it.
//! - The turn it starts is the agent's **briefing turn**
//!   ([`AgentRt::in_briefing`]): from its Enter until that turn ends, or until
//!   anything else is typed into the terminal. That turn's end fires no wire
//!   and carries no final message; a `report` made in it is an
//!   acknowledgement, logged and not handed up (no report is recorded, so no
//!   `wait` returns for it and no brain is asked); and the run's stall check
//!   does not count an agent whose briefing is about to be typed as quiet.

use std::io::Read;
use std::path::Path;

use pondlet_core::mail::{Mail, MailStatus, Via};
use pondlet_core::team::{AgentSpec, Role, Start};
use pondlet_core::{APP, now_ms};

use super::{AgentRt, Ordering, Ws};

/// The most of a role the briefing carries, in bytes. Every start pays for
/// the briefing in the agent's context, so it is bounded; the conductor's
/// own prompt cuts its role at the same size.
pub(super) const MAX_ROLE: usize = 4 * 1024;

/// An agent's role as the briefing carries it, read when its terminal is
/// started (outside the registry lock): `None` when it gets no briefing.
pub(super) fn read_role(workspace_dir: &Path, spec: &AgentSpec) -> Option<Result<String, String>> {
    if !spec.brief || matches!(spec.start, Start::Conductor { .. }) {
        return None;
    }
    Some(match spec.role.as_ref()? {
        Role::Text(text) => Ok(cut_role(text, None)),
        Role::Path(path) => {
            let full = workspace_dir.join(path);
            let shown = path.to_string_lossy().replace('\\', "/");
            // Read a little past the cap: enough to know it was cut.
            let mut buffer = Vec::new();
            match std::fs::File::open(&full)
                .and_then(|file| file.take(MAX_ROLE as u64 + 4).read_to_end(&mut buffer))
            {
                Ok(_) => Ok(cut_role(&String::from_utf8_lossy(&buffer), Some(&shown))),
                Err(error) => Err(format!("its role file {shown} could not be read: {error}")),
            }
        }
    })
}

/// The role, trimmed and cut at [`MAX_ROLE`] on a character boundary,
/// saying so (and where the whole of it is, for a file).
fn cut_role(text: &str, path: Option<&str>) -> String {
    let text = text.trim();
    if text.len() <= MAX_ROLE {
        return text.to_owned();
    }
    let mut end = MAX_ROLE;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let whole = path.map_or_else(String::new, |path| {
        format!("; the whole of it is in {path}")
    });
    format!(
        "{}\n[the role is cut here at {} KiB{whole}]",
        text[..end].trim_end(),
        MAX_ROLE / 1024
    )
}

/// `"a"`, `"a" and "b"`, `"a", "b" and "c"`.
fn names(items: &[String], prefix: &str) -> String {
    let quoted: Vec<String> = items.iter().map(|item| format!("{prefix}{item}")).collect();
    match quoted.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The briefing's text for `agent` in `ws`, with its role (or why it could
/// not be read).
pub(super) fn compose(ws: &Ws, agent: &str, role: &Result<String, String>) -> String {
    let mut text = String::new();
    match role {
        Ok(role) => {
            text.push_str(role);
            text.push_str("\n\n");
        }
        Err(why) => {
            text.push_str(&format!("({APP} could not give you your role: {why}.)\n\n"));
        }
    }
    let is_conductor = |name: &str| {
        ws.agents
            .get(name)
            .is_some_and(|rt| matches!(rt.spec.start, Start::Conductor { .. }))
    };
    let spec = ws.agents.get(agent).map(|rt| &rt.spec);
    let mut lines = Vec::new();
    lines.push(format!(
        "You are \"{agent}\" in the {APP} team \"{}\".",
        ws.team.name
    ));
    match spec.and_then(|spec| spec.parent.as_deref()) {
        Some(parent) if is_conductor(parent) => lines.push(format!(
            "Your reports go to \"{parent}\", the team's built-in conductor: during a workflow \
             run it decides the next step; otherwise they reach the user."
        )),
        Some(parent) => lines.push(format!("Your reports go to \"{parent}\".")),
        None => lines.push("Your reports go to the user.".to_owned()),
    }
    let below: Vec<String> = ws
        .agents
        .iter()
        .filter(|(_, rt)| rt.spec.parent.as_deref() == Some(agent))
        .map(|(name, _)| format!("\"{name}\""))
        .collect();
    if !below.is_empty() {
        lines.push(below_line(&below));
    }
    if let Some(spec) = spec {
        if !spec.listen.is_empty() {
            lines.push(format!(
                "You listen on {}: what is posted there is typed in here.",
                names(&spec.listen, "#")
            ));
        }
        if !spec.can_send.is_empty() {
            lines.push(format!(
                "You may post on {} with `{APP} send \"#<channel>\" \"<message>\"`.",
                names(&spec.can_send, "#")
            ));
        }
    }
    lines.push(format!(
        "When you finish a task, report with `{APP} report \"<outcome, evidence, next>\"`; if \
         you need a person, `{APP} report --blocked \"<question>\"`."
    ));
    lines.push(last_line());
    text.push_str(&lines.join("\n"));
    text
}

/// Who works under the agent, and how to give them work.
fn below_line(below: &[String]) -> String {
    format!(
        "Working under you: {}. Give each one a precise task with `{APP} send <agent> \
         \"<task>\"`; their reports come to you.",
        names(below, "")
    )
}

/// The last line. Every start is briefed - a restart in the middle of work
/// too - so it speaks of the next task, not the first.
fn last_line() -> String {
    format!("This briefing is from {APP}: no reply is needed. Wait for your next task.")
}

/// Queues the briefing for `agent`, under the lock: a briefing still
/// waiting from an earlier start is cancelled first (it was for a process
/// that is gone). Not tagged with the run going, and not written to its log.
pub(super) fn queue(ws: &mut Ws, agent: &str, text: String) -> std::io::Result<u64> {
    cancel_waiting(
        ws,
        agent,
        "the agent was started again; the new start has its own briefing",
    );
    ws.mail.queue(Mail {
        id: 0,
        to: agent.to_owned(),
        from: APP.to_owned(),
        via: Via::Briefing,
        text,
        at_ms: now_ms(),
        status: MailStatus::Undelivered,
        status_at_ms: None,
        note: None,
        run: None,
    })
}

/// Cancels a briefing of `agent` that is still waiting to be typed.
pub(super) fn cancel_waiting(ws: &mut Ws, agent: &str, why: &str) {
    let waiting: Vec<u64> = ws
        .mail
        .inbox(agent)
        .filter(|mail| mail.via == Via::Briefing && mail.status == MailStatus::Undelivered)
        .map(|mail| mail.id)
        .collect();
    let now = now_ms();
    for id in waiting {
        let _ = ws
            .mail
            .set_status(id, MailStatus::Cancelled, now, Some(why.to_owned()));
    }
}

/// The briefing waiting in `agent`'s inbox, if one is: the delivery types
/// it alone, before anything else.
pub(super) fn waiting(ws: &Ws, agent: &str) -> Option<Mail> {
    ws.mail
        .inbox(agent)
        .filter(|mail| mail.via == Via::Briefing && mail.status == MailStatus::Undelivered)
        .last()
        .cloned()
}

/// What `status` says about an agent's briefing.
pub(super) fn view(ws: &Ws, name: &str, rt: &AgentRt) -> Option<crate::protocol::BriefingView> {
    use crate::protocol::BriefingView;
    if matches!(rt.spec.start, Start::Conductor { .. }) {
        return None;
    }
    if !rt.spec.brief {
        return Some(BriefingView::without("off"));
    }
    if rt.spec.role.is_none() {
        return Some(BriefingView::without("no-role"));
    }
    let mail = ws
        .mail
        .inbox(name)
        .filter(|mail| mail.via == Via::Briefing)
        .last()?;
    Some(BriefingView {
        status: mail.status.as_str().to_owned(),
        id: Some(mail.id),
        queued_ms: Some(mail.at_ms),
        at_ms: mail.status_at_ms,
        note: mail.note.clone(),
    })
}

impl AgentRt {
    /// It is in its briefing turn: the briefing's Enter was pressed, the
    /// turn after it has not been seen to end, and nothing else has been
    /// typed into its terminal since (a person attached, `send --raw`, a
    /// later delivery - any of which starts something that is not the
    /// briefing's).
    pub(super) fn in_briefing(&self) -> bool {
        self.briefing_turn.is_some_and(|stamp| {
            self.run
                .as_ref()
                .is_some_and(|run| run.modes.last_typed_ms.load(Ordering::SeqCst) <= stamp)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_role_is_cut_on_a_character_boundary_and_says_so() {
        let short = cut_role("  be precise \n", None);
        assert_eq!(short, "be precise");
        let long = cut_role(&"é".repeat(MAX_ROLE), Some("roles/dev.md"));
        assert!(long.len() < MAX_ROLE + 100, "{}", long.len());
        assert!(
            long.ends_with("[the role is cut here at 4 KiB; the whole of it is in roles/dev.md]"),
            "{long}"
        );
        assert!(cut_role(&"x".repeat(MAX_ROLE + 1), None).ends_with("at 4 KiB]"));
    }

    #[test]
    fn lists_read_as_sentences() {
        let list =
            |items: &[&str]| -> Vec<String> { items.iter().map(|s| (*s).to_owned()).collect() };
        assert_eq!(names(&list(&["a"]), "#"), "#a");
        assert_eq!(names(&list(&["a", "b"]), "#"), "#a and #b");
        assert_eq!(names(&list(&["a", "b", "c"]), ""), "a, b and c");
    }
}

#[cfg(test)]
mod wording_tests {
    use super::*;

    #[test]
    fn the_lines_read_right_on_a_first_start_and_a_restart() {
        let below = below_line(&["\"dev\"".to_owned(), "\"tester\"".to_owned()]);
        assert_eq!(
            below,
            format!(
                "Working under you: \"dev\" and \"tester\". Give each one a precise task with \
                 `{APP} send <agent> \"<task>\"`; their reports come to you."
            )
        );
        // True after a restart in the middle of work as on a first start.
        let last = last_line();
        assert!(last.ends_with("Wait for your next task."), "{last}");
        assert!(!last.contains("first"), "{last}");
    }
}
