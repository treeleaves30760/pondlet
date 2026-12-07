//! *(wp23)* The loop guard hands the run to the top agent (design 6.3,
//! 6.4), through the real daemon, recording stub agents and the stub brain:
//! a loop in a run no longer ends it; the run waits on the team's top agent,
//! which is told and can let the message through once, send another
//! instruction, or stop the run; when it cannot or does not, the run waits on
//! the person.
//!
//! The team: `lead` the top agent (a stub, or the conductor with the stub
//! brain), `reviewer` below it, `dev` below the reviewer, listening on
//! #tasks; a wire `dev → reviewer` carries dev's report (and is the report's
//! only copy: it goes to dev's parent). dev reporting the same text twice is
//! the loop `dev → reviewer`, which the top agent is not part of.

#[path = "support/brain.rs"]
mod brain;
mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::protocol::{AgentView, Request, WorkspaceView};
use serde_json::Value;
use support::{Env, SLOW, assert_gone, ctl, path_str, received, stub_argv, toml_argv};

fn main() {
    support::stub::maybe_run();
    brain::maybe_run();
    support::run_tests(&[
        (
            "a_loop_goes_to_the_conductor_which_redirects",
            a_loop_goes_to_the_conductor_which_redirects,
        ),
        (
            "an_agent_top_agent_lets_it_through_once_then_the_person",
            an_agent_top_agent_lets_it_through_once_then_the_person,
        ),
        (
            "the_round_limit_still_ends_the_run",
            the_round_limit_still_ends_the_run,
        ),
        (
            "when_the_top_agent_cannot_the_person_is_told",
            when_the_top_agent_cannot_the_person_is_told,
        ),
    ]);
}

// ------------------------------------------------------------------ helpers

fn rec(options: &[&str]) -> String {
    let mut argv = stub_argv("rec");
    argv.extend(options.iter().map(|option| (*option).to_owned()));
    toml_argv(&argv)
}

/// The team, with `lead` as given (a `[[agent]]` table).
fn team(lead: &str) -> String {
    format!(
        "[workspace]\nroot = \"lead\"\n\n{lead}\n\
         [[agent]]\nname = \"reviewer\"\nrun = {rec}\nbrief = false\n\n\
         [[agent]]\nname = \"dev\"\nrun = {rec}\nparent = \"reviewer\"\nlisten = [\"tasks\"]\n\
         brief = false\n\n\
         [[channel]]\nname = \"tasks\"\n\n[[channel]]\nname = \"done\"\n\n\
         [[wire]]\nfrom = \"dev\"\nto = \"reviewer\"\n\n\
         [[workflow]]\nname = \"build\"\nenter = \"#tasks\"\nfinish = \"#done\"\nmax_rounds = 20\n\n\
         [[workflow]]\nname = \"tight\"\nenter = \"#tasks\"\nfinish = \"#done\"\nmax_rounds = 3\n",
        rec = rec(&[]),
    )
}

fn agent_lead() -> String {
    format!(
        "[[agent]]\nname = \"lead\"\nrun = {}\nbrief = false\n",
        rec(&[])
    )
}

