//! Step 9, through the real daemon and stub agents that behave like each
//! tool's hook runner: hook state sources installed per run, the delivery
//! rule and wires on hook states, the alc launcher, `pondlet hook` with no
//! daemon (or a wedged one), and that nothing is written outside pondlet's
//! own runtime directory.
//!
//! No real agent CLI is started. The stub (`hookstub <tool> <pondlet exe>
//! <args…>`, below) reads the per-run configuration pondlet handed it the way
//! the tool's documentation says the tool does - `--settings <file>` for
//! Claude Code and Droid, `-c notify=[…]` for Codex, the system-settings
//! variable for Gemini CLI and Qwen Code - and runs the configured hook
//! commands with a payload shaped like the tool's documented one, at the
//! moments it is steered to through `<agent>.ctl`. A typed line is a prompt:
//! it runs the turn-start hook, as submitting a prompt would. As alc, the
//! same executable takes alc's argv (`--no-share <agent> … -- <args>`),
//! records it, and becomes the agent's stub.

#[path = "support/brain.rs"]
mod brain;
mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::protocol::{AgentView, Request, WorkspaceView};
use pondlet_core::AgentState;
use support::{Env, SLOW, ctl, path_str, pondlet_exe};

fn main() {
    support::stub::maybe_run();
    brain::maybe_run();
    hookstub::maybe_run();
    support::run_tests(&[
        (
            "claude_hooks_drive_state_delivery_and_wires",
            claude_hooks_drive_state_delivery_and_wires,
        ),
        (
            "codex_gemini_qwen_and_droid_doors",
            codex_gemini_qwen_and_droid_doors,
        ),
        (
            "the_alc_launcher_composes_with_hooks",
            the_alc_launcher_composes_with_hooks,
        ),
        (
            "status_says_why_hooks_were_not_installed",
            status_says_why_hooks_were_not_installed,
        ),
        (
            "a_hook_never_blocks_and_never_fails",
            a_hook_never_blocks_and_never_fails,
        ),
        (
            "an_agent_sets_only_its_own_state",
            an_agent_sets_only_its_own_state,
        ),
        (
            "the_generated_commands_parse_with_the_real_cli",
            the_generated_commands_parse_with_the_real_cli,
        ),
        (
            "a_hook_event_costs_one_request_and_no_process",
            a_hook_event_costs_one_request_and_no_process,
        ),
        (
            "a_hooked_worker_asks_the_brain_once_per_turn",
            a_hooked_worker_asks_the_brain_once_per_turn,
        ),
        (
            "a_hooks_turn_end_settles_a_submitted_message",
            a_hooks_turn_end_settles_a_submitted_message,
        ),
        (
            "a_codex_turn_end_heard_twice_counts_once",
            a_codex_turn_end_heard_twice_counts_once,
        ),
        (
            "an_agent_that_never_says_it_is_ready_is_said_to_be_so",
            an_agent_that_never_says_it_is_ready_is_said_to_be_so,
        ),
    ]);
}

// ------------------------------------------------------------------ the stub

