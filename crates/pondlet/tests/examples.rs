//! *(step 10)* The repository's examples run as written: `examples/mods/*`
//! installed with `mod install <folder>` and run against a team of stub
//! agents (their panel, action or event doing what their README says, and
//! the daemon refusing what they did not declare), and `examples/teams/*`
//! passing `pondlet check` with no finding and graduating with exactly the
//! losses pinned here. No real agent CLI is started: the teams are only
//! checked and graduated, and the mods' team is the stub.
//!
//! The mods' commands are a `.cmd` (Windows) and a `.sh` (elsewhere), chosen
//! by their manifests. On Windows the `.sh` halves run only in
//! `the_sh_halves_run_where_sh_exists`, which looks for a POSIX `sh` (on
//! PATH, Git for Windows' own, or `PONDLET_TEST_SH`) and says it skipped
//! when there is none.

#[path = "support/modstub.rs"]
mod modstub;
mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::protocol::Request;
use pondlet_core::AgentState;
use serde_json::Value;
use support::{Env, SLOW, path_str, stub_argv, toml_argv};

/// The example mods and the permissions each declares - the least that
/// works.
const MODS: [(&str, &[&str]); 4] = [
    ("changes", &[]),
    ("digest", &["read"]),
    ("nudge", &["send"]),
    ("on-blocked", &["read", "board:write"]),
];

const TEAMS: [&str; 4] = ["conductor", "dev-and-reviewer", "hierarchy", "review-team"];

fn main() {
    support::stub::maybe_run();
    modstub::maybe_run();
    support::run_tests(&[
        (
            "the_examples_are_what_the_tests_cover",
            the_examples_are_what_the_tests_cover,
        ),
        (
            "every_team_passes_check_with_no_finding",
            every_team_passes_check_with_no_finding,
        ),
        (
            "init_writes_every_team_template",
            init_writes_every_team_template,
        ),
        (
            "every_team_does_what_its_roles_say",
            every_team_does_what_its_roles_say,
        ),
        (
            "every_team_graduates_and_says_what_is_lost",
            every_team_graduates_and_says_what_is_lost,
        ),
        (
            "changes_shows_git_status_of_the_team_folder",
            changes_shows_git_status_of_the_team_folder,
        ),
        (
            "changes_says_so_when_git_is_missing",
            changes_says_so_when_git_is_missing,
        ),
        ("digest_shows_the_whole_team", digest_shows_the_whole_team),
        (
            "nudge_asks_the_selected_agent_for_a_standup",
            nudge_asks_the_selected_agent_for_a_standup,
        ),
        (
            "on_blocked_puts_the_question_on_the_board_once_turned_on",
            on_blocked_puts_the_question_on_the_board_once_turned_on,
        ),
        (
            "each_example_mod_is_refused_what_it_did_not_declare",
            each_example_mod_is_refused_what_it_did_not_declare,
        ),
        (
            "the_dashboard_template_draws_the_example_panels",
            the_dashboard_template_draws_the_example_panels,
        ),
        (
            "the_sh_halves_run_where_sh_exists",
            the_sh_halves_run_where_sh_exists,
        ),
    ]);
}

// ------------------------------------------------------------------ helpers

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn example_mod(name: &str) -> PathBuf {
    repo().join("examples").join("mods").join(name)
}

fn example_team(name: &str) -> PathBuf {
    repo().join("examples").join("teams").join(name)
}

