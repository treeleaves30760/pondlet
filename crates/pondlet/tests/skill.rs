//! Step 5, the top agent way 1: the skill. Every command it shows parses
//! with the real CLI, so the two cannot drift apart; `skill install` writes
//! only inside the folder it is given (a throwaway HOME, config directory
//! and workspace are watched for anything else); a second install changes
//! nothing.

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use clap::Parser;
use pondlet::cli::Cli;

/// Splits a command line as a POSIX shell would for these simple cases:
/// spaces separate words, '…' and "…" quote.
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for character in line.chars() {
        match (quote, character) {
            (Some(open), close) if open == close => quote = None,
            (Some(_), other) => word.push(other),
            (None, '\'' | '"') => {
                quote = Some(character);
                started = true;
            }
            (None, ' ') => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, other) => {
                word.push(other);
                started = true;
            }
        }
    }
    assert!(quote.is_none(), "unbalanced quotes in {line:?}");
    if started {
        words.push(word);
    }
    words
}

#[test]
fn every_command_the_skill_shows_parses_with_the_real_cli() {
    let text = pondlet::skill::text();
    let commands = pondlet::skill::commands_in(&text);
    assert!(commands.len() >= 15, "{commands:?}");
    let mut verbs = std::collections::BTreeSet::new();
    for command in &commands {
        let words = shell_words(command);
        let cli = Cli::try_parse_from(&words)
            .unwrap_or_else(|error| {
                panic!("the skill shows `{command}`, which does not parse:\n{error}")
            })
            .lift_trailing_flags()
            .unwrap_or_else(|error| panic!("`{command}`: {error}"));
        drop(cli);
        verbs.insert(words[1].clone());
    }
    // The verbs of design 6.3's table are all taught.
    for verb in [
        "status", "agent", "send", "wait", "reports", "peek", "report", "run", "board",
    ] {
        assert!(
            verbs.contains(verb),
            "the skill never shows `{verb}`: {verbs:?}"
        );
    }
    // `--help` of every verb the skill names answers (no daemon needed).
    for verb in &verbs {
        let mut command = std::process::Command::new(support::pondlet_exe());
        command
            .args([verb.as_str(), "--help"])
            .stdin(Stdio::null())
            .env(
                "PONDLET_CONFIG_DIR",
                std::env::temp_dir().join("pondlet-skill-never"),
            );
        let ran = support::run_command(command);
        assert_eq!(ran.code, 0, "{verb} --help: {ran:#?}");
    }
}

#[test]
fn the_skill_is_small_and_says_what_the_design_asks() {
    let text = pondlet::skill::text();
    println!("the skill is {} bytes", text.len());
    assert!(text.len() <= 6 * 1024, "{} bytes", text.len());
    for needle in [
        "below you",
        "is the only way to hand",
        "one precise task",
        "end your turn",
        "[report from <agent>]",
        "wait",
        "Never sleep and poll",
        "report --blocked",
        "secret",
        "As a worker",
    ] {
        assert!(text.contains(needle), "the skill does not say {needle:?}");
    }
}

/// Every file under `root`, with its contents.
fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                files.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    std::fs::read(&path).unwrap(),
                );
            }
        }
    }
    files
}

struct Place {
    _temp: tempfile::TempDir,
    home: PathBuf,
    config: PathBuf,
    ws: PathBuf,
}

impl Place {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        // Spelled canonically, as pondlet prints it (see `support::Env::new`).
        let root = pondlet_core::paths::canonical(temp.path()).unwrap();
        let home = root.join("home");
        let ws = root.join("work space");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(home.join(".claude").join("settings.json"), "{}").unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("README.md"), "a project").unwrap();
        Self {
            config: root.join("config"),
            home,
            ws,
            _temp: temp,
        }
    }

    fn run(&self, args: &[&str]) -> support::Ran {
        let mut command = std::process::Command::new(support::pondlet_exe());
        command
            .args(args)
            .current_dir(&self.ws)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("PONDLET_CONFIG_DIR", &self.config)
            .env_remove("PONDLET_TOKEN")
            .stdin(Stdio::null());
        support::run_command(command)
    }
}

