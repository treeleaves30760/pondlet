//! `graduate --to kt` (design section 8).
//!
//! - Golden files: each case under `tests/golden/graduate/<case>/` has an
//!   `input/` (a team file and its role files; the design example's team
//!   file is read from the design document itself) and the `expected/`
//!   package. Run with `UPDATE_GOLDEN=1` to rewrite `expected/` after a
//!   deliberate change, then read the diff.
//! - The schema each emitted YAML must fit, written from KohakuTerrarium's
//!   loader; every rule cites the file and symbol it came from, at
//!   KohakuTerrarium `80dccd37` (also true of the installed 2.2.0).
//! - Every `base_config` and `system_prompt_file` resolves inside the
//!   package.
//! - `GRADUATION.md` and the printed notes are one list.
//! - The command: what it writes, and what it refuses.
//!
//! This lives in the binary crate because the design's example names a
//! launcher the core may not name.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use pondlet_core::Team;
use pondlet_core::graduate::yaml::{self, Yaml};
use pondlet_core::graduate::{
    self, Contents, Graduation, Options, Sources, notes_in_markdown, to_kt,
};
use support::Env;

const CASES: [&str; 4] = ["design-example", "flat", "conductor", "every-loss"];

fn golden_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/graduate")
}

/// The first ```toml block after the "### 5.4" heading of the design.
fn design_example() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/design/2026-12-04-pondlet-design.md");
    let design = std::fs::read_to_string(&path).unwrap();
    let section = &design[design.find("### 5.4").expect("no section 5.4")..];
    let start = section.find("```toml").unwrap() + "```toml".len();
    let end = section[start..].find("```").unwrap() + start;
    section[start..end]
        .trim_start_matches(['\r', '\n'])
        .replace("\r\n", "\n")
}

fn team_text(case: &str) -> String {
    if case == "design-example" {
        design_example()
    } else {
        std::fs::read_to_string(golden_root().join(case).join("input/pondlet.toml"))
            .unwrap()
            .replace("\r\n", "\n")
    }
}

fn graduate_case(case: &str) -> (Team, Graduation) {
    let input = golden_root().join(case).join("input");
    let text = team_text(case);
    let team = Team::parse(&text, &input.join("pondlet.toml"), &input)
        .unwrap_or_else(|errors| panic!("{case}: {errors}"))
        .team;
    let sources = Sources {
        team_file: Some(text),
        roles: graduate::read_roles(&team),
        shipped: Vec::new(),
        mods: Vec::new(),
    };
    let graduation = to_kt(&team, &sources, &Options::default());
    (team, graduation)
}

/// Every file under `dir`, `/`-separated and relative, with its text
/// (line endings normalised, in case a checkout converted them).
fn read_tree(dir: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let relative = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let text = std::fs::read_to_string(&path)
                    .unwrap()
                    .replace("\r\n", "\n");
                found.insert(relative, text);
            }
        }
    }
    found
}

/// A line diff (longest common subsequence), `-` expected, `+` actual,
/// with two lines of context; at most 60 lines.
fn diff(expected: &str, actual: &str) -> String {
    let a: Vec<&str> = expected.lines().collect();
    let b: Vec<&str> = actual.lines().collect();
    let mut table = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i][j] = if a[i] == b[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let mut lines: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            lines.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || table[i][j + 1] > table[i + 1][j]) {
            lines.push(('+', b[j]));
            j += 1;
        } else {
            lines.push(('-', a[i]));
            i += 1;
        }
    }
    let changed: Vec<usize> = (0..lines.len()).filter(|&k| lines[k].0 != ' ').collect();
    let mut out = String::new();
    let mut shown = 0;
    for (k, (mark, line)) in lines.iter().enumerate() {
        if changed.iter().any(|&c| c.abs_diff(k) <= 2) {
            out.push_str(&format!("{mark} {line}\n"));
            shown += 1;
            if shown >= 60 {
                out.push_str("…\n");
                break;
            }
        }
    }
    out
}

fn actual_tree(graduation: &Graduation) -> BTreeMap<String, String> {
    graduation
        .files
        .iter()
        .map(|file| {
            (
                file.path.clone(),
                String::from_utf8(file.bytes()).expect("every golden file is text"),
            )
        })
        .collect()
}

