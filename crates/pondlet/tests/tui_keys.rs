//! What keys and clicks do in the TUI, without a terminal: the model's
//! answers (design 6.5). Selecting an agent is a person looking at it and
//! sends `seen`; listing does not. Destructive actions ask and say what
//! will happen; Esc, n and q cancel with a "cancelled" flash. Every border
//! label is a button that does what its key does. *(polish)* A list longer
//! than its box scrolls: the selection stays in view, PgUp / PgDn move a
//! page, Home / End the ends, and the `↓ N more` label scrolls; a box offers
//! only what can be done now; Ctrl-C quits and puts the terminal back.

use pondlet::layout;
use pondlet::protocol::{AgentView, Inbox, RunView, WorkspaceView};
use pondlet::tui::glyphs::Glyphs;
use pondlet::tui::input::Key;
use pondlet::tui::model::{Act, Daemon, Data, Effect, Extra, Here, Job, Mode, Sel, Ui};
use pondlet::tui::view;
use pondlet_core::state::WorkspaceState;
use pondlet_core::{AgentState, Source};

fn agent(name: &str, parent: Option<&str>, running: bool) -> AgentView {
    AgentView {
        name: name.into(),
        parent: parent.map(str::to_owned),
        privileged: parent.is_none(),
        running,
        pid: running.then_some(100),
        terminal: running.then(|| "t-1".to_owned()),
        argv: vec!["x".into()],
        state: AgentState::Idle,
        source: Source::Osc,
        message: None,
        since_ms: Some(0),
        bracketed_paste: false,
        last_output_ms: None,
        inbox: Inbox::default(),
        delivery: None,
        attention: None,
        added: false,
        last_report: None,
        exit: None,
        note: None,
        hooks: None,
        briefing: None,
    }
}

fn data() -> Data {
    let mut data = Data::new(
        "pipe".into(),
        Here {
            dir: "/w".into(),
            name: "w".into(),
            team: true,
        },
    );
    data.now_ms = 1_000_000;
    data.daemon = Daemon::Up {
        pid: 1,
        version: "v".into(),
    };
    data.workspaces = vec![WorkspaceView {
        id: "ws-1".into(),
        name: "w".into(),
        dir: "/w".into(),
        root: Some("lead".into()),
        state: WorkspaceState::Idle,
        counts: Default::default(),
        agents: vec![
            agent("lead", None, true),
            agent("worker", Some("lead"), true),
            agent("parked", Some("lead"), false),
        ],
        run: None,
    }];
    data
}

fn new_ui() -> Ui {
    let overview = layout::built_in().remove(0);
    Ui::new(overview, vec!["overview".into()])
}

fn g() -> Glyphs {
    Glyphs::unicode()
}

#[test]
fn listing_is_not_seeing_but_selecting_is() {
    let data = data();
    let mut ui = new_ui();
    // Drawing the list selects nothing that counts as looking.
    view::render(&data, &mut ui, 120, 30, &g(), true);
    assert_eq!(ui.sel, Some(Sel::Agent("ws-1".into(), "lead".into())));
    // Moving onto an agent is focusing it: `seen`.
    let effects = ui.key(&data, &g(), Key::Down);
    assert_eq!(
        effects,
        [Effect::Job(Job::Seen {
            dir: "/w".into(),
            agent: "worker".into()
        })]
    );
    // Moving onto the workspace row is not.
    let effects = ui.key(&data, &g(), Key::Char('g'));
    assert!(effects.is_empty(), "{effects:?}");
}

