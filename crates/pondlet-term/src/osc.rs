//! OSC 7501: a program announcing its own state in its output.
//!
//! ```text
//! ESC ] 7501 ; state=<state>[:app=<name>] ST        ST = ESC \  or  BEL
//! ```
//!
//! `<state>` is one of `working`, `blocked`, `done`, `idle`. Terminals ignore
//! an OSC they do not know, so a program can print this unconditionally.
//!
//! [`OscParser`] is a pure, incremental scanner: it is fed the terminal's
//! output in whatever chunks the reads return and finds every complete
//! sequence, including one split across any number of reads. It never
//! changes the stream; it only watches it. Memory is bounded: the body of an
//! OSC is buffered only up to [`MAX_BODY`] bytes, and a longer one (a large
//! clipboard OSC 52, say) is skipped to its end without being kept.

use pondlet_core::AgentState;

/// The longest OSC body kept. A 7501 body is a few dozen bytes.
pub const MAX_BODY: usize = 256;

/// The longest `app` name accepted.
pub const MAX_APP: usize = 64;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// One sequence found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OscReport {
    pub state: AgentState,
    pub app: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Ground,
    /// Saw ESC.
    Escape,
    /// Inside `ESC ]`, collecting the body.
    Body,
    /// Saw ESC inside the body: `\` ends it, anything else aborts it.
    BodyEscape,
}

/// The scanner. One per terminal; cheap to keep.
#[derive(Debug, Clone, Default)]
pub struct OscParser {
    phase: Phase,
    body: Vec<u8>,
    /// The body passed [`MAX_BODY`]; it is skipped to its terminator.
    overflow: bool,
}

impl OscParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Scans `bytes`, the next piece of output, and returns the reports that
    /// completed in it, in order.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<OscReport> {
        let mut reports = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            if self.phase == Phase::Ground {
                // The common case: plain output. Jump to the next ESC.
                match bytes[index..].iter().position(|&byte| byte == ESC) {
                    Some(offset) => {
                        index += offset + 1;
                        self.phase = Phase::Escape;
                    }
                    None => break,
                }
                continue;
            }
            let byte = bytes[index];
            index += 1;
            self.step(byte, &mut reports);
        }
        reports
    }

    fn step(&mut self, byte: u8, reports: &mut Vec<OscReport>) {
        match self.phase {
            Phase::Ground => {
                if byte == ESC {
                    self.phase = Phase::Escape;
                }
            }
            Phase::Escape => {
                self.phase = match byte {
                    b']' => {
                        self.body.clear();
                        self.overflow = false;
                        Phase::Body
                    }
                    ESC => Phase::Escape,
                    _ => Phase::Ground,
                };
            }
            Phase::Body => match byte {
                BEL => self.finish(reports),
                ESC => self.phase = Phase::BodyEscape,
                CAN | SUB => self.phase = Phase::Ground,
                _ => {
                    if self.body.len() < MAX_BODY {
                        self.body.push(byte);
                    } else {
                        self.overflow = true;
                    }
                }
            },
            Phase::BodyEscape => {
                if byte == b'\\' {
                    self.finish(reports);
                } else {
                    // An ESC that is not ST aborts the OSC and starts a new
                    // escape sequence of its own.
                    self.phase = Phase::Escape;
                    self.step(byte, reports);
                }
            }
        }
    }

    fn finish(&mut self, reports: &mut Vec<OscReport>) {
        self.phase = Phase::Ground;
        if !self.overflow
            && let Some(report) = parse_body(&self.body)
        {
            reports.push(report);
        }
        self.body.clear();
    }
}

