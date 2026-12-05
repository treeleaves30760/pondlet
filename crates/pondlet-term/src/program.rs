//! *(Windows)* Finding the program a terminal starts, the way a shell finds
//! it, and starting a batch file safely.
//!
//! `portable-pty` looks for `argv[0]` in each `PATH` folder by its bare name
//! first, so a folder holding both `codex` (an extensionless script, as `npm`
//! and `mise` install next to the real program) and `codex.exe` gives it the
//! script, which `CreateProcessW` cannot start ("%1 is not a valid Win32
//! application"). [`resolve`] searches instead as `cmd.exe` does: each `PATH`
//! folder in order, the name with each `PATHEXT` extension in order (default
//! `.COM;.EXE;.BAT;.CMD`), and a file without one of those extensions is never
//! taken - unless the name was given with a path, which is taken as given.
//! The `PATH` and `PATHEXT` are the ones the program will be started with.
//! Nothing is started to search: it is a look at the file system.
//!
//! A `.bat` or `.cmd` file is run by the command interpreter, which parses its
//! command line by rules of its own (`&`, `|`, `%`, `^`...), not those of the
//! quoting `portable-pty` applies (the C runtime's). [`batch_line`] quotes the
//! arguments as Rust's standard library does for a batch file since the
//! 2024 fix (CVE-2024-24576): every argument with anything but a small set of
//! safe characters is put in double quotes, `"` is doubled, and an argument
//! that would end the line (`CR`, `LF`) is refused. The line does not go on
//! `cmd.exe`'s own command line, where `%` would be expanded: it is handed
//! over in an environment variable that `cmd.exe` expands once, in its first
//! pass - text that expansion puts in is not expanded again, and special
//! characters in it are still read under the quotes (see [`BATCH_LINE`]).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The extensions tried when `PATHEXT` is not set.
pub const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// The longest command line `cmd.exe` accepts, in UTF-16 units.
const CMD_LINE_MAX: usize = 8191;

/// The variable that carries a batch file's command line to `cmd.exe`
/// (`PONDLET_BATCH_LINE`); `cmd.exe` removes it before it runs the line, so
/// the program does not inherit it.
pub fn batch_line_var() -> String {
    pondlet_core::env_var("BATCH_LINE")
}

/// What was found for a program name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// A program `CreateProcessW` starts by itself.
    Direct(PathBuf),
    /// A `.bat` or `.cmd` file: started by the command interpreter.
    Batch(PathBuf),
}

/// The value of `name` in the environment a program is started with: the
/// last of `overrides` with that name (matched whatever its case, as Windows
/// does), else this process's own.
pub fn lookup(overrides: &[(String, String)], name: &str) -> Option<OsString> {
    overrides
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| OsString::from(value))
        .or_else(|| std::env::var_os(name))
}

/// `PATHEXT`'s extensions, in order and in lower case, each with its dot.
fn extensions(pathext: Option<&OsStr>) -> Vec<String> {
    let value = pathext
        .map(|value| value.to_string_lossy().into_owned())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_PATHEXT.to_owned());
    let mut found: Vec<String> = Vec::new();
    for ext in value.split(';').map(str::trim) {
        if ext.len() < 2 || !ext.starts_with('.') {
            continue;
        }
        let ext = ext.to_ascii_lowercase();
        if !found.contains(&ext) {
            found.push(ext);
        }
    }
    found
}

/// The extension of a file name, lower case with its dot (`""` for none).
fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default()
}

fn classify(path: PathBuf) -> Result<Found, String> {
    match extension_of(&path).as_str() {
        ".bat" | ".cmd" => Ok(Found::Batch(path)),
        ".exe" | ".com" => Ok(Found::Direct(path)),
        other => Err(format!(
            "the first match is {}, a {other} file, which is not a program Windows can start \
             by itself; name its interpreter first in `run`",
            path.display()
        )),
    }
}

