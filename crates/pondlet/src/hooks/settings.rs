//! The settings-file door shared by Claude Code, Factory Droid, Gemini CLI
//! and Qwen Code: a JSON document whose `hooks` maps an event name to a list
//! of `{matcher?, hooks: [{type: "command", command, timeout}]}` groups. The
//! tools merge hook lists across settings levels (each says so), so a file
//! of pondlet's adds its hooks to the user's.
//!
//! The file goes into the agent's runtime directory under pondlet's config
//! directory. How the tool is told about it differs:
//!
//! - **a flag** (`--settings <file>`; Claude Code, Droid). The tool reads one
//!   such flag, so a user's own is read, our hooks are added to it, and the
//!   flag is replaced by one naming the merged file. One that cannot be read
//!   is left alone and no hooks are installed.
//! - **an environment variable naming the system settings file** (Gemini
//!   CLI, Qwen Code). That file stands in for the machine's own system
//!   settings for the process, so whatever that file holds (the one the
//!   variable already names, else the platform's) is copied into ours first,
//!   and the system-defaults variable is pinned to the real defaults file.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::{Context, agent_args, command_line, write_file};
use crate::launchers::Planned;

/// How a tool is told where the file is.
#[derive(Debug, Clone, Copy)]
pub enum Pointer {
    /// A flag before the tool's own arguments.
    Flag(&'static str),
    /// The system settings file, by environment variable.
    SystemFile {
        var: &'static str,
        /// The variable naming the system *defaults* file, which the tool
        /// otherwise looks for beside the system file.
        defaults_var: &'static str,
        /// The machine's own system settings file and defaults file, by
        /// platform.
        system: fn() -> Option<(PathBuf, PathBuf)>,
    },
}

/// One tool's settings door.
#[derive(Debug, Clone, Copy)]
pub struct SettingsDoor {
    pub tool: &'static str,
    /// The events hooked, in the order written.
    pub events: &'static [&'static str],
    /// Each hook's `timeout` as the tool reads it (seconds for Claude Code
    /// and Droid, milliseconds for Gemini CLI and Qwen Code). `pondlet hook`
    /// gives up long before (its own time box); this only bounds a hook that
    /// could not even start.
    pub timeout: u64,
    /// The file's name in the runtime directory.
    pub file: &'static str,
    pub pointer: Pointer,
    /// Flags among the agent's arguments with which the tool runs no hooks.
    pub no_hooks_flags: &'static [&'static str],
}

impl SettingsDoor {
    /// The `hooks` object pondlet adds.
    pub fn hooks_document(&self, context: &Context) -> Result<Value, String> {
        let mut hooks = Map::new();
        for event in self.events {
            let command = command_line(&context.exe, self.tool, event).ok_or_else(|| {
                format!(
                    "pondlet's own path ({}) has characters a hook command line cannot carry",
                    context.exe.display()
                )
            })?;
            hooks.insert(
                (*event).to_owned(),
                json!([{ "hooks": [{
                    "type": "command",
                    "command": command,
                    "timeout": self.timeout,
                }] }]),
            );
        }
        Ok(Value::Object(hooks))
    }

    /// Writes the file and points the launch at it.
    pub fn install(&self, planned: &mut Planned, context: &Context) -> Result<(), String> {
        let args = agent_args(planned);
        if let Some(flag) = args
            .iter()
            .find(|arg| self.no_hooks_flags.contains(&arg.as_str()))
        {
            return Err(format!(
                "{flag} is passed, and the tool runs no hooks with it"
            ));
        }
        match self.pointer {
            Pointer::Flag(flag) => self.install_flag(flag, planned, context),
            Pointer::SystemFile {
                var,
                defaults_var,
                system,
            } => self.install_env(var, defaults_var, system, planned, context),
        }
    }

    fn install_flag(
        &self,
        flag: &str,
        planned: &mut Planned,
        context: &Context,
    ) -> Result<(), String> {
        let theirs = find_flag(agent_args(planned), flag);
        let mut document = match &theirs {
            Some(found) => read_theirs(&found.value, &planned.launch.cwd, flag)?,
            None => json!({}),
        };
        merge_hooks(&mut document, &self.hooks_document(context)?, flag)?;
        let path = self.write(&document, context)?;
        let argv = &mut planned.launch.argv;
        match theirs {
            Some(found) => {
                let at = planned.args_at + found.at;
                argv.splice(at..at + found.len, [flag.to_owned(), path]);
            }
            None => {
                let at = planned.args_at.min(argv.len());
                argv.splice(at..at, [flag.to_owned(), path]);
            }
        }
        Ok(())
    }

    fn install_env(
        &self,
        var: &str,
        defaults_var: &str,
        system: fn() -> Option<(PathBuf, PathBuf)>,
        planned: &mut Planned,
        context: &Context,
    ) -> Result<(), String> {
        let launch_env = |name: &str| {
            planned
                .launch
                .env
                .iter()
                .rev()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        };
        let platform = system();
        // The file the tool would read without us: the variable already set
        // (by the launch or the daemon's environment), else the platform's.
        let current = launch_env(var)
            .or_else(|| (context.env)(var))
            .map(PathBuf::from)
            .or_else(|| platform.as_ref().map(|(file, _)| file.clone()));
        // Keep the real defaults: the tool would otherwise look for them
        // beside our file.
        let defaults = launch_env(defaults_var)
            .or_else(|| (context.env)(defaults_var))
            .or_else(|| platform.map(|(_, defaults)| defaults.to_string_lossy().into_owned()));
        let mut document = match &current {
            Some(file) if file.exists() => read_file(file, var)?,
            _ => json!({}),
        };
        merge_hooks(&mut document, &self.hooks_document(context)?, var)?;
        let path = self.write(&document, context)?;
        let env = &mut planned.launch.env;
        env.retain(|(key, _)| key != var);
        env.push((var.to_owned(), path));
        if let Some(defaults) = defaults {
            env.retain(|(key, _)| key != defaults_var);
            env.push((defaults_var.to_owned(), defaults));
        }
        Ok(())
    }

