//! The TUI end to end (design 6.5): the real `pondlet tui` in a real PTY
//! (the built-in ConPTY backend), against a real throwaway daemon with stub
//! agents. What it draws is read back through `pondlet_term`'s screen
//! model; the exact bytes it writes are read from its trace
//! (`PONDLET_TUI_TRACE`), since a pseudo console re-renders what passes
//! through it.
//!
//! Also the section 7 measurements: change → screen, idle wakes and CPU,
//! bytes per update - printed, and held to their budgets.

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use pondlet_core::{
    Backend, BackendEvent, ByteStream, EventStream, RecvError, Size, TerminalId, TerminalSpec,
};
use pondlet_term::PtyBackend;
use pondlet_term::screen::Screen;
use serde_json::Value;
use support::{Env, SLOW, agent, assert_gone, path_str, stub_argv, toml_argv};

fn main() {
    support::stub::maybe_run();
    support::run_tests(&[
        ("tui_end_to_end", tui_end_to_end),
        ("tui_layout_commands", layout_commands),
        (
            "tui_without_a_daemon_offers_to_start_one",
            tui_without_a_daemon,
        ),
        (
            "tui_layout_apply_never_touches_a_terminal",
            layout_apply_never_touches_a_terminal,
        ),
        (
            "tui_killed_leaves_nothing_behind",
            killed_leaves_nothing_behind,
        ),
        ("tui_bench", tui_bench),
    ]);
}

/// The TUI running in a PTY, and what it has drawn so far.
struct Tui {
    backend: PtyBackend,
    events: EventStream,
    id: TerminalId,
    pid: u32,
    stream: ByteStream,
    screen: Screen,
    raw: Vec<u8>,
    trace: PathBuf,
    stats: PathBuf,
    cols: u16,
    rows: u16,
}

impl Tui {
    fn open(env: &Env, cols: u16, rows: u16, args: &[&str], extra: &[(&str, &str)]) -> Tui {
        let backend = PtyBackend::new();
        let events = backend.events().unwrap();
        let trace = env
            .root
            .as_path()
            .join(format!("trace-{}.bin", support_id()));
        let stats = env
            .root
            .as_path()
            .join(format!("stats-{}.txt", support_id()));
        let mut argv = vec![path_str(&support::pondlet_exe()), "tui".to_owned()];
        argv.extend(args.iter().map(|arg| (*arg).to_owned()));
        let mut vars = vec![
            ("PONDLET_CONFIG_DIR".to_owned(), path_str(&env.config)),
            ("PONDLET_TUI_TRACE".to_owned(), path_str(&trace)),
            ("PONDLET_TUI_STATS".to_owned(), path_str(&stats)),
            ("PONDLET_TOKEN".to_owned(), String::new()),
        ];
        for (key, value) in extra {
            vars.push(((*key).to_owned(), (*value).to_owned()));
        }
        let info = backend
            .create(&TerminalSpec {
                argv,
                cwd: env.ws.clone(),
                env: vars,
                size: Size::new(cols, rows),
            })
            .unwrap();
        let stream = backend.subscribe(&info.id).unwrap();
        let mut screen = Screen::new(cols, rows);
        screen.feed(&stream.replay);
        Tui {
            backend,
            events,
            id: info.id,
            pid: info.pid.unwrap(),
            raw: stream.replay.clone(),
            stream,
            screen,
            trace,
            stats,
            cols,
            rows,
        }
    }

    /// What is on the screen now, row by row.
    fn text(&self) -> String {
        self.screen.rows().join("\n")
    }

    fn pump(&mut self, wait: Duration) -> bool {
        match self.stream.recv_timeout(wait) {
            Ok(chunk) => {
                self.screen.feed(&chunk);
                self.raw.extend_from_slice(&chunk);
                true
            }
            Err(RecvError::Timeout) => false,
            Err(end) => panic!("the TUI's terminal ended ({end:?}):\n{}", self.text()),
        }
    }

