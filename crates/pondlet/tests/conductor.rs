//! Step 5, the built-in top agent (design 6.3, way 2), through the real
//! daemon, recording stub agents and a stub brain: what the brain actually
//! received on stdin, and what the team's agents then received as typed
//! bytes. Also the small fixes found operating step 4 by hand: local times,
//! what posting on a channel says, and an agent that ends right away.
//!
//! The stub brain is this test executable re-run as `brain <dir>`
//! (`support/brain.rs`); stub agents are `stub rec` (`support/stub.rs`).
//! No real agent CLI and no real brain CLI is ever started.

#[path = "support/brain.rs"]
mod brain;
mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::protocol::{AgentView, Request, RunView, ServerFrame, WorkspaceView};
use serde_json::Value;
use support::{
    Env, Frames, SLOW, assert_gone, await_log_line, ctl, held_before_job, path_str, received,
    stub_argv, toml_argv,
};

fn main() {
    support::stub::maybe_run();
    brain::maybe_run();
    if std::env::args().nth(1).as_deref() == Some("crash") {
        // An agent that dies at start, saying why on its screen.
        println!("FATAL: no config at ./agent.toml");
        std::process::exit(3);
    }
    support::run_tests(&[
        (
            "a_report_no_wire_routes_asks_the_brain",
            a_report_no_wire_routes_asks_the_brain,
        ),
        (
            "a_report_after_the_enter_is_not_waiting_mail",
            a_report_after_the_enter_is_not_waiting_mail,
        ),
        (
            "ask_human_waits_and_the_users_send_resumes",
            ask_human_waits_and_the_users_send_resumes,
        ),
        (
            "the_user_answers_the_conductor_directly",
            the_user_answers_the_conductor_directly,
        ),
        (
            "an_unusable_reply_is_asked_again_then_blocks",
            an_unusable_reply_is_asked_again_then_blocks,
        ),
        (
            "a_brain_that_fails_or_hangs_is_ended",
            a_brain_that_fails_or_hangs_is_ended,
        ),
        (
            "a_failed_brain_is_one_line_and_its_stderr_a_file",
            a_failed_brain_is_one_line_and_its_stderr_a_file,
        ),
        (
            "refusals_a_stall_asked_once_and_the_loop_guard",
            refusals_a_stall_asked_once_and_the_loop_guard,
        ),
        (
            "the_conductor_has_no_terminal_and_a_restart_ends_its_brain",
            the_conductor_has_no_terminal_and_a_restart_ends_its_brain,
        ),
        (
            "a_stopping_daemon_asks_its_brain_nothing_more",
            a_stopping_daemon_asks_its_brain_nothing_more,
        ),
        (
            "a_brain_started_as_the_daemon_stops_goes_with_it",
            a_brain_started_as_the_daemon_stops_goes_with_it,
        ),
        (
            "local_times_channel_posts_and_an_agent_that_ends_at_once",
            local_times_channel_posts_and_an_agent_that_ends_at_once,
        ),
        ("a_briefing_wakes_no_brain", a_briefing_wakes_no_brain),
    ]);
}

// ------------------------------------------------------------------ helpers

fn rec(options: &[&str]) -> String {
    let mut argv = stub_argv("rec");
    argv.extend(options.iter().map(|option| (*option).to_owned()));
    toml_argv(&argv)
}

/// A conductor team: `lead` (the conductor, with the stub brain), `dev`
/// listening on #tasks, `reviewer`; workflows `build` (#tasks → #done) and
/// `orphan` (enters at #nobody, which nobody listens to). The workers have
/// roles (the brain's roster shows them) and `brief = false`: these tests
/// count every delivery, and briefings are tested on their own
/// (`a_briefing_wakes_no_brain`, and in `topology.rs`).
fn team(brain_dir: &Path, conductor_extra: &str) -> String {
    team_with(brain_dir, conductor_extra, &[])
}

/// [`team`], with `dev`'s stub given `dev_options`.
fn team_with(brain_dir: &Path, conductor_extra: &str, dev_options: &[&str]) -> String {
    let brain = toml_argv(&brain::argv(brain_dir));
    format!(
        "[workspace]\nroot = \"lead\"\n\n\
         [[agent]]\nname = \"lead\"\nconductor = {{ brain = {brain}{conductor_extra} }}\n\
         can_send = [\"done\"]\nrole_text = \"Lead the build: assign, review, finish.\"\n\n\
         [[agent]]\nname = \"dev\"\nrun = {}\nlisten = [\"tasks\"]\n\
         role_text = \"Writes the code.\\nMore lines.\"\nbrief = false\n\n\
         [[agent]]\nname = \"reviewer\"\nrun = {}\nrole_text = \"Reviews changes.\"\n\
         brief = false\n\n\
         [[channel]]\nname = \"tasks\"\n\n[[channel]]\nname = \"done\"\n\n\
         [[channel]]\nname = \"nobody\"\n\n\
         [[workflow]]\nname = \"build\"\nenter = \"#tasks\"\nfinish = \"#done\"\n\
         max_rounds = 12\ntimeout = \"30m\"\n\n\
         [[workflow]]\nname = \"orphan\"\nenter = \"#nobody\"\nfinish = \"#done\"\n",
        rec(dev_options),
        rec(&[]),
    )
}

