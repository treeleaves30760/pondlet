//! Codex: the turn-complete program, through `-c notify=[argv…]`.
//!
//! From learn.chatgpt.com/docs/config-file/config-advanced, `codex --help`
//! (0.171.0) and `codex-rs/hooks/src/legacy_notify.rs` (read 2026-12-04):
//! `-c key=value` overrides one config value for this run (the value is
//! TOML), for the interactive CLI as for `exec`. `notify` is an argv; Codex
//! runs it when a turn completes with one more argument, a JSON object with
//! `type` = `agent-turn-complete` and `last-assistant-message`, stdin and
//! stdout closed, and ignores what it does.
//!
//! Codex also has a hooks system (`UserPromptSubmit`, `Stop`, ...), and `-c`
//! can carry hooks, but hooks from that layer run only after the user
//! reviewed and trusted them - or with `--dangerously-bypass-hook-trust`,
//! which would also run every other untrusted hook of theirs. pondlet uses
//! neither: `notify` needs no trust. What that costs: Codex says when a turn
//! ends, not when one starts, so its deliveries stay `unconfirmed` and the
//! first one waits for its first turn end (or `deliver = "unconfirmed"`).
//!
//! `-c notify=…` replaces the user's own `notify` for the run, so pondlet
//! installs nothing when the user has one - in `$CODEX_HOME/config.toml`
//! (read, never written) or in the agent's own arguments.
//!
//! *(step 17)* **No update prompt.** Codex 0.171.0 opened on its own prompt,
//! "Update available … › 1. Update now (runs npm install -g @openai/codex)",
//! and an Enter meant for a message chose it. `check_for_update_on_startup`
//! (`codex-rs/core/src/config/mod.rs`: "When `true`, checks for Codex
//! updates on startup and surfaces update prompts. … Defaults to `true`";
//! learn.chatgpt.com/docs/config-file/config-reference, read 2026-12-05) is
//! set to `false` for the run with `-c` ([`quiet_start`]) whenever pondlet
//! knows the agent runs Codex - whatever its `hooks` say, since the prompt
//! is there with or without them - unless the agent's own arguments set
//! the key. A `-c` lasts for the run; `config.toml` is not written.
//! `tui.disable_paste_burst` is left alone: it would make Codex take each
//! typed character as a key, where a burst is now taken as one paste.

use std::path::PathBuf;

use serde_json::Value;

use super::{Context, Signal, agent_args, exe_arg};
use crate::launchers::Planned;
use pondlet_core::AgentState;

pub const TOOL: &str = "codex";

/// The event name `pondlet hook codex <event>` is called with.
pub const EVENT: &str = "notify";

/// The argv Codex runs at each turn end (it appends the JSON payload).
pub fn notify_argv(context: &Context) -> Vec<String> {
    vec![
        exe_arg(&context.exe),
        "hook".to_owned(),
        TOOL.to_owned(),
        EVENT.to_owned(),
    ]
}

/// The `-c` value: `notify=[...]`, the array written as TOML.
pub fn notify_override(context: &Context) -> String {
    let array = toml::Value::Array(
        notify_argv(context)
            .into_iter()
            .map(toml::Value::String)
            .collect(),
    );
    format!("notify={array}")
}

pub fn install(planned: &mut Planned, context: &Context) -> Result<(), String> {
    let args = agent_args(planned);
    if let Some(own) = own_notify_arg(args) {
        return Err(format!(
            "your own notify is passed ({own}); -c notify would replace it, so it is left as it is"
        ));
    }
    if let Some(file) = user_config(context)
        && let Ok(text) = std::fs::read_to_string(&file)
        && let Ok(table) = text.parse::<toml::Table>()
        && table.contains_key("notify")
    {
        return Err(format!(
            "your own Codex notify is set in {}; -c notify would replace it for this run, so \
             pondlet leaves it alone",
            file.display()
        ));
    }
    let at = planned.args_at.min(planned.launch.argv.len());
    planned
        .launch
        .argv
        .splice(at..at, ["-c".to_owned(), notify_override(context)]);
    Ok(())
}

/// The `-c` value that turns off Codex's update check and prompt.
pub const NO_UPDATE_CHECK: &str = "check_for_update_on_startup=false";

/// *(step 17)* Codex is started without its update prompt: `-c
/// check_for_update_on_startup=false` where its own arguments begin, unless
/// they set that key themselves. Returns what was done, for the log.
pub fn quiet_start(planned: &mut Planned) -> String {
    let args = agent_args(planned);
    if let Some(own) = own_config_arg(args, "check_for_update_on_startup") {
        return format!("its own {own} is kept");
    }
    let at = planned.args_at.min(planned.launch.argv.len());
    planned
        .launch
        .argv
        .splice(at..at, ["-c".to_owned(), NO_UPDATE_CHECK.to_owned()]);
    format!("started with -c {NO_UPDATE_CHECK} (no update prompt)")
}