#[test]
fn destructive_actions_ask_and_esc_n_q_cancel() {
    let data = data();
    for (key, title) in [
        ('s', "stop lead?"),
        ('x', "remove lead?"),
        ('d', "down w?"),
        ('S', "stop the daemon?"),
    ] {
        for cancel in [Key::Esc, Key::Char('n'), Key::Char('q')] {
            let mut ui = new_ui();
            ui.sel = Some(Sel::Agent("ws-1".into(), "lead".into()));
            assert!(
                ui.key(&data, &g(), Key::Char(key)).is_empty(),
                "{key} acted at once"
            );
            let Mode::Confirm(confirm) = &ui.mode else {
                panic!("{key} did not ask")
            };
            assert_eq!(confirm.title, title);
            assert!(
                !confirm.body.is_empty(),
                "{key}: says nothing of what happens"
            );
            assert!(ui.key(&data, &g(), cancel.clone()).is_empty());
            assert_eq!(ui.mode, Mode::Normal);
            assert_eq!(ui.live_flash(data.now_ms).unwrap().text, "cancelled");
        }
    }
    // y does it.
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "lead".into()));
    ui.key(&data, &g(), Key::Char('s'));
    assert_eq!(
        ui.key(&data, &g(), Key::Char('y')),
        [Effect::Job(Job::AgentStop {
            dir: "/w".into(),
            agent: "lead".into()
        })]
    );
    // Starting a stopped agent does not ask.
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "parked".into()));
    assert_eq!(
        ui.key(&data, &g(), Key::Char('s')),
        [Effect::Job(Job::AgentStart {
            dir: "/w".into(),
            agent: "parked".into()
        })]
    );
}

#[test]
fn every_border_button_is_its_key() {
    let mut data = data();
    data.extra.insert(
        "ws-1".into(),
        Extra {
            channels: vec!["tasks".into()],
            workflows: vec!["review".into()],
            ..Extra::default()
        },
    );
    let mut ui = new_ui();
    let frame = view::render(&data, &mut ui, 120, 30, &g(), true);
    let buttons: Vec<String> = frame
        .hits
        .iter()
        .filter_map(|hit| match &hit.action {
            Act::Key(key) => Some(format!("{key:?}")),
            _ => None,
        })
        .collect();
    for wanted in [
        "Char('u')",
        "Char('d')",
        "Enter",
        "Char('m')",
        "Char('s')",
        "Char('x')",
        "Char('c')",
        "Char('v')",
        "Char('L')",
        "Char('?')",
        "Char('q')",
    ] {
        assert!(
            buttons.iter().any(|button| button == wanted),
            "no {wanted} button: {buttons:?}"
        );
    }
    // A click on the `q quit` button is pressing q.
    let quit = frame
        .hits
        .iter()
        .find(|hit| hit.action == Act::Key(Key::Char('q')))
        .unwrap();
    let text = frame.row_text(quit.y);
    let label: String = text
        .chars()
        .skip(usize::from(quit.x0))
        .take(usize::from(quit.x1 - quit.x0))
        .collect();
    assert_eq!(label, "q quit");
    assert_eq!(ui.act(&data, &g(), quit.action.clone()), [Effect::Quit]);
}

#[test]
fn a_message_is_one_line_and_esc_cancels_it() {
    let data = data();
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "worker".into()));
    ui.key(&data, &g(), Key::Char('m'));
    ui.paste("first line\nsecond\x1b[31m line\t!");
    let Mode::Input(line) = &ui.mode else {
        panic!()
    };
    assert_eq!(line.text, "first line second[31m line !");
    let effects = ui.key(&data, &g(), Key::Enter);
    assert_eq!(
        effects,
        [Effect::Job(Job::Send {
            dir: "/w".into(),
            to: "worker".into(),
            text: "first line second[31m line !".into()
        })]
    );
    ui.key(&data, &g(), Key::Char('m'));
    ui.key(&data, &g(), Key::Char('x'));
    assert!(ui.key(&data, &g(), Key::Esc).is_empty());
    assert_eq!(ui.live_flash(data.now_ms).unwrap().text, "cancelled");
}

