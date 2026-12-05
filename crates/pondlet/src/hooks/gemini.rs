//! Gemini CLI: hooks through its system settings file, named per run by
//! `GEMINI_CLI_SYSTEM_SETTINGS_PATH`.
//!
//! From geminicli.com/docs/hooks (reference) and /docs/reference/
//! configuration, and its source (`settingsSchema.ts`: hook lists merge by
//! concatenation), read 2026-12-04. The system settings file has the highest
//! precedence of the files, so its hooks are added to the user's and the
//! project's; pondlet's file first copies whatever the machine's own system
//! file holds, and pins `GEMINI_CLI_SYSTEM_DEFAULTS_PATH` to the real
//! defaults (which Gemini CLI otherwise looks for beside the system file).
//! Hooks run only in a folder Gemini CLI trusts. A hook gets JSON on stdin;
//! on exit 0 its stdout is read as JSON, and `{}` is the neutral answer
//! (`pondlet hook gemini` prints exactly that). Exit 2 on `AfterAgent` would
//! retry the turn.
//!
//! Gemini CLI removes variables whose names contain `TOKEN`, `SECRET` or
//! `KEY` from a hook's environment when its environment redaction is on; the
//! agent's credential is `PONDLET_TOKEN`, so with redaction on the hooks are
//! never heard from (`status` shows the hooks installed and not heard).
//!
//! | Event | State |
//! |---|---|
//! | `SessionStart` | `idle` |
//! | `BeforeAgent` | `working` |
//! | `AfterAgent` | `done`, ends the turn, carries `prompt_response` |
//! | `Notification` (`ToolPermission`) | `blocked`, with its `message` |

use std::path::PathBuf;

use serde_json::Value;

use super::Signal;
use super::claude::text;
use super::settings::{Pointer, SettingsDoor};
use pondlet_core::AgentState;

pub const DOOR: SettingsDoor = SettingsDoor {
    tool: "gemini",
    events: &["SessionStart", "BeforeAgent", "AfterAgent", "Notification"],
    // Milliseconds.
    timeout: 10_000,
    file: "gemini-system-settings.json",
    pointer: Pointer::SystemFile {
        var: "GEMINI_CLI_SYSTEM_SETTINGS_PATH",
        defaults_var: "GEMINI_CLI_SYSTEM_DEFAULTS_PATH",
        system: system_files,
    },
    no_hooks_flags: &[],
};

/// The machine's own system settings and defaults files (Gemini CLI's
/// configuration reference).
fn system_files() -> Option<(PathBuf, PathBuf)> {
    let dir = if cfg!(windows) {
        PathBuf::from(r"C:\ProgramData\gemini-cli")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/GeminiCli")
    } else {
        PathBuf::from("/etc/gemini-cli")
    };
    Some((dir.join("settings.json"), dir.join("system-defaults.json")))
}

pub fn signal(event: &str, payload: &Value) -> Option<Signal> {
    match event {
        "SessionStart" => Some(Signal::new(AgentState::Idle)),
        "BeforeAgent" => Some(Signal::new(AgentState::Working)),
        "AfterAgent" => Some(Signal {
            final_message: text(payload, "prompt_response"),
            ends_turn: true,
            ..Signal::new(AgentState::Done)
        }),
        "Notification" => Some(Signal {
            message: text(payload, "message").or_else(|| Some("waiting for permission".into())),
            ..Signal::new(AgentState::Blocked)
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::settings::tests::{context, expected, planned, written};
    use super::*;
    use serde_json::json;

    #[test]
    fn the_system_file_is_named_by_the_variable_and_keeps_theirs() {
        let temp = tempfile::tempdir().unwrap();
        // A system file of the machine's own, named by the variable already.
        let theirs = temp.path().join("system.json");
        std::fs::write(
            &theirs,
            r#"{"general":{"disableAutoUpdate":true},"hooks":{"AfterAgent":[{"hooks":[{"type":"command","command":"audit"}]}]}}"#,
        )
        .unwrap();
        let mut launch = planned("gemini", &["gemini"], 1, temp.path());
        launch.launch.env.push((
            "GEMINI_CLI_SYSTEM_SETTINGS_PATH".to_owned(),
            theirs.to_string_lossy().into_owned(),
        ));
        DOOR.install(&mut launch, &context(temp.path())).unwrap();
        let file = temp.path().join(DOOR.file).to_string_lossy().into_owned();
        assert_eq!(launch.launch.argv, ["gemini"], "the argv is untouched");
        let env: Vec<(&str, &str)> = launch
            .launch
            .env
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert!(env.contains(&("GEMINI_CLI_SYSTEM_SETTINGS_PATH", file.as_str())));
        let defaults = system_files().unwrap().1;
        assert!(env.contains(&(
            "GEMINI_CLI_SYSTEM_DEFAULTS_PATH",
            defaults.to_string_lossy().as_ref()
        )));
        let document = written(temp.path(), DOOR.file);
        assert_eq!(document["general"]["disableAutoUpdate"], true);
        assert_eq!(document["hooks"]["AfterAgent"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn with_no_system_file_it_holds_only_the_hooks() {
        let temp = tempfile::tempdir().unwrap();
        let mut launch = planned("gemini", &["gemini", "-m", "x"], 1, temp.path());
        launch.launch.env.push((
            "GEMINI_CLI_SYSTEM_SETTINGS_PATH".to_owned(),
            temp.path().join("none.json").to_string_lossy().into_owned(),
        ));
        DOOR.install(&mut launch, &context(temp.path())).unwrap();
        assert_eq!(written(temp.path(), DOOR.file), expected(&DOOR));
    }

    #[test]
    fn payloads_read_as_documented() {
        let after = signal(
            "AfterAgent",
            &json!({"prompt":"fix","prompt_response":"Fixed.","stop_hook_active":false}),
        )
        .unwrap();
        assert_eq!(after.final_message.as_deref(), Some("Fixed."));
        assert!(after.ends_turn);
        assert_eq!(
            signal("BeforeAgent", &json!({"prompt":"x"})).unwrap().state,
            AgentState::Working
        );
        let asked = signal(
            "Notification",
            &json!({"notification_type":"ToolPermission","message":"Allow shell?","details":{}}),
        )
        .unwrap();
        assert_eq!(
            (asked.state, asked.message.as_deref()),
            (AgentState::Blocked, Some("Allow shell?"))
        );
        assert_eq!(signal("BeforeTool", &json!({})), None);
    }
}
