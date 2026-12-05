//! Golden frames of the TUI (design 6.5): drawn from fixed data at 80×24,
//! 110×30 and 39×9, and compared with plain-text files a reviewer can read
//! in `tests/golden/tui/`. `PONDLET_UPDATE_GOLDEN=1` rewrites them.
//!
//! Covered: no daemon, no workspace, a workspace with no agents, a team
//! with every state and a mail badge, a confirmation dialog, an error
//! flash, a message being typed, the help, and every built-in layout's
//! every tab; *(step 5)* a team led by the built-in conductor, whose run
//! waits on you (a question, and a `blocked` brain). *(polish)* A tree too
//! long for its box (it says what is out of view, top and bottom), the
//! help over a busy layout, a confirmation that wraps, and the daemon not
//! running or lost in a layout full of panels (no button for what cannot
//! be done).

use std::collections::BTreeMap;
use std::path::PathBuf;

use pondlet::layout;
use pondlet::protocol::{
    AgentView, BoardData, Inbox, MessageView, ReportView, RunView, WorkspaceView,
};
use pondlet::tui::glyphs::Glyphs;
use pondlet::tui::input::Key;
use pondlet::tui::model::{Daemon, Data, Extra, FlashKind, Here, Preview, Sel, Ui};
use pondlet::tui::view;
use pondlet_core::state::WorkspaceState;
use pondlet_core::{AgentState, ExitStatus, RunRecord, Source};

const NOW: u64 = 1_796_385_600_000; // 2026-12-04 12:00:00 UTC
const SIZES: [(u16, u16); 3] = [(80, 24), (110, 30), (39, 9)];
const WS: &str = "ws-7qk2m9xb";
const DIR: &str = r"C:\work\review-team";

