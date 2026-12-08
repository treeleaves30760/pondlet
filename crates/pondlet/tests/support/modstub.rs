//! The stub mod command: what a mod's manifest runs in the tests, instead of
//! a script. `<test exe> modcmd <mode> <out dir> [arg]`.
//!
//! Every run appends its pid to `<out>/pids` first. Modes:
//!
//! - `env` - writes every `PONDLET_*` variable and its working folder to
//!   `<out>/env-<pid>.json`, prints `hello from the stub`;
//! - `probe [dir]` - with its own `PONDLET_TOKEN`, tries every request of
//!   the protocol on a connection of its own each (with `dir` in every
//!   request that has one, if given) and writes the answer's code (`ok` or
//!   the error's code) and message per op to `<out>/probe.json`, with the
//!   scope its hello named; also runs `pondlet mod install` with the
//!   credential;
//! - `sleep <ms>` - sleeps, prints `slept`;
//! - `tree` - starts `child`, then sleeps for ever;
//! - `child` - sleeps for ever;
//! - `big` - prints 2 MiB;
//! - `event [ms]` - appends `{event, json, pid}` to `<out>/events.jsonl`,
//!   then sleeps `ms` (default 0);
//! - `count` - counts its runs in `<out>/count`, prints `run <n>`;
//! - `print <text>` - prints the text (`\n` and `\e` in it are a newline
//!   and an escape);
//! - `bytes <hex>` - prints exactly those bytes;
//! - `fail` - prints `boom` on stderr, exits 3;
//! - `failwith <text>` - prints the text on stderr (`\e` an escape), exits 3;
//! - `call <request json>` - sends that one request with its own
//!   credential and writes `{code, message | data}` to `<out>/call.json`.

#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pondlet::client::{Client, ClientError};
use pondlet::protocol::Request;
use serde_json::{Value, json};

