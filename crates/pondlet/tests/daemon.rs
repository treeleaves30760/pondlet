//! The daemon's races and limits found by review (2026-12-05), each through
//! the real daemon with stub agents and the stub brain: two starts of one
//! agent, a start racing `down`, a client's terminal size, an `idle` printed
//! the instant an agent starts, what an agent's subscription and log
//! following see, the copy rule of `agent add --like`, a credential that
//! stopped being valid, a daemon that is going, a panicking request,
//! escaping `serve logs`, hooks arriving out of order, stale files removed
//! only under the lock, and a brain whose process tree is missing.
//!
//! No real agent CLI and no real brain is started: stub agents are this
//! executable re-run as `stub rec`, the brain as `brain <dir>`.

#[path = "support/brain.rs"]
mod brain;
mod support;

use std::path::Path;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use pondlet::client::{Client, ClientError};
use pondlet::protocol::{AgentView, ClientFrame, Request, RunView, ServerFrame, WorkspaceView};
use pondlet_core::AgentState;
use serde_json::Value;
use support::{
    Env, Frames, QUICK, SLOW, assert_gone, ctl, path_str, received, stub_argv, toml_argv,
};

fn main() {
    support::stub::maybe_run();
    brain::maybe_run();
    support::run_tests(&[
        (
            "two_starts_at_once_leave_one_process",
            two_starts_at_once_leave_one_process,
        ),
        (
            "a_down_racing_a_start_leaves_nothing_running",
            a_down_racing_a_start_leaves_nothing_running,
        ),
        ("a_client_size_is_clamped", a_client_size_is_clamped),
        (
            "an_idle_said_at_once_is_never_wiped",
            an_idle_said_at_once_is_never_wiped,
        ),
        (
            "an_agent_sees_its_own_workspace_and_never_the_log",
            an_agent_sees_its_own_workspace_and_never_the_log,
        ),
        (
            "copying_an_agent_obeys_the_copy_rule",
            copying_an_agent_obeys_the_copy_rule,
        ),
        (
            "a_credential_no_longer_valid_closes_its_connection",
            a_credential_no_longer_valid_closes_its_connection,
        ),
        (
            "a_going_daemon_refuses_and_the_client_starts_afresh",
            a_going_daemon_refuses_and_the_client_starts_afresh,
        ),
        (
            "a_protocol_refusal_names_each_side_s_version",
            a_protocol_refusal_names_each_side_s_version,
        ),
        (
            "a_panicking_request_is_let_go_and_uncounted",
            a_panicking_request_is_let_go_and_uncounted,
        ),
        (
            "serve_logs_escapes_what_it_prints",
            serve_logs_escapes_what_it_prints,
        ),
        (
            "hooks_are_ordered_by_when_they_started",
            hooks_are_ordered_by_when_they_started,
        ),
        (
            "stale_files_go_only_when_no_daemon_holds_the_lock",
            stale_files_go_only_when_no_daemon_holds_the_lock,
        ),
        (
            "a_brain_that_leaves_its_stdout_held_still_decides",
            a_brain_that_leaves_its_stdout_held_still_decides,
        ),
        (
            "a_brain_with_no_tree_is_still_ended_on_its_timeout",
            a_brain_with_no_tree_is_still_ended_on_its_timeout,
        ),
    ]);
}

// ------------------------------------------------------------------ helpers

fn rec(options: &[&str]) -> String {
    let mut argv = stub_argv("rec");
    argv.extend(options.iter().map(|option| (*option).to_owned()));
    toml_argv(&argv)
}

fn user(env: &Env) -> Client {
    Client::connect(&env.endpoint(), None).unwrap()
}

fn dir(env: &Env) -> Option<String> {
    Some(path_str(&env.ws))
}

fn status_of(client: &mut Client, dir: Option<String>) -> WorkspaceView {
    client
        .call(&Request::Status {
            dir,
            agent: None,
            seen: false,
        })
        .unwrap()
}

