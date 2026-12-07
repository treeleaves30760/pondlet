//! Design section 7, measured. Each rule has a check here that fails when it
//! is broken, and prints its number:
//!
//! - a command that talks to a running daemon is one process and starts
//!   none (counted exactly with a job object on Windows; elsewhere the
//!   source scan in `tests/cli.rs` holds the line);
//! - the daemon starts no process per request (job accounting on Windows,
//!   the daemon's children elsewhere);
//! - `ls`, `report`, `send`, `board show` round trips against a warm daemon,
//!   in-process, ≤ 15 ms (median), next to the daemon's own time and the
//!   wall time of the whole command;
//! - a change reaches a subscriber ≤ 50 ms (median);
//! - the daemon is ready ≤ 150 ms after its `main` starts;
//! - the daemon's CPU while idle with agents running is ≈ 0;
//! - with mail waiting for a busy agent the daemon does not wake at all
//!   (no clock wake, no gate evaluation, ≈ 0 CPU), and delivers on the
//!   agent's own `idle`;
//! - typed → program → OSC 7501 → subscriber, split into its two halves by
//!   the stub's own timestamps;
//! - *(step 5)* a team whose top agent is the conductor with a brain, and no
//!   run: no clock wake, no stall check, no brain call, ≈ 0 CPU;
//! - *(step 6, mods)* no mod installed: no mod process, no event look; with
//!   an event mod on, a state change reaches a subscriber as fast as
//!   without one, and the dispatcher's own time per look;
//! - *(security review)* the check of a mod's files before each of its
//!   commands (an event's too): a walk of its folder when nothing moved, a
//!   read of every file only when something did.
//!
//! Process creation on this machine can be very slow, so wall-clock numbers
//! are printed beside the spawn baseline and are not held to the in-process
//! budgets.

#[path = "support/brain.rs"]
mod brain;
mod support;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::protocol::{Request, ServerFrame};
use pondlet_core::board::BoardMode;
use serde_json::Value;
use support::{
    Env, Frames, QUICK, SLOW, agent, assert_gone, ctl, median_ms, path_str, percentile_ms, printed,
    reads, stub_argv, toml_argv,
};

fn main() {
    support::stub::maybe_run();
    brain::maybe_run();
    support::run_tests(&[
        ("section_7_budgets", section_7_budgets),
        (
            "the_check_of_a_mods_files_per_event",
            the_check_of_a_mods_files_per_event,
        ),
    ]);
}

struct Row {
    rule: String,
    value: String,
    budget: String,
}

fn row(rows: &mut Vec<Row>, rule: &str, value: String, budget: &str) {
    println!("    {rule}: {value} (budget: {budget})");
    rows.push(Row {
        rule: rule.to_owned(),
        value,
        budget: budget.to_owned(),
    });
}

fn time(mut action: impl FnMut()) -> Duration {
    let started = Instant::now();
    action();
    started.elapsed()
}

#[cfg(windows)]
fn daemon_cpu_ms(pid: u32) -> Option<f64> {
    Some(support::jobs::cpu_ms(pid))
}

#[cfg(target_os = "linux")]
fn daemon_cpu_ms(pid: u32) -> Option<f64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After the command: state(0) ppid(1) ... utime(11) stime(12).
    let ticks: f64 = fields.get(11)?.parse::<f64>().ok()? + fields.get(12)?.parse::<f64>().ok()?;
    // SAFETY: sysconf has no preconditions.
    let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    Some(ticks * 1000.0 / per_second)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn daemon_cpu_ms(_pid: u32) -> Option<f64> {
    None
}

