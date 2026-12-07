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
//! 4. **Submit** - Enter ([`ENTER`]) is a separate write, and only once the
//!    agent's screen shows the text ([`Echo`]) and its output has then
//!    paused for [`SEEN_QUIET_MS`] (at most [`SEEN_MAX_MS`] after it was
//!    seen). Not seen within [`NOT_SEEN_MS`]: Enter is not pressed, the
//!    person is told, and nothing else is typed into the agent until it is
//!    resolved (design 6.2).
//! 5. **Confirm** - `delivered` when the agent says `working` within
//!    [`CONFIRM_MS`], else `unconfirmed`, and never typed again.
//! 6. **Never while `working` or `blocked`** - the first check of [`gate`].
//!
//! *(step 17)* And never into a terminal whose input has not turned on
//! bracketed paste: there the text would arrive as keys, which a menu or a
//! dialog reads as its choices.

use serde::{Deserialize, Serialize};

use crate::mail::Mail;
use crate::state::{ACTIVITY_WINDOW_MS, AgentState, Source, Turn};
use crate::team::Deliver;

/// The terminal must have been quiet this long before anything is typed.
pub const QUIET_MS: u64 = 800;
/// *(step 17)* Once the agent's screen shows the text, Enter follows when
/// its output has paused this long, counted from its own output. Codex on
/// Windows takes an Enter it reads within 120 ms of a burst of typed
/// characters as a line break (`PASTE_ENTER_SUPPRESS_WINDOW`); the text on
/// the screen means it has read them, and this is on top of that.
pub const SEEN_QUIET_MS: u64 = 150;
/// ... or this long after the text was seen, if its output never pauses
/// (a spinner).
pub const SEEN_MAX_MS: u64 = 1_000;
/// The text not seen on the agent's screen this long after it was typed:
/// Enter is not pressed, the person is told, and the agent's input is
/// theirs. Enter is still pressed if the text shows later and nobody typed
/// into it meanwhile.
pub const NOT_SEEN_MS: u64 = 10_000;
/// *(step 17)* An agent whose hooks are installed and have said nothing
/// this long after it started, with mail waiting: the person is told it may
/// be showing a question.
pub const NOT_READY_MS: u64 = 30_000;
/// How much of the end of the typed text the screen must show.
pub const ECHO_CHARS: usize = 24;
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
    /// *(step 17)* The terminal's input has bracketed paste on.
    pub bracketed_paste: bool,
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
    // The terminal's watcher and the activity source are two threads, and
    // the watcher can be first: `last_output_ms` then says the program drew
    // while the state still reads `unknown` (nothing drawn). Nothing would
    // look at this gate again - the output that opens it has come, and
    // activity is no authoritative change - so a briefing waited for ever
    // (seen on macOS). With no authoritative source, the output decides, as
    // the activity source will: within the window `working`, past it `idle`.
    let mut input = std::borrow::Cow::Borrowed(input);
    if input.turn.is_none()
        && input.state == AgentState::Unknown
        && input.source == Source::None
        && input.last_output_ms > 0
    {
        let fresh = input.now_ms.saturating_sub(input.last_output_ms) < ACTIVITY_WINDOW_MS;
        let owned = input.to_mut();
        owned.state = if fresh {
            AgentState::Working
        } else {
            AgentState::Idle
        };
        owned.source = Source::Activity;
    }
    let input = &*input;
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
    // *(step 17)* Text typed without bracketed paste arrives as keys: a
    // menu or a dialog would take its characters as choices.
    if !input.bracketed_paste {
        return closed(NO_PASTE);
    }
    if input.now_ms < quiet_at {
        return Gate::WaitUntil {
            at_ms: quiet_at,
            why: "its terminal is not quiet yet".to_owned(),
        };
    }
    Gate::Open
}

/// Why nothing is typed into a terminal without bracketed paste.
pub const NO_PASTE: &str = "its input has not turned bracketed paste on, so typed text would arrive \
     as keys (a menu would take them as its choices); nothing is typed until it does";

/// *(step 17)* What shows that typed text reached the agent's input: the end
/// of the text, or a paste placeholder, appearing on its screen where it was
/// not before ([`Echo::count`] before the write, then after each output).
///
/// The screen is read as its rows joined with every space and every box-
/// drawing character taken out, so the text matches however the program
/// wraps it, indents its continuation lines, or frames it. The last
/// [`ECHO_CHARS`] characters of the text (so taken out too) must appear one
/// more time than before; or a placeholder that programs show for a long
/// paste instead of its text (`[Pasted Content 1234 chars]` in Codex,
/// `[Pasted text #1 +12 lines]` in Claude Code), matched as `[pasted`
/// whatever its case, must.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Echo {
    needle: String,
}

const PASTE_MARK: &str = "[pasted";

/// Spaces and the box-drawing block (U+2500-U+259F) taken out.
fn squeeze(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !('\u{2500}'..='\u{259f}').contains(c))
        .collect()
}

