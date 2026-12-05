//! The TUI's input: the bytes a terminal sends, decoded into keys, mouse
//! clicks, the wheel and pastes.
//!
//! Every platform delivers bytes as a VT terminal sends them: on Unix that
//! is what the terminal writes; on Windows the console's records are turned
//! into the same bytes ([`super::sys`]), so one parser serves both. It
//! understands SGR mouse reports (`ESC [ < b ; x ; y M`), bracketed paste
//! (`ESC [ 200 ~ … ESC [ 201 ~`) and - because a pseudo console can hand
//! them over - win32-input-mode key sequences (`ESC [ Vk ; Sc ; Uc ; Kd ;
//! Cs ; Rc _`). An ESC with nothing recognisable after it, at the end of
//! what arrived, is the Escape key.

use crate::term::{Key as ConsoleKey, key_bytes};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// Ctrl and a letter (`'c'` for Ctrl-C), or Ctrl-] (`']'`).
    Ctrl(char),
    Enter,
    Esc,
    Backspace,
    Tab,
    BackTab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Press,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Key(Key),
    /// A click or the wheel, at a 0-based cell.
    Mouse {
        x: u16,
        y: u16,
        kind: MouseKind,
    },
    Paste(String),
    /// The terminal window got the focus back (`ESC [ I`; on Windows, a
    /// console focus record, made that sequence while the TUI owns the
    /// screen).
    Focus,
}

/// A stateful decoder: a sequence split across reads waits for its end.
#[derive(Debug, Default)]
pub struct Parser {
    pending: Vec<u8>,
    paste: Option<Vec<u8>>,
}

const PASTE_BEGIN: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes what arrived. A sequence cut off at the end is kept for the
    /// next call, except a lone ESC, which is the Escape key.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut input = std::mem::take(&mut self.pending);
        input.extend_from_slice(bytes);
        let mut events = Vec::new();
        let mut index = 0;
        while index < input.len() {
            if let Some(paste) = &mut self.paste {
                match find(&input[index..], PASTE_END) {
                    Some(at) => {
                        paste.extend_from_slice(&input[index..index + at]);
                        let text = String::from_utf8_lossy(paste).into_owned();
                        self.paste = None;
                        events.push(Event::Paste(text));
                        index += at + PASTE_END.len();
                    }
                    None => {
                        // Keep a possible start of the end marker.
                        let rest = &input[index..];
                        let keep = (1..PASTE_END.len())
                            .rev()
                            .find(|length| rest.ends_with(&PASTE_END[..*length]))
                            .unwrap_or(0);
                        paste.extend_from_slice(&rest[..rest.len() - keep]);
                        self.pending = rest[rest.len() - keep..].to_vec();
                        return events;
                    }
                }
                continue;
            }
            let rest = &input[index..];
            match decode(rest) {
                Decoded::Event(event, length) => {
                    events.push(event);
                    index += length;
                }
                Decoded::Skip(length) => index += length,
                Decoded::PasteStart(length) => {
                    self.paste = Some(Vec::new());
                    index += length;
                }
                Decoded::Bytes(bytes, length) => {
                    // A win32-input-mode key: what it types, decoded again.
                    let mut inner = Parser::new();
                    events.extend(inner.feed(&bytes));
                    index += length;
                }
                Decoded::Incomplete => {
                    if rest == b"\x1b" {
                        events.push(Event::Key(Key::Esc));
                        index += 1;
                    } else {
                        self.pending = rest.to_vec();
                        return events;
                    }
                }
            }
        }
        events
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

enum Decoded {
    Event(Event, usize),
    Skip(usize),
    PasteStart(usize),
    Bytes(Vec<u8>, usize),
    Incomplete,
}