#[test]
fn a_layout_too_big_for_the_window_falls_back_to_one_box() {
    let data = data();
    let wall = layout::built_in()
        .into_iter()
        .find(|layout| layout.id == "wall")
        .unwrap();
    let mut ui = Ui::new(wall, vec!["wall".into()]);
    view::render(&data, &mut ui, 120, 30, &g(), true);
    assert!(!ui.fallback);
    let frame = view::render(&data, &mut ui, 60, 12, &g(), true);
    assert!(ui.fallback, "four terminals do not fit 60x12");
    assert_eq!(frame.areas.len(), 1, "one box at a time");
    let text = frame.text(60, 12);
    assert!(text.contains("too small for wall: one box"), "{text}");
}

#[test]
fn without_a_daemon_s_starts_it() {
    let mut data = data();
    data.daemon = Daemon::NotRunning;
    data.workspaces.clear();
    let mut ui = new_ui();
    assert_eq!(
        ui.key(&data, &g(), Key::Char('S')),
        [Effect::Job(Job::StartDaemon)]
    );
    assert!(ui.key(&data, &g(), Key::Char('u')).is_empty());
    assert!(
        ui.live_flash(data.now_ms)
            .unwrap()
            .text
            .contains("S starts it")
    );
}

/// *(step 5)* The built-in top agent has no terminal: attach, message and
/// stop are explained, not sent (the daemon would answer `unsupported`).
#[test]
fn the_conductor_offers_no_attach_message_or_stop() {
    let mut data = data();
    let conductor = &mut data.workspaces[0].agents[0];
    conductor.running = false;
    conductor.pid = None;
    conductor.terminal = None;
    conductor.note = Some(format!(
        "{}, run by the daemon; no brain: reports no wire routes go to you",
        pondlet::protocol::CONDUCTOR_NOTE
    ));
    for key in [Key::Enter, Key::Char('a'), Key::Char('m'), Key::Char('s')] {
        let mut ui = new_ui();
        ui.sel = Some(Sel::Agent("ws-1".into(), "lead".into()));
        let effects = ui.key(&data, &g(), key.clone());
        assert!(effects.is_empty(), "{key:?}: {effects:?}");
        assert_eq!(ui.mode, Mode::Normal, "{key:?} opened something");
        let flash = ui.live_flash(data.now_ms).expect("no flash").text.clone();
        assert!(flash.contains("built-in top agent"), "{key:?}: {flash}");
    }
    // Its border offers none of them either.
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "lead".into()));
    let frame = view::render(&data, &mut ui, 120, 30, &g(), true);
    let text = frame.text(120, 30);
    assert!(text.contains("conductor"), "{text}");
    // The boxes (their borders and bodies), not the footer's hint, which
    // says why there are none.
    let body: Vec<&str> = text.lines().take(29).collect();
    for label in [
        "attach",
        "message└",
        "message┌",
        "stop└",
        "start└",
        "m sends",
    ] {
        for line in &body {
            assert!(
                !line.contains(label),
                "'{label}' offered for the conductor:\n{text}"
            );
        }
    }
}

/// *(step 5)* A `blocked` run is still going: R stops it and d says so.
#[test]
fn a_blocked_run_can_be_stopped() {
    let mut data = data();
    data.extra.insert(
        "ws-1".into(),
        Extra {
            run: Some(RunView {
                id: "run-1".into(),
                workflow: "w".into(),
                task: "t".into(),
                by: "user".into(),
                state: "blocked".into(),
                started_at_ms: 0,
                ended_at_ms: None,
                reason: None,
                rounds: 1,
                max_rounds: None,
                time_left_ms: None,
                holder: None,
                waiting: Vec::new(),
                waiting_on_you: true,
                enter: "#in".into(),
                finish: "#out".into(),
                question: Some("the brain gave no valid reply twice".into()),
                consulting: false,
                waiting_on: None,
                held: None,
            }),
            ..Extra::default()
        },
    );
    let mut ui = new_ui();
    ui.sel = Some(Sel::Ws("ws-1".into()));
    assert!(ui.key(&data, &g(), Key::Char('R')).is_empty());
    let Mode::Confirm(confirm) = &ui.mode else {
        panic!("R did not ask to stop the blocked run")
    };
    assert_eq!(confirm.title, "stop run-1?");
    assert_eq!(
        ui.key(&data, &g(), Key::Char('y')),
        [Effect::Job(Job::RunStop {
            dir: "/w".into(),
            run: "run-1".into()
        })]
    );
    let mut ui = new_ui();
    ui.sel = Some(Sel::Ws("ws-1".into()));
    ui.key(&data, &g(), Key::Char('d'));
    let Mode::Confirm(confirm) = &ui.mode else {
        panic!("d did not ask")
    };
    assert!(
        confirm.body.iter().any(|line| line.contains("run going")),
        "{:?}",
        confirm.body
    );
}