impl Echo {
    /// For `typed`: the text as it went in (without the paste brackets).
    pub fn for_text(typed: &str) -> Self {
        let squeezed = squeeze(typed);
        let chars: Vec<char> = squeezed.chars().collect();
        let start = chars.len().saturating_sub(ECHO_CHARS);
        Self {
            needle: chars[start..].iter().collect(),
        }
    }

    /// What is looked for.
    pub fn needle(&self) -> &str {
        &self.needle
    }

    /// How many times the screen's `rows` show the text's end, and how many
    /// paste placeholders.
    pub fn count(&self, rows: &[String]) -> (usize, usize) {
        let flat = squeeze(&rows.concat());
        let text = if self.needle.is_empty() {
            0
        } else {
            flat.matches(self.needle.as_str()).count()
        };
        let marks = rows
            .iter()
            .map(|row| row.to_lowercase().matches(PASTE_MARK).count())
            .sum();
        (text, marks)
    }

    /// Whether `after` shows the text where `before` did not.
    pub fn seen(before: (usize, usize), after: (usize, usize)) -> bool {
        after.0 > before.0 || after.1 > before.1
    }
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
            bracketed_paste: true,
        }
    }

    fn is_closed(gate: &Gate) -> bool {
        matches!(gate, Gate::Closed { .. })
    }

    /// The watcher saw the program's first output before the activity
    /// source did: the state still reads `unknown`, `last_output_ms` says
    /// it drew. The gate must not close on "drawn nothing yet" (nothing
    /// would look at it again): within the window it waits for the window's
    /// end, past it it goes on as for an idle program.
    #[test]
    fn output_the_activity_source_has_not_seen_yet_still_counts() {
        let mut input = idle_agent();
        input.turn = None;
        input.ready_once = false;
        input.deliver = Deliver::Unconfirmed;
        input.state = AgentState::Unknown;
        input.source = Source::None;
        input.last_typed_ms = 0;
        input.last_output_ms = NOW - 100;
        assert_eq!(
            gate(&input),
            Gate::WaitUntil {
                at_ms: NOW - 100 + ACTIVITY_WINDOW_MS,
                why: "its terminal is still producing output".to_owned(),
            }
        );
        input.last_output_ms = NOW - ACTIVITY_WINDOW_MS - 100;
        assert_eq!(gate(&input), Gate::Open);
        // Nothing drawn at all is still "nothing drawn".
        input.last_output_ms = 0;
        assert!(is_closed(&gate(&input)));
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

    #[test]
    fn nothing_is_typed_without_bracketed_paste() {
        let mut input = idle_agent();
        input.bracketed_paste = false;
        assert_eq!(
            gate(&input),
            Gate::Closed {
                why: NO_PASTE.into()
            }
        );
        // Working says so first.
        input.state = AgentState::Working;
        assert_eq!(
            gate(&input),
            Gate::Closed {
                why: "it is working".into()
            }
        );
    }

    fn rows(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| (*line).to_owned()).collect()
    }

    #[test]
    fn the_echo_is_the_end_of_the_text_however_it_is_wrapped() {
        let echo = Echo::for_text("[from user]\nReply with the single word PARSLEY please");
        assert_eq!(echo.needle(), "esinglewordPARSLEYplease");
        let before = echo.count(&rows(&["› ", "", "  ? for shortcuts"]));
        assert!(!Echo::seen(before, before));
        // Wrapped by the program, continuation indented, inside a frame.
        let after = echo.count(&rows(&[
            "│ › [from user] Reply with the single wo │",
            "│   rd PARSLEY please                    │",
        ]));
        assert!(Echo::seen(before, after));
        // The same words already on the screen do not count: it must
        // appear once more.
        let shown = rows(&["Reply with the single word PARSLEY please", "› "]);
        let before = echo.count(&shown);
        assert!(!Echo::seen(before, echo.count(&shown)));
        let mut again = shown.clone();
        again.push("› Reply with the single word PARSLEY please".into());
        assert!(Echo::seen(before, echo.count(&again)));
    }

    #[test]
    fn a_paste_placeholder_counts_as_the_text() {
        let echo = Echo::for_text(&"x".repeat(5000));
        let before = echo.count(&rows(&["› "]));
        assert!(Echo::seen(
            before,
            echo.count(&rows(&["› [Pasted Content 5000 chars]"]))
        ));
        assert!(Echo::seen(
            before,
            echo.count(&rows(&["> [Pasted text #1 +12 lines]"]))
        ));
        // A menu that shows neither is not the text.
        let menu = rows(&[
            "Update available · 0.171.0 → 0.174.0",
            "› 1. Update now (runs npm install -g @openai/codex)",
            "  2. Skip",
        ]);
        let echo = Echo::for_text("[from lead]\nYou write the parser.");
        assert!(!Echo::seen(echo.count(&rows(&[])), echo.count(&menu)));
    }
}