mod hookstub {
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};

    /// Becomes a hook stub (or alc) if started as one.
    pub fn maybe_run() {
        let args: Vec<String> = std::env::args().collect();
        // The tool's own arguments may come before the stub's words: pondlet
        // puts its flag right after the program.
        if let Some(at) = args.iter().position(|arg| arg == "hookstub")
            && args.get(1).map(String::as_str) != Some("--no-share")
        {
            let tool = args.get(at + 1).cloned().unwrap_or_default();
            let pondlet = args.get(at + 2).cloned().unwrap_or_default();
            let mut rest: Vec<String> = args[1..at].to_vec();
            rest.extend(args.iter().skip(at + 3).cloned());
            run(&tool, &pondlet, &rest);
        }
        // alc's argv, as the alc launcher builds it.
        if args.get(1).map(String::as_str) == Some("--no-share") {
            let name = std::env::var("PONDLET_AGENT").unwrap_or_default();
            write_atomic(
                Path::new(&format!("{name}.alc-argv")),
                &serde_json::to_string(&args[1..]).unwrap(),
            );
            let agent = args.get(2).cloned().unwrap_or_default();
            let rest = args
                .iter()
                .position(|arg| arg == "--")
                .map_or(&[][..], |at| &args[at + 1..]);
            let pondlet = std::env::var("HOOKSTUB_PONDLET").unwrap_or_default();
            run(&agent, &pondlet, rest);
        }
    }

    fn write_atomic(path: &Path, text: &str) {
        let temp = path.with_extension("partial");
        std::fs::write(&temp, text).unwrap();
        std::fs::rename(&temp, path).unwrap();
    }

    fn append(path: &str, line: &str) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }

    fn say(line: &str) {
        let mut out = std::io::stdout().lock();
        let _ = write!(out, "{line}\r\n");
        let _ = out.flush();
    }

    /// The hook configuration as the tool reads it.
    struct Config {
        tool: String,
        /// Settings tools: event → the command lines of every group.
        commands: BTreeMap<String, Vec<String>>,
        /// Codex: the notify argv.
        notify: Option<Vec<String>>,
    }

    fn settings_file(tool: &str, args: &[String]) -> Option<String> {
        match tool {
            "claude" | "droid" => {
                let mut found = None;
                let mut words = args.iter();
                while let Some(arg) = words.next() {
                    if arg == "--settings" {
                        found = words.next().cloned();
                    } else if let Some(value) = arg.strip_prefix("--settings=") {
                        found = Some(value.to_owned());
                    }
                }
                found
            }
            "gemini" => std::env::var("GEMINI_CLI_SYSTEM_SETTINGS_PATH").ok(),
            "qwen" => std::env::var("QWEN_CODE_SYSTEM_SETTINGS_PATH").ok(),
            _ => None,
        }
    }

    fn read_config(tool: &str, args: &[String]) -> Config {
        let mut config = Config {
            tool: tool.to_owned(),
            commands: BTreeMap::new(),
            notify: None,
        };
        if tool == "codex" {
            // `-c key=value`: the value is TOML, as Codex parses it.
            let mut words = args.iter();
            while let Some(arg) = words.next() {
                if arg == "-c"
                    && let Some(value) = words.next()
                    && let Ok(table) = value.parse::<toml::Table>()
                    && let Some(toml::Value::Array(items)) = table.get("notify")
                {
                    config.notify = Some(
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect(),
                    );
                }
            }
            return config;
        }
        let Some(file) = settings_file(tool, args) else {
            return config;
        };
        let Ok(text) = std::fs::read_to_string(&file) else {
            return config;
        };
        let document: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        for (event, groups) in document["hooks"].as_object().into_iter().flatten() {
            for group in groups.as_array().into_iter().flatten() {
                for hook in group["hooks"].as_array().into_iter().flatten() {
                    if hook["type"] == "command"
                        && let Some(command) = hook["command"].as_str()
                    {
                        config
                            .commands
                            .entry(event.clone())
                            .or_default()
                            .push(command.to_owned());
                    }
                }
            }
        }
        config
    }

    /// The tool's event name and payload for a moment of its life.
    fn event(tool: &str, moment: &str, text: &str) -> Option<(&'static str, Value)> {
        let common = json!({"session_id": "s-1", "cwd": ".", "transcript_path": "t.jsonl"});
        let with = |mut base: Value, extra: Value| {
            for (key, value) in extra.as_object().unwrap() {
                base[key] = value.clone();
            }
            base
        };
        let gemini = tool == "gemini";
        Some(match moment {
            "start" if gemini => ("SessionStart", with(common, json!({"source": "startup"}))),
            "start" => (
                "SessionStart",
                with(
                    common,
                    json!({"hook_event_name": "SessionStart", "source": "startup"}),
                ),
            ),
            "prompt" if gemini => ("BeforeAgent", with(common, json!({"prompt": text}))),
            "prompt" => (
                "UserPromptSubmit",
                with(
                    common,
                    json!({"hook_event_name": "UserPromptSubmit", "prompt": text}),
                ),
            ),
            "stop" if gemini => (
                "AfterAgent",
                with(
                    common,
                    json!({"prompt": "p", "prompt_response": text, "stop_hook_active": false}),
                ),
            ),
            // Droid's Stop has no final message.
            "stop" if tool == "droid" => (
                "Stop",
                with(
                    common,
                    json!({"hook_event_name": "Stop", "stop_hook_active": false}),
                ),
            ),
            "stop" => (
                "Stop",
                with(
                    common,
                    json!({"hook_event_name": "Stop", "stop_hook_active": false, "last_assistant_message": text}),
                ),
            ),
            "permission" if gemini => (
                "Notification",
                with(
                    common,
                    json!({"notification_type": "ToolPermission", "message": text, "details": {}}),
                ),
            ),
            "permission" => (
                "Notification",
                with(
                    common,
                    json!({"hook_event_name": "Notification", "notification_type": "permission_prompt", "message": text}),
                ),
            ),
            _ => return None,
        })
    }

    /// Codex's turns so far: each `stop` is a new turn, with a new
    /// `turn-id`; `notify-again` repeats the last one's payload; `title
    /// <text>` is the turn Codex 0.174.0 takes to name its thread, a new id
    /// whose message is `{"title":"<text>"}`.
    static CODEX_TURNS: std::sync::Mutex<(u64, String)> = std::sync::Mutex::new((0, String::new()));

    fn return_title(slot: &mut String, text: &str) {
        *slot = json!({ "title": text }).to_string();
    }

    /// Runs the hooks configured for `moment`, as the tool would, and logs
    /// each: event, exit code, milliseconds, stdout.
    fn fire(config: &Config, name: &str, moment: &str, text: &str) {
        if config.tool == "codex" {
            // Only a turn's end; the payload is the last argument, stdin
            // and stdout closed.
            let (turn, text) = {
                let mut turns = CODEX_TURNS.lock().unwrap();
                match moment {
                    "stop" => {
                        turns.0 += 1;
                        text.clone_into(&mut turns.1);
                    }
                    "notify-again" if turns.0 > 0 => {}
                    "title" => {
                        turns.0 += 1;
                        return_title(&mut turns.1, text);
                    }
                    _ => return,
                }
                (turns.0, turns.1.clone())
            };
            let Some(argv) = &config.notify else { return };
            let payload = json!({
                "type": "agent-turn-complete", "thread-id": "t", "turn-id": turn.to_string(),
                "cwd": ".", "client": "codex-tui", "input-messages": ["p"],
                "last-assistant-message": text,
            });
            let started = Instant::now();
            let status = Command::new(&argv[0])
                .args(&argv[1..])
                .arg(payload.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            append(
                &format!("{name}.hooks"),
                &json!({"event": "notify", "code": status.ok().and_then(|s| s.code()),
                        "ms": started.elapsed().as_millis() as u64, "stdout": ""})
                .to_string(),
            );
            return;
        }
        let Some((event, payload)) = event(&config.tool, moment, text) else {
            return;
        };
        for command in config.commands.get(event).into_iter().flatten() {
            let argv = pondlet::hooks::split_command_line(command);
            let started = Instant::now();
            let child = Command::new(&argv[0])
                .args(&argv[1..])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            let Ok(mut child) = child else {
                append(
                    &format!("{name}.hooks"),
                    &json!({"event": event, "code": null}).to_string(),
                );
                continue;
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(payload.to_string().as_bytes());
            }
            let output = child.wait_with_output().unwrap();
            append(
                &format!("{name}.hooks"),
                &json!({
                    "event": event,
                    "command": command,
                    "code": output.status.code(),
                    "ms": started.elapsed().as_millis() as u64,
                    "stdout": String::from_utf8_lossy(&output.stdout),
                    "stderr": String::from_utf8_lossy(&output.stderr),
                })
                .to_string(),
            );
        }
    }

    fn run(tool: &str, pondlet: &str, args: &[String]) -> ! {
        let name = std::env::var("PONDLET_AGENT").unwrap_or_else(|_| "stub".to_owned());
        if let Ok(token) = std::env::var("PONDLET_TOKEN") {
            write_atomic(Path::new(&format!("{name}.token")), &token);
        }
        write_atomic(
            Path::new(&format!("{name}.argv")),
            &serde_json::to_string(args).unwrap(),
        );
        let config = Arc::new(read_config(tool, args));
        write_atomic(
            Path::new(&format!("{name}.config")),
            &json!({"commands": config.commands, "notify": config.notify}).to_string(),
        );
        // Every agent CLI turns bracketed paste on (step 17: nothing is
        // typed into a terminal that has not).
        {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(b"\x1b[?2004h");
            let _ = out.flush();
        }
        say(&format!("READY {name}"));
        fire(&config, &name, "start", "");

        // The control file.
        {
            let config = Arc::clone(&config);
            let name = name.clone();
            let pondlet = pondlet.to_owned();
            std::thread::spawn(move || {
                let path = format!("{name}.ctl");
                let mut done = 0;
                loop {
                    std::thread::sleep(Duration::from_millis(20));
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    let lines: Vec<&str> = text.lines().collect();
                    let complete = if text.ends_with('\n') {
                        lines.len()
                    } else {
                        lines.len().saturating_sub(1)
                    };
                    for line in &lines[done..complete] {
                        let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
                        match command {
                            "prompt" | "stop" | "permission" | "notify-again" | "title" => {
                                fire(&config, &name, command, rest);
                            }
                            "report" => {
                                let output = Command::new(&pondlet)
                                    .args(["report", rest])
                                    .stdin(Stdio::null())
                                    .output();
                                append(
                                    &format!("{name}.reports"),
                                    &format!(
                                        "{}",
                                        output.map_or(-1, |o| o.status.code().unwrap_or(-1))
                                    ),
                                );
                            }
                            "exit" => std::process::exit(rest.parse().unwrap_or(0)),
                            _ => {}
                        }
                    }
                    done = complete;
                }
            });
        }

        // A typed line is a prompt submitted.
        let stdin = std::io::stdin();
        let mut line = String::new();
        loop {
            match crate::support::read_typed_line(&stdin, &mut line) {
                Ok(0) | Err(_) => std::process::exit(0),
                Ok(_) => {}
            }
            let text = line
                .trim()
                .trim_start_matches("\x1b[200~")
                .trim_end_matches("\x1b[201~")
                .trim()
                .to_owned();
            if text.is_empty() {
                continue;
            }
            append(&format!("{name}.got"), &text);
            say(&format!("GOT {}", text.len()));
            fire(&config, &name, "prompt", &text);
            // `--auto-stop`: a turn that ends on its own, shortly.
            if args.iter().any(|arg| arg == "--auto-stop") {
                std::thread::sleep(Duration::from_millis(200));
                fire(&config, &name, "stop", "ok");
            }
        }
    }
}

// ------------------------------------------------------------------ helpers

fn hookstub_argv(tool: &str) -> Vec<String> {
    vec![
        path_str(&std::env::current_exe().unwrap()),
        "hookstub".to_owned(),
        tool.to_owned(),
        path_str(&pondlet_exe()),
    ]
}

fn entry(name: &str, tool: &str, extra: &str) -> String {
    entry_with(name, tool, &[], extra)
}

/// An agent running the hook stub for `tool`, with more arguments.
fn entry_with(name: &str, tool: &str, args: &[&str], extra: &str) -> String {
    let mut argv = hookstub_argv(tool);
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    format!(
        "[[agent]]\nname = \"{name}\"\nrun = {}\nhooks = \"{tool}\"\n{extra}\n",
        support::toml_argv(&argv)
    )
}