#[test]
fn install_writes_only_inside_the_project_and_twice_is_a_no_op() {
    let place = Place::new();
    let home_before = tree(&place.home);
    let ws_before = tree(&place.ws);

    let first = place.run(&["skill", "install"]);
    assert_eq!(first.code, 0, "{first:#?}");
    let skill_md = |dir: &str| {
        let mut path = place.ws.clone();
        for part in dir.split('/') {
            path.push(part);
        }
        path.join("pondlet").join("SKILL.md")
    };
    let agents = skill_md(".agents/skills");
    let claude = skill_md(".claude/skills");
    // It says exactly which files it wrote.
    for path in [&agents, &claude] {
        assert!(
            first
                .stdout
                .contains(&format!("created {}", path.display())),
            "{first:#?}"
        );
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            pondlet::skill::text()
        );
    }
    // Nothing else changed: the home directory, the config directory, the
    // rest of the project.
    assert_eq!(tree(&place.home), home_before, "the home directory changed");
    assert!(!place.config.exists(), "the config directory was created");
    let mut ws_after = tree(&place.ws);
    for path in [&agents, &claude] {
        assert!(
            ws_after
                .remove(path.strip_prefix(&place.ws).unwrap())
                .is_some()
        );
    }
    assert_eq!(ws_after, ws_before, "something else in the project changed");

    // Twice: already up to date, and the files are not even rewritten.
    let modified = std::fs::metadata(&agents).unwrap().modified().unwrap();
    let second = place.run(&["skill", "install", "--json"]);
    assert_eq!(second.code, 0, "{second:#?}");
    let json = second.json();
    let files = json["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(
        files.iter().all(|file| file["status"] == "unchanged"),
        "{json:#}"
    );
    assert_eq!(
        std::fs::metadata(&agents).unwrap().modified().unwrap(),
        modified
    );
    let third = place.run(&["skill", "install"]);
    assert!(third.stdout.contains("already up to date"), "{third:#?}");

    // An edited copy is updated, and said so.
    std::fs::write(&claude, "old text").unwrap();
    let updated = place.run(&["skill", "install", "--tool", "claude"]);
    assert!(
        updated
            .stdout
            .contains(&format!("updated {}", claude.display())),
        "{updated:#?}"
    );
    assert!(!updated.stdout.contains(".agents"), "{updated:#?}");
}

#[test]
fn global_install_needs_the_flag_and_goes_under_home() {
    let place = Place::new();
    let ws_before = tree(&place.ws);
    let ran = place.run(&["skill", "install", "--global", "--tool", "codex", "--json"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    let written = place
        .home
        .join(".agents")
        .join("skills")
        .join("pondlet")
        .join("SKILL.md");
    assert!(written.is_file());
    assert_eq!(ran.json()["files"][0]["status"], "created");
    assert_eq!(
        tree(&place.ws),
        ws_before,
        "a global install touched the project"
    );
}

#[test]
fn a_tool_it_does_not_know_is_an_error_in_the_house_format() {
    let place = Place::new();
    let ran = place.run(&["skill", "install", "--tool", "notepad"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(ran.stderr.contains("error[invalid]"), "{ran:#?}");
    assert!(ran.stderr.contains("hint:"), "{ran:#?}");
    assert!(ran.stderr.contains("claude, codex"), "{ran:#?}");
    assert!(ran.stderr.contains("next:"), "{ran:#?}");
    assert!(tree(&place.ws).len() == 1, "something was written");
    let json = place.run(&["skill", "print", "--tool", "notepad", "--json"]);
    assert_eq!(json.json()["error"]["code"], "invalid");
    // *(polish)* The hint agrees with the table: it never says every tool
    // reads the default folders, and names each tool that reads a folder
    // of its own, with that folder.
    let hint = json.json()["error"]["hint"].as_str().unwrap().to_owned();
    assert!(!hint.contains("every one of them"), "{hint}");
    for entry in pondlet::skill::TOOLS {
        let default =
            entry.dir == pondlet::skill::AGENTS_DIR || entry.dir == pondlet::skill::CLAUDE_DIR;
        if default {
            assert!(hint.contains(entry.tool), "{}: {hint}", entry.tool);
        } else {
            assert!(
                hint.contains(&format!("{} ({}", entry.tool, entry.dir)),
                "{} reads {}: {hint}",
                entry.tool,
                entry.dir
            );
        }
    }
    assert!(
        hint.contains("cursor (.cursor/skills, unconfirmed)"),
        "{hint}"
    );
    assert!(hint.contains("kiro (.kiro/skills)"), "{hint}");
}

#[test]
fn print_writes_the_skill_and_its_json_twin() {
    let place = Place::new();
    let text = place.run(&["skill", "print"]);
    assert_eq!(text.code, 0);
    assert_eq!(text.stdout.trim_end(), pondlet::skill::text().trim_end());
    let json = place
        .run(&["skill", "print", "--tool", "claude", "--json"])
        .json();
    assert_eq!(json["name"], "pondlet");
    assert_eq!(json["installs_to"][0], ".claude/skills/pondlet/SKILL.md");
    assert_eq!(json["text"], pondlet::skill::text());
    // As text, --tool says where that tool reads it - on stderr, so stdout
    // stays the skill alone (`skill print --tool kiro > SKILL.md`).
    for (tool, path) in [
        ("claude", ".claude/skills/pondlet/SKILL.md"),
        ("kiro", ".kiro/skills/pondlet/SKILL.md"),
        ("codex", ".agents/skills/pondlet/SKILL.md"),
    ] {
        let ran = place.run(&["skill", "print", "--tool", tool]);
        assert_eq!(ran.code, 0, "{ran:#?}");
        assert_eq!(ran.stdout.trim_end(), pondlet::skill::text().trim_end());
        assert!(
            ran.stderr.contains(&format!("{tool} reads it from {path}")),
            "{ran:#?}"
        );
    }
    assert!(!place.config.exists());
}