fn brain_dir(env: &Env) -> PathBuf {
    let dir = env.root.as_path().join("brain");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn script(dir: &Path, lines: &[&str]) {
    std::fs::write(dir.join("brain.script"), format!("{}\n", lines.join("\n"))).unwrap();
}

fn user(env: &Env) -> Client {
    Client::connect(&env.endpoint(), None).unwrap()
}

fn dir(env: &Env) -> Option<String> {
    Some(path_str(&env.ws))
}

fn status(env: &Env, client: &mut Client) -> WorkspaceView {
    client
        .call(&Request::Status {
            dir: dir(env),
            agent: None,
            seen: false,
        })
        .unwrap()
}

fn view(env: &Env, client: &mut Client, name: &str) -> AgentView {
    status(env, client)
        .agents
        .into_iter()
        .find(|agent| agent.name == name)
        .unwrap_or_else(|| panic!("no agent {name}"))
}

#[track_caller]
fn await_agent(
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

fn run_view(env: &Env, client: &mut Client) -> RunView {
    client
        .call(&Request::RunStatus {
            dir: dir(env),
            run: None,
        })
        .unwrap()
}

#[track_caller]
fn await_run(
    env: &Env,
    client: &mut Client,
    what: &str,
    check: impl Fn(&RunView) -> bool,
) -> RunView {
    let deadline = Instant::now() + SLOW;
    loop {
        let run = run_view(env, client);
        if check(&run) {
            return run;
        }
        assert!(Instant::now() < deadline, "never {what}: {run:#?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until `name` has received `needle` *and the Enter after it*: an
/// agent CLI acts on a message when it is submitted, not while it is being
/// pasted. (Waiting for the pasted text alone let a test make the agent
/// report before the daemon had pressed Enter - with the message, rightly,
/// still counted as waiting in its inbox.)
#[track_caller]
fn await_received(env: &Env, name: &str, needle: &str) -> String {
    let deadline = Instant::now() + SLOW;
    loop {
        let text = received(env, name);
        if text
            .find(needle)
            .is_some_and(|at| text[at + needle.len()..].contains('\r'))
        {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{name} never received {needle:?} and the Enter after it; got {text:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[track_caller]
fn await_file(path: &Path) -> String {
    let deadline = Instant::now() + SLOW;
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            return text;
        }
        if Instant::now() >= deadline {
            panic!(
                "{} never appeared; what there is:\n{}",
                path.display(),
                what_there_is(path)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// For a wait that failed: the files beside `path` (and what each `.done`
/// says), and the tail of the daemon's log (the brain folder and the config
/// folder are both in the test's temporary folder).
fn what_there_is(path: &Path) -> String {
    let mut out = String::new();
    if let Some(dir) = path.parent() {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        for name in names {
            let done = if name.ends_with(".done") {
                std::fs::read_to_string(dir.join(&name)).unwrap_or_default()
            } else {
                String::new()
            };
            out.push_str(&format!("  {name} {done}\n"));
        }
        let log = dir
            .parent()
            .map(|temp| temp.join("config").join("serve.log"))
            .and_then(|log| std::fs::read_to_string(log).ok())
            .unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        out.push_str("the daemon's log, last 40 lines:\n");
        for line in &lines[lines.len().saturating_sub(40)..] {
            out.push_str(&format!("  {line}\n"));
        }
    }
    out
}

/// The situation JSON a brain call received (the fenced block of its
/// prompt).
fn situation(prompt: &str) -> Value {
    let start = prompt.find("```json\n").expect("a json block") + 8;
    let end = start + prompt[start..].find("\n```").expect("its end");
    serde_json::from_str(&prompt[start..end]).unwrap()
}

/// Ups the team, waits for the stubs to be idle; returns the daemon's and
/// the agents' pids.
fn up(env: &Env, client_names: &[&str]) -> (u32, Vec<u32>) {
    up_with(env, client_names, &[])
}

/// [`up`], with the daemon it starts given `vars` (test hooks).
fn up_with(env: &Env, client_names: &[&str], vars: &[(&str, &str)]) -> (u32, Vec<u32>) {
    let ran = env.run_with(&["up", "--json"], vars);
    assert_eq!(ran.code, 0, "pondlet up failed: {ran:#?}");
    let up = ran.json();
    assert!(
        up["not_started"].as_array().unwrap().is_empty(),
        "the conductor is not 'not started': {up:#}"
    );
    let pids: Vec<u32> = up["workspace"]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|agent| agent["pid"].as_u64())
        .map(|pid| pid as u32)
        .collect();
    let mut client = user(env);
    for name in client_names {
        await_agent(env, &mut client, name, "idle", |agent| {
            agent.state == pondlet_core::AgentState::Idle
        });
    }
    (env.daemon_pid().unwrap(), pids)
}

#[track_caller]
fn teardown(env: &Env, daemon: u32, pids: &[u32]) {
    let down = env.run(&["down", "--json"]);
    assert_eq!(down.code, 0, "{down:#?}");
    for pid in pids {
        assert_gone(*pid);
    }
    env.stop_daemon();
    assert_gone(daemon);
}

fn run_log(env: &Env) -> Vec<Value> {
    env.json(&["run", "log"])["records"]
        .as_array()
        .unwrap()
        .clone()
}

fn records<'a>(log: &'a [Value], kind: &str) -> Vec<&'a Value> {
    log.iter().filter(|record| record["kind"] == kind).collect()
}

#[track_caller]
fn pid_in(path: &Path) -> u32 {
    await_file(path).trim().parse().unwrap()
}

fn info(client: &mut Client) -> pondlet::protocol::ServeInfo {
    client.call(&Request::Info).unwrap()
}

// ------------------------------------------------------------ the decisions

/// Unrouted report → the brain (its stdin checked field by field) → a
/// `send` typed into the right worker; then the run stalls → the brain
/// again → `finish` (in a Markdown fence, with prose around it). Rounds
/// count deliveries and brain calls; the log replays the prompt exactly.
fn a_report_no_wire_routes_asks_the_brain() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(
        &brains,
        &[
            r#"reply {"actions":[{"send":{"to":"reviewer","message":"review the parser change"}}],"why":"dev is done; review next"}"#,
            r#"reply Here is my decision:\n```json\n{"actions":[{"finish":{"summary":"parser written and reviewed"}}],"why":"all done"}\n```\nThanks."#,
        ],
    );
    env.write_team(&team(&brains, ""));
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    let mut client = user(&env);
    // dev stays in its turn until it reports (no stall before that).
    ctl(&env, "dev", "hold");
    let listed = env.run(&["ls"]);
    assert!(listed.stdout.contains("conductor"), "{listed:#?}");

    env.json(&["run", "build", "write", "the", "parser"]);
    await_received(&env, "dev", "[from #tasks · user]\nwrite the parser");
    ctl(&env, "dev", "report parser written; 12 tests pass");

    // Call 1: what the brain got on stdin.
    let prompt = await_file(&brain::path(&brains, 1, "in"));
    let seen = situation(&prompt);
    assert!(
        prompt.contains("Reply with exactly one JSON object"),
        "{prompt}"
    );
    assert!(
        prompt.contains("Lead the build"),
        "the conductor's role: {prompt}"
    );
    assert_eq!(seen["trigger"]["kind"], "report");
    assert_eq!(seen["trigger"]["from"], "dev");
    assert_eq!(seen["trigger"]["text"], "parser written; 12 tests pass");
    assert_eq!(seen["trigger"]["truncated"], false);
    assert_eq!(seen["workflow"]["name"], "build");
    assert_eq!(seen["workflow"]["enter"], "#tasks");
    assert_eq!(seen["workflow"]["finish"], "#done");
    assert_eq!(seen["workflow"]["task"], "write the parser");
    // One delivery, then this call: two rounds used of twelve.
    assert_eq!(seen["workflow"]["rounds_used"], 2, "{seen:#}");
    assert_eq!(seen["workflow"]["rounds_left"], 10);
    assert!(seen["workflow"]["time_left_s"].as_u64().unwrap() > 1700);
    let roster = seen["roster"].as_array().unwrap();
    assert_eq!(roster.len(), 2, "the conductor is not in its own roster");
    let dev = roster.iter().find(|a| a["name"] == "dev").unwrap();
    assert_eq!(dev["role"], "Writes the code.", "one line of the role");
    assert_eq!(dev["state"], "done");
    assert_eq!(dev["inbox"], 0);
    let log_lines = seen["recent_log"].as_array().unwrap();
    assert!(!log_lines.is_empty() && log_lines.len() <= 20, "{seen:#}");
    let send_to: Vec<&str> = seen["allowed"]["send_to"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(send_to, ["dev", "reviewer"]);
    assert_eq!(seen["allowed"]["send_on"][0], "#done");
    assert_eq!(seen["allowed"]["max_actions"], 3);

    // The decision, as typed bytes in the right worker - and only there.
    await_received(&env, "reviewer", "[from lead]\nreview the parser change");
    assert!(!received(&env, "dev").contains("review the parser change"));

    // The reviewer's turn ends: every agent idle, nothing in flight - a
    // stall; the brain finishes the run.
    let done = await_run(&env, &mut client, "finished", |run| run.state == "finished");
    assert!(
        done.reason
            .as_deref()
            .unwrap_or("")
            .contains("parser written and reviewed"),
        "{done:#?}"
    );
    let second = situation(&await_file(&brain::path(&brains, 2, "in")));
    assert_eq!(second["trigger"]["kind"], "stalled");
    // Deliveries 2 (dev, reviewer) + brain calls 2.
    assert_eq!(done.rounds, 4, "{done:#?}");
    assert_eq!(brain::calls(&brains), 2);

    // The log replays the run: the prompt exactly as the brain got it, and
    // the reply as it gave it.
    let log = run_log(&env);
    let asked = records(&log, "brain-asked");
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0]["prompt"], prompt.as_str());
    let replied = records(&log, "brain-replied");
    assert_eq!(replied[1]["ok"], true);
    assert!(
        replied[1]["reply"]
            .as_str()
            .unwrap()
            .starts_with("Here is my decision:\n```json")
    );
    assert_eq!(records(&log, "conducted").len(), 2);
    let text = env.run(&["run", "log"]);
    for needle in ["brain", "conductor", "finished"] {
        assert!(text.stdout.contains(needle), "{needle}: {}", text.stdout);
    }
    drop(client);
    teardown(&env, daemon, &pids);
}

/// A message whose Enter was pressed is not waiting any more, even before
/// the agent says `working`: an agent that reports after the Enter took a
/// turn after it. Here `dev` never says `working` (`confirm=no`), so the
/// confirmation window (5 s) is still open when it reports; the brain's
/// situation must not count the message in its inbox, and the message is
/// `delivered`, not left to end `unconfirmed`.
fn a_report_after_the_enter_is_not_waiting_mail() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(
        &brains,
        &[r#"reply {"actions":[{"finish":{"summary":"parsed"}}],"why":"done"}"#],
    );
    env.write_team(&team_with(&brains, "", &["confirm=no"]));
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    let mut client = user(&env);
    env.json(&["run", "build", "parse it"]);
    await_received(&env, "dev", "[from #tasks · user]\nparse it");
    ctl(&env, "dev", "report parsed");

    let seen = situation(&await_file(&brain::path(&brains, 1, "in")));
    let roster = seen["roster"].as_array().unwrap();
    let dev = roster.iter().find(|a| a["name"] == "dev").unwrap();
    assert_eq!(dev["state"], "done", "{seen:#}");
    assert_eq!(
        dev["inbox"], 0,
        "the submitted message is not waiting: {seen:#}"
    );
    await_run(&env, &mut client, "finished", |run| run.state == "finished");
    let task = view(&env, &mut client, "dev")
        .inbox
        .messages
        .into_iter()
        .find(|message| message.text == "parse it")
        .expect("the task in dev's inbox");
    assert_eq!(task.status, "delivered", "{task:#?}");
    drop(client);
    teardown(&env, daemon, &pids);
}

/// `ask_human`: the run waits on you with the question in `run status`,
/// `ls` and on the `runs` topic; the user's next `send` resumes it.
fn ask_human_waits_and_the_users_send_resumes() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(
        &brains,
        &[
            r#"reply {"actions":[{"ask_human":{"question":"Which database should the migration target?"}}],"why":"a person decides"}"#,
        ],
    );
    env.write_team(&team(&brains, ""));
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    let mut client = user(&env);
    ctl(&env, "dev", "hold");
    env.json(&["run", "build", "migrate the schema"]);
    await_received(&env, "dev", "migrate the schema");
    let runs = Frames::new(user(&env).subscribe(&["runs"]).unwrap());
    ctl(&env, "dev", "report need a database choice");

    // Pushed: an event on `runs`, after which the run carries the question.
    let deadline = Instant::now() + SLOW;
    let mut last = String::from("no event");
    loop {
        match runs.next(deadline, "a pushed question on `runs`", || last.clone()) {
            ServerFrame::Event { topic, .. } if topic == "runs" => {
                let run = run_view(&env, &mut client);
                if run.question.is_some() {
                    break;
                }
                last = format!("{run:?}");
            }
            other => last = format!("{other:?}"),
        }
    }
    drop(runs);
    let waiting = run_view(&env, &mut client);
    assert!(waiting.waiting_on_you);
    assert_eq!(waiting.state, "running");
    assert_eq!(
        waiting.question.as_deref(),
        Some("Which database should the migration target?")
    );
    let text = env.run(&["run", "status"]);
    assert!(text.stdout.contains("Which database"), "{text:#?}");
    assert!(text.stdout.contains("resumes it"), "{text:#?}");
    let listed = env.run(&["ls"]);
    assert!(listed.stdout.contains("waits on you"), "{listed:#?}");
    assert!(listed.stdout.contains("Which database"), "{listed:#?}");
    let listed = env.json(&["ls"]);
    assert_eq!(
        listed["workspaces"][0]["run"]["question"],
        "Which database should the migration target?"
    );
    // Nothing else is asked while it waits on you.
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(brain::calls(&brains), 1);

    // The user answers through a worker: the run goes on.
    let sent = env.json(&["send", "dev", "use", "sqlite"]);
    assert_eq!(sent["agent"], "dev");
    let resumed = run_view(&env, &mut client);
    assert!(
        !resumed.waiting_on_you && resumed.question.is_none(),
        "{resumed:#?}"
    );
    ctl(&env, "dev", "release");
    ctl(&env, "dev", "osc idle");
    await_received(&env, "dev", "[from user]\nuse sqlite");
    assert_eq!(records(&run_log(&env), "resumed").len(), 1);
    drop(client);
    teardown(&env, daemon, &pids);
}

/// *(polish)* The person talks to the top agent. With no run going, a
/// `send` to the conductor is refused and says how to start one. During a
/// run that waits on them, it answers the conductor directly: the run
/// resumes and the brain is asked with a `human` trigger carrying the text.
/// During a run that waits on nobody, it is the brain's next trigger all
/// the same. Each such call counts a round.
fn the_user_answers_the_conductor_directly() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(
        &brains,
        &[
            r#"reply {"actions":[{"ask_human":{"question":"Which database?"}}],"why":"a person decides"}"#,
            r#"reply {"actions":[{"send":{"to":"dev","message":"migrate to sqlite"}}],"why":"the user chose"}"#,
            r#"reply {"actions":[{"finish":{"summary":"migrated, index added"}}],"why":"the user is satisfied"}"#,
        ],
    );
    env.write_team(&team(&brains, ""));
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    let mut client = user(&env);

    // No run: refused, with how to start one.
    let refused = env.run(&["send", "lead", "hello", "--json"]);
    assert_eq!(refused.code, 1, "{refused:#?}");
    let error = &refused.json()["error"];
    assert_eq!(error["code"], "not-running", "{error:#}");
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("no run is going"), "{error:#}");
    assert!(message.contains("built-in top agent"), "{error:#}");
    assert!(
        error["next"].to_string().contains("pondlet run build"),
        "{error:#}"
    );
    assert_eq!(brain::calls(&brains), 0);

    // A run that waits on the user, answered through the conductor.
    ctl(&env, "dev", "hold");
    env.json(&["run", "build", "migrate the schema"]);
    await_received(&env, "dev", "migrate the schema");
    ctl(&env, "dev", "report need a database choice");
    await_run(&env, &mut client, "waiting on you", |run| {
        run.waiting_on_you && run.question.as_deref() == Some("Which database?")
    });
    let rounds_before = run_view(&env, &mut client).rounds;
    let sent = env.json(&["send", "lead", "use", "sqlite"]);
    assert_eq!(sent["agent"], "lead", "{sent:#}");
    assert_eq!(sent["status"], "for-conductor", "{sent:#}");
    let text = env.run(&["send", "--help"]);
    assert!(text.stdout.contains("<conductor>"), "{text:#?}");
    let seen = situation(&await_file(&brain::path(&brains, 2, "in")));
    assert_eq!(seen["trigger"]["kind"], "human", "{seen:#}");
    assert_eq!(seen["trigger"]["from"], "user");
    assert_eq!(seen["trigger"]["text"], "use sqlite");
    let resumed = run_view(&env, &mut client);
    assert!(
        !resumed.waiting_on_you && resumed.question.is_none(),
        "{resumed:#?}"
    );
    // dev's turn ends so the decision can be typed in, and it holds its
    // next turn open (no stall to ask about while the user talks).
    ctl(&env, "dev", "release");
    ctl(&env, "dev", "osc idle");
    ctl(&env, "dev", "hold");
    await_received(&env, "dev", "[from lead]\nmigrate to sqlite");
    let log = run_log(&env);
    assert_eq!(records(&log, "resumed").len(), 1, "{log:#?}");
    assert!(
        records(&log, "posted")
            .iter()
            .any(|record| record["to"] == "lead" && record["text"] == "use sqlite"),
        "{log:#?}"
    );

    // A run that waits on nobody (dev is working): still the brain's next
    // trigger, and nothing to resume.
    let rounds_mid = run_view(&env, &mut client).rounds;
    assert!(rounds_mid > rounds_before, "the call counted a round");
    let sent = env.json(&["send", "lead", "also add an index"]);
    assert_eq!(sent["status"], "for-conductor");
    let third = situation(&await_file(&brain::path(&brains, 3, "in")));
    assert_eq!(third["trigger"]["kind"], "human", "{third:#}");
    assert_eq!(third["trigger"]["text"], "also add an index");
    let done = await_run(&env, &mut client, "finished", |run| run.state == "finished");
    assert!(
        done.reason
            .as_deref()
            .unwrap_or("")
            .contains("migrated, index added"),
        "{done:#?}"
    );
    assert_eq!(records(&run_log(&env), "resumed").len(), 1);
    assert_eq!(brain::calls(&brains), 3);
    // A `peek` of the conductor stays unsupported: it has no terminal.
    let peek = env.run(&["peek", "lead", "--json"]);
    assert_eq!(peek.json()["error"]["code"], "unsupported");
    ctl(&env, "dev", "release");
    drop(client);
    teardown(&env, daemon, &pids);
}

/// A reply that is not one JSON object is asked again with the error
/// appended; a second one sets the run `blocked` with the raw reply in the
/// log. The report in the prompt is capped near 8 KiB.
fn an_unusable_reply_is_asked_again_then_blocks() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(
        &brains,
        &[
            "reply I would rather not answer in JSON.\\nSorry.",
            "reply still not json, sorry",
        ],
    );
    env.write_team(&team(&brains, ""));
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    let mut client = user(&env);
    ctl(&env, "dev", "hold");
    env.json(&["run", "build", "write a long report"]);
    await_received(&env, "dev", "write a long report");
    let long = format!("start {} end", "x".repeat(20_000));
    ctl(&env, "dev", &format!("report {long}"));

    let first = await_file(&brain::path(&brains, 1, "in"));
    let seen = situation(&first);
    assert_eq!(seen["trigger"]["truncated"], true);
    assert_eq!(seen["trigger"]["bytes"], long.len());
    let kept = seen["trigger"]["text"].as_str().unwrap();
    assert!(kept.len() <= 8192 && kept.len() > 8000, "{}", kept.len());
    assert!(
        first.len() < 24 * 1024,
        "the prompt is {} bytes",
        first.len()
    );

    let second = await_file(&brain::path(&brains, 2, "in"));
    assert!(
        second.contains("Your previous reply could not be used"),
        "{second}"
    );
    assert!(second.contains("no JSON object"), "{second}");
    assert!(second.contains("I would rather not answer"), "{second}");

    let blocked = await_run(&env, &mut client, "blocked", |run| run.state == "blocked");
    assert!(blocked.waiting_on_you);
    assert!(
        blocked
            .question
            .as_deref()
            .unwrap_or("")
            .contains("no usable reply twice"),
        "{blocked:#?}"
    );
    let log = run_log(&env);
    let replied = records(&log, "brain-replied");
    assert_eq!(replied.len(), 2);
    assert_eq!(replied[1]["ok"], false);
    assert_eq!(replied[1]["reply"], "still not json, sorry");
    assert_eq!(records(&log, "asked")[0]["blocked"], true);
    assert_eq!(brain::calls(&brains), 2);

    // The user's send resumes it.
    env.json(&["send", "reviewer", "take", "it", "from", "here"]);
    let resumed = run_view(&env, &mut client);
    assert_eq!(resumed.state, "running", "{resumed:#?}");
    drop(client);
    teardown(&env, daemon, &pids);
}

/// A brain that exits non-zero, then one that hangs (with a child of its
/// own): the second is ended - its whole tree - at the timeout, and the
/// run is blocked. A brain still thinking when the run is stopped is ended
/// too.
fn a_brain_that_fails_or_hangs_is_ended() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(&brains, &["exit 3 boom: no credentials", "hang-tree"]);
    env.write_team(&team(&brains, ", timeout = \"20s\""));
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    let mut client = user(&env);
    ctl(&env, "dev", "hold");
    env.json(&["run", "build", "anything"]);
    await_received(&env, "dev", "anything");
    ctl(&env, "dev", "report done with anything");

    let hung = pid_in(&brain::path(&brains, 2, "pid"));
    let child = pid_in(&brain::path(&brains, 2, "child"));
    let blocked = await_run(&env, &mut client, "blocked", |run| run.state == "blocked");
    assert!(blocked.question.is_some());
    assert_gone(hung);
    assert_gone(child);
    let log = run_log(&env);
    let replied = records(&log, "brain-replied");
    let first_error = replied[0]["error"].as_str().unwrap();
    assert!(
        first_error.contains("code 3") && first_error.contains("boom"),
        "{first_error}"
    );
    assert!(
        replied[1]["error"]
            .as_str()
            .unwrap()
            .contains("no answer within 20 s"),
        "{:#}",
        replied[1]
    );

    // A new run; the brain hangs again; `run stop` ends it at once.
    env.json(&["run", "stop"]);
    env.json(&["run", "build", "again"]);
    ctl(&env, "dev", "report again done");
    let hung = pid_in(&brain::path(&brains, 3, "pid"));
    let child = pid_in(&brain::path(&brains, 3, "child"));
    let consulting = run_view(&env, &mut client);
    assert!(consulting.consulting, "{consulting:#?}");
    let stopped = env.json(&["run", "stop"]);
    assert_eq!(stopped["state"], "stopped");
    assert_gone(hung);
    assert_gone(child);
    drop(client);
    teardown(&env, daemon, &pids);
}

/// *(polish)* A brain that fails with a multi-line traceback on stderr is
/// shown in one line - the last non-empty line and the exit status - in
/// `run status`, `ls` and the run log; the whole stderr is kept in a file
/// in the run's own folder under the config dir, and the log record and
/// the daemon's log name it.
fn a_failed_brain_is_one_line_and_its_stderr_a_file() {
    let env = Env::new();
    let brains = brain_dir(&env);
    let traceback = r#"exit 3 Traceback (most recent call last):\n  File "brain.py", line 9, in <module>\n    main()\n  File "brain.py", line 5, in main\n    raise RuntimeError("boom: no credentials")\nRuntimeError: boom: no credentials\n\n"#;
    script(&brains, &[traceback]);
    env.write_team(&team(&brains, ""));
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    let mut client = user(&env);
    ctl(&env, "dev", "hold");
    env.json(&["run", "build", "anything"]);
    await_received(&env, "dev", "anything");
    ctl(&env, "dev", "report done with anything");

    let blocked = await_run(&env, &mut client, "blocked", |run| run.state == "blocked");
    let question = blocked.question.clone().unwrap();
    assert!(
        question.contains("the brain exited with code 3: RuntimeError: boom: no credentials"),
        "{question}"
    );
    assert!(
        !question.contains('\n') && !question.contains("Traceback"),
        "{question}"
    );
    for args in [&["run", "status"][..], &["run", "log"]] {
        let shown = env.run(args);
        assert!(
            shown.stdout.contains("RuntimeError: boom: no credentials"),
            "{args:?}: {shown:#?}"
        );
        assert!(!shown.stdout.contains("Traceback"), "{args:?}: {shown:#?}");
    }
    // `ls` cuts its run line to the width; its JSON carries the question.
    let listed = env.run(&["ls"]);
    assert!(!listed.stdout.contains("Traceback"), "{listed:#?}");
    assert_eq!(
        env.json(&["ls"])["workspaces"][0]["run"]["question"],
        question.as_str()
    );

    let log = run_log(&env);
    let replied = records(&log, "brain-replied");
    assert_eq!(replied.len(), 2);
    for (attempt, record) in replied.iter().enumerate() {
        let error = record["error"].as_str().unwrap();
        let (_, path) = error
            .split_once("(its whole stderr: ")
            .unwrap_or_else(|| panic!("no stderr file named: {error}"));
        let path = PathBuf::from(path.trim_end_matches(')'));
        assert!(
            path.ends_with(format!("brain-1-{}.stderr", attempt + 1)),
            "{}",
            path.display()
        );
        assert!(path.starts_with(&env.config), "{}", path.display());
        let run_dir = path.parent().unwrap();
        assert_eq!(
            run_dir.file_name().unwrap().to_string_lossy(),
            blocked.id,
            "in the run's own folder"
        );
        let kept = std::fs::read_to_string(&path).unwrap();
        assert!(
            kept.starts_with("Traceback (most recent call last):")
                && kept.contains("raise RuntimeError")
                && kept.contains("RuntimeError: boom: no credentials"),
            "{kept}"
        );
    }
    let daemon_log = std::fs::read_to_string(env.config.join("serve.log")).unwrap();
    assert!(daemon_log.contains("its whole stderr: "), "{daemon_log}");
    assert!(!daemon_log.contains("Traceback"), "{daemon_log}");
    env.json(&["run", "stop"]);
    drop(client);
    teardown(&env, daemon, &pids);
}

/// A stall is asked about once, not again while nothing changes; actions
/// the scope rules forbid are refused and logged, the rest performed; the
/// same decision twice on an unchanged situation ends the run.
fn refusals_a_stall_asked_once_and_the_loop_guard() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(
        &brains,
        &[
            r#"reply {"actions":[{"wait":{}}],"why":"nothing to do yet"}"#,
            r##"reply {"actions":[{"send":{"to":"#tasks","message":"refused post"}},{"send":{"to":"lead","message":"to myself"}},{"send":{"to":"dev","message":"go on with the parser"}}],"why":"mixed"}"##,
            r#"reply {"actions":[{"wait":{}}],"why":"wait for dev"}"#,
        ],
    );
    env.write_team(&team(&brains, ""));
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    let mut client = user(&env);
    let before = info(&mut client).wakes;

    // A task nobody listens for: stalled from the start, asked once.
    env.json(&["run", "orphan", "nobody", "will", "get", "this"]);
    await_file(&brain::path(&brains, 1, "done"));
    await_run(&env, &mut client, "the decision", |run| !run.consulting);
    for _ in 0..3 {
        ctl(&env, "reviewer", "osc idle");
        ctl(&env, "dev", "osc idle");
    }
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        brain::calls(&brains),
        1,
        "a stall that did not change was asked again"
    );
    let after = info(&mut client).wakes;
    assert!(after.conductor > before.conductor, "{after:?}");
    assert_eq!(after.brain_calls - before.brain_calls, 1);

    // A second run, stalled again: a decision with two refused actions.
    env.json(&["run", "stop"]);
    env.json(&["run", "orphan", "again"]);
    await_received(&env, "dev", "[from lead]\ngo on with the parser");
    let log = run_log(&env);
    let conducted = records(&log, "conducted");
    let outcomes: Vec<&str> = conducted
        .iter()
        .map(|record| record["outcome"].as_str().unwrap())
        .collect();
    assert!(outcomes[0].contains("can_send rule"), "{outcomes:?}");
    assert!(outcomes[1].contains("hierarchy rule"), "{outcomes:?}");
    assert!(outcomes[2].contains("queued for dev"), "{outcomes:?}");
    let daemon_log = std::fs::read_to_string(env.config.join("serve.log")).unwrap();
    assert!(
        daemon_log.contains("/lead by the can_send rule: sending on #tasks"),
        "{daemon_log}"
    );
    assert!(
        daemon_log.contains("/lead by the hierarchy rule"),
        "{daemon_log}"
    );
    std::thread::sleep(Duration::from_millis(1000));
    assert!(!received(&env, "dev").contains("refused post"));

    // dev's turn ends with no report: a stall, asked (call 3: wait). Then
    // dev reports the same thing twice; the brain waits both times on the
    // same situation: the second is the loop guard.
    await_file(&brain::path(&brains, 3, "done"));
    await_run(&env, &mut client, "the decision", |run| !run.consulting);
    ctl(&env, "dev", "report still thinking about it");
    await_file(&brain::path(&brains, 4, "done"));
    await_run(&env, &mut client, "the decision", |run| !run.consulting);
    ctl(&env, "dev", "report still thinking about it");
    let ended = await_run(&env, &mut client, "out-of-rounds", |run| {
        run.state == "out-of-rounds"
    });
    assert!(
        ended.reason.as_deref().unwrap_or("").contains("loop guard"),
        "{ended:#?}"
    );
    assert_eq!(brain::calls(&brains), 5);
    drop(client);
    teardown(&env, daemon, &pids);
}