/// A throwaway home: every variable a tool or pondlet might take its home or
/// config from points into the test's temp folder.
fn throwaway_home(env: &Env) -> (PathBuf, Vec<(String, String)>) {
    let home = env.root.as_path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let vars = [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "CODEX_HOME",
    ]
    .iter()
    .map(|name| {
        (
            (*name).to_owned(),
            path_str(&home.join(name.to_lowercase())),
        )
    })
    .collect();
    (home, vars)
}

/// `up` with the throwaway home (the daemon starts on demand here, so it and
/// its agents inherit it).
fn up(env: &Env, extra: &[(&str, &str)]) -> serde_json::Value {
    let (_, vars) = throwaway_home(env);
    let mut all: Vec<(&str, &str)> = vars
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    all.extend_from_slice(extra);
    let ran = env.run_with(&["up", "--json"], &all);
    assert_eq!(ran.code, 0, "up failed: {ran:#?}");
    ran.json()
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

fn view(env: &Env, client: &mut Client, name: &str) -> AgentView {
    status(env, client)
        .agents
        .into_iter()
        .find(|agent| agent.name == name)
        .unwrap_or_else(|| panic!("no agent {name}"))
}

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
            dir: Some(path_str(&env.ws)),
            agent: to.to_owned(),
            text: text.to_owned(),
        })
        .unwrap();
    data.id
}