fn agent(name: &str, parent: Option<&str>, state: AgentState, source: Source) -> AgentView {
    AgentView {
        name: name.to_owned(),
        parent: parent.map(str::to_owned),
        privileged: parent.is_none(),
        running: true,
        pid: Some(4000 + name.len() as u32),
        terminal: Some(format!("t-{}", name.len())),
        argv: vec![format!("{name}-cli")],
        state,
        source,
        message: None,
        since_ms: Some(NOW - 42_000),
        bracketed_paste: true,
        last_output_ms: Some(NOW - 2_000),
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

fn team() -> WorkspaceView {
    let mut lead = agent("lead", None, AgentState::Idle, Source::Osc);
    lead.inbox.total = 3;
    let mut developer = agent("developer", Some("lead"), AgentState::Working, Source::Osc);
    developer.inbox = Inbox {
        undelivered: 2,
        unconfirmed: 1,
        total: 4,
        messages: vec![
            MessageView {
                id: 7,
                from: "lead".into(),
                text: "fix the failing test in parser.rs".into(),
                at_ms: NOW - 300_000,
                status: "delivered".into(),
                via: "direct".into(),
                channel: None,
                note: None,
                run: None,
            },
            MessageView {
                id: 9,
                from: "reviewer".into(),
                text: "a \x1b[31mred\x1b[0m line from an agent".into(),
                at_ms: NOW - 90_000,
                status: "unconfirmed".into(),
                via: "channel".into(),
                channel: Some("review".into()),
                note: None,
                run: None,
            },
            MessageView {
                id: 11,
                from: "user".into(),
                text: "also bump the version".into(),
                at_ms: NOW - 20_000,
                status: "undelivered".into(),
                via: "direct".into(),
                channel: None,
                note: None,
                run: None,
            },
        ],
    };
    developer.delivery = Some("it is working; mail waits until it says idle".into());
    let mut reviewer = agent(
        "reviewer",
        Some("lead"),
        AgentState::Blocked,
        Source::Report,
    );
    reviewer.message = Some("which database should the migration target?".into());
    let mut tester = agent(
        "tester",
        Some("developer"),
        AgentState::Done,
        Source::Report,
    );
    tester.last_report = Some(ReportView {
        id: 12,
        from: "tester".into(),
        to: "developer".into(),
        text: "- 14 tests pass; parser.rs covered".into(),
        blocked: false,
        at_ms: NOW - 60_000,
        status: "undelivered".into(),
        run: Some("run-4hx81mzq".into()),
    });
    let scout = agent("scout", Some("lead"), AgentState::Unknown, Source::Activity);
    let mut docs = agent("docs", Some("lead"), AgentState::Unknown, Source::None);
    docs.running = false;
    docs.pid = None;
    docs.exit = Some(ExitStatus {
        code: Some(1),
        signal: None,
        killed: true,
    });
    let mut counts = BTreeMap::new();
    for (state, count) in [
        (AgentState::Blocked, 1),
        (AgentState::Working, 1),
        (AgentState::Done, 1),
        (AgentState::Idle, 1),
        (AgentState::Unknown, 1),
    ] {
        counts.insert(state, count);
    }
    WorkspaceView {
        id: WS.into(),
        name: "review-team".into(),
        dir: DIR.into(),
        root: Some("lead".into()),
        state: WorkspaceState::Blocked,
        counts,
        agents: vec![lead, developer, reviewer, tester, scout, docs],
        run: None,
    }
}

fn data() -> Data {
    let mut data = Data::new(
        r"\\.\pipe\pondlet-0123456789abcdef".into(),
        Here {
            dir: DIR.into(),
            name: "review-team".into(),
            team: true,
        },
    );
    data.now_ms = NOW;
    data.utc_offset_s = 8 * 3600;
    data.daemon = Daemon::Up {
        pid: 4242,
        version: "pondlet/0.0.1".into(),
    };
    data.workspaces = vec![team()];
    let run = RunView {
        id: "run-4hx81mzq".into(),
        workflow: "review".into(),
        task: "fix the flaky test in parser.rs".into(),
        by: "user".into(),
        state: "running".into(),
        started_at_ms: NOW - 600_000,
        ended_at_ms: None,
        reason: None,
        rounds: 2,
        max_rounds: Some(6),
        time_left_ms: Some(35 * 60_000),
        holder: Some("developer".into()),
        waiting: vec!["developer".into()],
        waiting_on_you: false,
        enter: "#tasks".into(),
        finish: "#approved".into(),
        question: None,
        consulting: false,
        waiting_on: None,
        held: None,
    };
    let trail = vec![
        (
            NOW - 600_000,
            "started".to_owned(),
            "review by user: fix the flaky test in parser.rs".to_owned(),
        ),
        (
            NOW - 599_000,
            "posted".to_owned(),
            "user → #tasks: fix the flaky test in parser.rs".to_owned(),
        ),
        (
            NOW - 590_000,
            "typed".to_owned(),
            "into developer (from user)".to_owned(),
        ),
        (
            NOW - 300_000,
            "reported".to_owned(),
            "tester: - 14 tests pass; parser.rs covered".to_owned(),
        ),
        (
            NOW - 299_000,
            "wire".to_owned(),
            "developer → reviewer fired".to_owned(),
        ),
        (NOW - 120_000, "round".to_owned(), "2".to_owned()),
    ];
    let reports = vec![
        ReportView {
            id: 5,
            from: "developer".into(),
            to: "lead".into(),
            text: "parser fixed; the review is next".into(),
            blocked: false,
            at_ms: NOW - 400_000,
            status: "delivered".into(),
            run: None,
        },
        ReportView {
            id: 12,
            from: "tester".into(),
            to: "developer".into(),
            text: "- 14 tests pass; parser.rs covered".into(),
            blocked: false,
            at_ms: NOW - 60_000,
            status: "undelivered".into(),
            run: None,
        },
    ];
    data.extra.insert(
        WS.into(),
        Extra {
            run: Some(run),
            trail,
            reports,
            board: Some(BoardData {
                workspace: Some(WS.into()),
                markdown: "# Goal: ship the parser\n- [x] failing test found\n- [ ] fix reviewed\n- blocked: which database?".into(),
                updated_at: NOW - 100_000,
                by: Some("lead".into()),
            }),
            workflows: vec!["review".into()],
            channels: vec!["tasks".into(), "review".into(), "approved".into()],
            mods: Vec::new(),
        },
    );
    data.log = vec![
        "2026-12-04T11:58:00.120Z ws-7qk2m9xb/developer: started (pid 4009)".into(),
        "2026-12-04T11:58:01.004Z ws-7qk2m9xb/developer: osc idle".into(),
        "2026-12-04T11:59:12.500Z refused ws-7qk2m9xb/scout by the privilege rule: sending to 'lead'".into(),
        "2026-12-04T11:59:40.000Z run-4hx81mzq: round 2".into(),
    ];
    let screen = |lines: &[&str]| Preview {
        cols: 120,
        rows: 32,
        lines: lines.iter().map(|line| (*line).to_owned()).collect(),
        note: None,
    };
    data.previews.insert(
        (WS.into(), "developer".into()),
        screen(&[
            "> fix the failing test in parser.rs",
            "",
            "  Reading crates/parser/src/lib.rs",
            "  Running cargo test -p parser",
            "    test parse_empty ... ok",
            "    test parse_nested ... FAILED",
            "  ● Working (12s · esc to interrupt)",
        ]),
    );
    data.previews.insert(
        (WS.into(), "lead".into()),
        screen(&["> waiting for reports", "  2 agents working below me"]),
    );
    data.previews.insert(
        (WS.into(), "reviewer".into()),
        screen(&[
            "? which database should the migration target?",
            "  (postgres / sqlite)",
        ]),
    );
    data.previews.insert(
        (WS.into(), "tester".into()),
        screen(&["14 passed; 0 failed"]),
    );
    data
}

fn ui(layout_id: &str) -> Ui {
    let found = layout::built_in()
        .into_iter()
        .find(|layout| layout.id == layout_id)
        .unwrap();
    Ui::new(found, vec!["overview".into(), "runs".into(), "wall".into()])
}

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/tui")
}

/// Draws `case` at every size and compares with its golden files.
fn check(name: &str, data: &Data, make: impl Fn() -> Ui) {
    check_sized(name, |_, _| data.clone(), make);
}

/// [`check`] with data that depends on the size drawn at.
fn check_sized(name: &str, data_at: impl Fn(u16, u16) -> Data, make: impl Fn() -> Ui) {
    let update = std::env::var_os("PONDLET_UPDATE_GOLDEN").is_some();
    let mut failures = Vec::new();
    for (cols, rows) in SIZES {
        let data = &data_at(cols, rows);
        let mut ui = make();
        let frame = view::render(data, &mut ui, cols, rows, &Glyphs::unicode(), true);
        let text = frame.text(cols, rows);
        // The frame fits the terminal: no row wider, none more.
        let glyphs = Glyphs::unicode();
        assert_eq!(text.lines().count(), usize::from(rows), "{name}");
        for line in text.lines() {
            assert!(
                glyphs.width(line) <= usize::from(cols),
                "{name} at {cols}x{rows}: a row wider than the terminal: {line}"
            );
            assert!(
                !line.contains('\x1b'),
                "{name}: an escape character reached a cell"
            );
        }
        let file = golden_dir().join(format!("{name}-{cols}x{rows}.txt"));
        if update {
            std::fs::create_dir_all(golden_dir()).unwrap();
            std::fs::write(&file, &text).unwrap();
            continue;
        }
        match std::fs::read_to_string(&file) {
            Ok(golden) if golden.replace("\r\n", "\n") == text => {}
            Ok(golden) => failures.push(format!(
                "{} differs:\n--- golden\n{golden}\n--- drawn\n{text}",
                file.display()
            )),
            Err(_) => failures.push(format!(
                "{} is missing; PONDLET_UPDATE_GOLDEN=1 writes it:\n{text}",
                file.display()
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn select(ui: &mut Ui, agent: &str) {
    ui.sel = Some(Sel::Agent(WS.into(), agent.into()));
}

#[test]
fn empty_no_daemon() {
    let mut data = data();
    data.daemon = Daemon::NotRunning;
    data.workspaces.clear();
    data.extra.clear();
    data.log.clear();
    check("empty-no-daemon", &data, || ui("overview"));
}

#[test]
fn empty_no_workspace() {
    let mut data = data();
    data.workspaces.clear();
    data.extra.clear();
    data.here = Here {
        dir: r"C:\work\scratch".into(),
        name: "scratch".into(),
        team: false,
    };
    check("empty-no-workspace", &data, || ui("overview"));
}

#[test]
fn empty_no_agents() {
    let mut data = data();
    data.workspaces[0].agents.clear();
    data.workspaces[0].state = WorkspaceState::Empty;
    data.workspaces[0].counts.clear();
    data.extra.clear();
    check("empty-no-agents", &data, || ui("overview"));
}

#[test]
fn a_team_with_every_state_and_a_mail_badge() {
    let data = data();
    check("team", &data, || {
        let mut ui = ui("overview");
        select(&mut ui, "developer");
        ui
    });
}

#[test]
fn a_confirmation_says_what_will_happen() {
    let data = data();
    check("confirm-stop", &data, || {
        let mut ui = ui("overview");
        select(&mut ui, "developer");
        let effects = ui.key(&data, &Glyphs::unicode(), Key::Char('s'));
        assert!(effects.is_empty(), "stop asks first: {effects:?}");
        ui
    });
}

#[test]
fn an_error_flash() {
    let data = data();
    check("flash-error", &data, || {
        let mut ui = ui("overview");
        select(&mut ui, "reviewer");
        ui.flash(
            FlashKind::Error,
            "refused by the privilege rule: 'scout' may not send to 'lead'",
            NOW - 1_000,
        );
        ui
    });
}

#[test]
fn a_message_being_typed() {
    let data = data();
    check("input-message", &data, || {
        let mut ui = ui("overview");
        select(&mut ui, "reviewer");
        let glyphs = Glyphs::unicode();
        ui.key(&data, &glyphs, Key::Char('m'));
        for c in "use postgres; the schema is in db/".chars() {
            ui.key(&data, &glyphs, Key::Char(c));
        }
        ui
    });
}

#[test]
fn the_help() {
    let data = data();
    check("help", &data, || {
        let mut ui = ui("overview");
        ui.key(&data, &Glyphs::unicode(), Key::Char('?'));
        ui
    });
}

/// *(step 9)* An agent whose state comes from its CLI's hooks says so where
/// another says `osc`; one whose hooks could not be installed says why, in
/// the terminal panel's head line, when there is room.
#[test]
fn hook_states_and_hooks_not_installed() {
    let mut data = data();
    {
        let agents = &mut data.workspaces[0].agents;
        let developer = agents
            .iter_mut()
            .find(|agent| agent.name == "developer")
            .unwrap();
        developer.source = Source::Hook;
        developer.hooks = Some(pondlet::protocol::HooksView {
            tool: Some("claude".into()),
            installed: true,
            reason: None,
            via: None,
            heard: true,
            last_event: Some("UserPromptSubmit".into()),
        });
        let scout = agents
            .iter_mut()
            .find(|agent| agent.name == "scout")
            .unwrap();
        scout.hooks = Some(pondlet::protocol::HooksView {
            tool: None,
            installed: false,
            reason: Some("cannot tell which agent CLI it runs; set hooks = \"<tool>\"".into()),
            via: None,
            heard: false,
            last_event: None,
        });
    }
    check("hook-state", &data, || {
        let mut ui = ui("overview");
        select(&mut ui, "developer");
        ui
    });
    check("no-hooks", &data, || {
        let mut ui = ui("overview");
        select(&mut ui, "scout");
        ui
    });
}

#[test]
fn every_built_in_layout() {
    let data = data();
    for found in layout::built_in() {
        for tab in 0..found.tabs.len() {
            let id = found.id.clone();
            check(&format!("layout-{id}-{}", tab + 1), &data, || {
                let mut ui = ui(&id);
                ui.tab = tab;
                select(&mut ui, "developer");
                ui
            });
        }
    }
}

/// *(step 10)* Every official template's every tab, at the three sizes. The
/// dashboard's mod panels are drawn as a person who has the example mods
/// installed sees them (the outputs are what `digest/team` and
/// `changes/files` print); `template-dashboard-missing` is the same without
/// them: the placeholder that names the mod and how to install it.
#[test]
fn every_template() {
    let data = template_data(true);
    for found in layout::templates() {
        for tab in 0..found.tabs.len() {
            let found = found.clone();
            let make = || {
                let mut ui = Ui::new(found.clone(), vec!["overview".into()]);
                ui.tab = tab;
                select(&mut ui, "developer");
                ui
            };
            // *(step 12)* The digest runs as wide as the TUI shows it:
            // its `pondlet ls` fits the box at each size.
            check_sized(
                &format!("template-{}-{}", found.id, tab + 1),
                |cols, rows| template_data_at(true, digest_width(&data, &make, cols, rows)),
                make,
            );
        }
    }
    // `@root` in a flat team: the pair template says there is no top agent.
    let mut flat = data.clone();
    flat.workspaces[0].root = None;
    let pair = layout::template("pair").unwrap();
    check("template-pair-flat", &flat, || {
        let mut ui = Ui::new(pair.clone(), vec!["overview".into()]);
        select(&mut ui, "developer");
        ui
    });
    let data = template_data(false);
    let dashboard = layout::template("dashboard").unwrap();
    check("template-dashboard-missing", &data, || {
        let mut ui = Ui::new(dashboard.clone(), vec!["overview".into()]);
        select(&mut ui, "developer");
        ui
    });
}

/// *(step 12)* The `COLUMNS` the TUI asks `digest/team` to run with at a
/// size: its box's inner width (`tui::mods::panel_cells`), or 80 when no
/// box shows it (nobody watches it then).
fn digest_width(data: &Data, make: &impl Fn() -> Ui, cols: u16, rows: u16) -> usize {
    let mut ui = make();
    let frame = view::render(data, &mut ui, cols, rows, &Glyphs::unicode(), true);
    frame
        .areas
        .iter()
        .find(|area| {
            ui.panel_of(area.pane)
                .is_some_and(|(_, panel)| panel.panel == "digest/team")
        })
        .map_or(80, |area| {
            usize::from(pondlet::tui::mods::panel_cells(area.rect.w, area.rect.h).0)
        })
}

/// The golden team, and the example mods' panels: run, or not installed.
fn template_data(installed: bool) -> Data {
    template_data_at(installed, 80)
}

/// [`template_data`], the digest run with `COLUMNS` = `width`.
fn template_data_at(installed: bool, width: usize) -> Data {
    use pondlet::mods::wire::{Outcome, PanelView};
    let mut data = data();
    let panel = |mod_id: &str, panel: &str, title: &str, output: &str| PanelView {
        mod_id: mod_id.into(),
        panel: panel.into(),
        title: title.into(),
        render: pondlet_core::mods::Render::Text,
        // As the example manifests say.
        refresh: if mod_id == "digest" {
            "interval:30"
        } else {
            "interval:15"
        }
        .into(),
        workspace: Some(WS.into()),
        running: false,
        last: installed.then(|| Outcome {
            result: "ok".into(),
            exit: Some(0),
            output: output.into(),
            truncated: false,
            error: None,
            took_ms: 120,
        }),
        ran_at_ms: installed.then_some(NOW - 30_000),
        // The daemon's own words for a mod nobody installed.
        problem: (!installed).then(|| format!("no mod '{mod_id}' is installed")),
        ..PanelView::default()
    };
    // What `examples/mods/digest` prints for this team: `pondlet ls`, a
    // blank line, a heading, `pondlet reports` - made by the very
    // formatters those commands use, as they print into a pipe (no
    // colour; *(step 12)* `COLUMNS` the panel's width), with the
    // fixture's clock.
    let digest = {
        let ctx = pondlet::app::Ctx {
            json: false,
            style: pondlet::output::Style { color: false },
            width,
            config_dir: PathBuf::new(),
            dir_flag: None,
            token: None,
            main_started: std::time::Instant::now(),
        };
        let reports = &data.extra[WS].reports;
        format!(
            "{}\nreports, newest last:\n{}",
            pondlet::app::workspace_table_at(&ctx, &data.workspaces[0], NOW),
            pondlet::topology::reports_text(&ctx, reports, NOW)
        )
    };
    data.panels.insert(
        (WS.into(), "digest/team".into()),
        panel("digest", "team", "The team at a glance", &digest),
    );
    data.panels.insert(
        (WS.into(), "changes/files".into()),
        panel(
            "changes",
            "files",
            "Changes in this folder",
            "review-team: git status in C:\\work\\review-team\n\
             ## main...origin/main [ahead 1]\n \
             M crates/parser/src/lib.rs\n\
             ?? notes.md\n",
        ),
    );
    data
}

#[test]
fn ascii_glyphs() {
    let data = data();
    let mut ui = ui("overview");
    select(&mut ui, "developer");
    let frame = view::render(&data, &mut ui, 110, 30, &Glyphs::ascii(), true);
    let text = frame.text(110, 30);
    for glyph in ['╭', '─', '│', '◆', '✓', '○', '✉', '▌'] {
        assert!(
            !text.contains(glyph),
            "{glyph} drawn although ascii:\n{text}"
        );
    }
    assert!(text.contains("+-") && text.contains('|'), "{text}");
}

// --- *(step 5)* The built-in conductor ----------------------------------

const CWS: &str = "ws-3c8n2d5q";
const CDIR: &str = r"C:\work\build-loop";

/// A team led by the built-in conductor (no terminal: listed as not
/// running, with the conductor note), and a run of it that waits on you.
fn conductor_data(state: &str, question: &str) -> Data {
    let mut data = data();
    let mut conductor = agent("conductor", None, AgentState::Unknown, Source::None);
    conductor.running = false;
    conductor.pid = None;
    conductor.terminal = None;
    conductor.argv = Vec::new();
    conductor.since_ms = None;
    conductor.last_output_ms = None;
    conductor.bracketed_paste = false;
    conductor.note = Some(format!(
        "{}, run by the daemon; its brain is [\"claude\", \"-p\"], asked on reports no wire \
         routes, on your messages while a run goes, and when a run stalls",
        pondlet::protocol::CONDUCTOR_NOTE
    ));
    let coder = agent("coder", Some("conductor"), AgentState::Idle, Source::Osc);
    let mut tester = agent(
        "tester",
        Some("conductor"),
        AgentState::Done,
        Source::Report,
    );
    tester.last_report = Some(ReportView {
        id: 21,
        from: "tester".into(),
        to: "conductor".into(),
        text: "3 tests fail in parser.rs".into(),
        blocked: false,
        at_ms: NOW - 90_000,
        status: "delivered".into(),
        run: Some("run-8c2kq4fz".into()),
    });
    let run = RunView {
        id: "run-8c2kq4fz".into(),
        workflow: "build".into(),
        task: "make the parser tests pass".into(),
        by: "user".into(),
        state: state.into(),
        started_at_ms: NOW - 900_000,
        ended_at_ms: None,
        reason: None,
        rounds: 3,
        max_rounds: Some(10),
        time_left_ms: Some(15 * 60_000),
        holder: None,
        waiting: Vec::new(),
        waiting_on_you: true,
        enter: "#work".into(),
        finish: "#green".into(),
        question: Some(question.into()),
        consulting: false,
        waiting_on: None,
        held: None,
    };
    let mut counts = BTreeMap::new();
    counts.insert(AgentState::Idle, 1);
    counts.insert(AgentState::Done, 1);
    data.here = Here {
        dir: CDIR.into(),
        name: "build-loop".into(),
        team: true,
    };
    data.workspaces = vec![WorkspaceView {
        id: CWS.into(),
        name: "build-loop".into(),
        dir: CDIR.into(),
        root: Some("conductor".into()),
        state: WorkspaceState::Idle,
        counts,
        agents: vec![conductor, coder, tester],
        run: Some(run.clone()),
    }];
    // The trail worded by `pondlet run log`'s own words.
    let mut records = vec![
        RunRecord::Started {
            at_ms: NOW - 900_000,
            run: "run-8c2kq4fz".into(),
            workflow: "build".into(),
            task: "make the parser tests pass".into(),
            by: "user".into(),
        },
        RunRecord::Reported {
            at_ms: NOW - 90_000,
            agent: "tester".into(),
            text: "3 tests fail in parser.rs".into(),
        },
        RunRecord::BrainAsked {
            at_ms: NOW - 89_000,
            call: 4,
            attempt: 1,
            trigger: "report".into(),
            prompt: "x".repeat(2048),
        },
    ];
    if state == "blocked" {
        records.push(RunRecord::BrainReplied {
            at_ms: NOW - 85_000,
            call: 4,
            attempt: 1,
            reply: "Let me look at the tests first.".into(),
            ok: false,
            error: Some("no JSON object in the reply".into()),
            took_ms: 4_000,
        });
        records.push(RunRecord::BrainAsked {
            at_ms: NOW - 85_000,
            call: 4,
            attempt: 2,
            trigger: "report".into(),
            prompt: "x".repeat(2300),
        });
        records.push(RunRecord::BrainReplied {
            at_ms: NOW - 80_000,
            call: 4,
            attempt: 2,
            reply: "I think we should".into(),
            ok: false,
            error: Some("no JSON object in the reply".into()),
            took_ms: 9_000,
        });
    } else {
        records.push(RunRecord::BrainReplied {
            at_ms: NOW - 80_000,
            call: 4,
            attempt: 1,
            reply: format!("{{\"ask_human\":{{\"question\":\"{question}\"}}}}"),
            ok: true,
            error: None,
            took_ms: 9_000,
        });
    }
    records.push(RunRecord::Asked {
        at_ms: NOW - 80_000,
        question: question.into(),
        blocked: state == "blocked",
    });
    let trail = records.iter().map(pondlet::topology::trail_line).collect();
    data.extra.clear();
    data.extra.insert(
        CWS.into(),
        Extra {
            run: Some(run),
            trail,
            reports: Vec::new(),
            board: None,
            workflows: vec!["build".into()],
            channels: vec!["work".into(), "green".into()],
            mods: Vec::new(),
        },
    );
    data.log = vec!["2026-12-04T11:58:40.000Z run-8c2kq4fz: the conductor asks you".into()];
    data.previews.clear();
    data
}

#[test]
fn a_conductor_led_team_whose_run_waits_on_you() {
    let data = conductor_data("running", "postgres or sqlite for the migration tests?");
    check("conductor-waits", &data, || {
        let mut ui = ui("overview");
        ui.sel = Some(Sel::Agent(CWS.into(), "conductor".into()));
        ui
    });
}

/// *(polish)* `m` on the conductor while its run goes: a message for its
/// brain (the daemon takes `send <conductor>` then).
#[test]
fn a_message_to_the_conductors_brain() {
    let data = conductor_data("running", "postgres or sqlite for the migration tests?");
    check("input-conductor", &data, || {
        let mut ui = ui("overview");
        ui.sel = Some(Sel::Agent(CWS.into(), "conductor".into()));
        let glyphs = Glyphs::unicode();
        ui.key(&data, &glyphs, Key::Char('m'));
        for c in "sqlite; keep postgres for later".chars() {
            ui.key(&data, &glyphs, Key::Char(c));
        }
        ui
    });
}

#[test]
fn a_conductor_led_run_blocked_on_its_brain() {
    let data = conductor_data(
        "blocked",
        "the conductor's brain gave no valid reply twice (no JSON object in the reply)",
    );
    check("conductor-blocked", &data, || {
        let mut ui = ui("runs");
        ui.sel = Some(Sel::Agent(CWS.into(), "coder".into()));
        ui
    });
}

/// *(wp23)* A run the loop guard held, waiting on its top agent: the run's
/// panel names who it waits on, and its trail says the loop was held; no
/// "waits on you" anywhere (the person is not asked yet). Not a golden file:
/// only these strings are new.
#[test]
fn a_run_held_on_its_top_agent_names_it() {
    let mut data = conductor_data("running", "unused");
    let question = "'coder' sent 'tester' the same text twice; the loop guard held it: \
                    \"run the tests\". The top agent, conductor, decides.";
    let mut runs = vec![data.workspaces[0].run.as_mut()];
    let extra = data.extra.get_mut(CWS).unwrap();
    runs.push(extra.run.as_mut());
    for run in runs.into_iter().flatten() {
        run.waiting_on_you = false;
        run.waiting_on = Some("conductor".into());
        run.question = Some(question.into());
    }
    extra.trail.truncate(1);
    extra
        .trail
        .push(pondlet::topology::trail_line(&RunRecord::Held {
            at_ms: NOW - 1_000,
            from: "coder".into(),
            to: "tester".into(),
            text: "run the tests".into(),
            round: 3,
            on: "conductor".into(),
            why: "asked to step in".into(),
        }));
    let mut ui = ui("runs");
    ui.sel = Some(Sel::Agent(CWS.into(), "coder".into()));
    let frame = view::render(&data, &mut ui, 110, 30, &Glyphs::unicode(), true);
    let text = frame.text(110, 30);
    assert!(
        text.contains("waiting on conductor: 'coder' sent"),
        "{text}"
    );
    assert!(
        text.contains("coder → tester looped; waits on conductor"),
        "{text}"
    );
    assert!(!text.contains("waits on you"), "{text}");
    assert!(!text.contains("waiting on you"), "{text}");
}

// --- *(polish)* --------------------------------------------------------

/// The team and eight more agents below the lead: longer than the tree's
/// box at 80×24 and 110×30.
fn big_data() -> Data {
    let mut data = data();
    for n in 1..=8 {
        let mut worker = agent(
            &format!("worker-{n:02}"),
            Some("lead"),
            if n % 3 == 0 {
                AgentState::Working
            } else {
                AgentState::Idle
            },
            Source::Osc,
        );
        if n == 5 {
            worker.inbox.undelivered = 1;
            worker.delivery = Some("it is working; mail waits until it says idle".into());
        }
        data.workspaces[0].agents.push(worker);
    }
    data
}

#[test]
fn a_tree_that_scrolls_says_what_is_out_of_view() {
    let data = big_data();
    check("scroll-middle", &data, || {
        let mut ui = ui("overview");
        let glyphs = Glyphs::unicode();
        // Laid out once (the page is what the box shows), then a page down
        // from the top: rows above and below are out of view.
        view::render(&data, &mut ui, 80, 24, &glyphs, true);
        ui.key(&data, &glyphs, Key::Home);
        ui.key(&data, &glyphs, Key::PageDown);
        ui.key(&data, &glyphs, Key::PageDown);
        ui
    });
    check("scroll-end", &data, || {
        let mut ui = ui("overview");
        ui.key(&data, &Glyphs::unicode(), Key::End);
        ui
    });
}

#[test]
fn the_help_over_a_busy_layout() {
    let data = data();
    check("help-runs", &data, || {
        let mut ui = ui("runs");
        select(&mut ui, "developer");
        ui.key(&data, &Glyphs::unicode(), Key::Char('?'));
        ui
    });
}

#[test]
fn a_confirmation_that_wraps() {
    let data = big_data();
    check("confirm-daemon", &data, || {
        let mut ui = ui("overview");
        select(&mut ui, "developer");
        ui.key(&data, &Glyphs::unicode(), Key::Char('S'));
        ui
    });
    check("confirm-remove", &data, || {
        let mut ui = ui("wall");
        select(&mut ui, "developer");
        ui.key(&data, &Glyphs::unicode(), Key::Char('x'));
        ui
    });
}

#[test]
fn without_a_daemon_no_button_for_what_cannot_be_done() {
    let mut data = data();
    data.daemon = Daemon::NotRunning;
    data.workspaces.clear();
    data.extra.clear();
    check("no-daemon-runs", &data, || ui("runs"));
    let mut data = self::data();
    data.daemon = Daemon::Lost("the connection closed".into());
    data.workspaces.clear();
    data.extra.clear();
    check("lost-daemon", &data, || ui("overview"));
}

// ------------------------------------------------------------ *(step 6, mods)*

/// The agents beside one mod panel, the panel focused.
fn mod_ui() -> Ui {
    let found = layout::parse(
        r#"{"id":"mods","name":"Mods","tabs":[{"id":"main","title":"main","root":
            {"type":"split","dir":"row","sizes":[40,60],"children":[
              {"type":"pane","panels":[{"panel":"tree"}]},
              {"type":"pane","panels":[{"panel":"git-tools/status"}]}]}}]}"#,
    )
    .unwrap();
    let mut ui = Ui::new(found, vec!["mods".into()]);
    ui.focus = 1;
    select(&mut ui, "developer");
    ui
}

fn mod_data(render: pondlet_core::mods::Render, output: &str) -> Data {
    let mut data = data();
    data.panels.insert(
        (WS.into(), "git-tools/status".into()),
        pondlet::mods::wire::PanelView {
            mod_id: "git-tools".into(),
            panel: "status".into(),
            title: "Git status".into(),
            render,
            refresh: "interval:10".into(),
            workspace: Some(WS.into()),
            running: false,
            last: Some(pondlet::mods::wire::Outcome {
                result: "ok".into(),
                exit: Some(0),
                output: output.into(),
                truncated: false,
                error: None,
                took_ms: 40,
            }),
            ran_at_ms: Some(NOW - 60_000),
            problem: None,
            ..Default::default()
        },
    );
    data
}

#[test]
fn a_mod_panel_in_each_render_kind() {
    use pondlet_core::mods::Render;
    let cases = [
        (
            "mod-text",
            Render::Text,
            " M src/parser.rs\n?? notes.md\n\tan indented line\n",
        ),
        (
            "mod-ansi",
            Render::Ansi,
            "\x1b[32mgreen\x1b[0m: 14 passed\n\x1b[1;31mred\x1b[0m: 0 failed\x1b]0;a title\x07\nprogress 10%\rprogress 100%\n",
        ),
        (
            "mod-markdown",
            Render::Markdown,
            "# Release 0.2\n- **ready**: the parser\n- `cargo test` passes\n  - [docs](https://example.org/docs)\n> ship it\n```\ncargo publish\n```\n",
        ),
        (
            "mod-json",
            Render::Json,
            r#"{"build":"green","tests":{"passed":14,"failed":0},"next":["review","ship"]}"#,
        ),
    ];
    for (name, render, output) in cases {
        check(name, &mod_data(render, output), mod_ui);
    }
}

#[test]
fn a_mod_panel_that_failed_says_why() {
    let mut data = mod_data(pondlet_core::mods::Render::Text, "");
    if let Some(view) = data.panels.values_mut().next() {
        view.last = Some(pondlet::mods::wire::Outcome {
            result: "failed".into(),
            exit: Some(128),
            output: "partial output before the failure\n".into(),
            truncated: false,
            error: Some("exited with code 128: fatal: not a git repository".into()),
            took_ms: 12,
        });
    }
    check("mod-failed", &data, mod_ui);
}

#[test]
fn the_mod_action_list() {
    use pondlet::mods::wire::{ActionView, ModView};
    use pondlet_core::mods::Context;
    let mut data = mod_data(pondlet_core::mods::Render::Text, "clean\n");
    let action = |id: &str, title: &str, contexts: Vec<Context>| ActionView {
        id: id.into(),
        title: title.into(),
        description: None,
        contexts,
    };
    data.extra.get_mut(WS).unwrap().mods = vec![ModView {
        id: "git-tools".into(),
        name: "Git tools".into(),
        version: "0.2.0".into(),
        scope: "user".into(),
        permissions: vec![pondlet_core::mods::Permission::Read],
        events_on: false,
        problem: None,
        actions: vec![
            action(
                "commit",
                "Commit what the agent changed",
                vec![Context::Agent],
            ),
            action(
                "status",
                "Post git status to the board",
                vec![Context::Workspace],
            ),
            action("tag", "Tag the run's commit", vec![Context::Run]),
            action("fetch", "Fetch every remote", vec![Context::Global]),
        ],
        panels: Vec::new(),
        events: Vec::new(),
    }];
    check("mod-actions", &data, || {
        let mut ui = mod_ui();
        let g = Glyphs::unicode();
        let _ = ui.key(&data, &g, Key::Char('M'));
        let _ = ui.key(&data, &g, Key::Down);
        ui
    });
}
