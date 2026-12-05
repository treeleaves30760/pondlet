//! The WebSocket protocol (RFC 6455), as much of it as the page uses: the
//! opening handshake's accept value, and reading and writing frames. Text
//! messages carry the IPC frames; binary messages are refused; pings are
//! answered; a message may come in fragments (assembled up to
//! [`MAX_MESSAGE`]). Every frame from the browser must be masked (section
//! 5.1); none from the daemon is. No extension is offered, so no
//! compression.

use std::io::{self, Read, Write};

use super::sha1::sha1;
use crate::util::b64_encode;

/// The largest message the page may send (a long paste, base64).
pub const MAX_MESSAGE: usize = 1024 * 1024;

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub const OP_CONTINUATION: u8 = 0x0;
pub const OP_TEXT: u8 = 0x1;
pub const OP_BINARY: u8 = 0x2;
pub const OP_CLOSE: u8 = 0x8;
pub const OP_PING: u8 = 0x9;
pub const OP_PONG: u8 = 0xA;

/// Close codes (section 7.4.1).
pub const CLOSE_NORMAL: u16 = 1000;
pub const CLOSE_GOING_AWAY: u16 = 1001;
pub const CLOSE_PROTOCOL: u16 = 1002;
pub const CLOSE_UNSUPPORTED: u16 = 1003;
pub const CLOSE_POLICY: u16 = 1008;
pub const CLOSE_TOO_BIG: u16 = 1009;

/// `Sec-WebSocket-Accept` for a client's `Sec-WebSocket-Key`.
pub fn accept(key: &str) -> String {
    b64_encode(&sha1(format!("{}{GUID}", key.trim()).as_bytes()))
}

/// A key is the base64 of 16 bytes (section 4.1): 24 characters.
pub fn key_ok(key: &str) -> bool {
    crate::util::b64_decode(key.trim()).is_some_and(|bytes| bytes.len() == 16)
}

/// One message from the browser.
#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Ping(Vec<u8>),
    Pong,
    /// The browser closes (with its code, if it gave one).
    Close(Option<u16>),
}

/// Why reading stopped.
#[derive(Debug)]
pub enum WsError {
    Io(io::Error),
    /// Broke the protocol: close with this code.
    Protocol(u16, &'static str),
}

impl From<io::Error> for WsError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

struct Frame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
}

fn read_frame(reader: &mut impl Read, room: usize) -> Result<Frame, WsError> {
    let mut head = [0_u8; 2];
    reader.read_exact(&mut head)?;
    let fin = head[0] & 0x80 != 0;
    if head[0] & 0x70 != 0 {
        return Err(WsError::Protocol(CLOSE_PROTOCOL, "reserved bits set"));
    }
    let opcode = head[0] & 0x0f;
    let masked = head[1] & 0x80 != 0;
    if !masked {
        return Err(WsError::Protocol(CLOSE_PROTOCOL, "an unmasked frame"));
    }
    let length = match head[1] & 0x7f {
        126 => {
            let mut bytes = [0_u8; 2];
            reader.read_exact(&mut bytes)?;
            u64::from(u16::from_be_bytes(bytes))
        }
        127 => {
            let mut bytes = [0_u8; 8];
            reader.read_exact(&mut bytes)?;
            u64::from_be_bytes(bytes)
        }
        short => u64::from(short),
    };
    let control = opcode & 0x8 != 0;
    if control && (length > 125 || !fin) {
        return Err(WsError::Protocol(
            CLOSE_PROTOCOL,
            "a malformed control frame",
        ));
    }
    if length > room as u64 {
        return Err(WsError::Protocol(CLOSE_TOO_BIG, "the message is too large"));
    }
    let mut mask = [0_u8; 4];
    reader.read_exact(&mut mask)?;
    let mut payload = vec![0_u8; length as usize];
    reader.read_exact(&mut payload)?;
    for (index, byte) in payload.iter_mut().enumerate() {
        *byte ^= mask[index % 4];
    }
    Ok(Frame {
        fin,
        opcode,
        payload,
    })
}

/// Reads the next message, assembling fragments. Control frames between
/// fragments are returned as they come; the fragments read so far are kept
/// in `partial`.
pub fn read_message(
    reader: &mut impl Read,
    partial: &mut Option<Vec<u8>>,
) -> Result<Message, WsError> {
    loop {
        let room = MAX_MESSAGE.saturating_sub(partial.as_ref().map_or(0, Vec::len));
        let frame = read_frame(reader, room.max(125))?;
        match frame.opcode {
            OP_PING => return Ok(Message::Ping(frame.payload)),
            OP_PONG => return Ok(Message::Pong),
            OP_CLOSE => {
                let code = (frame.payload.len() >= 2)
                    .then(|| u16::from_be_bytes([frame.payload[0], frame.payload[1]]));
                return Ok(Message::Close(code));
            }
            OP_TEXT => {
                if partial.is_some() {
                    return Err(WsError::Protocol(
                        CLOSE_PROTOCOL,
                        "a new message inside a fragmented one",
                    ));
                }
                if frame.fin {
                    return text(frame.payload);
                }
                *partial = Some(frame.payload);
            }
            OP_CONTINUATION => {
                let Some(mut sofar) = partial.take() else {
                    return Err(WsError::Protocol(CLOSE_PROTOCOL, "a stray continuation"));
                };
                if sofar.len() + frame.payload.len() > MAX_MESSAGE {
                    return Err(WsError::Protocol(CLOSE_TOO_BIG, "the message is too large"));
                }
                sofar.extend_from_slice(&frame.payload);
                if frame.fin {
                    return text(sofar);
                }
                *partial = Some(sofar);
            }
            OP_BINARY => {
                return Err(WsError::Protocol(
                    CLOSE_UNSUPPORTED,
                    "binary messages are not taken",
                ));
            }
            _ => return Err(WsError::Protocol(CLOSE_PROTOCOL, "an unknown opcode")),
        }
    }
}