/// The conductor is not a terminal: attach, peek, raw input and messages
/// to it say what it is. A daemon stopped mid-run ends the brain in
/// flight (its whole tree); the run is `failed` at the next `up`.
fn the_conductor_has_no_terminal_and_a_restart_ends_its_brain() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(&brains, &["hang-tree"]);
    env.write_team(&team(&brains, ""));
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    for args in [
        &["peek", "lead", "--json"][..],
        &["send", "--raw", "lead", "x", "--json"],
        &["agent", "stop", "lead", "--json"],
        &["agent", "start", "lead", "--json"],
    ] {
        let ran = env.run(args);
        assert_eq!(ran.code, 1, "{args:?}: {ran:#?}");
        let error = &ran.json()["error"];
        assert_eq!(error["code"], "unsupported", "{args:?}: {error:#}");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("built-in top agent"),
            "{error:#}"
        );
    }
    let status = env.run(&["status", "lead"]);
    assert!(status.stdout.contains("conductor"), "{status:#?}");
    assert!(status.stdout.contains("run by the daemon"), "{status:#?}");

    ctl(&env, "dev", "hold");
    env.json(&["run", "build", "a long one"]);
    await_received(&env, "dev", "a long one");
    ctl(&env, "dev", "report over to you");
    let brain_pid = pid_in(&brain::path(&brains, 1, "pid"));
    let child = pid_in(&brain::path(&brains, 1, "child"));
    // A graceful stop ends the brain with the agents, and starts no other
    // (the call it cut short is not asked again).
    env.stop_daemon();
    assert_gone(daemon);
    assert_gone(brain_pid);
    assert_gone(child);
    for pid in &pids {
        assert_gone(*pid);
    }
    assert_no_brain(&brains, 2, "after the graceful stop");
    for name in ["dev", "reviewer"] {
        std::fs::remove_file(env.ws.join(format!("{name}.token"))).unwrap();
    }
    let (daemon, pids) = up(&env, &["dev", "reviewer"]);
    let mut client = user(&env);
    let failed = run_view(&env, &mut client);
    assert_eq!(failed.state, "failed", "{failed:#?}");
    assert!(
        failed
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("daemon stopped"),
        "{failed:#?}"
    );

    // Killed outright: on Windows the brain's job ends with the daemon.
    #[cfg(windows)]
    {
        ctl(&env, "dev", "hold");
        env.json(&["run", "build", "killed this time"]);
        await_received(&env, "dev", "killed this time");
        // Brain 2 can only be this daemon's: no other was started before.
        assert_no_brain(&brains, 2, "before the second daemon's report");
        ctl(&env, "dev", "report over to you again");
        let brain_pid = pid_in(&brain::path(&brains, 2, "pid"));
        let child = pid_in(&brain::path(&brains, 2, "child"));
        drop(client);
        let log_before = std::fs::read_to_string(env.config.join("serve.log")).unwrap_or_default();
        // And this daemon's log names it as the brain it asked.
        assert!(
            log_before
                .lines()
                .any(|line| line.contains(&format!("[{daemon}] "))
                    && line.contains("asking the conductor's brain")
                    && line.contains(&format!("; pid {brain_pid},"))),
            "the second daemon (pid {daemon}) never named brain pid {brain_pid}:\n{log_before}"
        );
        kill_hard(daemon);
        assert_gone(daemon);
        for (what, pid) in [("the brain", brain_pid), ("the brain's child", child)] {
            let deadline = Instant::now() + SLOW;
            while pondlet_term::tree::is_alive(pid) {
                assert!(
                    Instant::now() < deadline,
                    "{what} (pid {pid}) outlived the daemon killed outright; the daemon's \
                     log ended:\n{}",
                    log_before
                        .lines()
                        .rev()
                        .take(30)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<Vec<_>>()
                        .join("\n")
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        for pid in &pids {
            assert_gone(*pid);
        }
        let _ = std::fs::remove_file(env.config.join("serve.json"));
    }
    #[cfg(not(windows))]
    {
        drop(client);
        teardown(&env, daemon, &pids);
    }
}

/// Kills the daemon outright: its own process only, nothing it started
/// (a tree kill would end a brain it left behind and hide it).
fn kill_hard(pid: u32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_TERMINATE, TerminateProcess,
        };
        // SAFETY: plain calls on a process this test started; the handle is
        // closed.
        unsafe {
            let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
            assert!(!process.is_null(), "OpenProcess({pid})");
            TerminateProcess(process, 9);
            CloseHandle(process);
        }
    }
    #[cfg(unix)]
    {
        // SAFETY: a signal to a process this test started.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    }
}

/// Kills a daemon outright when dropped (one held alive by a test hook,
/// which no `serve stop` ends).
struct KillOnDrop(u32);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if pondlet_term::tree::is_alive(self.0) {
            kill_hard(self.0);
        }
    }
}

