//! `serve start | status | stop | restart | logs`, and starting the daemon
//! on demand.
//!
//! Liveness is always a connection to the endpoint and a hello, never a pid
//! lookup: a pid in the state file may long since belong to something else.
//! The state file only says what to clean up when nothing answers.
//!
//! The daemon is the one process a command may start, and only when it
//! needs a daemon and none answers; this file is the only place in the
//! crate that creates a process (a test holds it to that).

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use pondlet_core::{APP, Backend, BackendEvent, RecvError, Size, TerminalSpec, env_var};
use pondlet_term::PtyBackend;
use serde_json::json;

use crate::app::{CliError, Ctx, Done, not_running};
use crate::client::{Client, ClientError};
use crate::endpoint;
use crate::files;
use crate::protocol::{Request, ServeInfo, ServerFrame, code};

/// How long to wait for a started daemon's ready line. Generous: creating a
/// process can take seconds on a loaded machine. `<APP>_START_TIMEOUT_MS`
/// overrides it.
fn start_timeout() -> Duration {
    std::env::var(env_var("START_TIMEOUT_MS"))
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or(Duration::from_secs(120), Duration::from_millis)
}

/// What a started daemon said.
pub enum Started {
    Ready {
        pid: u32,
        ready_ms: f64,
    },
    /// Another daemon got there first; it is the one to talk to.
    Exists,
}

/// Starts `<exe> serve run` detached from this process: its own session or
/// process group, no console, stdin closed, stdout a pipe for the one ready
/// line, stderr appended to the log. Waits for the ready line.
pub fn spawn_daemon(config_dir: &Path, on_demand: bool) -> Result<Started, CliError> {
    let io =
        |what: &str, error: std::io::Error| CliError::new(code::IO, format!("{what}: {error}"));
    pondlet_core::fs_util::private_dir(config_dir)
        .map_err(|message| CliError::new(code::IO, format!("config directory: {message}")))?;
    // Absolute: the daemon runs from inside it, where a relative path would
    // name somewhere else.
    let config_dir = &pondlet_core::paths::canonical(config_dir)
        .map_err(|error| io("config directory", error))?;
    let exe = std::env::current_exe().map_err(|error| io("cannot find this program", error))?;
    let mut log = std::fs::OpenOptions::new();
    log.create(true).append(true);
    #[cfg(unix)]
    {
        // The daemon's log is the user's alone, like the rest of the tree.
        use std::os::unix::fs::OpenOptionsExt;
        log.mode(0o600);
    }
    let log = log
        .open(files::log_file(config_dir))
        .map_err(|error| io("cannot open the log", error))?;
    let mut command = Command::new(exe);
    command.args(["serve", "run"]);
    if on_demand {
        command.arg("--on-demand");
    }
    command
        .env(env_var("CONFIG_DIR"), config_dir)
        .env_remove(env_var("TOKEN"))
        // Not the user's folder: a daemon holding it open would keep it
        // from being removed (on Windows) for as long as it runs.
        .current_dir(config_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(log);
    let child = detach_and_spawn(&mut command).map_err(|error| {
        CliError::new(code::FAILED, format!("cannot start the daemon: {error}"))
    })?;
    read_ready(child, config_dir)
}

#[cfg(unix)]
fn detach_and_spawn(command: &mut Command) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe; it only makes the child a session
    // leader, away from this terminal's job control and hang-ups.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    command.spawn()
}

