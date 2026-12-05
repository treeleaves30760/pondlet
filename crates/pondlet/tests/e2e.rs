//! The whole of step 3, through the real binary: `init` → `up` with two stub
//! agents (one announces its states with OSC 7501) → `ls --watch --json`
//! sees states change by push → `send --raw` reaches the stub → an
//! agent-scoped `report` works and forbidden agent-scoped actions are
//! refused with the rule's text → `attach` in a real terminal, detached
//! with Ctrl-] → `down` → `serve stop` → no process left.

mod support;

use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::protocol::{Request, ServerFrame, WorkspaceView};
use pondlet::util::b64_decode;
use pondlet_core::{Backend, BackendEvent, RecvError, Size, TerminalSpec};
use pondlet_term::PtyBackend;
use serde_json::Value;
use support::{Env, SLOW, agent, assert_gone, path_str, stub_argv, toml_argv};
use unicode_width::UnicodeWidthStr;

fn main() {
    support::stub::maybe_run();
    support::run_tests(&[("team_end_to_end", team_end_to_end)]);
}

fn wait_pushed(lines: &Receiver<Value>, what: &str, check: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + SLOW;
    let mut last = Value::Null;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match lines.recv_timeout(left) {
            Ok(value) => {
                if check(&value) {
                    return value;
                }
                last = value;
            }
            Err(_) => panic!("no pushed snapshot with {what}; last: {last:#}"),
        }
    }
}