/// The folders under `dir`, sorted.
fn folders(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A team of one stub agent (`worker`, OSC 7501) up, its daemon started
/// with `vars` in its environment (which its mods' commands inherit) and
/// git kept from looking above the test's folder.
fn team_up_with(env: &Env, vars: &[(&str, &str)]) {
    env.write_team(&format!(
        "[[agent]]\nname = \"worker\"\nrun = {}\n",
        toml_argv(&stub_argv("osc"))
    ));
    let ceiling = path_str(env.root.as_path());
    let mut all = vec![("GIT_CEILING_DIRECTORIES", ceiling.as_str())];
    all.extend_from_slice(vars);
    let ran = env.run_with(&["up", "--json"], &all);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert_eq!(
        ran.json()["started"],
        serde_json::json!(["worker"]),
        "{ran:#?}"
    );
    env.wait_file("worker.token");
}

fn team_up(env: &Env) {
    team_up_with(env, &[]);
}

fn install(env: &Env, dir: &Path) -> Value {
    env.json(&["mod", "install", &path_str(dir), "--yes"])
}

fn as_agent(env: &Env, name: &str) -> Client {
    let token = env.wait_file(&format!("{name}.token"));
    Client::connect(&env.endpoint(), Some(token.trim())).unwrap()
}

fn set_state(client: &mut Client, state: AgentState, message: Option<&str>) {
    client
        .request(&Request::Hook {
            tool: "claude".into(),
            event: "test".into(),
            state,
            message: message.map(str::to_owned),
            final_message: None,
            ends_turn: false,
            turn: None,
            started_ms: None,
        })
        .unwrap();
}

#[track_caller]
fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + SLOW;
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn board(env: &Env) -> String {
    env.json(&["board", "show"])["markdown"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn has_git() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

/// `pondlet mod panel <target>`: what it printed, which must have worked.
fn panel(env: &Env, target: &str) -> String {
    let ran = env.run(&["mod", "panel", target]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    ran.stdout
}

// -------------------------------------------------------- what is there

fn the_examples_are_what_the_tests_cover() {
    let mods: Vec<String> = MODS.iter().map(|(name, _)| (*name).to_owned()).collect();
    let mut sorted = mods.clone();
    sorted.sort();
    assert_eq!(folders(&repo().join("examples").join("mods")), sorted);
    assert_eq!(folders(&repo().join("examples").join("teams")), TEAMS);
    for (name, permissions) in MODS {
        let dir = example_mod(name);
        let manifest = pondlet_core::mods::load(&dir)
            .unwrap_or_else(|errors| panic!("examples/mods/{name}: {errors}"));
        assert_eq!(manifest.id, name);
        let declared: Vec<&str> = manifest.permissions.iter().map(|p| p.as_str()).collect();
        assert_eq!(declared, permissions, "{name}: the least that works");
        assert_eq!(
            manifest.actions.len() + manifest.events.len() + manifest.panels.len(),
            1,
            "{name}: one idea each"
        );
    }
    // Every file is LF; every example says what it is in a README with the
    // line that says where it was checked.
    for dir in MODS
        .iter()
        .map(|(name, _)| example_mod(name))
        .chain(TEAMS.iter().map(|name| example_team(name)))
        .chain([repo().join("layouts")])
    {
        let readme = std::fs::read_to_string(dir.join("README.md"))
            .unwrap_or_else(|error| panic!("{}: README.md: {error}", dir.display()));
        assert!(
            readme.contains("Checked on"),
            "{}: no 'Checked on' line",
            dir.display()
        );
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let bytes = std::fs::read(entry.path()).unwrap();
            assert!(
                !bytes.contains(&b'\r'),
                "{} has a CR: every example file is LF",
                entry.path().display()
            );
        }
    }
    // The team templates `init --template` writes are these files, byte for
    // byte.
    let names: Vec<&str> = pondlet::app::TEAM_TEMPLATES
        .iter()
        .map(|(name, _, _)| *name)
        .collect();
    let mut names_sorted = names.clone();
    names_sorted.sort_unstable();
    assert_eq!(names_sorted, TEAMS);
    for (name, _, text) in pondlet::app::TEAM_TEMPLATES {
        let on_disk = std::fs::read(example_team(name).join("pondlet.toml")).unwrap();
        assert!(
            on_disk == text.as_bytes(),
            "examples/teams/{name}/pondlet.toml differs from src/teams/{name}.toml: copy one over the other"
        );
    }
}

// ---------------------------------------------------------------- teams

fn every_team_passes_check_with_no_finding() {
    let env = Env::new();
    for name in TEAMS {
        let ran = env.run(&["check", &path_str(&example_team(name)), "--json"]);
        assert_eq!(ran.code, 0, "{name}: {ran:#?}");
        let found = ran.json();
        assert_eq!(found["valid"], true, "{name}: {found:#}");
        assert_eq!(found["errors"], serde_json::json!([]), "{name}: {found:#}");
        assert_eq!(
            found["warnings"],
            serde_json::json!([]),
            "{name}: {found:#}"
        );
    }
}

fn init_writes_every_team_template() {
    let env = Env::new();
    let listed = env.json(&["init", "--list"]);
    let names: Vec<&str> = listed["templates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), TEAMS.len(), "{listed:#}");
    for name in TEAMS {
        // As it is: the folder's name is the workspace's.
        let dir = env.root.as_path().join("init").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let done = env.json(&["-C", &path_str(&dir), "init", "--template", name]);
        assert_eq!(done["template"], name);
        assert_eq!(
            std::fs::read(dir.join("pondlet.toml")).unwrap(),
            std::fs::read(example_team(name).join("pondlet.toml")).unwrap()
        );
        // Named: the name is written, and it still checks clean.
        let named = env.root.as_path().join("init-named").join(name);
        std::fs::create_dir_all(&named).unwrap();
        env.json(&[
            "-C",
            &path_str(&named),
            "init",
            "--template",
            name,
            "--name",
            "my-team",
        ]);
        let text = std::fs::read_to_string(named.join("pondlet.toml")).unwrap();
        assert!(text.contains("[workspace]\nname = \"my-team\"\n"), "{text}");
        let found = env.json(&["check", &path_str(&named)]);
        assert_eq!(found["warnings"], serde_json::json!([]), "{found:#}");
    }
    // An unknown one is refused, naming the ones there are.
    let dir = env.root.as_path().join("init").join("nope");
    std::fs::create_dir_all(&dir).unwrap();
    let ran = env.run(&["-C", &path_str(&dir), "init", "--template", "nope"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(ran.stderr.contains("review-team"), "{}", ran.stderr);
    assert!(!dir.join("pondlet.toml").exists());
}

/// *(wp22a)* Each example team up with stub agents, and each agent doing,
/// with its own credential, what its role text and its team's workflows
/// ask of it - not only `check`. The review team's lead was told to post on
/// `#tasks`, which its `can_send` did not give it: refused, and since the
/// run rule (a run needs the right to send on its `enter`) it could not
/// start the `review` run either. The commands are the role texts' own.
fn every_team_does_what_its_roles_say() {
    // (team, [(who: an agent, or "user"), the command it runs])
    type Steps<'a> = (&'a str, Vec<(&'a str, Vec<&'a str>)>);
    let teams: [Steps; 4] = [
        (
            "conductor",
            vec![
                ("user", vec!["run", "build", "make the parser tests pass"]),
                (
                    "tester",
                    vec!["report", "test_parse failed: expected 3, got 4"],
                ),
                ("tester", vec!["send", "#green", "the parser tests pass"]),
            ],
        ),
        (
            "dev-and-reviewer",
            vec![
                ("developer", vec!["report", "--blocked", "which flag name?"]),
                ("reviewer", vec!["report", "ready"]),
            ],
        ),
        (
            "hierarchy",
            vec![
                ("lead", vec!["send", "architect", "design the rate limiter"]),
                ("lead", vec!["send", "writer", "document the rate limiter"]),
                ("lead", vec!["board", "append", "- rate limiting: started"]),
                ("architect", vec!["send", "coder", "add the limiter"]),
                ("architect", vec!["report", "the limiter is in"]),
                ("writer", vec!["report", "docs/limits.md, all three limits"]),
            ],
        ),
        (
            "review-team",
            vec![
                ("lead", vec!["send", "#tasks", "fix the flaky test"]),
                (
                    "lead",
                    vec!["run", "review", "fix the flaky test in parser.rs"],
                ),
                ("developer", vec!["send", "#review", "fixed, with a test"]),
                (
                    "reviewer",
                    vec!["send", "#feedback", "parser.rs:10: say why"],
                ),
                ("reviewer", vec!["send", "#approved", "ready"]),
            ],
        ),
    ];
    let stub = toml_argv(&stub_argv("osc"));
    for (name, steps) in teams {
        let env = Env::new();
        // Every agent CLI, and the conductor's brain, is a stub.
        let text = std::fs::read_to_string(example_team(name).join("pondlet.toml")).unwrap();
        let text: String = text
            .lines()
            .map(|line| {
                if line.starts_with("run = [") {
                    format!("run = {stub}")
                } else if line.starts_with("conductor = {") {
                    format!(
                        "conductor = {{ brain = {}, timeout = \"5m\" }}",
                        toml_argv(&stub_argv("exit"))
                    )
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        for real in ["\"claude\"", "\"codex\"", "\"gemini\""] {
            assert!(!text.contains(real), "{name}: {real} would start: {text}");
        }
        env.write_team(&text);
        let up = env.run(&["up", "--json"]);
        assert_eq!(up.code, 0, "{name}: {up:#?}");
        let pids: Vec<u32> = up.json()["workspace"]["agents"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|agent| agent["pid"].as_u64())
            .map(|pid| pid as u32)
            .collect();
        for (who, args) in &steps {
            let ran = if *who == "user" {
                env.run(args)
            } else {
                let token = env.wait_file(&format!("{who}.token"));
                env.run_with(args, &[("PONDLET_TOKEN", token.trim())])
            };
            assert_eq!(
                ran.code,
                0,
                "{name}: {who} ran `pondlet {}` as its role says, and was refused: {ran:#?}",
                args.join(" ")
            );
        }
        // A team whose workflow was started saw it through to its finish.
        if steps.iter().any(|(_, args)| args[0] == "run") {
            wait_for(&format!("{name}: its run to finish"), || {
                let status = env.json(&["run", "status"]);
                let run = status.get("run").unwrap_or(&status).clone();
                run["state"] == "finished"
            });
        }
        let down = env.run(&["down", "--json"]);
        assert_eq!(down.code, 0, "{name}: {down:#?}");
        for pid in &pids {
            support::assert_gone(*pid);
        }
        env.stop_daemon();
    }
}

/// What `graduate --to kt` says each team loses (`lost`), exactly; and the
/// codes of what it changes. KohakuTerrarium need not be installed.
fn every_team_graduates_and_says_what_is_lost() {
    let cli = |agent: &str| ("cli-not-carried", format!("agent '{agent}'"));
    // (team, what is lost as (code, subject), the codes of what changes)
    type Expected<'a> = (&'a str, Vec<(&'a str, String)>, Vec<&'a str>);
    let expected: [Expected; 4] = [
        (
            "conductor",
            vec![
                ("conductor-brain", "agent 'conductor'".to_owned()),
                ("conductor-timeout", "agent 'conductor'".to_owned()),
                cli("coder"),
                cli("tester"),
                ("workflow-finish", "workflow 'build'".to_owned()),
            ],
            vec![
                "conductor",
                "model-default",
                "report-wiring",
                "root-renamed",
                "shipped-as-files",
                "wire-every-turn",
                "wire-prompt",
                "workflow-limits",
            ],
        ),
        (
            "dev-and-reviewer",
            vec![
                cli("developer"),
                cli("reviewer"),
                ("report-no-root", String::new()),
            ],
            vec![
                "model-default",
                "shipped-as-files",
                "wire-every-turn",
                "wire-prompt",
            ],
        ),
        (
            "hierarchy",
            vec![
                cli("lead"),
                cli("architect"),
                ("privileged-dropped", "agent 'architect'".to_owned()),
                cli("coder"),
                ("parent-flattened", "agent 'coder'".to_owned()),
                cli("tester"),
                ("parent-flattened", "agent 'tester'".to_owned()),
                cli("writer"),
            ],
            vec![
                "model-default",
                "report-wiring",
                "root-renamed",
                "shipped-as-files",
                "wire-every-turn",
                "wire-prompt",
            ],
        ),
        (
            "review-team",
            vec![
                cli("lead"),
                cli("developer"),
                cli("reviewer"),
                ("workflow-finish", "workflow 'review'".to_owned()),
            ],
            vec![
                "model-default",
                "report-wiring",
                // *(wp22a)* The lead's `can_send = ["tasks"]`: KohakuTerrarium's
                // root sends on every channel already.
                "root-channels",
                "root-renamed",
                "shipped-as-files",
                "wire-every-turn",
                "wire-prompt",
                "workflow-limits",
            ],
        ),
    ];
    let env = Env::new();
    for (name, lost, changed) in expected {
        let ws = env.root.as_path().join("graduate").join(name);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::copy(
            example_team(name).join("pondlet.toml"),
            ws.join("pondlet.toml"),
        )
        .unwrap();
        let done = env.json(&["-C", &path_str(&ws), "graduate", "--to", "kt"]);
        let notes = done["notes"].as_array().unwrap();
        let mut got_lost: Vec<(String, String)> = notes
            .iter()
            .filter(|note| note["kind"] == "lost")
            .map(|note| {
                (
                    note["code"].as_str().unwrap().to_owned(),
                    note["subject"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let mut want_lost: Vec<(String, String)> = lost
            .into_iter()
            .map(|(code, subject)| (code.to_owned(), subject))
            .collect();
        got_lost.sort();
        want_lost.sort();
        assert_eq!(got_lost, want_lost, "{name}: what is lost");
        let mut got_changed: Vec<&str> = notes
            .iter()
            .filter(|note| note["kind"] != "lost")
            .map(|note| note["code"].as_str().unwrap())
            .collect();
        got_changed.sort_unstable();
        got_changed.dedup();
        assert_eq!(got_changed, changed, "{name}: what changes");
        // The package is there, with GRADUATION.md saying the same.
        let package = ws.join("graduate").join("kt").join(name);
        assert!(package.join("kohaku.yaml").is_file(), "{name}: {done:#}");
        let graduation = std::fs::read_to_string(package.join("GRADUATION.md")).unwrap();
        assert_eq!(
            graduation.matches("\n- lost: ").count(),
            want_lost.len(),
            "{name}: {graduation}"
        );
    }
}

// ----------------------------------------------------------------- mods

fn check_changes(env: &Env, source: &Path) {
    install(env, source);
    // No repository: said in one line, not a failure.
    let shown = panel(env, "changes/files");
    assert!(shown.contains(": git status in "), "{shown}");
    assert!(
        shown.contains("not a git repository - nothing to show here"),
        "{shown}"
    );
    if !has_git() {
        println!("    (git is not installed here: only the no-repository line was checked)");
        return;
    }
    // A repository with nothing changed (the stub's own files ignored).
    std::fs::write(env.ws.join(".gitignore"), "*\n").unwrap();
    std::fs::write(env.ws.join("notes.md"), "first\n").unwrap();
    git(&env.ws, &["init", "--quiet"]);
    git(
        &env.ws,
        &["add", "-f", ".gitignore", "pondlet.toml", "notes.md"],
    );
    git(&env.ws, &["commit", "--quiet", "-m", "start"]);
    let shown = panel(env, "changes/files");
    assert!(shown.contains("## "), "the branch line: {shown}");
    assert!(
        shown.contains("nothing changed since the last commit"),
        "{shown}"
    );
    // A change: listed as git lists it.
    std::fs::write(env.ws.join("notes.md"), "second\n").unwrap();
    let shown = panel(env, "changes/files");
    assert!(shown.contains(" M notes.md"), "{shown}");
    assert!(!shown.contains("nothing changed"), "{shown}");
}

fn changes_shows_git_status_of_the_team_folder() {
    let env = Env::new();
    team_up(&env);
    check_changes(&env, &example_mod("changes"));
    env.stop_daemon();
}

/// The daemon (and so the panel's command) without git on its PATH: the
/// panel says so in one line instead of failing.
fn changes_says_so_when_git_is_missing() {
    let env = Env::new();
    #[cfg(windows)]
    let path = Path::new(&std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()))
        .join("System32");
    #[cfg(unix)]
    let path = {
        // Only `sh`, which the manifest runs.
        let bin = env.root.as_path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).unwrap();
        bin
    };
    let path = path_str(&path);
    team_up_with(&env, &[("PATH", &path)]);
    install(&env, &example_mod("changes"));
    let shown = panel(&env, "changes/files");
    assert!(
        shown.contains("git is not installed or not on PATH"),
        "{shown}"
    );
    env.stop_daemon();
}

fn check_digest(env: &Env, source: &Path) {
    install(env, source);
    let shown = panel(env, "digest/team");
    assert!(shown.contains("worker"), "{shown}");
    assert!(shown.contains("reports, newest last:"), "{shown}");
    assert!(shown.contains("no reports yet"), "{shown}");
    let mut agent = as_agent(env, "worker");
    agent
        .request(&Request::Report {
            text: "parser fixed; 14 tests pass".into(),
            blocked: false,
        })
        .unwrap();
    let shown = panel(env, "digest/team");
    assert!(shown.contains("parser fixed; 14 tests pass"), "{shown}");
}

fn digest_shows_the_whole_team() {
    let env = Env::new();
    team_up(&env);
    check_digest(&env, &example_mod("digest"));
    env.stop_daemon();
}

fn check_nudge(env: &Env, source: &Path) {
    install(env, source);
    let ran = env.json(&["mod", "run", "nudge/standup", "--agent", "worker"]);
    assert_eq!(ran["context"], "agent", "{ran:#}");
    assert_eq!(ran["outcome"]["result"], "ok", "{ran:#}");
    assert!(
        ran["outcome"]["output"]
            .as_str()
            .unwrap()
            .contains("worker's inbox"),
        "{ran:#}"
    );
    let status = env.json(&["status", "worker"]);
    let worker = support::agent(&status, "worker");
    let messages = worker["inbox"]["messages"].to_string();
    assert!(messages.contains("Standup, please"), "{worker:#}");
    // An agent action, and nothing else: no agent, no run.
    let ran = env.run(&["mod", "run", "nudge/standup"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(ran.stderr.contains("applies to: agent"), "{}", ran.stderr);
}

fn nudge_asks_the_selected_agent_for_a_standup() {
    let env = Env::new();
    team_up(&env);
    check_nudge(&env, &example_mod("nudge"));
    env.stop_daemon();
}

fn check_on_blocked(env: &Env, source: &Path) {
    let done = install(env, source);
    assert_eq!(done["installed"]["events"], false, "off at install");
    let mut agent = as_agent(env, "worker");
    // Off: a blocked agent changes nothing on the board.
    set_state(&mut agent, AgentState::Blocked, Some("postgres or sqlite?"));
    std::thread::sleep(Duration::from_secs(2));
    assert!(!board(env).contains("is blocked"), "ran while off");
    let wakes = Client::connect(&env.endpoint(), None)
        .unwrap()
        .request(&Request::Info)
        .unwrap()
        .data["wakes"]
        .clone();
    assert_eq!(
        wakes["mod_dispatches"], 0,
        "no dispatcher while off: {wakes:#}"
    );
    // On: the next time it is blocked, its question is a checkbox.
    env.json(&["mod", "events", "on-blocked", "on"]);
    set_state(&mut agent, AgentState::Idle, None);
    set_state(
        &mut agent,
        AgentState::Blocked,
        Some("which database should the migration target?"),
    );
    wait_for("the board line", || {
        board(env).contains("- [ ] worker is blocked: which database should the migration target?")
    });
    let shown = env.json(&["board", "show"]);
    assert_eq!(shown["by"], "mod:on-blocked", "{shown:#}");
}

fn on_blocked_puts_the_question_on_the_board_once_turned_on() {
    let env = Env::new();
    team_up(&env);
    check_on_blocked(&env, &example_mod("on-blocked"));
    env.stop_daemon();
}

/// The argv that makes the test executable a mod's command.
fn modcmd(mode: &str, out: &Path) -> String {
    toml_argv(&[
        path_str(&std::env::current_exe().unwrap()),
        "modcmd".to_owned(),
        mode.to_owned(),
        path_str(out),
    ])
}

/// Copies an example mod to `to`, rewriting its manifest with `edit`.
fn copy_mod(name: &str, to: &Path, edit: impl Fn(String) -> String) -> PathBuf {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(example_mod(name)).unwrap().flatten() {
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
    let manifest = to.join("pondlet-mod.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, edit(text)).unwrap();
    to.to_owned()
}

/// Each example's manifest, with one probe action added and nothing else
/// changed: the probe holds exactly the example's credential, tries every
/// request of the protocol, and only what the example declared is allowed.
fn each_example_mod_is_refused_what_it_did_not_declare() {
    let env = Env::new();
    team_up(&env);
    let needs = |key: &str| -> Option<&'static str> {
        match key {
            "info" | "ls" | "status" | "status-agent" | "reports" | "reports-agent" | "wait"
            | "run-status" | "run-log" | "board-show" | "subscribe" | "team" => Some("read"),
            "peek" | "preview" | "screen" => Some("screens"),
            "board-write" => Some("board:write"),
            "send" | "send-channel" => Some("send"),
            "run-start" | "run-stop" => Some("runs"),
            "agent-add" | "agent-stop" | "agent-start" | "agent-rm" => Some("agents"),
            _ => None,
        }
    };
    let keys: Vec<String> = modstub::requests(None).iter().map(modstub::key).collect();
    for (name, permissions) in MODS {
        let out = env.root.as_path().join("probe").join(name);
        let dir = copy_mod(
            name,
            &env.root.as_path().join("copies").join(name),
            |text| {
                format!(
                    "{text}\n[[actions]]\nid = \"probe\"\ntitle = \"Probe\"\ncommand = {}\ntimeout = 600\n",
                    modcmd("probe", &out)
                )
            },
        );
        install(&env, &dir);
        let ran = env.run(&["mod", "run", &format!("{name}/probe"), "--json"]);
        assert_eq!(ran.code, 0, "{name}: {ran:#?}");
        let probe: Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("probe.json")).unwrap())
                .unwrap();
        assert_eq!(
            probe["scope"]["permissions"],
            serde_json::json!(permissions),
            "{name}: {probe:#}"
        );
        let answers = probe["answers"].as_object().unwrap();
        for key in &keys {
            let answer = answers[key.as_str()].as_str().unwrap();
            let allowed = match needs(key) {
                Some(permission) => permissions.contains(&permission),
                None => key == "ping",
            };
            if allowed {
                assert!(
                    answer != "refused",
                    "{name}: {key} is declared, got {answer}"
                );
            } else {
                assert_eq!(answer, "refused", "{name}: {key} was not declared");
            }
        }
        assert_eq!(answers["cli-mod-install"], "refused", "{name}");
    }
    env.stop_daemon();
}

/// The dashboard template names the example mods' panels: applied (copied
/// into the user's layouts), its snapshot draws the placeholder before they
/// are installed and their output after.
fn the_dashboard_template_draws_the_example_panels() {
    let env = Env::new();
    team_up(&env);
    // Not in the cycle until applied.
    let listed = env.json(&["layout", "list"]);
    assert!(
        !listed["layouts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|layout| layout["id"] == "dashboard"),
        "{listed:#}"
    );
    // Tried without copying: `tui --layout <template>` draws it (here the
    // worker, which this flat team has, and that it has no top agent).
    let ran = env.run(&["tui", "--snapshot", "--layout", "pair", "--size", "110x30"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stdout.contains("has no top agent"), "{}", ran.stdout);
    assert!(!env.config.join("layouts").join("pair.json").exists());
    let applied = env.json(&["layout", "apply", "dashboard"]);
    assert_eq!(applied["active"], "dashboard");
    assert!(applied["copied_template"].is_string(), "{applied:#}");
    assert!(env.config.join("layouts").join("dashboard.json").is_file());
    let snapshot = |env: &Env| {
        let ran = env.run(&["tui", "--snapshot", "--size", "110x30"]);
        assert_eq!(ran.code, 0, "{ran:#?}");
        ran.stdout
    };
    let shown = snapshot(&env);
    assert!(shown.contains("no mod 'digest' is installed"), "{shown}");
    assert!(shown.contains("mod install"), "{shown}");
    install(&env, &example_mod("digest"));
    install(&env, &example_mod("changes"));
    // Looked at once (a snapshot runs nothing), then drawn.
    panel(&env, "digest/team");
    panel(&env, "changes/files");
    let shown = snapshot(&env);
    assert!(shown.contains("The team at a glance"), "{shown}");
    assert!(shown.contains("reports, newest last:"), "{shown}");
    assert!(shown.contains("Changes in this folder"), "{shown}");
    assert!(shown.contains("not a git repository"), "{shown}");
    env.stop_daemon();
}

// --------------------------------------------------------- the .sh halves

/// A POSIX `sh` to run the `.sh` halves with on Windows: `PONDLET_TEST_SH`,
/// else one on PATH, else Git for Windows' own beside `git`.
#[cfg(windows)]
fn find_sh() -> Option<PathBuf> {
    if let Some(sh) = std::env::var_os("PONDLET_TEST_SH") {
        return Some(PathBuf::from(sh));
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("sh.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
        // Git for Windows puts `git.exe` in `cmd\` and `sh.exe` in `bin\`.
        if dir.join("git.exe").is_file()
            && let Some(sh) = dir.parent().map(|git| git.join("bin").join("sh.exe"))
            && sh.is_file()
        {
            return Some(sh);
        }
    }
    None
}

/// On Windows the manifests run the `.cmd`: here each example is copied
/// with its Windows command pointed at its `.sh` instead, run by a POSIX
/// `sh` if this machine has one, and checked as the `.cmd` is. Elsewhere
/// the tests above already run the `.sh`.
fn the_sh_halves_run_where_sh_exists() {
    #[cfg(not(windows))]
    {
        println!("    (not Windows: the tests above ran the .sh halves)");
    }
    #[cfg(windows)]
    {
        let Some(sh) = find_sh() else {
            println!(
                "    (skipped: no POSIX sh here - none on PATH, no Git for Windows; PONDLET_TEST_SH names one)"
            );
            return;
        };
        println!("    (the .sh halves run by {})", sh.display());
        let env = Env::new();
        team_up(&env);
        let sh_text = path_str(&sh);
        let to_sh = |name: &str| {
            let script = format!("./{name}.sh");
            copy_mod(
                name,
                &env.root.as_path().join("sh").join(name),
                |text: String| {
                    let start = text.find("windows = [").unwrap();
                    let end = start + text[start..].find(']').unwrap() + 1;
                    format!(
                        "{}windows = ['{sh_text}', '{script}']{}",
                        &text[..start],
                        &text[end..]
                    )
                },
            )
        };
        check_digest(&env, &to_sh("digest"));
        check_nudge(&env, &to_sh("nudge"));
        check_on_blocked(&env, &to_sh("on-blocked"));
        // Last: it makes the workspace a git repository.
        check_changes(&env, &to_sh("changes"));
        env.stop_daemon();
    }
}