/// Parses an OSC body (between `ESC ]` and ST). `None` for any OSC that is
/// not a well-formed 7501.
pub fn parse_body(body: &[u8]) -> Option<OscReport> {
    let text = std::str::from_utf8(body.strip_prefix(b"7501;")?).ok()?;
    let mut parts = text.split(':');
    let state = AgentState::reportable(parts.next()?.strip_prefix("state=")?)?;
    let mut app = None;
    for part in parts {
        let (key, value) = part.split_once('=')?;
        if key == "app" {
            let valid = !value.is_empty()
                && value.chars().count() <= MAX_APP
                && !value.chars().any(char::is_control);
            if !valid {
                return None;
            }
            app = Some(value.to_owned());
        }
        // Other keys are ignored, so a later version can add some.
    }
    Some(OscReport { state, app })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(state: AgentState, app: Option<&str>) -> OscReport {
        OscReport {
            state,
            app: app.map(str::to_owned),
        }
    }

    #[test]
    fn both_terminators_and_the_app_field() {
        let mut parser = OscParser::new();
        assert_eq!(
            parser.feed(b"hello\x1b]7501;state=blocked:app=claude\x07world"),
            [report(AgentState::Blocked, Some("claude"))]
        );
        assert_eq!(
            parser.feed(b"\x1b]7501;state=working\x1b\\"),
            [report(AgentState::Working, None)]
        );
        assert_eq!(
            parser.feed(b"\x1b]7501;state=done\x07\x1b]7501;state=idle\x07"),
            [
                report(AgentState::Done, None),
                report(AgentState::Idle, None)
            ]
        );
    }

    #[test]
    fn a_sequence_split_at_every_possible_point_is_still_found() {
        let whole = b"ab\x1b]7501;state=blocked:app=x\x1b\\cd";
        for cut in 0..=whole.len() {
            let mut parser = OscParser::new();
            let mut found = parser.feed(&whole[..cut]);
            found.extend(parser.feed(&whole[cut..]));
            assert_eq!(
                found,
                [report(AgentState::Blocked, Some("x"))],
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn a_sequence_fed_one_byte_at_a_time_is_found() {
        let mut parser = OscParser::new();
        let mut found = Vec::new();
        for byte in b"\x1b]7501;state=done\x07\x1b]7501;state=idle\x1b\\" {
            found.extend(parser.feed(&[*byte]));
        }
        assert_eq!(
            found,
            [
                report(AgentState::Done, None),
                report(AgentState::Idle, None)
            ]
        );
    }

    #[test]
    fn other_sequences_and_malformed_ones_are_ignored() {
        let mut parser = OscParser::new();
        for noise in [
            &b"\x1b]0;window title\x07"[..],
            b"\x1b]7501;state=unknown\x07",
            b"\x1b]7501;state=Working\x07",
            b"\x1b]7501;status=working\x07",
            b"\x1b]75011;state=working\x07",
            b"\x1b]7501;state=working:app=\x07",
            b"\x1b]7501;state=working:app\x07",
            b"\x1b[31mred\x1b[0m",
            b"\x1b]7501;state=wor\x18king\x07",
            b"\xff\xfe\x1b]7501;state=\xff\x07",
        ] {
            assert_eq!(parser.feed(noise), [], "{noise:?}");
        }
        // And none of it left the parser in a state that hides the next one.
        assert_eq!(
            parser.feed(b"\x1b]7501;state=idle\x07"),
            [report(AgentState::Idle, None)]
        );
        // Unknown keys are tolerated.
        assert_eq!(
            parser.feed(b"\x1b]7501;state=done:app=a:future=1\x07"),
            [report(AgentState::Done, Some("a"))]
        );
    }

    #[test]
    fn an_esc_inside_an_osc_aborts_it_and_starts_afresh() {
        let mut parser = OscParser::new();
        assert_eq!(
            parser.feed(b"\x1b]7501;state=blo\x1b]7501;state=done\x07"),
            [report(AgentState::Done, None)]
        );
    }

    #[test]
    fn a_huge_osc_is_skipped_without_being_kept() {
        let mut parser = OscParser::new();
        let mut big = b"\x1b]52;c;".to_vec();
        big.extend(std::iter::repeat_n(b'A', 1_000_000));
        assert_eq!(parser.feed(&big), []);
        assert!(parser.body.capacity() <= MAX_BODY * 2);
        assert_eq!(parser.feed(b"\x07"), []);
        // A 7501 longer than the limit is not trusted either.
        let mut long = b"\x1b]7501;state=done:app=".to_vec();
        long.extend(std::iter::repeat_n(b'x', MAX_BODY));
        long.push(BEL);
        assert_eq!(parser.feed(&long), []);
        assert_eq!(
            parser.feed(b"\x1b]7501;state=working\x07"),
            [report(AgentState::Working, None)]
        );
    }
}
