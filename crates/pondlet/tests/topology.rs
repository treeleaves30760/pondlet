//! Step 4, through the real daemon and recording stub agents: the delivery
//! rule asserted on the bytes the agents received and when; mail surviving
//! a daemon killed between queue and delivery; every hierarchy refusal
//! through the real IPC with an agent's credential, and its log line;
//! channels, reports, wires and `wait`; workflow runs and how they end;
//! agents added, stopped, started and removed at run time; `peek`.
//!
//! Stub agents are this test executable re-run as `stub rec` (see
//! `support/stub.rs`); they are steered through a control file, never by
//! typing, because typing is what the delivery gate watches.

mod support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::protocol::{AgentView, Request, WorkspaceView};
use support::{Env, SLOW, assert_gone, ctl, path_str, printed, reads, received, stub_argv};

fn main() {
    support::stub::maybe_run();
    support::run_tests(&[
        ("the_delivery_rule_on_bytes", the_delivery_rule_on_bytes),
        (
            "mail_survives_a_daemon_killed_between_queue_and_delivery",
            mail_survives_a_daemon_killed_between_queue_and_delivery,
        ),
        (
            "every_hierarchy_refusal_through_the_ipc",
            every_hierarchy_refusal_through_the_ipc,
        ),
        (
            "channels_reports_wires_and_wait",
            channels_reports_wires_and_wait,
        ),
        ("workflow_runs_route_and_end", workflow_runs_route_and_end),
        (
            "the_loop_guard_keys_on_the_sender",
            the_loop_guard_keys_on_the_sender,
        ),
        (
            "waiting_mail_is_bounded_and_the_sender_refused",
            waiting_mail_is_bounded_and_the_sender_refused,
        ),
        (
            "narrow_widths_keep_every_row_and_the_whole_report",
            narrow_widths_keep_every_row_and_the_whole_report,
        ),
        ("agents_at_run_time_and_peek", agents_at_run_time_and_peek),
        (
            "a_delivery_is_one_unit_against_other_writers",
            a_delivery_is_one_unit_against_other_writers,
        ),
        (
            "a_briefing_waits_for_the_gate_and_goes_first",
            a_briefing_waits_for_the_gate_and_goes_first,
        ),
        (
            "enter_waits_for_the_text_on_the_screen",
            enter_waits_for_the_text_on_the_screen,
        ),
        (
            "unconfirmed_delivery_into_a_program_that_echoes",
            unconfirmed_delivery_into_a_program_that_echoes,
        ),
        (
            "a_briefing_is_no_runs_business",
            a_briefing_is_no_runs_business,
        ),
        (
            "the_briefing_turn_fires_no_wire",
            the_briefing_turn_fires_no_wire,
        ),
        (
            "a_report_in_the_briefing_turn_goes_nowhere",
            a_report_in_the_briefing_turn_goes_nowhere,
        ),
        (
            "an_agent_finds_pondlet_without_it_on_the_path",
            an_agent_finds_pondlet_without_it_on_the_path,
        ),
        (
            "a_path_that_finds_this_pondlet_is_left_alone",
            a_path_that_finds_this_pondlet_is_left_alone,
        ),
        (
            "another_pondlet_first_is_overtaken",
            another_pondlet_first_is_overtaken,
        ),
        (
            "a_run_needs_the_right_to_send_on_enter_and_its_log_keeps_the_report_rule",
            a_run_needs_the_right_to_send_on_enter_and_its_log_keeps_the_report_rule,
        ),
    ]);
}

// ------------------------------------------------------------------ helpers

/// A `rec` stub's argv with options, as a TOML array.
fn rec(options: &[&str]) -> String {
    let mut argv = stub_argv("rec");
    argv.extend(options.iter().map(|option| (*option).to_owned()));
    support::toml_argv(&argv)
}

fn agent_entry(name: &str, options: &[&str], extra: &str) -> String {
    format!(
        "[[agent]]\nname = \"{name}\"\nrun = {}\n{extra}\n",
        rec(options)
    )
}

fn user(env: &Env) -> Client {
    Client::connect(&env.endpoint(), None).unwrap()
}

