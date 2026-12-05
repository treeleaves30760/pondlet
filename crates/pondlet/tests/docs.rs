//! The user documentation (`docs/*.md` and `README.md`) is held to the code.
//!
//! 1. Every command and flag `--help` knows has a section in `docs/cli.md`,
//!    and `docs/cli.md` names no command or flag that does not exist.
//! 2. Every fenced block marked as a team file (```` ```toml team ````) passes
//!    the core's validation and the launchers' checks with no finding (one
//!    marked `team-invalid` must fail); every block marked as a layout
//!    (```` ```json layout ````) validates; every block marked as a mod
//!    manifest (```` ```toml mod ````) parses. Every `$ pondlet …` line in a
//!    ```` ```console ```` block parses as the real CLI parses it.
//! 3. Every key the team file, the layout format and the mod manifest accept
//!    is in its reference table (a table after `<!-- keys: NAME -->`), and
//!    no key there is unknown to the code. The code's lists are read from the
//!    code itself: its own "unknown key" findings name every key it accepts.
//! 4. Every relative link between the pages resolves, anchors included.
//!
//! *(step 10)* The READMEs beside the official templates and examples
//! (`layouts/README.md`, `examples/**/README.md`) are held the same way:
//! LF, their links resolve, every `pondlet …` line of their `sh` blocks
//! parses, and every code span naming `pondlet <word>` names a command. The
//! docs' tables of templates, example mods and example teams name exactly
//! the ones that exist (`layout::templates()`, `examples/mods/`, and
//! `init --template`'s list, which must equal `examples/teams/`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use clap::{CommandFactory, Parser};
use pondlet::cli::Cli;

// ------------------------------------------------------------- the pages

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .replace("\r\n", "\n")
}

/// The user documentation: `docs/*.md` (the design folder is not user
/// documentation) and the README.
fn pages() -> Vec<PathBuf> {
    let mut pages: Vec<PathBuf> = std::fs::read_dir(repo().join("docs"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .collect();
    pages.sort();
    pages.push(repo().join("README.md"));
    pages
}

/// The READMEs beside the official templates and examples:
/// `layouts/README.md` and every `README.md` under `examples/`.
fn readmes() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.file_name().is_some_and(|name| name == "README.md") {
                out.push(path);
            }
        }
    }
    let mut out = vec![repo().join("layouts").join("README.md")];
    walk(&repo().join("examples"), &mut out);
    out.sort();
    assert!(out.len() > 8, "only {} READMEs found", out.len());
    out
}

/// The folders under `examples/<kind>/`.
fn example_dirs(kind: &str) -> BTreeSet<String> {
    std::fs::read_dir(repo().join("examples").join(kind))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

fn page(name: &str) -> String {
    read(&repo().join("docs").join(name))
}

/// One fenced code block: its info string, its text, the line it opens on.
struct Fence {
    info: String,
    body: String,
    line: usize,
}

/// Every fenced block of a Markdown text (backtick fences, any length,
/// indented or not).
fn fences(text: &str) -> Vec<Fence> {
    let mut out = Vec::new();
    let mut open: Option<(usize, String, usize, String)> = None;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        let ticks = trimmed.chars().take_while(|c| *c == '`').count();
        match &mut open {
            None if ticks >= 3 => {
                open = Some((
                    ticks,
                    trimmed[ticks..].trim().to_owned(),
                    index + 1,
                    String::new(),
                ));
            }
            None => {}
            Some((length, _, _, _)) if ticks >= *length && trimmed[ticks..].trim().is_empty() => {
                let (_, info, line, body) = open.take().unwrap();
                out.push(Fence { info, body, line });
            }
            Some((_, _, _, body)) => {
                body.push_str(line);
                body.push('\n');
            }
        }
    }
    assert!(open.is_none(), "a fence is never closed");
    out
}

