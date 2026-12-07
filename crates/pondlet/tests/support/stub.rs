//! The stub agent: what runs in an agent's terminal in the tests, instead of
//! a real agent CLI. `<test exe> stub <mode> <pondlet exe>`.
//!
//! Modes: `osc` announces its states with OSC 7501 and turns bracketed paste
//! on; `plain` says nothing about itself (the activity source is all there
//! is); `exit` exits at once (a process-creation baseline).
//!
//! It writes its credential to `<cwd>/<agent>.token` at start, so a test can
//! act as the agent in-process, and reads commands, one per line:
//! `work` / `done` / `blocked` / `idle` (osc states), `paste-off`,
//! `report <text>`, `report-blocked <text>`, `forbid` (runs a command the
//! agent may not), `exit <code>`; anything else is echoed as `GOT:<line>`.
//! Commands it runs (`pondlet …`) leave `<cwd>/<agent>.<tag>` with the exit
//! code, stdout and stderr.
//!
//! Mode `rec` is for the delivery rule, asserted on bytes: its input is raw
//! (no line editing, no echo; virtual-terminal input on Windows, so
//! bracketed paste arrives as sent), and it appends every read it gets to
//! `<agent>.bytes` as `<ms since epoch> <hex>`, one line per read. It is
//! steered through `<agent>.ctl` - lines appended by the test, never typed,
//! since typing is what the gate watches - and logs what it prints to
//! `<agent>.out` as `<ms> <text>`. Options after the pondlet path, as
//! `key=value`: `paste=on|off` (bracketed paste, default on), `start=idle|
//! working|none` (its first OSC 7501 state; `none` says nothing ever,
//! default idle), `confirm=yes|no` (on Enter, say `working` and, after
//! `turn` ms, `idle`; default yes), `turn=<ms>` (default 400), `echo=<ms>`
//! (after a read without Enter, print a line every 50 ms for that long, as a
//! program redrawing a paste would; default 0), `tty=on|off` (echo every
//! read back at once, as a shell or an agent CLI's line editor does - the
//! paste brackets left out, Enter as a new line; default on *(step 17)*:
//! the delivery rule presses Enter only once the text shows), `menu=on`
//! (*(step 17)* opens on a menu, as Codex's update prompt: it draws the
//! menu, shows nothing typed, and records any Enter or line break that
//! reaches it in `<agent>.menu`), `late=<ms>` (*(step 17)* busy for that
//! long after input arrives, then reads everything that arrived meanwhile
//! back to back, as a program on a loaded machine does),
//! `burst=<ms>` (*(step 17)* as Codex on Windows: an Enter read within that
//! long of other input is a line break, not a submit). Control
//! lines: `osc
//! <state>`, `paste on|off`, `noise <ms>` (print a line every 100 ms),
//! `hold` / `release` (confirm without going idle again), `report <text>`,
//! `env` (writes `<agent>.env`: its `PONDLET_BIN`, then its `PATH`),
//! `pondlet <tag> <arg>|<arg>|...` (runs pondlet as the agent with those
//! arguments, `|`-separated so one may hold spaces; the result goes to
//! `<agent>.<tag>`), `exit <code>`. The pondlet path may be a bare `pondlet`, looked up on
//! the stub's own `PATH`.
//!
//! Every stub but `exit` appends its pid to `<cwd>/<agent>.pids` at start.

use std::io::Write;
use std::path::Path;
use std::process::Command;

