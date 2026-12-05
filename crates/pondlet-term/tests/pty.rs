//! The built-in PTY backend against real processes.
//!
//! No agent CLI is needed: the stub program is this very test executable,
//! started with an environment variable that makes `main` behave as the stub
//! instead of running tests (see [`stub`]). That is why this file has its own
//! `main` (`harness = false` in the manifest).
//!
//! Every test that starts a process waits for its `removed` event and checks
//! that the process (and, where there is one, its child) is gone; after all
//! tests, the runner checks that this process has no children left at all
//! (on Windows that includes the ConPTY hosts).
//!
//! Process creation on a loaded Windows machine can take seconds, so waits
//! are long and wait on output or events, never on a fixed sleep.

use std::io::{BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pondlet_core::{
    AgentState, Backend, BackendError, BackendEvent, ByteStream, Change, Observation,
    ObservationSink, RecvError, Size, Source, TerminalId, TerminalInfo, TerminalSpec, env_var,
};
use pondlet_term::tree::{child_pids, is_alive};
use pondlet_term::{PtyBackend, PtyOptions};

/// How long anything involving a process start may take.
const SLOW: Duration = Duration::from_secs(180);

fn stub_var() -> String {
    env_var("TERM_TEST_STUB")
}

// ---------------------------------------------------------------- the stub

mod stub {
    use super::*;

    pub fn run(mode: &str) -> ! {
        match mode {
            "echo" => echo(),
            "tree" => tree(),
            "orphan" => orphan(),
            "sleep" => sleep_forever(),
            "args" => args(),
            "exit7" => {
                say("BYE");
                std::process::exit(7);
            }
            other => {
                eprintln!("unknown stub mode {other}");
                std::process::exit(2);
            }
        }
    }

    fn say(line: &str) {
        let mut out = std::io::stdout().lock();
        let _ = write!(out, "{line}\r\n");
        let _ = out.flush();
    }

    fn raw(bytes: &[u8]) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(bytes);
        let _ = out.flush();
    }

    /// Says each of its arguments on a line of its own, whether the batch
    /// file's variable reached it, then waits for a line and exits.
    fn args() -> ! {
        for arg in std::env::args().skip(1) {
            say(&format!("ARG:{arg}|"));
        }
        let leaked = std::env::var_os(pondlet_core::env_var("BATCH_LINE")).is_some();
        say(&format!("LEAKED:{leaked}"));
        say("ARGS-END");
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        std::process::exit(0)
    }

    fn sleep_forever() -> ! {
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }

    /// Reads lines and answers them, one command per line.
    fn echo() -> ! {
        say("READY");
        let stdin = std::io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.lock().read_line(&mut line) {
                Ok(0) | Err(_) => std::process::exit(0),
                Ok(_) => {}
            }
            let command = line.trim();
            if command == "size" {
                let (cols, rows) = terminal_size();
                say(&format!("SIZE {cols}x{rows}"));
            } else if command == "osc" {
                // One sequence in two writes with a pause, so it reaches the
                // reader in more than one read.
                raw(b"\x1b]7501;sta");
                std::thread::sleep(Duration::from_millis(300));
                raw(b"te=blocked:app=stub\x1b\\");
                say("OSC-SENT");
            } else if let Some(code) = command.strip_prefix("exit ") {
                std::process::exit(code.parse().unwrap_or(1));
            } else {
                say(&format!("GOT:{command}"));
            }
        }
    }

    /// Starts a grandchild, says both pids, then waits to be killed.
    fn tree() -> ! {
        let exe = std::env::current_exe().unwrap();
        let grandchild = std::process::Command::new(exe)
            .env(stub_var(), "sleep")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        say(&format!("PIDS {} {}", std::process::id(), grandchild.id()));
        // Deliberately never waits on it: the backend must end it.
        std::mem::forget(grandchild);
        sleep_forever()
    }

    /// Waits for a line (so the backend has surely adopted it), starts a
    /// grandchild in the background - `sleep 1000 &` - says both pids, and
    /// exits without waiting for it.
    fn orphan() -> ! {
        say("READY");
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let exe = std::env::current_exe().unwrap();
        let grandchild = std::process::Command::new(exe)
            .env(stub_var(), "sleep")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        say(&format!(
            "PIDS {} {} END",
            std::process::id(),
            grandchild.id()
        ));
        std::mem::forget(grandchild);
        std::process::exit(0)
    }

    #[cfg(unix)]
    fn terminal_size() -> (u16, u16) {
        // SAFETY: TIOCGWINSZ fills a winsize; a zeroed one is a valid start.
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut size) };
        (size.ws_col, size.ws_row)
    }

    #[cfg(windows)]
    fn terminal_size() -> (u16, u16) {
        use windows_sys::Win32::System::Console::{
            CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
        };
        // SAFETY: a zeroed CONSOLE_SCREEN_BUFFER_INFO is a valid out-buffer.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) };
        let window = info.srWindow;
        (
            u16::try_from(window.Right - window.Left + 1).unwrap_or(0),
            u16::try_from(window.Bottom - window.Top + 1).unwrap_or(0),
        )
    }
}