// --- *(polish)* --------------------------------------------------------

/// A team of a lead and 20 agents below it: far longer than the tree's box.
fn long_data() -> Data {
    let mut data = data();
    let agents = &mut data.workspaces[0].agents;
    agents.truncate(1);
    for n in 1..=20 {
        agents.push(agent(&format!("a{n:02}"), Some("lead"), true));
    }
    data
}

/// The tree's rows on screen, top to bottom (the lines with a tree glyph).
fn tree_rows(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| line.contains("├─") || line.contains("└─") || line.contains("○ lead"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_long_tree_scrolls_and_the_selection_stays_in_view() {
    let data = long_data();
    let mut ui = new_ui();
    let g = g();
    // 80×24: the tree's box is a few rows; most of the team is below.
    let frame = view::render(&data, &mut ui, 80, 24, &g, true);
    let text = frame.text(80, 24);
    let page = ui.tree_page;
    assert!((3..22).contains(&page), "page {page}:\n{text}");
    assert!(text.contains("↓ ") && text.contains(" more"), "{text}");
    assert!(!text.contains("↑ "), "nothing above yet:\n{text}");

    // PgDn moves the selection a page, and it stays on screen.
    ui.key(&data, &g, Key::Home);
    let before = ui.sel.clone();
    ui.key(&data, &g, Key::PageDown);
    assert_ne!(ui.sel, before);
    let frame = view::render(&data, &mut ui, 80, 24, &g, true);
    let text = frame.text(80, 24);
    let Some(Sel::Agent(_, name)) = ui.sel.clone() else {
        panic!("a page down from the top selects an agent: {:?}", ui.sel)
    };
    assert_eq!(name, format!("a{:02}", page - 1), "a page is {page} rows");
    assert!(
        tree_rows(&text).iter().any(|row| row.contains(&name)),
        "{name} is out of view:\n{text}"
    );

    // End: the last agent, in view; the label now says what is above.
    ui.key(&data, &g, Key::End);
    let frame = view::render(&data, &mut ui, 80, 24, &g, true);
    let text = frame.text(80, 24);
    assert_eq!(ui.sel, Some(Sel::Agent("ws-1".into(), "a20".into())));
    assert!(
        tree_rows(&text).iter().any(|row| row.contains("a20")),
        "{text}"
    );
    assert!(text.contains("↑ ") && !text.contains("↓ "), "{text}");

    // PgUp and Home go back; Home is the first row (the team).
    ui.key(&data, &g, Key::PageUp);
    let Some(Sel::Agent(_, name)) = ui.sel.clone() else {
        panic!("{:?}", ui.sel)
    };
    assert_eq!(name, format!("a{:02}", 20 - page));
    ui.key(&data, &g, Key::Home);
    assert_eq!(ui.sel, Some(Sel::Ws("ws-1".into())));
    let frame = view::render(&data, &mut ui, 80, 24, &g, true);
    assert!(frame.text(80, 24).contains("○ w") || frame.text(80, 24).contains("w "));
}

#[test]
fn the_more_label_is_a_button_that_scrolls() {
    let data = long_data();
    let mut ui = new_ui();
    let g = g();
    let frame = view::render(&data, &mut ui, 80, 24, &g, true);
    let (act, label) = frame
        .hits
        .iter()
        .find_map(|hit| match &hit.action {
            Act::Scroll(_, delta) if *delta > 0 => Some((
                hit.action.clone(),
                frame
                    .row_text(hit.y)
                    .chars()
                    .skip(usize::from(hit.x0))
                    .take(usize::from(hit.x1 - hit.x0))
                    .collect::<String>(),
            )),
            _ => None,
        })
        .expect("a `↓ N more` button");
    assert!(label.contains("↓") && label.contains("more"), "{label}");
    let before = ui.sel.clone();
    ui.act(&data, &g, act);
    assert_ne!(ui.sel, before, "the label moved the selection a page");
    let frame = view::render(&data, &mut ui, 80, 24, &g, true);
    assert!(frame.text(80, 24).contains("↑ "), "rows above now");
}

#[test]
fn an_inbox_longer_than_its_box_scrolls_and_stops_at_its_end() {
    let mut data = data();
    let worker = &mut data.workspaces[0].agents[1];
    worker.inbox.total = 30;
    worker.inbox.messages = (0..30)
        .map(|n| pondlet::protocol::MessageView {
            id: n,
            from: "lead".into(),
            text: format!("message number {n}"),
            at_ms: 0,
            status: "delivered".into(),
            via: "direct".into(),
            channel: None,
            note: None,
            run: None,
        })
        .collect();
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "worker".into()));
    let g = g();
    let text = view::render(&data, &mut ui, 80, 24, &g, true).text(80, 24);
    assert!(text.contains("message number 29"), "newest first:\n{text}");
    assert!(text.contains(" more"), "{text}");
    // Focus the inbox (tab twice: tree, terminal, inbox) and scroll far
    // past the end: it stops with the last message at the bottom.
    ui.key(&data, &g, Key::Tab);
    ui.key(&data, &g, Key::Tab);
    for _ in 0..10 {
        ui.key(&data, &g, Key::PageDown);
    }
    let text = view::render(&data, &mut ui, 80, 24, &g, true).text(80, 24);
    assert!(text.contains("message number 0"), "{text}");
    assert!(!text.contains("↓ "), "nothing below the end:\n{text}");
    // One step back up shows the row before again.
    ui.key(&data, &g, Key::Up);
    let text = view::render(&data, &mut ui, 80, 24, &g, true).text(80, 24);
    assert!(text.contains("↓ 1 more"), "{text}");
}

