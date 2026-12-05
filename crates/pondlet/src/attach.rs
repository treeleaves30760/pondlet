//! `attach <agent>`: the agent's live terminal in yours.
//!
//! The detach key is **Ctrl-]** (byte `0x1d`, as telnet's escape): it is
//! not sent to the agent, and the agent keeps running. Your terminal is put
//! back as it was on every way out - detaching, the agent exiting, the
//! daemon going away, an error, a panic, a signal or a closed console (see
//! [`crate::term`]).

use std::io::Write;

use pondlet_core::APP;
use serde_json::json;

use crate::app::{CliError, Ctx, Done, require_terminal};
use crate::protocol::{ClientFrame, ServerFrame};
use crate::term::{self, Input, RawMode};
use crate::util::{b64_decode, b64_encode};

/// The detach key: Ctrl-].
pub const DETACH: u8 = 0x1d;

/// Splits typed bytes at the detach key: what to send, and whether the key
/// was pressed.
pub fn split_detach(bytes: &[u8]) -> (&[u8], bool) {
    match bytes.iter().position(|&byte| byte == DETACH) {
        Some(at) => (&bytes[..at], true),
        None => (bytes, false),
    }
}

pub fn attach(ctx: &Ctx, agent: &str) -> Result<Done, CliError> {
    require_terminal()?;
    let dir = Some(ctx.dir_string()?);
    let client = ctx.client()?;
    let (cols, rows) = term::size().unwrap_or((120, 32));
    let mut stream = client.attach(dir, agent, cols, rows)?;
    let writer = stream.writer();
    eprintln!(
        "{}",
        ctx.paint(
            crate::output::Paint::Dim,
            &format!("[{APP}] attached to {agent}; Ctrl-] detaches")
        )
    );
    let raw = RawMode::enable().map_err(|error| {
        CliError::new(
            crate::protocol::code::NEEDS_TERMINAL,
            format!("cannot put the terminal in raw mode: {error}"),
        )
    })?;

    // Keys and resizes go to the daemon from their own thread.
    let input = term::input();
    std::thread::spawn(move || {
        let send = |frame: &ClientFrame| crate::client::write_frame(&writer, frame).is_ok();
        while let Ok(event) = input.recv() {
            match event {
                Input::Bytes(bytes) => {
                    let (before, detach) = split_detach(&bytes);
                    if !before.is_empty()
                        && !send(&ClientFrame::In {
                            data: b64_encode(before),
                        })
                    {
                        return;
                    }
                    if detach {
                        let _ = send(&ClientFrame::Detach);
                        return;
                    }
                }
                Input::Resize(cols, rows) => {
                    if !send(&ClientFrame::Resize { cols, rows }) {
                        return;
                    }
                }
                Input::Closed => {
                    let _ = send(&ClientFrame::Detach);
                    writer.shutdown();
                    return;
                }
            }
        }
    });

    let mut out = std::io::stdout();
    let ending = loop {
        match stream.next_frame() {
            Ok(Some(ServerFrame::Out { data })) => {
                if let Some(bytes) = b64_decode(&data) {
                    let _ = out.write_all(&bytes);
                    let _ = out.flush();
                }
            }
            Ok(Some(ServerFrame::Exit { exit })) => {
                let how = match exit {
                    Some(exit) if exit.killed => "was stopped".to_owned(),
                    Some(exit) => match exit.code {
                        Some(code) => format!("exited with code {code}"),
                        None => "exited".to_owned(),
                    },
                    None => "exited".to_owned(),
                };
                break format!("{agent} {how}");
            }
            Ok(Some(ServerFrame::End { reason })) => break reason,
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break "the daemon closed the connection".to_owned(),
        }
    };
    drop(raw);
    // Leave the cursor on a fresh line, whatever the agent last drew.
    eprintln!();
    Ok(Done::new(
        json!({ "agent": agent, "ended": ending }),
        format!("[{APP}] {ending}\n"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_detach_key_is_not_sent() {
        assert_eq!(split_detach(b"abc"), (&b"abc"[..], false));
        assert_eq!(split_detach(b"ab\x1dcd"), (&b"ab"[..], true));
        assert_eq!(split_detach(b"\x1d"), (&b""[..], true));
    }
}