/// Becomes the stub mod command if this process was started as one.
pub fn maybe_run() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some("modcmd") {
        return;
    }
    let mode = args.get(2).cloned().unwrap_or_default();
    let out = PathBuf::from(args.get(3).cloned().unwrap_or_default());
    let arg = args.get(4).cloned();
    let _ = std::fs::create_dir_all(&out);
    append(&out.join("pids"), &format!("{}\n", std::process::id()));
    match mode.as_str() {
        "env" => {
            let vars: serde_json::Map<String, Value> = std::env::vars()
                .filter(|(key, _)| key.starts_with("PONDLET_"))
                .map(|(key, value)| (key, Value::String(value)))
                .collect();
            let cwd = std::env::current_dir().unwrap();
            write(
                &out.join(format!("env-{}.json", std::process::id())),
                &json!({ "vars": vars, "cwd": cwd }).to_string(),
            );
            println!("hello from the stub");
        }
        "probe" => probe(&out, arg.as_deref()),
        "sleep" => {
            let ms: u64 = arg.and_then(|ms| ms.parse().ok()).unwrap_or(1000);
            std::thread::sleep(Duration::from_millis(ms));
            println!("slept");
        }
        "tree" => {
            // Never waited for: it is meant to outlive this process, so the
            // test can see the timeout end the whole tree.
            #[allow(clippy::zombie_processes)]
            let _child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["modcmd", "child", &out.to_string_lossy()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            forever();
        }
        "child" => forever(),
        "big" => {
            let line = "x".repeat(1023);
            let mut stdout = std::io::stdout().lock();
            for _ in 0..2048 {
                let _ = writeln!(stdout, "{line}");
            }
        }
        "event" => {
            let line = json!({
                "event": std::env::var("PONDLET_EVENT").ok(),
                "json": std::env::var("PONDLET_EVENT_JSON").ok(),
                "context": std::env::var("PONDLET_CONTEXT_JSON").ok(),
                "pid": std::process::id(),
            });
            append(&out.join("events.jsonl"), &format!("{line}\n"));
            let ms: u64 = arg.and_then(|ms| ms.parse().ok()).unwrap_or(0);
            std::thread::sleep(Duration::from_millis(ms));
            // Ended on its own (not killed): a test that checks what a stop
            // ended leaves this pid out, as Windows may already have given
            // it to another process.
            append(&out.join("finished"), &format!("{}\n", std::process::id()));
        }
        "count" => {
            let path = out.join("count");
            let n: u64 = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| text.trim().parse().ok())
                .unwrap_or(0)
                + 1;
            write(&path, &n.to_string());
            println!("run {n}");
        }
        "size" => {
            // *(step 12)* A panel that says the size it was run at, and
            // counts its runs.
            let path = out.join("size-runs");
            let n: u64 = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| text.trim().parse().ok())
                .unwrap_or(0)
                + 1;
            write(&path, &n.to_string());
            println!(
                "{}x{}",
                std::env::var("COLUMNS").unwrap_or_default(),
                std::env::var("LINES").unwrap_or_default()
            );
        }
        "print" => {
            let text = arg
                .unwrap_or_default()
                .replace("\\n", "\n")
                .replace("\\e", "\x1b");
            print!("{text}");
        }
        "bytes" => {
            // Raw bytes, as hex: what a tool writing a code page prints.
            let hex = arg.unwrap_or_default();
            let bytes: Vec<u8> = (0..hex.len() / 2)
                .filter_map(|at| u8::from_str_radix(&hex[at * 2..at * 2 + 2], 16).ok())
                .collect();
            let mut stdout = std::io::stdout().lock();
            let _ = stdout.write_all(&bytes);
            let _ = stdout.flush();
        }
        "fail" => {
            eprintln!("something went wrong\nboom");
            std::process::exit(3);
        }
        "failwith" => {
            // A failure line of the mod's own words (`\e` is an escape).
            eprintln!("{}", arg.unwrap_or_default().replace("\\e", "\x1b"));
            std::process::exit(3);
        }
        "call" => {
            // One request (JSON) with its own credential; the answer's code
            // and message to `<out>/call.json`.
            let request: Request = serde_json::from_str(&arg.unwrap_or_default()).unwrap();
            let config = PathBuf::from(std::env::var("PONDLET_CONFIG_DIR").unwrap());
            let token = std::env::var("PONDLET_TOKEN").unwrap();
            let endpoint = pondlet::endpoint::endpoint_for(&config).unwrap();
            let answer = match Client::connect(&endpoint, Some(&token)) {
                Ok(mut client) => match client.request(&request) {
                    Ok(reply) => json!({ "code": "ok", "data": reply.data }),
                    Err(ClientError::Daemon(body)) => {
                        json!({ "code": body.code, "message": body.message })
                    }
                    Err(other) => json!({ "code": "io", "message": other.to_string() }),
                },
                Err(other) => json!({ "code": "connect", "message": other.to_string() }),
            };
            write(&out.join("call.json"), &answer.to_string());
        }
        other => {
            eprintln!("unknown modcmd mode {other}");
            std::process::exit(2);
        }
    }
    std::process::exit(0);
}