fn team_end_to_end() {
    let env = Env::new();

    // init writes a valid starter and never overwrites it.
    let init = env.run(&["init"]);
    assert_eq!(init.code, 0, "{init:#?}");
    assert!(env.ws.join("pondlet.toml").is_file());
    let again = env.run(&["init", "--json"]);
    assert_eq!(again.code, 1, "{again:#?}");
    assert_eq!(again.json()["error"]["code"], "exists");
    assert_eq!(env.json(&["check"])["valid"], true);

    // The test's own team: two stubs.
    env.write_team(&format!(
        "[workspace]\nname = \"e2e 試験\"\nroot = \"lead\"\n\n\
         [[agent]]\nname = \"lead\"\nrun = {}\n\n\
         [[agent]]\nname = \"worker\"\nrun = {}\n",
        toml_argv(&stub_argv("osc")),
        toml_argv(&stub_argv("plain")),
    ));
    assert_eq!(env.json(&["check"])["valid"], true);

    // up starts the daemon on demand and both agents.
    let up = env.json(&["up"]);
    let mut started: Vec<&str> = up["started"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    started.sort_unstable();
    assert_eq!(started, ["lead", "worker"], "{up:#}");
    let daemon = env.daemon_pid().expect("a daemon");
    let pids: Vec<u32> = up["workspace"]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| agent["pid"].as_u64().unwrap() as u32)
        .collect();
    assert_eq!(pids.len(), 2);

    // `ls --watch --json`: one line per change, pushed.
    let mut watch = env
        .command(&["ls", "--watch", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let (sender, lines) = std::sync::mpsc::channel::<Value>();
    {
        let stdout = watch.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(value) = serde_json::from_str(&line)
                    && sender.send(value).is_err()
                {
                    return;
                }
            }
        });
    }
    let idle = wait_pushed(&lines, "lead idle by osc, paste on", |value| {
        let lead = agent(value, "lead");
        lead["state"] == "idle" && lead["source"] == "osc" && lead["bracketed_paste"] == true
    });
    assert_eq!(agent(&idle, "worker")["bracketed_paste"], false);

    // send --raw reaches the stub; its OSC answer arrives by push.
    let raw = env.run(&["send", "--raw", "lead", "work", "--enter"]);
    assert_eq!(raw.code, 0, "{raw:#?}");
    wait_pushed(&lines, "lead working by osc", |value| {
        let lead = agent(value, "lead");
        lead["state"] == "working" && lead["source"] == "osc"
    });
    let raw = env.run(&["send", "--raw", "lead", "paste-off", "--enter"]);
    assert_eq!(raw.code, 0, "{raw:#?}");
    wait_pushed(&lines, "lead's bracketed paste off", |value| {
        agent(value, "lead")["bracketed_paste"] == false
    });

    // Bytes typed with --raw arrive in the worker's terminal as typed:
    // watched through an attached stream, in-process.
    {
        let client = Client::connect(&env.endpoint(), None).unwrap();
        let stream = support::Frames::new(
            client
                .attach(Some(path_str(&env.ws)), "worker", 100, 30)
                .unwrap(),
        );
        let raw = env.run(&["send", "--raw", "worker", "hello there", "--enter"]);
        assert_eq!(raw.code, 0, "{raw:#?}");
        let mut seen = Vec::new();
        let deadline = Instant::now() + SLOW;
        while !String::from_utf8_lossy(&seen).contains("GOT:hello there") {
            let frame = stream.next(deadline, "GOT:hello there on the attached screen", || {
                format!("{:?}", String::from_utf8_lossy(&seen))
            });
            if let ServerFrame::Out { data } = frame {
                seen.extend(b64_decode(&data).unwrap());
            }
        }
        drop(stream);
    }

    // A message waits, undelivered, in the inbox.
    let sent = env.json(&["send", "worker", "please review parser.rs"]);
    assert_eq!(sent["status"], "undelivered");
    let listed = env.json(&["ls"]);
    assert_eq!(agent(&listed, "worker")["inbox"]["undelivered"], 1);

    // The worker reports, as an agent, from inside its terminal.
    let raw = env.run(&[
        "send",
        "--raw",
        "worker",
        "report - 完成 all good ✓",
        "--enter",
    ]);
    assert_eq!(raw.code, 0, "{raw:#?}");
    let result = env.wait_file("worker.report");
    assert!(
        result.starts_with("0\n"),
        "the agent's report failed: {result}"
    );
    let reported = wait_pushed(&lines, "worker done by report", |value| {
        let worker = agent(value, "worker");
        worker["state"] == "done" && worker["source"] == "report"
    });
    let report = &agent(&reported, "worker")["last_report"];
    assert_eq!(report["to"], "lead");
    // A report may begin with `-` (a Markdown list item).
    assert_eq!(report["text"], "- 完成 all good ✓");
    // On its way to the lead's prompt by the delivery rule.
    assert!(
        ["undelivered", "typing", "delivered", "unconfirmed"]
            .contains(&report["status"].as_str().unwrap()),
        "{report:#}"
    );

    // "Seen" is a person looking: not --json, not ls; `status <agent>` as
    // text is.
    let json = env.json(&["status", "worker"]);
    assert_eq!(agent(&json, "worker")["state"], "done");
    assert_eq!(agent(&env.json(&["ls"]), "worker")["state"], "done");
    let looked = env.run(&["status", "worker"]);
    assert_eq!(looked.code, 0, "{looked:#?}");
    // One agent's detail, under the workspace's own line: both agents run,
    // whichever one is shown.
    let header = looked.stdout.lines().next().unwrap_or_default();
    assert!(header.contains("  2 running"), "{}", looked.stdout);
    let counted: u64 = json["counts"]
        .as_object()
        .unwrap()
        .values()
        .map(|count| count.as_u64().unwrap())
        .sum();
    assert_eq!(counted, 2, "{json:#}");
    assert_eq!(agent(&env.json(&["ls"]), "worker")["state"], "idle");

    // What it may not do is refused, with the rule's text.
    let raw = env.run(&["send", "--raw", "worker", "forbid", "--enter"]);
    assert_eq!(raw.code, 0, "{raw:#?}");
    let forbid = env.wait_file("worker.forbid");
    assert!(forbid.starts_with("1\n"), "{forbid}");
    assert!(forbid.contains("refused by the privilege rule"), "{forbid}");
    assert!(forbid.contains("error[refused]"), "{forbid}");
    // And the daemon's log has it: who asked, which rule.
    let log = std::fs::read_to_string(env.config.join("serve.log")).unwrap();
    assert!(
        log.lines()
            .any(|line| line.contains("refused") && line.contains("/worker by the privilege rule")),
        "{log}"
    );
    // Not finding an agent is not a refusal.
    let ghost = env.run(&["send", "ghost", "hi"]);
    assert_eq!(ghost.code, 1, "{ghost:#?}");
    assert!(ghost.stderr.contains("error[not-found]"), "{ghost:#?}");
    assert!(!ghost.stderr.contains("refused"), "{ghost:#?}");
    let raw = env.run(&["send", "--raw", "worker", "raw-forbid", "--enter"]);
    assert_eq!(raw.code, 0, "{raw:#?}");
    let forbid = env.wait_file("worker.rawforbid");
    assert!(forbid.starts_with("1\n"), "{forbid}");
    assert!(forbid.contains("refused by the user-only rule"), "{forbid}");

    // An unknown credential is refused outright.
    let bogus = env.run_with(&["ls"], &[("PONDLET_TOKEN", "not-a-credential")]);
    assert_eq!(bogus.code, 1, "{bogus:#?}");
    assert!(
        bogus.stderr.contains("refused by the credential rule"),
        "{bogus:#?}"
    );

    // In-process, with the worker's credential: it sees itself only (it is
    // not privileged), and may not read the lead's state.
    {
        let token = env.wait_file("worker.token");
        let mut client = Client::connect(&env.endpoint(), Some(token.trim())).unwrap();
        let ws: WorkspaceView = client
            .call(&Request::Status {
                dir: None,
                agent: None,
                seen: false,
            })
            .unwrap();
        let names: Vec<&str> = ws.agents.iter().map(|agent| agent.name.as_str()).collect();
        assert_eq!(names, ["worker"]);
        let refused = client
            .request(&Request::Status {
                dir: None,
                agent: Some("lead".into()),
                seen: false,
            })
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("refused by the privilege rule"),
            "{refused}"
        );
    }

    // The text table: 80 columns, aligned with CJK in it.
    let table = env.run(&["ls"]);
    assert_eq!(table.code, 0, "{table:#?}");
    for line in table.stdout.lines() {
        assert!(line.width() <= 80, "{} cells: {line}", line.width());
    }
    assert!(table.stdout.contains("e2e 試験"), "{}", table.stdout);
    // The folder is cut at a separator, keeping its own name whole.
    let header = table.stdout.lines().next().unwrap();
    assert!(header.contains("work space"), "{header}");
    if header.contains('…') {
        assert!(
            header.contains("…\\") || header.contains("…/"),
            "cut mid-name: {header}"
        );
    }
    let rows: Vec<&str> = table
        .stdout
        .lines()
        .filter(|line| {
            line.starts_with("AGENT") || line.starts_with("lead") || line.starts_with("worker")
        })
        .collect();
    assert_eq!(rows.len(), 3, "{}", table.stdout);
    let state_column = |line: &str| {
        let at = ["STATE", "working", "idle", "done", "blocked", "unknown"]
            .iter()
            .filter_map(|word| line.find(word))
            .min()
            .unwrap();
        line[..at].width()
    };
    assert!(
        rows.windows(2)
            .all(|pair| state_column(pair[0]) == state_column(pair[1])),
        "{}",
        table.stdout
    );

    attach_in_a_terminal(&env);

    // down stops both agents and their processes.
    let down = env.json(&["down"]);
    assert_eq!(down["stopped"].as_array().unwrap().len(), 2, "{down:#}");
    for pid in pids {
        assert_gone(pid);
    }
    let listed = env.json(&["ls"]);
    assert_eq!(agent(&listed, "lead")["running"], false);

    let _ = watch.kill();
    let _ = watch.wait();

    env.stop_daemon();
    assert_gone(daemon);
    assert!(Client::connect(&env.endpoint(), None).is_err());
    let status = env.run(&["serve", "status"]);
    assert_eq!(status.code, 3, "{status:#?}");
}