    /// Waits until the screen satisfies `check`; returns when it did.
    fn wait_for(&mut self, what: &str, check: impl Fn(&str) -> bool) -> Instant {
        let deadline = Instant::now() + SLOW;
        loop {
            if check(&self.text()) {
                return Instant::now();
            }
            assert!(
                Instant::now() < deadline,
                "the screen never showed {what}:\n{}",
                self.text()
            );
            self.pump(Duration::from_millis(200));
        }
    }

    fn send(&self, bytes: &[u8]) {
        self.backend.send(&self.id, bytes).unwrap();
    }

    /// A left click at a 0-based cell.
    fn click(&self, x: u16, y: u16) {
        self.send(format!("\x1b[<0;{};{}M\x1b[<0;{};{}m", x + 1, y + 1, x + 1, y + 1).as_bytes());
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.backend
            .resize(&self.id, Size::new(cols, rows))
            .unwrap();
        self.cols = cols;
        self.rows = rows;
        self.screen = Screen::new(cols, rows);
    }

    /// Where `needle` is on the screen: (col, row), counting cells.
    fn find(&self, needle: &str) -> Option<(u16, u16)> {
        for (row, line) in self.screen.rows().iter().enumerate() {
            if let Some(at) = line.find(needle) {
                let col = unicode_width::UnicodeWidthStr::width(&line[..at]);
                return Some((col as u16, row as u16));
            }
        }
        None
    }

    fn trace(&self) -> Vec<u8> {
        std::fs::read(&self.trace).unwrap_or_default()
    }

    fn stats(&self) -> Vec<String> {
        std::fs::read_to_string(&self.stats)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Waits for the TUI's process to end; its exit code.
    fn wait_exit(&mut self) -> Option<u32> {
        let deadline = Instant::now() + SLOW;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "the TUI did not exit:\n{}", self.text());
            match self
                .events
                .recv_timeout(left.min(Duration::from_millis(200)))
            {
                Ok(BackendEvent::Removed { id, exit, .. }) if id == self.id => {
                    return exit.and_then(|exit| exit.code);
                }
                _ => {
                    while let Ok(chunk) = self.stream.try_recv() {
                        self.screen.feed(&chunk);
                        self.raw.extend_from_slice(&chunk);
                    }
                }
            }
        }
    }

    fn close(self) {
        assert!(self.backend.shutdown(SLOW));
        assert_gone(self.pid);
    }
}

fn support_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A team of stubs: lead (announces its states), worker (announces), and
/// rec (the recording stub, steered through a control file).
fn team(env: &Env) {
    env.write_team(&format!(
        "[workspace]\nname = \"tui team\"\nroot = \"lead\"\n\n\
         [[agent]]\nname = \"lead\"\nrun = {}\n\n\
         [[agent]]\nname = \"worker\"\nrun = {}\n\n\
         [[agent]]\nname = \"rec\"\nrun = {}\n\n\
         [[channel]]\nname = \"tasks\"\n\n[[channel]]\nname = \"done\"\n\n\
         [[workflow]]\nname = \"review\"\nenter = \"#tasks\"\nfinish = \"#done\"\n",
        toml_argv(&stub_argv("osc")),
        toml_argv(&stub_argv("osc")),
        toml_argv(&{
            let mut argv = stub_argv("rec");
            argv.push("start=idle".into());
            argv
        }),
    ));
    let up = env.json(&["up"]);
    assert_eq!(up["started"].as_array().unwrap().len(), 3, "{up:#}");
}

fn status(env: &Env) -> Value {
    env.json(&["status"])
}

fn wait_state(env: &Env, name: &str, state: &str) {
    support::wait_until(
        &format!("{name} {state}"),
        || status(env),
        |value| agent(value, name)["state"] == state,
    );
}