#[cfg(windows)]
fn detach_and_spawn(command: &mut Command) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    // This process's own standard handles must not leak into the daemon: a
    // caller reading this command's output through a pipe would otherwise
    // wait for the daemon to exit before seeing end-of-file.
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: plain calls on this process's own handles.
        unsafe {
            let handle = GetStdHandle(which);
            if !handle.is_null() {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
    match command.spawn() {
        // A job that does not allow breakaway: start inside it instead.
        Err(error) if error.raw_os_error() == Some(5) => {
            command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
            command.spawn()
        }
        other => other,
    }
}

fn read_ready(mut child: std::process::Child, config_dir: &Path) -> Result<Started, CliError> {
    let Some(stdout) = child.stdout.take() else {
        return Err(CliError::new(code::FAILED, "the daemon has no stdout"));
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(line);
    });
    // The child is not waited for: it outlives this command.
    drop(child);
    let failed = |message: String| {
        let tail = files::log_tail(config_dir, 5).join("\n");
        CliError::new(code::FAILED, format!("the daemon did not start: {message}"))
            .hint(if tail.is_empty() {
                "the log is empty".to_owned()
            } else {
                format!("the log ends:\n{tail}")
            })
            .next(format!("{APP} serve logs"))
    };
    let line = receiver
        .recv_timeout(start_timeout())
        .map_err(|_| failed("no word from it in time".to_owned()))?;
    let mut words = line.split_whitespace();
    match words.next() {
        Some("ready") => {
            let pid = words.next().and_then(|pid| pid.parse().ok()).unwrap_or(0);
            let ready_ms = words.next().and_then(|ms| ms.parse().ok()).unwrap_or(0.0);
            Ok(Started::Ready { pid, ready_ms })
        }
        Some("exists") => Ok(Started::Exists),
        Some("error") => Err(failed(line.trim_start_matches("error").trim().to_owned())),
        _ => Err(failed("it exited without a word".to_owned())),
    }
}

fn info_text(ctx: &Ctx, headline: &str, info: &ServeInfo) -> String {
    let mode = if info.idles_out {
        "started on demand; exits when idle"
    } else {
        "never exits on idleness"
    };
    format!(
        "{headline}\n  pid       {}\n  version   {} (protocol {})\n  endpoint  {}\n  log       {}\n  since     {} ago ({mode})\n  agents    {} running in {} workspace(s)\n",
        info.pid,
        info.version,
        info.protocol,
        info.endpoint,
        info.log,
        crate::output::ago(Some(info.started_at_ms)),
        info.agents_running,
        info.workspaces,
    )
    .replace(headline, &ctx.paint(crate::output::Paint::Green, headline))
}

/// What [`remove_stale`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stale {
    /// The state file (and on Unix the socket) were a dead daemon's: gone.
    Removed,
    /// A daemon holds the lock - alive, starting or stopping - so nothing
    /// was removed: its files are not stale.
    Held,
    /// The state file is not the one that was read (a daemon started
    /// meanwhile, or another command cleaned it): left as it is.
    Changed,
}

/// Removes what a dead daemon left - its state file and, on Unix, its
/// socket - only when that is provably stale: under the daemon's own lock
/// (a daemon holds it for its whole life, and takes it before it creates
/// either file), and only while the state file is still `seen`, the one
/// read before the failed connection. Without the lock, a daemon starting
/// between that connection and the removal would lose its socket and could
/// never be reached again.
pub fn remove_stale(
    config_dir: &Path,
    endpoint: &endpoint::Endpoint,
    seen: &files::ServeState,
) -> Stale {
    let Ok(_held) = pondlet_core::file_lock::FileLock::acquire_timeout(
        &files::lock_file(config_dir),
        Duration::ZERO,
    ) else {
        return Stale::Held;
    };
    if files::read_state(config_dir).as_ref() != Some(seen) {
        return Stale::Changed;
    }
    let _ = std::fs::remove_file(files::state_file(config_dir));
    endpoint::remove_stale(endpoint);
    Stale::Removed
}

