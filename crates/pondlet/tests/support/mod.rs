//! Shared by the process-level tests: a throwaway config directory and
//! workspace, running the real `pondlet` binary, the stub agent, waiting.
//!
//! No real agent CLI is ever started: the stub agent is the test executable
//! itself, re-run as `<test exe> stub <mode> <pondlet exe>` (each test file
//! with this module has its own `main` that checks for that first).
//!
//! Process creation on a loaded machine can take seconds, so every wait is
//! long and waits on output or state, never on a fixed sleep.

#![allow(dead_code)]

#[cfg(windows)]
pub mod jobs;
pub mod stub;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// One line typed into a stub that reads its terminal in cooked mode, with
/// a bracketed paste read on to its end. A paste's line breaks are the
/// paste's, not Enters, but a Unix terminal's line discipline ends a read at
/// each one: a stub that took each read for a line typed saw one multi-line
/// message as several on Linux and macOS. Windows' console (ConPTY) ends no
/// line on a pasted LF and drops it, so the line breaks inside a paste are
/// dropped here too: the stubs read the same line on every platform. A real
/// agent CLI reads raw and takes the paste whole. Returns the bytes read; 0
/// at the end of input.
pub fn read_typed_line(stdin: &std::io::Stdin, line: &mut String) -> std::io::Result<usize> {
    use std::io::BufRead;
    line.clear();
    let mut total = 0;
    loop {
        let read = stdin.lock().read_line(line)?;
        total += read;
        let open_paste = line
            .rfind("\x1b[200~")
            .is_some_and(|start| !line[start..].contains("\x1b[201~"));
        if read == 0 || !open_paste {
            return Ok(total);
        }
        while line.ends_with(['\n', '\r']) {
            line.pop();
        }
    }
}

/// How long anything involving a process start may take.
pub const SLOW: Duration = Duration::from_secs(300);

pub fn pondlet_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_pondlet"))
}

/// The argv that makes the test executable act as a stub agent.
pub fn stub_argv(mode: &str) -> Vec<String> {
    vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "stub".to_owned(),
        mode.to_owned(),
        pondlet_exe().to_string_lossy().into_owned(),
    ]
}

/// A TOML array of literal strings (no escapes, so Windows paths are safe).
pub fn toml_argv(argv: &[String]) -> String {
    let items: Vec<String> = argv.iter().map(|arg| format!("'{arg}'")).collect();
    format!("[{}]", items.join(", "))
}

/// What a command printed and how it ended.
#[derive(Debug)]
pub struct Ran {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub wall: Duration,
}

impl Ran {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|error| panic!("not JSON ({error}): {self:?}"))
    }
}

/// A throwaway config directory and workspace folder.
pub struct Env {
    pub temp: tempfile::TempDir,
    /// `temp`'s folder, spelled canonically: build paths from this.
    pub root: PathBuf,
    pub config: PathBuf,
    pub ws: PathBuf,
}