fn section_7_budgets() {
    let env = Env::new();
    let mut rows = Vec::new();

    // ---- the machine's spawn baseline: a process that exits at once.
    let mut spawns: Vec<Duration> = (0..5)
        .map(|_| {
            time(|| {
                let status = Command::new(std::env::current_exe().unwrap())
                    .args(["stub", "exit"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .unwrap();
                assert!(status.success());
            })
        })
        .collect();
    let spawn_ms = median_ms(&mut spawns);
    row(
        &mut rows,
        "spawn baseline (a process that exits at once)",
        format!("{spawn_ms:.0} ms median of 5"),
        "-",
    );

    // ---- --version reads nothing and contacts nothing.
    let untouched = env.root.as_path().join("never-created");
    let mut versions = Vec::new();
    for _ in 0..3 {
        let mut command = env.command(&["--version"]);
        command.env("PONDLET_CONFIG_DIR", &untouched);
        let ran = support::run_command(command);
        assert_eq!(ran.code, 0);
        versions.push(ran.wall);
    }
    assert!(
        !untouched.exists(),
        "--version touched the config directory"
    );
    row(
        &mut rows,
        "--version wall time (no file, no daemon)",
        format!("{:.0} ms", median_ms(&mut versions)),
        "spawn only",
    );

    // ---- the daemon, started by this test so it can be put in a job.
    #[cfg(windows)]
    let job = support::jobs::Job::new();
    let mut command = Command::new(support::pondlet_exe());
    command
        .args(["serve", "run"])
        .env("PONDLET_CONFIG_DIR", &env.config)
        .current_dir(&env.config)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    let mut daemon = job.spawn(&mut command);
    #[cfg(not(windows))]
    let mut daemon = command.spawn().unwrap();
    // Its first line, read on a thread so that a daemon that never says
    // it is ready fails the test instead of hanging it.
    let ready = {
        let stdout = daemon.stdout.take().unwrap();
        let (sender, line) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut ready = String::new();
            let _ = BufReader::new(stdout).read_line(&mut ready);
            let _ = sender.send(ready);
        });
        line.recv_timeout(SLOW)
            .unwrap_or_else(|_| panic!("`serve run` never printed its ready line in {SLOW:?}"))
    };
    assert!(ready.starts_with("ready "), "{ready:?}");
    let daemon_pid = daemon.id();
    let endpoint = env.endpoint();
    let info: pondlet::protocol::ServeInfo = Client::connect(&endpoint, None)
        .unwrap()
        .call(&Request::Info)
        .unwrap();
    row(
        &mut rows,
        "daemon start to ready, in the daemon",
        format!("{:.1} ms", info.ready_ms),
        "≤ 150 ms",
    );
    assert!(
        info.ready_ms <= 150.0,
        "the daemon took {} ms to be ready",
        info.ready_ms
    );

    // ---- a warm team: two stub agents.
    env.write_team(&format!(
        "[workspace]\nroot = \"lead\"\n\n[[agent]]\nname = \"lead\"\nrun = {}\n\n[[agent]]\nname = \"worker\"\nrun = {}\n\n[[agent]]\nname = \"busy\"\nrun = {}\n",
        toml_argv(&stub_argv("osc")),
        toml_argv(&stub_argv("plain")),
        toml_argv(&stub_argv("rec")),
    ));
    let up = env.json(&["up"]);
    let agent_pids: Vec<u32> = up["workspace"]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| agent["pid"].as_u64().unwrap() as u32)
        .collect();
    let token = env.wait_file("worker.token").trim().to_owned();
    let dir = Some(path_str(&env.ws));
    support::wait_until(
        "lead and busy idle",
        || env.json(&["ls"]),
        |value| agent(value, "lead")["state"] == "idle" && agent(value, "busy")["state"] == "idle",
    );

    #[cfg(windows)]
    let processes_before = job.total_processes();
    #[cfg(not(windows))]
    let children_before = {
        let mut children = pondlet_term::tree::child_pids(daemon_pid).unwrap_or_default();
        children.sort_unstable();
        children
    };

    // ---- in-process round trips on one warm connection.
    let mut user = Client::connect(&endpoint, None).unwrap();
    let mut as_worker = Client::connect(&endpoint, Some(&token)).unwrap();
    let rounds = 200;
    let mut measure = |name: &str, client: &mut Client, request: Request| {
        let mut wall = Vec::with_capacity(rounds);
        let mut inside = Vec::with_capacity(rounds);
        for _ in 0..rounds {
            let started = Instant::now();
            let reply = client.request(&request).unwrap();
            wall.push(started.elapsed());
            inside.push(Duration::from_micros(reply.took_us));
        }
        let median = median_ms(&mut wall);
        let p95 = percentile_ms(&mut wall, 95);
        let daemon_median = median_ms(&mut inside);
        row(
            &mut rows,
            &format!("{name} round trip, in-process (daemon's own share)"),
            format!("{median:.2} ms median, {p95:.2} ms p95 ({daemon_median:.2} ms)"),
            "≤ 15 ms",
        );
        assert!(median <= 15.0, "{name}: {median} ms");
    };
    measure(
        "ls",
        &mut user,
        Request::Ls {
            dir: dir.clone(),
            all: false,
        },
    );
    measure(
        "board show",
        &mut user,
        Request::BoardShow { dir: dir.clone() },
    );
    measure(
        "send",
        &mut user,
        Request::Send {
            dir: dir.clone(),
            agent: "worker".into(),
            text: "bench".into(),
        },
    );
    measure(
        "report",
        &mut as_worker,
        Request::Report {
            text: "bench".into(),
            blocked: false,
        },
    );
    measure(
        "status",
        &mut user,
        Request::Status {
            dir: dir.clone(),
            agent: None,
            seen: false,
        },
    );

    // Connect, hello and one request, as a command does it.
    let mut fresh: Vec<Duration> = (0..50)
        .map(|_| {
            time(|| {
                let mut client = Client::connect(&endpoint, None).unwrap();
                client
                    .request(&Request::Ls {
                        dir: dir.clone(),
                        all: false,
                    })
                    .unwrap();
            })
        })
        .collect();
    let connect_ms = median_ms(&mut fresh);
    row(
        &mut rows,
        "connect + hello + ls, in-process",
        format!("{connect_ms:.2} ms median"),
        "≤ 15 ms",
    );
    assert!(connect_ms <= 15.0);

    // ---- no process per request.
    #[cfg(windows)]
    {
        let after = job.total_processes();
        row(
            &mut rows,
            "processes the daemon started for 1,050 requests",
            format!("{}", after - processes_before),
            "0",
        );
        assert_eq!(
            after, processes_before,
            "the daemon started a process for a request"
        );
    }
    #[cfg(not(windows))]
    {
        let mut after = pondlet_term::tree::child_pids(daemon_pid).unwrap_or_default();
        after.sort_unstable();
        row(
            &mut rows,
            "the daemon's children after 1,050 requests",
            format!("{after:?} (before {children_before:?})"),
            "unchanged",
        );
        assert_eq!(after, children_before);
    }

    // ---- a command is one process: counted with a job object.
    #[cfg(windows)]
    {
        let commands: [(&str, Vec<&str>, Option<&str>); 5] = [
            ("ls", vec!["ls"], None),
            ("status", vec!["status"], None),
            ("send", vec!["send", "worker", "x"], None),
            ("board show", vec!["board", "show"], None),
            ("report", vec!["report", "x"], Some(token.as_str())),
        ];
        for (name, args, credential) in commands {
            let job = support::jobs::Job::new();
            let mut command = env.command(&args);
            command.stdout(Stdio::null()).stderr(Stdio::null());
            if let Some(token) = credential {
                command.env("PONDLET_TOKEN", token);
            }
            let started = Instant::now();
            let mut child = job.spawn(&mut command);
            let status = support::wait_child(&mut child, &format!("`pondlet {name}`"));
            let wall = started.elapsed();
            assert!(status.success(), "{name} failed");
            let total = job.total_processes();
            row(
                &mut rows,
                &format!("`{name}`: processes, wall time"),
                format!(
                    "{total} (itself), {:.0} ms wall (spawn baseline {spawn_ms:.0} ms)",
                    wall.as_secs_f64() * 1000.0
                ),
                "1 process",
            );
            assert_eq!(total, 1, "`pondlet {name}` started a child process");
        }
    }
    #[cfg(not(windows))]
    {
        let mut walls: Vec<Duration> = (0..5).map(|_| env.run(&["ls"]).wall).collect();
        row(
            &mut rows,
            "`ls` wall time",
            format!(
                "{:.0} ms (spawn baseline {spawn_ms:.0} ms)",
                median_ms(&mut walls)
            ),
            "spawn + ≤ 15 ms",
        );
        println!(
            "    (child processes of a command are counted on Windows only; the source scan covers the rest)"
        );
    }

    // ---- change → subscriber.
    let subscriber = Frames::new(
        Client::connect(&endpoint, None)
            .unwrap()
            .subscribe(&["board"])
            .unwrap(),
    );
    // A board write makes its change (the file, synced to disk) and then
    // publishes it. The rule is the push: the time from the request to the
    // event, less the daemon's own time making the change (`took_us`, the
    // write and its sync), which on a CI runner's disk alone can pass 50 ms
    // (GitHub's Linux runner: 70 ms median, a sync). The whole path and the
    // write's own share are reported beside it.
    let mut whole = Vec::new();
    let mut writes = Vec::new();
    let mut latencies = Vec::new();
    for round in 0..30 {
        let started = Instant::now();
        let reply = user
            .request(&Request::BoardWrite {
                dir: dir.clone(),
                mode: BoardMode::Set,
                markdown: format!("round {round}"),
            })
            .unwrap();
        let write = Duration::from_micros(reply.took_us);
        let deadline = Instant::now() + QUICK;
        let mut last = String::from("nothing");
        loop {
            match subscriber.next(
                deadline,
                &format!("the board event of round {round}"),
                || last.clone(),
            ) {
                ServerFrame::Event { topic, .. } if topic == "board" => break,
                other => last = format!("{other:?}"),
            }
        }
        let elapsed = started.elapsed();
        whole.push(elapsed);
        writes.push(write);
        latencies.push(elapsed.saturating_sub(write));
    }
    let push_ms = median_ms(&mut latencies);
    let push_p95 = percentile_ms(&mut latencies, 95);
    let whole_ms = median_ms(&mut whole);
    let write_ms = median_ms(&mut writes);
    let write_p95 = percentile_ms(&mut writes, 95);
    row(
        &mut rows,
        "change → subscriber (board write → event, less the write itself)",
        format!("{push_ms:.2} ms median, {push_p95:.2} ms p95 (the whole path {whole_ms:.2} ms)"),
        "≤ 50 ms",
    );
    row(
        &mut rows,
        "  the board write itself, its sync to disk included (the reply's took_us)",
        format!("{write_ms:.2} ms median, {write_p95:.2} ms p95"),
        "p95 ≤ 1500 ms",
    );
    assert!(push_ms <= 50.0);
    assert!(
        write_p95 <= support::WRITE_P95_MS,
        "the board write's p95 {write_p95:.1} ms is over {} ms",
        support::WRITE_P95_MS
    );

    // The same through a terminal: send → the stub prints OSC → event.
    let agents = Frames::new(
        Client::connect(&endpoint, None)
            .unwrap()
            .subscribe(&["agents"])
            .unwrap(),
    );
    // Waits, on the `agents` topic, until `name` is in `state`; fails after
    // QUICK saying what it waited for and the state it last saw.
    let await_state = |user: &mut Client, name: &str, state: &str, what: &str| {
        let deadline = Instant::now() + QUICK;
        let mut last = Value::Null;
        loop {
            let frame = agents.next(deadline, what, || format!("{name} was {last}"));
            if let ServerFrame::Event { .. } = frame {
                let ls = user
                    .request(&Request::Ls {
                        dir: dir.clone(),
                        all: false,
                    })
                    .unwrap()
                    .data;
                last = agent(&ls, name)["state"].clone();
                if last == state {
                    return;
                }
            }
        }
    };
    let mut osc = Vec::new();
    for (round, state) in ["work", "idle", "work", "idle", "work", "idle"]
        .iter()
        .enumerate()
    {
        let started = Instant::now();
        user.request(&Request::SendRaw {
            dir: dir.clone(),
            agent: "lead".into(),
            data: pondlet::util::b64_encode(format!("{state}\r").as_bytes()),
        })
        .unwrap();
        let expected = if *state == "work" { "working" } else { "idle" };
        await_state(
            &mut user,
            "lead",
            expected,
            &format!("lead {expected} after send-raw {state:?} (round {round})"),
        );
        osc.push(started.elapsed());
    }
    row(
        &mut rows,
        "send-raw → state change seen by a subscriber (cooked-mode stub; see the split below)",
        format!("{:.1} ms median", median_ms(&mut osc)),
        "reported only",
    );

    // The same path split in two by the stub's own clock (same machine,
    // same epoch clock): typed → the program's read, and the program's
    // OSC 7501 → the subscriber's refetch showing it.
    let mut input = Vec::new();
    let mut output = Vec::new();
    let mut whole = Vec::new();
    for round in 0..6 {
        let before_reads = reads(&env, "busy").len();
        let before_oscs = printed(&env, "busy")
            .iter()
            .filter(|(_, note)| note == "osc working")
            .count();
        let sent_at = pondlet_core::now_ms();
        let started = Instant::now();
        user.request(&Request::SendRaw {
            dir: dir.clone(),
            agent: "busy".into(),
            data: pondlet::util::b64_encode(b"\r"),
        })
        .unwrap();
        await_state(
            &mut user,
            "busy",
            "working",
            &format!("busy working after an Enter (round {round})"),
        );
        let seen_at = sent_at + u64::try_from(started.elapsed().as_millis()).unwrap();
        whole.push(started.elapsed());
        let deadline = Instant::now() + SLOW;
        let (read_at, osc_at) = loop {
            let read = reads(&env, "busy").get(before_reads).map(|(at, _)| *at);
            let osc = printed(&env, "busy")
                .iter()
                .filter(|(_, note)| note == "osc working")
                .nth(before_oscs)
                .map(|(at, _)| *at);
            if let (Some(read), Some(osc)) = (read, osc) {
                break (read, osc);
            }
            assert!(Instant::now() < deadline, "the stub logged nothing");
            std::thread::sleep(Duration::from_millis(20));
        };
        input.push(Duration::from_millis(read_at.saturating_sub(sent_at)));
        output.push(Duration::from_millis(seen_at.saturating_sub(osc_at)));
        // Its turn ends on its own (`idle` after 400 ms); wait for that.
        await_state(
            &mut user,
            "busy",
            "idle",
            &format!("busy idle at the end of its turn (round {round})"),
        );
    }
    row(
        &mut rows,
        "  typed → the program's read (raw-mode stub's clock, 1 ms resolution)",
        format!("{:.0} ms median", median_ms(&mut input)),
        "reported only",
    );
    row(
        &mut rows,
        "  the program's OSC 7501 → subscriber refetch shows it",
        format!("{:.0} ms median", median_ms(&mut output)),
        "≤ 50 ms",
    );
    let output_ms = median_ms(&mut output);
    assert!(output_ms <= 50.0, "OSC → subscriber took {output_ms} ms");
    row(
        &mut rows,
        "  the whole path, typed → subscriber (raw-mode stub)",
        format!("{:.1} ms median", median_ms(&mut whole)),
        "reported only",
    );
    drop(agents);
    drop(subscriber);
    drop(user);
    drop(as_worker);

    // ---- idle CPU with two agents running.
    support::wait_until(
        "both agents quiet",
        || env.json(&["ls"]),
        // The benchmark's reports left the worker `done`; quiet is what
        // matters here: neither is working.
        |value| {
            agent(value, "lead")["state"] != "working"
                && agent(value, "worker")["state"] != "working"
        },
    );
    match daemon_cpu_ms(daemon_pid) {
        Some(before) => {
            std::thread::sleep(Duration::from_secs(5));
            let used = daemon_cpu_ms(daemon_pid).unwrap() - before;
            row(
                &mut rows,
                "daemon CPU over 5 s idle, 2 agents running",
                format!("{used:.1} ms"),
                "≈ 0 (≤ 100 ms)",
            );
            assert!(
                used <= 100.0,
                "the idle daemon used {used} ms of CPU in 5 s"
            );
        }
        None => println!("    (process CPU time is not read on this platform)"),
    }

    // ---- mail waiting for a busy agent: nothing wakes until it is free.
    let mut user = Client::connect(&endpoint, None).unwrap();
    ctl(&env, "busy", "osc working");
    support::wait_until(
        "busy working",
        || env.json(&["ls"]),
        |value| agent(value, "busy")["state"] == "working",
    );
    for index in 0..20 {
        user.request(&Request::Send {
            dir: dir.clone(),
            agent: "busy".into(),
            text: format!("bench mail {index}"),
        })
        .unwrap();
    }
    // Its last output (the OSC) asks the clock to look again when the
    // activity window ends; let that pass before counting.
    std::thread::sleep(Duration::from_millis(3500));
    let reads_before = reads(&env, "busy").len();
    let info =
        |user: &mut Client| -> pondlet::protocol::ServeInfo { user.call(&Request::Info).unwrap() };
    let before = info(&mut user).wakes;
    let cpu_before = daemon_cpu_ms(daemon_pid);
    std::thread::sleep(Duration::from_secs(5));
    let after = info(&mut user).wakes;
    let cpu_used = daemon_cpu_ms(daemon_pid).map(|now| now - cpu_before.unwrap_or(now));
    row(
        &mut rows,
        "20 messages waiting 5 s for a busy agent: clock wakes, gate looks",
        format!(
            "{}, {}",
            after.clock - before.clock,
            after.gate - before.gate
        ),
        "0, 0",
    );
    assert_eq!(after.clock, before.clock, "the clock woke for a busy agent");
    assert_eq!(
        after.gate, before.gate,
        "the gate was looked at for nothing"
    );
    assert_eq!(
        reads(&env, "busy").len(),
        reads_before,
        "typed into a busy agent"
    );
    if let Some(used) = cpu_used {
        row(
            &mut rows,
            "  and the daemon's CPU over those 5 s",
            format!("{used:.1} ms"),
            "≈ 0 (≤ 100 ms)",
        );
        assert!(used <= 100.0, "{used} ms of CPU with mail waiting");
    }
    // The agent says it is free: delivered on that event (after the
    // rule's 800 ms of quiet), coalesced into one delivery.
    ctl(&env, "busy", "osc idle");
    let deadline = Instant::now() + SLOW;
    while !support::received(&env, "busy").contains("bench mail 19") {
        assert!(Instant::now() < deadline, "never delivered");
        std::thread::sleep(Duration::from_millis(20));
    }
    let idle_at = printed(&env, "busy")
        .iter()
        .rev()
        .find(|(_, note)| note == "osc idle")
        .map(|(at, _)| *at)
        .unwrap();
    let typed_at = reads(&env, "busy")[reads_before].0;
    let woke = info(&mut user).wakes;
    row(
        &mut rows,
        "  the agent's `idle` → the mail typed (800 ms of it is the rule's quiet)",
        format!(
            "{} ms; {} gate look(s), {} clock wake(s), 1 delivery for 20 messages",
            typed_at.saturating_sub(idle_at),
            woke.gate - after.gate,
            woke.clock - after.clock
        ),
        "≥ 800 ms, reported",
    );
    assert!(typed_at >= idle_at + 790);
    drop(user);

    // ---- (step 5) a conductor team with a brain and no run: nothing wakes.
    let conductor_ws = env.root.as_path().join("conductor team");
    let brains = env.root.as_path().join("brains");
    std::fs::create_dir_all(&conductor_ws).unwrap();
    std::fs::create_dir_all(&brains).unwrap();
    std::fs::write(
        conductor_ws.join("pondlet.toml"),
        format!(
            "[workspace]\nroot = \"lead\"\n\n[[agent]]\nname = \"lead\"\nconductor = {{ brain = {} }}\n\n[[agent]]\nname = \"helper\"\nrun = {}\n",
            toml_argv(&brain::argv(&brains)),
            toml_argv(&stub_argv("rec")),
        ),
    )
    .unwrap();
    let conductor_dir = path_str(&conductor_ws);
    let up_conductor = env.json(&["-C", &conductor_dir, "up"]);
    let helper_pid = support::agent(&up_conductor["workspace"], "helper")["pid"]
        .as_u64()
        .unwrap() as u32;
    support::wait_until(
        "helper idle",
        || env.json(&["-C", &conductor_dir, "ls"]),
        |value| agent(value, "helper")["state"] == "idle",
    );
    let mut user = Client::connect(&endpoint, None).unwrap();
    // Let every activity window close before counting.
    std::thread::sleep(Duration::from_millis(3500));
    let before = info(&mut user).wakes;
    let cpu_before = daemon_cpu_ms(daemon_pid);
    std::thread::sleep(Duration::from_secs(5));
    let after = info(&mut user).wakes;
    let cpu_used = daemon_cpu_ms(daemon_pid).map(|now| now - cpu_before.unwrap_or(now));
    row(
        &mut rows,
        "conductor team with a brain, no run, 5 s: clock wakes, stall checks, brain calls",
        format!(
            "{}, {}, {}",
            after.clock - before.clock,
            after.conductor - before.conductor,
            after.brain_calls - before.brain_calls
        ),
        "0, 0, 0",
    );
    assert_eq!(after.clock, before.clock, "the clock woke for an idle team");
    assert_eq!(
        after.conductor, before.conductor,
        "a stall check ran on a timer"
    );
    assert_eq!(after.brain_calls, 0, "the brain was asked with no run");
    assert_eq!(brain::calls(&brains), 0);
    if let Some(used) = cpu_used {
        row(
            &mut rows,
            "  and the daemon's CPU over those 5 s",
            format!("{used:.1} ms"),
            "≈ 0 (≤ 100 ms)",
        );
        assert!(used <= 100.0, "{used} ms of CPU for an idle conductor team");
    }
    drop(user);
    let down = env.json(&["-C", &conductor_dir, "down"]);
    assert_eq!(down["stopped"].as_array().unwrap().len(), 1);
    assert_gone(helper_pid);

    // ---- (step 6, mods) no mod in use costs nothing; an event mod does
    // not slow a change down.
    let mut user = Client::connect(&endpoint, None).unwrap();
    let wakes = info(&mut user).wakes;
    row(
        &mut rows,
        "no mod installed, the whole bench so far: mod processes, event looks",
        format!("{}, {}", wakes.mod_processes, wakes.mod_dispatches),
        "0, 0",
    );
    assert_eq!(
        wakes.mod_processes, 0,
        "a process for a mod nobody installed"
    );
    assert_eq!(wakes.mod_dispatches, 0, "an event look with no event mod");
    let token = env.wait_file("busy.token");
    let change_to_push = || -> f64 {
        let events = Frames::new(
            Client::connect(&endpoint, None)
                .unwrap()
                .subscribe(&["agents"])
                .unwrap(),
        );
        let mut busy = Client::connect(&endpoint, Some(token.trim())).unwrap();
        let mut samples = Vec::new();
        for index in 0..30 {
            let state = if index % 2 == 0 {
                pondlet_core::AgentState::Working
            } else {
                pondlet_core::AgentState::Idle
            };
            let started = Instant::now();
            busy.request(&Request::Hook {
                tool: "claude".into(),
                event: "bench".into(),
                state,
                message: None,
                final_message: None,
                ends_turn: false,
                turn: None,
                started_ms: None,
            })
            .unwrap();
            loop {
                if let ServerFrame::Event { topic, .. } =
                    events.next(Instant::now() + QUICK, "the agents event", String::new)
                    && topic == "agents"
                {
                    break;
                }
            }
            samples.push(started.elapsed());
        }
        median_ms(&mut samples)
    };
    let without = change_to_push();
    let mod_dir = env.root.as_path().join("bench-mod");
    std::fs::create_dir_all(&mod_dir).unwrap();
    std::fs::write(
        mod_dir.join("pondlet-mod.toml"),
        format!(
            "id = \"bench-events\"\nname = \"bench\"\nversion = \"1.0.0\"\n\n[[events]]\non = \"agent.state_changed\"\ncommand = {}\n",
            toml_argv(&stub_argv("exit"))
        ),
    )
    .unwrap();
    env.json(&["mod", "install", &path_str(&mod_dir), "--yes"]);
    env.json(&["mod", "events", "bench-events", "on"]);
    let before = info(&mut user).wakes;
    let with = change_to_push();
    let after = info(&mut user).wakes;
    row(
        &mut rows,
        "state change (an agent's hook) → subscriber: no mod / an event mod on",
        format!("{without:.2} ms / {with:.2} ms median of 30"),
        "≤ 50 ms, unchanged within noise",
    );
    assert!(without <= 50.0 && with <= 50.0);
    assert!(
        with <= (without * 2.0).max(without + 5.0),
        "an event mod slowed the change down: {without} → {with} ms"
    );
    let looks = after.mod_dispatches - before.mod_dispatches;
    let spent = after.mod_dispatch_us - before.mod_dispatch_us;
    row(
        &mut rows,
        "  the daemon's own time per event look (dispatcher, off the change's path)",
        format!(
            "{:.0} µs mean over {looks} looks; {} event(s) queued, {} dropped, {} process(es)",
            spent as f64 / looks.max(1) as f64,
            after.mod_events - before.mod_events,
            after.mod_dropped - before.mod_dropped,
            after.mod_processes - before.mod_processes
        ),
        "reported",
    );
    assert!(looks > 0, "the dispatcher never looked");
    env.json(&["mod", "remove", "bench-events", "--yes"]);
    drop(user);

    // ---- tear down.
    let down = env.json(&["down"]);
    assert_eq!(down["stopped"].as_array().unwrap().len(), 3);
    for pid in agent_pids {
        assert_gone(pid);
    }
    env.stop_daemon();
    let _ = daemon.wait();
    assert_gone(daemon_pid);

    println!("\n    {:<72} {:<44} budget", "rule", "measured");
    for row in &rows {
        println!("    {:<72} {:<44} {}", row.rule, row.value, row.budget);
    }
    let _ = SLOW;
}