// --------------------------------------------------------------- helpers

fn spec(mode: &str, size: Size) -> TerminalSpec {
    TerminalSpec {
        argv: vec![
            std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        ],
        cwd: std::env::temp_dir(),
        env: vec![(stub_var(), mode.to_owned())],
        size,
    }
}

/// Reads `stream` (its replay first) until `needle` has appeared, and
/// returns everything read so far.
fn read_until(stream: &ByteStream, seen: &mut Vec<u8>, needle: &str) -> String {
    if seen.is_empty() {
        seen.extend_from_slice(&stream.replay);
    }
    let deadline = Instant::now() + SLOW;
    loop {
        let text = String::from_utf8_lossy(seen).into_owned();
        if text.contains(needle) {
            return text;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            !left.is_zero(),
            "timed out waiting for {needle:?}; got {text:?}"
        );
        match stream.recv_timeout(left) {
            Ok(chunk) => seen.extend_from_slice(&chunk),
            Err(RecvError::Timeout) => {}
            Err(other) => panic!("stream ended ({other:?}) before {needle:?}; got {text:?}"),
        }
    }
}

fn wait_event(
    events: &Receiver<BackendEvent>,
    what: &str,
    mut matches: impl FnMut(&BackendEvent) -> bool,
) -> BackendEvent {
    let deadline = Instant::now() + SLOW;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {what}");
        match events.recv_timeout(left) {
            Ok(event) if matches(&event) => return event,
            Ok(_) => {}
            Err(error) => panic!("no {what}: {error}"),
        }
    }
}

fn removed(events: &Receiver<BackendEvent>, id: &TerminalId) -> BackendEvent {
    wait_event(
        events,
        &format!("removed {id}"),
        |event| matches!(event, BackendEvent::Removed { id: gone, .. } if gone == id),
    )
}