fn connect_plain(ctx: &Ctx) -> Result<Option<Client>, CliError> {
    match Client::connect(&ctx.endpoint()?, None) {
        Ok(client) => Ok(Some(client)),
        Err(ClientError::NotRunning) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub fn start(ctx: &Ctx) -> Result<Done, CliError> {
    if let Some(mut client) = connect_plain(ctx)? {
        let mut info: ServeInfo = client.call(&Request::Info)?;
        if info.idles_out {
            // Started on demand: an explicit start keeps it.
            info = client.call(&Request::Keep)?;
        }
        return Ok(Done::new(
            json!({ "status": "already-running", "info": info }),
            info_text(ctx, "already running", &info),
        ));
    }
    let started = Instant::now();
    spawn_daemon(&ctx.config_dir, false)?;
    let mut client = connect_plain(ctx)?.ok_or_else(not_running)?;
    let mut info: ServeInfo = client.call(&Request::Info)?;
    if info.idles_out {
        // Another command's on-demand daemon won the race.
        info = client.call(&Request::Keep)?;
    }
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut text = info_text(ctx, "started", &info);
    text.push_str(&format!(
        "  ready in  {:.1} ms in the daemon; {wall_ms:.0} ms here, process creation included\n",
        info.ready_ms
    ));
    Ok(Done::new(
        json!({ "status": "started", "info": info, "wall_ms": wall_ms }),
        text,
    ))
}

pub fn status(ctx: &Ctx) -> Result<Done, CliError> {
    let state = files::read_state(&ctx.config_dir);
    let endpoint = ctx.endpoint()?;
    match connect_plain(ctx)? {
        Some(mut client) => {
            let info: ServeInfo = client.call(&Request::Info)?;
            Ok(Done::new(
                json!({ "status": "running", "info": info }),
                info_text(ctx, "running", &info),
            ))
        }
        None => match state {
            Some(stale) => match remove_stale(&ctx.config_dir, &endpoint, &stale) {
                // *(fix)* A daemon holds the lock: it is starting (or
                // stopping), and its files are not stale.
                Stale::Held => Ok(Done {
                    json: json!({ "status": "starting", "cleaned": false, "state": stale }),
                    text: format!(
                        "{}: nothing answers at {} yet, but a daemon holds its lock (it is \
                         starting or stopping); nothing was removed\nnext:\n  {APP} serve status\n",
                        ctx.paint(crate::output::Paint::Yellow, "starting"),
                        endpoint.display
                    ),
                    exit: 3,
                }),
                removed => Ok(Done {
                    json: json!({
                        "status": "stale",
                        "cleaned": removed == Stale::Removed,
                        "state": stale
                    }),
                    text: format!(
                        "{}: a state file said pid {} served {}, but nothing answers there; {}\
                         \nnext:\n  {APP} serve start\n",
                        ctx.paint(crate::output::Paint::Yellow, "stale"),
                        stale.pid,
                        stale.endpoint,
                        if removed == Stale::Removed {
                            "removed the state file"
                        } else {
                            "the state file has changed since, so it was left"
                        }
                    ),
                    exit: 4,
                }),
            },
            None => Ok(Done {
                json: json!({ "status": "stopped", "endpoint": endpoint.display }),
                text: format!("stopped\nnext:\n  {APP} serve start\n"),
                exit: 3,
            }),
        },
    }
}

pub fn stop(ctx: &Ctx, timeout: u64) -> Result<Done, CliError> {
    let endpoint = ctx.endpoint()?;
    let state_seen = files::read_state(&ctx.config_dir);
    let client = match Client::connect(&endpoint, ctx.token.as_deref()) {
        Ok(client) => client,
        Err(ClientError::NotRunning) => {
            // Read before nothing answered; removed only if provably stale.
            let cleaned = state_seen.is_some_and(|seen| {
                remove_stale(&ctx.config_dir, &endpoint, &seen) == Stale::Removed
            });
            return Ok(Done::new(
                json!({ "status": "not-running", "cleaned_stale_state": cleaned }),
                if cleaned {
                    "not running (removed a stale state file)\n"
                } else {
                    "not running\n"
                },
            ));
        }
        Err(error) => return Err(error.into()),
    };
    let pid = client.server_pid;
    let conn = client.conn().clone();
    let mut client = client;
    client.request(&Request::Stop)?;
    // The daemon stops its agents, removes its state file and exits; its
    // end of this connection closes when it does.
    let started = Instant::now();
    let limit = Duration::from_secs(timeout.max(1));
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut sink = [0_u8; 256];
        while matches!(std::io::Read::read(&mut &conn, &mut sink), Ok(read) if read > 0) {}
        let _ = sender.send(());
    });
    let graceful = receiver.recv_timeout(limit).is_ok() && {
        let deadline = started + limit;
        loop {
            if !pondlet_term::tree::is_alive(pid) {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    if graceful {
        return Ok(Done::new(
            json!({ "status": "stopped", "pid": pid, "forced": false, "ms": started.elapsed().as_millis() as u64 }),
            format!("stopped (pid {pid})\n"),
        ));
    }
    let ended = kill_tree(pid);
    // Only its own files, and only if no daemon has started since.
    if let Some(left) = files::read_state(&ctx.config_dir).filter(|left| left.pid == pid) {
        remove_stale(&ctx.config_dir, &endpoint, &left);
    }
    Ok(Done::new(
        json!({ "status": "stopped", "pid": pid, "forced": true, "ended": ended }),
        format!(
            "{}: the daemon did not stop within {timeout} s; ended its process tree ({} process(es)) and removed its state file\n",
            ctx.paint(crate::output::Paint::Yellow, "forced"),
            ended.len()
        ),
    ))
}

/// Ends `pid` and everything below it. Returns the pids it ended.
fn kill_tree(pid: u32) -> Vec<u32> {
    let mut all = vec![pid];
    let mut index = 0;
    while index < all.len() {
        if let Some(children) = pondlet_term::tree::child_pids(all[index]) {
            for child in children {
                if !all.contains(&child) {
                    all.push(child);
                }
            }
        }
        index += 1;
    }
    // The leaves first, so nothing is re-parented and missed.
    for &target in all.iter().rev() {
        kill_one(target);
    }
    // Ending a process only starts its end: its handles - the endpoint's
    // pipe among them - are closed after the kill returns, and on a busy
    // machine that is not at once. Until they are, a command connecting to
    // the endpoint finds a daemon that closes on it ("closed the connection
    // during the hello") rather than none. So `stop` returns once they are
    // gone (within a bound), and what runs next - `serve status`, `serve
    // start`, a command starting one on demand - finds no daemon.
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && all.iter().any(|&pid| pondlet_term::tree::is_alive(pid)) {
        std::thread::sleep(Duration::from_millis(10));
    }
    all
}

#[cfg(unix)]
fn kill_one(pid: u32) {
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        // SAFETY: plain signal to a pid we just found in the daemon's tree.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

#[cfg(windows)]
fn kill_one(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: plain calls; the handle is closed.
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !handle.is_null() {
            TerminateProcess(handle, 1);
            CloseHandle(handle);
        }
    }
}

pub fn restart(ctx: &Ctx, timeout: u64) -> Result<Done, CliError> {
    let stopped = stop(ctx, timeout)?;
    let started = start(ctx)?;
    let text = format!("{}{}", stopped.text, started.text);
    Ok(Done::new(
        json!({ "stopped": stopped.json, "started": started.json }),
        text,
    ))
}

pub fn logs(ctx: &Ctx, follow: bool, lines: usize) -> Result<Done, CliError> {
    let tail = files::log_tail(&ctx.config_dir, lines);
    // A log line can carry what a mod or an agent wrote (a mod's last
    // stderr line, a brain's reason): escaped like every other text from
    // them before it reaches a terminal. JSON carries it as it is.
    let shown = |line: &str| crate::util::escape_for_terminal(line);
    if !follow {
        let text = if tail.is_empty() {
            format!(
                "the log is empty ({})\n",
                files::log_file(&ctx.config_dir).display()
            )
        } else {
            let mut text = tail
                .iter()
                .map(|line| shown(line))
                .collect::<Vec<_>>()
                .join("\n");
            text.push('\n');
            text
        };
        return Ok(Done::new(json!({ "lines": tail }), text));
    }
    let client = connect_plain(ctx)?.ok_or_else(|| {
        not_running().hint(
            "only a running daemon can be followed; its log so far is printed by `serve logs`",
        )
    })?;
    let mut stream = client.follow_log()?;
    let mut out = std::io::stdout();
    for line in &tail {
        let text = if ctx.json {
            format!("{}\n", json!({ "line": line }))
        } else {
            format!("{}\n", shown(line))
        };
        let _ = out.write_all(text.as_bytes());
    }
    let _ = out.flush();
    while let Ok(Some(frame)) = stream.next_frame() {
        if let ServerFrame::Log { line } = frame {
            let text = if ctx.json {
                format!("{}\n", json!({ "line": line }))
            } else {
                format!("{}\n", shown(&line))
            };
            if out.write_all(text.as_bytes()).is_err() || out.flush().is_err() {
                break;
            }
        }
    }
    Ok(Done::new(serde_json::Value::Null, "the daemon stopped\n"))
}

/// `serve run`: be the daemon.
pub fn run_daemon(ctx: &Ctx, on_demand: bool) -> Result<Done, CliError> {
    let idle = std::env::var(env_var("SERVE_IDLE_MS"))
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or(crate::daemon::DEFAULT_IDLE, Duration::from_millis);
    let ignore_stop =
        std::env::var(env_var("SERVE_TEST_IGNORE_STOP")).is_ok_and(|value| value == "1");
    let hold_stop = std::env::var(env_var("SERVE_TEST_HOLD_STOP")).is_ok_and(|value| value == "1");
    let code = crate::daemon::run(crate::daemon::Options {
        config_dir: ctx.config_dir.clone(),
        on_demand,
        idle,
        main_started: ctx.main_started,
        ignore_stop,
        hold_stop,
        panic_on: std::env::var(env_var("SERVE_TEST_PANIC_ON")).ok(),
    });
    let exit = if code == ExitCode::SUCCESS { 0 } else { 1 };
    Ok(Done {
        json: serde_json::Value::Null,
        text: String::new(),
        exit,
    })
}

/// The hidden developer command: run a program in the built-in PTY backend
/// and print what it does.
pub fn dev_pty(argv: Vec<String>, seconds: u64, send: Option<String>) -> Result<Done, CliError> {
    let failed = |error: String| CliError::new(code::FAILED, error);
    let backend = PtyBackend::new();
    let events = backend
        .events()
        .map_err(|error| failed(error.to_string()))?;
    let spec = TerminalSpec {
        argv,
        cwd: std::env::current_dir().unwrap_or_else(|_| ".".into()),
        env: Vec::new(),
        size: Size::new(100, 30),
    };
    let info = backend
        .create(&spec)
        .map_err(|error| failed(error.to_string()))?;
    let stream = backend
        .subscribe(&info.id)
        .map_err(|error| failed(error.to_string()))?;
    if let Some(text) = send {
        let bytes = crate::util::unescape(&text)
            .map_err(|problem| CliError::new(code::INVALID, problem))?;
        // Give the program a moment to start reading before typing.
        std::thread::sleep(Duration::from_secs(3));
        let _ = backend.send(&info.id, &bytes);
    }
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "created {} pid {:?}", info.id, info.pid);
    let _ = writeln!(out, "replay: {}", stream.replay.escape_ascii());
    let deadline = Instant::now() + Duration::from_secs(seconds);
    'watch: loop {
        while let Ok(event) = events.try_recv() {
            let _ = writeln!(out, "event: {event:?}");
            if matches!(event, BackendEvent::Removed { .. }) {
                break 'watch;
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match stream.recv_timeout(left.min(Duration::from_millis(200))) {
            Ok(chunk) => {
                let _ = writeln!(out, "out: {}", chunk.escape_ascii());
            }
            Err(RecvError::Timeout) => {}
            Err(end) => {
                let _ = writeln!(out, "stream: {end:?}");
            }
        }
    }
    let _ = backend.kill(&info.id);
    let all_gone = backend.shutdown(Duration::from_secs(60));
    Ok(Done {
        json: serde_json::Value::Null,
        text: String::new(),
        exit: if all_gone { 0 } else { 1 },
    })
}