fn tui_end_to_end() {
    let env = Env::new();
    team(&env);
    wait_state(&env, "lead", "idle");
    wait_state(&env, "worker", "idle");
    let daemon = env.daemon_pid().unwrap();

    let mut tui = Tui::open(&env, 120, 32, &[], &[("PONDLET_TUI_GLYPHS", "unicode")]);
    // It draws: the header, the tree with every agent, the footer's keys.
    tui.wait_for("the header and the agents", |text| {
        text.contains("pondlet")
            && text.contains("lead")
            && text.contains("worker")
            && text.contains("rec")
            && text.contains("q quit")
    });
    // The exact entering sequence was written.
    let trace = tui.trace();
    assert!(
        trace.starts_with(
            b"\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?7l\x1b[H\x1b[2J"
        ),
        "{:?}",
        String::from_utf8_lossy(&trace[..trace.len().min(80)])
    );
    // Frames are written inside synchronized output.
    assert!(find_bytes(&trace, b"\x1b[?2026h").is_some());

    // A state change by a stub appears, by push.
    support::ctl(&env, "rec", "osc working");
    tui.wait_for("rec working", |text| {
        row_with(text, "rec").is_some_and(|row| row.contains("working"))
    });
    support::ctl(&env, "rec", "osc idle");
    tui.wait_for("rec idle", |text| {
        row_with(text, "rec").is_some_and(|row| row.contains("idle"))
    });

    // Keys: ↓ moves the selection; the hint follows it.
    tui.send(b"g");
    tui.wait_for("the workspace row selected", |text| {
        text.contains("u up · d down")
    });
    tui.send(b"j");
    tui.wait_for("lead selected", |text| {
        text.contains("lead ○ idle") || text.contains("lead ● working")
    });

    // A destructive action asks, says what happens, and n cancels.
    tui.send(b"s");
    tui.wait_for("the stop dialog", |text| {
        text.contains("stop lead?") && text.contains("will be ended")
    });
    tui.send(b"n");
    tui.wait_for("cancelled", |text| {
        text.contains("cancelled") && !text.contains("stop lead?")
    });
    assert_eq!(agent(&status(&env), "lead")["running"], true);

    // A click on a border button does what its key does: `?` help.
    let (x, y) = tui.find("? help").expect("the help button");
    tui.click(x, y);
    tui.wait_for("the help", |text| {
        text.contains("keys · any key or click closes")
    });
    tui.send(b"\x1b");
    tui.wait_for("the help closed", |text| !text.contains("keys · any key"));
    // And a click on a tree row selects it.
    let (x, y) = tui.find("worker").expect("worker's row");
    tui.click(x, y);
    tui.wait_for("worker selected", |text| {
        text.contains("worker ○ idle") || text.contains("worker ● working")
    });

    // Text from agents is shown escaped: a message with escape sequences,
    // and output with a title change and an unusual SGR.
    let ran = env.run(&[
        "send",
        "--raw",
        "worker",
        "--escapes",
        r"\x1b]0;PWNED\x07\x1b[3;7;31mEVIL",
        "--enter",
    ]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    tui.wait_for("the worker's echo in the preview", |text| {
        text.contains("GOT:") && text.contains("EVIL")
    });
    // A message whose text carries escape sequences, put in rec's inbox
    // (rec is selected so its inbox is on show).
    {
        let mut client = pondlet::client::Client::connect(&env.endpoint(), None).unwrap();
        client
            .request(&pondlet::protocol::Request::Send {
                dir: Some(path_str(&env.ws)),
                agent: "rec".into(),
                text: "hello \x1b]0;OWNED\x07 there".into(),
            })
            .unwrap();
    }
    let (x, y) = tui.find(" rec ").expect("rec's row");
    tui.click(x + 1, y);
    tui.wait_for("the message, escaped", |text| {
        text.contains(r"\x1b]0;OWNED")
    });
    let trace = tui.trace();
    for evil in [&b"\x1b]0;PWNED"[..], b"\x1b[3;7;31m", b"\x1b]0;OWNED"] {
        assert!(
            find_bytes(&trace, evil).is_none(),
            "{:?} reached the terminal",
            String::from_utf8_lossy(evil)
        );
        assert!(
            find_bytes(&tui.raw, evil).is_none(),
            "{:?} reached the PTY",
            String::from_utf8_lossy(evil)
        );
    }

    // Resize across the thresholds: side by side, stacked, clipped.
    tui.resize(110, 30);
    tui.wait_for("side by side at 110", boxes_side_by_side);
    tui.resize(100, 30);
    tui.wait_for("stacked under 110", |text| {
        !boxes_side_by_side(text) && text.contains("agents")
    });
    tui.resize(39, 9);
    tui.wait_for("clipped under 40x10", |text| {
        text.lines().count() == 9 && text.contains("pondlet")
    });
    tui.resize(120, 32);
    tui.wait_for("whole again", |text| text.contains("q quit"));

    // Attach to the selected agent and come back with Ctrl-].
    let (x, y) = tui.find("lead").expect("lead's row");
    tui.click(x, y);
    tui.wait_for("lead selected", |text| {
        text.contains("lead ○ idle") || text.contains("lead ● working")
    });
    tui.send(b"\r");
    tui.wait_for("lead's own screen", |text| {
        text.contains("attached to lead") || text.contains("READY lead")
    });
    tui.send(b"ping\r");
    tui.wait_for("lead answered", |text| text.contains("GOT:ping"));
    tui.send(b"\x1d");
    tui.wait_for("back in the TUI", |text| {
        text.contains("back from lead") && text.contains("q quit")
    });
    // The same place: lead still selected.
    assert!(
        tui.text().contains("lead ○ idle") || tui.text().contains("lead ● working"),
        "{}",
        tui.text()
    );

    // A message typed into the input line reaches the inbox.
    tui.send(b"m");
    tui.wait_for("the message line", |text| text.contains("message to lead"));
    tui.send(b"\x1b[200~hello from the tui\x1b[201~\r");
    tui.wait_for("the sent flash", |text| text.contains("in lead's inbox"));
    support::wait_until(
        "the message in lead's inbox",
        || status(&env),
        |value| {
            agent(value, "lead")["inbox"]["messages"]
                .as_array()
                .is_some_and(|messages| messages.iter().any(|m| m["text"] == "hello from the tui"))
        },
    );

    // Quit restores the terminal: the exact leaving sequence, last.
    tui.send(b"q");
    assert_eq!(tui.wait_exit(), Some(0));
    let trace = tui.trace();
    let leave = b"\x1b[?7h\x1b[?2004l\x1b[?1006l\x1b[?1000l\x1b[0m\x1b[?25h\x1b[?1049l";
    assert!(
        trace.ends_with(leave),
        "{:?}",
        String::from_utf8_lossy(&trace[trace.len().saturating_sub(120)..])
    );
    tui.close();

    // The agents never noticed.
    let after = status(&env);
    for name in ["lead", "worker", "rec"] {
        assert_eq!(agent(&after, name)["running"], true);
    }
    env.stop_daemon();
    assert_gone(daemon);
}

fn tui_without_a_daemon() {
    let env = Env::new();
    team_file_only(&env);
    let mut tui = Tui::open(&env, 100, 28, &[], &[]);
    tui.wait_for("the daemon is not running", |text| {
        text.contains("daemon is not running") && text.contains("S starts it")
    });
    tui.send(b"S");
    tui.wait_for("the daemon started", |text| {
        text.contains("daemon started") || text.contains("daemon is running")
    });
    tui.wait_for("the team here, down", |text| {
        text.contains("u starts it") || text.contains("down")
    });
    let pid = env.daemon_pid().expect("the TUI started a daemon");
    tui.send(b"q");
    assert_eq!(tui.wait_exit(), Some(0));
    // Stopped before the test's PTY is closed: that PTY's job object does
    // not allow breakaway, so a daemon started from inside it ends with it
    // (as one started by an agent ends with the agent's terminal).
    env.stop_daemon();
    tui.close();
    assert_gone(pid);
}

fn team_file_only(env: &Env) {
    env.write_team(&format!(
        "[workspace]\nname = \"later\"\n\n[[agent]]\nname = \"solo\"\nrun = {}\n",
        toml_argv(&stub_argv("osc")),
    ));
}

/// Applying a layout only rearranges views: agents' pids, terminals and
/// process start times are the same before and after, with a TUI open.
fn layout_apply_never_touches_a_terminal() {
    let env = Env::new();
    team(&env);
    wait_state(&env, "lead", "idle");
    let mut tui = Tui::open(&env, 120, 32, &[], &[]);
    tui.wait_for("the TUI", |text| text.contains("q quit"));
    let before = processes(&env);
    // What `layout apply` says (and its --help) is what an open TUI does:
    // *(step 12)* it follows at once, without L and without a focus-in -
    // on the `workspaces` push the daemon publishes for the apply.
    let applied = env.run(&["layout", "apply", "wall"]);
    assert!(
        applied
            .stdout
            .contains("An open TUI switches to it at once"),
        "{}",
        applied.stdout
    );
    tui.wait_for("the TUI following the apply by itself", |text| {
        text.contains("layout wall - Wall (applied elsewhere)")
    });
    // An already-installed layout made active is announced too (no
    // template copied): the TUI follows it as well.
    let applied = env.run(&["layout", "apply", "runs"]);
    assert!(applied.stdout.contains("at once"), "{}", applied.stdout);
    tui.wait_for("the TUI following a second apply", |text| {
        text.contains("layout runs - Runs (applied elsewhere)")
    });
    for id in ["wall", "runs", "overview"] {
        let applied = env.json(&["layout", "apply", id]);
        assert_eq!(applied["active"], id);
        // The TUI switches with L; switch through all of them.
        tui.send(b"L");
        tui.wait_for("a layout flash", |text| text.contains("layout "));
    }
    let after = processes(&env);
    assert_eq!(before, after, "an agent's terminal changed across apply");
    tui.send(b"q");
    assert_eq!(tui.wait_exit(), Some(0));
    tui.close();
    env.stop_daemon();
}

/// `pondlet layout list|show|export|apply|import|rm`, with and without
/// `--json`, and the errors a person sees (file and JSON path named).
fn layout_commands() {
    let env = Env::new();
    team_file_only(&env);
    let list = env.json(&["layout", "list"]);
    let ids: Vec<&str> = list["layouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["overview", "runs", "wall"], "{list:#}");
    assert_eq!(list["active"], "overview");
    let text = env.run(&["layout", "list"]);
    assert_eq!(text.code, 0);
    assert!(
        text.stdout.contains("* the active layout"),
        "{}",
        text.stdout
    );

    let shown = env.json(&["layout", "show", "wall"]);
    assert_eq!(shown["id"], "wall", "{shown:#}");
    // Export prints a file that imports back.
    let exported = env.run(&["layout", "export", "runs"]);
    assert_eq!(exported.code, 0, "{exported:#?}");
    let mine = exported
        .stdout
        .replace("\"id\": \"runs\"", "\"id\": \"mine\"");
    let file = env.root.as_path().join("mine.json");
    std::fs::write(&file, &mine).unwrap();
    let imported = env.json(&["layout", "import", &path_str(&file)]);
    assert_eq!(imported["id"], "mine", "{imported:#}");
    // Not over an existing one without --force.
    let again = env.run(&["layout", "import", &path_str(&file)]);
    assert_ne!(again.code, 0, "{again:#?}");
    assert!(again.stderr.contains("--force"), "{}", again.stderr);
    // A workspace's layout of the same id wins over the user's.
    let shared = env.json(&["layout", "import", "--workspace", &path_str(&file)]);
    assert_eq!(shared["id"], "mine");
    let list = env.json(&["layout", "list"]);
    let found = list["layouts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == "mine")
        .unwrap()
        .clone();
    assert_eq!(found["from"], "workspace", "{list:#}");
    assert_eq!(found["shadows"], serde_json::json!(["user"]));

    let applied = env.json(&["layout", "apply", "mine"]);
    assert_eq!(applied["active"], "mine");
    assert_eq!(applied["terminals_touched"], 0);
    assert_eq!(env.json(&["layout", "list"])["active"], "mine");

    // A broken file: the error names the file and the JSON path.
    let broken = env.root.as_path().join("broken.json");
    std::fs::write(
        &broken,
        r#"{"id":"broken","name":"B","tabs":[{"id":"a","title":"A","root":{"type":"pane","panels":[{"panel":"terminal","params":{"agent":"no such!"}}]}}]}"#,
    )
    .unwrap();
    let bad = env.run(&["layout", "import", &path_str(&broken)]);
    assert_ne!(bad.code, 0);
    assert!(
        bad.stderr.contains("broken.json") && bad.stderr.contains("tabs[0].root.panels[0]"),
        "{}",
        bad.stderr
    );
    let unknown = env.root.as_path().join("unknown.json");
    std::fs::write(
        &unknown,
        r#"{"id":"unknown","name":"U","tabs":[],"colour":"red"}"#,
    )
    .unwrap();
    let bad = env.run(&["layout", "import", &path_str(&unknown)]);
    assert_ne!(bad.code, 0);
    assert!(bad.stderr.contains("colour"), "{}", bad.stderr);

    // rm removes the workspace's, then the user's; never a built-in.
    let removed = env.json(&["layout", "rm", "--workspace", "mine"]);
    assert_eq!(removed["now_from"], "user", "{removed:#}");
    env.json(&["layout", "rm", "mine"]);
    let built_in = env.run(&["layout", "rm", "wall"]);
    assert_ne!(built_in.code, 0);
    // What it suggests applying is another layout, never the one named.
    for id in ["overview", "wall"] {
        let refused = env.run(&["layout", "rm", id, "--json"]);
        assert_ne!(refused.code, 0);
        let next = refused.json()["error"]["next"].clone();
        let suggested = next[0].as_str().unwrap();
        assert!(
            suggested.starts_with("pondlet layout apply ")
                && suggested != format!("pondlet layout apply {id}"),
            "{next:#}"
        );
    }
    assert!(env.json(&["layout", "show", "wall"])["id"] == "wall");
    // No daemon was started by any of it.
    assert!(env.daemon_pid().is_none());
}

/// (agent, pid, terminal, OS start time) for every agent.
fn processes(env: &Env) -> Vec<(String, u64, String, u64)> {
    let value = status(env);
    let mut out: Vec<_> = value["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| {
            let pid = agent["pid"].as_u64().unwrap();
            (
                agent["name"].as_str().unwrap().to_owned(),
                pid,
                agent["terminal"].as_str().unwrap().to_owned(),
                start_time(pid as u32),
            )
        })
        .collect();
    out.sort();
    out
}

/// When the process was created (FILETIME ticks).
#[cfg(windows)]
fn start_time(pid: u32) -> u64 {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain calls; the handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        assert!(!process.is_null(), "OpenProcess({pid}) failed");
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let ok = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        CloseHandle(process);
        assert_ne!(ok, 0, "GetProcessTimes failed");
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
    }
}

#[cfg(not(windows))]
fn start_time(pid: u32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rsplit(')')
                .next()?
                .split_whitespace()
                .nth(19)?
                .parse()
                .ok()
        })
        .unwrap_or(0)
}