/// The lines an agent's stub took as prompts.
fn got(env: &Env, name: &str) -> Vec<String> {
    std::fs::read_to_string(env.ws.join(format!("{name}.got")))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn await_got(env: &Env, name: &str, needle: &str) -> Vec<String> {
    let deadline = Instant::now() + SLOW;
    loop {
        let lines = got(env, name);
        if lines.iter().any(|line| line.contains(needle)) {
            return lines;
        }
        assert!(
            Instant::now() < deadline,
            "{name} never got {needle:?}; got {lines:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Every hook the stub ran: (event, exit code, ms, stdout).
fn hooks_run(env: &Env, name: &str) -> Vec<serde_json::Value> {
    std::fs::read_to_string(env.ws.join(format!("{name}.hooks")))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn await_hooks(env: &Env, name: &str, event: &str, count: usize) -> Vec<serde_json::Value> {
    let deadline = Instant::now() + SLOW;
    loop {
        let all = hooks_run(env, name);
        if all.iter().filter(|hook| hook["event"] == event).count() >= count {
            return all;
        }
        assert!(
            Instant::now() < deadline,
            "{name}: {event} ran fewer than {count} times: {all:#?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The wire messages in an agent's inbox.
fn wires_to(agent: &AgentView) -> Vec<String> {
    agent
        .inbox
        .messages
        .iter()
        .filter(|message| message.via == "wire")
        .map(|message| message.text.clone())
        .collect()
}

/// Every file under `dir`, relative, sorted.
fn files_under(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.push(path_str(path.strip_prefix(dir).unwrap()).replace('\\', "/"));
            }
        }
    }
    found.sort();
    found
}

/// Modification times of the real user's own agent settings, to show they
/// are not touched (the files that exist on this machine).
fn real_settings() -> BTreeMap<PathBuf, Option<std::time::SystemTime>> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_default();
    [
        ".claude/settings.json",
        ".claude/settings.local.json",
        ".codex/config.toml",
        ".gemini/settings.json",
        ".qwen/settings.json",
        ".factory/settings.json",
    ]
    .iter()
    .map(|relative| {
        let path = home.join(relative);
        let modified = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok();
        (path, modified)
    })
    .collect()
}

// ------------------------------------------------------------------ tests

/// Claude Code's hooks: states arrive with source `hook`; mail waiting for
/// a working agent is typed when its Stop hook says the turn ended; a wire
/// carries the turn's final message; a report and a turn end fire a wire
/// once; a permission notification is `blocked` with its message; nothing
/// outside pondlet's runtime directory is written.
fn claude_hooks_drive_state_delivery_and_wires() {
    let env = Env::new();
    let real_before = real_settings();
    // The user's own --settings, passed in the agent's argv: merged.
    // Their own Stop hook: a command that exists everywhere.
    let theirs = format!(
        "\"{}\" --version",
        path_str(&pondlet_exe()).replace('\\', "/")
    );
    std::fs::write(
        env.ws.join("mine.json"),
        serde_json::json!({"theme": "dark", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": theirs}]}]}})
            .to_string(),
    )
    .unwrap();
    let mut dev_argv = hookstub_argv("claude");
    dev_argv.extend(["--settings".to_owned(), "mine.json".to_owned()]);
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\n\
         [[agent]]\nname = \"dev\"\nrun = {}\nhooks = \"claude\"\n\
         {}\
         [[wire]]\nfrom = \"dev\"\nto = \"rev\"\nprompt = \"Review this:\"\n",
        support::toml_argv(&dev_argv),
        entry_with("rev", "claude", &["--auto-stop"], ""),
    ));
    let mine_before = std::fs::read_to_string(env.ws.join("mine.json")).unwrap();
    let workspace_before = files_under(&env.ws);
    up(&env, &[]);
    let mut client = user(&env);

    // SessionStart: idle, from the hook; installed and heard.
    let dev = await_agent(
        &env,
        &mut client,
        "dev",
        "idle from SessionStart",
        |agent| agent.state == AgentState::Idle && agent.source == pondlet_core::Source::Hook,
    );
    let hooks = dev.hooks.expect("hooks view");
    assert!(hooks.installed && hooks.heard, "{hooks:#?}");
    assert_eq!(hooks.tool.as_deref(), Some("claude"));
    assert_eq!(hooks.last_event.as_deref(), Some("SessionStart"));
    // The stub read the merged file: theirs first, then ours.
    let config: serde_json::Value = serde_json::from_str(&env.wait_file("dev.config")).unwrap();
    assert_eq!(config["commands"]["Stop"][0], theirs.as_str());
    assert!(
        config["commands"]["Stop"][1]
            .as_str()
            .unwrap()
            .ends_with(" hook claude Stop")
    );
    assert_eq!(
        std::fs::read_to_string(env.ws.join("mine.json")).unwrap(),
        mine_before,
        "the user's own settings file is read, never written"
    );

    // A turn: working, from the hook; mail for a working agent waits.
    ctl(&env, "dev", "prompt start the parser");
    await_agent(&env, &mut client, "dev", "working", |agent| {
        agent.state == AgentState::Working && agent.source == pondlet_core::Source::Hook
    });
    let id = send(&env, &mut client, "dev", "also fix the lexer");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        !got(&env, "dev").iter().any(|line| line.contains("lexer")),
        "typed into a working agent"
    );
    let waiting = view(&env, &mut client, "dev");
    assert_eq!(waiting.inbox.undelivered, 1, "{waiting:#?}");

    // The turn ends with a final message: the waiting mail is typed, and
    // the wire carries the final message to rev.
    ctl(&env, "dev", "stop Parser done; 14 tests pass.");
    let typed = await_got(&env, "dev", "also fix the lexer");
    assert_eq!(
        typed.iter().filter(|line| line.contains("lexer")).count(),
        1
    );
    let rev_got = await_got(&env, "rev", "Parser done; 14 tests pass.");
    let wire_line = rev_got
        .iter()
        .find(|line| line.contains("14 tests pass"))
        .unwrap();
    assert!(wire_line.contains("[wire from dev]"), "{wire_line}");
    assert!(wire_line.contains("Review this:"), "{wire_line}");
    // Typing the mail was a prompt: the hook said working, so it is
    // confirmed.
    let dev = await_agent(&env, &mut client, "dev", "the message delivered", |agent| {
        agent
            .inbox
            .messages
            .iter()
            .any(|message| message.id == id && message.status == "delivered")
    });
    assert_eq!(dev.source, pondlet_core::Source::Hook);

    // A turn with a report and a final message: the wire fires once, with
    // the final message; the report goes up (to the user: flat team).
    ctl(&env, "dev", "stop lexer fixed too");
    await_agent(&env, &mut client, "dev", "done", |agent| {
        agent.state == AgentState::Done
    });
    await_got(&env, "rev", "lexer fixed too");
    ctl(&env, "dev", "prompt next");
    await_agent(&env, &mut client, "dev", "working again", |agent| {
        agent.state == AgentState::Working
    });
    ctl(&env, "dev", "report R-ONE: all green");
    let deadline = Instant::now() + SLOW;
    while !env.ws.join("dev.reports").exists() {
        assert!(Instant::now() < deadline, "the report never ran");
        std::thread::sleep(Duration::from_millis(50));
    }
    // The report did not fire the wire yet: it waits for the turn's end.
    std::thread::sleep(Duration::from_millis(500));
    let rev = view(&env, &mut client, "rev");
    assert!(
        !wires_to(&rev).iter().any(|text| text.contains("R-ONE")),
        "a hooked agent's report fired its wire before the turn ended: {rev:#?}"
    );
    // The turn ends with no final message: the wire carries the report.
    ctl(&env, "dev", "stop");
    await_got(&env, "rev", "R-ONE: all green");
    std::thread::sleep(Duration::from_millis(1500));
    let rev = view(&env, &mut client, "rev");
    let carried: Vec<String> = wires_to(&rev)
        .into_iter()
        .filter(|text| text.contains("R-ONE"))
        .collect();
    assert_eq!(carried.len(), 1, "one wire per turn: {carried:#?}");

    // A permission prompt: blocked, with the tool's message.
    ctl(&env, "dev", "prompt rm -rf build");
    ctl(
        &env,
        "dev",
        "permission Claude needs your permission to use Bash",
    );
    let dev = await_agent(&env, &mut client, "dev", "blocked", |agent| {
        agent.state == AgentState::Blocked
    });
    assert_eq!(dev.source, pondlet_core::Source::Hook);
    assert_eq!(
        dev.message.as_deref(),
        Some("Claude needs your permission to use Bash")
    );
    // Every hook exited 0 and printed nothing (Claude Code's neutral).
    let all = hooks_run(&env, "dev");
    assert!(
        all.iter()
            .any(|hook| hook["command"] == theirs.as_str() && hook["code"] == 0),
        "their own hook ran too: {all:#?}"
    );
    for hook in all.iter().filter(|hook| hook["command"] != theirs.as_str()) {
        assert_eq!(hook["code"], 0, "{hook}");
        assert_eq!(hook["stdout"], "", "{hook}");
        assert_eq!(hook["stderr"], "", "{hook}");
    }

    // `status <agent>` as text says the source and the hooks.
    let ran = env.run(&["status", "dev"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert!(ran.stdout.contains("(hook,"), "{}", ran.stdout);
    assert!(
        ran.stdout
            .contains("hooks     claude, installed; last heard: Notification"),
        "{}",
        ran.stdout
    );
    let ls = env.run(&["ls"]);
    assert!(ls.stdout.contains("hook "), "{}", ls.stdout);

    env.stop_daemon();
    // Nothing written outside pondlet's runtime directory: the workspace
    // holds only what the stubs themselves wrote, the throwaway home is
    // empty, the real user's settings are as they were.
    let written: Vec<String> = files_under(&env.ws)
        .into_iter()
        .filter(|file| !workspace_before.contains(file))
        .filter(|file| !["dev.", "rev."].iter().any(|stub| file.starts_with(stub)))
        .collect();
    assert!(
        written.is_empty(),
        "written into the workspace: {written:?}"
    );
    let (home, _) = throwaway_home(&env);
    assert!(
        files_under(&home).is_empty(),
        "written into the home: {:?}",
        files_under(&home)
    );
    let ours: Vec<String> = files_under(&env.config)
        .into_iter()
        .filter(|file| file.contains("/hooks/"))
        .collect();
    assert_eq!(ours.len(), 2, "{ours:?}");
    assert!(
        ours.iter()
            .all(|file| file.starts_with("workspaces/") && file.ends_with("/claude-settings.json"))
    );
    assert_eq!(real_settings(), real_before, "the real settings changed");
}

/// The other doors, each read the way its tool reads it.
fn codex_gemini_qwen_and_droid_doors() {
    let env = Env::new();
    // The machine's Gemini system settings, as the variable names them:
    // copied into pondlet's file, never written.
    let system = env.root.as_path().join("gemini-system.json");
    std::fs::write(&system, r#"{"security":{"folderTrust":{"enabled":false}}}"#).unwrap();
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\n{}{}{}{}{}\
         [[wire]]\nfrom = \"cx\"\nto = \"sink\"\n\
         [[wire]]\nfrom = \"gm\"\nto = \"sink\"\n\
         [[wire]]\nfrom = \"qw\"\nto = \"sink\"\n\
         [[wire]]\nfrom = \"dr\"\nto = \"sink\"\n",
        entry("cx", "codex", "deliver = \"unconfirmed\""),
        entry("gm", "gemini", ""),
        entry("qw", "qwen", ""),
        entry("dr", "droid", ""),
        entry_with("sink", "claude", &["--auto-stop"], ""),
    ));
    up(
        &env,
        &[("GEMINI_CLI_SYSTEM_SETTINGS_PATH", &path_str(&system))],
    );
    let mut client = user(&env);
    await_agent(&env, &mut client, "sink", "idle", |agent| {
        agent.state == AgentState::Idle
    });

    // Codex: the notify argv from `-c`; only a turn's end.
    let config: serde_json::Value = serde_json::from_str(&env.wait_file("cx.config")).unwrap();
    let notify: Vec<String> = serde_json::from_value(config["notify"].clone()).unwrap();
    assert_eq!(notify[1..], ["hook", "codex", "notify"]);
    ctl(&env, "cx", "stop Codex fixed it.");
    let cx = await_agent(&env, &mut client, "cx", "done from notify", |agent| {
        agent.state == AgentState::Done && agent.source == pondlet_core::Source::Hook
    });
    assert_eq!(cx.hooks.unwrap().last_event.as_deref(), Some("notify"));
    await_got(&env, "sink", "Codex fixed it.");

    // Gemini CLI: SessionStart idle, AfterAgent's prompt_response carried;
    // its hook printed `{}`, the neutral answer.
    await_agent(&env, &mut client, "gm", "idle", |agent| {
        agent.state == AgentState::Idle && agent.source == pondlet_core::Source::Hook
    });
    ctl(&env, "gm", "prompt go");
    await_agent(&env, &mut client, "gm", "working", |agent| {
        agent.state == AgentState::Working
    });
    ctl(&env, "gm", "stop Gemini says hi.");
    await_got(&env, "sink", "Gemini says hi.");
    let runs = await_hooks(&env, "gm", "AfterAgent", 1);
    assert!(
        runs.iter()
            .all(|hook| hook["stdout"] == "{}" && hook["code"] == 0),
        "{runs:#?}"
    );
    let gm_file = env
        .config
        .join("workspaces")
        .read_dir()
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .path()
        .join("hooks/gm/gemini-system-settings.json");
    let document: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(gm_file).unwrap()).unwrap();
    assert_eq!(document["security"]["folderTrust"]["enabled"], false);
    assert_eq!(
        std::fs::read_to_string(&system).unwrap(),
        r#"{"security":{"folderTrust":{"enabled":false}}}"#
    );
    ctl(&env, "gm", "permission Allow shell command?");
    let gm = await_agent(&env, &mut client, "gm", "blocked", |agent| {
        agent.state == AgentState::Blocked
    });
    assert_eq!(gm.message.as_deref(), Some("Allow shell command?"));

    // Qwen Code: Claude Code's events through its own variable.
    ctl(&env, "qw", "prompt go");
    await_agent(&env, &mut client, "qw", "working", |agent| {
        agent.state == AgentState::Working && agent.source == pondlet_core::Source::Hook
    });
    ctl(&env, "qw", "stop Qwen done.");
    await_got(&env, "sink", "Qwen done.");

    // Droid: no final message in its Stop: the wire carries the report.
    ctl(&env, "dr", "prompt go");
    await_agent(&env, &mut client, "dr", "working", |agent| {
        agent.state == AgentState::Working
    });
    ctl(&env, "dr", "report droid-report");
    let deadline = Instant::now() + SLOW;
    while !env.ws.join("dr.reports").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    ctl(&env, "dr", "stop");
    await_got(&env, "sink", "droid-report");
    env.stop_daemon();
}

/// `launcher = "alc"`: the argv the alc stub received, and the hooks still
/// reach the agent behind it.
fn the_alc_launcher_composes_with_hooks() {
    let env = Env::new();
    env.write_team(
        "[workspace]\nname = \"t\"\n\
         [[agent]]\nname = \"dev\"\nlauncher = \"alc\"\n\
         launch = { agent = \"codex\", provider = \"openai\", args = [\"--yolo\"] }\n\
         deliver = \"unconfirmed\"\n\
         [[agent]]\nname = \"lead\"\nlauncher = \"alc\"\n\
         launch = { agent = \"claude\", provider = \"anthropic\" }\n\
         [[agent]]\nname = \"oc\"\nlauncher = \"alc\"\nlaunch = { agent = \"opencode\" }\n\
         [[wire]]\nfrom = \"dev\"\nto = \"lead\"\n",
    );
    let stub = path_str(&std::env::current_exe().unwrap());
    let pondlet = path_str(&pondlet_exe());
    up(
        &env,
        &[("PONDLET_ALC_BIN", &stub), ("HOOKSTUB_PONDLET", &pondlet)],
    );
    let mut client = user(&env);
    let argv: Vec<String> = serde_json::from_str(&env.wait_file("dev.alc-argv")).unwrap();
    assert_eq!(
        argv[..6],
        ["--no-share", "codex", "--provider", "openai", "--", "-c"]
    );
    assert!(argv[6].starts_with("notify=["), "{argv:?}");
    // *(step 17)* Codex: no update prompt, also through alc.
    assert_eq!(argv[7..9], ["-c", "check_for_update_on_startup=false"]);
    assert_eq!(argv[9], "--yolo");
    let lead_argv: Vec<String> = serde_json::from_str(&env.wait_file("lead.alc-argv")).unwrap();
    assert_eq!(
        lead_argv[..6],
        [
            "--no-share",
            "claude",
            "--provider",
            "anthropic",
            "--",
            "--settings"
        ]
    );
    let lead = await_agent(&env, &mut client, "lead", "idle through alc", |agent| {
        agent.state == AgentState::Idle && agent.source == pondlet_core::Source::Hook
    });
    let hooks = lead.hooks.unwrap();
    assert_eq!(hooks.via.as_deref(), Some("alc"));
    assert!(hooks.installed);
    ctl(&env, "dev", "stop Done through alc.");
    await_got(&env, "lead", "Done through alc.");
    // OpenCode through alc: no hooks, and why.
    let oc = view(&env, &mut client, "oc");
    let hooks = oc.hooks.unwrap();
    assert!(!hooks.installed);
    assert!(
        hooks
            .reason
            .as_deref()
            .unwrap()
            .contains("pondlet knows opencode but has no hooks for it"),
        "{hooks:#?}"
    );
    env.stop_daemon();

    // A bad `launch` names file, entry and field, in `check` and `up`.
    env.write_team(
        "[workspace]\nname = \"t\"\n[[agent]]\nname = \"dev\"\nlauncher = \"alc\"\n\
         launch = { agent = \"vim\" }\n",
    );
    let ran = env.run(&["check"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(
        ran.stdout
            .contains("pondlet.toml: agent 'dev': field 'launch.agent'"),
        "{ran:#?}"
    );
    let ran = env.run(&["up"]);
    assert_ne!(ran.code, 0);
    assert!(ran.stderr.contains("field 'launch.agent'"), "{ran:#?}");
    env.stop_daemon();
}

/// Each reason hooks are not installed is said by `status`.
fn status_says_why_hooks_were_not_installed() {
    let env = Env::new();
    let plain = support::toml_argv(&hookstub_argv("none"));
    let mut bare = hookstub_argv("claude");
    bare.push("--bare".to_owned());
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\n\
         [[agent]]\nname = \"off\"\nrun = {plain}\nhooks = \"none\"\n\
         [[agent]]\nname = \"auto\"\nrun = {plain}\n\
         [[agent]]\nname = \"oc\"\nrun = {plain}\nhooks = \"opencode\"\n\
         [[agent]]\nname = \"bare\"\nrun = {}\nhooks = \"claude\"\n",
        support::toml_argv(&bare)
    ));
    up(&env, &[]);
    let mut client = user(&env);
    let reason = |client: &mut Client, name: &str| {
        let agent = view(&env, client, name);
        let hooks = agent.hooks.unwrap();
        assert!(!hooks.installed, "{hooks:#?}");
        hooks.reason.unwrap()
    };
    assert!(reason(&mut client, "off").contains("hooks = \"none\""));
    // The test executable's name is no tool pondlet knows. What it
    // suggests names only the tools pondlet really hooks: never one it
    // knows but has no hooks for (a `hooks = "opencode"` would not help).
    let unknown = reason(&mut client, "auto");
    assert!(unknown.contains("pondlet has no hooks for"), "{unknown}");
    let hooked = pondlet::hooks::hooked_tools();
    assert_eq!(hooked, ["claude", "codex", "gemini", "qwen", "droid"]);
    assert!(
        unknown.contains(&format!("it has hooks for {} only", hooked.join(", "))),
        "{unknown}"
    );
    for adapter in pondlet::hooks::ADAPTERS {
        if !hooked.contains(&adapter.name) {
            assert!(!unknown.contains(adapter.name), "{unknown}");
        }
    }
    assert!(reason(&mut client, "oc").contains("OPENCODE_CONFIG_CONTENT"));
    assert!(reason(&mut client, "bare").contains("--bare"));
    let ran = env.run_with(&["status", "oc"], &[("COLUMNS", "80")]);
    // The field wraps under its value at the width; its words are all there.
    let words = ran.stdout.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        words.contains(
            "hooks not installed: pondlet knows opencode but has no hooks for it: OpenCode has no command hooks"
        ),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout.lines().all(|line| line.chars().count() <= 80),
        "{}",
        ran.stdout
    );
    // An agent with no hooks keeps step 4's rule: nothing types into it
    // without a hook or OSC 7501 unless it opted in.
    // (Until its first output goes quiet it is `working` by activity; the
    // gate is asked on events, so the mail is sent once it is idle.)
    let auto = await_agent(&env, &mut client, "auto", "idle by activity", |agent| {
        agent.state == AgentState::Idle
    });
    assert_eq!(auto.source, pondlet_core::Source::Activity);
    send(&env, &mut client, "auto", "hello");
    let auto = await_agent(&env, &mut client, "auto", "a gate answer", |agent| {
        agent.delivery.is_some()
    });
    let why = auto.delivery.unwrap();
    assert!(why.contains("no hook, no OSC 7501"), "step 4's gate: {why}");
    // `hooks = "<unknown>"` is refused by check.
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\n[[agent]]\nname = \"x\"\nrun = {plain}\nhooks = \"vim\"\n"
    ));
    let ran = env.run(&["check", "--json"]);
    assert_eq!(ran.code, 1);
    assert_eq!(ran.json()["errors"][0]["field"], "hooks");
    env.stop_daemon();
}