fn view(env: &Env, client: &mut Client, name: &str) -> AgentView {
    status_of(client, dir(env))
        .agents
        .into_iter()
        .find(|agent| agent.name == name)
        .unwrap_or_else(|| panic!("no agent {name}"))
}

#[track_caller]
fn await_view(
    env: &Env,
    client: &mut Client,
    name: &str,
    what: &str,
    check: impl Fn(&AgentView) -> bool,
) -> AgentView {
    let deadline = Instant::now() + SLOW;
    loop {
        let agent = view(env, client, name);
        if check(&agent) {
            return agent;
        }
        assert!(
            Instant::now() < deadline,
            "{name}: timed out waiting for {what}; last: {agent:#?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until a stub agent says it is idle.
#[track_caller]
fn await_idle(env: &Env, client: &mut Client, name: &str) -> AgentView {
    await_view(env, client, name, "running and idle", |agent| {
        agent.running && agent.state == AgentState::Idle
    })
}

/// Every pid that ran as `name` (the stub writes its own at start).
fn pids(env: &Env, name: &str) -> Vec<u32> {
    std::fs::read_to_string(env.ws.join(format!("{name}.pids")))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

fn alive(pids: &[u32]) -> Vec<u32> {
    pids.iter()
        .copied()
        .filter(|pid| pondlet_term::tree::is_alive(*pid))
        .collect()
}

fn daemon_error(result: Result<Value, ClientError>) -> pondlet::protocol::ErrorBody {
    match result {
        Err(ClientError::Daemon(body)) => body,
        other => panic!("expected the daemon's error, got {other:?}"),
    }
}

fn kill(pid: u32) {
    if let Ok(tree) = pondlet_term::tree::ProcessTree::adopt(pid) {
        let _ = tree.kill();
    }
}

#[track_caller]
fn teardown(env: &Env) {
    let down = env.run(&["down", "--json"]);
    assert_eq!(down.code, 0, "{down:#?}");
    env.stop_daemon();
}

#[track_caller]
fn await_log(env: &Env, needle: &str) -> String {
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
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn one_agent_team(options: &[&str], extra: &str) -> String {
    format!("[[agent]]\nname = \"a\"\nrun = {}\n{extra}\n", rec(options))
}

// ---------------------------------------------------------------- the races

/// Finding 1: two `agent start`s of one stopped agent at once. Exactly one
/// wins, the other is told `exists`, and exactly one process runs as the
/// agent - the one the daemon lists. (Before the fix both started a
/// process; the first was in no list, and nothing could ever stop it.)
fn two_starts_at_once_leave_one_process() {
    let env = Env::new();
    env.write_team(&one_agent_team(&[], "brief = false"));
    env.json(&["up"]);
    let mut client = user(&env);
    await_idle(&env, &mut client, "a");
    client
        .call::<Value>(&Request::AgentStop {
            dir: dir(&env),
            name: "a".to_owned(),
        })
        .unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let starts: Vec<_> = (0..2)
        .map(|_| {
            let endpoint = env.endpoint();
            let dir = dir(&env);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let mut client = Client::connect(&endpoint, None).unwrap();
                barrier.wait();
                client.call::<Value>(&Request::AgentStart {
                    dir,
                    name: "a".to_owned(),
                })
            })
        })
        .collect();
    let results: Vec<_> = starts
        .into_iter()
        .map(|start| start.join().unwrap())
        .collect();
    let won = results.iter().filter(|result| result.is_ok()).count();
    assert_eq!(won, 1, "{results:#?}");
    let lost = results.into_iter().find(Result::is_err).unwrap();
    assert_eq!(daemon_error(lost).code, "exists");

    let listed = await_idle(&env, &mut client, "a");
    let pid = listed.pid.unwrap();
    let deadline = Instant::now() + SLOW;
    while !pids(&env, "a").contains(&pid) {
        assert!(Instant::now() < deadline, "{pid} never wrote its pid");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Time for a second process, had one been started, to say so.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        alive(&pids(&env, "a")),
        vec![pid],
        "every process that ran as a: {:?}",
        pids(&env, "a")
    );
    drop(client);
    teardown(&env);
}

/// Finding 1: a `down` racing an `agent start`. Whichever goes first,
/// after both the agent is not running and no process of it is alive.
fn a_down_racing_a_start_leaves_nothing_running() {
    let env = Env::new();
    env.write_team(&one_agent_team(&[], "brief = false"));
    env.json(&["up"]);
    let mut client = user(&env);
    await_idle(&env, &mut client, "a");
    client
        .call::<Value>(&Request::AgentStop {
            dir: dir(&env),
            name: "a".to_owned(),
        })
        .unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let start = {
        let endpoint = env.endpoint();
        let dir = dir(&env);
        let barrier = Arc::clone(&barrier);
        std::thread::spawn(move || {
            let mut client = Client::connect(&endpoint, None).unwrap();
            barrier.wait();
            client.call::<Value>(&Request::AgentStart {
                dir,
                name: "a".to_owned(),
            })
        })
    };
    let mut downer = user(&env);
    barrier.wait();
    std::thread::sleep(Duration::from_millis(30));
    let down = downer.call::<Value>(&Request::Down {
        dir: path_str(&env.ws),
    });
    let started = start.join().unwrap();
    assert!(down.is_ok(), "{down:?}");
    if let Err(error) = &started {
        assert!(
            matches!(error, ClientError::Daemon(body) if body.code == "failed"),
            "{error:?}"
        );
    }
    let a = view(&env, &mut client, "a");
    assert!(
        !a.running,
        "the agent runs after `down` ({started:?}): {a:#?}"
    );
    let deadline = Instant::now() + SLOW;
    while !alive(&pids(&env, "a")).is_empty() {
        assert!(
            Instant::now() < deadline,
            "processes of a alive after `down`: {:?}",
            alive(&pids(&env, "a"))
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    drop((client, downer));
    env.stop_daemon();
}

// -------------------------------------------------------------- the limits

/// Finding 3: `attach` with 60000x60000, and a resize frame with 65535
/// columns, are clamped to the page's limits (1000x500): `peek` works
/// after it and the terminal is the clamped size.
fn a_client_size_is_clamped() {
    let env = Env::new();
    env.write_team(&one_agent_team(&[], "brief = false"));
    env.json(&["up"]);
    let mut client = user(&env);
    await_idle(&env, &mut client, "a");

    let attached = user(&env).attach(dir(&env), "a", 60_000, 60_000).unwrap();
    let size = |env: &Env| {
        let (_stream, reply) = user(env).preview(dir(env), "a").unwrap();
        (
            reply.data["cols"].as_u64().unwrap(),
            reply.data["rows"].as_u64().unwrap(),
        )
    };
    assert_eq!(size(&env), (1000, 500));
    client
        .call::<Value>(&Request::Peek {
            dir: dir(&env),
            agent: "a".to_owned(),
            lines: None,
        })
        .unwrap();

    attached
        .send(&ClientFrame::Resize {
            cols: 65_535,
            rows: 3,
        })
        .unwrap();
    let deadline = Instant::now() + QUICK;
    while size(&env) != (1000, 3) {
        assert!(Instant::now() < deadline, "never 1000x3: {:?}", size(&env));
        std::thread::sleep(Duration::from_millis(50));
    }
    client
        .call::<Value>(&Request::Peek {
            dir: dir(&env),
            agent: "a".to_owned(),
            lines: None,
        })
        .unwrap();
    let _ = attached.send(&ClientFrame::Detach);
    drop((attached, client));
    teardown(&env);
}

/// Finding 9: an agent that prints its OSC 7501 `idle` the instant it
/// starts, started again and again, gets its briefing typed every time.
/// (Before the fix an `idle` that landed between the terminal being mapped
/// and the old state being cleared was wiped, and the briefing waited for
/// ever.)
fn an_idle_said_at_once_is_never_wiped() {
    let env = Env::new();
    env.write_team(&one_agent_team(
        &[],
        "role_text = \"ROLE-MARKER-7Q: test.\"",
    ));
    env.json(&["up"]);
    let mut client = user(&env);
    let briefed = |env: &Env| received(env, "a").matches("ROLE-MARKER-7Q").count();
    for round in 1..=5 {
        if round > 1 {
            for request in [
                Request::AgentStop {
                    dir: dir(&env),
                    name: "a".to_owned(),
                },
                Request::AgentStart {
                    dir: dir(&env),
                    name: "a".to_owned(),
                },
            ] {
                client.call::<Value>(&request).unwrap();
            }
        }
        let deadline = Instant::now() + SLOW;
        while briefed(&env) < round {
            assert!(
                Instant::now() < deadline,
                "start {round}: the briefing was never typed; {:#?}",
                view(&env, &mut client, "a")
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    drop(client);
    teardown(&env);
}

// ------------------------------------------------------------------ scopes

/// Finding 12: an agent's subscription is told of its own workspace's
/// changes only, and following the daemon's log is the user's alone.
fn an_agent_sees_its_own_workspace_and_never_the_log() {
    let env = Env::new();
    let other = env.root.as_path().join("other team");
    std::fs::create_dir_all(&other).unwrap();
    env.write_team(&one_agent_team(&[], "brief = false"));
    std::fs::write(
        other.join("pondlet.toml"),
        format!(
            "[[agent]]\nname = \"b\"\nrun = {}\nbrief = false\n",
            rec(&[])
        ),
    )
    .unwrap();
    env.json(&["up"]);
    let mut client = user(&env);
    client
        .call::<Value>(&Request::Up {
            dir: path_str(&other),
        })
        .unwrap();
    await_idle(&env, &mut client, "a");
    let own = status_of(&mut client, dir(&env)).id;
    let token = env.wait_file("a.token");
    let endpoint = env.endpoint();

    let events = Frames::new(
        Client::connect(&endpoint, Some(&token))
            .unwrap()
            .subscribe(&["board"])
            .unwrap(),
    );
    for (folder, text) in [(path_str(&other), "theirs"), (path_str(&env.ws), "ours")] {
        client
            .call::<Value>(&Request::BoardWrite {
                dir: Some(folder),
                mode: pondlet_core::board::BoardMode::Set,
                markdown: text.to_owned(),
            })
            .unwrap();
    }
    let frame = events.next(Instant::now() + QUICK, "a board event", String::new);
    match frame {
        ServerFrame::Event { topic, workspace } => {
            assert_eq!(topic, "board");
            assert_eq!(
                workspace.as_deref(),
                Some(own.as_str()),
                "another team's event"
            );
        }
        other => panic!("{other:?}"),
    }
    drop(events);

    let refused = Client::connect(&endpoint, Some(&token))
        .unwrap()
        .follow_log()
        .err()
        .unwrap();
    assert!(
        matches!(&refused, ClientError::Daemon(body) if body.code == "refused"),
        "{refused:?}"
    );
    // The user still follows it.
    assert!(user(&env).follow_log().is_ok());
    client
        .call::<Value>(&Request::Down {
            dir: path_str(&other),
        })
        .unwrap();
    drop(client);
    teardown(&env);
}

/// Finding 11: `agent add --like` by an agent copies only an agent below it,
/// and never a channel right the caller lacks; the user copies anyone.
fn copying_an_agent_obeys_the_copy_rule() {
    let env = Env::new();
    let stub = rec(&[]);
    env.write_team(&format!(
        "[workspace]\nroot = \"lead\"\n\n\
         [[agent]]\nname = \"lead\"\nrun = {stub}\ncan_send = [\"secret\"]\n\
         listen = [\"secret\"]\nbrief = false\n\n\
         [[agent]]\nname = \"mid\"\nrun = {stub}\nparent = \"lead\"\nprivileged = true\n\
         can_send = [\"open\"]\nbrief = false\n\n\
         [[agent]]\nname = \"w\"\nrun = {stub}\nparent = \"mid\"\ncan_send = [\"secret\"]\n\
         brief = false\n\n\
         [[agent]]\nname = \"v\"\nrun = {stub}\nparent = \"mid\"\ncan_send = [\"open\"]\n\
         brief = false\n\n\
         [[channel]]\nname = \"secret\"\n\n[[channel]]\nname = \"open\"\n"
    ));
    env.json(&["up"]);
    let mut client = user(&env);
    await_idle(&env, &mut client, "mid");
    let token = env.wait_file("mid.token");
    let mut mid = Client::connect(&env.endpoint(), Some(&token)).unwrap();
    let add = |name: &str, like: &str| Request::AgentAdd {
        dir: None,
        name: name.to_owned(),
        like: Some(like.to_owned()),
        parent: None,
        argv: Vec::new(),
    };

    let above = daemon_error(mid.call(&add("x", "lead")));
    assert_eq!(above.code, "refused", "{above:?}");
    assert!(
        above.message.contains("copy rule") && above.message.contains("not below"),
        "{above:?}"
    );
    let rights = daemon_error(mid.call(&add("y", "w")));
    assert_eq!(rights.code, "refused", "{rights:?}");
    assert!(
        rights.message.contains("copy rule") && rights.message.contains("can_send #secret"),
        "{rights:?}"
    );
    mid.call::<Value>(&add("z", "v")).unwrap();
    client
        .call::<Value>(&Request::AgentAdd {
            dir: dir(&env),
            name: "u".to_owned(),
            like: Some("lead".to_owned()),
            parent: None,
            argv: Vec::new(),
        })
        .unwrap();
    let listed = status_of(&mut client, dir(&env));
    let names: Vec<&str> = listed
        .agents
        .iter()
        .map(|agent| agent.name.as_str())
        .collect();
    assert!(names.contains(&"z") && names.contains(&"u"), "{names:?}");
    assert!(!names.contains(&"x") && !names.contains(&"y"), "{names:?}");
    await_log(&env, "by the copy rule");
    drop((mid, client));
    teardown(&env);
}

/// Finding 13: a connection that said hello with an agent's credential is
/// closed at its next request once the agent has stopped.
fn a_credential_no_longer_valid_closes_its_connection() {
    let env = Env::new();
    env.write_team(&one_agent_team(&[], "brief = false"));
    env.json(&["up"]);
    let mut client = user(&env);
    await_idle(&env, &mut client, "a");
    let token = env.wait_file("a.token");
    let mut agent = Client::connect(&env.endpoint(), Some(&token)).unwrap();
    let own = Request::Status {
        dir: None,
        agent: None,
        seen: false,
    };
    agent.call::<Value>(&own).unwrap();
    client
        .call::<Value>(&Request::AgentStop {
            dir: dir(&env),
            name: "a".to_owned(),
        })
        .unwrap();
    let error = daemon_error(agent.call(&own));
    assert_eq!(error.code, "unknown-credential", "{error:?}");
    assert!(
        matches!(agent.request(&Request::Ping), Err(ClientError::Io(_))),
        "the connection stays open"
    );
    drop((agent, client));
    teardown(&env);
}

// ------------------------------------------------------- the daemon's life

/// Finding 7: once a daemon has begun to stop it refuses a request on a
/// connection it already had (`going`), and a new command waits for it to
/// be gone and then starts a new daemon, once.
fn a_going_daemon_refuses_and_the_client_starts_afresh() {
    let env = Env::new();
    let started = env.run_with(
        &["serve", "start", "--json"],
        &[("PONDLET_SERVE_TEST_HOLD_STOP", "1")],
    );
    assert_eq!(started.code, 0, "{started:#?}");
    let old = started.json()["info"]["pid"].as_u64().unwrap() as u32;
    let mut earlier = user(&env);
    user(&env).request(&Request::Stop).unwrap();
    await_log(&env, "stopping held (test hook)");
    let refused = daemon_error(earlier.call(&Request::Up {
        dir: path_str(&env.ws),
    }));
    assert_eq!(refused.code, "going", "{refused:?}");

    let mut command = env.command(&["ls", "--all", "--json"]);
    command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = command.spawn().unwrap();
    // It was told the daemon is going, and waits for it.
    await_log(&env, "refused a connection: the daemon is stopping");
    kill(old);
    assert_gone(old);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let new = env.daemon_pid().expect("a new daemon");
    assert_ne!(new, old);
    drop(earlier);
    env.stop_daemon();
}

/// *(wp22a)* A client speaking another protocol is refused with each
/// version where it belongs: the daemon's as the daemon's, the client's as
/// the client's. It said "the daemon speaks 1 and this pondlet speaks 1".
fn a_protocol_refusal_names_each_side_s_version() {
    let env = Env::new();
    let started = env.run(&["serve", "start", "--json"]);
    assert_eq!(started.code, 0, "{started:#?}");
    let ours = pondlet::protocol::PROTOCOL;
    let theirs = ours + 1;
    let conn = pondlet::endpoint::connect(&env.endpoint()).unwrap();
    pondlet::client::write_frame(
        &conn,
        &ClientFrame::Hello {
            protocol: theirs,
            client: "pondlet/99.0.0".into(),
            token: None,
        },
    )
    .unwrap();
    let mut reader = std::io::BufReader::new(conn.clone());
    let frame: Option<ServerFrame> = pondlet::client::read_frame(&mut reader).unwrap();
    let Some(ServerFrame::Refused { error }) = frame else {
        panic!("not refused: {frame:?}");
    };
    assert_eq!(error.code, "protocol", "{error:?}");
    assert_eq!(
        error.message,
        format!("the daemon speaks protocol {ours} and this pondlet speaks {theirs}"),
        "{error:?}"
    );
    drop(reader);
    drop(conn);
    env.stop_daemon();
}

/// Finding 10: a request whose thread panics loses its connection, the
/// panic is logged once with the request, and the daemon still idles out
/// (the connection was uncounted).
fn a_panicking_request_is_let_go_and_uncounted() {
    let env = Env::new();
    let first = env.run_with(
        &["ls", "--all", "--json"],
        &[
            ("PONDLET_SERVE_IDLE_MS", "3000"),
            ("PONDLET_SERVE_TEST_PANIC_ON", "board-show"),
        ],
    );
    assert_eq!(first.code, 0, "{first:#?}");
    let pid = env.daemon_pid().unwrap();
    let mut client = user(&env);
    let lost = client.request(&Request::BoardShow { dir: dir(&env) });
    assert!(matches!(lost, Err(ClientError::Io(_))), "{lost:?}");
    drop(client);
    user(&env).call::<Value>(&Request::Ping).unwrap();
    assert_gone(pid);
    let log = await_log(&env, "serving `board-show`: made to panic (test hook)");
    assert_eq!(log.matches("made to panic (test hook)").count(), 1, "{log}");
}

/// Finding 14: `serve logs` prints a line with an escape sequence in it (a
/// mod's last stderr line can be one) escaped; `--json` carries it intact.
fn serve_logs_escapes_what_it_prints() {
    let env = Env::new();
    std::fs::write(
        env.config.join("serve.log"),
        "2026-12-05T00:00:00.000Z [1] mod 'x': \u{1b}]0;owned\u{7}\u{1b}[31mred\n",
    )
    .unwrap();
    let shown = env.run(&["serve", "logs", "-n", "5"]);
    assert_eq!(shown.code, 0, "{shown:#?}");
    assert!(!shown.stdout.contains('\u{1b}'), "{shown:#?}");
    assert!(shown.stdout.contains("\\x1b]0;owned"), "{shown:#?}");
    let json = env.json(&["serve", "logs", "-n", "5"]);
    assert!(
        json["lines"][0].as_str().unwrap().contains('\u{1b}'),
        "{json:#}"
    );
}

/// Finding 8: a hook event that started before one already applied (a
/// `Notification` overtaken by the turn's `Stop`) is heard but does not
/// change the state; one that started later does.
fn hooks_are_ordered_by_when_they_started() {
    let env = Env::new();
    env.write_team(&one_agent_team(&[], "brief = false"));
    env.json(&["up"]);
    let mut client = user(&env);
    await_idle(&env, &mut client, "a");
    let token = env.wait_file("a.token");
    let mut agent = Client::connect(&env.endpoint(), Some(&token)).unwrap();
    let hook = |event: &str, state: AgentState, ends_turn: bool, started_ms: u64| Request::Hook {
        tool: "claude".to_owned(),
        event: event.to_owned(),
        state,
        message: (state == AgentState::Blocked).then(|| "allow Bash?".to_owned()),
        final_message: None,
        ends_turn,
        turn: None,
        started_ms: Some(started_ms),
    };
    let now = pondlet_core::now_ms();
    let after_stop: pondlet::protocol::HookData = agent
        .call(&hook("Stop", AgentState::Done, true, now))
        .unwrap();
    assert_eq!(after_stop.state, AgentState::Done);
    let late: pondlet::protocol::HookData = agent
        .call(&hook(
            "Notification",
            AgentState::Blocked,
            false,
            now - 1500,
        ))
        .unwrap();
    assert_eq!(late.state, AgentState::Done, "an older hook was applied");
    let a = view(&env, &mut client, "a");
    assert_eq!(
        (a.state, a.source),
        (AgentState::Done, pondlet_core::Source::Hook)
    );
    let fresh: pondlet::protocol::HookData = agent
        .call(&hook(
            "Notification",
            AgentState::Blocked,
            false,
            pondlet_core::now_ms(),
        ))
        .unwrap();
    assert_eq!(fresh.state, AgentState::Blocked);
    await_log(&env, "started before one already applied");
    drop((agent, client));
    teardown(&env);
}

/// Finding 5: `serve status` and `serve stop` remove a state file nobody
/// answers for only when no daemon holds the lock - a daemon that is
/// starting holds it before it writes either file.
fn stale_files_go_only_when_no_daemon_holds_the_lock() {
    let env = Env::new();
    let state = pondlet::files::ServeState {
        pid: 4_000_000,
        endpoint: "nowhere".to_owned(),
        version: "0".to_owned(),
        log: String::new(),
        started_at_ms: 1,
        on_demand: true,
    };
    let file = env.config.join("serve.json");
    std::fs::write(&file, serde_json::to_vec(&state).unwrap()).unwrap();
    // A daemon starting: it holds the lock, and does not answer yet.
    let held = pondlet_core::file_lock::FileLock::acquire(&pondlet::files::lock_file(&env.config))
        .unwrap();
    let status = env.run(&["serve", "status", "--json"]);
    assert_eq!(status.code, 3, "{status:#?}");
    assert_eq!(status.json()["status"], "starting");
    assert!(file.exists(), "removed under a live lock");
    let stop = env.json(&["serve", "stop"]);
    assert_eq!(stop["cleaned_stale_state"], false, "{stop:#}");
    assert!(file.exists(), "removed under a live lock");

    drop(held);
    let status = env.run(&["serve", "status", "--json"]);
    assert_eq!(status.code, 4, "{status:#?}");
    assert_eq!(status.json()["cleaned"], true);
    assert!(!file.exists());
}

// ---------------------------------------------------------------- the brain

/// A conductor team: `lead` with the stub brain, `dev` listening on
/// #tasks; the workflow `build` (#tasks → #done).
fn brain_team(brains: &Path, timeout: &str) -> String {
    format!(
        "[workspace]\nroot = \"lead\"\n\n\
         [[agent]]\nname = \"lead\"\nconductor = {{ brain = {}, timeout = \"{timeout}\" }}\n\
         can_send = [\"done\"]\n\n\
         [[agent]]\nname = \"dev\"\nrun = {}\nlisten = [\"tasks\"]\nbrief = false\n\n\
         [[channel]]\nname = \"tasks\"\n\n[[channel]]\nname = \"done\"\n\n\
         [[workflow]]\nname = \"build\"\nenter = \"#tasks\"\nfinish = \"#done\"\n",
        toml_argv(&brain::argv(brains)),
        rec(&[]),
    )
}

fn run_view(env: &Env, client: &mut Client) -> RunView {
    client
        .call(&Request::RunStatus {
            dir: dir(env),
            run: None,
        })
        .unwrap()
}

#[track_caller]
fn await_file(path: &Path) -> String {
    let deadline = Instant::now() + SLOW;
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Ups a brain team with the brain's process tree made to fail, starts a
/// run and has `dev` report, which asks the brain.
fn brain_run(env: &Env, brains: &Path, timeout: &str) -> Client {
    env.write_team(&brain_team(brains, timeout));
    let up = env.run_with(&["up", "--json"], &[("PONDLET_TEST_BRAIN_NO_TREE", "1")]);
    assert_eq!(up.code, 0, "{up:#?}");
    let mut client = user(env);
    await_idle(env, &mut client, "dev");
    ctl(env, "dev", "hold");
    env.json(&["run", "build", "anything"]);
    let deadline = Instant::now() + SLOW;
    while !received(env, "dev").contains("anything") {
        assert!(Instant::now() < deadline, "dev never got the task");
        std::thread::sleep(Duration::from_millis(50));
    }
    ctl(env, "dev", "report done with anything");
    client
}

/// Finding 4: a brain whose tree is missing and that leaves a process
/// holding its stdout open: its reply is still read and acted on once it
/// has exited, long before that process lets go.
fn a_brain_that_leaves_its_stdout_held_still_decides() {
    let env = Env::new();
    let brains = env.root.as_path().join("brain");
    std::fs::create_dir_all(&brains).unwrap();
    std::fs::write(
        brains.join("brain.script"),
        "reply-leave-holder {\"actions\":[{\"finish\":{\"summary\":\"all done\"}}],\"why\":\"done\"}\n",
    )
    .unwrap();
    let mut client = brain_run(&env, &brains, "2m");
    let holder: u32 = await_file(&brain::path(&brains, 1, "holder"))
        .trim()
        .parse()
        .unwrap();
    let deadline = Instant::now() + SLOW;
    loop {
        let run = run_view(&env, &mut client);
        if run.state == "finished" {
            break;
        }
        assert!(
            !brain::path(&brains, 1, "holder-done").exists(),
            "the decision waited for the process holding the brain's stdout: {run:#?}"
        );
        assert!(Instant::now() < deadline, "never finished: {run:#?}");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!brain::path(&brains, 1, "holder-done").exists());
    await_log(&env, "could not be put in a job of its own: made to fail");
    await_log(&env, "its output is still held open");
    kill(holder);
    drop(client);
    teardown(&env);
}

/// Finding 4: a brain whose tree is missing and that never answers is
/// still ended at its timeout (its own process, directly), twice, and the
/// run is blocked - not left consulting for ever.
fn a_brain_with_no_tree_is_still_ended_on_its_timeout() {
    let env = Env::new();
    let brains = env.root.as_path().join("brain");
    std::fs::create_dir_all(&brains).unwrap();
    std::fs::write(brains.join("brain.script"), "hang\n").unwrap();
    let mut client = brain_run(&env, &brains, "3s");
    let first: u32 = await_file(&brain::path(&brains, 1, "pid"))
        .trim()
        .parse()
        .unwrap();
    let deadline = Instant::now() + SLOW;
    let blocked = loop {
        let run = run_view(&env, &mut client);
        if run.state == "blocked" {
            break run;
        }
        assert!(Instant::now() < deadline, "never blocked: {run:#?}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(!blocked.consulting, "{blocked:#?}");
    let second: u32 = await_file(&brain::path(&brains, 2, "pid"))
        .trim()
        .parse()
        .unwrap();
    assert_gone(first);
    assert_gone(second);
    drop(client);
    teardown(&env);
}
