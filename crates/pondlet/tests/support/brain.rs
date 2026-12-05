//! The stub brain: what the conductor runs in the tests instead of an agent
//! CLI's one-shot mode. `<test exe> brain <dir>` (and, for a process tree,
//! `<test exe> brain-child <dir> <n>`).
//!
//! Each call is numbered `n` from 1 (by the `brain-*.in` files already in
//! `<dir>`; calls are never concurrent for one run). It records what it got
//! on stdin to `<dir>/brain-<n>.in` and its pid to `<dir>/brain-<n>.pid`,
//! then does what line `n` of `<dir>/brain.script` says (the last line again
//! when the script is shorter):
//!
//! - `reply <text>` - prints the text (`\n` in it is a newline), exits 0;
//! - `exit <code> <text>` - prints the text on stderr (`\n` in it is a
//!   newline), exits with the code;
//! - `hang` - never answers;
//! - `hang-tree` - starts a child that never ends (its pid in
//!   `<dir>/brain-<n>.child`), then never answers;
//! - `reply-leave-holder <text>` - starts a child that keeps the brain's
//!   stdout open for 90 s (its pid in `<dir>/brain-<n>.holder`, then
//!   `<dir>/brain-<n>.holder-done` when it ends; on Unix in a process group
//!   of its own), prints the text and exits 0.
//!
//! It writes `<dir>/brain-<n>.done` once it has answered.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Becomes the stub brain if this process was started as one.
pub fn maybe_run() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("brain") => run(Path::new(&args[2])),
        Some("brain-child") => {
            let dir = Path::new(&args[2]);
            let n = &args[3];
            write(
                &dir.join(format!("brain-{n}.child")),
                &std::process::id().to_string(),
            );
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        Some("brain-holder") => {
            // Holds the stdout it inherited for 90 s, then says it is done.
            let dir = Path::new(&args[2]);
            let n = &args[3];
            write(
                &dir.join(format!("brain-{n}.holder")),
                &std::process::id().to_string(),
            );
            std::thread::sleep(Duration::from_secs(90));
            write(&dir.join(format!("brain-{n}.holder-done")), "done");
            std::process::exit(0);
        }
        _ => {}
    }
}

fn write(path: &Path, text: &str) {
    let temp = path.with_extension("partial");
    std::fs::write(&temp, text).unwrap();
    std::fs::rename(&temp, path).unwrap();
}

/// The argv a team file names for this brain.
pub fn argv(dir: &Path) -> Vec<String> {
    vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "brain".to_owned(),
        dir.to_string_lossy().into_owned(),
    ]
}

/// The calls made so far.
pub fn calls(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    name.starts_with("brain-") && name.ends_with(".in")
                })
                .count()
        })
        .unwrap_or(0)
}

pub fn path(dir: &Path, n: usize, what: &str) -> PathBuf {
    dir.join(format!("brain-{n}.{what}"))
}

fn run(dir: &Path) -> ! {
    let n = calls(dir) + 1;
    let mut input = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut input);
    write(&path(dir, n, "pid"), &std::process::id().to_string());
    write(&path(dir, n, "in"), &String::from_utf8_lossy(&input));
    let script = std::fs::read_to_string(dir.join("brain.script")).unwrap_or_default();
    let lines: Vec<&str> = script.lines().filter(|line| !line.is_empty()).collect();
    let line = lines
        .get(n - 1)
        .or(lines.last())
        .copied()
        .unwrap_or(r#"reply {"actions":[{"wait":{}}],"why":"no script"}"#);
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    match verb {
        "reply" => {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(rest.replace("\\n", "\n").as_bytes());
            let _ = out.flush();
            write(&path(dir, n, "done"), "reply");
            std::process::exit(0);
        }
        "exit" => {
            let (code, text) = rest.split_once(' ').unwrap_or((rest, ""));
            eprint!("{}", text.replace("\\n", "\n"));
            write(&path(dir, n, "done"), "exit");
            std::process::exit(code.parse().unwrap_or(1));
        }
        "reply-leave-holder" => {
            // A process left behind that holds the brain's stdout open, in a
            // process group of its own (out of reach of the brain's group).
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args(["brain-holder", &dir.to_string_lossy(), &n.to_string()])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            let _holder = command.spawn().unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(120);
            while !path(dir, n, "holder").exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(rest.replace("\\n", "\n").as_bytes());
            let _ = out.flush();
            write(&path(dir, n, "done"), "reply");
            std::process::exit(0);
        }
        "hang-tree" => {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["brain-child", &dir.to_string_lossy(), &n.to_string()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            // The child never ends, so neither does this.
            let _ = child.wait();
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        _ => loop {
            std::thread::sleep(Duration::from_secs(3600));
        },
    }
}
