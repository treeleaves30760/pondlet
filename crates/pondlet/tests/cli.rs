//! The acceptance rules every command shares (design 6.5, "Every command")
//! and the structural performance rules (design 7) that a source scan can
//! hold: only the daemon start creates a process, and nothing re-executes
//! itself on the command path.

mod support;

use clap::CommandFactory;
use pondlet::cli::Cli;
use support::Env;
use unicode_width::UnicodeWidthStr;

fn all_commands(command: &clap::Command, path: String, out: &mut Vec<(String, clap::Command)>) {
    // clap's own `help` subcommand is not ours to document.
    for sub in command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
    {
        let name = format!("{path} {}", sub.get_name()).trim().to_owned();
        out.push((name.clone(), sub.clone()));
        all_commands(sub, name, out);
    }
}

#[test]
fn every_command_has_examples_and_a_json_twin() {
    let mut root = Cli::command();
    root.build();
    let mut commands = vec![("pondlet".to_owned(), root.clone())];
    all_commands(&root, String::new(), &mut commands);
    assert!(commands.len() > 15, "{}", commands.len());
    for (name, mut command) in commands {
        let help = command.render_long_help().to_string();
        assert!(
            help.contains("Examples:"),
            "`{name} --help` has no example:\n{help}"
        );
        if name != "pondlet" {
            assert!(
                command.get_arguments().any(|arg| arg.get_id() == "json"),
                "`{name}` has no --json"
            );
        }
        for line in help.lines() {
            assert!(
                line.width() <= 80,
                "`{name} --help` is wider than 80 columns: {line}"
            );
        }
    }
}

/// Every piece of text a command's help is made of: about, long about,
/// before and after help (short and long), and every argument's help.
fn help_texts(command: &clap::Command) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut put = |what: &str, text: Option<&clap::builder::StyledStr>| {
        if let Some(text) = text {
            out.push((what.to_owned(), text.to_string()));
        }
    };
    put("about", command.get_about());
    put("long about", command.get_long_about());
    put("before help", command.get_before_help());
    put("before long help", command.get_before_long_help());
    put("after help", command.get_after_help());
    put("after long help", command.get_after_long_help());
    for arg in command.get_arguments() {
        let name = arg.get_id().as_str();
        if let Some(help) = arg.get_help() {
            out.push((format!("{name}'s help"), help.to_string()));
        }
        if let Some(help) = arg.get_long_help() {
            out.push((format!("{name}'s long help"), help.to_string()));
        }
    }
    out
}

/// Every command, hidden ones too, built (global flags in place), with the
/// `pondlet ...` words that reach it.
fn whole_tree() -> Vec<(String, clap::Command)> {
    let mut root = Cli::command();
    root.build();
    let mut commands = vec![("pondlet".to_owned(), root.clone())];
    all_commands(&root, String::new(), &mut commands);
    commands
}

