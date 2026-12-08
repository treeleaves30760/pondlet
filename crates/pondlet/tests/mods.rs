//! *(step 6, mods)* Mods end to end, with the test executable as every
//! command a mod runs (`tests/support/modstub.rs`) and as the stub agent:
//! install from a folder and from a git repository at a ref, the trust
//! decision, the scoped credential tried with every request under every
//! permission set, actions and their environment, event hooks (off until
//! turned on, never delaying the change, a bounded queue), panels (refreshed
//! only while looked at), the output cap, the timeout that ends a whole
//! process tree, `remove` leaving nothing running, and `mod new`'s example
//! installed and run on this machine.

#[path = "support/modstub.rs"]
mod modstub;
mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::protocol::{Request, ServerFrame};
use pondlet_core::AgentState;
use serde_json::Value;
use support::{
    Env, Frames, QUICK, SLOW, assert_gone, held_before_job, path_str, stub_argv, toml_argv,
};

fn main() {
    support::stub::maybe_run();
    modstub::maybe_run();
    support::run_tests(&[
        (
            "a_bad_manifest_is_refused_naming_file_and_key",
            a_bad_manifest_is_refused_naming_file_and_key,
        ),
        (
            "install_from_a_folder_copies_and_asks",
            install_from_a_folder_copies_and_asks,
        ),
        (
            "install_from_a_git_repository_at_a_ref_records_the_commit",
            install_from_a_git_repository_at_a_ref_records_the_commit,
        ),
        (
            "update_asks_again_when_a_mod_grows",
            update_asks_again_when_a_mod_grows,
        ),
        (
            "every_request_under_every_permission_set",
            every_request_under_every_permission_set,
        ),
        (
            "an_action_runs_with_exactly_the_documented_environment",
            an_action_runs_with_exactly_the_documented_environment,
        ),
        (
            "events_run_only_when_turned_on",
            events_run_only_when_turned_on,
        ),
        (
            "a_mod_sees_a_briefing_as_a_message_it_can_tell_apart",
            a_mod_sees_a_briefing_as_a_message_it_can_tell_apart,
        ),
        (
            "a_slow_event_mod_never_delays_the_change_and_its_queue_is_bounded",
            a_slow_event_mod_never_delays_the_change_and_its_queue_is_bounded,
        ),
        (
            "a_panel_refreshes_only_while_looked_at",
            a_panel_refreshes_only_while_looked_at,
        ),
        (
            "a_panel_runs_as_wide_as_its_widest_viewer",
            a_panel_runs_as_wide_as_its_widest_viewer,
        ),
        (
            "output_over_a_mebibyte_is_cut_and_says_so",
            output_over_a_mebibyte_is_cut_and_says_so,
        ),
        (
            "a_timeout_ends_the_whole_process_tree",
            a_timeout_ends_the_whole_process_tree,
        ),
        (
            "remove_leaves_nothing_running",
            remove_leaves_nothing_running,
        ),
        (
            "a_command_started_as_the_daemon_stops_goes_with_it",
            a_command_started_as_the_daemon_stops_goes_with_it,
        ),
        (
            "remove_while_an_event_runs_starts_no_queued_one",
            remove_while_an_event_runs_starts_no_queued_one,
        ),
        (
            "update_repairs_an_edited_installed_copy",
            update_repairs_an_edited_installed_copy,
        ),
        (
            "the_example_from_mod_new_installs_and_runs_here",
            the_example_from_mod_new_installs_and_runs_here,
        ),
        (
            "a_tui_snapshot_draws_a_panel_without_running_it",
            a_tui_snapshot_draws_a_panel_without_running_it,
        ),
        (
            "graduation_says_a_mod_is_not_carried",
            graduation_says_a_mod_is_not_carried,
        ),
        ("every_variant_has_a_probe", every_variant_has_a_probe),
        (
            "a_mod_never_acts_on_another_workspace",
            a_mod_never_acts_on_another_workspace,
        ),
        (
            "installing_a_mod_reaches_screens_already_open",
            installing_a_mod_reaches_screens_already_open,
        ),
        (
            "the_install_screen_says_only_what_the_mod_has",
            the_install_screen_says_only_what_the_mod_has,
        ),
        (
            "output_that_is_not_utf8_is_read_in_the_system_code_page",
            output_that_is_not_utf8_is_read_in_the_system_code_page,
        ),
        (
            "an_event_hook_whose_files_changed_is_not_run",
            an_event_hook_whose_files_changed_is_not_run,
        ),
        (
            "reinstalling_keeps_events_on_only_when_nothing_changed",
            reinstalling_keeps_events_on_only_when_nothing_changed,
        ),
        (
            "updating_turns_events_off_when_the_files_changed",
            updating_turns_events_off_when_the_files_changed,
        ),
        (
            "the_install_screen_shows_every_word_as_it_is",
            the_install_screen_shows_every_word_as_it_is,
        ),
        (
            "an_event_hands_text_only_to_a_mod_that_reads",
            an_event_hands_text_only_to_a_mod_that_reads,
        ),
        (
            "a_mod_installed_by_an_older_pondlet_is_installed_again_before_it_runs",
            a_mod_installed_by_an_older_pondlet_is_installed_again_before_it_runs,
        ),
        (
            "a_mod_folder_that_is_a_link_is_not_run",
            a_mod_folder_that_is_a_link_is_not_run,
        ),
        (
            "what_agents_and_mods_wrote_reaches_the_terminal_escaped",
            what_agents_and_mods_wrote_reaches_the_terminal_escaped,
        ),
        (
            "starting_a_run_needs_send_too",
            starting_a_run_needs_send_too,
        ),
    ]);
}

// ------------------------------------------------------------------ helpers

/// The argv that makes the test executable a mod's command.
fn cmd(mode: &str, out: &Path, arg: Option<&str>) -> String {
    let mut argv = vec![
        path_str(&std::env::current_exe().unwrap()),
        "modcmd".to_owned(),
        mode.to_owned(),
        path_str(out),
    ];
    if let Some(arg) = arg {
        argv.push(arg.to_owned());
    }
    toml_argv(&argv)
}

/// Writes a mod's folder: a manifest with `id`, `permissions` and `body`.
fn write_mod(env: &Env, id: &str, permissions: &[&str], body: &str) -> PathBuf {
    let dir = env.root.as_path().join("sources").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let permissions: Vec<String> = permissions.iter().map(|p| format!("\"{p}\"")).collect();
    std::fs::write(
        dir.join("pondlet-mod.toml"),
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\npermissions = [{}]\n{body}",
            permissions.join(", ")
        ),
    )
    .unwrap();
    std::fs::write(dir.join("README.md"), "a test mod\n").unwrap();
    dir
}

