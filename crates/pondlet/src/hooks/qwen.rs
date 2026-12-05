//! Qwen Code: hooks through its system settings file, named per run by
//! `QWEN_CODE_SYSTEM_SETTINGS_PATH`.
//!
//! From Qwen Code's own documentation (docs/users/features/hooks.md and
//! docs/users/configuration/settings.md, read 2026-12-04): Claude Code's
//! events and payload fields (`Stop` carries `last_assistant_message`);
//! system hooks load alongside the user's and the project's whatever the
//! folder's trust; a `timeout` of 1000 or more is milliseconds; exit 0 with
//! nothing on stdout is neutral (exit 2 on `Stop` would keep the agent
//! working); `--safe-mode` and `--bare` run no hooks. The system file stands
//! in for the machine's own, which is copied in first (as for Gemini CLI,
//! [`super::gemini`]; Qwen Code is its fork).

use std::path::PathBuf;

use super::settings::{Pointer, SettingsDoor};

pub const DOOR: SettingsDoor = SettingsDoor {
    tool: "qwen",
    events: &[
        "SessionStart",
        "UserPromptSubmit",
        "Stop",
        "StopFailure",
        "Notification",
    ],
    // Milliseconds (1000 or more).
    timeout: 10_000,
    file: "qwen-system-settings.json",
    pointer: Pointer::SystemFile {
        var: "QWEN_CODE_SYSTEM_SETTINGS_PATH",
        defaults_var: "QWEN_CODE_SYSTEM_DEFAULTS_PATH",
        system: system_files,
    },
    no_hooks_flags: &["--safe-mode", "--bare"],
};

/// The machine's own system settings and defaults files. **Unconfirmed**:
/// Gemini CLI's locations with Qwen Code's name, as its fork keeps them.
fn system_files() -> Option<(PathBuf, PathBuf)> {
    let dir = if cfg!(windows) {
        PathBuf::from(r"C:\ProgramData\qwen-code")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/QwenCode")
    } else {
        PathBuf::from("/etc/qwen-code")
    };
    Some((dir.join("settings.json"), dir.join("system-defaults.json")))
}

#[cfg(test)]
mod tests {
    use super::super::settings::tests::{context, expected, planned, written};
    use super::*;

    #[test]
    fn the_variable_names_pondlets_file() {
        let temp = tempfile::tempdir().unwrap();
        let mut launch = planned("qwen", &["qwen"], 1, temp.path());
        launch.launch.env.push((
            "QWEN_CODE_SYSTEM_SETTINGS_PATH".to_owned(),
            temp.path()
                .join("absent.json")
                .to_string_lossy()
                .into_owned(),
        ));
        DOOR.install(&mut launch, &context(temp.path())).unwrap();
        let file = temp.path().join(DOOR.file).to_string_lossy().into_owned();
        assert!(
            launch
                .launch
                .env
                .contains(&("QWEN_CODE_SYSTEM_SETTINGS_PATH".to_owned(), file))
        );
        assert_eq!(written(temp.path(), DOOR.file), expected(&DOOR));
        let mut safe = planned("qwen", &["qwen", "--safe-mode"], 1, temp.path());
        assert!(DOOR.install(&mut safe, &context(temp.path())).is_err());
        assert!(safe.launch.env.is_empty());
    }
}