impl Env {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        // The temp folder's canonical spelling, which is what pondlet prints:
        // a CI runner's `TEMP` is an 8.3 short name (`RUNNER~1`) on Windows,
        // and `/var` is a link to `/private/var` on macOS.
        let root = pondlet_core::paths::canonical(temp.path()).unwrap();
        let config = root.join("config");
        let ws = root.join("work space");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        Self {
            temp,
            root,
            config,
            ws,
        }
    }

    /// `pondlet <args>` against this config dir, from the workspace, as the
    /// user (no inherited credential), 80 columns, no colour forced.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(pondlet_exe());
        command
            .args(args)
            .current_dir(&self.ws)
            .env("PONDLET_CONFIG_DIR", &self.config)
            .env("COLUMNS", "80")
            .env_remove("PONDLET_TOKEN")
            .env_remove("CLICOLOR_FORCE")
            .env_remove("NO_COLOR")
            .stdin(Stdio::null());
        command
    }

    pub fn run(&self, args: &[&str]) -> Ran {
        run_command(self.command(args))
    }

    pub fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> Ran {
        let mut command = self.command(args);
        for (key, value) in env {
            command.env(key, value);
        }
        run_command(command)
    }

    /// Runs with `--json`, asserts success, returns the JSON.
    pub fn json(&self, args: &[&str]) -> Value {
        let mut all = args.to_vec();
        all.push("--json");
        let ran = self.run(&all);
        assert_eq!(ran.code, 0, "pondlet {args:?} failed: {ran:#?}");
        ran.json()
    }

    pub fn write_team(&self, text: &str) {
        std::fs::write(self.ws.join("pondlet.toml"), text).unwrap();
    }

    /// The daemon's pid, from `serve status --json`, if it runs.
    pub fn daemon_pid(&self) -> Option<u32> {
        let ran = self.run(&["serve", "status", "--json"]);
        (ran.code == 0).then(|| ran.json()["info"]["pid"].as_u64().unwrap() as u32)
    }

    /// Stops the daemon and checks it and its state file are gone.
    pub fn stop_daemon(&self) {
        let pid = self.daemon_pid();
        let ran = self.run(&["serve", "stop", "--json"]);
        assert_eq!(ran.code, 0, "{ran:#?}");
        if let Some(pid) = pid {
            assert_gone(pid);
        }
        assert!(!self.config.join("serve.json").exists(), "state file left");
    }

    /// Reads a file the stub writes, waiting for it to appear.
    #[track_caller]
    pub fn wait_file(&self, name: &str) -> String {
        let path = self.ws.join(name);
        let deadline = Instant::now() + SLOW;
        loop {
            if let Ok(text) = std::fs::read_to_string(&path) {
                return text;
            }
            assert!(
                Instant::now() < deadline,
                "{} never appeared",
                path.display()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn endpoint(&self) -> pondlet::endpoint::Endpoint {
        pondlet::endpoint::endpoint_for(&self.config).unwrap()
    }
}

impl Drop for Env {
    /// A test that failed half-way must not leave its daemon (and with it
    /// its agents) running: stop it, without panicking here.
    fn drop(&mut self) {
        if self.config.join("serve.json").exists() {
            let _ = self
                .command(&["serve", "stop", "--timeout", "30"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Default for Env {
    fn default() -> Self {
        Self::new()
    }
}

pub fn run_command(mut command: Command) -> Ran {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let started = Instant::now();
    let child = command.spawn().expect("spawn pondlet");
    let (sender, receiver) = std::sync::mpsc::channel::<std::io::Result<Output>>();
    std::thread::spawn(move || {
        let _ = sender.send(child.wait_with_output());
    });
    let output = receiver
        .recv_timeout(SLOW)
        .unwrap_or_else(|_| panic!("{command:?} did not finish in {SLOW:?}"))
        .unwrap();
    Ran {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        wall: started.elapsed(),
    }
}

/// Waits for a child this test started, at most [`SLOW`]; a child that does
/// not end is killed and the test fails naming `what` it was.
#[track_caller]
pub fn wait_child(child: &mut std::process::Child, what: &str) -> std::process::ExitStatus {
    let deadline = Instant::now() + SLOW;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{what} did not end in {SLOW:?}");
        }
        // Fine-grained: a bench reads its wall time from this.
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Waits until `pid` is gone (polling: there is no event for the death of
/// a process this test did not start).
#[track_caller]
pub fn assert_gone(pid: u32) {
    let deadline = Instant::now() + SLOW;
    while pondlet_term::tree::is_alive(pid) {
        assert!(Instant::now() < deadline, "process {pid} is still running");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The daemon's log, once it says `needle`.
#[track_caller]
pub fn await_log_line(env: &Env, needle: &str) -> String {
    let deadline = Instant::now() + SLOW;
    loop {
        let log = std::fs::read_to_string(env.config.join("serve.log")).unwrap_or_default();
        if log.contains(needle) {
            return log;
        }
        assert!(
            Instant::now() < deadline,
            "the log never said {needle:?}; it ends:\n{}",
            log.lines().rev().take(30).collect::<Vec<_>>().join("\n")
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The pid of the process the `<APP>_TEST_PAUSE_BEFORE_JOB` hook holds
/// (a brain or a mod's command started but not yet in a job), once the
/// daemon's log names it.
#[track_caller]
pub fn held_before_job(env: &Env) -> u32 {
    let needle = "is held before its job until the daemon stops (test hook)";
    let log = await_log_line(env, needle);
    let line = log.lines().find(|line| line.contains(needle)).unwrap();
    let (_, after) = line.split_once("(pid ").unwrap();
    let (pid, _) = after.split_once(')').unwrap();
    pid.parse().unwrap()
}

/// Waits until `check` holds, re-evaluating `fetch` (a status query) each
/// time; panics with the last value after [`SLOW`].
#[track_caller]
pub fn wait_until(
    what: &str,
    mut fetch: impl FnMut() -> Value,
    check: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + SLOW;
    loop {
        let value = fetch();
        if check(&value) {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}; last: {value:#}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// How long a wait that involves no process creation may take before it is
/// a failure: a pushed event, a stub's answer to bytes already typed.
pub const QUICK: Duration = Duration::from_secs(30);

/// The bound on a board write's own time, its sync to disk included (the
/// reply's `took_us`), at the 95th percentile. The push is timed without it
/// (design 7); this catches the daemon's own work on a write growing. On
/// GitHub's runners the write's p95 was at most 358 ms (Linux, 115 ms
/// median; other runs 150 ms and 0.6 ms), 65 ms on Windows and 2 ms on
/// macOS: the bound is over four times the worst seen, so a runner's slow
/// disk alone does not trip it.
pub const WRITE_P95_MS: f64 = 1500.0;

/// A pushed stream (`subscribe`, `attach`) read on a thread of its own, so
/// that a test waits for its next frame with a deadline: a hang becomes a
/// failure that says what it waited for and what it last saw. Dropping it
/// shuts the connection, which ends the thread.
pub struct Frames {
    frames: std::sync::mpsc::Receiver<std::io::Result<Option<pondlet::protocol::ServerFrame>>>,
    conn: pondlet::endpoint::Conn,
}

impl Frames {
    pub fn new(mut stream: pondlet::client::Stream) -> Self {
        let conn = stream.writer();
        let (sender, frames) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let frame = stream.next_frame();
                let end = !matches!(frame, Ok(Some(_)));
                if sender.send(frame).is_err() || end {
                    return;
                }
            }
        });
        Self { frames, conn }
    }

    /// The next frame, before `deadline`. Panics, naming `what` the test
    /// waits for and `last()` (what it last saw), on a timeout or when the
    /// stream ends.
    pub fn next(
        &self,
        deadline: Instant,
        what: &str,
        last: impl Fn() -> String,
    ) -> pondlet::protocol::ServerFrame {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.frames.recv_timeout(left) {
            Ok(Ok(Some(frame))) => frame,
            Ok(Ok(None)) => panic!(
                "the stream ended while waiting for {what}; last: {}",
                last()
            ),
            Ok(Err(error)) => panic!(
                "the stream failed ({error}) while waiting for {what}; last: {}",
                last()
            ),
            Err(_) => panic!("timed out waiting for {what}; last: {}", last()),
        }
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        self.conn.shutdown();
    }
}

/// The agent named `name` in an `ls`/`status` JSON.
pub fn agent<'a>(value: &'a Value, name: &str) -> &'a Value {
    let agents = if value.get("workspaces").is_some() {
        &value["workspaces"][0]["agents"]
    } else {
        &value["agents"]
    };
    agents
        .as_array()
        .and_then(|agents| agents.iter().find(|agent| agent["name"] == name))
        .unwrap_or_else(|| panic!("no agent {name} in {value:#}"))
}

/// A small runner for `harness = false` test files: runs each test, prints
/// cargo-like lines, and finally checks this process has no child left.
pub fn run_tests(tests: &[(&str, fn())]) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--list") {
        for (name, _) in tests {
            println!("{name}: test");
        }
        return;
    }
    let filter = args.iter().find(|arg| !arg.starts_with('-')).cloned();
    let selected: Vec<_> = tests
        .iter()
        .filter(|(name, _)| {
            filter
                .as_ref()
                .is_none_or(|filter| name.contains(filter.as_str()))
        })
        .collect();
    println!("\nrunning {} tests", selected.len());
    let mut failed = 0;
    for (name, test) in selected {
        let started = Instant::now();
        let passed = std::panic::catch_unwind(*test).is_ok();
        println!(
            "test {name} ... {} ({:.1}s)",
            if passed { "ok" } else { "FAILED" },
            started.elapsed().as_secs_f64()
        );
        if !passed {
            failed += 1;
        }
    }
    if pondlet_term::tree::child_pids(std::process::id()).is_some() {
        let deadline = Instant::now() + SLOW;
        loop {
            let left = pondlet_term::tree::child_pids(std::process::id()).unwrap_or_default();
            if left.is_empty() {
                println!("test no_process_left_behind ... ok");
                break;
            }
            if Instant::now() > deadline {
                println!("test no_process_left_behind ... FAILED: children {left:?}");
                failed += 1;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    println!(
        "\ntest result: {}. {failed} failed\n",
        if failed == 0 { "ok" } else { "FAILED" }
    );
    if failed > 0 {
        std::process::exit(101);
    }
}

/// Appends a control line for a stub.
pub fn ctl(env: &Env, name: &str, line: &str) {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(env.ws.join(format!("{name}.ctl")))
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

/// Every read the stub got: (ms since epoch, bytes).
pub fn reads(env: &Env, name: &str) -> Vec<(u64, Vec<u8>)> {
    let text = std::fs::read_to_string(env.ws.join(format!("{name}.bytes"))).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let (at, hex) = line.split_once(' ')?;
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            Some((at.parse().unwrap(), bytes))
        })
        .collect()
}

/// Everything the stub received, as one string.
pub fn received(env: &Env, name: &str) -> String {
    let all: Vec<u8> = reads(env, name).into_iter().flat_map(|(_, b)| b).collect();
    String::from_utf8_lossy(&all).into_owned()
}

/// What the stub printed: (ms, note).
pub fn printed(env: &Env, name: &str) -> Vec<(u64, String)> {
    std::fs::read_to_string(env.ws.join(format!("{name}.out")))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (at, note) = line.split_once(' ')?;
            Some((at.parse().unwrap(), note.to_owned()))
        })
        .collect()
}

/// The median of some durations, in milliseconds.
pub fn median_ms(samples: &mut [Duration]) -> f64 {
    samples.sort_unstable();
    samples[samples.len() / 2].as_secs_f64() * 1000.0
}

pub fn percentile_ms(samples: &mut [Duration], percent: usize) -> f64 {
    samples.sort_unstable();
    let index = (samples.len() * percent / 100).min(samples.len() - 1);
    samples[index].as_secs_f64() * 1000.0
}

pub fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