fn conductor_lead(brains: &Path) -> String {
    format!(
        "[[agent]]\nname = \"lead\"\nconductor = {{ brain = {} }}\ncan_send = [\"done\"]\n",
        toml_argv(&brain::argv(brains))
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

fn as_agent(env: &Env, name: &str) -> Client {
    let token = env.wait_file(&format!("{name}.token"));
    Client::connect(&env.endpoint(), Some(token.trim())).unwrap()
}

fn status(env: &Env, client: &mut Client) -> WorkspaceView {
    client
        .call(&Request::Status {
            dir: Some(path_str(&env.ws)),
            agent: None,
            seen: false,
        })
        .unwrap()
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
        let agent = status(env, client)
            .agents
            .into_iter()
            .find(|agent| agent.name == name)
            .unwrap_or_else(|| panic!("no agent {name}"));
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

fn settle(env: &Env, client: &mut Client, name: &str) {
    await_agent(env, client, name, "idle with nothing waiting", |agent| {
        agent.state == pondlet_core::AgentState::Idle && agent.inbox.undelivered == 0
    });
    std::thread::sleep(Duration::from_millis(700));
}

/// `run status --json`.
fn run_json(env: &Env) -> Value {
    env.json(&["run", "status"])
}

/// Waits until the run's JSON satisfies `check`; a run that ended
/// otherwise fails at once (it will not change again).
#[track_caller]
fn await_run(env: &Env, what: &str, check: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + SLOW;
    loop {
        let run = run_json(env);
        if check(&run) {
            return run;
        }
        let state = run["state"].as_str().unwrap_or("");
        assert!(
            state == "running" || state == "blocked",
            "the run ended before {what}: {run:#}"
        );
        assert!(Instant::now() < deadline, "never {what}: {run:#}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until `name` has received `needle` and the Enter after it.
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
        assert!(
            Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

/// What `pondlet …` run by a stub (`pondlet <tag> …` on its control file)
/// left: exit code, stdout, stderr.
#[track_caller]
fn stub_ran(env: &Env, name: &str, tag: &str) -> (i32, String) {
    let path = env.ws.join(format!("{name}.{tag}"));
    let deadline = Instant::now() + SLOW;
    loop {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let (code, rest) = text.split_once('\n').unwrap_or((&text, ""));
            let _ = std::fs::remove_file(&path);
            return (code.trim().parse().unwrap_or(-1), rest.to_owned());
        }
        assert!(
            Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn up(env: &Env, extra_env: &[(&str, &str)], names: &[&str]) -> (u32, Vec<u32>) {
    let ran = env.run_with(&["up", "--json"], extra_env);
    assert_eq!(ran.code, 0, "{ran:#?}");
    let up = ran.json();
    let pids: Vec<u32> = up["workspace"]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|agent| agent["pid"].as_u64())
        .map(|pid| pid as u32)
        .collect();
    let mut client = user(env);
    for name in names {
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

fn records(log: &[Value], kind: &str) -> Vec<Value> {
    log.iter()
        .filter(|record| record["kind"] == kind)
        .cloned()
        .collect()
}

/// dev reports `text` twice; the second is held for the reviewer, which
/// is then let go idle, so its gate opens on the loop. The reviewer is
/// `hold`ing: it stays `working` after each delivery until told otherwise.
fn make_the_loop(env: &Env, text: &str) {
    ctl(env, "dev", &format!("report {text}"));
    await_received(env, "reviewer", text);
    ctl(env, "dev", &format!("report {text}"));
    // The second copy is queued (the reviewer is working); now it may go.
    std::thread::sleep(Duration::from_millis(500));
    ctl(env, "reviewer", "osc idle");
}

// -------------------------------------------------------------------- tests

/// The conductor is the top agent: the loop is its brain's next trigger
/// (kind `loop`, with who sent whom what); its `send` is another instruction:
/// the looped copy is dropped, the run goes on and finishes.
fn a_loop_goes_to_the_conductor_which_redirects() {
    let env = Env::new();
    let brains = brain_dir(&env);
    script(
        &brains,
        &[
            r#"reply {"actions":[{"send":{"to":"reviewer","message":"review B instead"}}],"why":"A is done; move on"}"#,
            r#"reply {"actions":[{"finish":{"summary":"B reviewed"}}],"why":"done"}"#,
        ],
    );
    env.write_team(&team(&conductor_lead(&brains)));
    let (daemon, pids) = up(&env, &[], &["dev", "reviewer"]);
    // Both stay working after each delivery: no stall before the loop.
    ctl(&env, "dev", "hold");
    ctl(&env, "reviewer", "hold");
    env.json(&["run", "build", "write the parser"]);
    await_received(&env, "dev", "write the parser");
    make_the_loop(&env, "please review A");

    // The brain is asked about the loop, with its facts.
    let prompt = await_file(&brain::path(&brains, 1, "in"));
    let start = prompt.find("```json\n").unwrap() + 8;
    let end = start + prompt[start..].find("\n```").unwrap();
    let seen: Value = serde_json::from_str(&prompt[start..end]).unwrap();
    assert_eq!(seen["trigger"]["kind"], "loop", "{seen:#}");
    assert_eq!(seen["trigger"]["from"], "dev");
    assert_eq!(seen["trigger"]["to"], "reviewer");
    assert_eq!(seen["trigger"]["text"], "please review A");
    assert!(prompt.contains("loop"), "{prompt}");

    // Its decision: another instruction, typed; the loop's copy dropped.
    await_received(&env, "reviewer", "[from lead]\nreview B instead");
    assert_eq!(count(&received(&env, "reviewer"), "please review A"), 1);
    let going = run_json(&env);
    assert_eq!(going["state"], "running", "{going:#}");
    assert!(going.get("waiting_on").is_none(), "{going:#}");
    // The reviewer's turn ends: a stall; the brain finishes the run.
    ctl(&env, "reviewer", "osc idle");
    let deadline = Instant::now() + SLOW;
    let done = loop {
        let run = run_json(&env);
        if run["state"] != "running" {
            break run;
        }
        assert!(Instant::now() < deadline, "never finished: {run:#}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(done["state"], "finished", "{done:#}");
    // task, review A, brain (loop), review B, brain (stall).
    assert_eq!(done["rounds"], 5, "{done:#}");
    let log = run_log(&env);
    let held = records(&log, "held");
    assert_eq!(held.len(), 1, "{log:#?}");
    assert_eq!(held[0]["on"], "lead");
    assert_eq!(held[0]["from"], "dev");
    assert_eq!(held[0]["to"], "reviewer");
    let resumed = records(&log, "resumed");
    assert_eq!(resumed[0]["by"], "lead", "{resumed:#?}");
    assert!(
        resumed[0]["how"]
            .as_str()
            .unwrap()
            .contains("another instruction"),
        "{resumed:#?}"
    );
    let text = env.run(&["run", "log"]).stdout;
    assert!(
        text.contains("dev → reviewer looped; waits on lead"),
        "{text}"
    );
    teardown(&env, daemon, &pids);
}

/// `text` with every run of white space as one space: what a field says,
/// whatever the width wrapped.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// An agent CLI is the top agent: told through its prompt, with the
/// commands; a worker may not answer for it; it lets the message through
/// once and the run goes on; the same loop again goes to the person, who
/// stops the run with a reason. Every view names who the run waits on.
fn an_agent_top_agent_lets_it_through_once_then_the_person() {
    let env = Env::new();
    env.write_team(&team(&agent_lead()));
    let (daemon, pids) = up(&env, &[], &["lead", "dev", "reviewer"]);
    ctl(&env, "dev", "hold");
    ctl(&env, "reviewer", "hold");
    env.json(&["run", "build", "write the parser"]);
    await_received(&env, "dev", "write the parser");
    make_the_loop(&env, "please review A");

    // The top agent is told, through the normal delivery path.
    let told = await_received(&env, "lead", "pondlet run let-through");
    assert!(told.contains("[from pondlet]"), "{told}");
    assert!(
        told.contains("'dev' sent 'reviewer' the same text twice"),
        "{told}"
    );
    assert!(told.contains("please review A"), "{told}");
    assert!(told.contains("pondlet run stop --reason"), "{told}");
    assert!(told.contains("pondlet send"), "{told}");
    let held = await_run(&env, "waiting on lead", |run| run["waiting_on"] == "lead");
    assert_eq!(held["waiting_on_you"], false, "{held:#}");
    assert_eq!(held["held"]["from"], "dev", "{held:#}");
    assert_eq!(held["held"]["to"], "reviewer");
    assert_eq!(held["held"]["text"], "please review A");
    // task, review A, the notice to lead.
    assert_eq!(held["rounds"], 3, "{held:#}");
    let shown = env.run(&["run", "status"]).stdout;
    assert!(shown.contains("waits on lead"), "{shown}");
    // *(step 17)* The held line and the one after it read as sentences.
    assert!(
        words(&shown).contains(
            "\"please review A\". The top agent, lead, decides. It goes to you if the top \
             agent does not step in. You may step in too: `pondlet run let-through`, a \
             `pondlet send`, or `pondlet run stop`."
        ),
        "{shown}"
    );
    let listed = env.run(&["ls"]).stdout;
    assert!(listed.contains("waits on lead"), "{listed}");
    // Nothing moves meanwhile: the reviewer did not get the copy.
    assert_eq!(count(&received(&env, "reviewer"), "please review A"), 1);

    // A worker may not answer for the top agent.
    ctl(&env, "dev", "pondlet lt run|let-through");
    let (code, out) = stub_ran(&env, "dev", "lt");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("top agent"), "{out}");
    let mut dev = as_agent(&env, "dev");
    let refused = dev
        .call::<Value>(&Request::RunLetThrough {
            dir: None,
            run: None,
        })
        .unwrap_err();
    assert!(refused.to_string().contains("top agent"), "{refused}");
    assert_eq!(run_json(&env)["waiting_on"], "lead");

    // The top agent lets it through, once.
    ctl(&env, "lead", "pondlet lt run|let-through");
    let (code, out) = stub_ran(&env, "lead", "lt");
    assert_eq!(code, 0, "{out}");
    let deadline = Instant::now() + SLOW;
    while count(&received(&env, "reviewer"), "please review A") < 2 {
        assert!(Instant::now() < deadline, "never let through");
        std::thread::sleep(Duration::from_millis(50));
    }
    let going = await_run(&env, "going on", |run| run.get("waiting_on").is_none());
    assert_eq!(going["waiting_on_you"], false, "{going:#}");
    assert_eq!(going["rounds"], 4, "{going:#}");

    // The same loop again: to the person, not to the top agent again.
    ctl(&env, "dev", "report please review A");
    std::thread::sleep(Duration::from_millis(500));
    ctl(&env, "reviewer", "osc idle");
    let asked = await_run(&env, "waiting on you", |run| run["waiting_on_you"] == true);
    assert!(asked.get("waiting_on").is_none(), "{asked:#}");
    let question = asked["question"].as_str().unwrap();
    assert!(question.contains("came back"), "{question}");
    assert!(question.contains("run let-through"), "{question}");
    assert_eq!(
        count(&received(&env, "lead"), "The loop guard held a message"),
        1
    );
    let log = run_log(&env);
    let held = records(&log, "held");
    assert_eq!(held.len(), 2, "{log:#?}");
    assert_eq!(held[0]["on"], "lead");
    assert_eq!(held[1]["on"], "user");
    assert!(held[1]["why"].as_str().unwrap().contains("came back"));
    let resumed = records(&log, "resumed");
    assert_eq!(resumed[0]["by"], "lead");
    assert_eq!(resumed[0]["how"], "let it through once");
    let listed = env.run(&["ls"]).stdout;
    assert!(listed.contains("waits on you"), "{listed}");
    let shown = env.run(&["run", "status"]).stdout;
    assert!(
        words(&shown).contains(
            "or `pondlet run stop`. Your next `pondlet send` (to an agent or a channel) \
             resumes it."
        ),
        "{shown}"
    );

    // The person stops it, with a reason.
    let stopped = env.json(&["run", "stop", "--reason", "enough looping"]);
    assert_eq!(stopped["state"], "stopped");
    assert!(
        stopped["reason"]
            .as_str()
            .unwrap()
            .contains("enough looping"),
        "{stopped:#}"
    );
    drop(dev);
    teardown(&env, daemon, &pids);
}

/// The top agent stepping in costs a round (its notice is a delivery), and
/// the round limit still ends the run: three rounds, the third the notice,
/// and the message let through has none left.
fn the_round_limit_still_ends_the_run() {
    let env = Env::new();
    env.write_team(&team(&agent_lead()));
    let (daemon, pids) = up(&env, &[], &["lead", "dev", "reviewer"]);
    ctl(&env, "dev", "hold");
    ctl(&env, "reviewer", "hold");
    env.json(&["run", "tight", "write the parser"]);
    await_received(&env, "dev", "write the parser");
    make_the_loop(&env, "please review A");
    await_received(&env, "lead", "pondlet run let-through");
    let held = await_run(&env, "waiting on lead", |run| run["waiting_on"] == "lead");
    assert_eq!(held["rounds"], 3, "{held:#}");
    ctl(&env, "lead", "pondlet lt run|let-through");
    let (code, out) = stub_ran(&env, "lead", "lt");
    assert_eq!(code, 0, "{out}");
    let deadline = Instant::now() + SLOW;
    let ended = loop {
        let run = run_json(&env);
        if run["state"] != "running" {
            break run;
        }
        assert!(Instant::now() < deadline, "never ended: {run:#}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(ended["state"], "out-of-rounds", "{ended:#}");
    assert!(
        ended["reason"].as_str().unwrap().contains("all 3 round(s)"),
        "{ended:#}"
    );
    assert_eq!(count(&received(&env, "reviewer"), "please review A"), 1);
    teardown(&env, daemon, &pids);
}

/// The run goes to the person, with the reason in its log, when the top
/// agent is silent past its bound, is part of the loop, is blocked, or is
/// not running. Never a run that waits with nobody told.
fn when_the_top_agent_cannot_the_person_is_told() {
    let env = Env::new();
    env.write_team(&team(&agent_lead()));
    // The bound, shortened for the test.
    let (daemon, pids) = up(
        &env,
        &[("PONDLET_TEST_TOP_AGENT_WAIT_MS", "3000")],
        &["lead", "dev", "reviewer"],
    );
    let mut client = user(&env);

    let person = |what: &str| -> String {
        let asked = await_run(&env, what, |run| run["waiting_on_you"] == true);
        assert!(asked.get("waiting_on").is_none(), "{asked:#}");
        let log = run_log(&env);
        let held = records(&log, "held");
        let last = held.last().unwrap_or_else(|| panic!("{what}: {log:#?}"));
        assert_eq!(last["on"], "user", "{what}: {last:#}");
        last["why"].as_str().unwrap().to_owned()
    };
    let loop_once = |client: &mut Client, task: &str| {
        env.json(&["run", "build", task]);
        await_received(&env, "dev", task);
        settle(&env, client, "dev");
        ctl(&env, "dev", "report please review A");
        await_received(&env, "reviewer", "please review A");
        settle(&env, client, "reviewer");
        ctl(&env, "dev", "report please review A");
    };

    // Silent: told, does nothing; past the bound the person is.
    loop_once(&mut client, "first task");
    await_received(&env, "lead", "pondlet run let-through");
    await_run(&env, "waiting on lead", |run| run["waiting_on"] == "lead");
    let why = person("silent past the bound");
    assert!(why.contains("did not act within"), "{why}");
    env.json(&["run", "stop"]);
    settle(&env, &mut client, "lead");

    // Part of the loop: the top agent sent the same text twice.
    env.json(&["run", "build", "second task"]);
    await_received(&env, "dev", "second task");
    settle(&env, &mut client, "dev");
    let mut lead = as_agent(&env, "lead");
    for time in 0..2 {
        lead.call::<Value>(&Request::Send {
            dir: None,
            agent: "dev".into(),
            text: "do X".into(),
        })
        .unwrap();
        // The second is held: it stays waiting in dev's inbox.
        if time == 0 {
            await_received(&env, "dev", "do X");
            settle(&env, &mut client, "dev");
        }
    }
    let why = person("the top agent in the loop");
    assert!(why.contains("part of the loop"), "{why}");
    assert_eq!(count(&received(&env, "dev"), "do X"), 1);
    env.json(&["run", "stop"]);

    // Blocked.
    ctl(&env, "lead", "osc blocked");
    await_agent(&env, &mut client, "lead", "blocked", |agent| {
        agent.state == pondlet_core::AgentState::Blocked
    });
    loop_once(&mut client, "third task");
    let why = person("a blocked top agent");
    assert!(why.contains("blocked"), "{why}");
    env.json(&["run", "stop"]);
    ctl(&env, "lead", "osc idle");

    // Not running.
    env.json(&["agent", "stop", "lead"]);
    loop_once(&mut client, "fourth task");
    let why = person("a stopped top agent");
    assert!(why.contains("not running"), "{why}");
    env.json(&["run", "stop"]);

    drop((client, lead));
    teardown(&env, daemon, &pids);
}
