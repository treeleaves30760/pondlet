//! Claude Code: hooks through `--settings <file>`.
//!
//! From code.claude.com/docs/en/hooks and /settings, and `claude --help`
//! (2.1.336), read 2026-12-04: `--settings <file-or-json>` is applied above
//! the user's, project's and local settings; hook entries merge across
//! levels rather than replacing each other. A hook gets the event's JSON on
//! stdin; exit 0 with nothing on stdout changes nothing (exit 2 would block a
//! prompt or keep a turn going; plain stdout becomes context on
//! `SessionStart` and `UserPromptSubmit`). `--bare` skips hooks. Claude Code
//! reads only one `--settings`, so a user's own is merged into pondlet's
//! file (see [`super::settings`]).
//!
//! | Event | State |
//! |---|---|
//! | `SessionStart` (not after `compact`) | `idle` |
//! | `UserPromptSubmit` | `working` |
//! | `Stop` | `done`, ends the turn, carries `last_assistant_message` |
//! | `StopFailure` | `done`, ends the turn, says the error; carries nothing |
//! | `Notification` of type `permission_prompt` or `elicitation_dialog` | `blocked`, with its `message` |

use serde_json::Value;

use super::Signal;
use super::settings::{Pointer, SettingsDoor};
use pondlet_core::AgentState;

pub const DOOR: SettingsDoor = SettingsDoor {
    tool: "claude",
    events: &[
        "SessionStart",
        "UserPromptSubmit",
        "Stop",
        "StopFailure",
        "Notification",
    ],
    timeout: 10,
    file: "claude-settings.json",
    pointer: Pointer::Flag("--settings"),
    no_hooks_flags: &["--bare"],
};

/// A text field of a payload, when present and not blank.
pub(super) fn text(payload: &Value, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|text| !text.trim().is_empty())
}