#[test]
fn golden_packages() {
    let update = std::env::var("UPDATE_GOLDEN").is_ok_and(|value| value == "1");
    let mut failures = String::new();
    for case in CASES {
        let (_, graduation) = graduate_case(case);
        let actual = actual_tree(&graduation);
        let expected_dir = golden_root().join(case).join("expected");
        if update {
            let _ = std::fs::remove_dir_all(&expected_dir);
            for (path, text) in &actual {
                let target = expected_dir.join(path);
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                std::fs::write(target, text).unwrap();
            }
            continue;
        }
        let expected = read_tree(&expected_dir);
        let names: BTreeSet<&String> = expected.keys().chain(actual.keys()).collect();
        for name in names {
            match (expected.get(name), actual.get(name)) {
                (Some(want), Some(got)) if want == got => {}
                (Some(want), Some(got)) => {
                    failures.push_str(&format!("\n== {case}/{name} differs:\n{}", diff(want, got)))
                }
                (Some(_), None) => {
                    failures.push_str(&format!("\n== {case}/{name}: expected, not written\n"));
                }
                (None, Some(_)) => {
                    failures.push_str(&format!("\n== {case}/{name}: written, not expected\n"));
                }
                (None, None) => unreachable!(),
            }
        }
    }
    assert!(
        failures.is_empty(),
        "the packages differ from tests/golden/graduate (UPDATE_GOLDEN=1 rewrites them):{failures}"
    );
}

#[test]
fn every_lossy_row_is_noted_in_the_every_loss_case() {
    let (_, graduation) = graduate_case("every-loss");
    let codes: BTreeSet<&str> = graduation.notes.iter().map(|note| note.code).collect();
    for code in [
        "workspace-renamed",
        "root-renamed",
        "cli-not-carried",
        "model-default",
        "privileged-dropped",
        "parent-flattened",
        "cwd-dropped",
        "root-channels",
        "role-jinja",
        "mcp-transport-renamed",
        "channel-renamed",
        "wire-every-turn",
        "wire-prompt",
        "report-wiring",
        "workflow-finish",
        "workflow-limits",
        "workflow-limits-dropped",
        "env-expanded",
        "shipped-as-files",
    ] {
        assert!(codes.contains(code), "no '{code}' note: {codes:?}");
    }
    let (_, flat) = graduate_case("flat");
    assert!(flat.notes.iter().any(|note| note.code == "report-no-root"));
    let (_, conductor) = graduate_case("conductor");
    for code in [
        "conductor",
        "conductor-brain",
        "conductor-timeout",
        "model-hint",
    ] {
        assert!(
            conductor.notes.iter().any(|note| note.code == code),
            "conductor: no '{code}'"
        );
    }
}

// --- The schema, from KohakuTerrarium's loader --------------------------

/// Keys an agent config may carry: what `core/config/load.py`
/// `_construct_agent_config` reads (top level, or under `controller:`),
/// plus `base_config` (`_resolve_inheritance`) and `no_inherit`
/// (`core/config/merge.py`). Anything else is silently ignored by the
/// loader, so emitting it would be a mistake nobody sees.
const AGENT_KEYS: &[&str] = &[
    "name",
    "version",
    "controller",
    "llm",
    "llm_profile",
    "model",
    "provider",
    "variation_selections",
    "variation",
    "auth_mode",
    "api_key_env",
    "base_url",
    "temperature",
    "max_tokens",
    "reasoning_effort",
    "service_tier",
    "extra_body",
    "retry_policy",
    "system_prompt",
    "system_prompt_file",
    "prompt_context_files",
    "include_tools_in_prompt",
    "include_hints_in_prompt",
    "max_messages",
    "ephemeral",
    "pwd_guard",
    "sanitize_orphan_tool_calls",
    "tool_format",
    "input",
    "triggers",
    "tools",
    "subagents",
    "fork_enabled",
    "output",
    "compact",
    "startup_trigger",
    "termination",
    "max_iterations",
    "default_plugins",
    "session_key",
    "mcp_servers",
    "plugins",
    "memory",
    "output_wiring",
    "skills",
    "disable_provider_tools",
    "skill_index_budget_bytes",
    "framework_hint_overrides",
    "framework_hints",
    "base_config",
    "no_inherit",
];

fn keys(value: &Yaml) -> Vec<&str> {
    match value {
        Yaml::Map(entries) => entries.iter().map(|(key, _)| key.as_str()).collect(),
        other => panic!("expected a mapping, found {other:?}"),
    }
}

fn only_keys(value: &Yaml, allowed: &[&str], what: &str) {
    for key in keys(value) {
        assert!(
            allowed.contains(&key),
            "{what}: key '{key}' is not read by the loader"
        );
    }
}