/// No file of brain call `n` exists: no brain was started for it.
#[track_caller]
fn assert_no_brain(brains: &Path, n: usize, when: &str) {
    let prefix = format!("brain-{n}.");
    let stray: Vec<String> = std::fs::read_dir(brains)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(&prefix))
        .collect();
    assert!(
        stray.is_empty(),
        "a brain was started {when} that nobody asked for ({stray:?}); what there is:\n{}",
        what_there_is(&brain::path(brains, n, "pid"))
    );
}

/// A daemon that is stopping asks its brain nothing more: the call the stop
/// cut short is not asked again. (It was: "cut short" was taken for an
/// unusable reply and retried, so a stopping daemon started a second brain;
/// when the daemon exited first nothing ended it, and the restart test above
/// read that stray brain's files as the next daemon's - CI run 48033698162.)
/// The daemon is held alive once it is stopping (a test hook), so a second
/// brain, if one were started, would show every time.
fn a_stopping_daemon_asks_its_brain_nothing_more() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(&brains, &["hang-tree"]);
    env.write_team(&team(&brains, ""));
    let (daemon, pids) = up_with(
        &env,
        &["dev", "reviewer"],
        &[("PONDLET_SERVE_TEST_HOLD_STOP", "1")],
    );
    // A held daemon never stops on its own: killed however the test ends.
    let _killed = KillOnDrop(daemon);
    ctl(&env, "dev", "hold");
    env.json(&["run", "build", "stopped while asked"]);
    await_received(&env, "dev", "stopped while asked");
    ctl(&env, "dev", "report over to you");
    let brain_pid = pid_in(&brain::path(&brains, 1, "pid"));
    let child = pid_in(&brain::path(&brains, 1, "child"));
    user(&env).request(&Request::Stop).unwrap();
    await_log_line(&env, "stopping held (test hook)");
    assert_gone(brain_pid);
    assert_gone(child);
    let log = await_log_line(&env, "cut short");
    let line = log.lines().find(|line| line.contains("cut short")).unwrap();
    assert!(
        line.contains("the daemon is stopping") && line.contains("not asked again"),
        "{line}"
    );
    // Whatever would start a second brain has had the time to.
    std::thread::sleep(Duration::from_secs(3));
    let log = std::fs::read_to_string(env.config.join("serve.log")).unwrap();
    assert!(
        !log.contains("asking the conductor's brain (call 1, attempt 2"),
        "{log}"
    );
    assert_no_brain(&brains, 2, "by a stopping daemon");
    kill_hard(daemon);
    assert_gone(daemon);
    for pid in &pids {
        assert_gone(*pid);
    }
    let _ = std::fs::remove_file(env.config.join("serve.json"));
}