/// `pondlet hook` with no daemon, with a daemon that never answers, and
/// with no credential: exit 0, nothing printed (but Gemini's `{}`), within
/// its time box.
fn a_hook_never_blocks_and_never_fails() {
    let env = Env::new();
    let hook = |args: &[&str], payload: &str, extra: &[(&str, &str)]| {
        let mut command = Command::new(pondlet_exe());
        command
            .args(args)
            .env("PONDLET_CONFIG_DIR", &env.config)
            .env("PONDLET_TOKEN", "not-a-real-credential")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra {
            command.env(key, value);
        }
        let started = Instant::now();
        let mut child = command.spawn().unwrap();
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().unwrap();
            let _ = stdin.write_all(payload.as_bytes());
        }
        let output = child.wait_with_output().unwrap();
        (output, started.elapsed())
    };
    let baseline = spawn_baseline();
    // No daemon at all.
    let (output, wall) = hook(
        &["hook", "claude", "Stop"],
        r#"{"last_assistant_message":"x"}"#,
        &[],
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    println!(
        "  hook with no daemon: {:.0} ms wall (spawn baseline {:.0} ms)",
        wall.as_secs_f64() * 1000.0,
        baseline
    );
    assert!(
        env.daemon_pid().is_none(),
        "a hook must never start a daemon"
    );
    // Gemini CLI gets its neutral `{}`, nothing else.
    let (output, _) = hook(&["hook", "gemini", "AfterAgent"], "{}", &[]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "{}");
    // Junk arguments and junk payloads: still 0 (clap would have said 2).
    let (output, _) = hook(&["hook"], "not json", &[]);
    assert_eq!(output.status.code(), Some(0));
    let (output, _) = hook(&["hook", "claude", "Stop", "--what", "-x"], "[", &[]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());

    // A daemon that accepts and never answers: the time box ends it.
    let endpoint = pondlet::endpoint::endpoint_for(&env.config).unwrap();
    let mut listener = pondlet::endpoint::Listener::bind(&endpoint).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        while let Ok(conn) = listener.accept() {
            held.push(conn);
        }
    });
    let (output, wall) = hook(
        &["hook", "claude", "Stop"],
        r#"{"last_assistant_message":"x"}"#,
        &[("PONDLET_HOOK_TIMEOUT_MS", "500")],
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    let ms = wall.as_secs_f64() * 1000.0;
    println!(
        "  hook against a wedged daemon (time box 500 ms): {ms:.0} ms wall (spawn baseline {baseline:.0} ms)"
    );
    assert!(ms >= 450.0, "it gave up before its time box: {ms}");
    assert!(
        ms < 500.0 + baseline * 20.0 + 5_000.0,
        "it did not give up at its time box: {ms}"
    );
}