#[test]
fn without_a_daemon_only_what_can_be_done_is_offered() {
    let mut data = data();
    data.daemon = Daemon::NotRunning;
    data.workspaces.clear();
    let mut ui = new_ui();
    let frame = view::render(&data, &mut ui, 120, 30, &g(), true);
    let keys: Vec<String> = frame
        .hits
        .iter()
        .filter_map(|hit| match &hit.action {
            Act::Key(key) => Some(format!("{key:?}")),
            _ => None,
        })
        .collect();
    for absent in [
        "Enter",
        "Char('m')",
        "Char('s')",
        "Char('x')",
        "Char('c')",
        "Char('u')",
        "Char('d')",
        "Char('r')",
        "Char('b')",
        "Char('v')",
    ] {
        assert!(
            !keys.iter().any(|key| key == absent),
            "{absent} offered without a daemon: {keys:?}"
        );
    }
    assert!(keys.iter().any(|key| key == "Char('S')"), "{keys:?}");
    // With a daemon and nothing selected, no agent buttons either.
    let mut data = self::data();
    data.workspaces[0].agents.clear();
    let mut ui = new_ui();
    let frame = view::render(&data, &mut ui, 120, 30, &g(), true);
    let text = frame.text(120, 30);
    assert!(!text.contains("attach"), "{text}");
    assert!(!text.contains("stop└"), "{text}");
}

#[test]
fn a_confirmation_says_what_will_happen_in_the_future_tense() {
    let data = data();
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "lead".into()));
    ui.key(&data, &g(), Key::Char('s'));
    let Mode::Confirm(confirm) = &ui.mode else {
        panic!()
    };
    assert_eq!(confirm.body[0], "lead's terminal (pid 100) will be ended.");
}