fn decode(bytes: &[u8]) -> Decoded {
    let first = bytes[0];
    if first == 0x1b {
        return escape(bytes);
    }
    let key = match first {
        b'\r' | b'\n' => Key::Enter,
        0x7f | 0x08 => Key::Backspace,
        b'\t' => Key::Tab,
        0x1d => Key::Ctrl(']'),
        0x01..=0x1a => Key::Ctrl(char::from(b'a' + first - 1)),
        0x00..=0x1f => return Decoded::Skip(1),
        _ => {
            let length = match first {
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                0x80..=0xbf | 0xf8..=0xff => return Decoded::Skip(1),
                _ => 1,
            };
            if bytes.len() < length {
                return Decoded::Incomplete;
            }
            return match std::str::from_utf8(&bytes[..length])
                .ok()
                .and_then(|text| text.chars().next())
            {
                Some(c) => Decoded::Event(Event::Key(Key::Char(c)), length),
                None => Decoded::Skip(1),
            };
        }
    };
    Decoded::Event(Event::Key(key), 1)
}

fn escape(bytes: &[u8]) -> Decoded {
    let Some(&second) = bytes.get(1) else {
        return Decoded::Incomplete;
    };
    match second {
        b'[' => csi(bytes),
        b'O' => match bytes.get(2) {
            None => Decoded::Incomplete,
            Some(&last) => match ss3_key(last) {
                Some(key) => Decoded::Event(Event::Key(key), 3),
                None => Decoded::Skip(3),
            },
        },
        0x1b => Decoded::Event(Event::Key(Key::Esc), 1),
        // Alt and a key: taken as the key alone.
        _ => Decoded::Event(Event::Key(Key::Esc), 1),
    }
}

fn ss3_key(last: u8) -> Option<Key> {
    Some(match last {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' => Key::End,
        _ => return None,
    })
}

fn csi(bytes: &[u8]) -> Decoded {
    // ESC [ then parameters (digits ; < ? :) then one final byte.
    let mut index = 2;
    let private = bytes.get(2) == Some(&b'<');
    if private {
        index += 1;
    }
    while index < bytes.len()
        && (bytes[index].is_ascii_digit() || bytes[index] == b';' || bytes[index] == b':')
    {
        index += 1;
        if index > 64 {
            return Decoded::Skip(index);
        }
    }
    let Some(&last) = bytes.get(index) else {
        return Decoded::Incomplete;
    };
    let length = index + 1;
    let params_text = std::str::from_utf8(&bytes[if private { 3 } else { 2 }..index]).unwrap_or("");
    let params: Vec<u32> = params_text
        .split(';')
        .map(|part| part.split(':').next().unwrap_or("").parse().unwrap_or(0))
        .collect();
    if private {
        if !matches!(last, b'M' | b'm') || params.len() != 3 {
            return Decoded::Skip(length);
        }
        let x = params[1].saturating_sub(1) as u16;
        let y = params[2].saturating_sub(1) as u16;
        let kind = match (params[0], last) {
            (0, b'M') => MouseKind::Press,
            (64, b'M') => MouseKind::WheelUp,
            (65, b'M') => MouseKind::WheelDown,
            _ => return Decoded::Skip(length),
        };
        return Decoded::Event(Event::Mouse { x, y, kind }, length);
    }
    if last == b'I' && params_text.is_empty() {
        return Decoded::Event(Event::Focus, length);
    }
    if last == b'_' && params.len() == 6 {
        // win32-input-mode: Vk ; Sc ; Uc ; Kd ; Cs ; Rc.
        let (vk, unit, down, control, repeat) =
            (params[0], params[2], params[3], params[4], params[5]);
        if down == 0 {
            return Decoded::Skip(length);
        }
        let character = char::from_u32(unit).filter(|_| unit != 0);
        let typed = key_bytes(&ConsoleKey {
            virtual_key: vk as u16,
            character,
            control,
        });
        let mut out = Vec::new();
        for _ in 0..repeat.max(1) {
            out.extend_from_slice(&typed);
        }
        return Decoded::Bytes(out, length);
    }
    if &bytes[..length] == PASTE_BEGIN {
        return Decoded::PasteStart(length);
    }
    let first = params.first().copied().unwrap_or(0);
    let key = match (last, first) {
        (b'A', _) => Key::Up,
        (b'B', _) => Key::Down,
        (b'C', _) => Key::Right,
        (b'D', _) => Key::Left,
        (b'H', _) => Key::Home,
        (b'F', _) => Key::End,
        (b'Z', _) => Key::BackTab,
        (b'~', 1 | 7) => Key::Home,
        (b'~', 4 | 8) => Key::End,
        (b'~', 3) => Key::Delete,
        (b'~', 5) => Key::PageUp,
        (b'~', 6) => Key::PageDown,
        _ => return Decoded::Skip(length),
    };
    Decoded::Event(Event::Key(key), length)
}