/// *(security review, 2026-12-05)* Every mod command - each event's too -
/// has its mod's files checked right before it starts
/// (`mods::store::verify_files`): file reads in the daemon, no process. An
/// event storm on an unchanged mod must not hash its files again and again:
/// with nothing moved the check is a walk of the folder (one `stat` per
/// file), and a full read happens only when a file moved. Measured on the
/// shape of the example mods (4 small files) and on a large mod (500 files,
/// 4 MiB), beside a full read of the same folder.
fn the_check_of_a_mods_files_per_event() {
    use pondlet::mods::store::{digest_dir, full_reads, verify_files};
    let temp = tempfile::tempdir().unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    let make = |name: &str, files: usize, size: usize| {
        let dir = temp.path().join(name);
        for n in 0..files {
            let path = dir.join(format!("d{}", n % 10)).join(format!("f{n}.sh"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![b'x'; size]).unwrap();
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        dir
    };
    let small = make("small", 4, 400);
    let large = make("large", 500, 8 * 1024);
    // On Unix the change time of a file just aged is recent for a moment.
    #[cfg(unix)]
    std::thread::sleep(Duration::from_secs(4));
    for (name, dir, budget_us) in [
        ("4 files", &small, 2_000.0),
        ("500 files, 4 MiB", &large, 100_000.0),
    ] {
        let installed = digest_dir(dir).unwrap();
        assert_eq!(verify_files(dir).unwrap(), installed);
        let reads = full_reads(dir);
        let rounds = 200;
        let started = Instant::now();
        for _ in 0..rounds {
            assert_eq!(verify_files(dir).unwrap(), installed);
        }
        let hit_us = started.elapsed().as_secs_f64() * 1e6 / f64::from(rounds);
        assert_eq!(
            full_reads(dir),
            reads,
            "{name}: an unchanged mod was read again"
        );
        let started = Instant::now();
        for _ in 0..20 {
            digest_dir(dir).unwrap();
        }
        let full_us = started.elapsed().as_secs_f64() * 1e6 / 20.0;
        println!(
            "    the check of a mod's files, {name}: {hit_us:.0} us per command when nothing moved; a full read {full_us:.0} us (budget for the walk: {budget_us:.0} us)"
        );
        assert!(hit_us < budget_us, "{name}: {hit_us:.0} us per check");
    }
}