#[test]
fn ctrl_c_quits_from_anywhere_and_cancels_a_dialog_first() {
    let data = data();
    let g = g();
    let mut ui = new_ui();
    assert_eq!(ui.key(&data, &g, Key::Ctrl('c')), [Effect::Quit]);
    ui.sel = Some(Sel::Agent("ws-1".into(), "lead".into()));
    ui.key(&data, &g, Key::Char('s'));
    assert!(ui.key(&data, &g, Key::Ctrl('c')).is_empty());
    assert_eq!(ui.mode, Mode::Normal);
    ui.key(&data, &g, Key::Char('m'));
    assert!(ui.key(&data, &g, Key::Ctrl('c')).is_empty());
    assert_eq!(ui.mode, Mode::Normal);
    assert_eq!(ui.key(&data, &g, Key::Ctrl('c')), [Effect::Quit]);
}

/// The real `pondlet tui` in a pseudo console, with no daemon: Ctrl-C (a
/// key in raw mode, not a signal) quits with 0, and the last bytes it wrote
/// put the terminal back - the leaving sequence, whole, at the very end.
#[test]
fn ctrl_c_in_a_terminal_quits_and_restores_it() {
    use std::time::{Duration, Instant};

    use pondlet_core::{Backend, BackendEvent, Size, TerminalSpec};
    use pondlet_term::PtyBackend;
    use pondlet_term::screen::Screen;

    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config");
    let here = temp.path().join("here");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(&here).unwrap();
    let trace = temp.path().join("trace.bin");
    let text = |path: &std::path::Path| path.to_string_lossy().into_owned();
    let backend = PtyBackend::new();
    let events = backend.events().unwrap();
    let info = backend
        .create(&TerminalSpec {
            argv: vec![env!("CARGO_BIN_EXE_pondlet").to_owned(), "tui".to_owned()],
            cwd: here.clone(),
            env: vec![
                ("PONDLET_CONFIG_DIR".to_owned(), text(&config)),
                ("PONDLET_TUI_TRACE".to_owned(), text(&trace)),
                ("PONDLET_TOKEN".to_owned(), String::new()),
                ("PONDLET_TUI_GLYPHS".to_owned(), "unicode".to_owned()),
            ],
            size: Size::new(100, 30),
        })
        .unwrap();
    let stream = backend.subscribe(&info.id).unwrap();
    let mut screen = Screen::new(100, 30);
    screen.feed(&stream.replay);
    // Generous: process creation on a loaded machine can take seconds.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !screen.rows().join("\n").contains("q quit") {
        assert!(
            Instant::now() < deadline,
            "no TUI:\n{}",
            screen.rows().join("\n")
        );
        if let Ok(chunk) = stream.recv_timeout(Duration::from_millis(200)) {
            screen.feed(&chunk);
        }
    }
    backend.send(&info.id, b"\x03").unwrap();
    let code = loop {
        assert!(Instant::now() < deadline, "Ctrl-C did not quit the TUI");
        match events.recv_timeout(Duration::from_millis(200)) {
            Ok(BackendEvent::Removed { id, exit, .. }) if id == info.id => {
                break exit.and_then(|exit| exit.code);
            }
            _ => while stream.try_recv().is_ok() {},
        }
    };
    assert_eq!(code, Some(0));
    let written = std::fs::read(&trace).unwrap();
    assert!(written.starts_with(pondlet::tui::sys::ENTER.as_bytes()));
    assert!(
        written.ends_with(pondlet::tui::sys::LEAVE.as_bytes()),
        "{:?}",
        String::from_utf8_lossy(&written[written.len().saturating_sub(120)..])
    );
    assert!(backend.shutdown(Duration::from_secs(30)));
}