/// The credential names the agent: a hook can set only its own state, and
/// the user (no credential) cannot pose as a hook.
fn an_agent_sets_only_its_own_state() {
    let env = Env::new();
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\n{}{}",
        entry("a", "claude", ""),
        entry("b", "claude", "")
    ));
    up(&env, &[]);
    let mut client = user(&env);
    for name in ["a", "b"] {
        await_agent(&env, &mut client, name, "idle", |agent| {
            agent.state == AgentState::Idle
        });
    }
    let mut a = as_agent(&env, "a");
    let request = Request::Hook {
        tool: "claude".into(),
        event: "UserPromptSubmit".into(),
        state: AgentState::Working,
        message: None,
        final_message: None,
        ends_turn: false,
        turn: None,
        started_ms: None,
    };
    let data: pondlet::protocol::HookData = a.call(&request).unwrap();
    assert_eq!(
        (data.agent.as_str(), data.state),
        ("a", AgentState::Working)
    );
    assert_eq!(view(&env, &mut client, "b").state, AgentState::Idle);
    let refused = client.call::<serde_json::Value>(&request).unwrap_err();
    assert!(
        refused.to_string().contains("invalid"),
        "the user posing as a hook: {refused}"
    );
    let mut forged = Client::connect(&env.endpoint(), Some("forged"));
    assert!(
        forged.is_err()
            || forged
                .as_mut()
                .unwrap()
                .call::<serde_json::Value>(&request)
                .is_err()
    );
    env.stop_daemon();
}