fn forever() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn append(path: &Path, text: &str) {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn write(path: &Path, text: &str) {
    let temp = path.with_extension("partial");
    std::fs::write(&temp, text).unwrap();
    std::fs::rename(&temp, path).unwrap();
}

/// Every request, each on a connection of its own (several turn the
/// connection into a stream when allowed), with the stub's own credential.
pub fn requests(dir: Option<&str>) -> Vec<Request> {
    use pondlet_core::AgentState;
    use pondlet_core::board::BoardMode;
    let dir: Option<String> = dir.map(str::to_owned);
    let folder = dir.clone().unwrap_or_else(|| ".".to_owned());
    vec![
        Request::Ping,
        Request::Info,
        Request::Keep,
        Request::Stop,
        Request::Up {
            dir: folder.clone(),
        },
        Request::Down {
            dir: folder.clone(),
        },
        Request::Ls {
            dir: dir.clone(),
            all: true,
        },
        Request::Status {
            dir: dir.clone(),
            agent: None,
            seen: false,
        },
        Request::Status {
            dir: dir.clone(),
            agent: Some("worker".into()),
            seen: true,
        },
        Request::Send {
            dir: dir.clone(),
            agent: "worker".into(),
            text: "from a mod".into(),
        },
        Request::Send {
            dir: dir.clone(),
            agent: "#review".into(),
            text: "from a mod".into(),
        },
        Request::SendRaw {
            dir: dir.clone(),
            agent: "worker".into(),
            data: "aGk=".into(),
        },
        Request::Report {
            text: "a mod reporting".into(),
            blocked: false,
        },
        Request::BoardShow { dir: dir.clone() },
        Request::BoardWrite {
            dir: dir.clone(),
            mode: BoardMode::Append,
            markdown: "- from a mod".into(),
        },
        Request::Subscribe {
            topics: vec!["agents".into()],
        },
        Request::FollowLog,
        Request::Attach {
            dir: dir.clone(),
            agent: "worker".into(),
            cols: 80,
            rows: 24,
        },
        Request::Reports {
            dir: dir.clone(),
            agent: None,
        },
        Request::Reports {
            dir: dir.clone(),
            agent: Some("worker".into()),
        },
        Request::Wait {
            dir: dir.clone(),
            agents: Vec::new(),
            timeout_ms: 10,
        },
        Request::Peek {
            dir: dir.clone(),
            agent: "worker".into(),
            lines: None,
        },
        Request::AgentAdd {
            dir: dir.clone(),
            name: "probe-added".into(),
            like: None,
            parent: None,
            argv: vec!["no-such-program-anywhere".into()],
        },
        Request::AgentStop {
            dir: dir.clone(),
            name: "ghost".into(),
        },
        Request::AgentStart {
            dir: dir.clone(),
            name: "ghost".into(),
        },
        Request::AgentRm {
            dir: dir.clone(),
            name: "ghost".into(),
        },
        Request::RunStart {
            dir: dir.clone(),
            workflow: "no-such-workflow".into(),
            task: "t".into(),
        },
        Request::RunStatus {
            dir: dir.clone(),
            run: None,
        },
        Request::RunStop {
            dir: dir.clone(),
            run: Some("run-00000000".into()),
            reason: None,
        },
        // *(wp23)* No mod may, whatever it declared.
        Request::RunLetThrough {
            dir: dir.clone(),
            run: None,
        },
        Request::RunLog {
            dir: dir.clone(),
            run: None,
        },
        Request::Preview {
            dir: dir.clone(),
            agent: "worker".into(),
        },
        Request::Hook {
            tool: "claude".into(),
            event: "Stop".into(),
            state: AgentState::Done,
            message: None,
            final_message: None,
            ends_turn: true,
            turn: None,
            started_ms: None,
        },
        Request::ModList { dir: dir.clone() },
        Request::ModRun {
            dir: dir.clone(),
            mod_id: "probe".into(),
            action: "probe".into(),
            agent: None,
            run: None,
        },
        Request::ModPanel {
            dir: dir.clone(),
            mod_id: "probe".into(),
            panel: "p".into(),
            watch: false,
            cols: None,
            rows: None,
        },
        Request::ModRefresh {
            dir: dir.clone(),
            mod_id: "probe".into(),
            panel: "p".into(),
        },
        Request::ModReload,
        // *(step 7)* The page's requests.
        Request::PageStart {
            port: None,
            dir: dir.clone(),
        },
        Request::PageStatus,
        Request::PageStop,
        Request::Layouts { dir: dir.clone() },
        Request::LayoutSave {
            layout: serde_json::json!({ "id": "probe", "name": "Probe", "tabs": [] }),
            force: true,
        },
        Request::LayoutsChanged,
        Request::LayoutApply {
            id: "focus".into(),
            dir: dir.clone(),
        },
        Request::Team { dir: dir.clone() },
        Request::Init { dir: folder },
        Request::Resize {
            dir: dir.clone(),
            agent: "worker".into(),
            cols: 80,
            rows: 24,
        },
        Request::Screen {
            dir: dir.clone(),
            agent: "worker".into(),
        },
    ]
}

/// Which variant a request is. An exhaustive match: a `Request` variant
/// added later does not build here until it has a slot, and
/// `every_variant_has_a_probe` fails until `requests` tries it.
pub fn slot(request: &Request) -> usize {
    match request {
        Request::Ping => 0,
        Request::Info => 1,
        Request::Keep => 2,
        Request::Stop => 3,
        Request::Up { .. } => 4,
        Request::Down { .. } => 5,
        Request::Ls { .. } => 6,
        Request::Status { .. } => 7,
        Request::Send { .. } => 8,
        Request::SendRaw { .. } => 9,
        Request::Report { .. } => 10,
        Request::BoardShow { .. } => 11,
        Request::BoardWrite { .. } => 12,
        Request::Subscribe { .. } => 13,
        Request::FollowLog => 14,
        Request::Attach { .. } => 15,
        Request::Reports { .. } => 16,
        Request::Wait { .. } => 17,
        Request::Peek { .. } => 18,
        Request::AgentAdd { .. } => 19,
        Request::AgentStop { .. } => 20,
        Request::AgentStart { .. } => 21,
        Request::AgentRm { .. } => 22,
        Request::RunStart { .. } => 23,
        Request::RunStatus { .. } => 24,
        Request::RunStop { .. } => 25,
        Request::RunLog { .. } => 26,
        Request::Preview { .. } => 27,
        Request::Hook { .. } => 28,
        Request::ModList { .. } => 29,
        Request::ModRun { .. } => 30,
        Request::ModPanel { .. } => 31,
        Request::ModRefresh { .. } => 32,
        Request::ModReload => 33,
        Request::PageStart { .. } => 34,
        Request::PageStatus => 35,
        Request::PageStop => 36,
        Request::Layouts { .. } => 37,
        Request::LayoutSave { .. } => 38,
        Request::Team { .. } => 39,
        Request::Init { .. } => 40,
        Request::Resize { .. } => 41,
        Request::Screen { .. } => 42,
        Request::LayoutsChanged => 43,
        Request::LayoutApply { .. } => 44,
        Request::RunLetThrough { .. } => 45,
    }
}

/// How many slots [`slot`] has.
pub const SLOTS: usize = 46;

/// A key per request: its op, and what it is about when two share an op.
pub fn key(request: &Request) -> String {
    match request {
        Request::Status { agent: Some(_), .. } => "status-agent".into(),
        Request::Reports { agent: Some(_), .. } => "reports-agent".into(),
        Request::Send { agent, .. } if agent.starts_with('#') => "send-channel".into(),
        other => other.op().to_owned(),
    }
}

fn probe(out: &Path, dir: Option<&str>) {
    let config = PathBuf::from(std::env::var("PONDLET_CONFIG_DIR").unwrap());
    let token = std::env::var("PONDLET_TOKEN").unwrap();
    let endpoint = pondlet::endpoint::endpoint_for(&config).unwrap();
    let mut answers = serde_json::Map::new();
    let mut messages = serde_json::Map::new();
    let mut scope = Value::Null;
    for request in requests(dir) {
        let answer = match Client::connect(&endpoint, Some(&token)) {
            Ok(mut client) => {
                scope = serde_json::to_value(&client.scope).unwrap();
                match client.request(&request) {
                    Ok(_) => "ok".to_owned(),
                    Err(ClientError::Daemon(body)) => {
                        messages.insert(key(&request), Value::String(body.message.clone()));
                        body.code
                    }
                    Err(other) => format!("io: {other}"),
                }
            }
            Err(ClientError::Daemon(body)) => format!("hello: {}", body.code),
            Err(other) => format!("connect: {other}"),
        };
        answers.insert(key(&request), Value::String(answer));
    }
    // The CLI refuses to install with a credential (a mod installing a mod).
    let pondlet = std::env::var("PONDLET_BIN").unwrap();
    let install = std::process::Command::new(&pondlet)
        .args(["mod", "install", &out.to_string_lossy(), "--yes", "--json"])
        .output()
        .unwrap();
    answers.insert(
        "cli-mod-install".into(),
        Value::String(
            serde_json::from_slice::<Value>(&install.stdout)
                .ok()
                .and_then(|value| value["error"]["code"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("exit {:?}", install.status.code())),
        ),
    );
    write(
        &out.join("probe.json"),
        &json!({ "scope": scope, "answers": answers, "messages": messages }).to_string(),
    );
    println!("probed");
}