    fn write(&self, document: &Value, context: &Context) -> Result<String, String> {
        let bytes = serde_json::to_vec_pretty(document).map_err(|error| error.to_string())?;
        let path = write_file(context, self.file, &bytes)?;
        Ok(path.to_string_lossy().into_owned())
    }
}

/// A flag among the agent's arguments: where, how many words, what value.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    at: usize,
    len: usize,
    value: String,
}

/// The last `<flag> <value>` or `<flag>=<value>` (the tools honour the
/// last one).
fn find_flag(args: &[String], flag: &str) -> Option<Found> {
    let prefix = format!("{flag}=");
    let mut found = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == flag {
            found = Some(Found {
                at: index,
                len: if index + 1 < args.len() { 2 } else { 1 },
                value: args.get(index + 1).cloned().unwrap_or_default(),
            });
            index += 2;
            continue;
        }
        if let Some(value) = arg.strip_prefix(&prefix) {
            found = Some(Found {
                at: index,
                len: 1,
                value: value.to_owned(),
            });
        }
        index += 1;
    }
    found
}

fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// The user's own flag value: inline JSON, or a file relative to the
/// agent's directory. Read, never written.
fn read_theirs(value: &str, cwd: &Path, flag: &str) -> Result<Value, String> {
    let text = without_bom(value);
    if text.trim_start().starts_with('{') {
        return match serde_json::from_str::<Value>(text) {
            Ok(parsed) if parsed.is_object() => Ok(parsed),
            Ok(_) => Err(leave(flag, "is not a JSON object")),
            Err(error) => Err(leave(flag, &format!("is not JSON ({error})"))),
        };
    }
    if text.trim().is_empty() {
        return Err(leave(flag, "names nothing"));
    }
    read_file(&cwd.join(text), flag)
}

fn read_file(path: &Path, what: &str) -> Result<Value, String> {
    let raw = std::fs::read_to_string(path).map_err(|error| {
        leave(
            what,
            &format!("{} cannot be read ({error})", path.display()),
        )
    })?;
    match serde_json::from_str::<Value>(without_bom(&raw)) {
        Ok(parsed) if parsed.is_object() => Ok(parsed),
        Ok(_) => Err(leave(
            what,
            &format!("{} is not a JSON object", path.display()),
        )),
        Err(error) => Err(leave(
            what,
            &format!("{} is not JSON ({error})", path.display()),
        )),
    }
}

fn leave(what: &str, why: &str) -> String {
    format!("your own {what} {why}; it is left as it is, without pondlet's hooks")
}

/// Adds each of `ours`' event groups after the document's own.
fn merge_hooks(document: &mut Value, ours: &Value, what: &str) -> Result<(), String> {
    let object = document
        .as_object_mut()
        .ok_or_else(|| leave(what, "is not a JSON object"))?;
    let hooks = object
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(hooks) = hooks.as_object_mut() else {
        return Err(leave(what, "has a `hooks` that is not an object"));
    };
    for (event, groups) in ours.as_object().into_iter().flatten() {
        let list = hooks
            .entry(event.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(list) = list.as_array_mut() else {
            return Err(leave(
                what,
                &format!("has hooks.{event} that is not a list"),
            ));
        };
        list.extend(groups.as_array().into_iter().flatten().cloned());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pondlet_core::Launch;

    pub fn exe() -> &'static str {
        if cfg!(windows) {
            r"C:\bin\pondlet.exe"
        } else {
            "/bin/pondlet"
        }
    }

    pub fn quoted() -> &'static str {
        if cfg!(windows) {
            "\"C:/bin/pondlet.exe\""
        } else {
            "'/bin/pondlet'"
        }
    }

    pub fn context(dir: &Path) -> Context {
        let mut context = Context::new(PathBuf::from(exe()), dir.to_owned());
        context.env = std::sync::Arc::new(|_| None);
        context
    }

    pub fn planned(tool: &str, argv: &[&str], args_at: usize, cwd: &Path) -> Planned {
        Planned {
            launch: Launch {
                argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
                env: Vec::new(),
                cwd: cwd.to_owned(),
            },
            tool: Some(tool.to_owned()),
            args_at,
            via: None,
        }
    }

    pub fn written(dir: &Path, file: &str) -> Value {
        serde_json::from_str(&std::fs::read_to_string(dir.join(file)).unwrap()).unwrap()
    }

    /// The document a door writes with nothing of the user's to merge.
    pub fn expected(door: &SettingsDoor) -> Value {
        let mut hooks = Map::new();
        for event in door.events {
            hooks.insert(
                (*event).to_owned(),
                json!([{ "hooks": [{
                    "type": "command",
                    "command": format!("{} hook {} {event}", quoted(), door.tool),
                    "timeout": door.timeout,
                }] }]),
            );
        }
        json!({ "hooks": hooks })
    }

    #[test]
    fn find_flag_takes_the_last_one_in_either_form() {
        let args: Vec<String> = ["--settings", "a", "-x", "--settings=b"]
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect();
        assert_eq!(
            find_flag(&args, "--settings"),
            Some(Found {
                at: 3,
                len: 1,
                value: "b".to_owned()
            })
        );
        assert_eq!(find_flag(&args[..2], "--settings").unwrap().len, 2);
        assert_eq!(find_flag(&args[..1], "--settings").unwrap().len, 1);
    }
}