/// Finds `program` as a shell would, in the environment given by `path` and
/// `pathext` (`None`: unset), with `cwd` the folder it will run in.
///
/// - With a path (`\`, `/` or `:` in it): that file, relative to `cwd`; if
///   there is none, that name with each extension. Taken as given: whatever
///   its extension, it is what is started.
/// - A bare name: each `PATH` folder in order; in each, the name itself when
///   its extension is one of `PATHEXT`'s, else the name with each extension
///   in `PATHEXT`'s order. A file without such an extension is never taken.
///
/// A match that is neither `.exe`/`.com` nor `.bat`/`.cmd` (another
/// `PATHEXT` entry, such as `.JS`) is refused rather than skipped: a shell
/// would run it, so the next match is not what the person meant either.
pub fn resolve(
    program: &str,
    cwd: &Path,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> Result<Found, String> {
    let exts = extensions(pathext);
    let given = Path::new(program);
    let tried = |name: &str| {
        exts.iter()
            .map(|ext| format!("{name}{}", ext.to_ascii_uppercase()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if program.contains(['\\', '/', ':']) {
        let full = if given.is_absolute() {
            given.to_path_buf()
        } else {
            cwd.join(given)
        };
        if full.is_file() {
            return Ok(match extension_of(&full).as_str() {
                ".bat" | ".cmd" => Found::Batch(full),
                _ => Found::Direct(full),
            });
        }
        for ext in &exts {
            let mut candidate = full.clone().into_os_string();
            candidate.push(ext);
            let candidate = PathBuf::from(candidate);
            if candidate.is_file() {
                return classify(candidate);
            }
        }
        return Err(format!(
            "there is no file {} (nor {})",
            full.display(),
            tried(&full.display().to_string())
        ));
    }

    let named_ext = extension_of(given);
    let exact = !named_ext.is_empty() && exts.contains(&named_ext);
    let folders: Vec<PathBuf> = path
        .map(|path| {
            std::env::split_paths(path)
                .filter(|dir| !dir.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default();
    for dir in &folders {
        let dir = cwd.join(dir);
        if exact {
            let candidate = dir.join(program);
            if candidate.is_file() {
                return classify(candidate);
            }
            continue;
        }
        for ext in &exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                return classify(candidate);
            }
        }
    }
    let looked_for = if exact {
        program.to_owned()
    } else {
        tried(program)
    };
    if folders.is_empty() {
        return Err(format!(
            "it is not on PATH: PATH is empty, so {looked_for} was looked for nowhere"
        ));
    }
    Err(format!(
        "it is not on PATH: looked for {looked_for} in each of {} folders: {}",
        folders.len(),
        folders
            .iter()
            .map(|dir| dir.display().to_string())
            .collect::<Vec<_>>()
            .join("; ")
    ))
}

/// The command line `cmd.exe` runs for a batch file: the script, quoted, and
/// each argument quoted as Rust's standard library quotes it for a batch
/// file (see the module). `Err` for what cannot be passed safely: an
/// argument with a line break or a NUL, a script name with `"`, a line too
/// long for `cmd.exe`.
pub fn batch_line(script: &Path, args: &[String]) -> Result<String, String> {
    let script = script.to_string_lossy();
    if script.contains('"') || script.ends_with('\\') {
        return Err(format!("{script} is not a file name a batch file can have"));
    }
    let mut line = format!("\"{script}\"");
    for arg in args {
        if arg.contains(['\r', '\n', '\0']) {
            return Err(format!(
                "the argument {arg:?} has a line break or a NUL, which a batch file cannot \
                 receive intact; start the program it runs directly in `run`"
            ));
        }
        line.push(' ');
        push_batch_arg(&mut line, arg);
    }
    // `set NAME=& ` and the program run before it are in the line too.
    if line.encode_utf16().count() + batch_line_var().len() + 16 > CMD_LINE_MAX {
        return Err(format!(
            "the command line is longer than the {CMD_LINE_MAX} characters cmd.exe accepts \
             for a batch file"
        ));
    }
    Ok(line)
}

/// One argument, as `std` quotes it for a batch file: quoted unless every
/// character is ASCII alphanumeric or one of `#$*+-./:?@\_`; a `"` is doubled
/// (after doubling the backslashes before it, for the program the batch file
/// may pass it on to); backslashes before the closing quote are doubled.
fn push_batch_arg(line: &mut String, arg: &str) {
    const UNQUOTED: &str = r"#$*+-./:?@\_";
    let quote = arg.is_empty()
        || arg.ends_with('\\')
        || arg.chars().any(|c| {
            (c.is_ascii() && !(c.is_ascii_alphanumeric() || UNQUOTED.contains(c))) || c.is_control()
        });
    if quote {
        line.push('"');
    }
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            backslashes += 1;
        } else {
            if c == '"' {
                line.extend(std::iter::repeat_n('\\', backslashes));
                line.push('"');
            }
            backslashes = 0;
        }
        line.push(c);
    }
    if quote {
        line.extend(std::iter::repeat_n('\\', backslashes));
        line.push('"');
    }
}

/// `cmd.exe`, from the system folder (not from `PATH` or `ComSpec`, which
/// the environment could point anywhere).
pub fn command_interpreter() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = vec![0_u16; 512];
    // SAFETY: the buffer is valid for its length; the call writes at most
    // that many units and returns how many it wrote (0 on failure).
    let written = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    let written = written as usize;
    let dir = if written == 0 || written >= buffer.len() {
        PathBuf::from(r"C:\Windows\System32")
    } else {
        PathBuf::from(OsString::from_wide(&buffer[..written]))
    };
    dir.join("cmd.exe")
}

/// The argument vector that runs a batch file through `cmd.exe`, the line
/// itself going in [`batch_line_var`]: `cmd.exe /d /e:ON /v:OFF /c set
/// NAME=& %NAME%`. `/d` skips `AutoRun`, `/v:OFF` keeps `!` literal; every
/// word here is free of spaces and quotes, so `portable-pty` passes it on
/// unchanged. In its first pass `cmd.exe` replaces `%NAME%` with the line;
/// then it clears the variable and runs the line.
pub fn batch_argv(interpreter: &Path) -> Vec<String> {
    let var = batch_line_var();
    vec![
        interpreter.to_string_lossy().into_owned(),
        "/d".to_owned(),
        "/e:ON".to_owned(),
        "/v:OFF".to_owned(),
        "/c".to_owned(),
        "set".to_owned(),
        format!("{var}=&"),
        format!("%{var}%"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(args: &[&str]) -> String {
        batch_line(
            Path::new(r"C:\t\tool.cmd"),
            &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn batch_arguments_are_quoted_as_std_quotes_them() {
        assert_eq!(line(&[]), r#""C:\t\tool.cmd""#);
        assert_eq!(
            line(&["plain", "-c", "a.b"]),
            r#""C:\t\tool.cmd" plain -c a.b"#
        );
        assert_eq!(line(&["a b"]), r#""C:\t\tool.cmd" "a b""#);
        assert_eq!(
            line(&["x&y", "50%", "!v!"]),
            r#""C:\t\tool.cmd" "x&y" "50%" "!v!""#
        );
        assert_eq!(line(&["say \"hi\""]), r#""C:\t\tool.cmd" "say ""hi""""#);
        assert_eq!(line(&[r"a\"]), r#""C:\t\tool.cmd" "a\\""#);
        assert_eq!(line(&[""]), r#""C:\t\tool.cmd" """#);
        assert_eq!(line(&["^|<>"]), r#""C:\t\tool.cmd" "^|<>""#);
    }

    #[test]
    fn what_a_batch_file_cannot_receive_is_refused() {
        let script = Path::new(r"C:\t\tool.cmd");
        assert!(batch_line(script, &["a\nb".to_owned()]).is_err());
        assert!(batch_line(script, &["a\rb".to_owned()]).is_err());
        assert!(batch_line(script, &["x".repeat(9000)]).is_err());
    }

    #[test]
    fn the_interpreter_argv_has_nothing_to_quote() {
        for word in batch_argv(Path::new(r"C:\Windows\System32\cmd.exe")) {
            assert!(!word.contains([' ', '"', '\t']), "{word}");
        }
    }

    #[test]
    fn pathext_is_read_in_order_and_defaults() {
        assert_eq!(extensions(None), [".com", ".exe", ".bat", ".cmd"]);
        assert_eq!(
            extensions(Some(OsStr::new(".CMD;;.Exe;bad;.CMD"))),
            [".cmd", ".exe"]
        );
        assert_eq!(extensions(Some(OsStr::new(""))).len(), 4);
    }

    mod search {
        use super::*;

        fn folder(files: &[&str]) -> tempfile::TempDir {
            let dir = tempfile::tempdir().unwrap();
            for file in files {
                std::fs::write(dir.path().join(file), b"x").unwrap();
            }
            dir
        }

        fn path_of(dirs: &[&Path]) -> OsString {
            std::env::join_paths(dirs).unwrap()
        }

        #[test]
        fn an_extensionless_file_is_passed_over_for_the_program() {
            let dir = folder(&["tool", "tool.exe"]);
            let path = path_of(&[dir.path()]);
            assert_eq!(
                resolve("tool", dir.path(), Some(&path), None).unwrap(),
                Found::Direct(dir.path().join("tool.exe"))
            );
        }

        #[test]
        fn only_an_extensionless_file_is_not_found() {
            let dir = folder(&["tool"]);
            let path = path_of(&[dir.path()]);
            let error = resolve("tool", dir.path(), Some(&path), None).unwrap_err();
            assert!(error.contains("tool.EXE"), "{error}");
            assert!(error.contains(&dir.path().display().to_string()), "{error}");
        }

        #[test]
        fn folders_come_before_extensions_and_pathext_order_is_kept() {
            let first = folder(&["tool.cmd"]);
            let second = folder(&["tool.exe"]);
            let path = path_of(&[first.path(), second.path()]);
            assert_eq!(
                resolve("tool", first.path(), Some(&path), None).unwrap(),
                Found::Batch(first.path().join("tool.cmd"))
            );
            let both = folder(&["tool.exe", "tool.cmd"]);
            let path = path_of(&[both.path()]);
            assert_eq!(
                resolve("tool", both.path(), Some(&path), None).unwrap(),
                Found::Direct(both.path().join("tool.exe"))
            );
            assert_eq!(
                resolve(
                    "tool",
                    both.path(),
                    Some(&path),
                    Some(OsStr::new(".CMD;.EXE"))
                )
                .unwrap(),
                Found::Batch(both.path().join("tool.cmd"))
            );
        }

        #[test]
        fn a_name_with_its_extension_is_looked_for_as_it_is() {
            let dir = folder(&["tool", "tool.exe", "tool.exe.cmd"]);
            let path = path_of(&[dir.path()]);
            assert_eq!(
                resolve("tool.exe", dir.path(), Some(&path), None).unwrap(),
                Found::Direct(dir.path().join("tool.exe"))
            );
        }

        #[test]
        fn a_name_with_a_path_is_taken_as_given() {
            let dir = folder(&["tool", "tool.exe", "other.cmd"]);
            let given = dir.path().join("tool");
            assert_eq!(
                resolve(&given.to_string_lossy(), dir.path(), None, None).unwrap(),
                Found::Direct(given)
            );
            // Relative to the folder the program runs in.
            assert_eq!(
                resolve(r".\other", dir.path(), None, None).unwrap(),
                Found::Batch(dir.path().join(r".\other.cmd"))
            );
            assert!(resolve(r".\missing", dir.path(), None, None).is_err());
        }

        #[test]
        fn another_pathext_match_is_refused_not_skipped() {
            let first = folder(&["tool.js"]);
            let second = folder(&["tool.exe"]);
            let path = path_of(&[first.path(), second.path()]);
            let error = resolve(
                "tool",
                first.path(),
                Some(&path),
                Some(OsStr::new(".JS;.EXE")),
            )
            .unwrap_err();
            assert!(error.contains("tool.js"), "{error}");
        }

        #[test]
        fn an_empty_path_says_so() {
            let dir = folder(&[]);
            let error = resolve("tool", dir.path(), None, None).unwrap_err();
            assert!(error.contains("PATH is empty"), "{error}");
        }
    }
}