/// A brain started in the instant a graceful stop begins (after the stop's
/// sweep could have found it in a job) is ended, and waited for, before the
/// daemon exits. A test hook holds the started brain before its job until
/// the stop has begun. (Before, the daemon exited without waiting, and the
/// brain - in no job, and on Unix in a process group nobody signals - ran
/// on with nobody reading it.)
fn a_brain_started_as_the_daemon_stops_goes_with_it() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(&brains, &["hang"]);
    env.write_team(&team(&brains, ""));
    let (daemon, pids) = up_with(
        &env,
        &["dev", "reviewer"],
        &[("PONDLET_TEST_PAUSE_BEFORE_JOB", "1")],
    );
    ctl(&env, "dev", "hold");
    env.json(&["run", "build", "stopped as it starts"]);
    await_received(&env, "dev", "stopped as it starts");
    ctl(&env, "dev", "report over to you");
    let brain_pid = held_before_job(&env);
    env.stop_daemon();
    assert_gone(daemon);
    // Gone already: the daemon waited for it before it exited.
    assert!(
        !pondlet_term::tree::is_alive(brain_pid),
        "the brain (pid {brain_pid}) outlived the daemon's graceful stop; its log:\n{}",
        std::fs::read_to_string(env.config.join("serve.log")).unwrap_or_default()
    );
    for pid in &pids {
        assert_gone(*pid);
    }
    let log = std::fs::read_to_string(env.config.join("serve.log")).unwrap();
    assert!(
        log.lines()
            .any(|line| line.contains("cut short") && line.contains("not asked again")),
        "{log}"
    );
    assert_no_brain(&brains, 2, "by a stopping daemon");
}