/// A `-c check_for_update_on_startup=…` among `args` (the agent's own).
pub fn own_update_arg(args: &[String]) -> Option<String> {
    own_config_arg(args, "check_for_update_on_startup")
}

/// A `-c notify=…` / `--config notify=…` among the agent's arguments.
fn own_notify_arg(args: &[String]) -> Option<String> {
    own_config_arg(args, "notify")
}

/// A `-c <key>=…` / `--config <key>=…` among the agent's arguments.
fn own_config_arg(args: &[String], key: &str) -> Option<String> {
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        let value = match arg.as_str() {
            "-c" | "--config" => words.next().cloned(),
            other => other
                .strip_prefix("--config=")
                .or_else(|| other.strip_prefix("-c"))
                .filter(|rest| !rest.is_empty())
                .map(str::to_owned),
        };
        if let Some(value) = value
            && value.trim_start().starts_with(key)
            && value.trim_start()[key.len()..]
                .trim_start()
                .starts_with('=')
        {
            return Some(value);
        }
    }
    None
}

/// `$CODEX_HOME/config.toml`, else `~/.codex/config.toml`.
fn user_config(context: &Context) -> Option<PathBuf> {
    let env = &context.env;
    let home = env("CODEX_HOME").map(PathBuf::from).or_else(|| {
        env(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(|home| PathBuf::from(home).join(".codex"))
    })?;
    Some(home.join("config.toml"))
}

/// What a `notify` payload means.
pub fn signal(event: &str, payload: &Value) -> Option<Signal> {
    if event != EVENT || payload.get("type").and_then(Value::as_str) != Some("agent-turn-complete")
    {
        return None;
    }
    let final_message = payload
        .get("last-assistant-message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|text| !text.trim().is_empty());
    // *(step 17)* Codex 0.174.0 names a new thread in a turn of its own,
    // and runs `notify` for it too: after the first message's turn, a
    // second `agent-turn-complete` with another `turn-id` whose message is
    // `{"title":"…"}` (seen with the real Codex, 2026-12-05). It is not the
    // agent's turn: it says nothing about the agent's state, ends no turn,
    // and carries nothing on a wire.
    if final_message.as_deref().is_some_and(is_thread_title) {
        return None;
    }
    Some(Signal {
        final_message,
        ends_turn: true,
        // A string in Codex's source; a number is taken as well.
        turn: match payload.get("turn-id") {
            Some(Value::String(id)) if !id.is_empty() => Some(id.chars().take(128).collect()),
            Some(Value::Number(id)) => Some(id.to_string()),
            _ => None,
        },
        ..Signal::new(AgentState::Done)
    })
}

/// Whether a turn's final message is Codex naming its thread: a JSON
/// object whose one key is `title`, a string.
fn is_thread_title(text: &str) -> bool {
    serde_json::from_str::<serde_json::Map<String, Value>>(text.trim())
        .is_ok_and(|object| object.len() == 1 && object.get("title").is_some_and(Value::is_string))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pondlet_core::Launch;
    use serde_json::json;

    fn exe() -> &'static str {
        if cfg!(windows) {
            r"C:\bin\pondlet.exe"
        } else {
            "/bin/pondlet"
        }
    }

    /// A context whose `CODEX_HOME` is `home` (and nothing else is set).
    fn context(home: Option<PathBuf>) -> Context {
        let mut context = Context::new(PathBuf::from(exe()), PathBuf::from("unused"));
        context.env = std::sync::Arc::new(move |name| {
            (name == "CODEX_HOME")
                .then(|| {
                    home.as_ref()
                        .map(|home| home.to_string_lossy().into_owned())
                })
                .flatten()
        });
        context
    }

    fn planned(argv: &[&str], args_at: usize) -> Planned {
        Planned {
            launch: Launch {
                argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
                env: Vec::new(),
                cwd: PathBuf::from("."),
            },
            tool: Some("codex".to_owned()),
            args_at,
            via: None,
        }
    }

    fn expected_override() -> String {
        let exe = exe().replace('\\', "/");
        format!("notify=[\"{exe}\", \"hook\", \"codex\", \"notify\"]")
    }

    #[test]
    fn the_override_goes_first_and_parses_as_toml() {
        let mut launch = planned(&["codex", "--yolo", "fix it"], 1);
        install(&mut launch, &context(None)).unwrap();
        assert_eq!(
            launch.launch.argv,
            [
                "codex",
                "-c",
                expected_override().as_str(),
                "--yolo",
                "fix it"
            ]
        );
        let value = &launch.launch.argv[2];
        let table: toml::Table = value.parse().unwrap();
        let argv: Vec<&str> = table["notify"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap())
            .collect();
        assert_eq!(argv[1..], ["hook", "codex", "notify"]);
    }

    #[test]
    fn through_alc_it_goes_after_the_separator() {
        let mut launch = planned(&["alc", "--no-share", "codex", "--", "resume"], 4);
        install(&mut launch, &context(None)).unwrap();
        assert_eq!(
            launch.launch.argv,
            [
                "alc",
                "--no-share",
                "codex",
                "--",
                "-c",
                expected_override().as_str(),
                "resume"
            ]
        );
    }

    #[test]
    fn the_users_own_notify_is_left_alone() {
        for argv in [
            &["codex", "-c", "notify=[\"say\"]"][..],
            &["codex", "--config", "notify = []"],
            &["codex", "--config=notify=[]"],
        ] {
            let mut launch = planned(argv, 1);
            let error = install(&mut launch, &context(None)).unwrap_err();
            assert!(error.contains("your own notify"), "{error}");
            assert_eq!(launch.launch.argv.len(), argv.len());
        }
        // Another override is not a notify.
        let mut launch = planned(&["codex", "-c", "notifications=true"], 1);
        install(&mut launch, &context(None)).unwrap();

        // Their config.toml (read, never written) has a notify.
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(
            &config,
            "model = \"o3\"
notify = [\"notify-send\"]
",
        )
        .unwrap();
        let mut launch = planned(&["codex"], 1);
        let error = install(&mut launch, &context(Some(temp.path().to_owned()))).unwrap_err();
        assert!(error.contains("config.toml"), "{error}");
        assert_eq!(launch.launch.argv, ["codex"]);
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            "model = \"o3\"
notify = [\"notify-send\"]
"
        );
        // One without is fine.
        std::fs::write(
            &config,
            "model = \"o3\"
",
        )
        .unwrap();
        let mut launch = planned(&["codex"], 1);
        install(&mut launch, &context(Some(temp.path().to_owned()))).unwrap();
    }

    #[test]
    fn the_turn_complete_payload_carries_the_final_message() {
        let payload = json!({
            "type": "agent-turn-complete",
            "thread-id": "t",
            "turn-id": "1",
            "cwd": "/w",
            "client": "codex-tui",
            "input-messages": ["fix it"],
            "last-assistant-message": "Fixed; 12 tests pass."
        });
        let signal = signal("notify", &payload).unwrap();
        assert_eq!(signal.state, AgentState::Done);
        assert!(signal.ends_turn);
        assert_eq!(
            signal.final_message.as_deref(),
            Some("Fixed; 12 tests pass.")
        );
        let omitted = json!({"type":"agent-turn-complete","last-assistant-message":null,"messages-omitted":true});
        assert_eq!(
            super::signal("notify", &omitted).unwrap().final_message,
            None
        );
        assert_eq!(super::signal("notify", &json!({"type":"other"})), None);
    }

    #[test]
    fn codex_starts_without_its_update_prompt() {
        let mut plain = planned(&["codex", "--yolo"], 1);
        assert!(quiet_start(&mut plain).contains(NO_UPDATE_CHECK));
        assert_eq!(
            plain.launch.argv,
            ["codex", "-c", NO_UPDATE_CHECK, "--yolo"]
        );
        // Through alc: after its `--`.
        let mut alc = planned(&["alc", "--no-share", "codex", "--", "--yolo"], 4);
        quiet_start(&mut alc);
        assert_eq!(alc.launch.argv[4..], ["-c", NO_UPDATE_CHECK, "--yolo"]);
        // Their own setting is kept, in each spelling.
        for own in [
            &["codex", "-c", "check_for_update_on_startup=true"][..],
            &["codex", "--config", "check_for_update_on_startup = true"],
            &["codex", "--config=check_for_update_on_startup=true"],
        ] {
            let mut kept = planned(own, 1);
            assert!(quiet_start(&mut kept).contains("kept"), "{own:?}");
            assert_eq!(kept.launch.argv, own, "{own:?}");
        }
    }

    #[test]
    fn the_thread_title_turn_is_not_the_agents() {
        let title = |text: &str| {
            signal(
                "notify",
                &json!({"type": "agent-turn-complete", "turn-id": "t-2",
                        "last-assistant-message": text}),
            )
        };
        assert_eq!(title(r#"{"title":"Reply READY only"}"#), None);
        assert_eq!(title(r#" {"title": "x"} "#), None);
        // Anything else is the agent's own reply.
        for reply in [
            "READY",
            r#"{"title":"x","body":"y"}"#,
            r#"{"title":3}"#,
            "The title is {\"title\":\"x\"}",
        ] {
            assert!(title(reply).is_some(), "{reply}");
        }
    }

    #[test]
    fn the_turn_id_is_passed_on() {
        let turn = |id: Value| {
            signal(
                "notify",
                &json!({"type": "agent-turn-complete", "turn-id": id}),
            )
            .unwrap()
            .turn
        };
        assert_eq!(turn(json!("t-7")).as_deref(), Some("t-7"));
        assert_eq!(turn(json!(7)).as_deref(), Some("7"));
        assert_eq!(turn(json!("")), None);
        assert_eq!(turn(Value::Null), None);
    }
}