/// Every hook command line pondlet writes parses with the real CLI.
fn the_generated_commands_parse_with_the_real_cli() {
    use clap::Parser;
    let exe = pondlet_exe();
    let temp = tempfile::tempdir().unwrap();
    let context = pondlet::hooks::Context::new(exe.clone(), temp.path().to_owned());
    for adapter in pondlet::hooks::ADAPTERS {
        let lines: Vec<Vec<String>> = match adapter.door {
            pondlet::hooks::Door::Settings(door) => door
                .hooks_document(&context)
                .unwrap()
                .as_object()
                .unwrap()
                .values()
                .map(|groups| {
                    pondlet::hooks::split_command_line(
                        groups[0]["hooks"][0]["command"].as_str().unwrap(),
                    )
                })
                .collect(),
            pondlet::hooks::Door::CodexNotify => {
                let mut argv = pondlet::hooks::codex::notify_argv(&context);
                argv.push(r#"{"type":"agent-turn-complete"}"#.to_owned());
                vec![argv]
            }
            pondlet::hooks::Door::None { .. } => continue,
        };
        for argv in lines {
            assert_eq!(
                PathBuf::from(&argv[0]),
                PathBuf::from(path_str(&exe).replace('\\', if cfg!(windows) { "/" } else { "\\" })),
                "{argv:?}"
            );
            let cli = pondlet::cli::Cli::try_parse_from(&argv)
                .unwrap_or_else(|error| panic!("{argv:?}: {error}"));
            let pondlet::cli::Command::Hook { tool, event, .. } = cli.command else {
                panic!("{argv:?} is not `pondlet hook`")
            };
            assert_eq!(tool, adapter.name);
            assert!(
                pondlet::hooks::client::signal(&tool, &event, &serde_json::json!({})).is_some()
                    || event == "Notification"
                    || event == "notify",
                "{tool} {event} means nothing to the client"
            );
        }
    }
}

/// The spawn baseline: `cmd /c exit` (Windows) or `true`, median of five.
fn spawn_baseline() -> f64 {
    let mut samples: Vec<Duration> = (0..5)
        .map(|_| {
            let started = Instant::now();
            let mut command = if cfg!(windows) {
                let mut command = Command::new("cmd");
                command.args(["/c", "exit"]);
                command
            } else {
                Command::new("true")
            };
            command.status().unwrap();
            started.elapsed()
        })
        .collect();
    support::median_ms(&mut samples)
}

/// Design 7, step 9: a hook event costs the daemon one IPC request in and a
/// state change out - no child process, no clock wake, no polling. Measured
/// in-process (the request's round trip and the daemon's own time) and as a
/// whole `pondlet hook` process, beside the spawn baseline.
fn a_hook_event_costs_one_request_and_no_process() {
    let env = Env::new();
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\n{}",
        entry("a", "claude", "")
    ));
    up(&env, &[]);
    let mut client = user(&env);
    await_agent(&env, &mut client, "a", "idle", |agent| {
        agent.state == AgentState::Idle
    });
    let pid = env.daemon_pid().unwrap();
    // The agent's start-up output set the clock for the end of its activity
    // window: that wake belongs to the output, not to the hook events below,
    // and on a slow machine it would fall inside their span. The count
    // starts once the clock has nothing set.
    let deadline = Instant::now() + SLOW;
    let info_before: pondlet::protocol::ServeInfo = loop {
        let info: pondlet::protocol::ServeInfo = client.call(&Request::Info).unwrap();
        if info.wakes.clock_next_ms.is_none() {
            break info;
        }
        assert!(
            Instant::now() < deadline,
            "the clock kept a deadline: {:?}",
            info.wakes
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let children_before = pondlet_term::tree::child_pids(pid).unwrap_or_default();
    let mut agent = as_agent(&env, "a");
    let mut round_trips = Vec::new();
    let mut daemon_us = Vec::new();
    for index in 0..200 {
        let state = if index % 2 == 0 {
            AgentState::Working
        } else {
            AgentState::Idle
        };
        let started = Instant::now();
        let reply = agent
            .request(&Request::Hook {
                tool: "claude".into(),
                event: "bench".into(),
                state,
                message: None,
                final_message: None,
                ends_turn: false,
                turn: None,
                started_ms: None,
            })
            .unwrap();
        round_trips.push(started.elapsed());
        daemon_us.push(Duration::from_micros(reply.took_us));
    }
    let info_after: pondlet::protocol::ServeInfo = client.call(&Request::Info).unwrap();
    let children_after = pondlet_term::tree::child_pids(pid).unwrap_or_default();
    assert_eq!(
        children_before, children_after,
        "a hook event started a process in the daemon"
    );
    assert_eq!(
        info_before.wakes.clock, info_after.wakes.clock,
        "a hook event woke the daemon's clock"
    );
    let round = support::median_ms(&mut round_trips);
    let p95 = support::percentile_ms(&mut round_trips, 95);
    let own = support::median_ms(&mut daemon_us);
    println!(
        "  hook request: round trip median {round:.2} ms, p95 {p95:.2} ms; daemon's own time median {own:.3} ms"
    );
    assert!(
        round < 15.0,
        "a hook round trip over the 15 ms budget: {round}"
    );

    // The whole `pondlet hook` process, as the CLI's hook runs it.
    let token = env.wait_file("a.token");
    let mut walls = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        let mut child = Command::new(pondlet_exe())
            .args(["hook", "claude", "UserPromptSubmit"])
            .env("PONDLET_CONFIG_DIR", &env.config)
            .env("PONDLET_TOKEN", token.trim())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        {
            use std::io::Write;
            let _ = child.stdin.take().unwrap().write_all(br#"{"prompt":"x"}"#);
        }
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        walls.push(started.elapsed());
    }
    let wall = support::median_ms(&mut walls);
    let baseline = spawn_baseline();
    println!(
        "  `pondlet hook` process: {wall:.0} ms wall median (spawn baseline {baseline:.0} ms)"
    );
    env.stop_daemon();
}

#[allow(dead_code)]
fn unused(_: &Path) {}

/// The triggers of every brain call made so far: (kind, from, text).
fn brain_triggers(dir: &Path) -> Vec<(String, String, String)> {
    (1..=brain::calls(dir))
        .map(|n| {
            let prompt = std::fs::read_to_string(brain::path(dir, n, "in")).unwrap_or_default();
            let start = prompt.find("```json\n").expect("a json block") + 8;
            let end = start + prompt[start..].find("\n```").expect("its end");
            let seen: serde_json::Value = serde_json::from_str(&prompt[start..end]).unwrap();
            let field = |name: &str| seen["trigger"][name].as_str().unwrap_or("").to_owned();
            (field("kind"), field("from"), field("text"))
        })
        .collect()
}

/// Design 6.3: under the conductor, a hooked worker's report is decided on
/// at the end of its turn, when it is known whether a wire took the turn.
/// Two reports in one turn ask the brain once, about the latest; a turn a
/// wire carried never asks it; the stall check does not fire between a
/// report and its turn's end. The wire's message is mail like any other,
/// typed by the delivery rule.
fn a_hooked_worker_asks_the_brain_once_per_turn() {
    let env = Env::new();
    let brains = env.root.as_path().join("brain");
    std::fs::create_dir_all(&brains).unwrap();
    std::fs::write(
        brains.join("brain.script"),
        "reply {\"actions\":[{\"wait\":{}}],\"why\":\"let them work\"}\n",
    )
    .unwrap();
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\nroot = \"lead\"\n\
         [[agent]]\nname = \"lead\"\nconductor = {{ brain = {} }}\n\
         {}{}{}\
         [[wire]]\nfrom = \"wired\"\nto = \"rev\"\nprompt = \"Check:\"\n\
         [[channel]]\nname = \"tasks\"\n\n[[channel]]\nname = \"done\"\n\n\
         [[workflow]]\nname = \"build\"\nenter = \"#tasks\"\nfinish = \"#done\"\n",
        support::toml_argv(&brain::argv(&brains)),
        entry("dev", "claude", "listen = [\"tasks\"]"),
        entry("wired", "claude", ""),
        entry_with("rev", "claude", &["--auto-stop"], ""),
    ));
    up(&env, &[]);
    let mut client = user(&env);
    for name in ["dev", "wired", "rev"] {
        await_agent(&env, &mut client, name, "idle from its hook", |agent| {
            agent.state == AgentState::Idle && agent.source == pondlet_core::Source::Hook
        });
    }
    let ran = env.run(&["run", "build", "parse it"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    await_got(&env, "dev", "parse it");
    await_agent(&env, &mut client, "dev", "working from its hook", |agent| {
        agent.state == AgentState::Working && agent.source == pondlet_core::Source::Hook
    });

    // Two reports in the turn: neither asks the brain yet, and the run is
    // not taken for stalled while the turn has not ended.
    ctl(&env, "dev", "report R1 first try");
    ctl(&env, "dev", "report R2 parsed");
    let deadline = Instant::now() + SLOW;
    while std::fs::read_to_string(env.ws.join("dev.reports"))
        .unwrap_or_default()
        .lines()
        .count()
        < 2
    {
        assert!(Instant::now() < deadline, "the reports never ran");
        std::thread::sleep(Duration::from_millis(50));
    }
    for line in std::fs::read_to_string(env.ws.join("dev.reports"))
        .unwrap()
        .lines()
    {
        assert_eq!(line, "0", "a report failed");
    }
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(
        brain_triggers(&brains),
        Vec::<(String, String, String)>::new(),
        "the brain was asked before the turn ended"
    );

    // The turn ends; no wire takes it: the brain is asked once, about the
    // latest report.
    ctl(&env, "dev", "stop all parsed");
    let deadline = Instant::now() + SLOW;
    while !brain::path(&brains, 1, "done").exists() {
        assert!(Instant::now() < deadline, "the brain was never asked");
        std::thread::sleep(Duration::from_millis(50));
    }
    let first = brain_triggers(&brains);
    assert_eq!(
        first[0],
        (
            "report".to_owned(),
            "dev".to_owned(),
            "R2 parsed".to_owned()
        )
    );

    // A worker whose wire takes its turn: the wire carries the final
    // message, typed into `rev` by the delivery rule; the brain is not
    // asked about its report.
    let id = send(&env, &mut client, "wired", "check the lexer");
    await_agent(
        &env,
        &mut client,
        "wired",
        "the message delivered",
        |agent| {
            agent
                .inbox
                .messages
                .iter()
                .any(|message| message.id == id && message.status == "delivered")
        },
    );
    ctl(&env, "wired", "report W1 lexer checked");
    let deadline = Instant::now() + SLOW;
    while !env.ws.join("wired.reports").exists() {
        assert!(Instant::now() < deadline, "the report never ran");
        std::thread::sleep(Duration::from_millis(50));
    }
    ctl(&env, "wired", "stop the lexer is fine");
    await_got(&env, "rev", "the lexer is fine");
    let rev = await_agent(&env, &mut client, "rev", "the wire delivered", |agent| {
        agent
            .inbox
            .messages
            .iter()
            .any(|message| message.via == "wire" && message.status == "delivered")
    });
    assert_eq!(wires_to(&rev).len(), 1, "{rev:#?}");
    // Long enough for a wrongly queued trigger to have been asked.
    std::thread::sleep(Duration::from_millis(1500));
    let reports: Vec<(String, String, String)> = brain_triggers(&brains)
        .into_iter()
        .filter(|(kind, _, _)| kind == "report")
        .collect();
    assert_eq!(
        reports,
        [(
            "report".to_owned(),
            "dev".to_owned(),
            "R2 parsed".to_owned()
        )],
        "exactly one report trigger, for dev's turn"
    );
    env.stop_daemon();
}

/// A hook's word settles a delivery the way a report does: Codex says
/// nothing when its turn starts, so a message whose Enter was pressed waits
/// for confirmation - and the turn-end hook settles it as delivered, through
/// the same `submitted` settle as a report, well before the confirmation
/// timeout.
fn a_hooks_turn_end_settles_a_submitted_message() {
    let env = Env::new();
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\n{}",
        entry("cx", "codex", "")
    ));
    up(&env, &[]);
    let mut client = user(&env);
    let config: serde_json::Value = serde_json::from_str(&env.wait_file("cx.config")).unwrap();
    assert!(config["notify"].is_array(), "{config:#}");
    // Codex says nothing until a turn ends: one turn first, so the delivery
    // rule has a turn state to go by.
    ctl(&env, "cx", "stop warmed up");
    await_agent(&env, &mut client, "cx", "done from notify", |agent| {
        agent.state == AgentState::Done && agent.source == pondlet_core::Source::Hook
    });
    let id = send(&env, &mut client, "cx", "do the thing");
    await_got(&env, "cx", "do the thing");
    let submitted = Instant::now();
    ctl(&env, "cx", "stop did the thing");
    let cx = await_agent(&env, &mut client, "cx", "the message settled", |agent| {
        agent
            .inbox
            .messages
            .iter()
            .any(|message| message.id == id && message.status != "typing")
    });
    let message = cx
        .inbox
        .messages
        .iter()
        .find(|message| message.id == id)
        .unwrap();
    assert_eq!(message.status, "delivered", "{message:#?}");
    assert_eq!(
        message.note.as_deref(),
        Some("its turn ended after the Enter"),
        "settled by the hook's turn end, not by the timeout: {message:#?}"
    );
    assert!(
        submitted.elapsed() < Duration::from_millis(pondlet_core::delivery::CONFIRM_MS),
        "{:?}",
        submitted.elapsed()
    );
    assert_eq!(cx.state, AgentState::Done);
    env.stop_daemon();
}