/// The text outside fenced blocks, line for line (fenced lines blank).
fn prose(text: &str) -> String {
    let mut out = String::new();
    let mut fence = 0;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let ticks = trimmed.chars().take_while(|c| *c == '`').count();
        if fence == 0 && ticks >= 3 {
            fence = ticks;
            out.push('\n');
        } else if fence > 0 {
            if ticks >= fence && trimmed[ticks..].trim().is_empty() {
                fence = 0;
            }
            out.push('\n');
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The text of every inline code span in a line.
fn code_spans(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        let after = &rest[start..];
        let ticks = after.chars().take_while(|c| *c == '`').count();
        let marker = &after[..ticks];
        let inner = &after[ticks..];
        match inner.find(marker) {
            Some(end) => {
                out.push(inner[..end].trim().to_owned());
                rest = &inner[end + ticks..];
            }
            None => break,
        }
    }
    out
}

/// The headings of a page: (level, text).
fn headings(text: &str) -> Vec<(usize, String)> {
    prose(text)
        .lines()
        .filter_map(|line| {
            let level = line.chars().take_while(|c| *c == '#').count();
            (level > 0 && line[level..].starts_with(' '))
                .then(|| (level, line[level..].trim().to_owned()))
        })
        .collect()
}

// ------------------------------------------------------------ 1. the CLI

struct CommandInfo {
    hidden: bool,
    /// Long flags (`--name`) and short ones (`-n`) of its own, not global.
    flags: BTreeSet<String>,
}

fn flag_names(arg: &clap::Arg) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(long) = arg.get_long() {
        names.push(format!("--{long}"));
    }
    if let Some(short) = arg.get_short() {
        names.push(format!("-{short}"));
    }
    names
}

/// Every command (`pondlet`, `pondlet run status`, …) and the global flags.
fn cli_tree() -> (BTreeMap<String, CommandInfo>, BTreeSet<String>) {
    let mut root = Cli::command();
    root.build();
    let global: BTreeSet<String> = root
        .get_arguments()
        .filter(|arg| arg.is_global_set())
        .flat_map(flag_names)
        .collect();
    let mut out = BTreeMap::new();
    fn walk(
        command: &clap::Command,
        path: &str,
        hidden: bool,
        global: &BTreeSet<String>,
        out: &mut BTreeMap<String, CommandInfo>,
    ) {
        let flags = command
            .get_arguments()
            .filter(|arg| !arg.is_positional())
            .filter(|arg| !["help", "version"].contains(&arg.get_id().as_str()))
            .flat_map(flag_names)
            .filter(|name| !global.contains(name))
            .collect();
        out.insert(path.to_owned(), CommandInfo { hidden, flags });
        for sub in command
            .get_subcommands()
            .filter(|sub| sub.get_name() != "help")
        {
            walk(
                sub,
                &format!("{path} {}", sub.get_name()),
                hidden || sub.is_hide_set(),
                global,
                out,
            );
        }
    }
    walk(&root, "pondlet", false, &global, &mut out);
    (out, global)
}

/// `cli.md`'s sections: a heading whose text is one code span starting
/// with `pondlet`, and the flags in the first column of the section's
/// tables. Also the flags of the "Global flags" section.
fn cli_sections(text: &str) -> (BTreeMap<String, BTreeSet<String>>, Option<BTreeSet<String>>) {
    let mut sections: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut global = None;
    let mut current: Option<String> = None;
    let mut in_global = false;
    for line in prose(text).lines() {
        let level = line.chars().take_while(|c| *c == '#').count();
        if level > 0 && line[level..].starts_with(' ') {
            let title = line[level..].trim();
            in_global = title == "Global flags";
            if in_global {
                global = Some(BTreeSet::new());
            }
            current = match code_spans(title).as_slice() {
                [only] if only.starts_with("pondlet") && title.starts_with('`') => {
                    assert!(
                        !sections.contains_key(only),
                        "cli.md has two sections for `{only}`"
                    );
                    sections.insert(only.clone(), BTreeSet::new());
                    Some(only.clone())
                }
                _ => None,
            };
            continue;
        }
        if !line.trim_start().starts_with('|') {
            continue;
        }
        let first = line
            .trim()
            .trim_start_matches('|')
            .split('|')
            .next()
            .unwrap_or("");
        for span in code_spans(first) {
            // `-n`, `--lines`, or `-n, --lines` / `--lines N` as one span.
            for word in span.split([',', ' ']) {
                if word.starts_with('-') && word.len() > 1 && !word.starts_with("---") {
                    if in_global {
                        global.as_mut().unwrap().insert(word.to_owned());
                    } else if let Some(command) = &current {
                        sections.get_mut(command).unwrap().insert(word.to_owned());
                    }
                }
            }
        }
    }
    (sections, global)
}