// ------------------------------------------------- what operating step 4 found

/// `run log` and `run status` print local times (JSON keeps UTC ms);
/// posting on a channel says who gets it, or that nobody listens, and what
/// a workflow's finish channel means; an agent that ends at once shows its
/// exit code and its last screen in `ls`, `status` and `peek`.
fn local_times_channel_posts_and_an_agent_that_ends_at_once() {
    let env = Env::new();
    let crash = toml_argv(&[
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "crash".to_owned(),
    ]);
    env.write_team(&format!(
        "[[agent]]\nname = \"dev\"\nrun = {}\ncan_send = [\"approved\", \"review\"]\n\n\
         [[agent]]\nname = \"reviewer\"\nrun = {}\nlisten = [\"review\"]\ncan_send = [\"review\"]\n\n\
         [[agent]]\nname = \"crash\"\nrun = {crash}\n\n\
         [[channel]]\nname = \"review\"\n\n[[channel]]\nname = \"approved\"\n\n\
         [[workflow]]\nname = \"ship\"\nenter = \"#review\"\nfinish = \"#approved\"\n",
        rec(&[]),
        rec(&[]),
    ));
    let up = env.json(&["up"]);
    let pids: Vec<u32> = up["workspace"]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|agent| agent["pid"].as_u64())
        .map(|pid| pid as u32)
        .collect();
    let daemon = env.daemon_pid().unwrap();
    let mut client = user(&env);

    // The agent that ends at once: its exit code and its last screen.
    let crashed = await_agent(&env, &mut client, "crash", "exited", |agent| {
        !agent.running && agent.exit.is_some()
    });
    assert_eq!(crashed.exit.as_ref().unwrap().code, Some(3));
    let listed = env.run(&["ls"]);
    assert!(listed.stdout.contains("exited 3"), "{listed:#?}");
    let status = env.run(&["status", "crash"]);
    assert!(status.stdout.contains("exited 3"), "{status:#?}");
    assert!(status.stdout.contains("last screen:"), "{status:#?}");
    assert!(status.stdout.contains("FATAL: no config"), "{status:#?}");
    let peeked = env.run(&["peek", "crash"]);
    assert_eq!(peeked.code, 0, "{peeked:#?}");
    assert!(peeked.stdout.contains("FATAL: no config"), "{peeked:#?}");

    // Posting on a channel says what happened.
    await_agent(&env, &mut client, "reviewer", "idle", |agent| {
        agent.state == pondlet_core::AgentState::Idle
    });
    let nobody = env.run(&["send", "#approved", "looks", "good"]);
    assert_eq!(nobody.code, 0, "{nobody:#?}");
    assert!(nobody.stdout.contains("nobody listens"), "{nobody:#?}");
    assert!(
        nobody
            .stdout
            .contains("#approved is where workflow ship finishes; no run is going"),
        "{nobody:#?}"
    );
    assert!(!nobody.stdout.contains("#0"), "{nobody:#?}");
    let one = env.run(&["send", "#review", "please", "look"]);
    assert!(
        one.stdout.contains("1 listener(s) will get it: reviewer"),
        "{one:#?}"
    );

    // Local time in `run log` and `run status`.
    env.json(&["run", "ship", "ship it"]);
    let finished = env.run(&["send", "#approved", "shipped"]);
    assert!(
        finished.stdout.contains("this finished run-"),
        "{finished:#?}"
    );
    let log_json = env.json(&["run", "log"]);
    let started_at = log_json["records"][0]["at_ms"].as_u64().unwrap();
    let local = pondlet::localtime::local(started_at);
    let log_text = env.run(&["run", "log"]);
    assert!(
        log_text
            .stdout
            .contains(&format!("(times are local, {})", local.zone())),
        "{log_text:#?}"
    );
    let started_line = log_text
        .stdout
        .lines()
        .find(|line| line.contains("started "))
        .unwrap();
    assert!(
        started_line.starts_with(&local.clock()),
        "{started_line} vs {}",
        local.clock()
    );
    let run_text = env.run(&["run", "status"]);
    assert!(
        run_text.stdout.contains(&local.date_time()),
        "{run_text:#?}"
    );
    drop(client);
    teardown(&env, daemon, &pids);
}