/// Becomes the stub if this process was started as one.
pub fn maybe_run() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("stub") {
        let mode = args.get(2).cloned().unwrap_or_default();
        let pondlet = args.get(3).cloned().unwrap_or_default();
        run(&mode, &pondlet);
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

fn osc(state: &str) {
    raw(format!("\x1b]7501;state={state}:app=stub\x07").as_bytes());
}

fn write_atomic(path: &Path, text: &str) {
    let temp = path.with_extension("partial");
    std::fs::write(&temp, text).unwrap();
    std::fs::rename(&temp, path).unwrap();
}

fn run_pondlet(pondlet: &str, name: &str, tag: &str, args: &[&str]) {
    let output = Command::new(pondlet).args(args).output();
    let text = match output {
        Ok(output) => format!(
            "{}\n{}\n---\n{}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(error) => format!("-1\n\n---\nspawn failed: {error}"),
    };
    write_atomic(Path::new(&format!("{name}.{tag}")), &text);
    say(&format!("DONE {tag}"));
}

fn run(mode: &str, pondlet: &str) -> ! {
    if mode == "exit" {
        std::process::exit(0);
    }
    // Every process that ran as this agent, one pid a line: a test counts
    // the ones still alive (no start may leave one nothing reaches).
    if let Ok(name) = std::env::var("PONDLET_AGENT")
        && let Ok(mut pids) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(format!("{name}.pids"))
    {
        let _ = writeln!(pids, "{}", std::process::id());
    }
    if mode == "rec" {
        rec::run(pondlet);
    }
    let name = std::env::var("PONDLET_AGENT").unwrap_or_else(|_| "stub".to_owned());
    if let Ok(token) = std::env::var("PONDLET_TOKEN") {
        write_atomic(Path::new(&format!("{name}.token")), &token);
    }
    let speaks = mode == "osc";
    // Every agent CLI, and bash, turn bracketed paste on (step 17: nothing
    // is typed into a terminal that has not).
    raw(b"\x1b[?2004h");
    say(&format!("READY {name}"));
    if speaks {
        osc("idle");
    }
    let stdin = std::io::stdin();
    let mut line = String::new();
    loop {
        match super::read_typed_line(&stdin, &mut line) {
            Ok(0) | Err(_) => std::process::exit(0),
            Ok(_) => {}
        }
        // Bracketed paste wraps a pasted line; the stub takes what is inside.
        let command = line
            .trim()
            .trim_start_matches("\x1b[200~")
            .trim_end_matches("\x1b[201~")
            .to_owned();
        match command.split_once(' ').unwrap_or((command.as_str(), "")) {
            ("work" | "done" | "blocked" | "idle", _) if speaks => {
                let state = if command == "work" {
                    "working"
                } else {
                    command.as_str()
                };
                osc(state);
                say(&format!("STATE {state}"));
            }
            ("paste-off", _) => {
                raw(b"\x1b[?2004l");
                say("PASTE OFF");
            }
            ("report", text) => run_pondlet(pondlet, &name, "report", &["report", text]),
            ("report-blocked", text) => {
                run_pondlet(pondlet, &name, "report", &["report", "--blocked", text]);
            }
            ("forbid", _) => run_pondlet(pondlet, &name, "forbid", &["send", "lead", "hi"]),
            ("raw-forbid", _) => {
                run_pondlet(pondlet, &name, "rawforbid", &["send", "--raw", "lead", "x"]);
            }
            ("exit", code) => std::process::exit(code.parse().unwrap_or(1)),
            _ => say(&format!("GOT:{command}")),
        }
    }
}

/// The recording stub (`rec`).
mod rec {
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use pondlet_core::now_ms;

    struct Out {
        log: Mutex<std::fs::File>,
    }

    impl Out {
        fn print(&self, bytes: &[u8], note: &str) {
            // Stamped before the write: a reader can see the bytes (the
            // daemon, a subscriber, a screen) before the note below is in
            // the file, but never earlier than the time the note says.
            let at = now_ms();
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(bytes);
            let _ = out.flush();
            drop(out);
            if let Ok(mut log) = self.log.lock() {
                let _ = writeln!(log, "{at} {note}");
                let _ = log.flush();
            }
        }

        fn osc(&self, state: &str) {
            self.print(
                format!("\x1b]7501;state={state}:app=stub\x07").as_bytes(),
                &format!("osc {state}"),
            );
        }
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[cfg(windows)]
    fn raw_input() {
        use windows_sys::Win32::System::Console::{
            ENABLE_VIRTUAL_TERMINAL_INPUT, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
        };
        // SAFETY: plain calls on this process's own input handle.
        unsafe {
            SetConsoleMode(
                GetStdHandle(STD_INPUT_HANDLE),
                ENABLE_VIRTUAL_TERMINAL_INPUT,
            );
        }
    }

    #[cfg(unix)]
    fn raw_input() {
        // SAFETY: termios on fd 0, filled by tcgetattr before use.
        unsafe {
            let mut termios: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut termios) == 0 {
                libc::cfmakeraw(&mut termios);
                libc::tcsetattr(0, libc::TCSANOW, &termios);
            }
        }
    }

    pub fn run(pondlet: &str) -> ! {
        let args: Vec<String> = std::env::args().skip(4).collect();
        let options: HashMap<String, String> = args
            .iter()
            .filter_map(|arg| arg.split_once('='))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        let option = |key: &str, default: &str| {
            options
                .get(key)
                .cloned()
                .unwrap_or_else(|| default.to_owned())
        };
        let name = std::env::var("PONDLET_AGENT").unwrap_or_else(|_| "stub".to_owned());
        if let Ok(token) = std::env::var("PONDLET_TOKEN") {
            super::write_atomic(std::path::Path::new(&format!("{name}.token")), &token);
        }
        raw_input();
        let out = Arc::new(Out {
            log: Mutex::new(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(format!("{name}.out"))
                    .unwrap(),
            ),
        });
        let mut bytes_log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(format!("{name}.bytes"))
            .unwrap();
        // Only control lines written after this stub started: a stub started
        // again (after a restart) must not replay the last one's. Counted
        // before it says it is ready - a test that writes a line as soon as
        // it sees the stub idle must not have it counted as old.
        let ctl_seen = std::fs::read_to_string(format!("{name}.ctl"))
            .map(|text| text.lines().count())
            .unwrap_or(0);
        if option("paste", "on") == "on" {
            out.print(b"\x1b[?2004h", "paste on");
        }
        out.print(format!("READY {name}\r\n").as_bytes(), "ready");
        let start = option("start", "idle");
        if start != "none" {
            out.osc(&start);
        }
        let confirm = option("confirm", "yes") == "yes";
        let turn: u64 = option("turn", "400").parse().unwrap_or(400);
        let echo: u64 = option("echo", "0").parse().unwrap_or(0);
        let tty = option("tty", "on") == "on";
        let menu = option("menu", "off") == "on";
        let late: u64 = option("late", "0").parse().unwrap_or(0);
        let burst: u64 = option("burst", "0").parse().unwrap_or(0);
        if menu {
            out.print(
                b"Update available 1.0 -> 2.0\r\n> 1. Update now (deletes everything)\r\n  2. Skip\r\nenter continue\r\n",
                "menu",
            );
        }
        let hold = Arc::new(AtomicBool::new(false));

        // The control file.
        {
            let out = Arc::clone(&out);
            let hold = Arc::clone(&hold);
            let name = name.clone();
            let pondlet = pondlet.to_owned();
            std::thread::spawn(move || {
                let path = format!("{name}.ctl");
                let mut done = ctl_seen;
                loop {
                    std::thread::sleep(Duration::from_millis(20));
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    let lines: Vec<&str> = text.lines().collect();
                    // Only whole lines: the last one may still be written.
                    let complete = if text.ends_with('\n') {
                        lines.len()
                    } else {
                        lines.len().saturating_sub(1)
                    };
                    for line in &lines[done..complete] {
                        let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
                        match command {
                            "osc" => out.osc(rest),
                            "paste" if rest == "on" => out.print(b"\x1b[?2004h", "paste on"),
                            "paste" => out.print(b"\x1b[?2004l", "paste off"),
                            "noise" => {
                                let until = now_ms() + rest.parse::<u64>().unwrap_or(1000);
                                let mut count = 0;
                                while now_ms() < until {
                                    count += 1;
                                    out.print(format!("noise {count}\r\n").as_bytes(), "noise");
                                    std::thread::sleep(Duration::from_millis(100));
                                }
                            }
                            "hold" => hold.store(true, Ordering::SeqCst),
                            "release" => hold.store(false, Ordering::SeqCst),
                            "report" => {
                                super::run_pondlet(&pondlet, &name, "report", &["report", rest])
                            }
                            "pondlet" => {
                                let (tag, args) = rest.split_once(' ').unwrap_or((rest, ""));
                                let args: Vec<&str> = args.split('|').collect();
                                super::run_pondlet(&pondlet, &name, tag, &args);
                            }
                            "env" => super::write_atomic(
                                std::path::Path::new(&format!("{name}.env")),
                                &format!(
                                    "{}\n{}\n",
                                    std::env::var("PONDLET_BIN").unwrap_or_default(),
                                    std::env::var("PATH").unwrap_or_default()
                                ),
                            ),
                            "exit" => std::process::exit(rest.parse().unwrap_or(1)),
                            _ => {}
                        }
                    }
                    done = complete;
                }
            });
        }

        // A reader thread takes the bytes as they arrive; this loop sees
        // them `late` ms after (a busy program).
        let (sender, chunks) = std::sync::mpsc::channel::<(u64, Vec<u8>)>();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin();
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                match stdin.read(&mut buffer) {
                    Ok(0) | Err(_) => {
                        let _ = sender.send((0, Vec::new()));
                        return;
                    }
                    Ok(read) => {
                        let _ = sender.send((now_ms(), buffer[..read].to_vec()));
                    }
                }
            }
        });
        let mut last_input_ms = 0_u64;
        // Inside a bracketed paste (it may span reads): a line break there
        // is the paste's, not a key.
        let mut in_paste = false;
        // `late`: what arrived while it was busy, read back to back.
        let mut backlog: std::collections::VecDeque<(u64, Vec<u8>)> =
            std::collections::VecDeque::new();
        loop {
            let (arrived, chunk) = match backlog.pop_front() {
                Some(next) => next,
                None => {
                    let Ok((arrived, chunk)) = chunks.recv() else {
                        std::process::exit(0)
                    };
                    if late > 0 && !chunk.is_empty() {
                        let due = arrived + late;
                        let now = now_ms();
                        if due > now {
                            std::thread::sleep(Duration::from_millis(due - now));
                        }
                        while let Ok(next) = chunks.try_recv() {
                            backlog.push_back(next);
                        }
                    }
                    (arrived, chunk)
                }
            };
            if chunk.is_empty() {
                std::process::exit(0);
            }
            let read_ms = now_ms();
            let chunk = &chunk[..];
            let _ = writeln!(bytes_log, "{} {}", arrived, hex(chunk));
            let _ = bytes_log.flush();
            if menu {
                // A menu shows nothing typed; an Enter or a line break
                // outside a paste is a choice made.
                let mut key_break = false;
                let mut at = 0;
                while at < chunk.len() {
                    if chunk[at..].starts_with(b"\x1b[200~") {
                        in_paste = true;
                        at += 6;
                        continue;
                    }
                    if chunk[at..].starts_with(b"\x1b[201~") {
                        in_paste = false;
                        at += 6;
                        continue;
                    }
                    if !in_paste && (chunk[at] == b'\r' || chunk[at] == b'\n') {
                        key_break = true;
                    }
                    at += 1;
                }
                if key_break {
                    let mut file = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(format!("{name}.menu"))
                        .unwrap();
                    let _ = writeln!(file, "{} {}", read_ms, hex(chunk));
                    let _ = file.flush();
                }
                continue;
            }
            // `burst`: an Enter read within `burst` ms of other input is a
            // line break in the input, not a submit (Codex on Windows).
            let enter_is_newline = burst > 0
                && chunk.contains(&b'\r')
                && (chunk.len() > 1 || read_ms.saturating_sub(last_input_ms) < burst);
            last_input_ms = read_ms;
            if enter_is_newline {
                let _ = writeln!(bytes_log, "{read_ms} newline");
                let _ = bytes_log.flush();
                out.print(b"\r\n", "newline");
                continue;
            }
            if tty {
                let shown = String::from_utf8_lossy(chunk)
                    .replace("\x1b[200~", "")
                    .replace("\x1b[201~", "")
                    .replace('\r', "\r\n");
                out.print(shown.as_bytes(), "tty");
            }
            if chunk.contains(&b'\r') {
                if confirm {
                    out.osc("working");
                    let out = Arc::clone(&out);
                    let hold = Arc::clone(&hold);
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(turn));
                        if !hold.load(Ordering::SeqCst) {
                            out.osc("idle");
                        }
                    });
                }
            } else if echo > 0 {
                let out = Arc::clone(&out);
                std::thread::spawn(move || {
                    // A line every 50 ms, looked for every 5 ms: one long
                    // sleep can overrun (a macOS CI runner's 50 ms sleep took
                    // up to 195 ms), and a pause as long as the delivery
                    // rule's quiet reads as a program that stopped.
                    let until = now_ms() + echo;
                    let mut next = now_ms();
                    while now_ms() < until {
                        if now_ms() >= next {
                            out.print(b".\r\n", "echo");
                            next = now_ms() + 50;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                });
            }
        }
    }
}
