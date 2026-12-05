//! `serve start | status | stop | restart | logs`, as design 6.5 lists
//! them: idempotent start; status's three outcomes and exit codes; a stale
//! state file cleaned and said so; liveness by connecting; graceful stop,
//! then the process tree after a timeout; the state file removed on exit;
//! an explicit start never idles out, an on-demand daemon does.

mod support;

use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::protocol::{Request, ServeInfo};
use support::{Env, SLOW, agent, assert_gone, stub_argv, toml_argv};

fn main() {
    support::stub::maybe_run();
    support::run_tests(&[
        ("start_status_restart_stop", start_status_restart_stop),
        (
            "a_stale_state_file_is_cleaned_and_said",
            a_stale_state_file_is_cleaned_and_said,
        ),
        (
            "an_on_demand_daemon_idles_out",
            an_on_demand_daemon_idles_out,
        ),
        (
            "an_explicit_start_never_idles_out",
            an_explicit_start_never_idles_out,
        ),
        (
            "a_stuck_stop_ends_the_process_tree",
            a_stuck_stop_ends_the_process_tree,
        ),
        (
            "a_killed_daemon_is_no_daemon_at_once",
            a_killed_daemon_is_no_daemon_at_once,
        ),
    ]);
}

fn start_status_restart_stop() {
    let env = Env::new();
    let stopped = env.run(&["serve", "status"]);
    assert_eq!(stopped.code, 3, "{stopped:#?}");
    assert!(stopped.stdout.starts_with("stopped"), "{stopped:#?}");
    assert_eq!(
        env.run(&["serve", "status", "--json"]).json()["status"],
        "stopped"
    );

    let started = env.json(&["serve", "start"]);
    assert_eq!(started["status"], "started");
    let pid = started["info"]["pid"].as_u64().unwrap() as u32;
    assert_eq!(started["info"]["idles_out"], false);
    let state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(env.config.join("serve.json")).unwrap())
            .unwrap();
    assert_eq!(state["pid"], pid);

    // Idempotent: already running is success, with the facts.
    let again = env.run(&["serve", "start"]);
    assert_eq!(again.code, 0, "{again:#?}");
    assert!(again.stdout.contains("already running"), "{again:#?}");
    for fact in ["pid", "version", "endpoint", "log"] {
        assert!(again.stdout.contains(fact), "{fact}: {again:#?}");
    }
    assert_eq!(env.json(&["serve", "start"])["info"]["pid"], pid);

    let running = env.run(&["serve", "status"]);
    assert_eq!(running.code, 0, "{running:#?}");
    assert!(running.stdout.starts_with("running"), "{running:#?}");

    let logs = env.run(&["serve", "logs", "-n", "20"]);
    assert_eq!(logs.code, 0);
    assert!(logs.stdout.contains("listening on"), "{logs:#?}");

    let restarted = env.json(&["serve", "restart"]);
    let new_pid = restarted["started"]["info"]["pid"].as_u64().unwrap() as u32;
    assert_ne!(new_pid, pid);
    assert_gone(pid);

    let stop = env.json(&["serve", "stop"]);
    assert_eq!(stop["status"], "stopped");
    assert_eq!(stop["forced"], false);
    assert_gone(new_pid);
    assert!(
        !env.config.join("serve.json").exists(),
        "the state file outlived the daemon"
    );
    assert_eq!(env.run(&["serve", "status"]).code, 3);
    // Stopping what is not running is not an error.
    assert_eq!(env.run(&["serve", "stop"]).code, 0);
}

fn a_stale_state_file_is_cleaned_and_said() {
    let env = Env::new();
    // A state file naming a live pid (this test's own) that serves nothing:
    // liveness is a connection, so it must still read as stale.
    let stale = serde_json::json!({
        "pid": std::process::id(),
        "endpoint": "nowhere",
        "version": "0.0.0",
        "log": "x",
        "started_at_ms": 1,
        "on_demand": false
    });
    std::fs::write(env.config.join("serve.json"), stale.to_string()).unwrap();
    let status = env.run(&["serve", "status"]);
    assert_eq!(status.code, 4, "{status:#?}");
    assert!(status.stdout.contains("stale"), "{status:#?}");
    assert!(
        status.stdout.contains("removed the state file"),
        "{status:#?}"
    );
    assert!(!env.config.join("serve.json").exists());
    // Right after: no daemon, said as such (3), never an error. The left
    // value and the output are printed if not.
    let status = env.run(&["serve", "status"]);
    assert_eq!(status.code, 3, "{status:#?}");
}