// --------------------------------------------------------------- briefings

/// Design 6.2, the briefing: it wakes no brain. `dev` is briefed (it has a
/// role); a run of `orphan` (whose task nobody listens for, so the run is
/// stalled from its start) begins while `dev`'s briefing waits for the
/// terminal to be quiet - the brain is not asked then (without the stall
/// check's rule it is, with the briefing in `dev`'s inbox). `dev` reports in
/// its briefing turn - the brain is not asked about that report (without
/// the rule it is: a report for the conductor during a run). Only when the
/// briefing turn is over is the run's real stall asked about, with nothing
/// in `dev`'s inbox, and the briefing counted no round.
fn a_briefing_wakes_no_brain() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(
        &brains,
        &[r#"reply {"actions":[{"wait":{}}],"why":"nothing to do yet"}"#],
    );
    let brain = toml_argv(&brain::argv(&brains));
    env.write_team(&format!(
        "[workspace]\nroot = \"lead\"\n\n\
         [[agent]]\nname = \"lead\"\nconductor = {{ brain = {brain} }}\n\
         can_send = [\"done\"]\nrole_text = \"Lead the build.\"\n\n\
         [[agent]]\nname = \"dev\"\nrun = {}\nlisten = [\"tasks\"]\n\
         role_text = \"ROLE-dev: writes the code.\"\n\n\
         [[agent]]\nname = \"reviewer\"\nrun = {}\nbrief = false\n\n\
         [[channel]]\nname = \"tasks\"\n\n[[channel]]\nname = \"done\"\n\n\
         [[channel]]\nname = \"nobody\"\n\n\
         [[workflow]]\nname = \"orphan\"\nenter = \"#nobody\"\nfinish = \"#done\"\n",
        rec(&["start=none"]),
        rec(&[]),
    ));
    let (daemon, pids) = up(&env, &["reviewer"]);
    let mut client = user(&env);
    await_ready(&env, "dev");
    // dev stays in the turn its briefing starts until told; it says idle,
    // then keeps its terminal busy so the briefing waits for the quiet.
    ctl(&env, "dev", "hold");
    ctl(&env, "dev", "osc idle");
    ctl(&env, "dev", "noise 6000");
    await_agent(&env, &mut client, "dev", "idle by osc", |agent| {
        agent.state == pondlet_core::AgentState::Idle && agent.source == pondlet_core::Source::Osc
    });
    let briefing = view(&env, &mut client, "dev").briefing.unwrap();
    assert_eq!(briefing.status, "undelivered", "{briefing:#?}");
    let _: RunView = client
        .call(&Request::RunStart {
            dir: dir(&env),
            workflow: "orphan".to_owned(),
            task: "nobody hears this".to_owned(),
        })
        .unwrap();
    // While the briefing waits: every agent idle, no run mail - but dev is
    // about to be briefed, so this is not a stall to ask about.
    std::thread::sleep(Duration::from_millis(2000));
    assert_eq!(
        view(&env, &mut client, "dev").briefing.unwrap().status,
        "undelivered",
        "the noise should still hold the briefing back"
    );
    assert_eq!(
        brain::calls(&brains),
        0,
        "asked while dev's briefing waited"
    );

    // The briefing is typed; dev reports in its briefing turn.
    await_received(&env, "dev", "ROLE-dev: writes the code.");
    ctl(&env, "dev", "report ACK-BRIEFING");
    let reported = await_file(&env.ws.join("dev.report"));
    assert!(reported.starts_with('0'), "{reported}");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        brain::calls(&brains),
        0,
        "asked about the briefing's report"
    );
    let reports: pondlet::protocol::ReportsData = client
        .call(&Request::Reports {
            dir: dir(&env),
            agent: None,
        })
        .unwrap();
    assert!(reports.reports.is_empty(), "{reports:#?}");

    // The briefing turn ends: now the run's stall is real, and asked about.
    ctl(&env, "dev", "osc idle");
    let prompt = await_file(&brain::path(&brains, 1, "in"));
    let seen = situation(&prompt);
    assert_eq!(seen["trigger"]["kind"], "stalled", "{seen:#}");
    let roster = seen["roster"].as_array().unwrap();
    let dev = roster.iter().find(|a| a["name"] == "dev").unwrap();
    assert_eq!(dev["inbox"], 0, "{seen:#}");
    assert!(!prompt.contains("ACK-BRIEFING"), "{prompt}");
    let run = await_run(&env, &mut client, "the brain's round", |run| {
        run.rounds >= 1 && !run.consulting
    });
    // The brain's call is the only round: the briefing counted none.
    assert_eq!(run.rounds, 1, "{run:#?}");
    assert_eq!(run.holder, None, "{run:#?}");
    let log = run_log(&env);
    let text = serde_json::to_string(&log).unwrap();
    // (The brain's roster names dev's role, as it always does; the briefing
    // itself - its delivery, its report - is not in the log.)
    assert!(
        !text.contains("briefing") && !text.contains("ACK-BRIEFING"),
        "the run log mentions the briefing: {text}"
    );
    assert!(records(&log, "delivered").is_empty(), "{text}");
    assert!(records(&log, "reported").is_empty(), "{text}");
    assert_eq!(brain::calls(&brains), 1);
    drop(client);
    teardown(&env, daemon, &pids);
}

/// Waits until a `rec` stub that says nothing at start has said it is
/// ready: control lines written before that would be taken as old.
#[track_caller]
fn await_ready(env: &Env, name: &str) {
    let deadline = Instant::now() + SLOW;
    while !support::printed(env, name)
        .iter()
        .any(|(_, note)| note == "ready")
    {
        assert!(Instant::now() < deadline, "{name} never said it was ready");
        std::thread::sleep(Duration::from_millis(50));
    }
}