fn as_agent(env: &Env, name: &str) -> Client {
    let token = env.wait_file(&format!("{name}.token"));
    Client::connect(&env.endpoint(), Some(token.trim())).unwrap()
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

/// Waits (polling an in-process status: this is the test, not the daemon)
/// until `check` holds for the agent.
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

fn send(env: &Env, client: &mut Client, to: &str, text: &str) -> u64 {
    let data: pondlet::protocol::SendData = client
        .call(&Request::Send {
            dir: dir(env),
            agent: to.to_owned(),
            text: text.to_owned(),
        })
        .unwrap();
    data.id
}

fn await_received(env: &Env, name: &str, needle: &str) -> String {
    let deadline = Instant::now() + SLOW;
    loop {
        let text = received(env, name);
        if text.contains(needle) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{name} never received {needle:?}; got {text:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Asserts nothing containing `needle` reaches `name` for `quiet`.
fn assert_not_received(env: &Env, name: &str, needle: &str, quiet: Duration) {
    let until = Instant::now() + quiet;
    while Instant::now() < until {
        let text = received(env, name);
        assert!(
            !text.contains(needle),
            "{name} received {needle:?} although the gate should be closed: {text:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The reads that make up the delivery containing `needle`: the reads from
/// the one where the text starts up to the Enter after it. Returns (the
/// text reads, the Enter read).
/// A stub's read: when, and the bytes.
type Read = (u64, Vec<u8>);

/// The stub's echo lines around one delivery's Enter, on its own clock.
struct EchoesAcross {
    /// The last text read of the delivery.
    text_at: u64,
    /// The Enter's read.
    enter: u64,
    /// Every `echo` from `text_at` up to the Enter, in order.
    before: Vec<u64>,
    /// The first `echo` at or after the Enter; `None` if none came before
    /// the stub's echo run was over.
    after: Option<u64>,
    /// When the stub's echo run ended (`text_at` + its `echo=` option).
    run_end: u64,
}

impl EchoesAcross {
    /// The stub's longest pause around the Enter: the largest gap in the
    /// text's time, every echo before the Enter, and the first echo at or
    /// after it. The gap that spans the Enter is the one that matters: a
    /// stub that stalls for the rule's quiet gets its Enter during the
    /// stall, so its next echo comes after the Enter. With no echo after
    /// the Enter while its run lasted, the stub was silent from its last
    /// echo to the end of the run (open-ended); an Enter after the run
    /// ended leaves no gap to count there (the stub had finished, so any
    /// lateness is the daemon's).
    fn pause(&self) -> u64 {
        let mut times = vec![self.text_at];
        times.extend(&self.before);
        match self.after {
            Some(after) => times.push(after),
            None if self.enter < self.run_end => times.push(self.run_end),
            None => {}
        }
        times
            .windows(2)
            .map(|pair| pair[1].saturating_sub(pair[0]))
            .max()
            .unwrap_or(0)
    }

    /// The echo times around the Enter (ms after the text) and the daemon's
    /// log lines for the agent: which side was late.
    fn describe(&self, env: &Env, name: &str) -> String {
        let from = self.before.len().saturating_sub(5);
        let before: Vec<u64> = self.before[from..]
            .iter()
            .map(|at| at - self.text_at)
            .collect();
        let after = match self.after {
            Some(at) => format!("{} ms", at - self.text_at),
            None => "none while its run lasted".to_owned(),
        };
        format!(
            "the stub's longest pause: {} ms; its last echoes before the Enter at {} ms: \
             {before:?} ms, the first at or after it: {after} (all after the text)\n\
             the daemon's lines on it:\n{}",
            self.pause(),
            self.enter - self.text_at,
            daemon_lines(env, name)
        )
    }
}

/// The stub's echoes across a delivery's Enter. `run`: its `echo=` option.
/// The stub stamps an echo before it writes it and logs it after, so the
/// first echo after the Enter may reach its log late: this waits for it,
/// until a while after the echo run is over.
fn echoes_across(env: &Env, name: &str, text_at: u64, enter: u64, run: u64) -> EchoesAcross {
    let run_end = text_at + run;
    loop {
        let mut echoes: Vec<u64> = printed(env, name)
            .into_iter()
            .filter(|(at, note)| note == "echo" && *at >= text_at)
            .map(|(at, _)| at)
            .collect();
        echoes.sort_unstable();
        let after = echoes.iter().copied().find(|at| *at >= enter);
        if after.is_some() || pondlet_core::now_ms() > run_end + 1500 {
            return EchoesAcross {
                text_at,
                enter,
                before: echoes.into_iter().filter(|at| *at < enter).collect(),
                after,
                run_end,
            };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The daemon's log lines on one agent.
fn daemon_lines(env: &Env, name: &str) -> String {
    log_text(env)
        .lines()
        .filter(|line| line.contains(&format!("/{name}")))
        .collect::<Vec<_>>()
        .join("\n")
}

fn delivery_reads(env: &Env, name: &str, needle: &str) -> (Vec<Read>, Read) {
    let deadline = Instant::now() + SLOW;
    loop {
        if let Some(found) = try_delivery_reads(env, name, needle) {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "no Enter after {needle:?}: {:?}\nthe stub printed: {:?}\nthe daemon's lines on it:\n{}",
            received(env, name),
            printed(env, name),
            daemon_lines(env, name)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn try_delivery_reads(env: &Env, name: &str, needle: &str) -> Option<(Vec<Read>, Read)> {
    let all = reads(env, name);
    let mut joined = Vec::new();
    let mut owner = Vec::new();
    for (index, (_, bytes)) in all.iter().enumerate() {
        for byte in bytes {
            joined.push(*byte);
            owner.push(index);
        }
    }
    let at = joined
        .windows(needle.len())
        .position(|window| window == needle.as_bytes())?;
    // Back to the start of this delivery: the paste start, or the read.
    let mut first = owner[at];
    if let Some(start) = joined[..at]
        .windows(6)
        .rposition(|window| window == b"\x1b[200~")
        && owner[start] >= first.saturating_sub(2)
    {
        first = owner[start];
    }
    let enter = (first..all.len()).find(|index| all[*index].1.contains(&b'\r'))?;
    Some((all[first..enter].to_vec(), all[enter].clone()))
}

/// Waits until the stub's turn after a delivery is over (it said idle, its
/// inbox is empty) and its own turn timer cannot fire any more.
fn settle(env: &Env, client: &mut Client, name: &str) {
    await_agent(env, client, name, "idle with nothing waiting", |agent| {
        agent.state == pondlet_core::AgentState::Idle && agent.inbox.undelivered == 0
    });
    std::thread::sleep(Duration::from_millis(700));
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

fn message_status(env: &Env, client: &mut Client, name: &str, id: u64) -> String {
    view(env, client, name)
        .inbox
        .messages
        .into_iter()
        .find(|message| message.id == id)
        .map(|message| message.status)
        .unwrap_or_else(|| "gone".to_owned())
}

fn await_status(env: &Env, client: &mut Client, name: &str, id: u64, wanted: &str) {
    let deadline = Instant::now() + SLOW;
    loop {
        let status = message_status(env, client, name, id);
        if status == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{name} message {id}: {status}, never {wanted}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn up(env: &Env) -> (u32, Vec<u32>) {
    let up = env.json(&["up"]);
    assert!(up["not_started"].as_array().unwrap().is_empty(), "{up:#}");
    let pids = up["workspace"]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|agent| agent["pid"].as_u64())
        .map(|pid| pid as u32)
        .collect();
    (env.daemon_pid().unwrap(), pids)
}

fn teardown(env: &Env, daemon: u32, pids: &[u32]) {
    let down = env.run(&["down", "--json"]);
    assert_eq!(down.code, 0, "{down:#?}");
    for pid in pids {
        assert_gone(*pid);
    }
    env.stop_daemon();
    assert_gone(daemon);
}

fn log_text(env: &Env) -> String {
    std::fs::read_to_string(env.config.join("serve.log")).unwrap_or_default()
}

// ------------------------------------------------------- the delivery rule

/// Design 6.2, each numbered step with a check that fails if the step is
/// skipped - on the bytes the stubs received and their timestamps.
fn the_delivery_rule_on_bytes() {
    let env = Env::new();
    let mut team = String::new();
    team.push_str(&agent_entry("pasty", &["paste=on"], ""));
    team.push_str(&agent_entry("liney", &["paste=off"], ""));
    team.push_str(&agent_entry("mute", &["confirm=no"], ""));
    team.push_str(&agent_entry("echoey", &["echo=300"], ""));
    team.push_str(&agent_entry("chatty", &["echo=4000"], ""));
    team.push_str(&agent_entry("silent", &["start=none"], ""));
    team.push_str(&agent_entry(
        "optin",
        &["start=none"],
        "deliver = \"unconfirmed\"",
    ));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    for name in ["pasty", "liney", "mute", "echoey", "chatty"] {
        await_agent(&env, &mut client, name, "idle by osc", |agent| {
            agent.state == pondlet_core::AgentState::Idle
                && agent.source == pondlet_core::Source::Osc
        });
    }
    for name in ["silent", "optin"] {
        env.wait_file(&format!("{name}.token"));
    }

    // Step 6: never while working.
    ctl(&env, "pasty", "osc working");
    await_agent(&env, &mut client, "pasty", "working", |agent| {
        agent.state == pondlet_core::AgentState::Working
    });
    let working = send(&env, &mut client, "pasty", "m-working");
    assert_not_received(&env, "pasty", "m-working", Duration::from_millis(2500));
    let waiting = view(&env, &mut client, "pasty");
    assert!(
        waiting
            .delivery
            .as_deref()
            .unwrap_or("")
            .contains("working"),
        "{waiting:#?}"
    );
    ctl(&env, "pasty", "osc idle");
    await_received(&env, "pasty", "m-working");
    // Step 5: it said working after Enter: delivered.
    await_status(&env, &mut client, "pasty", working, "delivered");

    // Step 3 with bracketed paste, step 4: Enter is a separate write.
    let (text_reads, enter) = delivery_reads(&env, "pasty", "m-working");
    let pasted: Vec<u8> = text_reads.iter().flat_map(|(_, b)| b.clone()).collect();
    assert!(pasted.starts_with(b"\x1b[200~"), "{pasted:?}");
    assert!(pasted.ends_with(b"\x1b[201~"), "{pasted:?}");
    assert!(!pasted.contains(&b'\r'), "{pasted:?}");
    assert_eq!(enter.1, b"\r", "Enter arrived with other bytes");
    let pasted_at = text_reads.last().unwrap().0;
    assert!(
        enter.0 >= pasted_at + 100,
        "Enter {} ms after the text: not after the echo settled",
        enter.0 - pasted_at
    );

    // Step 6: never while blocked.
    settle(&env, &mut client, "pasty");
    ctl(&env, "pasty", "osc blocked");
    await_agent(&env, &mut client, "pasty", "blocked", |agent| {
        agent.state == pondlet_core::AgentState::Blocked
    });
    send(&env, &mut client, "pasty", "m-blocked");
    assert_not_received(&env, "pasty", "m-blocked", Duration::from_millis(2500));
    ctl(&env, "pasty", "osc idle");
    await_received(&env, "pasty", "m-blocked");

    // Step 1: nothing typed since it went idle.
    settle(&env, &mut client, "pasty");
    client
        .request(&Request::SendRaw {
            dir: dir(&env),
            agent: "pasty".into(),
            data: pondlet::util::b64_encode(b"zz"),
        })
        .unwrap();
    send(&env, &mut client, "pasty", "m-typed");
    assert_not_received(&env, "pasty", "m-typed", Duration::from_millis(2500));
    let waiting = view(&env, &mut client, "pasty");
    assert!(
        waiting.delivery.as_deref().unwrap_or("").contains("typed"),
        "{waiting:#?}"
    );
    ctl(&env, "pasty", "osc idle");
    await_received(&env, "pasty", "m-typed");

    // Step 1: the terminal quiet for 800 ms.
    settle(&env, &mut client, "pasty");
    ctl(&env, "pasty", "osc idle");
    std::thread::sleep(Duration::from_millis(200));
    ctl(&env, "pasty", "noise 1500");
    // Queued while it is printing.
    let deadline = Instant::now() + SLOW;
    while !printed(&env, "pasty")
        .iter()
        .any(|(_, note)| note == "noise")
    {
        assert!(Instant::now() < deadline, "the stub never made noise");
        std::thread::sleep(Duration::from_millis(20));
    }
    send(&env, &mut client, "pasty", "m-quiet");
    await_received(&env, "pasty", "m-quiet");
    let (text_reads, _) = delivery_reads(&env, "pasty", "m-quiet");
    let typed_at = text_reads[0].0;
    let last_noise = printed(&env, "pasty")
        .iter()
        .filter(|(at, note)| note == "noise" && *at <= typed_at)
        .map(|(at, _)| *at)
        .max()
        .unwrap();
    assert!(
        typed_at >= last_noise + 790,
        "typed {} ms after the last output; the rule says 800",
        typed_at - last_noise
    );

    // Step 2: everything waiting is one message, under headers, one Enter.
    settle(&env, &mut client, "pasty");
    ctl(&env, "pasty", "osc working");
    await_agent(&env, &mut client, "pasty", "working", |agent| {
        agent.state == pondlet_core::AgentState::Working
    });
    let first = send(&env, &mut client, "pasty", "m-one");
    let second = send(&env, &mut client, "pasty", "m-two");
    std::thread::sleep(Duration::from_millis(300));
    ctl(&env, "pasty", "osc idle");
    await_received(&env, "pasty", "m-two");
    let (text_reads, enter) = delivery_reads(&env, "pasty", "m-one");
    let pasted: Vec<u8> = text_reads.iter().flat_map(|(_, b)| b.clone()).collect();
    let pasted = String::from_utf8_lossy(&pasted).into_owned();
    assert!(
        pasted.contains("[from user]\nm-one\n\n[from user]\nm-two"),
        "{pasted:?}"
    );
    assert_eq!(enter.1, b"\r");
    await_status(&env, &mut client, "pasty", first, "delivered");
    await_status(&env, &mut client, "pasty", second, "delivered");

    // *(step 17)* Without bracketed paste nothing is typed: the text would
    // arrive as keys. Not one byte reaches it, and it says why ...
    send(&env, &mut client, "liney", "line one\nline two");
    assert_not_received(&env, "liney", "line", Duration::from_millis(2500));
    assert!(
        received(&env, "liney").is_empty(),
        "bytes reached a terminal without bracketed paste"
    );
    let waiting = view(&env, &mut client, "liney");
    assert_eq!(
        waiting.delivery.as_deref(),
        Some(pondlet_core::delivery::NO_PASTE),
        "{waiting:#?}"
    );
    // ... until it turns bracketed paste on: then it is pasted.
    ctl(&env, "liney", "paste on");
    await_received(&env, "liney", "line two");
    let (text_reads, enter) = delivery_reads(&env, "liney", "line one");
    let typed: Vec<u8> = text_reads.iter().flat_map(|(_, b)| b.clone()).collect();
    assert_eq!(
        String::from_utf8_lossy(&typed),
        "\u{1b}[200~[from user]\nline one\nline two\u{1b}[201~"
    );
    assert_eq!(enter.1, b"\r");

    // Step 3 above 16 KiB: a file, and "Read <path>".
    settle(&env, &mut client, "liney");
    let long = format!("m-long {}", "x".repeat(20 * 1024));
    send(&env, &mut client, "liney", &long);
    let text = await_received(&env, "liney", "Read ");
    let path = text
        .split("Read ")
        .last()
        .unwrap()
        .split(['\r', '\u{1b}'])
        .next()
        .unwrap()
        .trim()
        .to_owned();
    let file = std::fs::read_to_string(&path).unwrap();
    assert!(file.starts_with("[from user]\nm-long xxx"), "{path}");
    assert!(file.len() > 20 * 1024);
    assert!(!text.contains("xxxxxxxxxx"), "the long text was typed");

    // Step 4: Enter waits for the echo to settle (150 ms quiet) ...
    // The Enter after the last echo it saw holds whatever the stub does.
    // That the echo had ended holds only while the stub really kept
    // echoing: when the stub itself stalled for the rule's quiet, the
    // Enter was right and the round proves nothing, so it is tried again
    // (at most three rounds).
    let mut broken = Vec::new();
    for round in 1..=3 {
        let needle = format!("m-echo-{round}");
        send(&env, &mut client, "echoey", &needle);
        await_received(&env, "echoey", &needle);
        let (text_reads, enter) = delivery_reads(&env, "echoey", &needle);
        let echoes: Vec<u64> = printed(&env, "echoey")
            .iter()
            .filter(|(at, note)| note == "echo" && *at < enter.0)
            .map(|(at, _)| *at)
            .collect();
        let last_echo = *echoes.iter().max().expect("the stub echoed");
        assert!(
            enter.0 >= last_echo + 140,
            "Enter {} ms after the last echo",
            enter.0 - last_echo
        );
        let text_at = text_reads.last().unwrap().0;
        let across = echoes_across(&env, "echoey", text_at, enter.0, 300);
        let pause = across.pause();
        if pause >= pondlet_core::delivery::SEEN_QUIET_MS {
            println!("  echoey, round {round}: the stub itself paused {pause} ms; again");
            broken.push(pause);
            settle(&env, &mut client, "echoey");
            continue;
        }
        assert!(
            enter.0 >= text_reads[0].0 + 250,
            "Enter before the echo ended; {}",
            across.describe(&env, "echoey")
        );
        break;
    }
    assert!(
        broken.len() < 3,
        "the stub could not keep echoing in three rounds (its pauses: {broken:?} ms)"
    );
    // ... but at most 1 s after the text. Again only while the stub really
    // keeps echoing (a stall was seen on macOS and Windows CI runners).
    let mut broken = Vec::new();
    for round in 1..=3 {
        let needle = format!("m-chatty-{round}");
        send(&env, &mut client, "chatty", &needle);
        await_received(&env, "chatty", &needle);
        let (text_reads, enter) = delivery_reads(&env, "chatty", &needle);
        let text_at = text_reads.last().unwrap().0;
        let across = echoes_across(&env, "chatty", text_at, enter.0, 4000);
        let pause = across.pause();
        if pause >= pondlet_core::delivery::SEEN_QUIET_MS {
            println!("  chatty, round {round}: the stub itself paused {pause} ms; again");
            broken.push(pause);
            // Its echo runs 4 s after any text: let it end first.
            std::thread::sleep(Duration::from_millis(4500));
            continue;
        }
        let after = enter.0 - text_at;
        assert!(
            (900..=2000).contains(&after),
            "Enter {after} ms after the text while it kept echoing; {}",
            across.describe(&env, "chatty")
        );
        break;
    }
    assert!(
        broken.len() < 3,
        "the stub could not keep echoing in three rounds (its pauses: {broken:?} ms)"
    );

    // Step 5: no `working` within 5 s - unconfirmed, and never typed again.
    let muted = send(&env, &mut client, "mute", "m-mute");
    await_received(&env, "mute", "m-mute");
    await_status(&env, &mut client, "mute", muted, "unconfirmed");
    let listed = view(&env, &mut client, "mute");
    assert_eq!(listed.inbox.unconfirmed, 1, "{listed:#?}");
    // A fresh idle opens the gate again; the unconfirmed message stays put.
    ctl(&env, "mute", "osc idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(count(&received(&env, "mute"), "m-mute"), 1);
    send(&env, &mut client, "mute", "m-later");
    await_received(&env, "mute", "m-later");
    assert_eq!(count(&received(&env, "mute"), "m-mute"), 1);

    // Step 1: silence alone never counts as ready ...
    send(&env, &mut client, "silent", "m-silent");
    assert_not_received(&env, "silent", "m-silent", Duration::from_millis(4000));
    let waiting = view(&env, &mut client, "silent");
    assert!(
        waiting
            .delivery
            .as_deref()
            .unwrap_or("")
            .contains("unconfirmed"),
        "{waiting:#?}"
    );
    // ... unless the team file opted in: then typed, never confirmed.
    let opted = send(&env, &mut client, "optin", "m-optin");
    await_received(&env, "optin", "m-optin");
    await_status(&env, &mut client, "optin", opted, "unconfirmed");

    drop(client);
    teardown(&env, daemon, &pids);
}

/// *(wp22a)* `deliver = "unconfirmed"` into a program that echoes what is
/// typed into it, as every shell and agent CLI does. The echo is output,
/// and with the activity source alone output reads as `working`: the check
/// just before Enter took the echo for the program turning busy and never
/// pressed Enter, and the next message was typed onto the same line. And a
/// briefing queued at `up` waited for ever: the gate said "it has drawn
/// nothing yet", and the program's first output, which ends that, was not
/// an event that looked at the gate again.
///
/// `shell` echoes each read at once (`tty=on`) and says nothing about its
/// state; `busy` echoes too, then keeps printing for 3 s after any text
/// (`echo=3000`), as a program that really started working while the text
/// went in.
fn unconfirmed_delivery_into_a_program_that_echoes() {
    let env = Env::new();
    let mut team = String::from("[workspace]\nname = \"echoes\"\n\n");
    team.push_str(&agent_entry(
        "shell",
        &["start=none", "confirm=no", "tty=on"],
        "deliver = \"unconfirmed\"\nrole_text = \"ROLE-shell: you run commands.\"",
    ));
    team.push_str(&agent_entry(
        "busy",
        &["start=none", "confirm=no", "tty=on", "echo=3000"],
        "deliver = \"unconfirmed\"",
    ));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);

    // The briefing queued at `up` goes in by itself, Enter and all: no
    // other message arrives to look at the gate again.
    let (_, enter) = delivery_reads(&env, "shell", "ROLE-shell");
    assert_eq!(enter.1, b"\r", "Enter arrived with other bytes");
    let shell = view(&env, &mut client, "shell");
    let briefing = shell.briefing.as_ref().unwrap();
    assert_ne!(briefing.status, "undelivered", "{shell:#?}");

    // Two messages, one after the other: two lines, each with its Enter.
    let first = send(&env, &mut client, "shell", "m-first");
    await_submitted(&env, "shell", "m-first");
    let second = send(&env, &mut client, "shell", "m-second");
    let all = await_submitted(&env, "shell", "m-second");
    let between = &all[all.find("m-first").unwrap()..all.find("m-second").unwrap()];
    assert!(between.contains('\r'), "one line: {all:?}");
    for id in [first, second] {
        await_status(&env, &mut client, "shell", id, "unconfirmed");
    }
    let shell = view(&env, &mut client, "shell");
    for message in &shell.inbox.messages {
        let note = message.note.as_deref().unwrap_or("");
        assert!(!note.contains("Enter was not pressed"), "{message:#?}");
    }
    assert_eq!(count(&received(&env, "shell"), "m-first"), 1);

    // A program that really turned busy while the text went in - it kept
    // printing past the echo wait - still gets no Enter.
    // As above, a round in which the stub itself stalled for the rule's
    // quiet proves nothing and is tried again (at most three rounds).
    let mut busy = 0;
    let mut broken = Vec::new();
    for round in 1..=3 {
        let needle = format!("m-busy-{round}");
        busy = send(&env, &mut client, "busy", &needle);
        await_status(&env, &mut client, "busy", busy, "unconfirmed");
        let got = received(&env, "busy");
        let at = got.find(&needle).expect("typed");
        if !got[at..].contains('\r') {
            break;
        }
        let (text_reads, enter) = delivery_reads(&env, "busy", &needle);
        let text_at = text_reads.last().unwrap().0;
        let across = echoes_across(&env, "busy", text_at, enter.0, 3000);
        let pause = across.pause();
        assert!(
            pause >= pondlet_core::delivery::SEEN_QUIET_MS,
            "Enter pressed into it: {got:?}; {}",
            across.describe(&env, "busy")
        );
        println!("  busy, round {round}: the stub itself paused {pause} ms; again");
        broken.push(pause);
        // Its echo runs 3 s after any text: let it end first.
        std::thread::sleep(Duration::from_millis(3500));
    }
    assert!(
        broken.len() < 3,
        "the stub could not keep printing in three rounds (its pauses: {broken:?} ms)"
    );
    let note = view(&env, &mut client, "busy")
        .inbox
        .messages
        .into_iter()
        .find(|message| message.id == busy)
        .and_then(|message| message.note)
        .unwrap_or_default();
    assert!(
        note.contains("still printing") && note.contains("Enter was not pressed"),
        "{note}"
    );

    drop(client);
    teardown(&env, daemon, &pids);
}

/// Design 6.2, steps 3 and 4 as one unit: a delivery is "paste, then
/// Enter", and nothing another writer types (`send --raw` here; a person
/// attached goes through the same door) may land between the two, or it
/// is glued onto the delivered message. The stub redraws for 600 ms after
/// the paste, so the daemon's Enter waits for that; the raw bytes are sent
/// inside that window and must arrive after the Enter, not before it.
fn a_delivery_is_one_unit_against_other_writers() {
    let env = Env::new();
    env.write_team(&agent_entry("unit", &["echo=600"], ""));
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    await_agent(&env, &mut client, "unit", "idle by osc", |agent| {
        agent.state == pondlet_core::AgentState::Idle && agent.source == pondlet_core::Source::Osc
    });
    let id = send(&env, &mut client, "unit", "m-unit");
    await_received(&env, "unit", "m-unit\x1b[201~");
    client
        .request(&Request::SendRaw {
            dir: dir(&env),
            agent: "unit".to_owned(),
            data: pondlet::util::b64_encode(b"raw-x"),
        })
        .unwrap();
    let raw_sent_at = pondlet_core::now_ms();
    let (_, (enter_at, _)) = delivery_reads(&env, "unit", "m-unit");
    assert!(
        raw_sent_at < enter_at,
        "the raw bytes must be sent while the delivery waits for its Enter \
         (sent at {raw_sent_at}, Enter read at {enter_at}); the test did not \
         exercise the case"
    );
    let text = await_received(&env, "unit", "raw-x");
    assert!(
        text.contains("m-unit\x1b[201~\rraw-x"),
        "the Enter must follow the paste at once, the raw bytes after it: {text:?}"
    );
    await_status(&env, &mut client, "unit", id, "delivered");
    drop(client);
    teardown(&env, daemon, &pids);
}

// ---------------------------------------------------------------- restart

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

/// Design 6.2: undelivered mail survives a daemon restart and is still
/// delivered, once.
fn mail_survives_a_daemon_killed_between_queue_and_delivery() {
    let env = Env::new();
    env.write_team(&agent_entry("busy", &[], ""));
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    await_agent(&env, &mut client, "busy", "idle", |agent| {
        agent.state == pondlet_core::AgentState::Idle
    });
    ctl(&env, "busy", "osc working");
    await_agent(&env, &mut client, "busy", "working", |agent| {
        agent.state == pondlet_core::AgentState::Working
    });
    let id = send(&env, &mut client, "busy", "m-survive");
    assert_not_received(&env, "busy", "m-survive", Duration::from_millis(1000));
    drop(client);

    kill_hard(daemon);
    assert_gone(daemon);
    // Its agents end with it (their job / session is the daemon's).
    for pid in &pids {
        assert_gone(*pid);
    }
    let workspaces = env.config.join("workspaces");
    let mail_file = std::fs::read_dir(&workspaces)
        .unwrap()
        .flatten()
        .map(|entry| entry.path().join("mail.jsonl"))
        .find(|path| path.is_file())
        .expect("a mail file");
    assert!(
        std::fs::read_to_string(&mail_file)
            .unwrap()
            .contains("m-survive")
    );

    // A new daemon, the team up again: the new stub starts idle and gets
    // the message - once.
    std::fs::remove_file(env.ws.join("busy.token")).unwrap();
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    let listed = view(&env, &mut client, "busy");
    assert!(
        listed.inbox.messages.iter().any(|m| m.id == id),
        "{listed:#?}"
    );
    await_received(&env, "busy", "m-survive");
    await_status(&env, &mut client, "busy", id, "delivered");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(count(&received(&env, "busy"), "m-survive"), 1);
    drop(client);
    teardown(&env, daemon, &pids);
}

// -------------------------------------------------------------- hierarchy

/// Design 6.1 through the real IPC: each refusal path with an agent's
/// credential, its rule in the message, and a line in the daemon's log.
fn every_hierarchy_refusal_through_the_ipc() {
    let env = Env::new();
    let mut team = String::from(
        "[workspace]\nroot = \"lead\"\n\n[[channel]]\nname = \"review\"\n\n\
         [[workflow]]\nname = \"w\"\nenter = \"#review\"\nfinish = \"#review\"\n\n",
    );
    team.push_str(&agent_entry("lead", &[], ""));
    team.push_str(&agent_entry(
        "dev",
        &[],
        "privileged = true\ncan_send = [\"review\"]",
    ));
    team.push_str(&agent_entry("helper", &[], "parent = \"dev\""));
    team.push_str(&agent_entry("reviewer", &[], "listen = [\"review\"]"));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let d = dir(&env);
    let mut helper = as_agent(&env, "helper");
    let mut dev = as_agent(&env, "dev");
    let mut lead = as_agent(&env, "lead");

    let refused = |client: &mut Client, request: Request, rule: &str| {
        let error = client.request(&request).unwrap_err().to_string();
        assert!(
            error.starts_with("refused:") && error.contains(&format!("{rule} rule")),
            "{request:?}: {error}"
        );
    };
    let send_to = |agent: &str| Request::Send {
        dir: None,
        agent: agent.to_owned(),
        text: "hi".into(),
    };

    // The privilege rule: an unprivileged agent acts on nobody.
    refused(&mut helper, send_to("reviewer"), "privilege");
    refused(
        &mut helper,
        Request::Peek {
            dir: None,
            agent: "lead".into(),
            lines: None,
        },
        "privilege",
    );
    refused(
        &mut helper,
        Request::Reports {
            dir: None,
            agent: Some("reviewer".into()),
        },
        "privilege",
    );
    refused(
        &mut helper,
        Request::AgentAdd {
            dir: None,
            name: "x".into(),
            like: Some("helper".into()),
            parent: None,
            argv: Vec::new(),
        },
        "privilege",
    );
    refused(
        &mut helper,
        Request::RunStart {
            dir: None,
            workflow: "w".into(),
            task: "t".into(),
        },
        "privilege",
    );
    // The can_send rule.
    refused(&mut helper, send_to("#review"), "can_send");
    refused(&mut lead, send_to("#review"), "can_send");
    // The hierarchy rule: a privileged agent, but not below it.
    refused(&mut dev, send_to("reviewer"), "hierarchy");
    refused(&mut dev, send_to("lead"), "hierarchy");
    refused(&mut dev, send_to("dev"), "hierarchy");
    for request in [
        Request::AgentStop {
            dir: None,
            name: "lead".into(),
        },
        Request::AgentStart {
            dir: None,
            name: "reviewer".into(),
        },
        Request::AgentRm {
            dir: None,
            name: "reviewer".into(),
        },
        Request::Peek {
            dir: None,
            agent: "lead".into(),
            lines: None,
        },
        Request::Wait {
            dir: None,
            agents: vec!["reviewer".into()],
            timeout_ms: 1,
        },
        Request::AgentAdd {
            dir: None,
            name: "x".into(),
            like: Some("helper".into()),
            parent: Some("reviewer".into()),
            argv: Vec::new(),
        },
    ] {
        refused(&mut dev, request, "hierarchy");
    }
    // The user-only rule.
    for request in [
        Request::SendRaw {
            dir: None,
            agent: "helper".into(),
            data: "eA==".into(),
        },
        Request::Up {
            dir: path_str(&env.ws),
        },
        Request::Down {
            dir: path_str(&env.ws),
        },
        Request::Attach {
            dir: None,
            agent: "helper".into(),
            cols: 80,
            rows: 24,
        },
    ] {
        refused(&mut lead, request, "user-only");
    }
    // What is allowed still is.
    let sent: pondlet::protocol::SendData = dev.call(&send_to("helper")).unwrap();
    assert_eq!(sent.agent, "helper");
    let sent: pondlet::protocol::SendData = dev.call(&send_to("#review")).unwrap();
    assert_eq!(sent.recipients.len(), 1);
    // A privileged agent may peek below it. The stub prints its ready line
    // once it has started, which a fast test body can beat: wait for it.
    let deadline = Instant::now() + SLOW;
    loop {
        let peeked: pondlet::protocol::PeekData = lead
            .call(&Request::Peek {
                dir: None,
                agent: "helper".into(),
                lines: None,
            })
            .unwrap();
        if peeked
            .lines
            .iter()
            .any(|line| line.contains("READY helper"))
        {
            break;
        }
        assert!(Instant::now() < deadline, "{:?}", peeked.lines);
        std::thread::sleep(Duration::from_millis(100));
    }
    // Not finding something is not a refusal.
    let missing = dev.request(&send_to("ghost")).unwrap_err().to_string();
    assert!(missing.starts_with("not-found:"), "{missing}");
    assert!(!missing.contains("refused"), "{missing}");
    let missing = user(&env)
        .request(&Request::Send {
            dir: d.clone(),
            agent: "#ghost".into(),
            text: "x".into(),
        })
        .unwrap_err()
        .to_string();
    assert!(missing.starts_with("not-found:") && !missing.contains("refused"));

    // Every refusal is in the log with who asked and the rule.
    let log = log_text(&env);
    for (who, rule) in [
        ("helper", "privilege"),
        ("helper", "can_send"),
        ("lead", "can_send"),
        ("dev", "hierarchy"),
        ("lead", "user-only"),
    ] {
        assert!(
            log.lines().any(|line| line.contains("refused ")
                && line.contains(&format!("/{who} by the {rule} rule"))),
            "no log line for {who} / {rule}:\n{log}"
        );
    }
    let refusals = log
        .lines()
        .filter(|line| line.contains(" refused "))
        .count();
    assert_eq!(refusals, 5 + 2 + 3 + 6 + 4, "{log}");

    drop((helper, dev, lead));
    teardown(&env, daemon, &pids);
}

// ------------------------------------- channels, reports, wires and wait

fn channels_reports_wires_and_wait() {
    let env = Env::new();
    let mut team = String::from(
        "[workspace]\nroot = \"lead\"\n\n\
         [[channel]]\nname = \"review\"\n\n\
         [[wire]]\nfrom = \"dev\"\nto = \"reviewer\"\nprompt = \"Review this:\"\n\n",
    );
    team.push_str(&agent_entry("lead", &[], ""));
    team.push_str(&agent_entry(
        "dev",
        &[],
        "can_send = [\"review\"]\nlisten = [\"review\"]",
    ));
    team.push_str(&agent_entry("reviewer", &[], "listen = [\"review\"]"));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    for name in ["lead", "dev", "reviewer"] {
        await_agent(&env, &mut client, name, "idle", |agent| {
            agent.state == pondlet_core::AgentState::Idle
        });
    }

    // A channel: every listener but the sender.
    let mut dev = as_agent(&env, "dev");
    let sent: pondlet::protocol::SendData = dev
        .call(&Request::Send {
            dir: None,
            agent: "#review".into(),
            text: "- please look at parser.rs".into(),
        })
        .unwrap();
    let to: Vec<&str> = sent.recipients.iter().map(|r| r.agent.as_str()).collect();
    assert_eq!(to, ["reviewer"]);
    await_received(
        &env,
        "reviewer",
        "[from #review · dev]\n- please look at parser.rs",
    );
    assert!(!received(&env, "dev").contains("please look"));

    // `wait` blocks until a report arrives, woken by it.
    let waiter = {
        let endpoint = env.endpoint();
        let d = dir(&env);
        std::thread::spawn(move || {
            let mut client = Client::connect(&endpoint, None).unwrap();
            let started = Instant::now();
            let data: pondlet::protocol::WaitData = client
                .call(&Request::Wait {
                    dir: d,
                    agents: vec!["dev".into()],
                    timeout_ms: 600_000,
                })
                .unwrap();
            (data, started.elapsed())
        })
    };
    std::thread::sleep(Duration::from_millis(500));
    let reported_at = Instant::now();
    ctl(&env, "dev", "report - built the parser; 14 tests pass");
    let result = env.wait_file("dev.report");
    assert!(result.starts_with("0\n"), "{result}");
    let (waited, _) = waiter.join().unwrap();
    assert!(!waited.timed_out);
    assert_eq!(waited.reports[0].text, "- built the parser; 14 tests pass");
    assert!(reported_at.elapsed() < SLOW);

    // The report goes to the parent as [report from dev]; the wire carries
    // it to the reviewer after its prompt.
    await_received(
        &env,
        "lead",
        "[report from dev]\n- built the parser; 14 tests pass",
    );
    await_received(
        &env,
        "reviewer",
        "[wire from dev]\nReview this:\n\n- built the parser; 14 tests pass",
    );
    let reports: pondlet::protocol::ReportsData = client
        .call(&Request::Reports {
            dir: dir(&env),
            agent: Some("dev".into()),
        })
        .unwrap();
    assert_eq!(reports.reports.len(), 1);
    assert_eq!(reports.reports[0].to, "lead");

    // A turn that ends with no report has nothing to carry: the wire does
    // not fire, and the log says so.
    await_agent(&env, &mut client, "dev", "idle", |agent| {
        agent.state != pondlet_core::AgentState::Working
    });
    ctl(&env, "dev", "osc working");
    std::thread::sleep(Duration::from_millis(300));
    ctl(&env, "dev", "osc idle");
    let deadline = Instant::now() + SLOW;
    while !log_text(&env).contains("dev: wire to reviewer did not fire") {
        assert!(Instant::now() < deadline, "{}", log_text(&env));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(count(&received(&env, "reviewer"), "[wire from dev]"), 1);

    // The root has no parent: its report is for the user.
    ctl(&env, "lead", "report all done");
    env.wait_file("lead.report");
    let reports: pondlet::protocol::ReportsData = client
        .call(&Request::Reports {
            dir: dir(&env),
            agent: Some("lead".into()),
        })
        .unwrap();
    assert_eq!(reports.reports[0].to, "user");
    assert_eq!(reports.reports[0].status, "for-user");

    // A timeout is not a failure: its own exit code and JSON.
    let timed = env.run(&["wait", "--timeout", "1s", "--json"]);
    assert_eq!(timed.code, 5, "{timed:#?}");
    assert_eq!(timed.json()["timed_out"], true);
    // And the text commands read their free text as written.
    let sent = env.run(&["send", "dev", "-", "a", "list", "item", "--json"]);
    assert_eq!(sent.code, 0, "{sent:#?}");
    await_received(&env, "dev", "[from user]\n- a list item");

    drop((client, dev));
    teardown(&env, daemon, &pids);
}

// ------------------------------------------------------------------- runs

fn workflow_runs_route_and_end() {
    let env = Env::new();
    let mut team = String::from(
        "[workspace]\nroot = \"lead\"\n\n\
         [[channel]]\nname = \"tasks\"\n\n[[channel]]\nname = \"approved\"\n\n\
         [[wire]]\nfrom = \"dev\"\nto = \"reviewer\"\n\n\
         [[workflow]]\nname = \"review\"\nenter = \"#tasks\"\nfinish = \"#approved\"\nmax_rounds = 6\n\n\
         [[workflow]]\nname = \"tight\"\nenter = \"#tasks\"\nfinish = \"#approved\"\nmax_rounds = 1\n\n\
         [[workflow]]\nname = \"quick\"\nenter = \"#tasks\"\nfinish = \"#approved\"\ntimeout = \"2s\"\n\n",
    );
    team.push_str(&agent_entry("lead", &[], ""));
    team.push_str(&agent_entry("dev", &[], "listen = [\"tasks\"]"));
    team.push_str(&agent_entry("reviewer", &[], "can_send = [\"approved\"]"));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    for name in ["lead", "dev", "reviewer"] {
        await_agent(&env, &mut client, name, "idle", |agent| {
            agent.state == pondlet_core::AgentState::Idle
        });
    }
    let run_status = |client: &mut Client| -> pondlet::protocol::RunView {
        client
            .call(&Request::RunStatus {
                dir: dir(&env),
                run: None,
            })
            .unwrap()
    };
    let await_run = |client: &mut Client, state: &str| -> pondlet::protocol::RunView {
        let deadline = Instant::now() + SLOW;
        loop {
            let run = run_status(client);
            if run.state == state {
                return run;
            }
            assert!(Instant::now() < deadline, "never {state}: {run:#?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    // finished: task at #tasks → dev; dev reports → wire → reviewer;
    // reviewer approves on #approved.
    let started = env.run(&["run", "review", "fix", "the", "parser", "--json"]);
    assert_eq!(started.code, 0, "{started:#?}");
    let id = started.json()["id"].as_str().unwrap().to_owned();
    await_received(&env, "dev", "[from #tasks · user]\nfix the parser");
    ctl(&env, "dev", "report fixed; tests pass");
    await_received(&env, "reviewer", "[wire from dev]\nfixed; tests pass");
    let going = run_status(&mut client);
    assert_eq!(going.state, "running");
    assert!(going.rounds >= 2, "{going:#?}");
    let mut reviewer = as_agent(&env, "reviewer");
    let _: pondlet::protocol::SendData = reviewer
        .call(&Request::Send {
            dir: None,
            agent: "#approved".into(),
            text: "looks good".into(),
        })
        .unwrap();
    let done = await_run(&mut client, "finished");
    assert_eq!(done.id, id);
    let log = env.run(&["run", "log", &id]);
    assert_eq!(log.code, 0, "{log:#?}");
    for needle in ["started", "posted", "typed", "wire", "ended", "finished"] {
        assert!(log.stdout.contains(needle), "{needle}: {}", log.stdout);
    }
    let log_json = env.json(&["run", "log", &id]);
    assert!(log_json["records"].as_array().unwrap().len() >= 6);

    // One run at a time.
    let first = env.json(&["run", "review", "again"]);
    let second = env.run(&["run", "review", "and again", "--json"]);
    assert_eq!(second.code, 1);
    assert_eq!(second.json()["error"]["code"], "exists");
    // stopped: the agents stay; its waiting mail is dropped.
    await_received(&env, "dev", "again");
    let stopped = env.json(&["run", "stop"]);
    assert_eq!(stopped["id"], first["id"]);
    assert_eq!(stopped["state"], "stopped");

    // out-of-rounds: one round, and the wire would be the second.
    await_agent(&env, &mut client, "dev", "idle", |agent| {
        agent.state != pondlet_core::AgentState::Working && agent.inbox.undelivered == 0
    });
    let tight = env.json(&["run", "tight", "one round only"]);
    await_received(&env, "dev", "one round only");
    ctl(&env, "dev", "report second round");
    let ended = await_run(&mut client, "out-of-rounds");
    assert_eq!(ended.id, tight["id"].as_str().unwrap());
    let reviewer_view = await_agent(&env, &mut client, "reviewer", "cancelled", |agent| {
        agent
            .inbox
            .messages
            .iter()
            .any(|m| m.text.contains("second round") && m.status == "cancelled")
    });
    assert_eq!(reviewer_view.inbox.undelivered, 0);
    assert!(!received(&env, "reviewer").contains("second round"));

    // timed-out: the task waits for a busy dev past the timeout.
    settle(&env, &mut client, "dev");
    ctl(&env, "dev", "osc working");
    await_agent(&env, &mut client, "dev", "working", |agent| {
        agent.state == pondlet_core::AgentState::Working
    });
    env.json(&["run", "quick", "too slow"]);
    let ended = await_run(&mut client, "timed-out");
    assert!(
        ended.reason.as_deref().unwrap_or("").contains("timeout"),
        "{ended:?}"
    );
    ctl(&env, "dev", "osc idle");
    assert_not_received(&env, "dev", "too slow", Duration::from_millis(1500));

    // waiting on you: the root's report goes to the user, no wire routes it.
    env.json(&["run", "review", "ask the lead"]);
    ctl(
        &env,
        "lead",
        "report need a decision on the parser 解析器 rewrite before the reviewer signs off on anything else in this run",
    );
    let deadline = Instant::now() + SLOW;
    while !run_status(&mut client).waiting_on_you {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let text = env.run(&["run", "status"]);
    assert!(text.stdout.contains("waiting on you"), "{text:#?}");
    every_line_fits_columns(&env);
    // failed: an agent dies while the run goes.
    ctl(&env, "reviewer", "exit 3");
    let ended = await_run(&mut client, "failed");
    assert!(
        ended.reason.as_deref().unwrap_or("").contains("reviewer"),
        "{ended:?}"
    );

    drop((client, reviewer));
    let pids: Vec<u32> = pids.into_iter().collect();
    teardown(&env, daemon, &pids);
}

/// With a run that waits on the user (its line under the table holds a
/// long question with wide characters): every line `ls`, `status`,
/// `reports` and `run status` print into a pipe is at most `COLUMNS`
/// display cells, the lines outside the tables as much as the rows; the
/// run's line is cut after a whole word.
/// Design 6.4, the loop guard: its key is (sender, recipient, text). Two
/// workers each reporting "done" to their lead in different turns keep the
/// run going (with the guard keyed on recipient and text alone, the second
/// ended it `out-of-rounds`); the user saying the same thing twice is never
/// a loop; the same worker sending the lead the same text again is.
fn the_loop_guard_keys_on_the_sender() {
    let env = Env::new();
    let mut team = String::from(
        "[workspace]
root = \"lead\"

         [[channel]]
name = \"tasks\"

[[channel]]
name = \"approved\"

         [[workflow]]
name = \"w\"
enter = \"#tasks\"
finish = \"#approved\"
max_rounds = 20

",
    );
    team.push_str(&agent_entry("lead", &[], ""));
    team.push_str(&agent_entry("dev", &[], "listen = [\"tasks\"]"));
    team.push_str(&agent_entry("qa", &[], "listen = [\"tasks\"]"));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    for name in ["lead", "dev", "qa"] {
        await_agent(&env, &mut client, name, "idle", |agent| {
            agent.state == pondlet_core::AgentState::Idle
        });
    }
    let started = env.json(&["run", "w", "TASK-LOOP"]);
    let id = started["id"].as_str().unwrap().to_owned();
    await_received(&env, "dev", "TASK-LOOP");
    await_received(&env, "qa", "TASK-LOOP");
    settle(&env, &mut client, "dev");
    settle(&env, &mut client, "qa");

    // Two workers, the same words, in two turns of their lead.
    ctl(&env, "dev", "report done");
    await_received(
        &env,
        "lead",
        "[report from dev]
done",
    );
    settle(&env, &mut client, "lead");
    ctl(&env, "qa", "report done");
    await_received(
        &env,
        "lead",
        "[report from qa]
done",
    );
    settle(&env, &mut client, "lead");
    let going = run_now(&env, &mut client);
    assert_eq!(
        going.state, "running",
        "two senders are no loop: {going:#?}"
    );

    // The user repeats themself: never a loop.
    send(&env, &mut client, "dev", "continue");
    await_received(
        &env,
        "dev",
        "[from user]
continue",
    );
    settle(&env, &mut client, "dev");
    send(&env, &mut client, "dev", "continue");
    let deadline = Instant::now() + SLOW;
    while count(
        &received(&env, "dev"),
        "[from user]
continue",
    ) < 2
    {
        assert!(Instant::now() < deadline, "the second continue never came");
        std::thread::sleep(Duration::from_millis(50));
    }
    settle(&env, &mut client, "dev");
    let going = run_now(&env, &mut client);
    assert_eq!(going.state, "running", "the user's repeat: {going:#?}");
    // Every delivery typed is one round: two tasks, two reports, two
    // continues.
    assert_eq!(going.rounds, 6, "{going:#?}");

    // The same worker, the same words, to the same lead: a loop. *(wp23)*
    // It no longer ends the run: the message is held, and - the lead being
    // the top agent and the loop's recipient - the run waits on the person.
    ctl(&env, "dev", "report done");
    let deadline = Instant::now() + SLOW;
    let held = loop {
        let run = run_now(&env, &mut client);
        if run.waiting_on_you || run.state != "running" {
            break run;
        }
        assert!(
            Instant::now() < deadline,
            "the loop was never held: {run:#?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(held.id, id);
    assert_eq!(held.state, "running", "{held:#?}");
    let question = held.question.clone().unwrap_or_default();
    assert!(
        question.contains("loop guard")
            && question.contains("'dev'")
            && question.contains("'lead'"),
        "{question}"
    );
    assert!(question.contains("part of the loop"), "{question}");
    let loop_ = held.held.clone().expect("the held message");
    assert_eq!((loop_.from.as_str(), loop_.to.as_str()), ("dev", "lead"));
    assert_eq!(count(&received(&env, "lead"), "[report from dev]"), 1);

    drop(client);
    teardown(&env, daemon, &pids);
}

/// The waiting-mail rule (`pondlet_core::mail::MAX_WAITING`): an agent that
/// never takes its mail does not make the daemon hold more and more. Past
/// the limit the sender is refused (`refused`, naming the rule and what to
/// do), nothing is queued, a channel post reaches all its listeners or none,
/// and the daemon's log says who was refused.
fn waiting_mail_is_bounded_and_the_sender_refused() {
    let env = Env::new();
    let mut team = String::from(
        "[workspace]
name = \"full\"

[[channel]]
name = \"news\"

",
    );
    // `start=none`: it never says it is idle, so nothing is ever typed.
    team.push_str(&agent_entry("busy", &["start=none"], "listen = [\"news\"]"));
    team.push_str(&agent_entry("free", &["start=none"], "listen = [\"news\"]"));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    for index in 0..pondlet_core::mail::MAX_WAITING {
        send(&env, &mut client, "busy", &format!("message {index}"));
    }
    let refused = client
        .call::<pondlet::protocol::SendData>(&Request::Send {
            dir: dir(&env),
            agent: "busy".into(),
            text: "one too many".into(),
        })
        .unwrap_err();
    let pondlet::client::ClientError::Daemon(error) = refused else {
        panic!("{refused}");
    };
    assert_eq!(error.code, "refused", "{error:?}");
    assert!(
        error
            .message
            .starts_with("refused by the waiting-mail rule: 'busy'"),
        "{error:?}"
    );
    assert!(error.message.contains("nothing was queued"), "{error:?}");
    // All or none: `free` has room, `busy` has not, so neither gets it.
    let posted = client
        .call::<pondlet::protocol::SendData>(&Request::Send {
            dir: dir(&env),
            agent: "#news".into(),
            text: "NEWS-ITEM".into(),
        })
        .unwrap_err();
    assert!(posted.to_string().contains("waiting-mail rule"), "{posted}");
    let busy = view(&env, &mut client, "busy");
    let free = view(&env, &mut client, "free");
    assert_eq!(busy.inbox.undelivered, pondlet_core::mail::MAX_WAITING);
    assert_eq!(free.inbox.undelivered, 0, "{free:#?}");
    let log = log_text(&env);
    assert!(
        log.contains("user was refused by the waiting-mail rule"),
        "{log}"
    );
    drop(client);
    teardown(&env, daemon, &pids);
}

fn every_line_fits_columns(env: &Env) {
    use unicode_width::UnicodeWidthStr;
    for columns in [40usize, 60, 99, 150] {
        let value = columns.to_string();
        for command in [
            &["ls"][..],
            &["ls", "--all"],
            &["status"],
            &["reports"],
            &["run", "status"],
        ] {
            let ran = env.run_with(command, &[("COLUMNS", value.as_str())]);
            assert_eq!(ran.code, 0, "{command:?}: {ran:#?}");
            for line in ran.stdout.lines() {
                assert!(
                    line.width() <= columns,
                    "`{}` at COLUMNS={columns}: a line is {} wide:\n{line}\n{}",
                    command.join(" "),
                    line.width(),
                    ran.stdout
                );
            }
        }
        let ls = env.run_with(&["ls"], &[("COLUMNS", value.as_str())]);
        let lines: Vec<&str> = ls.stdout.lines().collect();
        let at = lines
            .iter()
            .position(|line| line.contains("waits on you:"))
            .unwrap_or_else(|| panic!("no run line at {columns}:\n{}", ls.stdout));
        let run = env.json(&["run", "status"]);
        let question = run["question"].as_str().unwrap_or("");
        let mut full = format!(
            "{} ({}) waits on you: {question}",
            run["id"].as_str().unwrap(),
            run["state"].as_str().unwrap(),
        );
        let mut waits = lines[at].to_owned();
        if waits.ends_with("waits on you:") {
            // Too narrow for a word beside it: the question is the next
            // line, indented.
            waits = lines[at + 1].to_owned();
            full = format!("  {question}");
        }
        let waits = waits.as_str();
        if columns < 150 {
            assert!(waits.ends_with('…'), "{waits}");
        }
        if let Some(kept) = waits.strip_suffix('…') {
            // Cut after a whole word: what follows the kept part in the
            // full line is a space or the punctuation before one.
            assert!(full.starts_with(kept), "{waits}\n{full}");
            let next = full[kept.len()..].chars().next();
            assert!(
                matches!(next, Some(' ' | ',' | ';' | ':' | '-')),
                "cut inside a word: {waits}\n{full}"
            );
        }
    }
}

/// Long names and a long report in narrow widths: every row of `ls` and
/// `reports` keeps to `COLUMNS` though the fixed columns alone are wider
/// (the row is cut after a word), and `status <agent>` shows the agent's
/// latest report whole, a path longer than the room broken across lines
/// rather than cut.
fn narrow_widths_keep_every_row_and_the_whole_report() {
    use unicode_width::UnicodeWidthStr;
    let env = Env::new();
    let mut team = String::from("[workspace]\nroot = \"coordinator-of-the-team\"\n\n");
    team.push_str(&agent_entry("coordinator-of-the-team", &[], ""));
    team.push_str(&agent_entry(
        "developer-frontend",
        &[],
        "parent = \"coordinator-of-the-team\"",
    ));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    for name in ["coordinator-of-the-team", "developer-frontend"] {
        await_agent(&env, &mut client, name, "idle", |agent| {
            agent.state == pondlet_core::AgentState::Idle
        });
    }
    let text = "need a decision on /home/someone/src/review-team/docs/design/2026-12-04-pondlet-design.md before I go on; the 解析器 tests pass and the migration waits";
    ctl(&env, "developer-frontend", &format!("report {text}"));
    env.wait_file("developer-frontend.report");
    // A message held for a busy agent: its pending line keeps its text.
    settle(&env, &mut client, "coordinator-of-the-team");
    ctl(&env, "coordinator-of-the-team", "osc working");
    await_agent(
        &env,
        &mut client,
        "coordinator-of-the-team",
        "working",
        |agent| agent.state == pondlet_core::AgentState::Working,
    );
    let sent = env.run(&[
        "send",
        "coordinator-of-the-team",
        "please review the parser change today",
    ]);
    assert_eq!(sent.code, 0, "{sent:#?}");
    let squeeze = |text: &str| text.split_whitespace().collect::<String>();
    for columns in ["40", "60"] {
        let held = env.run_with(
            &["status", "coordinator-of-the-team"],
            &[("COLUMNS", columns)],
        );
        // At least its first word, beside the prefix or on the line below
        // it: never an empty text after the colon.
        let line = held
            .stdout
            .lines()
            .find(|line| line.contains("(undelivered):"))
            .unwrap_or_else(|| panic!("no pending line:\n{}", held.stdout));
        assert!(
            !line.trim_end().ends_with(':') || held.stdout.contains("      please"),
            "COLUMNS={columns}: the pending message lost its text:\n{}",
            held.stdout
        );
        assert!(
            held.stdout.contains("please"),
            "COLUMNS={columns}:\n{}",
            held.stdout
        );
    }
    for columns in [40usize, 60] {
        let value = columns.to_string();
        for command in [
            &["ls"][..],
            &["status"],
            &["status", "developer-frontend"],
            &["status", "coordinator-of-the-team"],
            &["reports"],
        ] {
            let ran = env.run_with(command, &[("COLUMNS", value.as_str())]);
            assert_eq!(ran.code, 0, "{command:?}: {ran:#?}");
            for line in ran.stdout.lines() {
                assert!(
                    line.width() <= columns,
                    "`{}` at COLUMNS={columns}: a line is {} wide:\n{line}\n{}",
                    command.join(" "),
                    line.width(),
                    ran.stdout
                );
            }
        }
        // The detail view has the report whole.
        let detail = env.run_with(
            &["status", "developer-frontend"],
            &[("COLUMNS", value.as_str())],
        );
        assert!(
            squeeze(&detail.stdout).contains(&squeeze(text)),
            "COLUMNS={columns}: the report is not whole:\n{}",
            detail.stdout
        );
    }
    drop(client);
    teardown(&env, daemon, &pids);
}

// ------------------------------------------------- agents at run time, peek

fn agents_at_run_time_and_peek() {
    let env = Env::new();
    let mut team = String::from("[workspace]\nroot = \"lead\"\nmax_agents = 2\n\n");
    team.push_str(&agent_entry("lead", &[], ""));
    team.push_str(&agent_entry("dev", &["paste=off"], ""));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    let mut lead = as_agent(&env, "lead");

    // The root adds one below itself, like dev.
    let added: pondlet::protocol::AgentData = lead
        .call(&Request::AgentAdd {
            dir: None,
            name: "tester".into(),
            like: Some("dev".into()),
            parent: None,
            argv: Vec::new(),
        })
        .unwrap();
    assert_eq!(added.done, "added");
    assert_eq!(added.agent.parent.as_deref(), Some("lead"));
    assert!(added.agent.added && added.agent.running);
    let tester_pid = added.agent.pid.unwrap();
    env.wait_file("tester.token");
    let mut ids = BTreeMap::new();
    ids.insert("tester", tester_pid);

    // peek: what a person would read.
    let deadline = Instant::now() + SLOW;
    loop {
        let peeked = env.run(&["peek", "tester"]);
        if peeked.code == 0 && peeked.stdout.contains("READY tester") {
            assert!(!peeked.stdout.contains('\x1b'), "{peeked:#?}");
            break;
        }
        assert!(Instant::now() < deadline, "{peeked:#?}");
        std::thread::sleep(Duration::from_millis(100));
    }
    // peek is not "seen".
    ctl(&env, "tester", "osc done");
    await_agent(&env, &mut client, "tester", "done", |agent| {
        agent.state == pondlet_core::AgentState::Done
    });
    assert_eq!(env.run(&["peek", "tester"]).code, 0);
    assert_eq!(
        view(&env, &mut client, "tester").state,
        pondlet_core::AgentState::Done
    );

    // stop and start.
    let stopped = env.json(&["agent", "stop", "tester"]);
    assert_eq!(stopped["agent"]["running"], false);
    assert_gone(tester_pid);
    let restarted = env.json(&["agent", "start", "tester"]);
    assert_eq!(restarted["agent"]["running"], true);
    let restarted_pid = restarted["agent"]["pid"].as_u64().unwrap() as u32;

    // The cap: max_agents = 2.
    let second = env.json(&["agent", "add", "two", "--like", "dev"]);
    let two_pid = second["agent"]["pid"].as_u64().unwrap() as u32;
    let third = env.run(&["agent", "add", "three", "--like", "dev", "--json"]);
    assert_eq!(third.code, 1, "{third:#?}");
    assert!(
        third.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("max_agents")
    );

    // rm stops and forgets it.
    let removed = env.json(&["agent", "rm", "tester"]);
    assert_eq!(removed["done"], "removed");
    assert_gone(restarted_pid);
    let listed = env.json(&["ls"]);
    assert!(
        !listed["workspaces"][0]["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent["name"] == "tester")
    );
    let removed = env.json(&["agent", "rm", "two"]);
    assert_eq!(removed["done"], "removed");
    assert_gone(two_pid);

    drop((client, lead));
    teardown(&env, daemon, &pids);
}

// ---------------------------------------------------------------- briefings

/// Waits until a `rec` stub that says nothing at start has said it is
/// ready: control lines written before that would be taken as old.
#[track_caller]
fn await_ready(env: &Env, name: &str) {
    let deadline = Instant::now() + SLOW;
    while !printed(env, name).iter().any(|(_, note)| note == "ready") {
        assert!(Instant::now() < deadline, "{name} never said it was ready");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until `name` received `needle` and the Enter after it.
#[track_caller]
fn await_submitted(env: &Env, name: &str, needle: &str) -> String {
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

fn hook(
    client: &mut Client,
    state: pondlet_core::AgentState,
    final_message: Option<&str>,
) -> pondlet::protocol::HookData {
    let ends_turn = final_message.is_some();
    client
        .call(&Request::Hook {
            tool: "claude".into(),
            event: if ends_turn {
                "Stop"
            } else {
                "UserPromptSubmit"
            }
            .into(),
            state,
            message: None,
            final_message: final_message.map(str::to_owned),
            ends_turn,
            turn: None,
            started_ms: None,
        })
        .unwrap()
}

fn run_now(env: &Env, client: &mut Client) -> pondlet::protocol::RunView {
    client
        .call(&Request::RunStatus {
            dir: dir(env),
            run: None,
        })
        .unwrap()
}

/// Design 6.2, the briefing: it waits for the gate like any message (not
/// typed before the agent said it is idle - so never into a first-run
/// screen), it is typed alone and before a message that was already waiting,
/// it says the agent's place in the team, every start of a terminal gets one,
/// and `status` and the inbox show it. An agent with `brief = false`, or
/// with no role, gets none.
fn a_briefing_waits_for_the_gate_and_goes_first() {
    let env = Env::new();
    let mut team = String::from("[workspace]\nname = \"briefed\"\nroot = \"lead\"\n\n");
    team.push_str(&agent_entry(
        "lead",
        &[],
        "role_text = \"ROLE-lead: you lead.\"",
    ));
    team.push_str(&agent_entry(
        "dev",
        &["start=none"],
        "listen = [\"tasks\"]\ncan_send = [\"review\"]\n\
         role_text = \"ROLE-dev: you write the code.\"",
    ));
    team.push_str(&agent_entry(
        "quiet",
        &[],
        "role_text = \"ROLE-quiet\"\nbrief = false",
    ));
    team.push_str(&agent_entry("plain", &[], ""));
    team.push_str("[[channel]]\nname = \"tasks\"\n\n[[channel]]\nname = \"review\"\n");
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    await_ready(&env, "dev");

    // A message waiting before the briefing could be typed.
    let early = send(&env, &mut client, "dev", "m-early");
    // dev has said nothing about itself: the gate is closed, the briefing
    // waits with the message.
    assert_not_received(&env, "dev", "ROLE-dev", Duration::from_millis(2500));
    let waiting = view(&env, &mut client, "dev");
    assert_eq!(waiting.briefing.as_ref().unwrap().status, "undelivered");
    assert_eq!(waiting.inbox.undelivered, 2, "{waiting:#?}");
    assert!(received(&env, "dev").is_empty(), "typed ahead of the gate");
    // `status dev` with the briefing waiting: the header still counts the
    // whole workspace's running agents, and the text says it waits.
    let one: WorkspaceView = client
        .call(&Request::Status {
            dir: dir(&env),
            agent: Some("dev".to_owned()),
            seen: false,
        })
        .unwrap();
    assert_eq!(one.agents.len(), 1);
    assert_eq!(one.counts.values().sum::<usize>(), 4, "{:#?}", one.counts);
    let text = env.run(&["status", "dev"]);
    assert!(text.stdout.contains("briefing  waiting since"), "{text:#?}");
    assert!(text.stdout.contains("4 running"), "{text:#?}");

    // It says idle: the briefing is typed alone, the waiting message after.
    ctl(&env, "dev", "osc idle");
    let (text_reads, _) = delivery_reads(&env, "dev", "ROLE-dev");
    let briefing: Vec<u8> = text_reads.iter().flat_map(|(_, b)| b.clone()).collect();
    let briefing = String::from_utf8_lossy(&briefing).into_owned();
    assert!(
        briefing.starts_with("\x1b[200~[briefing from pondlet]\nROLE-dev: you write the code."),
        "{briefing:?}"
    );
    assert!(!briefing.contains("m-early"), "not alone: {briefing:?}");
    for needle in [
        "You are \"dev\" in the pondlet team \"briefed\".",
        "Your reports go to \"lead\".",
        "You listen on #tasks",
        "You may post on #review",
        "pondlet report \"<outcome, evidence, next>\"",
        "no reply is needed. Wait for your next task.",
    ] {
        assert!(briefing.contains(needle), "{needle:?} not in {briefing:?}");
    }
    let all = await_submitted(&env, "dev", "m-early");
    assert!(
        all.find("ROLE-dev").unwrap() < all.find("[from user]\nm-early").unwrap(),
        "{all:?}"
    );
    await_status(&env, &mut client, "dev", early, "delivered");
    let dev = view(&env, &mut client, "dev");
    let seen = dev.briefing.unwrap();
    assert_eq!(seen.status, "delivered", "{seen:#?}");
    let message = dev
        .inbox
        .messages
        .iter()
        .find(|message| Some(message.id) == seen.id)
        .unwrap();
    assert_eq!(
        (message.via.as_str(), message.from.as_str()),
        ("briefing", "pondlet")
    );
    let status = env.run(&["status", "dev"]);
    assert!(
        status.stdout.contains("briefing") && status.stdout.contains("briefed"),
        "{status:#?}"
    );

    // The lead is told who works under it.
    let lead = await_submitted(&env, "lead", "ROLE-lead: you lead.");
    assert!(lead.contains("Working under you:"), "{lead:?}");
    assert!(lead.contains("\"dev\""), "{lead:?}");
    assert!(lead.contains("Your reports go to the user."), "{lead:?}");

    // brief = false, and no role: nothing typed, and status says why.
    settle(&env, &mut client, "quiet");
    settle(&env, &mut client, "plain");
    assert!(!received(&env, "quiet").contains("briefing"));
    assert!(!received(&env, "plain").contains("briefing"));
    assert_eq!(
        view(&env, &mut client, "quiet").briefing.unwrap().status,
        "off"
    );
    assert_eq!(
        view(&env, &mut client, "plain").briefing.unwrap().status,
        "no-role"
    );

    // A new process remembers nothing: every start is briefed again.
    settle(&env, &mut client, "lead");
    let before = count(&received(&env, "lead"), "[briefing from pondlet]");
    assert_eq!(before, 1);
    env.json(&["agent", "stop", "lead"]);
    let started = env.json(&["agent", "start", "lead"]);
    let restarted = started["agent"]["pid"].as_u64().unwrap() as u32;
    let deadline = Instant::now() + SLOW;
    while count(&received(&env, "lead"), "[briefing from pondlet]") < 2 {
        assert!(Instant::now() < deadline, "the restart was not briefed");
        std::thread::sleep(Duration::from_millis(50));
    }

    drop(client);
    let mut pids = pids;
    pids.push(restarted);
    teardown(&env, daemon, &pids);
}

/// Design 6.2, the briefing is no run's business: a run's task waits in
/// the agent's inbox when its briefing is typed - the briefing counts no
/// round, does not make the agent the run's holder, is not in the run log,
/// and the end of the turn spent on it logs no skipped wire in the run.
/// (Without the rule, the briefing's delivery counts the run's waiting task
/// as a round, and the task's own delivery repeats it: the loop guard ends
/// the run.)
fn a_briefing_is_no_runs_business() {
    let env = Env::new();
    let mut team = String::from("[workspace]\nname = \"runs\"\n\n");
    team.push_str(&agent_entry(
        "dev",
        &["start=none"],
        "listen = [\"tasks\"]\ncan_send = [\"done\"]\nrole_text = \"ROLE-dev\"",
    ));
    team.push_str(&agent_entry("rev", &[], "listen = [\"done\"]"));
    team.push_str(
        "[[channel]]\nname = \"tasks\"\n\n[[channel]]\nname = \"done\"\n\n\
         [[wire]]\nfrom = \"dev\"\nto = \"rev\"\n\n\
         [[workflow]]\nname = \"w\"\nenter = \"#tasks\"\nfinish = \"#done\"\nmax_rounds = 5\n",
    );
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    await_ready(&env, "dev");
    env.json(&["run", "w", "TASK-ONE"]);
    ctl(&env, "dev", "osc idle");
    await_submitted(&env, "dev", "ROLE-dev");
    // The task follows in its own delivery, after the briefing's turn.
    await_submitted(&env, "dev", "TASK-ONE");
    settle(&env, &mut client, "dev");
    let run = run_now(&env, &mut client);
    assert_eq!(run.state, "running", "{run:#?}");
    assert_eq!(run.rounds, 1, "only the task is a round: {run:#?}");
    assert_eq!(run.holder.as_deref(), Some("dev"));
    let log = env.json(&["run", "log"]);
    let records = log["records"].as_array().unwrap();
    let text = serde_json::to_string(records).unwrap();
    assert!(!text.contains("ROLE-dev"), "{text}");
    assert!(!text.contains("briefing"), "{text}");
    // Two turns ended without a report (the briefing's, the task's); only
    // the task's is the run's business.
    let skipped = records
        .iter()
        .filter(|record| record["kind"] == "wire-skipped")
        .count();
    assert_eq!(skipped, 1, "{records:#?}");
    let delivered = records
        .iter()
        .filter(|record| record["kind"] == "delivered")
        .count();
    assert_eq!(delivered, 1, "{records:#?}");
    drop(client);
    teardown(&env, daemon, &pids);
}

/// Design 6.2: the turn an agent spends on its briefing fires no wire, even
/// for an agent whose hooks speak and whose turn-end hook carries a final
/// message - which, in any other turn, its wire carries (checked right
/// after, so the hook path is live).
fn the_briefing_turn_fires_no_wire() {
    let env = Env::new();
    let mut team = String::from("[workspace]\nname = \"wires\"\n\n");
    team.push_str(&agent_entry(
        "dev",
        &["confirm=no"],
        "role_text = \"ROLE-dev\"",
    ));
    team.push_str(&agent_entry("rev", &[], ""));
    team.push_str("[[wire]]\nfrom = \"dev\"\nto = \"rev\"\n");
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    await_submitted(&env, "dev", "ROLE-dev");
    let mut dev = as_agent(&env, "dev");
    // Its CLI's hooks: the briefing's turn begins and ends, with a final
    // message.
    hook(&mut dev, pondlet_core::AgentState::Working, None);
    hook(
        &mut dev,
        pondlet_core::AgentState::Done,
        Some("FINAL-OF-BRIEFING"),
    );
    let briefing_id = view(&env, &mut client, "dev").briefing.unwrap().id.unwrap();
    await_status(&env, &mut client, "dev", briefing_id, "delivered");

    // An ordinary turn: its final message goes down the wire.
    send(&env, &mut client, "dev", "TASK-ONE");
    await_submitted(&env, "dev", "TASK-ONE");
    hook(&mut dev, pondlet_core::AgentState::Working, None);
    hook(
        &mut dev,
        pondlet_core::AgentState::Done,
        Some("FINAL-OF-TASK"),
    );
    await_submitted(&env, "rev", "[wire from dev]\nFINAL-OF-TASK");
    let rev = received(&env, "rev");
    assert!(!rev.contains("FINAL-OF-BRIEFING"), "{rev:?}");
    assert_eq!(count(&rev, "[wire from dev]"), 1, "{rev:?}");
    assert!(log_text(&env).contains("dev: its briefing turn ended; nothing carried"));
    drop((client, dev));
    teardown(&env, daemon, &pids);
}

/// Design 6.2: a `pondlet report` made in the briefing turn answers the
/// briefing, not a task: it goes nowhere - not to the parent, not down a
/// wire, not to a `wait` - and no report is recorded. A report in the next
/// turn goes everywhere it should (so the path is live).
fn a_report_in_the_briefing_turn_goes_nowhere() {
    let env = Env::new();
    let mut team = String::from("[workspace]\nname = \"acks\"\nroot = \"lead\"\n\n");
    team.push_str(&agent_entry("lead", &[], ""));
    team.push_str(&agent_entry(
        "dev",
        &["start=none"],
        "role_text = \"ROLE-dev\"",
    ));
    team.push_str(&agent_entry("rev", &[], ""));
    team.push_str("[[wire]]\nfrom = \"dev\"\nto = \"rev\"\nprompt = \"Review:\"\n");
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    await_ready(&env, "dev");
    // dev stays in the turn the briefing starts until told.
    ctl(&env, "dev", "hold");
    ctl(&env, "dev", "osc idle");
    await_submitted(&env, "dev", "ROLE-dev");

    // The lead waits for dev's reports meanwhile.
    let waiter = {
        let token = env.wait_file("lead.token");
        let endpoint = env.endpoint();
        std::thread::spawn(move || {
            let mut lead = Client::connect(&endpoint, Some(token.trim())).unwrap();
            let data: pondlet::protocol::WaitData = lead
                .call(&Request::Wait {
                    dir: None,
                    agents: vec!["dev".into()],
                    timeout_ms: 4000,
                })
                .unwrap();
            data
        })
    };
    std::thread::sleep(Duration::from_millis(300));
    ctl(&env, "dev", "report ACK-BRIEFING");
    let result = env.wait_file("dev.report");
    assert!(result.starts_with("0\n"), "{result}");
    let waited = waiter.join().unwrap();
    assert!(
        waited.timed_out,
        "wait returned for the briefing's report: {waited:#?}"
    );
    let reports: pondlet::protocol::ReportsData = client
        .call(&Request::Reports {
            dir: dir(&env),
            agent: None,
        })
        .unwrap();
    assert!(reports.reports.is_empty(), "{reports:#?}");
    assert_not_received(&env, "lead", "ACK-BRIEFING", Duration::from_millis(1500));
    assert!(!received(&env, "rev").contains("ACK-BRIEFING"));
    assert!(log_text(&env).contains("taken as the briefing's acknowledgement"));
    let briefing_id = view(&env, &mut client, "dev").briefing.unwrap().id.unwrap();
    await_status(&env, &mut client, "dev", briefing_id, "delivered");

    // The briefing turn ends; a task, and a report in its turn.
    ctl(&env, "dev", "osc idle");
    send(&env, &mut client, "dev", "TASK-ONE");
    await_submitted(&env, "dev", "TASK-ONE");
    std::fs::remove_file(env.ws.join("dev.report")).unwrap();
    ctl(&env, "dev", "report REAL-REPORT");
    env.wait_file("dev.report");
    await_submitted(&env, "lead", "[report from dev]\nREAL-REPORT");
    await_submitted(&env, "rev", "[wire from dev]\nReview:\n\nREAL-REPORT");
    let reports: pondlet::protocol::ReportsData = client
        .call(&Request::Reports {
            dir: dir(&env),
            agent: None,
        })
        .unwrap();
    assert_eq!(reports.reports.len(), 1, "{reports:#?}");
    drop(client);
    teardown(&env, daemon, &pids);
}

/// The daemon's `PATH` with every folder that holds a `pondlet` removed.
fn path_entries_without_pondlet() -> Vec<std::path::PathBuf> {
    let names = [
        "pondlet",
        "pondlet.exe",
        "pondlet.cmd",
        "pondlet.bat",
        "pondlet.com",
    ];
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| !names.iter().any(|name| dir.join(name).is_file()))
        .collect()
}

/// Ups a one-agent team whose daemon is started with `PATH = daemon_path`;
/// the stub runs a bare `pondlet report` (found on its own `PATH` or not at
/// all), which must work. Answers the agent's `PONDLET_BIN` and `PATH` as
/// it saw them, after stopping everything.
fn agent_path_with(daemon_path: &std::ffi::OsStr) -> (std::path::PathBuf, String) {
    let env = Env::new();
    let mut argv = stub_argv("rec");
    argv[3] = "pondlet".to_owned();
    env.write_team(&format!(
        "[workspace]\nname = \"path\"\n\n[[agent]]\nname = \"dev\"\nrun = {}\n",
        support::toml_argv(&argv)
    ));
    let up = env.run_with(
        &["up", "--json"],
        &[("PATH", &daemon_path.to_string_lossy())],
    );
    assert_eq!(up.code, 0, "{up:#?}");
    let daemon = env.daemon_pid().unwrap();
    let pids: Vec<u32> = up.json()["workspace"]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|agent| agent["pid"].as_u64())
        .map(|pid| pid as u32)
        .collect();
    let mut client = user(&env);
    await_agent(&env, &mut client, "dev", "idle", |agent| {
        agent.state == pondlet_core::AgentState::Idle
    });
    // First what a user sees: the report works.
    ctl(&env, "dev", "report found it");
    let result = env.wait_file("dev.report");
    assert!(result.starts_with("0\n"), "{result}");
    let reports: pondlet::protocol::ReportsData = client
        .call(&Request::Reports {
            dir: dir(&env),
            agent: Some("dev".into()),
        })
        .unwrap();
    assert_eq!(reports.reports[0].text, "found it");
    // Then why.
    ctl(&env, "dev", "env");
    let seen = env.wait_file("dev.env");
    let mut lines = seen.lines();
    let bin = std::path::PathBuf::from(lines.next().unwrap());
    let agent_path = lines.next().unwrap_or_default().to_owned();
    assert_eq!(
        pondlet_core::paths::canonical(&bin).unwrap(),
        pondlet_core::paths::canonical(&support::pondlet_exe()).unwrap(),
        "PONDLET_BIN is the daemon's own executable: {seen}"
    );
    drop(client);
    teardown(&env, daemon, &pids);
    (bin, agent_path)
}

fn same_folder(a: &std::path::Path, b: &std::path::Path) -> bool {
    pondlet_core::paths::canonical(a).unwrap() == pondlet_core::paths::canonical(b).unwrap()
}

/// Design 6.2, finding pondlet, case 2: a daemon whose own `PATH` has no
/// pondlet in it starts an agent that runs `pondlet report` by name - and it
/// works with the daemon's own build, its folder put first on the agent's
/// `PATH`.
fn an_agent_finds_pondlet_without_it_on_the_path() {
    let exe = support::pondlet_exe();
    let folder = exe.parent().unwrap().to_path_buf();
    let path = std::env::join_paths(path_entries_without_pondlet()).unwrap();
    let (_, agent_path) = agent_path_with(&path);
    let entries: Vec<_> = std::env::split_paths(&agent_path).collect();
    assert!(same_folder(&entries[0], &folder), "{agent_path}");
    // The rest is the daemon's PATH, in its order.
    let rest = std::env::join_paths(&entries[1..]).unwrap();
    assert_eq!(rest, path, "{agent_path}");
}

/// Case 1: a `PATH` that already finds this very pondlet first is passed to
/// the agent byte for byte - no folder moved ahead, nothing duplicated.
fn a_path_that_finds_this_pondlet_is_left_alone() {
    let exe = support::pondlet_exe();
    let folder = exe.parent().unwrap().to_path_buf();
    let mut entries = path_entries_without_pondlet();
    // Not first: the daemon's folder in the middle of the user's own order.
    let at = entries.len().min(2);
    entries.insert(at, folder);
    let path = std::env::join_paths(&entries).unwrap();
    let (_, agent_path) = agent_path_with(&path);
    assert_eq!(
        agent_path,
        path.to_string_lossy(),
        "passed through unchanged"
    );
}

/// Case 3: a `PATH` where another `pondlet` comes first gets the daemon's
/// folder ahead of it, so the agent runs the daemon's build.
fn another_pondlet_first_is_overtaken() {
    let exe = support::pondlet_exe();
    let folder = exe.parent().unwrap().to_path_buf();
    let other = tempfile::tempdir().unwrap();
    // Another build: a copy of the program, so that it would run (and
    // report against the wrong daemon if it were found first).
    let name = exe.file_name().unwrap();
    std::fs::copy(&exe, other.path().join(name)).unwrap();
    let mut entries = vec![other.path().to_path_buf()];
    entries.extend(path_entries_without_pondlet());
    entries.push(folder.clone());
    let path = std::env::join_paths(&entries).unwrap();
    let (_, agent_path) = agent_path_with(&path);
    let seen: Vec<_> = std::env::split_paths(&agent_path).collect();
    assert!(same_folder(&seen[0], &folder), "{agent_path}");
    assert!(same_folder(&seen[1], other.path()), "{agent_path}");
}

// ------------------------------------------- runs: who starts, who reads

/// *(security review, 2026-12-05)* Starting a run posts its task on the
/// workflow's `enter`, so an agent needs the right to send there, as
/// `send #<enter>` decides it: a privileged agent with an empty `can_send`
/// is refused by the can_send rule (it used to have its text typed into
/// every listener). And `run log` / `run status` give an agent only the
/// reports and messages the `reports` rule lets it read: not a sibling's,
/// not its parent's, not the user's.
fn a_run_needs_the_right_to_send_on_enter_and_its_log_keeps_the_report_rule() {
    let env = Env::new();
    let mut team = String::from(
        "[workspace]\nroot = \"lead\"\n\n\
         [[channel]]\nname = \"review\"\n\n[[channel]]\nname = \"done\"\n\n\
         [[workflow]]\nname = \"w\"\nenter = \"#review\"\nfinish = \"#done\"\n\n",
    );
    team.push_str(&agent_entry("lead", &[], ""));
    team.push_str(&agent_entry(
        "dev",
        &[],
        "privileged = true\ncan_send = [\"review\"]",
    ));
    team.push_str(&agent_entry("helper", &[], "parent = \"dev\""));
    team.push_str(&agent_entry("reviewer", &[], "listen = [\"review\"]"));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    for name in ["lead", "dev", "helper", "reviewer"] {
        await_agent(&env, &mut client, name, "idle", |agent| {
            agent.state == pondlet_core::AgentState::Idle
        });
    }
    let mut lead = as_agent(&env, "lead");
    let mut dev = as_agent(&env, "dev");
    let mut helper = as_agent(&env, "helper");
    let mut reviewer = as_agent(&env, "reviewer");
    let start = |task: &str| Request::RunStart {
        dir: None,
        workflow: "w".into(),
        task: task.into(),
    };

    // The root is privileged, but #review is not in its can_send.
    let refused = lead
        .request(&start("typed into the reviewer"))
        .unwrap_err()
        .to_string();
    assert!(
        refused.starts_with("refused:") && refused.contains("can_send rule"),
        "{refused}"
    );
    assert!(refused.contains("posts its task on #review"), "{refused}");
    assert!(
        log_text(&env)
            .lines()
            .any(|line| line.contains("/lead by the can_send rule")),
        "{}",
        log_text(&env)
    );
    assert!(!received(&env, "reviewer").contains("typed into the reviewer"));
    let none = client
        .request(&Request::RunStatus {
            dir: dir(&env),
            run: None,
        })
        .unwrap_err()
        .to_string();
    assert!(none.contains("no run has been started"), "{none}");

    // A privileged agent that may send on #review starts it.
    let run: pondlet::protocol::RunView = dev.call(&start("review the parser")).unwrap();
    assert_eq!(run.by, "dev");
    await_received(&env, "reviewer", "review the parser");

    // Reports in the run: helper's goes to dev, reviewer's to lead, and
    // lead's (the root's) to the user, where the run waits on it.
    let report = |client: &mut Client, text: &str| {
        let _: pondlet::protocol::ReportData = client
            .call(&Request::Report {
                text: text.into(),
                blocked: false,
            })
            .unwrap();
    };
    report(&mut helper, "helper-note-7341");
    report(&mut reviewer, "reviewer-secret-5518");
    report(&mut lead, "lead-to-user-9902");

    let log = |client: &mut Client| -> (String, pondlet::protocol::RunView) {
        let data: pondlet::protocol::RunLogData = client
            .call(&Request::RunLog {
                dir: None,
                run: None,
            })
            .unwrap();
        (serde_json::to_string(&data.records).unwrap(), data.run)
    };
    let status = |client: &mut Client| -> pondlet::protocol::RunView {
        client
            .call(&Request::RunStatus {
                dir: None,
                run: None,
            })
            .unwrap()
    };
    // The user reads everything.
    let all: pondlet::protocol::RunLogData = client
        .call(&Request::RunLog {
            dir: dir(&env),
            run: None,
        })
        .unwrap();
    let all = serde_json::to_string(&all.records).unwrap();
    for text in [
        "helper-note-7341",
        "reviewer-secret-5518",
        "lead-to-user-9902",
        "review the parser",
    ] {
        assert!(all.contains(text), "the user's log lacks {text}: {all}");
    }
    // dev: its own post and helper's report (below it); not its sibling's
    // nor its parent's.
    let (seen, view) = log(&mut dev);
    assert!(seen.contains("helper-note-7341"), "{seen}");
    assert!(seen.contains("review the parser"), "{seen}");
    assert!(!seen.contains("reviewer-secret-5518"), "{seen}");
    assert!(!seen.contains("lead-to-user-9902"), "{seen}");
    for view in [view, status(&mut dev)] {
        let question = view.question.clone().unwrap_or_default();
        assert!(view.waiting_on_you, "{view:#?}");
        assert!(!question.contains("lead-to-user-9902"), "{question}");
        assert!(question.contains("lead reported to the user"), "{question}");
    }
    // reviewer: its own report and the task it listens for; not helper's
    // (not below it) nor the root's.
    let (seen, _) = log(&mut reviewer);
    assert!(seen.contains("reviewer-secret-5518"), "{seen}");
    assert!(seen.contains("review the parser"), "{seen}");
    assert!(!seen.contains("helper-note-7341"), "{seen}");
    assert!(!seen.contains("lead-to-user-9902"), "{seen}");
    // helper: its own only.
    let (seen, _) = log(&mut helper);
    assert!(seen.contains("helper-note-7341"), "{seen}");
    assert!(!seen.contains("reviewer-secret-5518"), "{seen}");
    // lead, the root: every agent is below it.
    let (seen, view) = log(&mut lead);
    for text in [
        "helper-note-7341",
        "reviewer-secret-5518",
        "lead-to-user-9902",
    ] {
        assert!(seen.contains(text), "lead's log lacks {text}: {seen}");
    }
    assert!(
        view.question
            .unwrap_or_default()
            .contains("lead-to-user-9902")
    );

    drop((lead, dev, helper, reviewer, client));
    teardown(&env, daemon, &pids);
}

/// What reached a recording stub's menu (an Enter or a line break), if
/// anything.
fn menu_hits(env: &Env, name: &str) -> String {
    std::fs::read_to_string(env.ws.join(format!("{name}.menu"))).unwrap_or_default()
}

/// *(step 17)* Enter is pressed only once the agent's screen shows the
/// text (design 6.2, step 4).
///
/// - E: an agent that opens on a menu whose default is destructive (Codex's
///   "Update now") - one that says it is idle (a hook could), one that says
///   nothing (`deliver = "unconfirmed"`). The text is typed; it never shows;
///   no Enter and no line break reaches the menu; the person is told; nothing
///   else is typed until it is resolved - by someone typing, or by its end.
/// - F: a program that reads its input 1.5 s late and, like Codex on
///   Windows, takes an Enter read within 120 ms of other input as a line
///   break: the Enter waits for the text on its screen, so it submits.
/// - A program slower than the bound: the person is told, and when its
///   screen shows the text later, with nobody having typed, Enter is
///   pressed then.
fn enter_waits_for_the_text_on_the_screen() {
    let env = Env::new();
    let mut team = String::new();
    team.push_str(&agent_entry("menuosc", &["menu=on"], ""));
    team.push_str(&agent_entry(
        "menuplain",
        &["menu=on", "start=none"],
        "deliver = \"unconfirmed\"",
    ));
    team.push_str(&agent_entry("late", &["late=1500", "burst=120"], ""));
    team.push_str(&agent_entry("slow", &["late=12000"], ""));
    env.write_team(&team);
    let (daemon, pids) = up(&env);
    let mut client = user(&env);
    for name in ["menuosc", "late", "slow"] {
        await_agent(&env, &mut client, name, "idle by osc", |agent| {
            agent.state == pondlet_core::AgentState::Idle
                && agent.source == pondlet_core::Source::Osc
        });
    }
    env.wait_file("menuplain.token");

    // E: typed, never shown, so never submitted; the person is told.
    let first = send(
        &env,
        &mut client,
        "menuosc",
        "Reply with the single word ONE",
    );
    let plain = send(
        &env,
        &mut client,
        "menuplain",
        "Reply with the single word TWO",
    );
    for name in ["menuosc", "menuplain"] {
        let stuck = await_agent(&env, &mut client, name, "the person told", |agent| {
            agent.attention.is_some()
        });
        let told = stuck.attention.unwrap();
        assert!(
            told.starts_with("typed, not sent: its screen did not show the text"),
            "{told}"
        );
        assert!(told.contains(&format!("pondlet attach {name}")), "{told}");
        assert_eq!(stuck.delivery.as_deref(), Some(told.as_str()), "{name}");
        assert_eq!(
            menu_hits(&env, name),
            "",
            "{name}: an Enter or a line break reached the menu"
        );
        assert!(
            !received(&env, name).contains('\r'),
            "{name}: {:?}",
            received(&env, name)
        );
    }
    let listed = env.run(&["ls"]).stdout;
    assert!(listed.contains("needs you: typed, not sent"), "{listed}");
    let shown = env.run(&["status", "menuosc"]).stdout;
    assert!(shown.contains("needs you"), "{shown}");
    assert!(log_text(&env).contains("its screen did not show the end of the text"));
    assert_eq!(
        message_status(&env, &mut client, "menuosc", first),
        "typing"
    );

    // Nothing else is typed into it meanwhile.
    send(&env, &mut client, "menuosc", "m-second");
    assert_not_received(&env, "menuosc", "m-second", Duration::from_millis(2500));
    assert_eq!(menu_hits(&env, "menuosc"), "");

    // The person types into it (a key the menu does not show): it is
    // theirs, never typed again; the gate is the gate again.
    client
        .request(&Request::SendRaw {
            dir: dir(&env),
            agent: "menuosc".into(),
            data: pondlet::util::b64_encode(b"2"),
        })
        .unwrap();
    await_status(&env, &mut client, "menuosc", first, "unconfirmed");
    let after = view(&env, &mut client, "menuosc");
    assert!(after.attention.is_none(), "{after:#?}");
    ctl(&env, "menuosc", "osc idle");
    await_received(&env, "menuosc", "m-second");
    assert_eq!(count(&received(&env, "menuosc"), "ONE"), 1, "typed twice");

    // The other ends with its message still unsent: undelivered.
    ctl(&env, "menuplain", "exit 0");
    await_status(&env, &mut client, "menuplain", plain, "undelivered");
    assert_eq!(menu_hits(&env, "menuplain"), "");

    // F: read late, an early Enter would be a line break; it submits.
    let late = send(
        &env,
        &mut client,
        "late",
        "Reply with the single word THREE",
    );
    await_status(&env, &mut client, "late", late, "delivered");
    let bytes = std::fs::read_to_string(env.ws.join("late.bytes")).unwrap_or_default();
    assert!(
        !bytes.contains("newline"),
        "the Enter became a line break: {bytes}"
    );

    // Slower than the bound: told, then Enter once it shows.
    let slow = send(&env, &mut client, "slow", "Reply with the single word FOUR");
    await_agent(&env, &mut client, "slow", "the person told", |agent| {
        agent.attention.is_some()
    });
    // It reads 12 s late, so it also says `working` too late to confirm:
    // what counts is that Enter was pressed once the text showed, and
    // reached it.
    let deadline = Instant::now() + SLOW;
    while !log_text(&env).contains("the text showed late; Enter pressed") {
        assert!(
            Instant::now() < deadline,
            "Enter never pressed: {}",
            log_text(&env)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    await_received(&env, "slow", "\r");
    let slow_view = view(&env, &mut client, "slow");
    assert!(slow_view.attention.is_none(), "{slow_view:#?}");
    assert_ne!(message_status(&env, &mut client, "slow", slow), "typing");

    teardown(&env, daemon, &pids);
}
