//! The delivery rule (design 6.2) as pure functions: when the daemon may
//! type into an agent ([`gate`]), what one delivery is ([`coalesce`]), and
//! the bytes it types ([`compose`]). The daemon does the timing - waiting
//! for the echo to settle before Enter, waiting for `working` to confirm -
//! with the constants here.
//!
//! The six steps, and where each lives:
//!
//! 1. **Gate** - [`gate`].
//! 2. **Coalesce** - [`coalesce`].
//! 3. **Write** - [`compose`]: bracketed paste when the program turned it
//!    on, one line otherwise, a file and `Read <path>` above
//!    [`MAX_INLINE`] or when one line would lose the text's shape.
//! 4. **Submit** - Enter ([`ENTER`]) is a separate write, after the output
//!    has been quiet for [`ECHO_QUIET_MS`] (at most [`ECHO_MAX_MS`]).
//! 5. **Confirm** - `delivered` when the agent says `working` within
//!    [`CONFIRM_MS`], else `unconfirmed`, and never typed again.
//! 6. **Never while `working` or `blocked`** - the first check of [`gate`].

use serde::{Deserialize, Serialize};

use crate::mail::Mail;
use crate::state::{ACTIVITY_WINDOW_MS, AgentState, Source, Turn};
use crate::team::Deliver;

/// The terminal must have been quiet this long before anything is typed.
pub const QUIET_MS: u64 = 800;
/// Enter follows the text once the output has been quiet this long ...
pub const ECHO_QUIET_MS: u64 = 150;
/// ... or this long after the text was written, whichever comes first.
pub const ECHO_MAX_MS: u64 = 1_000;
/// A delivery is confirmed when the agent says `working` within this.
pub const CONFIRM_MS: u64 = 5_000;
/// Text longer than this (in bytes, as typed) goes through a file.
pub const MAX_INLINE: usize = 16 * 1024;

/// What submits a prompt: the Enter key.
pub const ENTER: &[u8] = b"\r";
pub const PASTE_START: &[u8] = b"\x1b[200~";
pub const PASTE_END: &[u8] = b"\x1b[201~";

/// Everything the gate looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateInput {
    pub now_ms: u64,
    pub running: bool,
    /// The state on the agent's card, and its source.
    pub state: AgentState,
    pub source: Source,
    /// What the program last said about its turn through a hook or OSC
    /// 7501 ([`crate::StateCell::turn`]).
    pub turn: Option<Turn>,
    /// A hook or OSC 7501 has said `idle` or `done` at least once since the
    /// agent was launched.
    pub ready_once: bool,
    pub deliver: Deliver,
    /// The terminal's last output, ms since the epoch; 0 for none.
    pub last_output_ms: u64,
    /// The last time anything was typed into the terminal - by a person
    /// attached, by `send --raw`, or by a delivery - ms since the epoch; 0
    /// for never.
    pub last_typed_ms: u64,
}

/// The gate's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "gate", rename_all = "kebab-case")]
pub enum Gate {
    /// Type now.
    Open,
    /// Ask again at `at_ms` (the terminal is not quiet yet); nothing else
    /// stands in the way.
    WaitUntil { at_ms: u64, why: String },
    /// Not until something changes (a state, an output, typing); `why` is
    /// shown to the user.
    Closed { why: String },
}

fn closed(why: impl Into<String>) -> Gate {
    Gate::Closed { why: why.into() }
}

/// Step 1 (and step 6): may the daemon type into the agent now?
///
/// With an authoritative turn state (a hook or OSC 7501 has spoken): it
/// last said `idle` or `done`, it has said so at least once since launch,
/// nothing was typed after it said so, and the terminal has been quiet for
/// [`QUIET_MS`]. With none, typing is off unless the team file opted in
/// with `deliver = "unconfirmed"`; then the activity source stands in: the
/// terminal quiet for the whole activity window and nothing typed since its
/// last output. Silence alone never opens the gate for an agent that did
/// not opt in.
pub fn gate(input: &GateInput) -> Gate {
    if !input.running {
        return closed("it is not running");
    }
    // An agent with no authoritative source that opted in: while the
    // activity window runs it is `working`, and the window's end is a time.
    if input.turn.is_none()
        && input.deliver == Deliver::Unconfirmed
        && input.state == AgentState::Working
        && input.source == Source::Activity
    {
        return Gate::WaitUntil {
            at_ms: input.last_output_ms + ACTIVITY_WINDOW_MS,
            why: "its terminal is still producing output".to_owned(),
        };
    }
    // Step 6.
    if matches!(input.state, AgentState::Working | AgentState::Blocked) {
        return closed(format!("it is {}", input.state));
    }
    let quiet_at = input.last_output_ms + QUIET_MS;
    match input.turn {
        Some(turn) => {
            if !input.ready_once {
                return closed("it has not been idle since it started");
            }
            if !matches!(turn.state, AgentState::Idle | AgentState::Done) {
                return closed(format!("its {} says it is {}", turn.source, turn.state));
            }
            if input.last_typed_ms >= turn.at_ms {
                return closed(
                    "something was typed into it after it went idle; waiting for it to say idle again",
                );
            }
        }
        None => {
            if input.deliver != Deliver::Unconfirmed {
                return closed(
                    "nothing tells when its prompt is free (no hook, no OSC 7501); \
                     deliver = \"unconfirmed\" in the team file types into it anyway",
                );
            }
            if input.state != AgentState::Idle || input.last_output_ms == 0 {
                return closed("it has drawn nothing yet");
            }
            if input.last_typed_ms >= input.last_output_ms {
                return closed("something was typed into it since its last output");
            }
        }
    }
    if input.now_ms < quiet_at {
        return Gate::WaitUntil {
            at_ms: quiet_at,
            why: "its terminal is not quiet yet".to_owned(),
        };
    }
    Gate::Open
}