#[test]
fn cli_md_documents_every_command_and_flag_and_nothing_else() {
    let (tree, global) = cli_tree();
    let text = page("cli.md");
    let (sections, documented_global) = cli_sections(&text);
    let mut problems = Vec::new();

    let documented_global =
        documented_global.expect("cli.md needs a `## Global flags` section with a table");
    for flag in &global {
        if !documented_global.contains(flag) {
            problems.push(format!(
                "the global flag {flag} is not in cli.md's Global flags"
            ));
        }
    }
    for flag in &documented_global {
        // clap's own help and version flags are on every command.
        let builtin = ["-h", "--help", "-V", "--version"].contains(&flag.as_str());
        if !global.contains(flag) && !builtin {
            problems.push(format!(
                "cli.md's Global flags names {flag}, which is not global"
            ));
        }
    }
    for (path, info) in &tree {
        if info.hidden || path == "pondlet" {
            continue;
        }
        let Some(flags) = sections.get(path) else {
            problems.push(format!("`{path}` has no section in cli.md"));
            continue;
        };
        for flag in &info.flags {
            if !flags.contains(flag) {
                problems.push(format!("`{path}`'s flag {flag} is not in its section"));
            }
        }
    }
    for (path, flags) in &sections {
        let Some(info) = tree.get(path) else {
            problems.push(format!(
                "cli.md has a section for `{path}`, which is no command"
            ));
            continue;
        };
        for flag in flags {
            if !info.flags.contains(flag) && !global.contains(flag) {
                problems.push(format!("cli.md says `{path}` takes {flag}; it does not"));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// A command line split as a POSIX shell would, up to the first `|`, `;`,
/// `&&`, `<` or `>` outside quotes.
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut has_word = false;
    let mut chars = line.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => {
                if let Some(next) = chars.next() {
                    if !matches!(next, '"' | '\\' | '$' | '`') {
                        word.push('\\');
                    }
                    word.push(next);
                }
            }
            Some(_) => word.push(c),
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    has_word = true;
                }
                ' ' | '\t' => {
                    if has_word {
                        words.push(std::mem::take(&mut word));
                        has_word = false;
                    }
                }
                '|' | ';' | '<' | '>' => break,
                '&' if chars.peek() == Some(&'&') => break,
                '#' if !has_word => break,
                '\\' => {
                    if let Some(next) = chars.next() {
                        word.push(next);
                        has_word = true;
                    }
                }
                _ => {
                    word.push(c);
                    has_word = true;
                }
            },
        }
    }
    if has_word {
        words.push(word);
    }
    words
}