fn text(bytes: Vec<u8>) -> Result<Message, WsError> {
    String::from_utf8(bytes)
        .map(Message::Text)
        .map_err(|_| WsError::Protocol(1007, "a text message that is not UTF-8"))
}

/// A frame from the daemon: unmasked, final.
pub fn encode(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(0x80 | opcode);
    match payload.len() {
        len if len < 126 => out.push(len as u8),
        len if len <= usize::from(u16::MAX) => {
            out.push(126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            out.push(127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    out
}

pub fn close_frame(code: u16, reason: &str) -> Vec<u8> {
    let mut payload = code.to_be_bytes().to_vec();
    // A close frame's payload is at most 125 bytes.
    let mut reason = reason.as_bytes();
    if reason.len() > 123 {
        reason = &reason[..123];
        while !reason.is_empty() && std::str::from_utf8(reason).is_err() {
            reason = &reason[..reason.len() - 1];
        }
    }
    payload.extend_from_slice(reason);
    encode(OP_CLOSE, &payload)
}

pub fn write_text(writer: &mut impl Write, text: &str) -> io::Result<()> {
    writer.write_all(&encode(OP_TEXT, text.as_bytes()))
}

/// A frame as a browser sends it: masked. For the tests' client.
pub fn encode_masked(opcode: u8, payload: &[u8], fin: bool, mask: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(if fin { 0x80 } else { 0 } | opcode);
    match payload.len() {
        len if len < 126 => out.push(0x80 | len as u8),
        len if len <= usize::from(u16::MAX) => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&mask);
    out.extend(
        payload
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ mask[index % 4]),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rfc_example_accept_value() {
        assert_eq!(
            accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        assert!(key_ok("dGhlIHNhbXBsZSBub25jZQ=="));
        assert!(!key_ok("short"));
    }

    #[test]
    fn masked_text_fragments_and_control_frames() {
        let mut bytes = encode_masked(OP_TEXT, b"hel", false, [1, 2, 3, 4]);
        bytes.extend(encode_masked(OP_PING, b"p", true, [9, 9, 9, 9]));
        bytes.extend(encode_masked(OP_CONTINUATION, b"lo", true, [5, 6, 7, 8]));
        bytes.extend(encode_masked(
            OP_CLOSE,
            &1000_u16.to_be_bytes(),
            true,
            [0; 4],
        ));
        let mut reader = bytes.as_slice();
        let mut partial = None;
        assert_eq!(
            read_message(&mut reader, &mut partial).unwrap(),
            Message::Ping(b"p".to_vec())
        );
        assert_eq!(
            read_message(&mut reader, &mut partial).unwrap(),
            Message::Text("hello".into())
        );
        assert_eq!(
            read_message(&mut reader, &mut partial).unwrap(),
            Message::Close(Some(1000))
        );
    }

    #[test]
    fn what_is_refused() {
        let unmasked = encode(OP_TEXT, b"x");
        assert!(matches!(
            read_message(&mut unmasked.as_slice(), &mut None),
            Err(WsError::Protocol(CLOSE_PROTOCOL, _))
        ));
        let binary = encode_masked(OP_BINARY, b"x", true, [1; 4]);
        assert!(matches!(
            read_message(&mut binary.as_slice(), &mut None),
            Err(WsError::Protocol(CLOSE_UNSUPPORTED, _))
        ));
        let big = encode_masked(OP_TEXT, &vec![b'a'; MAX_MESSAGE + 1], true, [1; 4]);
        assert!(matches!(
            read_message(&mut big.as_slice(), &mut None),
            Err(WsError::Protocol(CLOSE_TOO_BIG, _))
        ));
        let bad_utf8 = encode_masked(OP_TEXT, &[0xff, 0xfe], true, [1; 4]);
        assert!(matches!(
            read_message(&mut bad_utf8.as_slice(), &mut None),
            Err(WsError::Protocol(1007, _))
        ));
        // Lengths of every encoding.
        for len in [0, 125, 126, 65_535, 65_536] {
            let frame = encode(OP_TEXT, &vec![b'x'; len]);
            assert!(frame.len() >= len + 2);
        }
    }
}