/// Turns win32-input-mode key sequences (`ESC [ Vk ; Sc ; Uc ; Kd ; Cs ;
/// Rc _`, which a pseudo console hands over in place of what was typed)
/// back into the bytes a VT terminal sends for those keys; a key-up is
/// dropped. Everything else passes untouched. A sequence cut off at the
/// end is kept for the next call. A pseudo console cuts its input
/// anywhere, even right after the ESC; once one such sequence has been
/// seen a trailing `ESC` or `ESC [` is held too (the Escape key itself
/// then comes as a whole sequence), before that it passes at once - it may
/// be the Escape key of an ordinary console.
#[derive(Debug, Default)]
pub struct Win32Input {
    pending: Vec<u8>,
    seen: bool,
}

pub fn decode_win32(bytes: &[u8], state: &mut Win32Input) -> Vec<u8> {
    let mut input = std::mem::take(&mut state.pending);
    input.extend_from_slice(bytes);
    let pending = &mut state.pending;
    let mut out = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        if input[index] == 0x1b && input.get(index + 1) == Some(&b'[') {
            let start = index + 2;
            let mut end = start;
            while end < input.len() && (input[end].is_ascii_digit() || input[end] == b';') {
                end += 1;
            }
            if end == input.len() {
                if end > start || state.seen {
                    // Possibly a sequence still arriving.
                    *pending = input[index..].to_vec();
                    return out;
                }
            } else if input[end] == b'_' {
                let params: Vec<u32> = std::str::from_utf8(&input[start..end])
                    .unwrap_or("")
                    .split(';')
                    .map(|part| part.parse().unwrap_or(0))
                    .collect();
                if params.len() == 6 {
                    state.seen = true;
                    let (vk, unit, down, control, repeat) =
                        (params[0], params[2], params[3], params[4], params[5]);
                    if down != 0 {
                        let typed = key_bytes(&ConsoleKey {
                            virtual_key: vk as u16,
                            character: char::from_u32(unit).filter(|_| unit != 0),
                            control,
                        });
                        for _ in 0..repeat.max(1) {
                            out.extend_from_slice(&typed);
                        }
                    }
                    index = end + 1;
                    continue;
                }
            }
        }
        if state.seen && input[index] == 0x1b && index + 1 == input.len() {
            // Possibly the start of a sequence still arriving.
            *pending = vec![0x1b];
            return out;
        }
        out.push(input[index]);
        index += 1;
    }
    out
}

/// Removes the detach key and everything after it: what to send to an
/// attached agent, and whether it was pressed.
pub fn split_detach(bytes: &[u8]) -> (&[u8], bool) {
    crate::attach::split_detach(bytes)
}