#[test]
fn every_pondlet_line_shown_parses() {
    let mut problems = Vec::new();
    let mut count = 0;
    // The docs' `console` blocks (`$ pondlet …`), and the `sh` blocks of the
    // READMEs beside the templates and examples (`pondlet …`, as typed).
    for path in pages().into_iter().chain(readmes()) {
        let text = read(&path);
        for fence in fences(&text) {
            let prompt = match fence.info.as_str() {
                "console" => "$ ",
                "sh" => "",
                _ => continue,
            };
            for (offset, line) in fence.body.lines().enumerate() {
                let Some(command) = line.strip_prefix(prompt) else {
                    continue;
                };
                let words = shell_words(command);
                if words.first().map(String::as_str) != Some("pondlet") {
                    continue;
                }
                count += 1;
                let parsed = match Cli::try_parse_from(&words) {
                    Ok(cli) => cli.lift_trailing_flags().map(|_| ()),
                    // `--version` and `--help` are answered, not errors.
                    Err(error)
                        if matches!(
                            error.kind(),
                            clap::error::ErrorKind::DisplayVersion
                                | clap::error::ErrorKind::DisplayHelp
                        ) =>
                    {
                        Ok(())
                    }
                    Err(error) => Err(error.to_string()),
                };
                if let Err(error) = parsed {
                    problems.push(format!(
                        "{}:{}: `{command}` does not parse: {}",
                        path.display(),
                        fence.line + 1 + offset,
                        error.lines().next().unwrap_or_default()
                    ));
                }
            }
        }
    }
    assert!(count > 50, "only {count} command lines found");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

// ------------------------------------------------------- 2. the examples

fn check_team(text: &str) -> Result<usize, String> {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join(pondlet_core::team_file_name());
    match pondlet_core::Team::parse(text, &file, temp.path()) {
        Ok(loaded) => {
            let mut findings: Vec<String> =
                loaded.warnings.iter().map(ToString::to_string).collect();
            findings.extend(
                pondlet::launchers::check_team(&loaded.team)
                    .iter()
                    .map(ToString::to_string),
            );
            if findings.is_empty() {
                Ok(loaded.team.agents.len())
            } else {
                Err(findings.join("\n"))
            }
        }
        Err(errors) => Err(errors.to_string()),
    }
}

#[test]
fn every_marked_example_is_valid() {
    let mut problems = Vec::new();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for path in pages() {
        let text = read(&path);
        for fence in fences(&text) {
            let at = format!("{}:{}", path.display(), fence.line);
            match fence.info.as_str() {
                "toml team" => {
                    *counts.entry("team").or_default() += 1;
                    if let Err(findings) = check_team(&fence.body) {
                        problems.push(format!("{at}: the team file has findings:\n{findings}"));
                    }
                }
                "toml team-invalid" => {
                    *counts.entry("team-invalid").or_default() += 1;
                    if check_team(&fence.body).is_ok() {
                        problems.push(format!("{at}: marked invalid, but it passes"));
                    }
                }
                "json layout" => {
                    *counts.entry("layout").or_default() += 1;
                    if let Err(error) = pondlet::layout::parse(&fence.body) {
                        problems.push(format!("{at}: the layout does not validate: {error}"));
                    }
                }
                "toml mod" => {
                    *counts.entry("mod").or_default() += 1;
                    if let Err(errors) =
                        pondlet_core::mods::parse(&fence.body, Path::new("pondlet-mod.toml"))
                    {
                        problems.push(format!("{at}: the manifest does not parse:\n{errors}"));
                    }
                }
                info if info.starts_with("toml team") || info.starts_with("json layout") => {
                    problems.push(format!("{at}: unknown marker '{info}'"));
                }
                _ => {}
            }
        }
    }
    for kind in ["team", "team-invalid", "layout", "mod"] {
        assert!(
            counts.get(kind).copied().unwrap_or(0) > 0,
            "no `{kind}` example was found: {counts:?}"
        );
    }
    assert!(problems.is_empty(), "{}", problems.join("\n\n"));
}

// ----------------------------------------------------------- 3. the keys

/// The list after `marker` in a message such as "unknown key; expected one
/// of: a, b, c".
fn listed(message: &str, marker: &str) -> BTreeSet<String> {
    let at = message
        .find(marker)
        .unwrap_or_else(|| panic!("'{marker}' is not in: {message}"));
    message[at + marker.len()..]
        .split(',')
        .map(|key| key.trim().trim_end_matches('.').to_owned())
        .filter(|key| !key.is_empty())
        .collect()
}

/// The keys a team file accepts at `field_prefix`, read from the finding the
/// core gives for an unknown key there.
fn team_keys(text: &str, field: &str) -> BTreeSet<String> {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join(pondlet_core::team_file_name());
    let errors = match pondlet_core::Team::parse(text, &file, temp.path()) {
        Ok(_) => panic!("an unknown key was accepted:\n{text}"),
        Err(errors) => errors.errors,
    };
    let finding = errors
        .iter()
        .find(|finding| finding.field.as_deref() == Some(field))
        .unwrap_or_else(|| panic!("no finding for {field}: {errors:?}"));
    listed(&finding.message, "expected one of: ")
}

fn layout_keys(text: &str) -> BTreeSet<String> {
    let error = pondlet::layout::parse(text).expect_err("an unknown key was accepted");
    listed(&error.message, "the keys here are ")
}

fn mod_keys(text: &str, key: &str) -> BTreeSet<String> {
    let errors = pondlet_core::mods::parse(text, Path::new("pondlet-mod.toml"))
        .expect_err("an unknown key was accepted");
    let error = errors
        .0
        .iter()
        .find(|error| error.key == key)
        .unwrap_or_else(|| panic!("no error for {key}: {errors}"));
    listed(&error.message, "the keys here are ")
}

/// What the code accepts, per reference table.
fn code_keys() -> BTreeMap<&'static str, BTreeSet<String>> {
    let agent = "[[agent]]\nname = \"a\"\nrun = [\"x\"]\n";
    let mut keys = BTreeMap::new();
    keys.insert("team", team_keys("zzz = 1\n", "zzz"));
    keys.insert(
        "workspace",
        team_keys("[workspace]\nzzz = 1\n", "workspace.zzz"),
    );
    keys.insert("agent", team_keys(&format!("{agent}zzz = 1\n"), "zzz"));
    keys.insert(
        "conductor",
        team_keys(
            "[workspace]\nroot = \"c\"\n[[agent]]\nname = \"c\"\nconductor = { zzz = 1 }\n",
            "conductor.zzz",
        ),
    );
    keys.insert(
        "mcp",
        team_keys(
            &format!("{agent}[[agent.mcp]]\nname = \"m\"\ntransport = \"stdio\"\ncommand = \"x\"\nzzz = 1\n"),
            "mcp[0].zzz",
        ),
    );
    keys.insert(
        "channel",
        team_keys("[[channel]]\nname = \"c\"\nzzz = 1\n", "zzz"),
    );
    keys.insert(
        "wire",
        team_keys(
            &format!("{agent}[[agent]]\nname = \"b\"\nrun = [\"x\"]\n[[wire]]\nfrom = \"a\"\nto = \"b\"\nzzz = 1\n"),
            "zzz",
        ),
    );
    keys.insert(
        "workflow",
        team_keys(
            "[[channel]]\nname = \"c\"\n[[workflow]]\nname = \"w\"\nenter = \"#c\"\nfinish = \"#c\"\nzzz = 1\n",
            "zzz",
        ),
    );
    // The alc launcher's `launch` table, checked outside the core.
    let temp = tempfile::tempdir().unwrap();
    let loaded = pondlet_core::Team::parse(
        "[[agent]]\nname = \"a\"\nlauncher = \"alc\"\nlaunch = { agent = \"claude\", zzz = \"x\" }\n",
        &temp.path().join(pondlet_core::team_file_name()),
        temp.path(),
    )
    .unwrap();
    let findings = pondlet::launchers::check_team(&loaded.team);
    let finding = findings
        .iter()
        .find(|finding| finding.field.as_deref() == Some("launch.zzz"))
        .expect("the alc launcher accepted an unknown key");
    keys.insert("launch-alc", listed(&finding.message, "it takes "));

    let pane = r#"{"type":"pane","panels":[{"panel":"tree"}]}"#;
    let layout = |root: &str, tab_extra: &str, top_extra: &str| {
        format!(
            r#"{{"id":"x","name":"x",{top_extra}"tabs":[{{"id":"t","title":"t",{tab_extra}"root":{root}}}]}}"#
        )
    };
    keys.insert("layout", layout_keys(&layout(pane, "", r#""zzz":1,"#)));
    keys.insert("tab", layout_keys(&layout(pane, r#""zzz":1,"#, "")));
    keys.insert(
        "split",
        layout_keys(&layout(
            &format!(r#"{{"type":"split","dir":"row","children":[{pane}],"zzz":1}}"#),
            "",
            "",
        )),
    );
    keys.insert(
        "pane",
        layout_keys(&layout(
            r#"{"type":"pane","panels":[{"panel":"tree"}],"zzz":1}"#,
            "",
            "",
        )),
    );
    keys.insert(
        "panel-ref",
        layout_keys(&layout(
            r#"{"type":"pane","panels":[{"panel":"tree","zzz":1}]}"#,
            "",
            "",
        )),
    );
    let mut panels: BTreeSet<String> = pondlet::layout::PANELS
        .iter()
        .map(|p| (*p).to_owned())
        .collect();
    panels.insert("<mod>/<panel>".to_owned());
    keys.insert("panels", panels);

    let manifest = "id = \"mm\"\nname = \"m\"\nversion = \"1.0.0\"\n";
    keys.insert("manifest", mod_keys(&format!("{manifest}zzz = 1\n"), "zzz"));
    keys.insert(
        "action",
        mod_keys(
            &format!(
                "{manifest}[[actions]]\nid = \"a\"\ntitle = \"a\"\ncommand = [\"x\"]\nzzz = 1\n"
            ),
            "actions[0].zzz",
        ),
    );
    keys.insert(
        "event",
        mod_keys(
            &format!("{manifest}[[events]]\non = \"run.started\"\ncommand = [\"x\"]\nzzz = 1\n"),
            "events[0].zzz",
        ),
    );
    keys.insert(
        "mod-panel",
        mod_keys(
            &format!(
                "{manifest}[[panels]]\nid = \"p\"\ntitle = \"p\"\ncommand = [\"x\"]\nzzz = 1\n"
            ),
            "panels[0].zzz",
        ),
    );
    keys.insert(
        "command",
        mod_keys(
            &format!("{manifest}[[actions]]\nid = \"a\"\ntitle = \"a\"\ncommand = {{ windows = [\"x\"], unix = [\"x\"], zzz = [\"x\"] }}\n"),
            "actions[0].command.zzz",
        ),
    );
    use pondlet_core::mods::{Context, EventKind, Permission, Render};
    keys.insert(
        "permissions",
        Permission::ALL
            .iter()
            .map(|p| p.as_str().to_owned())
            .collect(),
    );
    keys.insert(
        "events",
        EventKind::ALL
            .iter()
            .map(|e| e.as_str().to_owned())
            .collect(),
    );
    keys.insert(
        "contexts",
        Context::ALL.iter().map(|c| c.as_str().to_owned()).collect(),
    );
    keys.insert(
        "render",
        Render::ALL.iter().map(|r| r.as_str().to_owned()).collect(),
    );
    keys.insert(
        "hook-tools",
        pondlet::hooks::known_tools()
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    keys.insert(
        "skill-tools",
        pondlet::skill::TOOLS
            .iter()
            .map(|tool| tool.tool.to_owned())
            .collect(),
    );
    // The official templates and examples: every one the code (or the
    // repository) has is in its table, and the table names no other.
    keys.insert(
        "templates",
        pondlet::layout::templates()
            .into_iter()
            .map(|layout| layout.id)
            .collect(),
    );
    keys.insert("example-mods", example_dirs("mods"));
    let teams: BTreeSet<String> = pondlet::app::TEAM_TEMPLATES
        .iter()
        .map(|(name, _, _)| (*name).to_owned())
        .collect();
    assert_eq!(
        teams,
        example_dirs("teams"),
        "`init --template` and examples/teams/ name the same teams"
    );
    keys.insert("example-teams", teams);
    keys
}

/// Every `<!-- keys: NAME -->` table of every page: NAME → the first code
/// span of each row's first cell.
fn documented_keys() -> BTreeMap<String, (PathBuf, BTreeSet<String>)> {
    let mut out = BTreeMap::new();
    for path in pages() {
        let text = prose(&read(&path));
        let lines: Vec<&str> = text.lines().collect();
        for (index, line) in lines.iter().enumerate() {
            let Some(name) = line
                .trim()
                .strip_prefix("<!-- keys: ")
                .and_then(|rest| rest.strip_suffix(" -->"))
            else {
                continue;
            };
            let mut keys = BTreeSet::new();
            let rows = lines[index + 1..]
                .iter()
                .skip_while(|line| line.trim().is_empty())
                .take_while(|line| line.trim_start().starts_with('|'))
                .skip(2); // the header and the separator
            for row in rows {
                let first = row
                    .trim()
                    .trim_start_matches('|')
                    .split('|')
                    .next()
                    .unwrap_or("");
                if let Some(key) = code_spans(first).into_iter().next() {
                    keys.insert(key);
                }
            }
            assert!(
                !keys.is_empty(),
                "{}: the table after keys: {name} is empty",
                path.display()
            );
            assert!(
                out.insert(name.to_owned(), (path.clone(), keys)).is_none(),
                "two tables are marked keys: {name}"
            );
        }
    }
    out
}

#[test]
fn every_key_the_code_accepts_is_documented_and_no_other() {
    let code = code_keys();
    let documented = documented_keys();
    let mut problems = Vec::new();
    for (name, accepted) in &code {
        let Some((path, written)) = documented.get(*name) else {
            problems.push(format!("no table is marked <!-- keys: {name} -->"));
            continue;
        };
        for key in accepted.difference(written) {
            problems.push(format!(
                "{}: keys: {name}: `{key}` is accepted by the code but not documented",
                path.display()
            ));
        }
        for key in written.difference(accepted) {
            problems.push(format!(
                "{}: keys: {name}: `{key}` is documented but the code does not accept it",
                path.display()
            ));
        }
    }
    for name in documented.keys() {
        if !code.contains_key(name.as_str()) {
            problems.push(format!("<!-- keys: {name} --> is checked against nothing"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

// ---------------------------------------------------------- 4. the links

/// GitHub's anchor for a heading: lower case, punctuation but `-` and `_`
/// dropped, spaces made `-`.
fn slug(heading: &str) -> String {
    heading
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

fn anchors(text: &str) -> BTreeSet<String> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut out = BTreeSet::new();
    for (_, heading) in headings(text) {
        let base = slug(&heading);
        let count = seen.entry(base.clone()).or_default();
        out.insert(if *count == 0 {
            base
        } else {
            format!("{base}-{count}")
        });
        *count += 1;
    }
    out
}

/// Every `](target)` outside code.
fn links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in prose(text).lines() {
        // Drop inline code first: a span may hold `](`.
        let mut plain = String::new();
        let mut in_code = false;
        for c in line.chars() {
            if c == '`' {
                in_code = !in_code;
            } else if !in_code {
                plain.push(c);
            }
        }
        let mut rest = plain.as_str();
        while let Some(at) = rest.find("](") {
            let after = &rest[at + 2..];
            let Some(end) = after.find(')') else { break };
            out.push(after[..end].trim().to_owned());
            rest = &after[end..];
        }
    }
    out
}

#[test]
fn every_relative_link_resolves() {
    let mut problems = Vec::new();
    let mut count = 0;
    for path in pages().into_iter().chain(readmes()) {
        let text = read(&path);
        for target in links(&text) {
            if target.contains("://") || target.starts_with("mailto:") {
                continue;
            }
            count += 1;
            let (file, anchor) = match target.split_once('#') {
                Some((file, anchor)) => (file, Some(anchor)),
                None => (target.as_str(), None),
            };
            let resolved = if file.is_empty() {
                path.clone()
            } else {
                path.parent().unwrap().join(file)
            };
            if !resolved.exists() {
                problems.push(format!("{}: ({target}) does not exist", path.display()));
                continue;
            }
            if let Some(anchor) = anchor
                && resolved.extension().is_some_and(|ext| ext == "md")
                && !anchors(&read(&resolved)).contains(anchor)
            {
                problems.push(format!(
                    "{}: ({target}): there is no heading #{anchor}",
                    path.display()
                ));
            }
        }
    }
    assert!(count > 30, "only {count} relative links found");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The pages are LF, end in a newline, and say nothing about a command
/// pondlet does not have in their own words: every `pondlet <word>` in a code
/// span names a command.
#[test]
fn the_pages_are_lf_and_name_real_commands() {
    let (tree, _) = cli_tree();
    let first_words: BTreeSet<String> = tree
        .keys()
        .filter_map(|path| path.split(' ').nth(1).map(str::to_owned))
        .collect();
    let mut problems = Vec::new();
    for path in pages().into_iter().chain(readmes()) {
        let raw = std::fs::read_to_string(&path).unwrap();
        if raw.contains('\r') {
            problems.push(format!("{}: has CR line endings", path.display()));
        }
        if !raw.ends_with('\n') {
            problems.push(format!("{}: does not end in a newline", path.display()));
        }
        for line in prose(&raw).lines() {
            for span in code_spans(line) {
                let mut words = span.split_whitespace();
                if words.next() != Some("pondlet") {
                    continue;
                }
                let Some(word) = words.next() else { continue };
                if word.starts_with('-') || word.starts_with('<') || word.starts_with('…') {
                    continue;
                }
                if !first_words.contains(word) {
                    problems.push(format!(
                        "{}: `{span}` names no pondlet command",
                        path.display()
                    ));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// *(security review, 2026-12-05)* `mod context --run` hands each value to
/// its program as one argument, which is safe only if that program does not
/// parse its arguments as a command line again. No page, README or example
/// mod shows it handing values to a shell (`cmd /c`, `sh -c`, a `.cmd`
/// file): a mod copying the pattern with `{agent.message}` would run an
/// agent's `hi&calc`.
#[test]
fn no_example_hands_a_context_value_to_a_shell() {
    let mut files = pages();
    files.extend(readmes());
    fn scripts(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                scripts(&path, out);
            } else if path
                .extension()
                .is_some_and(|ext| ext == "cmd" || ext == "sh" || ext == "toml")
            {
                out.push(path);
            }
        }
    }
    scripts(&repo().join("examples").join("mods"), &mut files);
    let shells = [
        "cmd",
        "cmd.exe",
        "sh",
        "bash",
        "zsh",
        "powershell",
        "pwsh",
        "/bin/sh",
    ];
    let mut checked = 0;
    let mut check = |name: &str, text: &str| {
        for (at, line) in text.lines().enumerate() {
            let Some((_, after)) = line.split_once("mod context --run --") else {
                continue;
            };
            checked += 1;
            let program = after
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .trim_matches(['"', '\'', '`']);
            let lower = program.to_ascii_lowercase();
            assert!(
                !shells.contains(&lower.as_str())
                    && !lower.ends_with(".cmd")
                    && !lower.ends_with(".bat"),
                "{name}:{}: `mod context --run` hands values to a shell: {line}",
                at + 1
            );
        }
    };
    for file in &files {
        check(&file.display().to_string(), &read(file));
    }
    assert!(checked >= 8, "only {checked} uses of --run found");
}
