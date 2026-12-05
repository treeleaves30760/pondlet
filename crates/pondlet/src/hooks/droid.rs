//! Factory Droid: hooks through `--settings <file>`.
//!
//! From docs.factory.com/reference/hooks-reference and cli-reference (read
//! 2026-12-04): `--settings <path>` is "merged on top of the normal settings
//! hierarchy, for this process only", for `droid` and `droid exec`; matcher
//! groups are concatenated across levels. The events and payloads are Claude
//! Code's shape, but `Stop` has no final message (only `transcript_path`), so
//! a Droid's wires carry its report. Exit 0 with nothing on stdout is
//! neutral; exit 2 on `Stop` would continue the turn.

use super::settings::{Pointer, SettingsDoor};

pub const DOOR: SettingsDoor = SettingsDoor {
    tool: "droid",
    events: &["SessionStart", "UserPromptSubmit", "Stop", "Notification"],
    timeout: 10,
    file: "droid-settings.json",
    pointer: Pointer::Flag("--settings"),
    no_hooks_flags: &[],
};

#[cfg(test)]
mod tests {
    use super::super::settings::tests::{context, expected, planned, written};
    use super::*;

    #[test]
    fn the_settings_flag_names_pondlets_file() {
        let temp = tempfile::tempdir().unwrap();
        let mut launch = planned("droid", &["droid", "exec", "x"], 1, temp.path());
        DOOR.install(&mut launch, &context(temp.path())).unwrap();
        let file = temp.path().join(DOOR.file).to_string_lossy().into_owned();
        assert_eq!(
            launch.launch.argv,
            ["droid", "--settings", file.as_str(), "exec", "x"]
        );
        assert_eq!(written(temp.path(), DOOR.file), expected(&DOOR));
    }
}