fn wait_for_exit(env: &Env, pid: u32) {
    assert_gone(pid);
    let deadline = Instant::now() + SLOW;
    while env.config.join("serve.json").exists() {
        assert!(
            Instant::now() < deadline,
            "the state file outlived the daemon"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn an_on_demand_daemon_idles_out() {
    let env = Env::new();
    // A command that needs the daemon starts one on demand.
    let board = env.run_with(
        &["board", "show", "--json"],
        &[("PONDLET_SERVE_IDLE_MS", "5000")],
    );
    assert_eq!(board.code, 0, "{board:#?}");
    // Asked in-process: starting another command can take longer than the
    // idle period on a slow machine. The connection itself keeps the daemon
    // up until it closes.
    let info: ServeInfo = Client::connect(&env.endpoint(), None)
        .expect("the on-demand daemon is still up")
        .call(&Request::Info)
        .unwrap();
    assert!(info.on_demand);
    assert!(info.idles_out);
    let pid = info.pid;
    // Nothing running, nobody connected: it leaves by itself.
    wait_for_exit(&env, pid);
    let logs = env.run(&["serve", "logs"]);
    assert!(logs.stdout.contains("stopping: idle"), "{logs:#?}");
}

fn an_explicit_start_never_idles_out() {
    let env = Env::new();
    let started = env.run_with(
        &["serve", "start", "--json"],
        &[("PONDLET_SERVE_IDLE_MS", "800")],
    );
    assert_eq!(started.code, 0, "{started:#?}");
    let pid = started.json()["info"]["pid"].as_u64().unwrap() as u32;
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(env.daemon_pid(), Some(pid), "an explicit start idled out");
    env.stop_daemon();

    // An on-demand daemon that `serve start` finds is kept from then on. A
    // subscription holds it up while `serve start` is being started.
    let board = env.run_with(&["board", "show"], &[("PONDLET_SERVE_IDLE_MS", "5000")]);
    assert_eq!(board.code, 0, "{board:#?}");
    let holding = Client::connect(&env.endpoint(), None)
        .expect("the on-demand daemon is still up")
        .subscribe(&["agents"])
        .unwrap();
    let kept = env.json(&["serve", "start"]);
    drop(holding);
    assert_eq!(kept["status"], "already-running");
    assert_eq!(kept["info"]["idles_out"], false);
    let pid = kept["info"]["pid"].as_u64().unwrap() as u32;
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(env.daemon_pid(), Some(pid), "a kept daemon idled out");
    env.stop_daemon();
}

fn a_stuck_stop_ends_the_process_tree() {
    let env = Env::new();
    env.write_team(&format!(
        "[[agent]]\nname = \"solo\"\nrun = {}\n",
        toml_argv(&stub_argv("plain"))
    ));
    // A daemon that answers `stop` and then does not stop (a test hook).
    let started = env.run_with(
        &["serve", "start", "--json"],
        &[("PONDLET_SERVE_TEST_IGNORE_STOP", "1")],
    );
    assert_eq!(started.code, 0, "{started:#?}");
    let daemon = started.json()["info"]["pid"].as_u64().unwrap() as u32;
    let up = env.json(&["up"]);
    let solo = agent(&up["workspace"], "solo")["pid"].as_u64().unwrap() as u32;

    let stop = env.run(&["serve", "stop", "--timeout", "3", "--json"]);
    assert_eq!(stop.code, 0, "{stop:#?}");
    let stop = stop.json();
    assert_eq!(stop["forced"], true, "{stop:#}");
    assert_gone(daemon);
    assert_gone(solo);
    assert!(!env.config.join("serve.json").exists());
    // Right after: no daemon, said as such (3), never an error. The left
    // value and the output are printed if not.
    let status = env.run(&["serve", "status"]);
    assert_eq!(status.code, 3, "{status:#?}");
}

/// A daemon ended by force (`serve stop`'s fallback, Task Manager, a crash)
/// is no daemon from the moment it reads as gone: its endpoint must not take
/// a connection that then closes in the hello. On Windows a process's exit
/// code is set when it is killed, but its handles - the pipe it serves - are
/// closed only afterwards, which on a busy machine takes a while; `serve
/// status` right after a forced stop failed (exit 1, "the daemon closed the
/// connection during the hello") instead of saying "stopped" (exit 3).
fn a_killed_daemon_is_no_daemon_at_once() {
    #[cfg(windows)]
    for round in 0..5 {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_TERMINATE, TerminateProcess,
        };
        let env = Env::new();
        let started = env.run(&["serve", "start", "--json"]);
        assert_eq!(started.code, 0, "{started:#?}");
        let pid = started.json()["info"]["pid"].as_u64().unwrap() as u32;
        let endpoint = env.endpoint();
        let kill = || {
            // SAFETY: plain calls on a pid this test started; the handle is
            // closed.
            unsafe {
                let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
                assert!(!handle.is_null(), "the daemon {pid} is not there");
                TerminateProcess(handle, 1);
                CloseHandle(handle);
            }
        };
        if round % 2 == 0 {
            // Gone as `is_alive` says it (what `serve stop` and the tests
            // wait on): the endpoint is gone too.
            kill();
            while pondlet_term::tree::is_alive(pid) {
                std::hint::spin_loop();
            }
            let connected = pondlet::endpoint::connect(&endpoint);
            assert!(
                matches!(&connected, Err(error) if pondlet::endpoint::is_not_running(error)),
                "round {round}: the endpoint of a daemon read as gone still took a connection: {:?}",
                connected.as_ref().err()
            );
        } else {
            // Asked while it is still ending: no daemon (or, had it answered
            // in time, the daemon) - never an error.
            kill();
            let connected = Client::connect(&endpoint, None);
            assert!(
                !matches!(connected, Err(pondlet::client::ClientError::Io(_))),
                "round {round}: an ending daemon read as an error: {:?}",
                connected.err()
            );
        }
        assert_gone(pid);
        let _ = std::fs::remove_file(env.config.join("serve.json"));
        let status = env.run(&["serve", "status"]);
        assert_eq!(status.code, 3, "round {round}: {status:#?}");
    }
}