/// Step 2: everything waiting becomes one message, each part under its
/// header, blank lines between.
pub fn coalesce(parts: &[Mail]) -> String {
    parts
        .iter()
        .map(|mail| format!("{}\n{}", mail.header(), mail.text.trim_end()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What step 3 writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compose {
    /// Write these bytes (then, separately, Enter).
    Inline(Vec<u8>),
    /// The text is too long, or would lose its shape on one line: write it
    /// to a file and type [`read_pointer`] instead.
    ViaFile,
}

/// Keeps text that is safe to type: no control characters but newline, a
/// tab as spaces, `\r\n` and `\r` as newlines. Without this, a message
/// could carry an escape sequence - or the end of a bracketed paste - into
/// the agent's input.
pub fn sanitize(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Whether putting `text` on one line would lose what it means: a code
/// block, or lines whose indentation carries structure.
pub fn shape_matters(text: &str) -> bool {
    text.contains("```")
        || text
            .lines()
            .any(|line| line.starts_with("  ") || line.starts_with('\t'))
}

/// Step 3: the bytes for `text` (already sanitized or not; it is sanitized
/// here), given whether the program has bracketed paste on.
pub fn compose(text: &str, bracketed_paste: bool) -> Compose {
    let text = sanitize(text);
    if text.len() > MAX_INLINE {
        return Compose::ViaFile;
    }
    if bracketed_paste {
        let mut bytes = PASTE_START.to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(PASTE_END);
        return Compose::Inline(bytes);
    }
    if text.contains('\n') && shape_matters(&text) {
        return Compose::ViaFile;
    }
    let line = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Compose::Inline(line.into_bytes())
}

/// What is typed when the message went to a file.
pub fn read_pointer(path: &str) -> String {
    format!("Read {path}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::{MailStatus, Via};

    const NOW: u64 = 1_000_000;

    fn idle_agent() -> GateInput {
        GateInput {
            now_ms: NOW,
            running: true,
            state: AgentState::Idle,
            source: Source::Osc,
            turn: Some(Turn {
                state: AgentState::Idle,
                source: Source::Osc,
                at_ms: NOW - 5_000,
            }),
            ready_once: true,
            deliver: Deliver::Confirmed,
            last_output_ms: NOW - 5_000,
            last_typed_ms: NOW - 60_000,
        }
    }

    fn is_closed(gate: &Gate) -> bool {
        matches!(gate, Gate::Closed { .. })
    }

    #[test]
    fn the_gate_opens_only_when_every_condition_holds() {
        assert_eq!(gate(&idle_agent()), Gate::Open);
        let mut done = idle_agent();
        done.state = AgentState::Done;
        done.turn.as_mut().unwrap().state = AgentState::Done;
        assert_eq!(gate(&done), Gate::Open);
    }

    #[test]
    fn never_while_working_or_blocked() {
        for state in [AgentState::Working, AgentState::Blocked] {
            let mut input = idle_agent();
            input.state = state;
            assert!(is_closed(&gate(&input)), "{state}");
            // Even if the turn says idle: the card (a held blocked) wins.
            assert!(gate(&input).ne(&Gate::Open));
        }
        let mut input = idle_agent();
        input.turn.as_mut().unwrap().state = AgentState::Working;
        assert!(is_closed(&gate(&input)));
    }

    #[test]
    fn a_report_saying_done_is_not_a_free_prompt() {
        // The card says done (from a report) but the program last said
        // working: it is still in its turn.
        let mut input = idle_agent();
        input.state = AgentState::Done;
        input.source = Source::Report;
        input.turn.as_mut().unwrap().state = AgentState::Working;
        assert!(is_closed(&gate(&input)));
    }

    #[test]
    fn the_terminal_must_be_quiet_for_800_ms() {
        let mut input = idle_agent();
        input.last_output_ms = NOW - 300;
        assert_eq!(
            gate(&input),
            Gate::WaitUntil {
                at_ms: NOW + 500,
                why: "its terminal is not quiet yet".into()
            }
        );
        input.last_output_ms = NOW - QUIET_MS;
        assert_eq!(gate(&input), Gate::Open);
    }

    #[test]
    fn nothing_typed_since_it_went_idle() {
        let mut input = idle_agent();
        input.last_typed_ms = input.turn.unwrap().at_ms + 1;
        assert!(is_closed(&gate(&input)));
        input.last_typed_ms = input.turn.unwrap().at_ms - 1;
        assert_eq!(gate(&input), Gate::Open);
    }

    #[test]
    fn idle_at_least_once_since_launch() {
        let mut input = idle_agent();
        input.ready_once = false;
        assert!(is_closed(&gate(&input)));
    }

    #[test]
    fn silence_alone_never_opens_it_without_the_opt_in() {
        let mut input = idle_agent();
        input.turn = None;
        input.ready_once = false;
        input.source = Source::Activity;
        let Gate::Closed { why } = gate(&input) else {
            panic!("open without a source");
        };
        assert!(why.contains("unconfirmed"), "{why}");

        input.deliver = Deliver::Unconfirmed;
        assert_eq!(gate(&input), Gate::Open);
        input.last_typed_ms = input.last_output_ms;
        assert!(is_closed(&gate(&input)));
        input.last_typed_ms = 0;
        input.state = AgentState::Working;
        input.last_output_ms = NOW - 1_000;
        assert_eq!(
            gate(&input),
            Gate::WaitUntil {
                at_ms: NOW - 1_000 + ACTIVITY_WINDOW_MS,
                why: "its terminal is still producing output".into()
            }
        );
        input.state = AgentState::Unknown;
        input.last_output_ms = 0;
        assert!(is_closed(&gate(&input)));
    }

    #[test]
    fn not_running_is_closed() {
        let mut input = idle_agent();
        input.running = false;
        assert!(is_closed(&gate(&input)));
    }

    fn mail(from: &str, via: Via, text: &str) -> Mail {
        Mail {
            id: 1,
            to: "x".into(),
            from: from.into(),
            via,
            text: text.into(),
            at_ms: 0,
            status: MailStatus::Undelivered,
            status_at_ms: None,
            note: None,
            run: None,
        }
    }

    #[test]
    fn everything_waiting_is_one_message_with_headers() {
        let text = coalesce(&[
            mail("user", Via::Direct, "fix the parser\n"),
            mail(
                "developer",
                Via::Channel {
                    channel: "review".into(),
                },
                "please look",
            ),
        ]);
        assert_eq!(
            text,
            "[from user]\nfix the parser\n\n[from #review · developer]\nplease look"
        );
    }

    #[test]
    fn bracketed_paste_wraps_the_text_and_nothing_can_end_it_early() {
        let Compose::Inline(bytes) = compose("a\nb\x1b[201~c\x07\td", true) else {
            panic!()
        };
        assert_eq!(bytes, b"\x1b[200~a\nb[201~c    d\x1b[201~");
    }

    #[test]
    fn without_paste_it_is_one_line() {
        let Compose::Inline(bytes) = compose("[from user]\nfix it\r\n\nthen report", false) else {
            panic!()
        };
        assert_eq!(bytes, b"[from user] fix it then report");
        assert!(!bytes.contains(&b'\n') && !bytes.contains(&b'\r'));
    }

    #[test]
    fn long_or_shaped_text_goes_through_a_file() {
        assert_eq!(compose(&"x".repeat(MAX_INLINE + 1), true), Compose::ViaFile);
        assert_eq!(
            compose(&"x".repeat(MAX_INLINE + 1), false),
            Compose::ViaFile
        );
        assert_eq!(
            compose("look:\n```\nfn x() {}\n```", false),
            Compose::ViaFile
        );
        assert_eq!(compose("list:\n  - a\n  - b", false), Compose::ViaFile);
        // With bracketed paste the shape survives, so it stays inline.
        assert!(matches!(compose("list:\n  - a", true), Compose::Inline(_)));
        assert_eq!(read_pointer("/x/m-1.md"), "Read /x/m-1.md");
    }
}