/// What a Claude Code hook payload means (also Qwen Code's, which kept the
/// same events and fields). `None`: nothing to say.
pub fn signal(event: &str, payload: &Value) -> Option<Signal> {
    match event {
        // After a compaction the session goes on mid-turn: not a free prompt.
        "SessionStart" if text(payload, "source").as_deref() == Some("compact") => None,
        "SessionStart" => Some(Signal::new(AgentState::Idle)),
        "UserPromptSubmit" => Some(Signal::new(AgentState::Working)),
        "Stop" => Some(Signal {
            final_message: text(payload, "last_assistant_message"),
            ends_turn: true,
            ..Signal::new(AgentState::Done)
        }),
        // `last_assistant_message` here is the API error, not a reply: it is
        // said, never carried.
        "StopFailure" => Some(Signal {
            message: Some(format!(
                "the turn failed: {}",
                text(payload, "error").unwrap_or_else(|| "an API error".to_owned())
            )),
            ends_turn: true,
            ..Signal::new(AgentState::Done)
        }),
        "Notification" => match text(payload, "notification_type").as_deref() {
            Some("permission_prompt" | "elicitation_dialog") => Some(Signal {
                message: text(payload, "message")
                    .or_else(|| Some("waiting for permission".to_owned())),
                ..Signal::new(AgentState::Blocked)
            }),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::settings::tests::{context, expected, planned, quoted, written};
    use super::*;
    use serde_json::json;

    #[test]
    fn the_settings_file_is_passed_first_and_holds_every_hook() {
        let temp = tempfile::tempdir().unwrap();
        let mut launch = planned("claude", &["claude", "--model", "opus"], 1, temp.path());
        DOOR.install(&mut launch, &context(temp.path())).unwrap();
        let file = temp.path().join(DOOR.file).to_string_lossy().into_owned();
        assert_eq!(
            launch.launch.argv,
            ["claude", "--settings", file.as_str(), "--model", "opus"]
        );
        assert_eq!(written(temp.path(), DOOR.file), expected(&DOOR));
        assert_eq!(
            written(temp.path(), DOOR.file)["hooks"]["Stop"][0]["hooks"][0],
            json!({
                "type": "command",
                "command": format!("{} hook claude Stop", quoted()),
                "timeout": 10
            })
        );
    }

    #[test]
    fn the_users_own_settings_are_merged_not_clobbered() {
        let temp = tempfile::tempdir().unwrap();
        // Inline, with a hook of their own on Stop.
        let theirs = r#"{"model":"opus","hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}]}}"#;
        let mut launch = planned(
            "claude",
            &["claude", "-c", "--settings", theirs, "x"],
            1,
            temp.path(),
        );
        DOOR.install(&mut launch, &context(temp.path())).unwrap();
        let file = temp.path().join(DOOR.file).to_string_lossy().into_owned();
        assert_eq!(
            launch.launch.argv,
            ["claude", "-c", "--settings", file.as_str(), "x"]
        );
        let document = written(temp.path(), DOOR.file);
        assert_eq!(document["model"], "opus");
        let stop = document["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2, "theirs first, then ours: {stop:#?}");
        assert_eq!(stop[0]["hooks"][0]["command"], "say done");
        assert_eq!(
            stop[1]["hooks"][0]["command"],
            format!("{} hook claude Stop", quoted())
        );

        // A file, relative to the agent's directory, as `--settings=`.
        std::fs::write(
            temp.path().join("mine.json"),
            "\u{feff}{\"theme\":\"dark\"}",
        )
        .unwrap();
        let mut launch = planned(
            "claude",
            &["claude", "--settings=mine.json"],
            1,
            temp.path(),
        );
        DOOR.install(&mut launch, &context(temp.path())).unwrap();
        assert_eq!(launch.launch.argv, ["claude", "--settings", file.as_str()]);
        assert_eq!(written(temp.path(), DOOR.file)["theme"], "dark");
        assert_eq!(
            std::fs::read_to_string(temp.path().join("mine.json")).unwrap(),
            "\u{feff}{\"theme\":\"dark\"}",
            "their file is not touched"
        );
    }

    #[test]
    fn unreadable_user_settings_are_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        for argv in [
            &["claude", "--settings", "{not json"][..],
            &["claude", "--settings", "missing.json"],
            &["claude", "--settings", "[1]"],
            &["claude", "--settings", r#"{"hooks":[]}"#],
            &["claude", "--settings", r#"{"hooks":{"Stop":{}}}"#],
            &["claude", "--bare"],
        ] {
            let mut launch = planned("claude", argv, 1, temp.path());
            let before = launch.launch.argv.clone();
            let error = DOOR
                .install(&mut launch, &context(temp.path()))
                .unwrap_err();
            assert!(!error.is_empty());
            assert_eq!(launch.launch.argv, before, "{argv:?} must be left alone");
        }
    }

    #[test]
    fn through_alc_the_flag_goes_after_its_separator() {
        let temp = tempfile::tempdir().unwrap();
        let mut launch = planned(
            "claude",
            &["alc", "--no-share", "claude", "--", "--resume"],
            4,
            temp.path(),
        );
        DOOR.install(&mut launch, &context(temp.path())).unwrap();
        let file = temp.path().join(DOOR.file).to_string_lossy().into_owned();
        assert_eq!(
            launch.launch.argv,
            [
                "alc",
                "--no-share",
                "claude",
                "--",
                "--settings",
                file.as_str(),
                "--resume"
            ]
        );
    }

    #[test]
    fn payloads_read_as_documented() {
        let stop = signal(
            "Stop",
            &json!({"hook_event_name":"Stop","stop_hook_active":false,"last_assistant_message":"All tests pass."}),
        )
        .unwrap();
        assert_eq!(stop.state, AgentState::Done);
        assert!(stop.ends_turn);
        assert_eq!(stop.final_message.as_deref(), Some("All tests pass."));
        assert_eq!(
            signal("UserPromptSubmit", &json!({"prompt":"hi"}))
                .unwrap()
                .state,
            AgentState::Working
        );
        assert_eq!(
            signal("SessionStart", &json!({"source":"startup"}))
                .unwrap()
                .state,
            AgentState::Idle
        );
        assert_eq!(signal("SessionStart", &json!({"source":"compact"})), None);
        let asked = signal(
            "Notification",
            &json!({"notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}),
        )
        .unwrap();
        assert_eq!(asked.state, AgentState::Blocked);
        assert_eq!(
            asked.message.as_deref(),
            Some("Claude needs your permission to use Bash")
        );
        assert_eq!(
            signal("Notification", &json!({"notification_type":"idle_prompt"})),
            None
        );
        let failed = signal(
            "StopFailure",
            &json!({"error":"rate_limit","last_assistant_message":"API Error: 429"}),
        )
        .unwrap();
        assert_eq!(failed.final_message, None);
        assert!(failed.message.unwrap().contains("rate_limit"));
        assert_eq!(signal("SessionEnd", &json!({})), None);
    }
}