fn require(value: &Yaml, key: &str, what: &str) {
    assert!(value.get(key).is_some(), "{what}: '{key}' is required");
}

fn seq(value: &Yaml) -> &[Yaml] {
    match value {
        Yaml::Seq(items) => items,
        other => panic!("expected a sequence, found {other:?}"),
    }
}

fn str_list(value: Option<&Yaml>) -> Vec<String> {
    value
        .map(|value| {
            seq(value)
                .iter()
                .map(|item| item.as_str().expect("a string").to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// One agent config, wherever it sits (a creature's `config.yaml`, a
/// creature entry, the inline root).
fn check_agent_config(config: &Yaml, extra: &[&str], what: &str) {
    let allowed: Vec<&str> = AGENT_KEYS.iter().chain(extra).copied().collect();
    only_keys(config, &allowed, what);
    for key in [
        "name",
        "model",
        "provider",
        "system_prompt_file",
        "base_config",
    ] {
        if let Some(value) = config.get(key) {
            assert!(value.as_str().is_some(), "{what}: '{key}' must be a string");
        }
    }
    // `core/output_wiring.py` `parse_wiring_entry`: a mapping with a
    // required non-empty string `to`; the rest optional and typed.
    if let Some(wiring) = config.get("output_wiring") {
        for entry in seq(wiring) {
            only_keys(
                entry,
                &[
                    "to",
                    "with_content",
                    "prompt",
                    "prompt_format",
                    "allow_self_trigger",
                ],
                &format!("{what}: output_wiring"),
            );
            let to = entry.get("to").and_then(Yaml::as_str).unwrap_or("");
            assert!(!to.is_empty(), "{what}: output_wiring needs 'to'");
            if let Some(flag) = entry.get("with_content") {
                assert!(
                    matches!(flag, Yaml::Bool(_)),
                    "{what}: with_content is a bool"
                );
            }
        }
    }
    // `bootstrap/agent_init.py` `_init_termination` reads these five.
    if let Some(termination) = config.get("termination") {
        only_keys(
            termination,
            &[
                "max_turns",
                "max_tokens",
                "max_duration",
                "idle_timeout",
                "keywords",
            ],
            &format!("{what}: termination"),
        );
        for (key, value) in match termination {
            Yaml::Map(entries) => entries.as_slice(),
            _ => unreachable!(),
        } {
            if key != "keywords" {
                assert!(
                    matches!(value, Yaml::Int(n) if *n > 0)
                        || matches!(value, Yaml::Float(f) if *f > 0.0),
                    "{what}: termination.{key} must be a positive number"
                );
            }
        }
    }
    // `mcp/client.py` `MCPServerConfig.from_entry` and
    // `normalize_mcp_transport`: stdio needs `command`, the others `url`.
    if let Some(servers) = config.get("mcp_servers") {
        for server in seq(servers) {
            only_keys(
                server,
                &[
                    "name",
                    "transport",
                    "command",
                    "args",
                    "env",
                    "url",
                    "headers",
                    "connect_timeout",
                ],
                &format!("{what}: mcp_servers"),
            );
            require(server, "name", &format!("{what}: mcp_servers"));
            let transport = server
                .get("transport")
                .and_then(Yaml::as_str)
                .unwrap_or("stdio");
            match transport {
                "stdio" => require(server, "command", &format!("{what}: stdio server")),
                "sse" | "streamable_http" => require(server, "url", &format!("{what}: server")),
                other => {
                    panic!("{what}: transport '{other}' (KohakuTerrarium reads 'http' as SSE)")
                }
            }
        }
    }
}

fn yaml_of(graduation: &Graduation, path: &str) -> Yaml {
    let file = graduation.file(path).unwrap_or_else(|| panic!("no {path}"));
    // The text, read back: this checks what is written, not the tree.
    let text = String::from_utf8(file.bytes()).unwrap();
    assert!(matches!(file.contents, Contents::Yaml(_)), "{path} is YAML");
    yaml::parse(&text).unwrap_or_else(|error| panic!("{path}: {error}\n{text}"))
}

#[test]
fn every_emitted_yaml_fits_the_loader() {
    for case in CASES {
        let (_, graduation) = graduate_case(case);

        // `packages/manifest.py` `_load_manifest` and `packages/walk.py`
        // `_package_record`: `name` names the installed package
        // (`packages/install.py` `_install_from_local`); entries are
        // `{name, path, description}` (`_conventional_entries`).
        let manifest = yaml_of(&graduation, "kohaku.yaml");
        only_keys(
            &manifest,
            &["name", "version", "description", "creatures", "terrariums"],
            "kohaku.yaml",
        );
        require(&manifest, "name", "kohaku.yaml");
        assert_eq!(
            manifest.get("name").and_then(Yaml::as_str),
            Some(graduation.package.as_str())
        );
        for list in ["creatures", "terrariums"] {
            for entry in seq(manifest.get(list).unwrap()) {
                only_keys(entry, &["name", "path", "description"], "kohaku.yaml entry");
                require(entry, "name", "kohaku.yaml entry");
                let path = entry.get("path").and_then(Yaml::as_str).unwrap();
                let marker = if list == "creatures" {
                    "config.yaml"
                } else {
                    "terrarium.yaml"
                };
                assert!(
                    graduation.file(&format!("{path}/{marker}")).is_some(),
                    "{case}: kohaku.yaml lists {path} with no {marker}"
                );
            }
        }

        // `terrarium/config.py` `load_terrarium_config`: everything under
        // `terrarium:`; `name`, `creatures`, `channels`, `root`,
        // `max_creatures`.
        let terrarium_path = format!("terrariums/{}/terrarium.yaml", graduation.terrarium);
        let document = yaml_of(&graduation, &terrarium_path);
        only_keys(&document, &["terrarium"], &terrarium_path);
        let terrarium = document.get("terrarium").unwrap();
        only_keys(
            terrarium,
            &["name", "creatures", "channels", "root", "max_creatures"],
            "terrarium",
        );
        require(terrarium, "name", "terrarium");
        if let Some(count) = terrarium.get("max_creatures") {
            assert!(matches!(count, Yaml::Int(n) if *n > 0));
        }

        // `_parse_channels`: a mapping of name -> mapping; `description`
        // (and `type`, which the graph ignores) is read.
        let channels = terrarium.get("channels").unwrap();
        let channel_names: BTreeSet<String> =
            keys(channels).into_iter().map(str::to_owned).collect();
        if let Yaml::Map(entries) = channels {
            for (name, value) in entries {
                only_keys(value, &["description"], &format!("channel '{name}'"));
            }
        }

        // `_parse_creature`: `name` is required (ValueError); `channels`
        // holds `listen` / `can_send`; the rest is an agent config.
        let creatures = seq(terrarium.get("creatures").unwrap());
        let creature_names: BTreeSet<String> = creatures
            .iter()
            .map(|entry| entry.get("name").and_then(Yaml::as_str).unwrap().to_owned())
            .collect();
        let root = terrarium.get("root");
        for entry in creatures {
            let name = entry.get("name").and_then(Yaml::as_str).unwrap();
            let what = format!("{case}: creature entry '{name}'");
            check_agent_config(entry, &["channels"], &what);
            require(entry, "base_config", &what);
            if let Some(wiring) = entry.get("channels") {
                only_keys(wiring, &["listen", "can_send"], &what);
                // `terrarium/recipe/apply.py` `_wire_members` skips a
                // channel the graph does not have, silently: every name
                // must be declared (or be a creature's direct channel, or
                // the root's report channel).
                for channel in str_list(wiring.get("listen"))
                    .into_iter()
                    .chain(str_list(wiring.get("can_send")))
                {
                    assert!(
                        channel_names.contains(&channel)
                            || creature_names.contains(&channel)
                            || (root.is_some() && channel == "report_to_root"),
                        "{what}: channel '{channel}' is not declared"
                    );
                }
            }
            // `terrarium/wiring/output.py` resolves `root` to the root and
            // anything else to a creature; an unknown one is dropped.
            for target in seq(entry.get("output_wiring").unwrap_or(&Yaml::Seq(vec![]))) {
                let to = target.get("to").and_then(Yaml::as_str).unwrap();
                assert!(
                    (to == "root" && root.is_some()) || creature_names.contains(to),
                    "{what}: output_wiring to '{to}' resolves to nothing"
                );
            }
            // The creature's own folder: `config.yaml`, read by
            // `_load_base_config_data` (`_find_config_file`).
            let config = yaml_of(&graduation, &format!("creatures/{name}/config.yaml"));
            check_agent_config(
                &config,
                &[],
                &format!("{case}: creatures/{name}/config.yaml"),
            );
            require(&config, "system_prompt_file", name);
            assert_eq!(config.get("name").and_then(Yaml::as_str), Some(name));
        }

        // `_declare_channels` makes a direct channel per creature only when
        // the name is free, and `report_to_root` when there is a root: a
        // team channel by those names would be a different channel.
        for name in &creature_names {
            assert!(
                !channel_names.contains(name),
                "{case}: channel named like '{name}'"
            );
        }
        if let Some(root) = root {
            assert!(!channel_names.contains("report_to_root"));
            // `load_terrarium_config` keeps the root only when the mapping
            // is not empty (`if root_raw:`); `_add_members` sets its name.
            assert!(!keys(root).is_empty(), "{case}: an empty root is dropped");
            assert!(
                root.get("name").is_none(),
                "{case}: the recipe names the root"
            );
            check_agent_config(root, &[], &format!("{case}: root"));
            for target in seq(root.get("output_wiring").unwrap_or(&Yaml::Seq(vec![]))) {
                let to = target.get("to").and_then(Yaml::as_str).unwrap();
                assert!(creature_names.contains(to), "{case}: root wires to '{to}'");
            }
        }
    }
}

/// `..`-aware join of `/`-separated paths inside the package; `None` when
/// it climbs out.
fn resolve(base: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = base.split('/').filter(|part| !part.is_empty()).collect();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// KohakuTerrarium raises when a creature's own `base_config` does not
/// resolve (`core/config/load.py` `_resolve_inheritance`), only warns for a
/// base's base, and skips a missing `system_prompt_file` without a word
/// (`_load_prompt_chain`): each must name a file inside the package.
#[test]
fn every_base_config_and_prompt_file_resolves_inside_the_package() {
    for case in CASES {
        let (_, graduation) = graduate_case(case);
        let folder = format!("terrariums/{}", graduation.terrarium);
        let document = yaml_of(&graduation, &format!("{folder}/terrarium.yaml"));
        let terrarium = document.get("terrarium").unwrap();
        let mut checked = 0;
        for entry in seq(terrarium.get("creatures").unwrap()) {
            let base = entry.get("base_config").and_then(Yaml::as_str).unwrap();
            assert!(
                !base.starts_with('@') && !base.starts_with("creatures/"),
                "{case}: '{base}' resolves against installed packages or a search, not this folder"
            );
            // Relative to the terrarium's folder (`_resolve_base_config_path`).
            let creature = resolve(&folder, base)
                .unwrap_or_else(|| panic!("{case}: base_config '{base}' leaves the package"));
            let config_path = format!("{creature}/config.yaml");
            assert!(
                graduation.file(&config_path).is_some(),
                "{case}: no {config_path}"
            );
            let config = yaml_of(&graduation, &config_path);
            let prompt = config
                .get("system_prompt_file")
                .and_then(Yaml::as_str)
                .unwrap();
            let prompt_path = resolve(&creature, prompt).unwrap();
            assert!(
                graduation.file(&prompt_path).is_some(),
                "{case}: no {prompt_path}"
            );
            assert!(entry.get("system_prompt_file").is_none());
            checked += 1;
        }
        if let Some(root) = terrarium.get("root") {
            // The root's folder is the terrarium's (`RootConfig.base_dir`).
            let prompt = root
                .get("system_prompt_file")
                .and_then(Yaml::as_str)
                .unwrap();
            let prompt_path = resolve(&folder, prompt).unwrap();
            assert!(
                graduation.file(&prompt_path).is_some(),
                "{case}: no {prompt_path}"
            );
            assert!(
                root.get("base_config").is_none(),
                "no creature is assumed for the root"
            );
            checked += 1;
        }
        assert!(checked > 0, "{case}: nothing to check");
    }
}

#[test]
fn graduation_md_lists_exactly_the_notes() {
    for case in CASES {
        let (_, graduation) = graduate_case(case);
        let markdown =
            String::from_utf8(graduation.file(graduate::GRADUATION_FILE).unwrap().bytes()).unwrap();
        let listed = notes_in_markdown(&markdown);
        let notes: Vec<String> = graduation.notes.iter().map(ToString::to_string).collect();
        assert!(!notes.is_empty(), "{case}");
        assert_eq!(listed, notes, "{case}");
        for command in &graduation.next {
            assert!(markdown.contains(command.as_str()), "{case}: {command}");
        }
    }
}

// --- The command ---------------------------------------------------------

const TEAM: &str = "[workspace]\nname = \"cli-team\"\nroot = \"lead\"\n\
    [[agent]]\nname = \"lead\"\nrun = [\"lead-cli\"]\n\
    [[agent]]\nname = \"worker\"\nrun = [\"worker-cli\"]\nlisten = [\"tasks\"]\n\
    [[channel]]\nname = \"tasks\"\n";

#[test]
fn the_command_writes_the_package_and_prints_the_same_notes() {
    let env = Env::new();
    env.write_team(TEAM);
    // What has no counterpart is shipped beside the package: a board and a
    // layout, put where the daemon would keep them.
    let store = pondlet_core::WorkspaceStore::new(&env.config);
    let (workspace, _) = store.ensure(&env.ws, None).unwrap();
    let board = pondlet_core::board::board_path(&env.config, &workspace.id).unwrap();
    std::fs::create_dir_all(board.parent().unwrap()).unwrap();
    std::fs::write(&board, "# Goal\n- ship it\n").unwrap();
    std::fs::create_dir_all(env.config.join("layouts")).unwrap();
    std::fs::write(env.config.join("layouts/wide.json"), "{}").unwrap();

    let json = env.json(&["graduate", "--to", "kt"]);
    let out = env.ws.join("graduate/kt/cli-team");
    assert_eq!(json["package"], "cli-team");
    let files: Vec<String> = json["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file.as_str().unwrap().to_owned())
        .collect();
    for file in &files {
        assert!(out.join(file).is_file(), "{file} was not written");
    }
    assert!(files.contains(&"pondlet/board.md".to_owned()), "{files:?}");
    assert!(
        files.contains(&"pondlet/layouts/wide.json".to_owned()),
        "{files:?}"
    );
    assert_eq!(
        std::fs::read_to_string(out.join("pondlet/board.md")).unwrap(),
        "# Goal\n- ship it\n"
    );
    let printed: Vec<String> = json["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|note| note["line"].as_str().unwrap().to_owned())
        .collect();
    let markdown = std::fs::read_to_string(out.join("GRADUATION.md")).unwrap();
    assert_eq!(notes_in_markdown(&markdown), printed);
    assert!(
        printed.iter().any(|line| line.contains("the board")),
        "{printed:?}"
    );
    assert_eq!(json["next"][0], "kt install ./cli-team");
    assert_eq!(json["next"][1], "kt run @cli-team/terrariums/cli-team");

    // No daemon was started for it.
    assert!(!env.config.join("serve.json").exists());

    // Text: the same note lines; then a second run refuses the folder now
    // that it is not empty, and --force writes over it.
    let ran = env.run(&["graduate", "--to", "kt"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(ran.stderr.contains("error[exists]"), "{}", ran.stderr);
    assert!(ran.stderr.contains("--force"), "{}", ran.stderr);
    let ran = env.run(&["graduate", "--to", "kt", "--force"]);
    assert_eq!(ran.code, 0, "{ran:#?}");
    for line in &printed {
        assert!(ran.stdout.contains(line.as_str()), "{line}\n{}", ran.stdout);
    }
    assert!(
        ran.stdout.contains("kt install ./cli-team"),
        "{}",
        ran.stdout
    );
}

#[test]
fn the_command_refuses_what_it_must() {
    let env = Env::new();
    env.write_team(TEAM);

    // An unknown target names the supported one.
    let ran = env.run(&["graduate", "--to", "langgraph"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(ran.stderr.contains("error[unsupported]"), "{}", ran.stderr);
    assert!(ran.stderr.contains("'kt'"), "{}", ran.stderr);

    // An --out outside the workspace, or the workspace itself.
    let outside = env.root.as_path().join("outside");
    let escape = format!("..{}outside", std::path::MAIN_SEPARATOR);
    for out in [escape.as_str(), outside.to_str().unwrap(), "."] {
        let ran = env.run(&["graduate", "--to", "kt", "--out", out, "--json"]);
        assert_eq!(ran.code, 1, "{out}: {ran:#?}");
        assert_eq!(ran.json()["error"]["code"], "invalid", "{out}");
    }
    assert!(
        !outside.exists(),
        "something was written outside the workspace"
    );

    // A team file that does not pass check: nothing is written.
    env.write_team("[[agent]]\nname = \"Bad Name\"\nrun = [\"x\"]\n");
    let ran = env.run(&["graduate", "--to", "kt"]);
    assert_eq!(ran.code, 1, "{ran:#?}");
    assert!(ran.stderr.contains("error[team-invalid]"), "{}", ran.stderr);
    assert!(ran.stderr.contains("pondlet check"), "{}", ran.stderr);
    assert!(!env.ws.join("graduate").exists());
    assert!(!env.config.join("serve.json").exists());
}
