//! Terminal modes a program switches on and off in its own output.
//!
//! So far one: **bracketed paste** (`ESC [ ? 2004 h` on, `ESC [ ? 2004 l`
//! off). A program that turns it on is telling whoever types into it that a
//! paste wrapped in `ESC [ 200 ~ … ESC [ 201 ~` arrives as one piece of text
//! rather than as keystrokes - which is what decides how the daemon may type
//! a multi-line message into it.
//!
//! [`ModeTracker`] is a pure, incremental scanner like
//! [`OscParser`](crate::osc::OscParser): fed the output in whatever chunks
//! the reads return, it follows every private-mode set / reset (several
//! modes may be set in one sequence: `ESC [ ? 1049 ; 2004 h`), including one
//! split across reads, and a full reset (`ESC c`). It never changes the
//! stream. Memory is bounded: a sequence's parameters are kept only up to
//! [`MAX_PARAMS`] bytes; a longer one is not trusted.

/// The longest parameter string kept. Mode lists are a few dozen bytes.
pub const MAX_PARAMS: usize = 64;

/// The private mode number of bracketed paste.
pub const BRACKETED_PASTE: u32 = 2004;

const ESC: u8 = 0x1b;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Ground,
    /// Saw ESC.
    Escape,
    /// Inside `ESC [`.
    Csi,
}

/// The scanner, and the modes it has seen. One per terminal.
#[derive(Debug, Clone, Default)]
pub struct ModeTracker {
    phase: Phase,
    params: Vec<u8>,
    intermediates: bool,
    overflow: bool,
    bracketed_paste: bool,
}

impl ModeTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the program has bracketed paste on.
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }

    /// Scans `bytes`, the next piece of output. Returns whether any tracked
    /// mode changed.
    pub fn feed(&mut self, bytes: &[u8]) -> bool {
        let before = self.bracketed_paste;
        let mut index = 0;
        while index < bytes.len() {
            if self.phase == Phase::Ground {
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
            self.step(byte);
        }
        before != self.bracketed_paste
    }

    fn step(&mut self, byte: u8) {
        match self.phase {
            Phase::Ground => {
                if byte == ESC {
                    self.phase = Phase::Escape;
                }
            }
            Phase::Escape => {
                self.phase = match byte {
                    b'[' => {
                        self.params.clear();
                        self.intermediates = false;
                        self.overflow = false;
                        Phase::Csi
                    }
                    // RIS: a full reset turns every mode off.
                    b'c' => {
                        self.bracketed_paste = false;
                        Phase::Ground
                    }
                    ESC => Phase::Escape,
                    _ => Phase::Ground,
                };
            }
            Phase::Csi => match byte {
                ESC => self.phase = Phase::Escape,
                CAN | SUB => self.phase = Phase::Ground,
                0x30..=0x3f => {
                    if self.intermediates {
                        // A parameter after an intermediate is malformed.
                        self.overflow = true;
                    } else if self.params.len() < MAX_PARAMS {
                        self.params.push(byte);
                    } else {
                        self.overflow = true;
                    }
                }
                0x20..=0x2f => self.intermediates = true,
                0x40..=0x7e => {
                    self.phase = Phase::Ground;
                    if !self.overflow && !self.intermediates {
                        self.finish(byte);
                    }
                }
                // C0 controls inside a CSI are executed and ignored by
                // terminals; the sequence goes on.
                _ => {}
            },
        }
    }

    fn finish(&mut self, last: u8) {
        let on = match last {
            b'h' => true,
            b'l' => false,
            _ => return,
        };
        let Some(list) = self.params.strip_prefix(b"?") else {
            return;
        };
        let Ok(list) = std::str::from_utf8(list) else {
            return;
        };
        for mode in list.split(';') {
            if mode.parse::<u32>() == Ok(BRACKETED_PASTE) {
                self.bracketed_paste = on;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_and_off_in_one_or_several_modes() {
        let mut modes = ModeTracker::new();
        assert!(!modes.bracketed_paste());
        assert!(modes.feed(b"prompt> \x1b[?2004h"));
        assert!(modes.bracketed_paste());
        assert!(!modes.feed(b"\x1b[?2004h"), "already on: no change");
        assert!(modes.feed(b"\x1b[?2004l"));
        assert!(!modes.bracketed_paste());
        assert!(modes.feed(b"\x1b[?1049;2004;25h"));
        assert!(modes.bracketed_paste());
        assert!(!modes.feed(b"\x1b[?1049l"), "another mode only");
        assert!(modes.bracketed_paste());
    }

    #[test]
    fn a_sequence_split_at_every_point_is_followed() {
        let whole = b"ab\x1b[?2004hcd";
        for cut in 0..=whole.len() {
            let mut modes = ModeTracker::new();
            modes.feed(&whole[..cut]);
            modes.feed(&whole[cut..]);
            assert!(modes.bracketed_paste(), "cut at {cut}");
        }
    }

    #[test]
    fn lookalikes_and_noise_change_nothing() {
        let mut modes = ModeTracker::new();
        for noise in [
            &b"\x1b[2004h"[..], // not private: ANSI mode 2004
            b"\x1b[?20045h",
            b"\x1b[?2004m",
            b"\x1b[?2004 h",       // intermediate
            b"\x1b]0;\x1b[?2004h", // ESC aborts the OSC; but this CSI is real
        ] {
            modes.feed(noise);
        }
        assert!(modes.bracketed_paste(), "only the last one was a real set");
        let mut modes = ModeTracker::new();
        modes.feed(b"\x1b[31mred\x1b[0m\x1b[?20\x18\x1b[?2004l");
        assert!(!modes.bracketed_paste());
        let mut long = b"\x1b[?".to_vec();
        long.extend(std::iter::repeat_n(b'1', MAX_PARAMS + 10));
        long.extend_from_slice(b";2004h");
        modes.feed(&long);
        assert!(
            !modes.bracketed_paste(),
            "an over-long sequence is not trusted"
        );
        assert!(modes.feed(b"\x1b[?2004h"));
    }

    #[test]
    fn a_full_reset_turns_it_off() {
        let mut modes = ModeTracker::new();
        modes.feed(b"\x1b[?2004h");
        assert!(modes.feed(b"\x1bc"));
        assert!(!modes.bracketed_paste());
    }
}