/// *(polish)* The user may write to the conductor's brain while a run
/// goes: `m` opens the input, titled for the brain, and Enter sends it to
/// the conductor. With no run going, `m` says the daemon's own reason and
/// opens nothing.
#[test]
fn m_on_the_conductor_writes_to_its_brain_while_a_run_goes() {
    let mut data = data();
    let conductor = &mut data.workspaces[0].agents[0];
    conductor.running = false;
    conductor.pid = None;
    conductor.terminal = None;
    conductor.note = Some(format!(
        "{}, run by the daemon; its brain is [\"claude\", \"-p\"], asked on reports no wire \
         routes, on your messages while a run goes, and when a run stalls",
        pondlet::protocol::CONDUCTOR_NOTE
    ));
    // No run: the daemon would answer not-running; the TUI says why.
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "lead".into()));
    assert!(ui.key(&data, &g(), Key::Char('m')).is_empty());
    assert_eq!(ui.mode, Mode::Normal);
    let flash = ui.live_flash(data.now_ms).expect("no flash").text.clone();
    let (_, said) = pondlet::protocol::conductor_refusal("lead", true, false).unwrap();
    assert_eq!(flash, said);
    assert!(flash.starts_with("no run is going"), "{flash}");

    // A run going: the input opens, for the brain, and sends to it.
    data.extra.insert(
        "ws-1".into(),
        Extra {
            run: Some(RunView {
                id: "run-1".into(),
                workflow: "w".into(),
                task: "t".into(),
                by: "user".into(),
                state: "running".into(),
                started_at_ms: 0,
                ended_at_ms: None,
                reason: None,
                rounds: 1,
                max_rounds: None,
                time_left_ms: None,
                holder: None,
                waiting: Vec::new(),
                waiting_on_you: false,
                enter: "#in".into(),
                finish: "#out".into(),
                question: None,
                consulting: false,
                waiting_on: None,
                held: None,
            }),
            ..Extra::default()
        },
    );
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "lead".into()));
    // Its boxes offer the message now.
    let text = view::render(&data, &mut ui, 120, 30, &g(), true).text(120, 30);
    assert!(text.contains("message└"), "{text}");
    assert!(ui.key(&data, &g(), Key::Char('m')).is_empty());
    let Mode::Input(input) = &ui.mode else {
        panic!("m did not open the input: {:?}", ui.mode)
    };
    assert_eq!(input.title, "message to lead's brain");
    for c in "use sqlite".chars() {
        ui.key(&data, &g(), Key::Char(c));
    }
    assert_eq!(
        ui.key(&data, &g(), Key::Enter),
        [Effect::Job(Job::Send {
            dir: "/w".into(),
            to: "lead".into(),
            text: "use sqlite".into(),
        })]
    );
}

// ------------------------------------------------------------ *(step 6, mods)*

fn with_mod_actions(data: &mut Data) {
    use pondlet::mods::wire::{ActionView, ModView};
    use pondlet_core::mods::Context;
    data.extra.insert(
        "ws-1".into(),
        Extra {
            mods: vec![ModView {
                id: "tools".into(),
                name: "Tools".into(),
                version: "1.0.0".into(),
                scope: "user".into(),
                permissions: Vec::new(),
                events_on: false,
                problem: None,
                actions: vec![
                    ActionView {
                        id: "poke".into(),
                        title: "Poke the agent".into(),
                        description: None,
                        contexts: vec![Context::Agent],
                    },
                    ActionView {
                        id: "sum".into(),
                        title: "Sum up".into(),
                        description: None,
                        contexts: vec![Context::Workspace],
                    },
                    ActionView {
                        id: "later".into(),
                        title: "Only for a run".into(),
                        description: None,
                        contexts: vec![Context::Run],
                    },
                ],
                panels: Vec::new(),
                events: Vec::new(),
            }],
            ..Extra::default()
        },
    );
}