/// Waits (polling the process table, there being no event for the death of
/// a process we did not start) until `pid` is gone.
fn assert_gone(pid: u32) {
    let deadline = Instant::now() + SLOW;
    while is_alive(pid) {
        assert!(Instant::now() < deadline, "process {pid} is still running");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn start(backend: &PtyBackend, mode: &str, size: Size) -> (TerminalInfo, ByteStream) {
    let info = backend.create(&spec(mode, size)).expect("create");
    let stream = backend.subscribe(&info.id).expect("subscribe");
    (info, stream)
}

fn finish(backend: &PtyBackend, events: &Receiver<BackendEvent>, info: &TerminalInfo) {
    match backend.kill(&info.id) {
        Ok(()) | Err(BackendError::NotFound(_)) => {}
        Err(error) => panic!("kill: {error}"),
    }
    removed(events, &info.id);
    assert_gone(info.pid.unwrap());
    assert!(backend.shutdown(SLOW));
}

// ----------------------------------------------------------------- tests

fn round_trip() {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let (info, stream) = start(&backend, "echo", Size::new(80, 24));
    wait_event(
        &events,
        "added",
        |event| matches!(event, BackendEvent::Added { id, pid } if *id == info.id && *pid == info.pid),
    );
    assert!(info.pid.is_some());
    assert_eq!(backend.list().unwrap().len(), 1);
    let mut seen = Vec::new();
    read_until(&stream, &mut seen, "READY");
    backend.send(&info.id, b"hello world\r").unwrap();
    read_until(&stream, &mut seen, "GOT:hello world");
    backend.send(&info.id, b"exit 0\r").unwrap();
    let BackendEvent::Removed { exit, .. } = removed(&events, &info.id) else {
        unreachable!()
    };
    let exit = exit.expect("an exit status");
    assert_eq!((exit.code, exit.killed), (Some(0), false));
    // The stream ends after the last byte, and the terminal is gone.
    loop {
        match stream.recv_timeout(SLOW) {
            Ok(_) => {}
            Err(end) => {
                assert_eq!(end, RecvError::Closed);
                break;
            }
        }
    }
    assert!(backend.list().unwrap().is_empty());
    assert!(matches!(
        backend.send(&info.id, b"x"),
        Err(BackendError::NotFound(_))
    ));
    assert_gone(info.pid.unwrap());
    assert!(backend.shutdown(SLOW));
}

fn exit_status_is_reported() {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let info = backend.create(&spec("exit7", Size::new(80, 24))).unwrap();
    let BackendEvent::Removed { pid, exit, .. } = removed(&events, &info.id) else {
        unreachable!()
    };
    assert_eq!(pid, info.pid);
    let exit = exit.expect("an exit status");
    assert_eq!(exit.code, Some(7), "{exit:?}");
    assert!(!exit.killed);
    assert!(exit.signal.is_none());
    assert!(backend.list().unwrap().is_empty());
    assert_gone(info.pid.unwrap());
}

fn kill_ends_the_whole_tree() {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let (info, stream) = start(&backend, "tree", Size::new(80, 24));
    let mut seen = Vec::new();
    // "PIDS <child> <grandchild>" and something after it, so the second
    // number is known to be complete.
    let pids = |text: &str| -> Option<(u32, u32)> {
        let rest = &text[text.find("PIDS ")? + 5..];
        let (child, rest) = rest.split_once(' ')?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || digits == rest.len() {
            return None;
        }
        Some((child.parse().ok()?, rest[..digits].parse().ok()?))
    };
    read_until(&stream, &mut seen, "PIDS ");
    let (child, grandchild) = loop {
        if let Some(found) = pids(&String::from_utf8_lossy(&seen)) {
            break found;
        }
        let chunk = stream
            .recv_timeout(SLOW)
            .expect("the rest of the PIDS line");
        seen.extend_from_slice(&chunk);
    };
    let pids = [child, grandchild];
    assert_eq!(Some(child), info.pid);
    assert!(is_alive(child) && is_alive(grandchild), "{pids:?}");

    backend.kill(&info.id).unwrap();
    let BackendEvent::Removed { exit, .. } = removed(&events, &info.id) else {
        unreachable!()
    };
    assert!(exit.expect("an exit status").killed);
    assert_gone(child);
    assert_gone(grandchild);
    assert!(backend.shutdown(SLOW));
}

/// A program that exits by itself leaves nothing running: what it started
/// in the background is ended when its terminal is retired (Windows: the
/// job closes; Unix: its process group is signalled). On Unix this failed
/// before the group was ended on retirement; it was never run there.
fn an_exit_leaves_no_background_process() {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let (info, stream) = start(&backend, "orphan", Size::new(80, 24));
    let mut seen = Vec::new();
    read_until(&stream, &mut seen, "READY");
    backend.send(&info.id, b"go\r").unwrap();
    let text = read_until(&stream, &mut seen, " END");
    let line = &text[text.find("PIDS ").expect("the PIDS line")..];
    let numbers: Vec<u32> = line
        .split_whitespace()
        .skip(1)
        .take(2)
        .map(|field| field.parse().unwrap())
        .collect();
    let (child, grandchild) = (numbers[0], numbers[1]);
    assert_eq!(Some(child), info.pid);
    let BackendEvent::Removed { exit, .. } = removed(&events, &info.id) else {
        unreachable!()
    };
    assert_eq!(exit.expect("an exit status").code, Some(0));
    assert_gone(child);
    assert_gone(grandchild);
    assert!(backend.shutdown(SLOW));
}

fn several_subscribers_follow_one_terminal() {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let (info, first) = start(&backend, "echo", Size::new(80, 24));
    let second = backend.subscribe(&info.id).unwrap();
    let (mut seen_first, mut seen_second) = (Vec::new(), Vec::new());
    read_until(&first, &mut seen_first, "READY");
    read_until(&second, &mut seen_second, "READY");
    backend.send(&info.id, b"ping\r").unwrap();
    read_until(&first, &mut seen_first, "GOT:ping");
    read_until(&second, &mut seen_second, "GOT:ping");

    // A late subscriber gets the recent output as replay, then the rest.
    let late = backend.subscribe(&info.id).unwrap();
    let replay = String::from_utf8_lossy(&late.replay).into_owned();
    assert!(
        replay.contains("READY") && replay.contains("GOT:ping"),
        "{replay:?}"
    );
    assert!(!replay.contains("GOT:pong"));
    backend.send(&info.id, b"pong\r").unwrap();
    let mut seen_late = Vec::new();
    let text = read_until(&late, &mut seen_late, "GOT:pong");
    assert_eq!(text.matches("GOT:ping").count(), 1, "no overlap: {text:?}");
    read_until(&first, &mut seen_first, "GOT:pong");

    // Dropping one subscriber does not disturb the others.
    drop(second);
    backend.send(&info.id, b"again\r").unwrap();
    read_until(&first, &mut seen_first, "GOT:again");
    finish(&backend, &events, &info);
}

fn the_replay_is_bounded() {
    let backend = PtyBackend::with_options(PtyOptions {
        replay_bytes: 64,
        ..PtyOptions::default()
    });
    let events = backend.events().unwrap();
    let (info, stream) = start(&backend, "echo", Size::new(200, 24));
    let mut seen = Vec::new();
    read_until(&stream, &mut seen, "READY");
    backend
        .send(&info.id, format!("{}\r", "z".repeat(150)).as_bytes())
        .unwrap();
    read_until(&stream, &mut seen, &format!("GOT:{}", "z".repeat(150)));
    let late = backend.subscribe(&info.id).unwrap();
    assert!(late.replay.len() <= 64, "{}", late.replay.len());
    assert!(!late.replay.is_empty());
    finish(&backend, &events, &info);
}

fn resize_reaches_the_program() {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let (info, stream) = start(&backend, "echo", Size::new(80, 24));
    let mut seen = Vec::new();
    read_until(&stream, &mut seen, "READY");
    backend.send(&info.id, b"size\r").unwrap();
    read_until(&stream, &mut seen, "SIZE 80x24");

    backend.resize(&info.id, Size::new(100, 30)).unwrap();
    wait_event(&events, "changed", |event| {
        matches!(event, BackendEvent::Changed { id, change: Change::Resized { size }, .. }
            if *id == info.id && *size == Size::new(100, 30))
    });
    assert_eq!(backend.list().unwrap()[0].size, Size::new(100, 30));
    backend.send(&info.id, b"size\r").unwrap();
    read_until(&stream, &mut seen, "SIZE 100x30");
    assert!(matches!(
        backend.resize(&info.id, Size::new(0, 10)),
        Err(BackendError::Invalid(_))
    ));
    finish(&backend, &events, &info);
}

fn osc_and_activity_become_observations() {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let seen_observations: Arc<Mutex<Vec<Observation>>> = Arc::default();
    let (notify, observed) = std::sync::mpsc::channel::<Observation>();
    let notify = Mutex::new(notify);
    let sink: Arc<dyn ObservationSink> = {
        let seen = Arc::clone(&seen_observations);
        Arc::new(move |observation: Observation| {
            seen.lock().unwrap().push(observation.clone());
            let _ = notify.lock().unwrap().send(observation);
        })
    };
    let source = backend.state_source().expect("a state source");
    assert_eq!(source.provides(), [Source::Osc, Source::Activity]);
    source.start(sink).unwrap();

    let (info, stream) = start(&backend, "echo", Size::new(80, 24));
    let mut seen = Vec::new();
    read_until(&stream, &mut seen, "READY");
    backend.send(&info.id, b"osc\r").unwrap();
    read_until(&stream, &mut seen, "OSC-SENT");
    let deadline = Instant::now() + SLOW;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let observation = observed.recv_timeout(left).unwrap_or_else(|_| {
            panic!(
                "no osc observation; output was {:?}",
                String::from_utf8_lossy(&seen)
            )
        });
        if observation.source == Source::Osc {
            assert_eq!(observation.agent, info.id.as_str());
            assert_eq!(observation.state, AgentState::Blocked);
            break;
        }
    }
    let all = seen_observations.lock().unwrap().clone();
    assert!(
        all.iter()
            .any(|o| o.source == Source::Activity && o.agent == info.id.as_str()),
        "{all:?}"
    );
    source.stop();
    finish(&backend, &events, &info);
}

/// Sending, resizing, subscribing and listing start no process: the set of
/// this process's children is the same before and after a burst of them.
fn operations_spawn_nothing() {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let (info, stream) = start(&backend, "echo", Size::new(80, 24));
    let mut seen = Vec::new();
    read_until(&stream, &mut seen, "READY");
    let me = std::process::id();
    let Some(mut before) = child_pids(me) else {
        eprintln!("    (child enumeration unavailable here; spawn count not checked)");
        finish(&backend, &events, &info);
        return;
    };
    before.sort_unstable();
    for round in 0..50 {
        backend
            .send(&info.id, format!("n{round}\r").as_bytes())
            .unwrap();
        backend
            .resize(&info.id, Size::new(80 + (round % 5), 24))
            .unwrap();
        drop(backend.subscribe(&info.id).unwrap());
        assert_eq!(backend.list().unwrap().len(), 1);
    }
    read_until(&stream, &mut seen, "GOT:n49");
    let mut after = child_pids(me).unwrap();
    after.sort_unstable();
    assert_eq!(before, after, "an operation started a process");
    finish(&backend, &events, &info);
}

fn bad_requests_are_refused_cleanly() {
    let backend = PtyBackend::new();
    let mut empty = spec("echo", Size::new(80, 24));
    empty.argv.clear();
    assert!(matches!(
        backend.create(&empty),
        Err(BackendError::Invalid(_))
    ));
    let tiny = spec("echo", Size::new(0, 24));
    assert!(matches!(
        backend.create(&tiny),
        Err(BackendError::Invalid(_))
    ));
    let mut missing = spec("echo", Size::new(80, 24));
    missing.argv = vec!["this-program-does-not-exist-anywhere".to_owned()];
    assert!(matches!(
        backend.create(&missing),
        Err(BackendError::Spawn(_))
    ));
    assert!(backend.list().unwrap().is_empty());
    let ghost = TerminalId::from("t-999");
    assert!(matches!(
        backend.subscribe(&ghost),
        Err(BackendError::NotFound(_))
    ));
    assert!(matches!(
        backend.kill(&ghost),
        Err(BackendError::NotFound(_))
    ));
    assert!(matches!(
        backend.resize(&ghost, Size::new(80, 24)),
        Err(BackendError::NotFound(_))
    ));
    assert!(backend.shutdown(SLOW));
}

fn dropping_the_backend_kills_its_terminals() {
    let backend = PtyBackend::new();
    let (info, stream) = start(&backend, "echo", Size::new(80, 24));
    let mut seen = Vec::new();
    read_until(&stream, &mut seen, "READY");
    drop(backend);
    assert_gone(info.pid.unwrap());
}

// ------------------------------------------- finding the program (Windows)

/// A folder for `tool`-named stand-ins, put first on the `PATH` of the
/// terminals started from it.
#[cfg(windows)]
struct Tools {
    dir: tempfile::TempDir,
}

#[cfg(windows)]
impl Tools {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    /// An extensionless script, as npm and mise put next to a program.
    fn script(&self) {
        std::fs::write(self.path("tool"), b"#!/bin/sh\nexec tool.exe \"$@\"\n").unwrap();
    }

    /// A real executable: a copy of the stub (this test program).
    fn exe(&self) {
        std::fs::copy(std::env::current_exe().unwrap(), self.path("tool.exe")).unwrap();
    }

    /// A batch file that runs the stub with `via-cmd` and its own arguments.
    fn cmd(&self) {
        let exe = std::env::current_exe().unwrap();
        let body = format!("@\"{}\" via-cmd %*\r\n", exe.display());
        std::fs::write(self.path("tool.cmd"), body).unwrap();
    }

    fn spec(&self, argv: &[&str], pathext: Option<&str>) -> TerminalSpec {
        let mut env = vec![
            (stub_var(), "args".to_owned()),
            ("PATH".to_owned(), self.dir.path().display().to_string()),
        ];
        if let Some(pathext) = pathext {
            env.push(("PATHEXT".to_owned(), pathext.to_owned()));
        }
        TerminalSpec {
            argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
            cwd: std::env::temp_dir(),
            env,
            size: Size::new(400, 50),
        }
    }
}

/// Starts `spec`, returns the arguments the stub received and whether the
/// batch variable reached it, and ends the terminal.
#[cfg(windows)]
fn received(spec: &TerminalSpec) -> (Vec<String>, bool) {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let info = backend.create(spec).expect("create");
    assert_eq!(
        info.argv, spec.argv,
        "the terminal reports the argv as given"
    );
    let stream = backend.subscribe(&info.id).unwrap();
    let mut seen = Vec::new();
    let text = read_until(&stream, &mut seen, "ARGS-END");
    let args = text
        .match_indices("ARG:")
        .map(|(at, _)| {
            let rest = &text[at + 4..];
            rest[..rest.find("|\r").expect("an argument's end")].to_owned()
        })
        .collect();
    let leaked = text.contains("LEAKED:true");
    backend.send(&info.id, b"\r").unwrap();
    removed(&events, &info.id);
    assert_gone(info.pid.unwrap());
    assert!(backend.shutdown(SLOW));
    (args, leaked)
}

/// The cause of "%1 is not a valid Win32 application" with `run =
/// ["codex"]`: the folder holds `codex` (a script) and `codex.exe`.
#[cfg(windows)]
fn a_bare_name_finds_the_program_not_the_script() {
    let tools = Tools::new();
    tools.script();
    tools.exe();
    let (args, _) = received(&tools.spec(&["tool", "one", "two words"], None));
    assert_eq!(args, ["one", "two words"]);
}

#[cfg(windows)]
fn a_batch_file_receives_its_arguments_intact() {
    let tools = Tools::new();
    tools.cmd();
    let sent = [
        "plain",
        "two words",
        "a&b",
        "50%",
        "%PATH%",
        "!v!",
        "x|y<z>w^",
        r#"say "hi""#,
        r"C:\dir\",
        "",
    ];
    let mut argv = vec!["tool"];
    argv.extend(sent);
    let (args, leaked) = received(&tools.spec(&argv, None));
    let mut expected = vec!["via-cmd"];
    expected.extend(sent);
    assert_eq!(args, expected);
    assert!(!leaked, "the batch line's variable reached the program");
}

#[cfg(windows)]
fn pathext_order_is_respected() {
    let tools = Tools::new();
    tools.exe();
    tools.cmd();
    let (args, _) = received(&tools.spec(&["tool", "x"], None));
    assert_eq!(args, ["x"], "default PATHEXT: .EXE before .CMD");
    let (args, _) = received(&tools.spec(&["tool", "x"], Some(".CMD;.EXE")));
    assert_eq!(args, ["via-cmd", "x"], "PATHEXT=.CMD;.EXE");
}

#[cfg(windows)]
fn a_name_with_a_path_is_taken_as_given() {
    let tools = Tools::new();
    tools.script();
    tools.exe();
    let backend = PtyBackend::new();
    // The script itself, named by its path: started as given, and refused
    // by Windows - not swapped for `tool.exe`.
    let script = tools.path("tool").display().to_string();
    let Err(BackendError::Spawn(error)) = backend.create(&tools.spec(&[&script], None)) else {
        panic!("a script named by its path was started");
    };
    assert!(error.contains("193") || error.contains("Win32"), "{error}");
    // The program, named by its path.
    let exe = tools.path("tool.exe").display().to_string();
    let (args, _) = received(&tools.spec(&[&exe, "z"], None));
    assert_eq!(args, ["z"]);
    // Nothing found: the error names what was searched.
    let Err(BackendError::Spawn(error)) = backend.create(&tools.spec(&["no-such-tool"], None))
    else {
        panic!("a missing program was started");
    };
    let folder = tools.dir.path().display().to_string();
    assert!(
        error.contains("no-such-tool.EXE") && error.contains(&folder),
        "{error}"
    );
    assert!(backend.list().unwrap().is_empty());
    assert!(backend.shutdown(SLOW));
}

// ---------------------------------------------------------------- runner

type Test = (&'static str, fn());

/// Run side by side: they only look at their own processes.
const PARALLEL: &[Test] = &[
    ("round_trip", round_trip),
    ("exit_status_is_reported", exit_status_is_reported),
    ("kill_ends_the_whole_tree", kill_ends_the_whole_tree),
    (
        "an_exit_leaves_no_background_process",
        an_exit_leaves_no_background_process,
    ),
    (
        "several_subscribers_follow_one_terminal",
        several_subscribers_follow_one_terminal,
    ),
    ("the_replay_is_bounded", the_replay_is_bounded),
    ("resize_reaches_the_program", resize_reaches_the_program),
    (
        "osc_and_activity_become_observations",
        osc_and_activity_become_observations,
    ),
    (
        "bad_requests_are_refused_cleanly",
        bad_requests_are_refused_cleanly,
    ),
    (
        "dropping_the_backend_kills_its_terminals",
        dropping_the_backend_kills_its_terminals,
    ),
    #[cfg(windows)]
    (
        "a_bare_name_finds_the_program_not_the_script",
        a_bare_name_finds_the_program_not_the_script,
    ),
    #[cfg(windows)]
    (
        "a_batch_file_receives_its_arguments_intact",
        a_batch_file_receives_its_arguments_intact,
    ),
    #[cfg(windows)]
    ("pathext_order_is_respected", pathext_order_is_respected),
    #[cfg(windows)]
    (
        "a_name_with_a_path_is_taken_as_given",
        a_name_with_a_path_is_taken_as_given,
    ),
];

/// Run alone: they count this process's children.
const SERIAL: &[Test] = &[("operations_spawn_nothing", operations_spawn_nothing)];

fn run_one(name: &str, test: fn()) -> bool {
    let started = Instant::now();
    let passed = catch_unwind(AssertUnwindSafe(test)).is_ok();
    println!(
        "test {name} ... {} ({:.1}s)",
        if passed { "ok" } else { "FAILED" },
        started.elapsed().as_secs_f64()
    );
    passed
}

fn main() {
    if let Ok(mode) = std::env::var(stub_var()) {
        stub::run(&mode);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let filter = args.iter().find(|arg| !arg.starts_with('-')).cloned();
    if args.iter().any(|arg| arg == "--list") {
        for (name, _) in PARALLEL.iter().chain(SERIAL) {
            println!("{name}: test");
        }
        return;
    }
    let selected = |tests: &[Test]| -> Vec<Test> {
        tests
            .iter()
            .filter(|(name, _)| {
                filter
                    .as_ref()
                    .is_none_or(|filter| name.contains(filter.as_str()))
            })
            .copied()
            .collect()
    };
    let parallel = selected(PARALLEL);
    let serial = selected(SERIAL);
    println!("\nrunning {} tests", parallel.len() + serial.len());
    let mut results: Vec<bool> = std::thread::scope(|scope| {
        let handles: Vec<_> = parallel
            .iter()
            .map(|&(name, test)| scope.spawn(move || run_one(name, test)))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap_or(false))
            .collect()
    });
    for &(name, test) in &serial {
        results.push(run_one(name, test));
    }

    // Nothing may be left behind: no child of this process at all.
    let mut leak_free = true;
    if child_pids(std::process::id()).is_some() {
        let deadline = Instant::now() + SLOW;
        loop {
            let left = child_pids(std::process::id()).unwrap_or_default();
            if left.is_empty() {
                println!("test no_process_left_behind ... ok");
                break;
            }
            if Instant::now() > deadline {
                println!("test no_process_left_behind ... FAILED: children {left:?}");
                leak_free = false;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        results.push(leak_free);
    }

    let passed = results.iter().filter(|passed| **passed).count();
    let failed = results.len() - passed;
    println!(
        "\ntest result: {}. {passed} passed; {failed} failed\n",
        if failed == 0 { "ok" } else { "FAILED" }
    );
    if failed > 0 {
        std::process::exit(101);
    }
}