/// Drops SGR mouse reports from bytes on their way to an attached agent
/// (the TUI's own mouse mode may still be reporting while the terminal
/// switches over).
pub fn without_mouse(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"\x1b[<") {
            let mut end = index + 3;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b';') {
                end += 1;
            }
            if end < bytes.len() && matches!(bytes[end], b'M' | b'm') {
                index = end + 1;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(bytes: &[u8]) -> Vec<Event> {
        Parser::new().feed(bytes)
    }

    #[test]
    fn keys_and_special_keys() {
        assert_eq!(
            keys(b"q\r\x1b[A\x1b[B\x1bOC\x1b[5~\x1b[Z\x7f\x03\x1d"),
            [
                Event::Key(Key::Char('q')),
                Event::Key(Key::Enter),
                Event::Key(Key::Up),
                Event::Key(Key::Down),
                Event::Key(Key::Right),
                Event::Key(Key::PageUp),
                Event::Key(Key::BackTab),
                Event::Key(Key::Backspace),
                Event::Key(Key::Ctrl('c')),
                Event::Key(Key::Ctrl(']')),
            ]
        );
        assert_eq!(keys("語".as_bytes()), [Event::Key(Key::Char('語'))]);
        assert_eq!(keys(b"\x1b"), [Event::Key(Key::Esc)]);
    }

    #[test]
    fn mouse_reports_and_the_wheel() {
        assert_eq!(
            keys(b"\x1b[<0;10;5M\x1b[<0;10;5m\x1b[<64;1;1M\x1b[<65;2;3M\x1b[<2;1;1M"),
            [
                Event::Mouse {
                    x: 9,
                    y: 4,
                    kind: MouseKind::Press
                },
                Event::Mouse {
                    x: 0,
                    y: 0,
                    kind: MouseKind::WheelUp
                },
                Event::Mouse {
                    x: 1,
                    y: 2,
                    kind: MouseKind::WheelDown
                },
            ]
        );
    }

    #[test]
    fn a_sequence_split_across_reads_waits_for_its_end() {
        let mut parser = Parser::new();
        assert!(parser.feed(b"\x1b[").is_empty());
        assert!(parser.feed(b"<0;3").is_empty());
        assert_eq!(
            parser.feed(b";4M"),
            [Event::Mouse {
                x: 2,
                y: 3,
                kind: MouseKind::Press
            }]
        );
        let utf8 = "é".as_bytes();
        assert!(parser.feed(&utf8[..1]).is_empty());
        assert_eq!(parser.feed(&utf8[1..]), [Event::Key(Key::Char('é'))]);
    }

    #[test]
    fn a_paste_is_one_event_even_across_reads() {
        let mut parser = Parser::new();
        assert!(parser.feed(b"\x1b[200~hello\x1b").is_empty());
        assert_eq!(
            parser.feed(b"[31m world\nx\x1b[201~q"),
            [
                Event::Paste("hello\x1b[31m world\nx".into()),
                Event::Key(Key::Char('q'))
            ]
        );
    }

    #[test]
    fn win32_input_mode_keys_are_decoded() {
        // 'a' down, 'a' up, the up arrow down.
        assert_eq!(
            keys(b"\x1b[65;30;97;1;0;1_\x1b[65;30;97;0;0;1_\x1b[38;72;0;1;0;1_"),
            [Event::Key(Key::Char('a')), Event::Key(Key::Up)]
        );
    }

    #[test]
    fn win32_input_mode_becomes_plain_bytes_for_an_agent() {
        let mut pending = Win32Input::default();
        // Ctrl-] down and up, then 'x' down split across two reads.
        assert_eq!(
            decode_win32(b"\x1b[221;27;29;1;8;1_\x1b[221;27;29;0;8;1_", &mut pending),
            b"\x1d"
        );
        assert!(decode_win32(b"a\x1b[88;45;1", &mut pending) == b"a");
        assert_eq!(decode_win32(b"20;1;0;1_", &mut pending), b"x");
        // Cut right after the ESC, or after `ESC [` (seen: ConPTY does).
        assert_eq!(decode_win32(b"hell\x1b", &mut pending), b"hell");
        assert_eq!(decode_win32(b"[76;38;108;0;0;1_o", &mut pending), b"o");
        assert_eq!(decode_win32(b"\x1b[", &mut pending), b"");
        assert_eq!(decode_win32(b"79;24;111;1;0;1_", &mut pending), b"o");
        // Before any such sequence, plain input and a lone ESC pass at once.
        let mut fresh = Win32Input::default();
        assert_eq!(decode_win32(b"\x1b[A\x1b", &mut fresh), b"\x1b[A\x1b");
    }

    #[test]
    fn mouse_reports_are_not_passed_to_an_agent() {
        assert_eq!(without_mouse(b"a\x1b[<0;1;2Mb\x1b[<0;1;2mc"), b"abc");
        assert_eq!(without_mouse(b"\x1b[A"), b"\x1b[A");
    }
}