/// No user-visible text carries a note of when it was built: `*(step 6,
/// mods)*`, `*(polish)*` and the like belong in the source, not the help.
#[test]
fn no_help_text_carries_a_build_step_marker() {
    let mut found = Vec::new();
    for (name, mut command) in whole_tree() {
        let mut texts = help_texts(&command);
        texts.push(("--help".to_owned(), command.render_help().to_string()));
        texts.push((
            "long --help".to_owned(),
            command.render_long_help().to_string(),
        ));
        for (what, text) in texts {
            for marker in ["*(", "(step ", "(polish)", "(merge"] {
                if text.contains(marker) {
                    found.push(format!("`{name}` {what}: {marker} in {text:?}"));
                }
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// Every flag and every positional of every command says what it is.
#[test]
fn every_flag_and_positional_has_help() {
    let mut missing = Vec::new();
    for (name, command) in whole_tree() {
        for arg in command.get_arguments() {
            let id = arg.get_id().as_str();
            // clap's own.
            if id == "help" || id == "version" {
                continue;
            }
            let has = |text: Option<&clap::builder::StyledStr>| {
                text.is_some_and(|text| !text.to_string().trim().is_empty())
            };
            if !has(arg.get_help()) && !has(arg.get_long_help()) {
                let shown = match arg.get_long() {
                    Some(long) => format!("--{long}"),
                    None => id.to_uppercase(),
                };
                missing.push(format!("`{name}` {shown}"));
            }
        }
    }
    assert!(missing.is_empty(), "no help for:\n{}", missing.join("\n"));
}

/// The help is wrapped at 80 columns. A line of after-help written longer
/// than that is wrapped by the parser, leaving a word or two alone on the
/// next line; so every line written by hand fits as written.
#[test]
fn no_help_line_is_written_wider_than_the_help_wraps() {
    // What `cli.rs` sets (`max_term_width = 80`).
    let width = 80;
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("cli.rs"),
    )
    .unwrap();
    assert!(source.contains("max_term_width = 80,"));
    let mut wide = Vec::new();
    for (name, command) in whole_tree() {
        for (what, text) in help_texts(&command) {
            // Doc-comment help is one paragraph the parser fills; what is
            // laid out by hand is the before and after help.
            if !what.contains("before") && !what.contains("after") {
                continue;
            }
            for line in text.lines() {
                if line.width() > width {
                    wide.push(format!("`{name}` {what} ({}): {line}", line.width()));
                }
            }
        }
    }
    assert!(wide.is_empty(), "{}", wide.join("\n"));
}

/// The Usage line names the program as people type it, on every platform
/// (not `pondlet.exe`).
#[test]
fn the_usage_line_says_pondlet() {
    let env = Env::new();
    for args in [
        &["--help"][..],
        &["mod", "--help"],
        &["serve", "stop", "--help"],
    ] {
        let ran = env.run(args);
        assert_eq!(ran.code, 0, "{args:?}: {ran:#?}");
        assert!(
            ran.stdout.contains("Usage: pondlet "),
            "{args:?}: {}",
            ran.stdout
        );
        assert!(
            !ran.stdout.contains("pondlet.exe"),
            "{args:?}: {}",
            ran.stdout
        );
    }
    let wrong = env.run(&["layout", "nope"]);
    assert_eq!(wrong.code, 2, "{wrong:#?}");
    assert!(!wrong.stderr.contains("pondlet.exe"), "{}", wrong.stderr);
}

/// A run of spaces inside a sentence: what a line continuation that lost
/// its backslash leaves (`"...the top \` + newline + indent became 20
/// spaces in a message). Scans every string literal of the crates' source,
/// which is where every message, hint, finding and help text is written,
/// and the help as rendered and the hook table as they are reached.
#[test]
fn no_user_facing_text_has_a_run_of_spaces_inside_a_sentence() {
    let mut found = Vec::new();
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned();
    let mut files = Vec::new();
    for krate in ["pondlet", "pondlet-core", "pondlet-term"] {
        let mut dirs = vec![crates.join(krate).join("src")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    files.push(path);
                }
            }
        }
    }
    assert!(files.len() > 50, "{}", files.len());
    for path in &files {
        let source = std::fs::read_to_string(path).unwrap();
        // A file's unit tests hold expected tables, laid out on purpose.
        let source = source
            .split("\n#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or_default();
        for (line_no, text) in string_literals(source) {
            for line in text.split('\n') {
                if let Some(run) = sentence_gap(line) {
                    found.push(format!(
                        "{}:{line_no}: {run} spaces in {line:?}",
                        path.strip_prefix(&crates).unwrap().display()
                    ));
                }
            }
        }
    }
    // What is reached at run time: the help, and the hook table `status`
    // quotes.
    for (name, mut command) in whole_tree() {
        for line in command.render_long_help().to_string().lines() {
            if let Some(run) = sentence_gap(line) {
                found.push(format!("`{name} --help`: {run} spaces in {line:?}"));
            }
        }
    }
    for adapter in pondlet::hooks::ADAPTERS {
        let text = pondlet::hooks::no_door(adapter.name).unwrap_or_default();
        if text.contains("  ") {
            found.push(format!("the hook table, {}: {text:?}", adapter.name));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The longest run of 3 or more spaces between two words of a line that is
/// prose: a line that starts with its first word (an indented line is a
/// table row or an example, aligned on purpose).
fn sentence_gap(line: &str) -> Option<usize> {
    if line.starts_with([' ', '\t']) || line.trim().is_empty() {
        return None;
    }
    let body = line.trim_end();
    let mut longest = 0;
    let mut run = 0;
    for character in body.chars() {
        if character == ' ' {
            run += 1;
        } else {
            // A run before `#` lines up a TOML comment (the starter file).
            if character != '#' {
                longest = longest.max(run);
            }
            run = 0;
        }
    }
    (longest >= 3).then_some(longest)
}

/// The contents of every string literal in Rust source, with the line it
/// starts on: escapes read (`\n` a newline; a backslash at a line's end
/// skips the newline and the next line's indent, as Rust does), comments,
/// character literals and lifetimes skipped.
fn string_literals(source: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut at = 0;
    let mut line = 1;
    let count_lines =
        |from: usize, to: usize| chars[from..to].iter().filter(|c| **c == '\n').count();
    while at < chars.len() {
        let c = chars[at];
        let next = chars.get(at + 1).copied();
        if c == '/' && next == Some('/') {
            while at < chars.len() && chars[at] != '\n' {
                at += 1;
            }
            continue;
        }
        if c == '/' && next == Some('*') {
            let start = at;
            let mut depth = 0;
            while at < chars.len() {
                if chars[at] == '/' && chars.get(at + 1) == Some(&'*') {
                    depth += 1;
                    at += 2;
                } else if chars[at] == '*' && chars.get(at + 1) == Some(&'/') {
                    depth -= 1;
                    at += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    at += 1;
                }
            }
            line += count_lines(start, at);
            continue;
        }
        if c == '\'' {
            // A character literal ('x', '\n', '\u{..}') or a lifetime.
            if next == Some('\\') {
                let start = at;
                // The quote, the backslash and the escaped character.
                at += 3;
                while at < chars.len() && chars[at] != '\'' {
                    at += 1;
                }
                at += 1;
                line += count_lines(start, at.min(chars.len()));
            } else if chars.get(at + 2) == Some(&'\'') {
                at += 3;
            } else {
                at += 1;
            }
            continue;
        }
        // A raw string: r"..", r#".."#, br#".."#.
        let raw_from = if c == 'r' {
            Some(at + 1)
        } else if c == 'b' && next == Some('r') {
            Some(at + 2)
        } else {
            None
        };
        let word_before = at > 0 && (chars[at - 1].is_alphanumeric() || chars[at - 1] == '_');
        if let (Some(from), false) = (raw_from, word_before) {
            let mut hashes = 0;
            while chars.get(from + hashes) == Some(&'#') {
                hashes += 1;
            }
            if chars.get(from + hashes) == Some(&'"') {
                let start = from + hashes + 1;
                let mut end = start;
                let closing: String = std::iter::once('"')
                    .chain(std::iter::repeat_n('#', hashes))
                    .collect();
                let closing: Vec<char> = closing.chars().collect();
                while end < chars.len() && !chars[end..].starts_with(&closing) {
                    end += 1;
                }
                out.push((line, chars[start..end].iter().collect()));
                line += count_lines(at, end);
                at = end + closing.len();
                continue;
            }
        }
        if c == '"' {
            let start_line = line;
            let mut text = String::new();
            at += 1;
            while at < chars.len() && chars[at] != '"' {
                match chars[at] {
                    '\\' => {
                        let escaped = chars.get(at + 1).copied().unwrap_or(' ');
                        at += 2;
                        match escaped {
                            'n' => text.push('\n'),
                            '\n' => {
                                line += 1;
                                while at < chars.len() && chars[at].is_whitespace() {
                                    if chars[at] == '\n' {
                                        line += 1;
                                    }
                                    at += 1;
                                }
                            }
                            // Any other escape stands for one character
                            // that is not a space.
                            'u' => {
                                while at < chars.len() && chars[at] != '}' {
                                    at += 1;
                                }
                                at += 1;
                                text.push('x');
                            }
                            'x' => {
                                at += 2;
                                text.push('x');
                            }
                            _ => text.push('x'),
                        }
                    }
                    '\n' => {
                        line += 1;
                        text.push('\n');
                        at += 1;
                    }
                    other => {
                        text.push(other);
                        at += 1;
                    }
                }
            }
            at += 1;
            out.push((start_line, text));
            continue;
        }
        if c == '\n' {
            line += 1;
        }
        at += 1;
    }
    out
}

/// `mod context --run -- <program> <args>` fills `{key}` into the arguments
/// only: the program is a path, and a path may hold braces (Windows has
/// folders named `{6D809377-...}`).
#[test]
fn context_run_takes_the_program_as_written() {
    let env = Env::new();
    let tools = env.root.as_path().join("tools {x}");
    std::fs::create_dir_all(&tools).unwrap();
    let program = tools.join(support::pondlet_exe().file_name().unwrap());
    std::fs::copy(support::pondlet_exe(), &program).unwrap();
    let context = serde_json::json!({
        "context": "workspace",
        "workspace": { "name": "the team" },
        "x": "NOT-THE-FOLDER",
        "key": "workspace.name",
    })
    .to_string();
    // The copy, run as `<it> mod context {key}`: the outer fills `{key}`,
    // the inner prints that value of the same context.
    let ran = env.run_with(
        &[
            "mod",
            "context",
            "--run",
            "--",
            &support::path_str(&program),
            "mod",
            "context",
            "{key}",
        ],
        &[("PONDLET_CONTEXT_JSON", &context)],
    );
    assert_eq!(ran.code, 0, "{ran:#?}");
    assert_eq!(ran.stdout.trim(), "the team", "{ran:#?}");
}

#[test]
fn the_starter_team_file_validates() {
    let temp = tempfile::tempdir().unwrap();
    let text = pondlet::app::starter("my project");
    let loaded = pondlet_core::Team::parse(&text, &temp.path().join("pondlet.toml"), temp.path())
        .unwrap_or_else(|errors| panic!("{errors}"));
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    assert_eq!(loaded.team.root.as_deref(), Some("lead"));
}

/// Design 7: a command that talks to a daemon starts no process, and there
/// is no self re-exec on the command path. This crate creates two kinds of
/// process: the daemon, in `serve.rs` (also when the TUI's `S` starts it:
/// through the same function), *(step 5)* the conductor's brain, and
/// *(step 6, mods)* `git` for `mod install/update` and a mod's command.
#[test]
fn only_the_daemon_start_creates_a_process() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    // Every source file, the daemon's modules (`src/daemon/`) included.
    let mut files = Vec::new();
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                files.push(path);
            }
        }
    }
    assert!(files.len() > 15, "{files:?}");
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        for needle in [
            "Command::new",
            "process::Command",
            "current_exe",
            "CreateProcess",
            "execv",
        ] {
            if text.contains(needle) {
                found.push((file.clone(), needle));
            }
        }
    }
    found.sort_unstable();
    assert_eq!(
        found,
        [
            // *(step 6, mods)* `mod install/update`'s `git` (`src/mods/cli.rs`):
            // a child of the CLI for those two commands only, never the daemon's.
            ("cli.rs".to_owned(), "Command::new"),
            // *(step 10)* `mod context --run` (`src/mods/cli.rs`): a mod's
            // own command starting the program it names, in the mod's
            // process tree; it talks to no daemon.
            ("cli.rs".to_owned(), "process::Command"),
            // *(step 5)* The conductor's brain: one process per decision,
            // never per request (design 6.3, 7).
            ("conductor.rs".to_owned(), "Command::new"),
            ("conductor.rs".to_owned(), "process::Command"),
            // *(step 9)* Names the `pondlet hook` command an agent CLI's
            // hooks run; the daemon itself never runs it.
            ("daemon.rs".to_owned(), "current_exe"),
            // *(step 6, mods)* A mod's command (`src/daemon/mods.rs`): one
            // process per action, event or panel run, never per request;
            // `current_exe` is the `PONDLET_BIN` it is handed.
            ("mods.rs".to_owned(), "Command::new"),
            ("mods.rs".to_owned(), "current_exe"),
            ("mods.rs".to_owned(), "process::Command"),
            // *(step 7)* `pondlet page` opens the browser, once, in the CLI
            // (never the daemon, never per request).
            ("open.rs".to_owned(), "Command::new"),
            ("open.rs".to_owned(), "process::Command"),
            ("serve.rs".to_owned(), "Command::new"),
            ("serve.rs".to_owned(), "current_exe"),
            // `std::os::windows::process::CommandExt`, for the daemon's flags.
            ("serve.rs".to_owned(), "process::Command"),
        ]
    );
    // *(step 6, mods)* One Command each: git in the CLI, a mod's command in
    // the daemon. *(step 10)* And `mod context --run`'s program, in the CLI
    // a mod's command runs, in the function only that subcommand reaches.
    let mods_cli = std::fs::read_to_string(src.join("mods").join("cli.rs")).unwrap();
    assert_eq!(mods_cli.matches("Command::new").count(), 2);
    assert!(mods_cli.contains(r#"Command::new("git")"#));
    assert!(mods_cli.contains("std::process::Command::new(&program)"));
    assert!(mods_cli.contains("} => context(key.as_deref(), format.as_deref(), &program),"));
    let mods_daemon = std::fs::read_to_string(src.join("daemon").join("mods.rs")).unwrap();
    assert_eq!(mods_daemon.matches("Command::new").count(), 1);
    assert!(mods_daemon.contains("fn spawn_and_wait"));
    // And in serve.rs, the one Command is the daemon's.
    let serve = std::fs::read_to_string(src.join("serve.rs")).unwrap();
    assert_eq!(serve.matches("Command::new").count(), 1);
    assert!(serve.contains(r#"command.args(["serve", "run"])"#));
    // *(step 6)* The TUI starts the daemon on a key press through that same
    // function, not a Command of its own (the scan above finds none in
    // `src/tui/`).
    let live = std::fs::read_to_string(src.join("tui").join("live.rs")).unwrap();
    assert!(live.contains("crate::serve::spawn_daemon(config_dir, true)"));
    // And in daemon.rs, the one `current_exe` is the path the per-run hooks
    // name (`<exe> hook <tool> <event>`), handed to the hook installer - and
    // the agent's `PONDLET_BIN`, whose folder leads its `PATH`.
    let daemon = std::fs::read_to_string(src.join("daemon.rs")).unwrap();
    assert_eq!(daemon.matches("current_exe").count(), 1);
    assert!(daemon.contains("&crate::hooks::Context::new("));
    assert!(daemon.contains("std::env::current_exe().unwrap_or_else(|_| PathBuf::from(APP))"));
    // And in conductor.rs, the one Command is the brain's, started by
    // `think` (one decision), never from a request handler.
    let conductor = std::fs::read_to_string(src.join("daemon").join("conductor.rs")).unwrap();
    assert_eq!(conductor.matches("Command::new").count(), 1);
    assert!(conductor.contains("std::process::Command::new(program)"));
    assert!(conductor.contains(r#"spawn("brain", move || daemon.think(job))"#));
    // *(step 7)* And open.rs is the browser opener, which only `pondlet
    // page` (the CLI) calls: one Command per platform.
    let open = std::fs::read_to_string(src.join("page").join("open.rs")).unwrap();
    assert_eq!(open.matches("Command::new").count(), 3);
    let calls: Vec<_> = std::fs::read_dir(&src)
        .unwrap()
        .flatten()
        .chain(std::fs::read_dir(src.join("daemon")).unwrap().flatten())
        .filter(|entry| {
            std::fs::read_to_string(entry.path()).is_ok_and(|text| text.contains("open::open("))
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(calls.is_empty(), "the browser opened from {calls:?}");
    let page_cli = std::fs::read_to_string(src.join("page").join("cli.rs")).unwrap();
    assert!(page_cli.contains("super::open::open(&ctx.config_dir, &sign_in)"));
}

#[test]
fn version_and_help_read_no_file_and_start_nothing() {
    let env = Env::new();
    let missing = env.root.as_path().join("not-there");
    for args in [
        &["--version"][..],
        &["--help"],
        &["ls", "--help"],
        &["serve", "start", "--help"],
    ] {
        let mut command = env.command(args);
        command.env("PONDLET_CONFIG_DIR", &missing);
        let ran = support::run_command(command);
        assert_eq!(ran.code, 0, "{args:?}: {ran:#?}");
    }
    assert!(!missing.exists(), "the config directory was touched");
}

#[test]
fn errors_are_code_message_hint_next_in_text_and_json() {
    let env = Env::new();
    let ran = env.run(&["check", "nope.toml"]);
    assert_eq!(ran.code, 1);
    let text = &ran.stderr;
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("no {needle:?} in {text}"))
    };
    assert!(at("error[not-found]:") < at("hint:"));
    assert!(at("hint:") < at("next:"));
    assert!(at("next:") < at("pondlet init"));
    assert!(
        !text.contains('\x1b'),
        "coloured although not a terminal: {text:?}"
    );

    let ran = env.run(&["check", "nope.toml", "--json"]);
    assert_eq!(ran.code, 1);
    let json = ran.json();
    assert_eq!(json["error"]["code"], "not-found");
    assert!(json["error"]["hint"].is_string());
    assert_eq!(json["error"]["next"][0], "pondlet init");
    let raw = &ran.stdout;
    let order: Vec<usize> = ["\"code\"", "\"message\"", "\"hint\"", "\"next\""]
        .iter()
        .map(|key| raw.find(key).unwrap())
        .collect();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{raw}");
}

/// *(step 12)* A table printed into a pipe (as a mod's panel command prints
/// it) fits `COLUMNS`: what the daemon sets to the panel's width.
#[test]
fn a_table_in_a_pipe_fits_columns() {
    let env = Env::new();
    // The table's rows (the fixed sentences under it are what they are).
    // That every line of `ls`, `status`, `reports` and `run status` fits,
    // with a run waiting on you, needs stub agents: tests/topology.rs,
    // `every_line_fits_columns`.
    let widest = |ran: &support::Ran| {
        ran.stdout
            .lines()
            .filter(|line| line.contains(" built-in ") || line.contains(" Dashboard - "))
            .map(UnicodeWidthStr::width)
            .max()
            .unwrap_or(0)
    };
    let narrow = env.run_with(&["layout", "list"], &[("COLUMNS", "60")]);
    let wide = env.run_with(&["layout", "list"], &[("COLUMNS", "150")]);
    assert_eq!((narrow.code, wide.code), (0, 0), "{narrow:#?} {wide:#?}");
    assert!((40..=60).contains(&widest(&narrow)), "{}", narrow.stdout);
    assert!(
        widest(&wide) > 80,
        "COLUMNS=150 was not used:\n{}",
        wide.stdout
    );
    assert!(widest(&wide) <= 150, "{}", wide.stdout);
}

#[test]
fn no_color_and_the_flag_both_turn_colour_off() {
    let env = Env::new();
    let forced = env.run_with(&["check", "nope.toml"], &[("CLICOLOR_FORCE", "1")]);
    assert!(
        forced.stderr.contains("\x1b["),
        "forcing colour did nothing: {forced:#?}"
    );
    let no_color = env.run_with(
        &["check", "nope.toml"],
        &[("CLICOLOR_FORCE", "1"), ("NO_COLOR", "1")],
    );
    assert!(!no_color.stderr.contains('\x1b'), "{no_color:#?}");
    let flag = env.run_with(
        &["check", "nope.toml", "--no-color"],
        &[("CLICOLOR_FORCE", "1")],
    );
    assert!(!flag.stderr.contains('\x1b'), "{flag:#?}");
}

#[test]
fn init_never_overwrites_and_check_lists_every_finding() {
    let env = Env::new();
    let first = env.run(&["init", "--name", "ünïcode team"]);
    assert_eq!(first.code, 0, "{first:#?}");
    let before = std::fs::read_to_string(env.ws.join("pondlet.toml")).unwrap();
    let second = env.run(&["init"]);
    assert_eq!(second.code, 1);
    assert!(second.stderr.contains("error[exists]"), "{second:#?}");
    assert_eq!(
        std::fs::read_to_string(env.ws.join("pondlet.toml")).unwrap(),
        before
    );

    env.write_team("[[agent]]\nname = \"Bad Name\"\nrun = [\"x\"]\n\n[[agent]]\nname = \"b\"\nparent = \"ghost\"\nrun = [\"x\"]\nbogus = 1\n");
    let ran = env.run(&["check", "--json"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    let json = ran.json();
    assert_eq!(json["valid"], false);
    assert!(json["errors"].as_array().unwrap().len() >= 3, "{json:#}");
    let text = env.run(&["check"]);
    assert_eq!(text.code, 1);
    assert!(text.stdout.contains("field 'parent'"), "{text:#?}");
    assert!(text.stderr.contains("error[team-invalid]"), "{text:#?}");
}

#[test]
fn report_from_the_user_says_what_to_do_instead() {
    // Needs no daemon to be running beforehand: the command starts one on
    // demand, then explains; the daemon is stopped afterwards.
    let env = Env::new();
    let ran = env.run(&["report", "hello"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(ran.stderr.contains("error[invalid]"), "{ran:#?}");
    assert!(ran.stderr.contains("next:"), "{ran:#?}");
    env.stop_daemon();
}