/// `pondlet attach worker` in a real terminal (the built-in PTY backend):
/// it shows the agent, passes keys, and Ctrl-] detaches with exit 0.
fn attach_in_a_terminal(env: &Env) {
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let spec = TerminalSpec {
        argv: vec![
            path_str(&support::pondlet_exe()),
            "attach".into(),
            "worker".into(),
        ],
        cwd: env.ws.clone(),
        env: vec![
            ("PONDLET_CONFIG_DIR".into(), path_str(&env.config)),
            ("NO_COLOR".into(), "1".into()),
        ],
        size: Size::new(100, 30),
    };
    let info = backend.create(&spec).unwrap();
    let stream = backend.subscribe(&info.id).unwrap();
    let mut seen = stream.replay.clone();
    let read_until = |needle: &str, seen: &mut Vec<u8>| {
        let deadline = Instant::now() + SLOW;
        while !String::from_utf8_lossy(seen).contains(needle) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "no {needle:?} in {:?}",
                String::from_utf8_lossy(seen)
            );
            match stream.recv_timeout(left.min(Duration::from_secs(5))) {
                Ok(chunk) => seen.extend(chunk),
                Err(RecvError::Timeout) => {}
                Err(end) => panic!(
                    "attach ended ({end:?}): {:?}",
                    String::from_utf8_lossy(seen)
                ),
            }
        }
    };
    // The replay of the worker's own terminal comes through. (The banner
    // `attach` prints first is drawn over by it, so it is not looked for.)
    read_until("READY worker", &mut seen);
    backend.send(&info.id, b"ping\r").unwrap();
    read_until("GOT:ping", &mut seen);
    backend.send(&info.id, b"\x1d").unwrap();
    let deadline = Instant::now() + SLOW;
    let exit = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(BackendEvent::Removed { id, exit, .. }) if id == info.id => break exit,
            Ok(_) => {}
            Err(_) => panic!(
                "attach did not exit after Ctrl-]: {:?}",
                String::from_utf8_lossy(&seen)
            ),
        }
    };
    assert_eq!(exit.expect("an exit status").code, Some(0));
    assert!(backend.shutdown(SLOW));
    if let Some(pid) = info.pid {
        assert_gone(pid);
    }
}