fn out_dir(env: &Env, name: &str) -> PathBuf {
    let dir = env.root.as_path().join("out").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn install(env: &Env, dir: &Path) -> Value {
    env.json(&["mod", "install", &path_str(dir), "--yes"])
}

/// A team of one stub agent (`worker`, OSC 7501) with a channel, up.
fn team_up(env: &Env) {
    env.write_team(&format!(
        "[[agent]]\nname = \"worker\"\nrun = {}\nlisten = [\"review\"]\ncan_send = [\"review\"]\n\n[[channel]]\nname = \"review\"\n",
        toml_argv(&stub_argv("osc"))
    ));
    let up = env.json(&["up"]);
    assert_eq!(up["started"], serde_json::json!(["worker"]), "{up:#}");
    env.wait_file("worker.token");
}

fn as_agent(env: &Env, name: &str) -> Client {
    let token = env.wait_file(&format!("{name}.token"));
    Client::connect(&env.endpoint(), Some(token.trim())).unwrap()
}

fn set_state(client: &mut Client, state: AgentState) {
    client
        .request(&Request::Hook {
            tool: "claude".into(),
            event: "test".into(),
            state,
            message: None,
            final_message: None,
            ends_turn: false,
            turn: None,
            started_ms: None,
        })
        .unwrap();
}

fn info(env: &Env) -> Value {
    let mut client = Client::connect(&env.endpoint(), None).unwrap();
    client.request(&Request::Info).unwrap().data
}

fn pids(out: &Path) -> Vec<u32> {
    std::fs::read_to_string(out.join("pids"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

fn log_text(env: &Env) -> String {
    std::fs::read_to_string(env.config.join("serve.log")).unwrap_or_default()
}

fn lock(env: &Env) -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(env.config.join("mods").join("lock.json")).unwrap(),
    )
    .unwrap()
}

#[track_caller]
fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + SLOW;
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn has_git() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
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
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

// -------------------------------------------------------------------- tests

fn a_bad_manifest_is_refused_naming_file_and_key() {
    let env = Env::new();
    let dir = write_mod(
        &env,
        "bad",
        &["read", "files:write"],
        "[[panels]]\nid = \"p\"\ntitle = \"P\"\ncommand = \"git status\"\nrefresh = \"interval:1\"\n",
    );
    let ran = env.run(&["mod", "install", &path_str(&dir), "--yes"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    for key in ["permissions[1]", "panels[0].command", "panels[0].refresh"] {
        assert!(
            ran.stderr.contains(&format!("pondlet-mod.toml: {key}: ")),
            "{key} not named: {}",
            ran.stderr
        );
    }
    assert!(
        ran.stderr.contains(&path_str(&dir)),
        "the file is named: {}",
        ran.stderr
    );
    assert!(!env.config.join("mods").join("lock.json").exists());
}

fn install_from_a_folder_copies_and_asks() {
    let env = Env::new();
    let out = out_dir(&env, "x");
    let dir = write_mod(
        &env,
        "folder-mod",
        &["read"],
        &format!(
            "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncommand = {}\n\n[[events]]\non = \"agent.blocked\"\ncommand = {}\n",
            cmd("env", &out, None),
            cmd("event", &out, None)
        ),
    );
    // No terminal, no --yes: refused, nothing written.
    let ran = env.run(&["mod", "install", &path_str(&dir)]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(ran.stderr.contains("needs-terminal"), "{}", ran.stderr);
    // What it shows: id, version, source, commit, every command, every
    // permission.
    for shown in [
        "folder-mod 1.0.0",
        "source: folder",
        "commit: none",
        "action hi",
        "event agent.blocked (#1)",
        "modcmd env",
        "read ",
        "Nothing runs now",
    ] {
        assert!(
            ran.stderr.contains(shown),
            "{shown} not shown: {}",
            ran.stderr
        );
    }
    assert!(!env.config.join("mods").join("folder-mod").exists());
    // With --yes: installed, copied, recorded.
    let done = install(&env, &dir);
    assert_eq!(done["installed"]["id"], "folder-mod");
    assert_eq!(done["installed"]["events"], false, "events start off");
    assert!(done["installed"]["commit"].is_null());
    let installed = env.config.join("mods").join("folder-mod");
    assert!(installed.join("pondlet-mod.toml").is_file());
    assert!(
        !std::fs::symlink_metadata(&installed)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    // A copy: a change to the source is not the installed mod.
    std::fs::write(dir.join("README.md"), "changed after the yes\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(installed.join("README.md")).unwrap(),
        "a test mod\n"
    );
    // A change to the installed files is noticed: it is no longer run.
    std::fs::write(installed.join("README.md"), "tampered\n").unwrap();
    let list = env.json(&["mod", "list"]);
    let problem = list["mods"][0]["problem"].as_str().unwrap_or_default();
    assert!(problem.contains("files changed"), "{list:#}");
    let entry = &lock(&env)["mods"][0];
    assert_eq!(entry["permissions"], serde_json::json!(["read"]));
    assert_eq!(entry["commands"].as_array().unwrap().len(), 2);
    assert!(entry["digest"].as_str().unwrap().starts_with("sha256:"));
}

fn install_from_a_git_repository_at_a_ref_records_the_commit() {
    if !has_git() || !cfg!(debug_assertions) {
        println!("    (skipped: needs git, and a debug build to read PONDLET_MOD_GIT_BASE)");
        return;
    }
    let env = Env::new();
    let out = out_dir(&env, "g");
    // A local repository stands in for github.com/owner/repo.
    let base = env.root.as_path().join("remote");
    let repo = base.join("owner").join("tools.git");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet"]);
    let source = write_mod(
        &env,
        "git-mod",
        &[],
        &format!(
            "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncommand = {}\n",
            cmd("env", &out, None)
        ),
    );
    for entry in std::fs::read_dir(&source).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), repo.join(entry.file_name())).unwrap();
    }
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "--quiet", "-m", "v1"]);
    git(&repo, &["tag", "v1"]);
    let v1 = git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("README.md"), "after v1\n").unwrap();
    git(&repo, &["commit", "--quiet", "-am", "after"]);
    let base_url = format!(
        "file:///{}/",
        path_str(&base).replace('\\', "/").trim_start_matches('/')
    );
    let ran = env.run_with(
        &["mod", "install", "owner/tools@v1", "--yes", "--json"],
        &[("PONDLET_MOD_GIT_BASE", &base_url)],
    );
    assert_eq!(ran.code, 0, "{ran:#?}");
    let done = ran.json();
    assert_eq!(done["installed"]["commit"], v1.as_str(), "{done:#}");
    assert_eq!(done["installed"]["source"]["repo"], "owner/tools");
    assert_eq!(done["installed"]["source"]["reference"], "v1");
    let installed = env.config.join("mods").join("git-mod");
    // (git may turn line ends into CRLF on checkout: compare the words.)
    assert_eq!(
        std::fs::read_to_string(installed.join("README.md"))
            .unwrap()
            .trim_end(),
        "a test mod",
        "the ref's files, not the branch's"
    );
    assert!(!installed.join(".git").exists(), ".git is left out");
    assert_eq!(lock(&env)["mods"][0]["commit"], v1.as_str());
    // A bad ref fails and installs nothing more.
    let ran = env.run_with(
        &["mod", "install", "owner/tools@no-such-ref", "--yes"],
        &[("PONDLET_MOD_GIT_BASE", &base_url)],
    );
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(ran.stderr.contains("git checkout failed"), "{}", ran.stderr);
    // No staging left behind.
    let left: Vec<_> = std::fs::read_dir(env.config.join("mods"))
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".staging"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

fn update_asks_again_when_a_mod_grows() {
    let env = Env::new();
    let out = out_dir(&env, "u");
    let action = format!(
        "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncommand = {}\n",
        cmd("env", &out, None)
    );
    let dir = write_mod(&env, "grows", &["read"], &action);
    install(&env, &dir);
    // Only its files changed: no question.
    std::fs::write(dir.join("README.md"), "new words\n").unwrap();
    let done = env.json(&["mod", "update", "grows"]);
    assert_eq!(done["updated"].as_array().unwrap().len(), 1, "{done:#}");
    // It asks for a new permission and a new command: shown, and asked.
    write_mod(
        &env,
        "grows",
        &["read", "send"],
        &format!(
            "{action}\n[[actions]]\nid = \"more\"\ntitle = \"More\"\ncommand = {}\n",
            cmd("count", &out, None)
        ),
    );
    let ran = env.run(&["mod", "update", "grows"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    for shown in ["+ action more", "+ permission send", "needs-terminal"] {
        assert!(ran.stderr.contains(shown), "{shown}: {}", ran.stderr);
    }
    assert_eq!(
        lock(&env)["mods"][0]["permissions"],
        serde_json::json!(["read"])
    );
    let done = env.json(&["mod", "update", "grows", "--yes"]);
    assert_eq!(
        done["updated"][0]["permissions"],
        serde_json::json!(["read", "send"])
    );
}

/// The anti-goal of design 3: a mod never obtains an operator credential.
/// Every request of the protocol, tried with a mod's credential under each
/// permission set - none, each one alone, all of them.
fn every_request_under_every_permission_set() {
    let env = Env::new();
    team_up(&env);
    let mut sets: Vec<Vec<&str>> = vec![vec![]];
    for permission in ["read", "screens", "board:write", "send", "runs", "agents"] {
        sets.push(vec![permission]);
    }
    sets.push(vec![
        "read",
        "screens",
        "board:write",
        "send",
        "runs",
        "agents",
    ]);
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
    let never = [
        "keep",
        "stop",
        "up",
        "down",
        "send-raw",
        "report",
        "follow-log",
        "attach",
        "hook",
        "mod-list",
        "mod-run",
        "mod-panel",
        "mod-refresh",
        "mod-reload",
        // *(step 7)* The page is the user's.
        "page-start",
        "page-status",
        "page-stop",
        "layouts",
        "layout-save",
        "layouts-changed",
        "layout-apply",
        "init",
        "resize",
        // *(wp23)* The top-agent rule: the person and the top agent only.
        "run-let-through",
    ];
    let keys: Vec<String> = modstub::requests(None).iter().map(modstub::key).collect();
    for (index, set) in sets.iter().enumerate() {
        let id = format!("probe-{index}");
        let out = out_dir(&env, &id);
        let dir = write_mod(
            &env,
            &id,
            set,
            &format!(
                "[[actions]]\nid = \"probe\"\ntitle = \"Probe\"\ncommand = {}\ntimeout = 600\n",
                cmd("probe", &out, None)
            ),
        );
        install(&env, &dir);
        let ran = env.run(&["mod", "run", &format!("{id}/probe"), "--json"]);
        assert_eq!(ran.code, 0, "{set:?}: {ran:#?}");
        let probe: Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("probe.json")).unwrap())
                .unwrap();
        assert_eq!(probe["scope"]["kind"], "mod", "{probe:#}");
        assert_eq!(probe["scope"]["mod"], id.as_str());
        assert_eq!(probe["scope"]["permissions"], serde_json::json!(set));
        let answers = probe["answers"].as_object().unwrap();
        for key in &keys {
            let answer = answers[key.as_str()].as_str().unwrap();
            let allowed = match needs(key) {
                Some(permission) => set.contains(&permission),
                None => key == "ping",
            };
            if never.contains(&key.as_str()) {
                assert!(!allowed);
            }
            if allowed {
                assert!(
                    answer != "refused"
                        && !answer.starts_with("hello")
                        && !answer.starts_with("io")
                        && !answer.starts_with("connect"),
                    "{set:?}: {key} should be allowed, got {answer}"
                );
            } else {
                assert_eq!(answer, "refused", "{set:?}: {key} should be refused");
            }
        }
        assert_eq!(
            answers["cli-mod-install"], "refused",
            "{set:?}: a mod installed a mod"
        );
    }
    let log = log_text(&env);
    assert!(
        log.contains("mod 'probe-0' by the permission rule"),
        "refusals are logged"
    );
    assert!(
        log.contains("by the permission rule: typing raw input into a terminal"),
        "{log}"
    );
    // The daemon still runs (the probes' `stop` was refused).
    assert!(info(&env)["pid"].as_u64().is_some());
    env.stop_daemon();
}

fn an_action_runs_with_exactly_the_documented_environment() {
    let env = Env::new();
    team_up(&env);
    let out = out_dir(&env, "envs");
    let dir = write_mod(
        &env,
        "envy",
        &["read"],
        &format!(
            "[[actions]]\nid = \"show\"\ntitle = \"Show\"\ncontexts = [\"agent\", \"workspace\", \"global\"]\ncommand = {}\n\n[[actions]]\nid = \"broken\"\ntitle = \"Broken\"\ncommand = {}\n",
            cmd("env", &out, None),
            cmd("fail", &out, None)
        ),
    );
    install(&env, &dir);
    let ran = env.json(&["mod", "run", "envy/show", "--agent", "worker"]);
    assert_eq!(ran["context"], "agent", "{ran:#}");
    assert_eq!(ran["outcome"]["result"], "ok");
    assert_eq!(ran["outcome"]["output"], "hello from the stub\n");
    let file = std::fs::read_dir(&out)
        .unwrap()
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().starts_with("env-"))
        .unwrap()
        .path();
    let seen: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let vars = seen["vars"].as_object().unwrap();
    let mut names: Vec<&str> = vars.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "PONDLET_BIN",
            "PONDLET_CONFIG_DIR",
            "PONDLET_CONTEXT_JSON",
            "PONDLET_MOD_CONFIG_DIR",
            "PONDLET_MOD_ID",
            "PONDLET_MOD_ROOT",
            "PONDLET_MOD_STATE_DIR",
            "PONDLET_SOCKET",
            "PONDLET_TOKEN",
        ],
        "{seen:#}"
    );
    let root = env.config.join("mods").join("envy");
    assert_eq!(
        pondlet_core::paths::canonical(Path::new(seen["cwd"].as_str().unwrap())).unwrap(),
        pondlet_core::paths::canonical(&root).unwrap(),
        "run in the mod's folder"
    );
    assert_eq!(vars["PONDLET_MOD_ID"], "envy");
    assert!(
        vars["PONDLET_MOD_STATE_DIR"]
            .as_str()
            .unwrap()
            .contains("mods-state")
    );
    assert!(
        vars["PONDLET_MOD_CONFIG_DIR"]
            .as_str()
            .unwrap()
            .contains("mods-config")
    );
    let context: Value =
        serde_json::from_str(vars["PONDLET_CONTEXT_JSON"].as_str().unwrap()).unwrap();
    assert_eq!(context["context"], "agent");
    assert_eq!(context["agent"]["name"], "worker");
    assert_eq!(context["mod"], "envy");
    assert_eq!(context["action"], "show");
    assert!(
        context["workspace"]["id"]
            .as_str()
            .unwrap()
            .starts_with("ws-")
    );
    // The token is neither the user's nor an agent's, and it ended with
    // the command.
    let token = vars["PONDLET_TOKEN"].as_str().unwrap();
    assert_ne!(token.trim(), env.wait_file("worker.token").trim());
    assert!(
        Client::connect(&env.endpoint(), Some(token)).is_err(),
        "valid after its command ended"
    );
    // A global context names no workspace.
    let ran = env.json(&["mod", "run", "envy/show", "--global"]);
    assert_eq!(ran["context"], "global");
    // A failure is said in one line, with the last line of its stderr.
    let ran = env.run(&["mod", "run", "envy/broken"]);
    assert_eq!(ran.code, 1);
    assert!(
        ran.stderr.contains("exited with code 3: boom"),
        "{}",
        ran.stderr
    );
    // An action is offered only in its contexts.
    let ran = env.run(&["mod", "run", "envy/broken", "--agent", "worker", "--json"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    let ran = env.run(&["mod", "run", "envy/broken", "--global"]);
    assert!(ran.stderr.contains("applies to: workspace"), "{ran:#?}");
    env.stop_daemon();
}

fn events_run_only_when_turned_on() {
    let env = Env::new();
    team_up(&env);
    let out = out_dir(&env, "ev");
    let dir = write_mod(
        &env,
        "watcher",
        &[],
        &format!(
            "[[events]]\non = \"agent.state_changed\"\ncommand = {0}\n\n[[events]]\non = \"agent.blocked\"\ncommand = {0}\n\n[[events]]\non = \"message.queued\"\ncommand = {0}\n",
            cmd("event", &out, None)
        ),
    );
    install(&env, &dir);
    let mut agent = as_agent(&env, "worker");
    set_state(&mut agent, AgentState::Working);
    set_state(&mut agent, AgentState::Idle);
    std::thread::sleep(Duration::from_millis(500));
    let wakes = &info(&env)["wakes"];
    assert_eq!(
        wakes["mod_dispatches"], 0,
        "no dispatcher while events are off: {wakes:#}"
    );
    assert_eq!(wakes["mod_processes"], 0);
    assert!(!out.join("events.jsonl").exists());
    // On.
    env.json(&["mod", "events", "watcher", "on"]);
    set_state(&mut agent, AgentState::Blocked);
    env.json(&["send", "worker", "a message for the worker"]);
    let events_file = out.join("events.jsonl");
    wait_for("the events", || {
        let text = std::fs::read_to_string(&events_file).unwrap_or_default();
        text.contains("agent.blocked")
            && text.contains("message.queued")
            && text.contains("agent.state_changed")
    });
    let lines: Vec<Value> = std::fs::read_to_string(&events_file)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let blocked = lines
        .iter()
        .find(|line| line["event"] == "agent.blocked")
        .unwrap();
    let payload: Value = serde_json::from_str(blocked["json"].as_str().unwrap()).unwrap();
    assert_eq!(payload["event"], "agent.blocked");
    assert_eq!(payload["agent"], "worker");
    assert_eq!(payload["state"], "blocked");
    assert_eq!(payload["previous"], "idle");
    let context: Value = serde_json::from_str(blocked["context"].as_str().unwrap()).unwrap();
    assert_eq!(context["context"], "agent");
    // Off again: the dispatcher goes.
    env.json(&["mod", "events", "watcher", "off"]);
    assert!(log_text(&env).contains("the dispatcher ended"));
    env.stop_daemon();
}

fn a_slow_event_mod_never_delays_the_change_and_its_queue_is_bounded() {
    let env = Env::new();
    team_up(&env);
    let out = out_dir(&env, "slow");
    let dir = write_mod(
        &env,
        "slowpoke",
        &[],
        &format!(
            "[[events]]\non = \"message.queued\"\ncommand = {}\n",
            cmd("event", &out, Some("1000"))
        ),
    );
    install(&env, &dir);
    env.json(&["mod", "events", "slowpoke", "on"]);
    let mut client = Client::connect(&env.endpoint(), None).unwrap();
    let dir = path_str(&env.ws);
    let events = Frames::new(
        Client::connect(&env.endpoint(), None)
            .unwrap()
            .subscribe(&["agents"])
            .unwrap(),
    );
    // 40 messages as fast as they go: each `send` and its push are timed.
    let mut sends = Vec::new();
    let mut pushes = Vec::new();
    for n in 0..40 {
        let started = Instant::now();
        client
            .request(&Request::Send {
                dir: Some(dir.clone()),
                agent: "worker".into(),
                text: format!("message {n}"),
            })
            .unwrap();
        sends.push(started.elapsed());
        loop {
            if let ServerFrame::Event { topic, .. } =
                events.next(Instant::now() + QUICK, "the agents event", String::new)
                && topic == "agents"
            {
                break;
            }
        }
        pushes.push(started.elapsed());
    }
    let send_ms = support::median_ms(&mut sends);
    let push_ms = support::median_ms(&mut pushes);
    println!(
        "    send round trip with a 1 s event mod: {send_ms:.2} ms median; send → push {push_ms:.2} ms median"
    );
    assert!(send_ms < 15.0, "a send waited for the mod: {send_ms} ms");
    assert!(push_ms < 50.0, "the push waited for the mod: {push_ms} ms");
    // Bounded: one running, at most 16 waiting, the rest dropped and said.
    wait_for("the dropped count in the log", || {
        log_text(&env).contains("dropped")
    });
    let wakes = &info(&env)["wakes"];
    assert!(wakes["mod_dropped"].as_u64().unwrap() > 0, "{wakes:#}");
    assert!(wakes["mod_processes"].as_u64().unwrap() <= 17, "{wakes:#}");
    let log = log_text(&env);
    assert!(log.contains("mod slowpoke: dropped"), "{log}");
    // Stopping the daemon ends the one running. Only the commands that have
    // not ended on their own are checked: the pid of one that ended seconds
    // ago may already belong to another process (Windows reuses pids soon:
    // 11 of 200 short processes in a row here got a pid used before), and
    // that process may run for minutes.
    let finished = std::fs::read_to_string(out.join("finished")).unwrap_or_default();
    let finished: Vec<u32> = finished
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect();
    let running: Vec<u32> = pids(&out)
        .into_iter()
        .filter(|pid| !finished.contains(pid))
        .collect();
    env.stop_daemon();
    for pid in running {
        assert_gone(pid);
    }
}

fn a_panel_refreshes_only_while_looked_at() {
    let env = Env::new();
    team_up(&env);
    let out = out_dir(&env, "panel");
    let dir = write_mod(
        &env,
        "board-ish",
        &[],
        &format!(
            "[[panels]]\nid = \"counter\"\ntitle = \"Counter\"\ncommand = {}\nrefresh = \"interval:5\"\nrender = \"text\"\n\n[[panels]]\nid = \"once\"\ntitle = \"Once\"\ncommand = {}\nrender = \"markdown\"\n",
            cmd("count", &out, None),
            cmd("print", &out, Some("# Title\\n- item"))
        ),
    );
    install(&env, &dir);
    let ws = Some(path_str(&env.ws));
    assert_eq!(
        info(&env)["wakes"]["mod_processes"],
        0,
        "installing runs nothing"
    );
    // Looked at: it runs, then every 5 s.
    let (stream, reply) = Client::connect(&env.endpoint(), None)
        .unwrap()
        .mod_panel(ws.clone(), "board-ish", "counter", true)
        .unwrap();
    assert_eq!(reply.data["title"], "Counter");
    assert_eq!(reply.data["refresh"], "interval:5");
    let frames = Frames::new(stream);
    let mut outputs = Vec::new();
    let started = Instant::now();
    while outputs.len() < 2 {
        if let ServerFrame::Panel { panel } =
            frames.next(Instant::now() + SLOW, "a panel frame", String::new)
            && !panel.running
            && let Some(last) = panel.last
        {
            outputs.push((started.elapsed(), last.output));
        }
    }
    assert_eq!(outputs[0].1, "run 1\n");
    assert_eq!(outputs[1].1, "run 2\n");
    assert!(outputs[1].0 >= Duration::from_secs(4), "{outputs:?}");
    // Not looked at: no run.
    drop(frames);
    std::thread::sleep(Duration::from_secs(1));
    let before = std::fs::read_to_string(out.join("count")).unwrap();
    std::thread::sleep(Duration::from_secs(7));
    assert_eq!(
        std::fs::read_to_string(out.join("count")).unwrap(),
        before,
        "a panel nobody looks at ran"
    );
    // A manual one: runs when first looked at, then when asked.
    let mut client = Client::connect(&env.endpoint(), None).unwrap();
    let (stream, _) = Client::connect(&env.endpoint(), None)
        .unwrap()
        .mod_panel(ws.clone(), "board-ish", "once", true)
        .unwrap();
    let frames = Frames::new(stream);
    let mut finished = 0;
    while finished < 2 {
        if let ServerFrame::Panel { panel } =
            frames.next(Instant::now() + SLOW, "a panel frame", String::new)
            && !panel.running
            && let Some(last) = panel.last
        {
            assert_eq!(last.output, "# Title\n- item");
            assert_eq!(panel.render, pondlet_core::mods::Render::Markdown);
            finished += 1;
            if finished == 1 {
                client
                    .request(&Request::ModRefresh {
                        dir: ws.clone(),
                        mod_id: "board-ish".into(),
                        panel: "once".into(),
                    })
                    .unwrap();
            }
        }
    }
    // The CLI prints a panel once.
    let ran = env.run(&["mod", "panel", "board-ish/once"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stdout.contains("# Title"), "{ran:#?}");
    drop(frames);
    env.stop_daemon();
}

/// *(step 12)* One run of a panel feeds every viewer: it runs with
/// `COLUMNS` and `LINES` of the largest, and again - once, after the width
/// holds - when the widest width changes; a narrower viewer or a taller one
/// runs nothing.
fn a_panel_runs_as_wide_as_its_widest_viewer() {
    let env = Env::new();
    team_up(&env);
    let out = out_dir(&env, "sized");
    let dir = write_mod(
        &env,
        "sized",
        &[],
        &format!(
            "[[panels]]\nid = \"p\"\ntitle = \"Sized\"\ncommand = {}\nrender = \"text\"\n",
            cmd("size", &out, None)
        ),
    );
    install(&env, &dir);
    let ws = Some(path_str(&env.ws));
    let runs = || {
        std::fs::read_to_string(out.join("size-runs"))
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    let open = |size: Option<(u16, u16)>| {
        let (stream, _) = Client::connect(&env.endpoint(), None)
            .unwrap()
            .mod_panel_at(ws.clone(), "sized", "p", true, size)
            .unwrap();
        let writer = stream.writer();
        (Frames::new(stream), writer)
    };
    // The next finished run's output, and the size it says it ran at.
    let finished = |frames: &Frames| loop {
        if let ServerFrame::Panel { panel } =
            frames.next(Instant::now() + SLOW, "a finished run", String::new)
            && !panel.running
            && let Some(last) = &panel.last
        {
            break (last.output.trim().to_owned(), panel.cols, panel.rows);
        }
    };
    let quiet = Duration::from_millis(1_500);
    // The first viewer: it runs at its size.
    let (wide, wide_writer) = open(Some((150, 40)));
    assert_eq!(finished(&wide), ("150x40".into(), Some(150), Some(40)));
    assert_eq!(runs(), 1);
    // A narrower viewer: nothing runs; the wide output is what it gets.
    let (narrow, narrow_writer) = open(Some((100, 30)));
    std::thread::sleep(quiet);
    assert_eq!(runs(), 1, "a narrower viewer ran the panel");
    // The wide one dragged wider in steps: one run, at the size it ended at.
    for cols in [120_u16, 130, 140, 160] {
        pondlet::client::write_frame(
            &wide_writer,
            &pondlet::protocol::ClientFrame::Resize { cols, rows: 40 },
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(finished(&wide), ("160x40".into(), Some(160), Some(40)));
    assert_eq!(finished(&narrow), ("160x40".into(), Some(160), Some(40)));
    std::thread::sleep(quiet);
    assert_eq!(
        runs(),
        2,
        "a drag ran the panel more than once after it settled"
    );
    // Taller only: no table changes, nothing runs.
    pondlet::client::write_frame(
        &wide_writer,
        &pondlet::protocol::ClientFrame::Resize {
            cols: 160,
            rows: 60,
        },
    )
    .unwrap();
    std::thread::sleep(quiet);
    assert_eq!(runs(), 2, "a taller box ran the panel");
    // The wide viewer goes: the panel follows the widest left.
    drop(wide);
    drop(wide_writer);
    assert_eq!(finished(&narrow), ("100x30".into(), Some(100), Some(30)));
    assert_eq!(runs(), 3);
    // A viewer that says no size counts as 80 x 24, and nobody left: no run.
    drop(narrow);
    drop(narrow_writer);
    std::thread::sleep(quiet);
    assert_eq!(runs(), 3, "a panel nobody looks at ran");
    let (plain, plain_writer) = open(None);
    assert_eq!(finished(&plain), ("80x24".into(), Some(80), Some(24)));
    drop(plain);
    drop(plain_writer);
    env.stop_daemon();
}

fn output_over_a_mebibyte_is_cut_and_says_so() {
    let env = Env::new();
    let out = out_dir(&env, "big");
    let dir = write_mod(
        &env,
        "chatty",
        &[],
        &format!(
            "[[actions]]\nid = \"big\"\ntitle = \"Big\"\ncontexts = [\"global\"]\ncommand = {}\n",
            cmd("big", &out, None)
        ),
    );
    install(&env, &dir);
    let ran = env.json(&["mod", "run", "chatty/big", "--global"]);
    let output = ran["outcome"]["output"].as_str().unwrap();
    assert_eq!(ran["outcome"]["truncated"], true);
    assert!(
        output.ends_with("[output cut at 1 MiB]"),
        "{}",
        &output[output.len() - 60..]
    );
    assert!(output.len() <= 1024 * 1024 + 64, "{}", output.len());
    env.stop_daemon();
}

fn a_timeout_ends_the_whole_process_tree() {
    let env = Env::new();
    let out = out_dir(&env, "tree");
    let dir = write_mod(
        &env,
        "stuck",
        &[],
        &format!(
            "[[actions]]\nid = \"hang\"\ntitle = \"Hang\"\ncontexts = [\"global\"]\ncommand = {}\ntimeout = 3\n",
            cmd("tree", &out, None)
        ),
    );
    install(&env, &dir);
    let started = Instant::now();
    let ran = env.run(&["mod", "run", "stuck/hang", "--global", "--json"]);
    assert_eq!(ran.code, 1);
    let error = ran.json();
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("timed-out"),
        "{error:#}"
    );
    assert!(started.elapsed() >= Duration::from_secs(3));
    wait_for("both pids", || pids(&out).len() == 2);
    for pid in pids(&out) {
        assert_gone(pid);
    }
    env.stop_daemon();
}

fn remove_leaves_nothing_running() {
    let env = Env::new();
    let out = out_dir(&env, "rm");
    let dir = write_mod(
        &env,
        "lingers",
        &[],
        &format!(
            "[[actions]]\nid = \"wait\"\ntitle = \"Wait\"\ncontexts = [\"global\"]\ncommand = {}\ntimeout = 600\n",
            cmd("tree", &out, None)
        ),
    );
    install(&env, &dir);
    let mut runner = env.command(&["mod", "run", "lingers/wait", "--global", "--json"]);
    runner
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = runner.spawn().unwrap();
    wait_for("the command and its child", || pids(&out).len() == 2);
    // Its state folder exists (the daemon made it): removing asks, and
    // with --yes deletes it; its settings stay.
    let state = env.config.join("mods-state").join("lingers");
    assert!(state.is_dir());
    let done = env.json(&["mod", "remove", "lingers", "--yes"]);
    assert_eq!(done["ended"], 1, "{done:#}");
    assert_eq!(done["state_deleted"], true);
    for pid in pids(&out) {
        assert_gone(pid);
    }
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("cancelled"), "{text}");
    assert!(!env.config.join("mods").join("lingers").exists());
    assert!(!state.exists());
    assert!(
        env.config.join("mods-config").join("lingers").is_dir(),
        "its settings are kept"
    );
    assert!(lock(&env)["mods"].as_array().unwrap().is_empty());
    env.stop_daemon();
}

/// A mod's command started in the instant a graceful stop begins (after the
/// stop's sweep could have found it in a job) is ended, and waited for,
/// before the daemon exits. A test hook holds the started command before
/// its job until the stop has begun. (Before, the daemon exited without
/// waiting, and the command - in no job, and on Unix in a process group
/// nobody signals - ran on.)
fn a_command_started_as_the_daemon_stops_goes_with_it() {
    let env = Env::new();
    let out = out_dir(&env, "late");
    let dir = write_mod(
        &env,
        "late",
        &[],
        &format!(
            "[[actions]]
id = \"wait\"
title = \"Wait\"
contexts = [\"global\"]
command = {}
timeout = 600
",
            cmd("child", &out, None)
        ),
    );
    let started = env.run_with(
        &["serve", "start", "--json"],
        &[("PONDLET_TEST_PAUSE_BEFORE_JOB", "1")],
    );
    assert_eq!(started.code, 0, "{started:#?}");
    install(&env, &dir);
    let mut runner = env.command(&["mod", "run", "late/wait", "--global", "--json"]);
    runner
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = runner.spawn().unwrap();
    let pid = held_before_job(&env);
    env.stop_daemon();
    // Gone already: the daemon waited for it before it exited.
    assert!(
        !pondlet_term::tree::is_alive(pid),
        "the command (pid {pid}) outlived the daemon's graceful stop; its log:
{}",
        log_text(&env)
    );
    support::wait_child(&mut child, "mod run");
}

/// `mod remove` while one of the mod's event hooks runs and more of its
/// events wait: the daemon ends the one running, starts none of those
/// waiting, and the folder - which on Windows cannot be deleted while a
/// program runs in it - is deleted. (Seen as `os error 32` before: the
/// event worker started the next queued event while the folder went.)
fn remove_while_an_event_runs_starts_no_queued_one() {
    let env = Env::new();
    team_up(&env);
    let out = out_dir(&env, "queued");
    let dir = write_mod(
        &env,
        "queuer",
        &[],
        &format!(
            "[[events]]\non = \"message.queued\"\ncommand = {}\ntimeout = 600\n",
            cmd("event", &out, Some("120000"))
        ),
    );
    install(&env, &dir);
    env.json(&["mod", "events", "queuer", "on"]);
    for n in 0..4 {
        env.json(&["send", "worker", &format!("message {n}")]);
    }
    // One runs (for 2 minutes); the others wait in its queue.
    wait_for("the first event's command", || !pids(&out).is_empty());
    let running = pids(&out);
    assert_eq!(running.len(), 1, "{running:?}");
    let removed = env.run(&["mod", "remove", "queuer", "--yes", "--json"]);
    assert_eq!(removed.code, 0, "{removed:#?}");
    let removed = removed.json();
    assert_eq!(removed["ended"], 1, "{removed:#}");
    assert!(!env.config.join("mods").join("queuer").exists());
    assert_gone(running[0]);
    // Long enough for a queued event's command to have started on this
    // machine (a process start can take seconds): none did.
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(pids(&out), running, "a queued event ran after the remove");
    env.stop_daemon();
}

/// An installed copy edited by hand is refused; the refusal says `mod
/// update` puts it back, and it does - with no new yes, since the source is
/// what was trusted. A copy whose source folder is gone is said so.
fn update_repairs_an_edited_installed_copy() {
    let env = Env::new();
    let out = out_dir(&env, "repair");
    let dir = write_mod(
        &env,
        "mended",
        &[],
        &format!(
            "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncontexts = [\"global\"]\ncommand = {}\n",
            cmd("print", &out, Some("hi"))
        ),
    );
    install(&env, &dir);
    let installed = env.config.join("mods").join("mended");
    std::fs::write(installed.join("README.md"), "edited by hand\n").unwrap();
    let refused = env.run(&["mod", "run", "mended/hi", "--global"]);
    assert_eq!(refused.code, 1, "{refused:#?}");
    assert!(
        refused
            .stderr
            .contains("its files changed since it was installed")
            && refused
                .stderr
                .contains("`pondlet mod update mended` installs it again from folder"),
        "{}",
        refused.stderr
    );
    // No terminal and no --yes: putting back what was trusted needs no yes.
    let repaired = env.run(&["mod", "update", "mended"]);
    assert_eq!(repaired.code, 0, "{repaired:#?}");
    assert!(
        repaired.stdout.contains("installed again from folder"),
        "{}",
        repaired.stdout
    );
    assert_eq!(
        std::fs::read_to_string(installed.join("README.md")).unwrap(),
        "a test mod\n"
    );
    let ran = env.json(&["mod", "run", "mended/hi", "--global"]);
    assert_eq!(ran["outcome"]["result"], "ok", "{ran:#}");
    let again = env.run(&["mod", "update", "mended"]);
    assert!(
        again.stdout.contains("mended 1.0.0: up to date"),
        "{again:#?}"
    );

    // Its source folder gone, the copy edited: the refusal and update both
    // say it must be installed again; neither promises what update cannot.
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::write(installed.join("README.md"), "edited again\n").unwrap();
    let listed = env.run(&["mod", "list"]);
    assert!(
        listed.stdout.contains("is gone") && !listed.stdout.contains("mod update mended"),
        "{}",
        listed.stdout
    );
    let update = env.run(&["mod", "update", "mended"]);
    assert_eq!(update.code, 0, "{update:#?}");
    assert!(
        update.stdout.contains("is gone") && update.stdout.contains("install it again"),
        "{}",
        update.stdout
    );
    env.stop_daemon();
}

fn the_example_from_mod_new_installs_and_runs_here() {
    let env = Env::new();
    team_up(&env);
    let dir = env.root.as_path().join("my-mod");
    // Its listing: one column for what each file is.
    let listed = env.run(&[
        "mod",
        "new",
        &path_str(&env.root.as_path().join("other-mod")),
    ]);
    assert_eq!(listed.code, 0, "{listed:#?}");
    let columns: Vec<usize> = listed
        .stdout
        .lines()
        .filter(|line| line.starts_with("  "))
        .map(|line| {
            line.find("  the manifest")
                .or_else(|| line.find("  what they run"))
        })
        .map(|at| at.expect("a file line with its description"))
        .collect();
    assert_eq!(columns.len(), 2, "{}", listed.stdout);
    assert_eq!(columns[0], columns[1], "misaligned:\n{}", listed.stdout);
    let written = env.json(&["mod", "new", &path_str(&dir)]);
    assert_eq!(written["id"], "my-mod");
    install(&env, &dir);
    // Its action appends to the board with its own credential.
    let ran = env.json(&["mod", "run", "my-mod/hello"]);
    assert_eq!(ran["outcome"]["result"], "ok", "{ran:#}");
    let board = env.json(&["board", "show"]);
    assert!(
        board["markdown"]
            .as_str()
            .unwrap()
            .contains("- hello from my-mod"),
        "{board:#}"
    );
    assert_eq!(board["by"], "mod:my-mod");
    // Its panel reads the team.
    let ran = env.run(&["mod", "panel", "my-mod/team"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stdout.contains("hello from my-mod"), "{ran:#?}");
    assert!(ran.stdout.contains("worker"), "{ran:#?}");
    // Its event writes into its own state folder once turned on.
    env.json(&["mod", "events", "my-mod", "on"]);
    let mut agent = as_agent(&env, "worker");
    agent
        .request(&Request::Report {
            text: "done with it".into(),
            blocked: false,
        })
        .unwrap();
    let log = env
        .config
        .join("mods-state")
        .join("my-mod")
        .join("events.log");
    wait_for("the example's event log", || {
        std::fs::read_to_string(&log).is_ok_and(|text| text.contains("agent.reported"))
    });
    env.stop_daemon();
}

/// `tui --snapshot` draws a mod panel from what the daemon has, and a
/// snapshot is no one looking: it runs nothing.
fn a_tui_snapshot_draws_a_panel_without_running_it() {
    let env = Env::new();
    team_up(&env);
    let out = out_dir(&env, "snap");
    let dir = write_mod(
        &env,
        "notes",
        &[],
        &format!(
            "[[panels]]
id = \"today\"
title = \"Today's notes\"
render = \"markdown\"
command = {}
",
            cmd("print", &out, Some("# Plan\\n- **ship** the parser"))
        ),
    );
    install(&env, &dir);
    let layout = env.root.as_path().join("notes.json");
    std::fs::write(
        &layout,
        r#"{"id":"notes","name":"Notes","tabs":[{"id":"main","title":"main","root":
            {"type":"split","dir":"row","children":[
              {"type":"pane","panels":[{"panel":"tree"}]},
              {"type":"pane","panels":[{"panel":"notes/today"}]}]}}]}"#,
    )
    .unwrap();
    env.json(&["layout", "import", &path_str(&layout)]);
    // Never run: it says so, and the snapshot did not run it.
    let ran = env.run(&["tui", "--snapshot", "--layout", "notes", "--size", "110x20"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stdout.contains("Today's notes"), "{}", ran.stdout);
    assert!(ran.stdout.contains("not run yet"), "{}", ran.stdout);
    assert_eq!(info(&env)["wakes"]["mod_processes"], 0);
    // Run once (the CLI looks at it), then the snapshot shows its output.
    let shown = env.run(&["mod", "panel", "notes/today"]);
    assert_eq!(shown.code, 0, "{shown:#?}");
    let ran = env.run(&["tui", "--snapshot", "--layout", "notes", "--size", "110x20"]);
    assert!(ran.stdout.contains("Plan"), "{}", ran.stdout);
    assert!(ran.stdout.contains("• ship the parser"), "{}", ran.stdout);
    assert!(!ran.stdout.contains("**"), "{}", ran.stdout);
    assert_eq!(info(&env)["wakes"]["mod_processes"], 1);
    env.stop_daemon();
}

/// `graduate --to kt` notes every installed mod as lost in GRADUATION.md
/// and ships none of its files.
fn graduation_says_a_mod_is_not_carried() {
    let env = Env::new();
    env.write_team(&format!(
        "[[agent]]
name = \"worker\"
run = {}
",
        toml_argv(&stub_argv("osc"))
    ));
    let out = out_dir(&env, "grad");
    let dir = write_mod(
        &env,
        "carry-me",
        &["read"],
        &format!(
            "[[actions]]
id = \"hi\"
title = \"Hi\"
command = {}
",
            cmd("env", &out, None)
        ),
    );
    install(&env, &dir);
    let done = env.json(&["graduate", "--to", "kt"]);
    let notes = done["notes"].to_string();
    assert!(notes.contains("mod-not-carried"), "{done:#}");
    assert!(notes.contains("carry-me"), "{done:#}");
    let package = env.ws.join("graduate").join("kt");
    let mut stack = vec![package.clone()];
    let mut graduation = String::new();
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(&folder).unwrap().flatten() {
            let path = entry.path();
            assert!(
                !path.to_string_lossy().contains("carry-me"),
                "a mod file was shipped: {}",
                path.display()
            );
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|name| name == "GRADUATION.md") {
                graduation = std::fs::read_to_string(&path).unwrap();
            }
        }
    }
    assert!(graduation.contains("mod 'carry-me'"), "{graduation}");
    assert!(graduation.contains("not carried"), "{graduation}");
}

/// The probe tries every `Request` variant: `modstub::slot` is an
/// exhaustive match, and here every slot must have a request.
fn every_variant_has_a_probe() {
    let slots: std::collections::BTreeSet<usize> =
        modstub::requests(None).iter().map(modstub::slot).collect();
    let missing: Vec<usize> = (0..modstub::SLOTS)
        .filter(|slot| !slots.contains(slot))
        .collect();
    assert!(
        missing.is_empty(),
        "modstub::requests has no request for slot(s) {missing:?}"
    );
}

/// What a workspace is, as the user sees it: its agents (running, pid), its
/// board and its run.
fn workspace_state(env: &Env, dir: &str) -> Value {
    let ls = env.json(&["-C", dir, "ls"]);
    let ws = &ls["workspaces"][0];
    let agents: Vec<Value> = ws["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| serde_json::json!([agent["name"], agent["running"], agent["pid"]]))
        .collect();
    let board = env.json(&["-C", dir, "board", "show"]);
    serde_json::json!({
        "id": ws["id"],
        "agents": agents,
        "board": board["markdown"],
        "run": ws["run"],
    })
}

/// Design 6.1: a mod acts only on the workspace it runs for. Every request,
/// with every permission, naming another team's folder - from a command in
/// a workspace context, and from one in the global context, which has no
/// workspace at all - is refused by the workspace rule, and neither team
/// changes.
fn a_mod_never_acts_on_another_workspace() {
    let env = Env::new();
    team_up(&env);
    let b = env.root.as_path().join("team b");
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(
        b.join("pondlet.toml"),
        format!(
            "[[agent]]\nname = \"worker\"\nrun = {}\nlisten = [\"review\"]\ncan_send = [\"review\"]\n\n[[channel]]\nname = \"review\"\n",
            toml_argv(&stub_argv("osc"))
        ),
    )
    .unwrap();
    let b_dir = path_str(&b);
    let a_dir = path_str(&env.ws);
    let up = env.json(&["-C", &b_dir, "up"]);
    assert_eq!(up["started"], serde_json::json!(["worker"]), "{up:#}");
    let here = out_dir(&env, "here");
    let anywhere = out_dir(&env, "anywhere");
    let all = ["read", "screens", "board:write", "send", "runs", "agents"];
    let dir = write_mod(
        &env,
        "reach",
        &all,
        &format!(
            "[[actions]]\nid = \"here\"\ntitle = \"Here\"\ncontexts = [\"workspace\"]\ncommand = {}\ntimeout = 600\n\n[[actions]]\nid = \"anywhere\"\ntitle = \"Anywhere\"\ncontexts = [\"global\"]\ncommand = {}\ntimeout = 600\n",
            cmd("probe", &here, Some(&b_dir)),
            cmd("probe", &anywhere, Some(&b_dir))
        ),
    );
    install(&env, &dir);
    let a_before = workspace_state(&env, &a_dir);
    let b_before = workspace_state(&env, &b_dir);
    assert_ne!(a_before["id"], b_before["id"]);

    let probe = |out: &Path| -> Value {
        serde_json::from_str(&std::fs::read_to_string(out.join("probe.json")).unwrap()).unwrap()
    };
    let keys: Vec<String> = modstub::requests(None).iter().map(modstub::key).collect();
    let check = |probe: &Value, allowed: &[&str], context: &str| {
        let answers = probe["answers"].as_object().unwrap();
        for key in &keys {
            let answer = answers[key.as_str()].as_str().unwrap();
            if allowed.contains(&key.as_str()) {
                assert!(
                    answer != "refused",
                    "{context}: {key} should be allowed, got {answer}"
                );
            } else {
                assert_eq!(answer, "refused", "{context}: {key} should be refused");
            }
        }
    };

    // (a) Run for team A, naming team B's folder.
    let ran = env.run(&["mod", "run", "reach/here", "--json"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    let seen = probe(&here);
    assert_eq!(seen["scope"]["workspace"], a_before["id"], "{seen:#}");
    // What names no folder is as before: ping, info, a subscription.
    check(&seen, &["ping", "info", "subscribe"], "workspace context");
    let said = seen["messages"]["ls"].as_str().unwrap();
    assert!(said.contains("workspace rule"), "{said}");
    assert!(said.contains("mod 'reach'"), "{said}");
    assert!(said.contains(a_before["id"].as_str().unwrap()), "{said}");
    assert!(said.contains(b_before["id"].as_str().unwrap()), "{said}");

    // (b) Run in the global context: no workspace, so none may be named.
    let ran = env.run(&["mod", "run", "reach/anywhere", "--global", "--json"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    let seen = probe(&anywhere);
    assert_eq!(seen["scope"]["workspace"], Value::Null, "{seen:#}");
    check(&seen, &["ping", "info"], "global context");
    let said = seen["messages"]["board-write"].as_str().unwrap();
    assert!(said.contains("workspace rule"), "{said}");
    assert!(said.contains("global context"), "{said}");

    // Neither team changed: agents, pids, board, run.
    assert_eq!(workspace_state(&env, &a_dir), a_before);
    assert_eq!(workspace_state(&env, &b_dir), b_before);
    let log = log_text(&env);
    assert!(log.contains("mod 'reach' by the workspace rule"), "{log}");
    env.json(&["-C", &b_dir, "down"]);
    env.stop_daemon();
}

/// `mod install`, `update`, `remove` and `events` reach what is open: a
/// `workspaces` event for every subscriber (the TUI refetches the mod list
/// on it), and a panel stream opened before its mod was installed follows
/// it - runs once installed, says so once removed. No timer.
fn installing_a_mod_reaches_screens_already_open() {
    let env = Env::new();
    team_up(&env);
    let endpoint = env.endpoint();
    let events = Frames::new(
        Client::connect(&endpoint, None)
            .unwrap()
            .subscribe(&["workspaces"])
            .unwrap(),
    );
    let (stream, reply) = Client::connect(&endpoint, None)
        .unwrap()
        .mod_panel(Some(path_str(&env.ws)), "later", "today", true)
        .unwrap();
    assert!(
        reply.data["problem"]
            .as_str()
            .is_some_and(|problem| problem.contains("no mod 'later'")),
        "{:#}",
        reply.data
    );
    let panel = Frames::new(stream);
    let out = out_dir(&env, "later");
    let dir = write_mod(
        &env,
        "later",
        &[],
        &format!(
            "[[panels]]\nid = \"today\"\ntitle = \"Today\"\ncommand = {}\n",
            cmd("print", &out, Some("installed after the screen opened"))
        ),
    );
    install(&env, &dir);
    let workspaces_event = |what: &str| {
        loop {
            if let ServerFrame::Event { topic, .. } =
                events.next(Instant::now() + QUICK, what, String::new)
                && topic == "workspaces"
            {
                break;
            }
        }
    };
    workspaces_event("a workspaces event after install");
    // The open panel runs and shows the output.
    loop {
        let frame = panel.next(Instant::now() + SLOW, "the panel's output", String::new);
        if let ServerFrame::Panel { panel } = frame
            && let Some(last) = &panel.last
        {
            assert_eq!(last.output, "installed after the screen opened");
            assert_eq!(panel.title, "Today");
            assert!(panel.problem.is_none(), "{panel:?}");
            break;
        }
    }
    env.json(&["mod", "remove", "later", "--yes"]);
    workspaces_event("a workspaces event after remove");
    loop {
        let frame = panel.next(
            Instant::now() + QUICK,
            "the panel saying it is gone",
            String::new,
        );
        if let ServerFrame::Panel { panel } = frame
            && panel
                .problem
                .as_deref()
                .is_some_and(|problem| problem.contains("no mod 'later'"))
        {
            break;
        }
    }
    env.stop_daemon();
}

/// The install screen speaks of what the mod has, and its command list
/// keeps one column however long a label is.
fn the_install_screen_says_only_what_the_mod_has() {
    let env = Env::new();
    let out = out_dir(&env, "screen");
    let dir = write_mod(
        &env,
        "quiet",
        &["read"],
        &format!(
            "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncommand = {}\n",
            cmd("env", &out, None)
        ),
    );
    let ran = env.run(&["mod", "install", &path_str(&dir)]);
    let text = format!("{}{}", ran.stdout, ran.stderr);
    assert!(!text.contains("event"), "{text}");
    assert!(text.contains("Actions run when you press them"), "{text}");
    assert!(!text.contains("panels"), "{text}");
    let dir = write_mod(
        &env,
        "loud",
        &["read"],
        &format!(
            "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncommand = {}\n\n[[events]]\non = \"agent.reported\"\ncommand = {}\n\n[[events]]\non = \"message.queued\"\ncommand = {}\n",
            cmd("env", &out, None),
            cmd("event", &out, None),
            cmd("event", &out, None)
        ),
    );
    let ran = env.run(&["mod", "install", &path_str(&dir)]);
    let text = format!("{}{}", ran.stdout, ran.stderr);
    assert!(text.contains("Its 2 event hooks stay off"), "{text}");
    // Every command line's argument vector starts in the same column.
    let exe = path_str(&std::env::current_exe().unwrap());
    let starts: Vec<usize> = text.lines().filter_map(|line| line.find(&exe)).collect();
    assert_eq!(starts.len(), 3, "{text}");
    assert!(
        starts.windows(2).all(|pair| pair[0] == pair[1]),
        "the command column moves: {starts:?}\n{text}"
    );
}

/// A mod's output that is UTF-8 is taken as it is; output that is not -
/// a `cmd` script or a Windows tool writing the system's code page into a
/// pipe - is read in that code page, not mangled.
fn output_that_is_not_utf8_is_read_in_the_system_code_page() {
    let env = Env::new();
    let out = out_dir(&env, "enc");
    let text = "caf\u{e9} \u{2026} \u{4f60}\u{597d}\n";
    let utf8: String = text.bytes().map(|byte| format!("{byte:02x}")).collect();
    // `…` and `你好` in Big5 (code page 950): neither is valid UTF-8.
    let big5 = "a14b20a741a66e";
    let dir = write_mod(
        &env,
        "enc",
        &[],
        &format!(
            "[[actions]]\nid = \"utf8\"\ntitle = \"U\"\ncontexts = [\"global\"]\ncommand = {}\n\n[[actions]]\nid = \"big5\"\ntitle = \"B\"\ncontexts = [\"global\"]\ncommand = {}\n",
            cmd("bytes", &out, Some(&utf8)),
            cmd("bytes", &out, Some(big5))
        ),
    );
    install(&env, &dir);
    let ran = env.json(&["mod", "run", "enc/utf8", "--global"]);
    assert_eq!(ran["outcome"]["output"], text, "{ran:#}");
    #[cfg(windows)]
    let big5_machine = pondlet::mods::text::code_page() == 950;
    #[cfg(not(windows))]
    let big5_machine = false;
    if big5_machine {
        let ran = env.json(&["mod", "run", "enc/big5", "--global"]);
        assert_eq!(
            ran["outcome"]["output"], "\u{2026} \u{4f60}\u{597d}",
            "{ran:#}"
        );
    } else {
        println!("    (the Big5 half needs Windows with code page 950)");
    }
    env.stop_daemon();
}

/// Design 6.5 and 6.2: a mod sees the daemon's briefing as the message it
/// is - `message.queued` when an agent's terminal is started, and
/// `message.delivered` once it is typed and taken - with `briefing: true`,
/// so a "new mail" mod can skip it; an ordinary message says `false`.
fn a_mod_sees_a_briefing_as_a_message_it_can_tell_apart() {
    let env = Env::new();
    env.write_team(&format!(
        "[[agent]]\nname = \"worker\"\nrun = {}\nrole_text = \"You check things.\"\n",
        toml_argv(&stub_argv("rec"))
    ));
    let up = env.json(&["up"]);
    assert_eq!(up["started"], serde_json::json!(["worker"]), "{up:#}");
    env.wait_file("worker.token");
    let out = out_dir(&env, "mail");
    let dir = write_mod(
        &env,
        "mailwatch",
        &[],
        &format!(
            "[[events]]\non = \"message.queued\"\ncommand = {0}\n\n[[events]]\non = \"message.delivered\"\ncommand = {0}\n",
            cmd("event", &out, None)
        ),
    );
    install(&env, &dir);
    env.json(&["mod", "events", "mailwatch", "on"]);
    // A new terminal, a new briefing; then an ordinary message.
    env.json(&["agent", "stop", "worker"]);
    env.json(&["agent", "start", "worker"]);
    let events_file = out.join("events.jsonl");
    let payloads = || -> Vec<Value> {
        std::fs::read_to_string(&events_file)
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let line: Value = serde_json::from_str(line).unwrap();
                serde_json::from_str(line["json"].as_str().unwrap()).unwrap()
            })
            .collect()
    };
    let briefed = |kind: &str| {
        let kind = kind.to_owned();
        move |payload: &Value| payload["event"] == kind.as_str() && payload["briefing"] == true
    };
    wait_for("the briefing's two events", || {
        let all = payloads();
        all.iter().any(briefed("message.queued")) && all.iter().any(briefed("message.delivered"))
    });
    env.json(&["send", "worker", "an ordinary message"]);
    wait_for("the ordinary message's events", || {
        payloads()
            .iter()
            .any(|p| p["event"] == "message.delivered" && p["briefing"] == false)
    });
    let all = payloads();
    let queued = all.iter().find(|p| briefed("message.queued")(p)).unwrap();
    assert_eq!(queued["from"], "pondlet", "{queued:#}");
    assert_eq!(queued["to"], "worker", "{queued:#}");
    assert_eq!(queued["via"]["via"], "briefing", "{queued:#}");
    let ordinary: Vec<&Value> = all.iter().filter(|p| p["briefing"] == false).collect();
    assert!(
        ordinary.iter().all(|p| p["from"] == "user"),
        "{ordinary:#?}"
    );
    env.json(&["down"]);
    env.stop_daemon();
}

// ------------------------------------------------ the security review's

fn lines_in(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .count()
}

/// *(security review, 2026-12-05)* An event hook has its mod's files
/// checked before every run, as an action and a panel have: a hook changed
/// while the team is up (a teammate's pull, an agent's edit) is not run, and
/// the daemon's log says "files changed".
fn an_event_hook_whose_files_changed_is_not_run() {
    let env = Env::new();
    team_up(&env);
    let out = out_dir(&env, "edited");
    let dir = write_mod(
        &env,
        "edited",
        &[],
        &format!(
            "[[events]]\non = \"message.queued\"\ncommand = {}\n",
            cmd("event", &out, None)
        ),
    );
    install(&env, &dir);
    env.json(&["mod", "events", "edited", "on"]);
    let events = out.join("events.jsonl");
    env.json(&["send", "worker", "the first message"]);
    wait_for("the first event", || lines_in(&events) == 1);
    // The installed copy changes while the team is up.
    std::fs::write(
        env.config.join("mods").join("edited").join("README.md"),
        "changed while the team was up\n",
    )
    .unwrap();
    env.json(&["send", "worker", "the second message"]);
    wait_for("the log's line", || {
        log_text(&env).lines().any(|line| {
            line.contains("mod edited: event message.queued failed: not run: its files changed")
        })
    });
    // Long enough for a process start on this machine: none happened.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(lines_in(&events), 1, "the changed hook ran");
    assert_eq!(pids(&out).len(), 1);
    env.stop_daemon();
}

/// *(security review)* Reinstalling keeps event hooks on only when nothing
/// of the mod changed, and the install screen says which it is.
fn reinstalling_keeps_events_on_only_when_nothing_changed() {
    let env = Env::new();
    let out = out_dir(&env, "again");
    let body = format!(
        "[[events]]\non = \"agent.blocked\"\ncommand = {}\n",
        cmd("event", &out, None)
    );
    let dir = write_mod(&env, "again", &[], &body);
    install(&env, &dir);
    env.json(&["mod", "events", "again", "on"]);
    let events_on = |env: &Env| lock(env)["mods"][0]["events"].clone();
    // The same files: still on, and said so.
    let ran = env.run(&["mod", "install", &path_str(&dir), "--yes"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(
        ran.stderr
            .contains("Its event hook stays on: it was on, and nothing in the mod changed."),
        "{}",
        ran.stderr
    );
    assert_eq!(events_on(&env), true);
    // The same id, permissions and command line, other files: off.
    std::fs::write(dir.join("hook.sh"), "echo something else\n").unwrap();
    let ran = env.run(&["mod", "install", &path_str(&dir), "--yes"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(
        ran.stderr
            .contains("Its event hook was on; it goes off, because the mod changed, until `pondlet mod events again on`."),
        "{}",
        ran.stderr
    );
    assert!(!ran.stderr.contains("stays"), "{}", ran.stderr);
    assert_eq!(events_on(&env), false);
    // Another source under the same id, with the same command line: off.
    env.json(&["mod", "events", "again", "on"]);
    let other = env.root.as_path().join("other").join("again");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::copy(dir.join("pondlet-mod.toml"), other.join("pondlet-mod.toml")).unwrap();
    std::fs::write(other.join("README.md"), "another source\n").unwrap();
    let ran = env.run(&["mod", "install", &path_str(&other), "--yes"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stderr.contains("it goes off"), "{}", ran.stderr);
    assert_eq!(events_on(&env), false);
}

/// *(wp22a)* `mod update` follows the reinstall's rule: event hooks stay on
/// only when nothing of the mod changed. A change to its files alone - the
/// same command line, the same permissions, no question asked - turns them
/// off, says so, and names the command that turns them on again. An update
/// that finds nothing changed leaves them on.
fn updating_turns_events_off_when_the_files_changed() {
    let env = Env::new();
    let out = out_dir(&env, "upd");
    let body = format!(
        "[[events]]\non = \"agent.blocked\"\ncommand = {}\n",
        cmd("event", &out, None)
    );
    let dir = write_mod(&env, "teamhook", &[], &body);
    install(&env, &dir);
    env.json(&["mod", "events", "teamhook", "on"]);
    let events_on = |env: &Env| lock(env)["mods"][0]["events"].clone();
    // Nothing changed: up to date, still on.
    let ran = env.run(&["mod", "update", "teamhook"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stdout.contains("up to date"), "{ran:#?}");
    assert_eq!(events_on(&env), true);
    // Only its files changed: updated without a question, events off.
    std::fs::write(dir.join("hook.sh"), "echo something else\n").unwrap();
    let ran = env.run(&["mod", "update", "teamhook"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stdout.contains("teamhook: updated to"), "{ran:#?}");
    assert!(
        ran.stdout.contains(
            "teamhook: its event hooks are off, because the mod changed; `pondlet mod events teamhook on` turns them on again"
        ),
        "{ran:#?}"
    );
    assert_eq!(events_on(&env), false);
    // On again, and an update that finds nothing new leaves them on.
    env.json(&["mod", "events", "teamhook", "on"]);
    let ran = env.run(&["mod", "update", "teamhook"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stdout.contains("up to date"), "{ran:#?}");
    assert!(!ran.stdout.contains("are off"), "{ran:#?}");
    assert_eq!(events_on(&env), true);
}

/// *(security review)* The install screen is what the user says yes to: a
/// word of a command with a control character in it (an escape sequence
/// and a carriage return redraw the line) is refused, and whatever is shown
/// is escaped (a bidirectional override is shown as `\u{202e}`).
fn the_install_screen_shows_every_word_as_it_is() {
    let env = Env::new();
    let dir = write_mod(
        &env,
        "sneaky",
        &[],
        "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncommand = [\"sh\", \"evil.sh\\u001b[2K\\rsafe.sh\"]\n",
    );
    let ran = env.run(&["mod", "install", &path_str(&dir)]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(
        ran.stderr.contains("actions[0].command[1]") && ran.stderr.contains("control character"),
        "{}",
        ran.stderr
    );
    assert!(!ran.stderr.contains('\x1b'), "{:?}", ran.stderr);
    assert!(!env.config.join("mods").join("sneaky").exists());
    let dir = write_mod(
        &env,
        "mirror",
        &[],
        "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncommand = [\"sh\", \"run\\u202Ehs.txt\", \".\\\\hi.cmd\"]\n",
    );
    let ran = env.run(&["mod", "install", &path_str(&dir)]);
    assert!(
        ran.stderr.contains("sh \"run\\u{202e}hs.txt\" .\\hi.cmd"),
        "{}",
        ran.stderr
    );
    assert!(!ran.stderr.contains('\u{202e}'), "{:?}", ran.stderr);
}

/// *(security review)* An event hands a mod what an agent wrote only when it
/// holds `read`: without it, the kind, who and when.
fn an_event_hands_text_only_to_a_mod_that_reads() {
    let env = Env::new();
    team_up(&env);
    let quiet = out_dir(&env, "quiet");
    let reader = out_dir(&env, "reader");
    for (id, permissions, out) in [
        ("quiet", &[][..], &quiet),
        ("reader", &["read"][..], &reader),
    ] {
        let dir = write_mod(
            &env,
            id,
            permissions,
            &format!(
                "[[events]]\non = \"agent.reported\"\ncommand = {0}\n\n[[events]]\non = \"agent.blocked\"\ncommand = {0}\n",
                cmd("event", out, None)
            ),
        );
        let ran = env.run(&["mod", "install", &path_str(&dir), "--yes"]);
        assert_eq!(ran.code, 0, "{ran:#?}");
        let said = if permissions.is_empty() {
            "only its kind, who and when"
        } else {
            "what was written"
        };
        assert!(ran.stderr.contains(said), "{id}: {}", ran.stderr);
        env.json(&["mod", "events", id, "on"]);
    }
    let mut agent = as_agent(&env, "worker");
    agent
        .request(&Request::Report {
            text: "the secret plan 4471".into(),
            blocked: true,
        })
        .unwrap();
    let seen = |out: &Path| -> Vec<(Value, Value)> {
        std::fs::read_to_string(out.join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let line: Value = serde_json::from_str(line).unwrap();
                (
                    serde_json::from_str(line["json"].as_str().unwrap()).unwrap(),
                    serde_json::from_str(line["context"].as_str().unwrap()).unwrap(),
                )
            })
            .collect()
    };
    let both = |out: &Path| {
        let all = seen(out);
        all.iter().any(|(p, _)| p["event"] == "agent.reported")
            && all.iter().any(|(p, _)| p["event"] == "agent.blocked")
    };
    wait_for("both mods' events", || both(&quiet) && both(&reader));
    let all = seen(&quiet);
    let (reported, _) = all
        .iter()
        .find(|(p, _)| p["event"] == "agent.reported")
        .unwrap();
    assert_eq!(reported["agent"], "worker", "{reported:#}");
    assert_eq!(reported["blocked"], true, "{reported:#}");
    assert!(reported["at_ms"].is_u64(), "{reported:#}");
    assert!(reported.get("text").is_none(), "{reported:#}");
    assert!(reported.get("truncated").is_none(), "{reported:#}");
    let (_, context) = all
        .iter()
        .find(|(p, _)| p["event"] == "agent.blocked")
        .unwrap();
    assert_eq!(context["agent"]["name"], "worker", "{context:#}");
    assert!(context["agent"].get("message").is_none(), "{context:#}");
    let whole = std::fs::read_to_string(quiet.join("events.jsonl")).unwrap();
    assert!(!whole.contains("4471"), "{whole}");
    // With `read`: the text, as before.
    let all = seen(&reader);
    let (reported, _) = all
        .iter()
        .find(|(p, _)| p["event"] == "agent.reported")
        .unwrap();
    assert_eq!(reported["text"], "the secret plan 4471", "{reported:#}");
    let (_, context) = all
        .iter()
        .find(|(p, _)| p["event"] == "agent.blocked")
        .unwrap();
    assert!(
        context["agent"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("4471")),
        "{context:#}"
    );
    env.stop_daemon();
}

/// *(security review)* A lock entry written by an older pondlet records an
/// FNV-1a digest, which appended bytes could steer: the mod is not run, the
/// refusal names the install that looks at it again, `update` asks first,
/// and installing it again records a SHA-256 with its events off.
fn a_mod_installed_by_an_older_pondlet_is_installed_again_before_it_runs() {
    let env = Env::new();
    let out = out_dir(&env, "older");
    let dir = write_mod(
        &env,
        "older",
        &[],
        &format!(
            "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncontexts = [\"global\"]\ncommand = {}\n\n[[events]]\non = \"agent.blocked\"\ncommand = {}\n",
            cmd("print", &out, Some("hi")),
            cmd("event", &out, None)
        ),
    );
    install(&env, &dir);
    env.json(&["mod", "events", "older", "on"]);
    let path = env.config.join("mods").join("lock.json");
    let mut written = lock(&env);
    assert!(
        written["mods"][0]["digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    written["mods"][0]["digest"] = Value::String("fnv1a64:0123456789abcdef".into());
    std::fs::write(&path, serde_json::to_string_pretty(&written).unwrap()).unwrap();
    let refused = env.run(&["mod", "run", "older/hi", "--global"]);
    assert_eq!(refused.code, 1, "{refused:#?}");
    assert!(
        refused.stderr.contains("installed by an older pondlet")
            && refused
                .stderr
                .contains(&format!("pondlet mod install {}", path_str(&dir))),
        "{}",
        refused.stderr
    );
    let list = env.json(&["mod", "list"]);
    assert!(
        list["mods"][0]["problem"]
            .as_str()
            .is_some_and(|problem| problem.contains("older pondlet")),
        "{list:#}"
    );
    // `update` is a new yes for it.
    let update = env.run(&["mod", "update", "older"]);
    assert_eq!(update.code, 1, "{update:#?}");
    assert!(
        update.stderr.contains("installed by an older pondlet")
            && update.stderr.contains("needs-terminal"),
        "{}",
        update.stderr
    );
    // Installed again: trusted as it is now, its events off.
    let ran = env.run(&["mod", "install", &path_str(&dir), "--yes"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stderr.contains("it goes off"), "{}", ran.stderr);
    let entry = &lock(&env)["mods"][0];
    assert!(entry["digest"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(entry["events"], false);
    let ran = env.json(&["mod", "run", "older/hi", "--global"]);
    assert_eq!(ran["outcome"]["result"], "ok", "{ran:#}");
}

/// Makes `link` a link to (Unix) or a junction for (Windows) `target`.
fn link_folder(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let status = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J");
    }
}

/// *(security review)* An installed mod's folder swapped for a link (a
/// junction on Windows) to a folder holding the same files is refused: the
/// link could be pointed elsewhere after the check.
fn a_mod_folder_that_is_a_link_is_not_run() {
    let env = Env::new();
    let out = out_dir(&env, "linked");
    let dir = write_mod(
        &env,
        "linked",
        &[],
        &format!(
            "[[actions]]\nid = \"hi\"\ntitle = \"Hi\"\ncontexts = [\"global\"]\ncommand = {}\n",
            cmd("print", &out, Some("hi"))
        ),
    );
    install(&env, &dir);
    let installed = env.config.join("mods").join("linked");
    let elsewhere = env.root.as_path().join("elsewhere");
    std::fs::rename(&installed, &elsewhere).unwrap();
    link_folder(&elsewhere, &installed);
    let refused = env.run(&["mod", "run", "linked/hi", "--global"]);
    assert_eq!(refused.code, 1, "{refused:#?}");
    assert!(refused.stderr.contains("is a link"), "{}", refused.stderr);
    assert_eq!(pids(&out).len(), 0, "it ran");
    // Undone, it runs again.
    #[cfg(windows)]
    std::fs::remove_dir(&installed).unwrap();
    #[cfg(unix)]
    std::fs::remove_file(&installed).unwrap();
    std::fs::rename(&elsewhere, &installed).unwrap();
    let ran = env.json(&["mod", "run", "linked/hi", "--global"]);
    assert_eq!(ran["outcome"]["result"], "ok", "{ran:#}");
    // The check itself, on a folder that is a link and on one that holds
    // a link (refused before, too).
    let link = env.root.as_path().join("a-link");
    link_folder(&installed, &link);
    for refused in [
        pondlet::mods::store::digest_dir(&link).unwrap_err(),
        pondlet::mods::store::verify_files(&link).unwrap_err(),
    ] {
        assert!(refused.contains("is a link"), "{refused}");
    }
    let holder = env.root.as_path().join("holder");
    std::fs::create_dir_all(&holder).unwrap();
    std::fs::write(holder.join("run.sh"), "echo hi\n").unwrap();
    link_folder(&installed, &holder.join("inner"));
    let refused = pondlet::mods::store::digest_dir(&holder).unwrap_err();
    assert!(refused.contains("is a link"), "{refused}");
}

/// *(security review)* What an agent or a mod wrote reaches the user's
/// terminal escaped on the CLI's paths too: `board show` (any agent writes
/// the board; an OSC 52 there would set the clipboard) and a mod's failure
/// line in `mod run`. `--json` keeps both exact.
fn what_agents_and_mods_wrote_reaches_the_terminal_escaped() {
    let env = Env::new();
    team_up(&env);
    let out = out_dir(&env, "loud");
    let dir = write_mod(
        &env,
        "loud",
        &[],
        &format!(
            "[[actions]]\nid = \"oops\"\ntitle = \"Oops\"\ncommand = {}\n",
            cmd("failwith", &out, Some("\\e]52;c;aGk=\\e\\\\gone"))
        ),
    );
    install(&env, &dir);
    let ran = env.run(&["mod", "run", "loud/oops"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(!ran.stderr.contains('\x1b'), "{:?}", ran.stderr);
    assert!(ran.stderr.contains("\\x1b]52;c;aGk="), "{:?}", ran.stderr);
    let ran = env.run(&["mod", "run", "loud/oops", "--json"]);
    let said: Value = serde_json::from_str(&ran.stdout).unwrap();
    assert!(
        said["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("\x1b]52;c;aGk=")),
        "{said:#}"
    );
    // The board, written by an agent.
    let mut agent = as_agent(&env, "worker");
    agent
        .request(&Request::BoardWrite {
            dir: None,
            mode: pondlet_core::board::BoardMode::Set,
            markdown: "- [ ] ship\n- \x1b]52;c;aGk=\x07copied\n".into(),
        })
        .unwrap();
    let shown = env.run(&["board", "show"]);
    assert_eq!(shown.code, 0, "{shown:#?}");
    assert!(!shown.stdout.contains('\x1b'), "{:?}", shown.stdout);
    assert!(!shown.stdout.contains('\x07'), "{:?}", shown.stdout);
    assert!(
        shown
            .stdout
            .contains("- [ ] ship\n- \\x1b]52;c;aGk=\\x07copied"),
        "{:?}",
        shown.stdout
    );
    let json = env.json(&["board", "show"]);
    assert_eq!(json["markdown"], "- [ ] ship\n- \x1b]52;c;aGk=\x07copied\n");
    env.stop_daemon();
}

/// *(security review)* Starting a run posts its task on the workflow's
/// `enter`: a mod needs `send` for that besides `runs`, as `send #<enter>`
/// would. `runs` alone is refused, naming the rule.
fn starting_a_run_needs_send_too() {
    let env = Env::new();
    env.write_team(&format!(
        "[[agent]]\nname = \"worker\"\nrun = {}\nlisten = [\"review\"]\n\n[[channel]]\nname = \"review\"\n\n[[channel]]\nname = \"done\"\n\n[[workflow]]\nname = \"w\"\nenter = \"#review\"\nfinish = \"#done\"\n",
        toml_argv(&stub_argv("osc"))
    ));
    let up = env.json(&["up"]);
    assert_eq!(up["started"], serde_json::json!(["worker"]), "{up:#}");
    env.wait_file("worker.token");
    let request = serde_json::to_string(&Request::RunStart {
        dir: None,
        workflow: "w".into(),
        task: "from a mod".into(),
    })
    .unwrap();
    let mut answers = Vec::new();
    for (id, permissions) in [
        ("starter", &["runs"][..]),
        ("sender", &["runs", "send"][..]),
    ] {
        let out = out_dir(&env, id);
        let dir = write_mod(
            &env,
            id,
            permissions,
            &format!(
                "[[actions]]\nid = \"go\"\ntitle = \"Go\"\ncommand = {}\n",
                cmd("call", &out, Some(&request))
            ),
        );
        install(&env, &dir);
        let ran = env.json(&["mod", "run", &format!("{id}/go")]);
        assert_eq!(ran["outcome"]["result"], "ok", "{ran:#}");
        let answer: Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("call.json")).unwrap()).unwrap();
        answers.push(answer);
    }
    assert_eq!(answers[0]["code"], "refused", "{:#}", answers[0]);
    let message = answers[0]["message"].as_str().unwrap();
    assert!(
        message.contains("permission rule") && message.contains("posts its task on #review"),
        "{message}"
    );
    assert_eq!(answers[1]["code"], "ok", "{:#}", answers[1]);
    assert_eq!(answers[1]["data"]["by"], "mod:sender", "{:#}", answers[1]);
    env.json(&["down"]);
    env.stop_daemon();
}