/// *(step 17)* Codex 0.171.0 ran `notify` twice within 1.6 s after one turn
/// (the briefing). A turn end heard again - the same `turn-id` - is heard
/// and not applied: no wire fires twice, and the briefing's reply is not
/// carried by the repeat. A new turn (a new id) still counts.
fn a_codex_turn_end_heard_twice_counts_once() {
    let env = Env::new();
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\n{}{}\
         [[wire]]\nfrom = \"cx\"\nto = \"sink\"\n",
        entry(
            "cx",
            "codex",
            "deliver = \"unconfirmed\"\nrole_text = \"You write the parser.\""
        ),
        entry_with("sink", "claude", &["--auto-stop"], ""),
    ));
    up(&env, &[]);
    let mut client = user(&env);
    await_agent(&env, &mut client, "sink", "idle", |agent| {
        agent.state == AgentState::Idle
    });

    // The briefing is typed; its turn ends, twice.
    await_got(&env, "cx", "You write the parser.");
    ctl(&env, "cx", "stop Briefing read.");
    await_hooks(&env, "cx", "notify", 1);
    ctl(&env, "cx", "notify-again");
    await_hooks(&env, "cx", "notify", 2);
    let sink = view(&env, &mut client, "sink");
    assert!(
        wires_to(&sink).is_empty(),
        "the repeated briefing turn end fired a wire: {sink:#?}"
    );

    // A real turn, its end heard twice: carried once.
    ctl(&env, "cx", "stop Parser done.");
    await_hooks(&env, "cx", "notify", 3);
    ctl(&env, "cx", "notify-again");
    await_hooks(&env, "cx", "notify", 4);
    let sink = view(&env, &mut client, "sink");
    assert_eq!(wires_to(&sink), ["Parser done."], "{sink:#?}");
    await_got(&env, "sink", "Parser done.");

    // The next turn has a new id: carried.
    ctl(&env, "cx", "stop Lexer done.");
    await_hooks(&env, "cx", "notify", 5);
    let sink = view(&env, &mut client, "sink");
    assert_eq!(
        wires_to(&sink),
        ["Parser done.", "Lexer done."],
        "{sink:#?}"
    );

    // The turn Codex 0.174.0 takes to name its thread: a new id, its own
    // `notify`, the message `{"title":"…"}`. Not the agent's turn: nothing
    // carried, no state from it.
    ctl(&env, "cx", "title Write the parser");
    await_hooks(&env, "cx", "notify", 6);
    let sink = view(&env, &mut client, "sink");
    assert_eq!(
        wires_to(&sink),
        ["Parser done.", "Lexer done."],
        "{sink:#?}"
    );
    let log = std::fs::read_to_string(env.config.join("serve.log")).unwrap_or_default();
    assert_eq!(log.matches("repeats the end of turn").count(), 2, "{log}");
    assert!(
        !log.contains("Write the parser"),
        "the title was heard: {log}"
    );
}

/// *(step 17)* Hooks installed, never heard from, a briefing waiting: before
/// `NOT_READY_MS` the delivery says it waits for the hooks; after it, the
/// person is told in plain words, in `status`, `ls` and the agent view the
/// TUI and the page draw. Codex is started without its update prompt.
fn an_agent_that_never_says_it_is_ready_is_said_to_be_so() {
    let env = Env::new();
    env.write_team(&format!(
        "[workspace]\nname = \"t\"\n{}",
        entry("cx", "codex", "role_text = \"You write the parser.\""),
    ));
    let started = Instant::now();
    up(&env, &[]);
    let mut client = user(&env);

    // Started with -c check_for_update_on_startup=false, before its own
    // arguments; the notify door as before.
    let argv: Vec<String> = serde_json::from_str(&env.wait_file("cx.argv")).unwrap();
    let at = argv
        .iter()
        .position(|arg| arg == "check_for_update_on_startup=false")
        .unwrap_or_else(|| panic!("no update switch: {argv:?}"));
    assert_eq!(argv[at - 1], "-c", "{argv:?}");

    let early = await_agent(&env, &mut client, "cx", "the briefing waiting", |agent| {
        agent.inbox.undelivered == 1 && agent.delivery.is_some()
    });
    if started.elapsed() < Duration::from_secs(25) {
        assert!(early.attention.is_none(), "{early:#?}");
        assert!(
            early
                .delivery
                .as_deref()
                .unwrap()
                .starts_with("waiting for its hooks to say it is ready"),
            "{early:#?}"
        );
    }
    // The clock comes back at the bound: no request needed to see it.
    let told = await_agent(&env, &mut client, "cx", "the person told", |agent| {
        agent.attention.is_some()
    });
    let text = told.attention.unwrap();
    assert!(
        text.starts_with(
            "the agent has not said it is ready; it may be showing a question: `pondlet \
             attach cx`"
        ),
        "{text}"
    );
    assert!(text.contains("deliver = \"unconfirmed\""), "{text}");
    assert_eq!(told.delivery.as_deref(), Some(text.as_str()));
    assert!(
        started.elapsed() >= Duration::from_secs(29),
        "told too early"
    );
    let listed = env.run(&["ls"]).stdout;
    // The row is cut to the width; `status` has the whole text.
    assert!(listed.contains("needs you: the agent has not"), "{listed}");
    let shown = env.run(&["status", "cx"]).stdout;
    assert!(shown.contains("needs you"), "{shown}");
    assert!(shown.contains("pondlet attach cx"), "{shown}");
    assert!(
        got(&env, "cx").is_empty(),
        "typed into it: {:?}",
        got(&env, "cx")
    );

    // Its hook speaks (a turn ended): told no more.
    ctl(&env, "cx", "stop ready");
    await_agent(&env, &mut client, "cx", "the notice gone", |agent| {
        agent.attention.is_none()
    });
    let check = env.run(&["check"]);
    assert!(
        check
            .stdout
            .contains("note: cx: Codex is started with -c check_for_update_on_startup=false"),
        "{check:#?}"
    );
}
