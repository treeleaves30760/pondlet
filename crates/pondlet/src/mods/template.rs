//! *(step 6, mods)* `pondlet mod new DIR`: a small, complete, working
//! example - one action, one event, one panel - that `mod install` accepts
//! as it is.
//!
//! Its commands are two scripts, `hello.cmd` (cmd.exe, which every Windows
//! has) and `hello.sh` (POSIX sh, which every macOS and Linux has), chosen
//! per platform by the manifest's `command = { windows = [...], unix = [...] }`.
//! No interpreter has to be installed, and both only call `pondlet` itself
//! (`PONDLET_BIN`) with the scoped credential the daemon hands them.

use std::path::Path;

use pondlet_core::APP;

const HELLO_CMD: &str = r#"@echo off
setlocal EnableDelayedExpansion
rem What the example mod runs on Windows: cmd.exe, which every Windows has.
rem %1 says what ran it: action, event or panel. The daemon sets
rem PONDLET_BIN (pondlet itself), PONDLET_TOKEN (this mod's own credential,
rem carrying only the manifest's permissions), PONDLET_CONTEXT_JSON, and for
rem an event PONDLET_EVENT and PONDLET_EVENT_JSON.
if "%~1"=="action" goto action
if "%~1"=="event" goto event
if "%~1"=="panel" goto panel
echo unknown: %1
exit /b 2

:action
rem Needs the board:write permission.
"%PONDLET_BIN%" board append "- hello from %PONDLET_MOD_ID%"
exit /b %errorlevel%

:event
rem Needs no permission: it only writes into its own state folder.
if not exist "%PONDLET_MOD_STATE_DIR%" mkdir "%PONDLET_MOD_STATE_DIR%"
>>"%PONDLET_MOD_STATE_DIR%\events.log" echo(!PONDLET_EVENT_JSON!
exit /b 0

:panel
rem Needs the read permission.
echo hello from %PONDLET_MOD_ID% - the team, as ls says it:
"%PONDLET_BIN%" ls
exit /b 0
"#;

const HELLO_SH: &str = r#"#!/bin/sh
# What the example mod runs on macOS and Linux: POSIX sh, which both have.
# $1 says what ran it: action, event or panel. The daemon sets PONDLET_BIN
# (pondlet itself), PONDLET_TOKEN (this mod's own credential, carrying only
# the manifest's permissions), PONDLET_CONTEXT_JSON, and for an event
# PONDLET_EVENT and PONDLET_EVENT_JSON.
case "$1" in
  action)
    # Needs the board:write permission.
    exec "$PONDLET_BIN" board append "- hello from $PONDLET_MOD_ID"
    ;;
  event)
    # Needs no permission: it only writes into its own state folder.
    mkdir -p "$PONDLET_MOD_STATE_DIR"
    printf '%s\n' "$PONDLET_EVENT_JSON" >> "$PONDLET_MOD_STATE_DIR/events.log"
    ;;
  panel)
    # Needs the read permission.
    echo "hello from $PONDLET_MOD_ID - the team, as ls says it:"
    exec "$PONDLET_BIN" ls
    ;;
  *)
    echo "unknown: $1"
    exit 2
    ;;
esac
"#;

fn manifest(id: &str) -> String {
    // `.\hello.cmd`, not `hello.cmd`: cmd.exe does not look in the current
    // folder when NoDefaultCurrentDirectoryInExePath is set.
    let run = |what: &str| {
        format!(
            "{{ windows = ['cmd', '/d', '/c', '.\\hello.cmd', '{what}'], unix = ['sh', './hello.sh', '{what}'] }}"
        )
    };
    format!(
        r#"# A {APP} mod: one action, one event, one panel. Edit freely; then
# `{APP} mod install <this folder>` shows what it runs and asks.
id = "{id}"
name = "{id}"
version = "0.1.0"
description = "A small working example: an action, an event hook and a panel"
min_{APP}_version = "{version}"
# What the commands' credential may do; ask for no more than they need.
permissions = ["read", "board:write"]

[[actions]]
id = "hello"
title = "Say hello on the board"
description = "Appends a line to the workspace's board"
contexts = ["workspace", "agent"]
command = {action}

# Off until `{APP} mod events {id} on`; then one run per event, queued.
[[events]]
on = "agent.reported"
command = {event}

[[panels]]
id = "team"
title = "The team, as ls says it"
command = {panel}
render = "text"
refresh = "interval:15"
"#,
        version = env!("CARGO_PKG_VERSION"),
        action = run("action"),
        event = run("event"),
        panel = run("panel"),
    )
}

/// Writes the example into `dir` (created; it must be empty or new). The
/// id is the folder's name made a mod id. Returns the id.
pub fn write(dir: &Path) -> Result<String, String> {
    if dir.exists() {
        let mut entries =
            std::fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        if entries.next().is_some() {
            return Err(format!(
                "{} is not empty; `mod new` writes only into a new or empty folder",
                dir.display()
            ));
        }
    }
    let raw = dir
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let mut id: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(40)
        .collect();
    if !pondlet_core::mods::is_mod_id(&id) {
        id = "my-mod".to_owned();
    }
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let write = |name: &str, text: &str| {
        std::fs::write(dir.join(name), text)
            .map_err(|error| format!("{}: {error}", dir.join(name).display()))
    };
    write(&pondlet_core::mods::manifest_name(), &manifest(&id))?;
    // cmd.exe reads labels reliably only with CRLF line ends.
    write("hello.cmd", &HELLO_CMD.replace('\n', "\r\n"))?;
    write("hello.sh", HELLO_SH)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ =
            std::fs::set_permissions(dir.join("hello.sh"), std::fs::Permissions::from_mode(0o755));
    }
    // The manifest it wrote must read: the example never drifts from the
    // format.
    pondlet_core::mods::load(dir).map_err(|errors| errors.to_string())?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_example_reads_and_has_one_of_each() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("My Mod");
        let id = super::write(&dir).unwrap();
        assert_eq!(id, "my-mod");
        let manifest = pondlet_core::mods::load(&dir).unwrap();
        assert_eq!(
            (
                manifest.actions.len(),
                manifest.events.len(),
                manifest.panels.len()
            ),
            (1, 1, 1)
        );
        assert!(super::write(&dir).unwrap_err().contains("not empty"));
    }
}