/// A killed TUI leaves no process and the daemon unharmed.
fn killed_leaves_nothing_behind() {
    let env = Env::new();
    team(&env);
    wait_state(&env, "lead", "idle");
    let before = processes(&env);
    let connections = |env: &Env| -> u64 {
        let info = env.json(&["serve", "status"]);
        info["info"]["connections"].as_u64().unwrap()
    };
    let baseline = connections(&env);
    let mut tui = Tui::open(&env, 120, 32, &[], &[]);
    tui.wait_for("the TUI with a preview", |text| {
        text.contains("q quit") && text.contains("READY")
    });
    let pid = tui.pid;
    tui.backend.kill(&tui.id).unwrap();
    let _ = tui.wait_exit();
    assert_gone(pid);
    tui.close();
    // The daemon still answers, the agents are the same, and the TUI's
    // connections are gone.
    assert_eq!(processes(&env), before);
    support::wait_until(
        "the TUI's connections closed",
        || Value::from(connections(&env)),
        |value| value.as_u64().unwrap() <= baseline,
    );
    env.stop_daemon();
}

/// Section 7: change → screen, idle wakes and CPU, bytes per update.
fn tui_bench() {
    let env = Env::new();
    team(&env);
    wait_state(&env, "lead", "idle");
    wait_state(&env, "rec", "idle");
    // The machine's process-creation baseline, for the record.
    let spawn = spawn_baseline();
    let mut tui = Tui::open(
        &env,
        120,
        32,
        &["--select", "lead"],
        &[("PONDLET_TUI_GLYPHS", "unicode")],
    );
    tui.wait_for("the TUI", |text| {
        text.contains("q quit") && text.contains("rec")
    });
    // Let it settle (previews' first pictures).
    std::thread::sleep(Duration::from_secs(2));

    // Change → screen: the stub says a state; the TUI writes the frame.
    let mut in_process = Vec::new();
    let mut end_to_end = Vec::new();
    let mut bytes = Vec::new();
    // The TUI's own bytes, replayed frame by frame (each frame's stat line
    // says where it ends in the trace), to find the frame that first drew
    // what is measured - by what it shows, not by which event it answers:
    // on a busy machine a fetch already in flight when the change arrived
    // can carry it, and its frame names that earlier event.
    let mut replay = Screen::new(120, 32);
    let earlier: Vec<_> = tui
        .stats()
        .iter()
        .filter_map(|line| parse_frame(line))
        .collect();
    let mut frames_read = earlier.len();
    let mut fed = earlier.last().map_or(0, |frame| frame.3);
    replay.feed(&tui.trace()[..fed]);
    for round in 0..12 {
        let state = if round % 2 == 0 { "working" } else { "idle" };
        let notes_before = support::printed(&env, "rec").len();
        support::ctl(&env, "rec", &format!("osc {state}"));
        tui.wait_for(&format!("rec {state}"), |text| {
            row_with(text, "rec").is_some_and(|row| row.contains(state))
        });
        // The stub notes what it printed after printing it, so the screen
        // can show the state before the note is in the file: wait for this
        // round's note (an earlier round printed the same state).
        let said_at = support::wait_until(
            &format!("the stub's note of this round's 'osc {state}'"),
            || {
                support::printed(&env, "rec")
                    .iter()
                    .skip(notes_before)
                    .find(|(_, note)| *note == format!("osc {state}"))
                    .map_or(serde_json::Value::Null, |(at, _)| serde_json::json!(at))
            },
            |found| !found.is_null(),
        )
        .as_u64()
        .unwrap();
        // The frame that drew it: the first whose screen shows it. Its
        // stat line is written just after its bytes, so it is waited for
        // (the screen above can be read first), never assumed there.
        let drew = support::wait_until(
            &format!("the frame that drew rec {state}"),
            || {
                let stats = tui.stats();
                let trace = tui.trace();
                let frames: Vec<_> = stats.iter().filter_map(|line| parse_frame(line)).collect();
                while let Some((at, size, _, end, event)) = frames.get(frames_read).cloned() {
                    let Some(chunk) = trace.get(fed..end) else {
                        break;
                    };
                    replay.feed(chunk);
                    fed = end;
                    frames_read += 1;
                    let shown = replay.rows().join("\n");
                    if row_with(&shown, "rec").is_some_and(|row| row.contains(state)) {
                        return serde_json::json!([at, size, event]);
                    }
                }
                serde_json::Value::Null
            },
            |found| !found.is_null(),
        );
        let at = drew[0].as_u64().unwrap();
        // Never earlier than the stub spoke: it stamped the time before it
        // wrote, and the frame was stamped after it was written.
        assert!(at >= said_at, "a frame drew rec {state} before it was said");
        end_to_end.push(Duration::from_millis(at - said_at));
        if let Some(event_at) = drew[2].as_u64().filter(|event_at| *event_at >= said_at) {
            in_process.push(Duration::from_millis(at.saturating_sub(event_at)));
        }
        bytes.push(drew[1].as_u64().unwrap() as usize);
        // Let this round's last frames be written before the next change.
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(end_to_end.len(), 12, "every round is measured");
    let full = tui
        .stats()
        .iter()
        .filter_map(|line| parse_frame(line))
        .map(|(_, size, _, _, _)| size)
        .max()
        .unwrap();

    // Idle: nothing changes for 6 s; count the TUI's wakes and its CPU.
    let wakes_before = tui
        .stats()
        .iter()
        .filter(|line| line.starts_with("wake "))
        .count();
    let cpu_before = cpu_ms(tui.pid);
    std::thread::sleep(Duration::from_secs(6));
    let cpu = cpu_ms(tui.pid) - cpu_before;
    let wakes: Vec<String> = tui.stats()[..]
        .iter()
        .filter(|line| line.starts_with("wake "))
        .skip(wakes_before)
        .cloned()
        .collect();

    let median = support::median_ms(&mut end_to_end.clone());
    let p90 = support::percentile_ms(&mut end_to_end.clone(), 90);
    let in_median = if in_process.is_empty() {
        0.0
    } else {
        support::median_ms(&mut in_process.clone())
    };
    bytes.sort_unstable();
    println!("\n  tui bench (spawn baseline {spawn:.0} ms per process)");
    println!(
        "    change -> screen, stub's OSC to the TUI's frame written: median {median:.1} ms, p90 {p90:.1} ms ({} samples; budget 50 ms)",
        end_to_end.len()
    );
    println!("    of which the TUI, event received -> frame written: median {in_median:.1} ms");
    println!(
        "    bytes per state-change frame: median {} (a whole frame: {full})",
        bytes[bytes.len() / 2]
    );
    println!(
        "    idle 6 s: {} wake(s) {wakes:?}, {cpu:.1} ms CPU",
        wakes.len()
    );
    assert!(
        median <= 50.0,
        "change -> screen median {median:.1} ms is over the 50 ms budget"
    );
    assert!(in_median <= 50.0, "{in_median}");
    assert!(
        bytes[bytes.len() / 2] * 4 < full,
        "an update repainted the frame: {bytes:?} vs {full}"
    );
    // A minute clock may tick once in 6 s; nothing else wakes an idle TUI.
    assert!(
        wakes.iter().all(|line| line.ends_with(" timer")) && wakes.len() <= 1,
        "{wakes:?}"
    );
    assert!(cpu < 100.0, "idle CPU {cpu:.1} ms in 6 s");

    tui.send(b"q");
    assert_eq!(tui.wait_exit(), Some(0));
    tui.close();
    env.stop_daemon();
}

/// `frame <ms> <bytes> <cause> <trace end> [<event ms>]`.
fn parse_frame(line: &str) -> Option<(u64, usize, String, usize, Option<u64>)> {
    let mut words = line.split_whitespace();
    if words.next()? != "frame" {
        return None;
    }
    let at = words.next()?.parse().ok()?;
    let size = words.next()?.parse().ok()?;
    let cause = words.next()?.to_owned();
    let end = words.next()?.parse().ok()?;
    let event = words.next().and_then(|word| word.parse().ok());
    Some((at, size, cause, end, event))
}

fn spawn_baseline() -> f64 {
    let mut samples = Vec::new();
    for _ in 0..3 {
        let started = Instant::now();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["stub", "exit"])
            .status()
            .unwrap();
        assert!(status.success());
        samples.push(started.elapsed());
    }
    support::median_ms(&mut samples)
}

#[cfg(windows)]
fn cpu_ms(pid: u32) -> f64 {
    support::jobs::cpu_ms(pid)
}

#[cfg(not(windows))]
fn cpu_ms(pid: u32) -> f64 {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            let fields: Vec<&str> = stat.rsplit(')').next()?.split_whitespace().collect();
            let ticks: f64 =
                fields.get(11)?.parse::<f64>().ok()? + fields.get(12)?.parse::<f64>().ok()?;
            Some(ticks * 10.0)
        })
        .unwrap_or(0.0)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The screen row naming `name` in the tree (the row with its state).
fn row_with<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().find(|line| {
        line.contains(&format!(" {name} "))
            && ["working", "idle", "done", "blocked", "unknown"]
                .iter()
                .any(|state| line.contains(state))
    })
}

/// Whether two boxes sit side by side on one row (`││` between them).
fn boxes_side_by_side(text: &str) -> bool {
    text.lines()
        .filter(|line| line.contains("││") || line.contains("╮╭"))
        .count()
        >= 3
}