/// `M` lists the actions whose context fits the selection - an agent's on
/// an agent, the team's anywhere in it, a run's only with a run - and
/// running one is a request, never a process of the TUI's.
#[test]
fn mod_actions_are_offered_where_their_context_applies() {
    let mut data = data();
    with_mod_actions(&mut data);
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "worker".into()));
    assert!(ui.key(&data, &g(), Key::Char('M')).is_empty());
    let Mode::Pick(pick) = &ui.mode else {
        panic!("no list: {:?}", ui.mode);
    };
    let ids: Vec<&str> = pick.items.iter().map(|item| item.action.as_str()).collect();
    assert_eq!(
        ids,
        ["poke", "sum"],
        "no run: the run's action is not offered"
    );
    let effects = ui.key(&data, &g(), Key::Enter);
    assert_eq!(
        effects,
        vec![Effect::Job(Job::ModRun {
            dir: Some("/w".into()),
            mod_id: "tools".into(),
            action: "poke".into(),
            agent: Some("worker".into()),
        })]
    );
    assert_eq!(ui.mode, Mode::Normal);
    // On the team, the agent's action is not offered; Esc cancels.
    ui.sel = Some(Sel::Ws("ws-1".into()));
    ui.key(&data, &g(), Key::Char('M'));
    let Mode::Pick(pick) = &ui.mode else {
        panic!("no list");
    };
    assert_eq!(pick.items.len(), 1);
    assert!(ui.key(&data, &g(), Key::Esc).is_empty());
    assert_eq!(ui.mode, Mode::Normal);
    // No mods: it says how to get one.
    let plain = self::data();
    ui.key(&plain, &g(), Key::Char('M'));
    assert_eq!(ui.mode, Mode::Normal);
    assert!(ui.flash.as_ref().unwrap().text.contains("mod install"));
}

/// A key bound in the user's config runs its action where it applies.
#[test]
fn a_bound_key_runs_its_action() {
    let mut data = data();
    with_mod_actions(&mut data);
    data.mod_keys.insert('P', "tools/poke".into());
    let mut ui = new_ui();
    ui.sel = Some(Sel::Agent("ws-1".into(), "worker".into()));
    let effects = ui.key(&data, &g(), Key::Char('P'));
    assert!(matches!(&effects[..], [Effect::Job(Job::ModRun { action, .. })] if action == "poke"));
    ui.sel = Some(Sel::Ws("ws-1".into()));
    assert!(ui.key(&data, &g(), Key::Char('P')).is_empty());
    assert!(
        ui.flash
            .as_ref()
            .unwrap()
            .text
            .contains("does not apply here")
    );
}

/// `r` on a mod's panel (and its `r refresh` button, from anywhere)
/// refreshes it; elsewhere `r` still starts a run.
#[test]
fn r_on_a_mod_panel_refreshes_it() {
    let mut data = data();
    data.panels.insert(
        ("ws-1".into(), "tools/status".into()),
        pondlet::mods::wire::PanelView {
            mod_id: "tools".into(),
            panel: "status".into(),
            title: "Status".into(),
            ..Default::default()
        },
    );
    let found = layout::parse(
        r#"{"id":"m","name":"M","tabs":[{"id":"t","title":"t","root":
            {"type":"split","dir":"row","children":[
              {"type":"pane","panels":[{"panel":"tree"}]},
              {"type":"pane","panels":[{"panel":"tools/status"}]}]}}]}"#,
    )
    .unwrap();
    let mut ui = Ui::new(found, vec!["m".into()]);
    ui.sel = Some(Sel::Ws("ws-1".into()));
    ui.focus = 1;
    let refresh = Effect::Job(Job::ModRefresh {
        dir: Some("/w".into()),
        mod_id: "tools".into(),
        panel: "status".into(),
    });
    assert_eq!(ui.key(&data, &g(), Key::Char('r')), vec![refresh.clone()]);
    // The border's button, clicked with the tree focused.
    ui.focus = 0;
    let frame = view::render(&data, &mut ui, 120, 30, &g(), true);
    let button = frame
        .hits
        .iter()
        .find(|hit| matches!(hit.action, Act::Refresh(_)))
        .expect("an r refresh button")
        .action
        .clone();
    assert_eq!(ui.act(&data, &g(), button), vec![refresh]);
    assert_eq!(ui.focus, 1);
}
