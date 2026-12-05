//! `pondlet hook <tool> <event> [payload]`: what an agent CLI's hook runs.
//!
//! It reads the tool's payload (stdin, or for Codex's `notify` the last
//! argument), works out what it means ([`signal`]), sends one `hook` request
//! with the agent's own credential (`PONDLET_TOKEN`, inherited from the
//! agent) and exits - always with status 0 and with nothing on stdout but
//! the tool's neutral answer (`{}` for Gemini CLI, nothing for the rest), so
//! it can never block, retry or steer the turn it reports on.
//!
//! Everything runs under a time box ([`TIME_BOX`], `PONDLET_HOOK_TIMEOUT_MS`
//! overrides it): a daemon that is gone, slow or wedged costs the agent at
//! most that. It never starts a daemon, writes no file and prints no error.

use std::io::{Read, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use pondlet_core::env_var;
use serde_json::Value;

use super::Signal;
use crate::client::Client;
use crate::protocol::Request;

/// How long `pondlet hook` may take, all told.
pub const TIME_BOX: Duration = Duration::from_millis(2_000);

/// The most of a payload read from stdin.
pub const MAX_PAYLOAD: usize = 4 * 1024 * 1024;

/// The longest final message sent; the daemon cuts again.
pub const MAX_FINAL: usize = 64 * 1024;

/// What `event`'s payload means for `tool`. `None`: nothing to report.
pub fn signal(tool: &str, event: &str, payload: &Value) -> Option<Signal> {
    match tool {
        "claude" | "qwen" | "droid" => super::claude::signal(event, payload),
        "codex" => super::codex::signal(event, payload),
        "gemini" => super::gemini::signal(event, payload),
        _ => None,
    }
}

/// What the tool reads on stdout as "no decision".
pub fn neutral_output(tool: &str) -> &'static str {
    match tool {
        "gemini" => "{}",
        _ => "",
    }
}

/// The time box: `PONDLET_HOOK_TIMEOUT_MS` (100 ms to 30 s), else
/// [`TIME_BOX`].
pub fn time_box() -> Duration {
    std::env::var(env_var("HOOK_TIMEOUT_MS"))
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .map_or(TIME_BOX, |ms| Duration::from_millis(ms.clamp(100, 30_000)))
}

/// `text` cut to at most `limit` bytes on a character boundary.
pub fn cut(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// The request a payload makes, or `None`.
pub fn request(tool: &str, event: &str, payload: &Value) -> Option<Request> {
    let signal = signal(tool, event, payload)?;
    Some(Request::Hook {
        tool: tool.to_owned(),
        event: event.to_owned(),
        state: signal.state,
        message: signal.message,
        final_message: signal.final_message.map(|text| cut(&text, MAX_FINAL)),
        ends_turn: signal.ends_turn,
        turn: signal.turn,
        started_ms: None,
    })
}

/// When this process was created, ms since the epoch: what the daemon
/// orders hook events by, since each hook is a process of its own and
/// creating one can take seconds, so two can arrive in the other order.
/// Windows: the process's own creation time. Elsewhere, where creating a
/// process is quick, the moment this function first runs (at the very start
/// of `pondlet hook`).
pub fn process_started_ms() -> u64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the pseudo-handle of this process and four out-pointers.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        if ok != 0 {
            // 100 ns intervals since 1601-01-01; the epoch is 11644473600 s later.
            let ticks =
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
            let ms = (ticks / 10_000).saturating_sub(11_644_473_600_000);
            if ms > 0 {
                return ms;
            }
        }
    }
    pondlet_core::now_ms()
}

/// Runs `pondlet hook`. `args` are the words after `hook`: the tool, the
/// event, and for Codex's `notify` the payload. Always exits 0.
pub fn run(args: &[String]) -> ExitCode {
    // Read once, first: the order of this hook among the agent's others.
    let started_ms = process_started_ms();
    let tool = args.first().cloned().unwrap_or_default();
    let event = args.get(1).cloned().unwrap_or_default();
    let neutral = neutral_output(&tool);
    if !neutral.is_empty() {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(neutral.as_bytes());
        let _ = out.flush();
    }
    let Some(token) = std::env::var(env_var("TOKEN"))
        .ok()
        .filter(|token| !token.is_empty())
    else {
        // Not started by pondlet (a hook left in some settings file): quiet.
        return ExitCode::SUCCESS;
    };
    let inline = args.get(2..).and_then(<[String]>::last).cloned();
    let (done, finished) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let payload = match inline {
            Some(text) => serde_json::from_str(&text).unwrap_or(Value::Null),
            None => read_stdin(),
        };
        if let Some(mut request) = request(&tool, &event, &payload) {
            if let Request::Hook {
                started_ms: started,
                ..
            } = &mut request
            {
                *started = Some(started_ms);
            }
            send(&token, &request);
        }
        let _ = done.send(());
    });
    // Whatever happened - done, failed, or still waiting on a daemon that
    // does not answer - the agent's turn goes on.
    let _ = finished.recv_timeout(time_box());
    ExitCode::SUCCESS
}

fn read_stdin() -> Value {
    let mut bytes = Vec::new();
    let _ = std::io::stdin()
        .lock()
        .take(MAX_PAYLOAD as u64)
        .read_to_end(&mut bytes);
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

/// One request to the daemon named by the agent's environment. Never starts
/// one; every failure is silent.
fn send(token: &str, request: &Request) {
    let Ok(config_dir) = pondlet_core::paths::config_dir(None) else {
        return;
    };
    let Ok(endpoint) = crate::endpoint::endpoint_for(&config_dir) else {
        return;
    };
    if let Ok(mut client) = Client::connect(&endpoint, Some(token)) {
        let _ = client.request(request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pondlet_core::AgentState;
    use serde_json::json;

    #[test]
    fn a_payload_becomes_one_hook_request() {
        let request = request(
            "claude",
            "Stop",
            &json!({"last_assistant_message": "x".repeat(MAX_FINAL + 10)}),
        )
        .unwrap();
        let Request::Hook {
            tool,
            event,
            state,
            final_message,
            ends_turn,
            ..
        } = request
        else {
            panic!()
        };
        assert_eq!((tool.as_str(), event.as_str()), ("claude", "Stop"));
        assert_eq!(state, AgentState::Done);
        assert!(ends_turn);
        assert_eq!(final_message.unwrap().len(), MAX_FINAL);
        assert!(super::request("claude", "PreToolUse", &json!({})).is_none());
        assert!(super::request("vim", "Stop", &json!({})).is_none());
        assert_eq!(cut("aé", 2), "a");
        assert_eq!(neutral_output("gemini"), "{}");
        assert_eq!(neutral_output("claude"), "");
    }
}
