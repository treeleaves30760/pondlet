//! Where things live, and how two spellings of one folder are made equal.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::{APP, env_var};

/// The config directory: `explicit` (`--config-dir`) if given, else the
/// `<APP>_CONFIG_DIR` environment variable, else `%APPDATA%\<APP>` on
/// Windows and `~/.config/<APP>` elsewhere.
///
/// Only resolves the path; nothing is read or created.
pub fn config_dir(explicit: Option<&Path>) -> io::Result<PathBuf> {
    config_dir_with(explicit, |name| std::env::var_os(name))
}

/// [`config_dir`] with the environment supplied by the caller, so a test can
/// resolve it without touching the process environment.
pub fn config_dir_with(
    explicit: Option<&Path>,
    env: impl Fn(&str) -> Option<OsString>,
) -> io::Result<PathBuf> {
    if let Some(explicit) = explicit {
        return Ok(native_separators(explicit));
    }
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    if let Some(dir) = set(&env_var("CONFIG_DIR")) {
        return Ok(native_separators(Path::new(&dir)));
    }
    if cfg!(windows) {
        if let Some(appdata) = set("APPDATA") {
            return Ok(PathBuf::from(appdata).join(APP));
        }
    } else if let Some(home) = set("HOME") {
        return Ok(PathBuf::from(home).join(".config").join(APP));
    }
    Err(io::Error::other(format!(
        "cannot tell where the config directory is; set {} or pass --config-dir",
        env_var("CONFIG_DIR")
    )))
}

/// A path as the user gave it, spelled with the platform's separator: on
/// Windows `C:/tmp/cfg` becomes `C:\tmp\cfg`, so a path joined onto it
/// prints with one kind of slash. Elsewhere it is returned unchanged.
pub fn native_separators(path: &Path) -> PathBuf {
    if cfg!(windows) {
        path.components().collect()
    } else {
        path.to_owned()
    }
}

/// `fs::canonicalize` without the Windows verbatim prefix.
pub fn canonical(path: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(path).map(strip_verbatim)
}

/// A folder's canonical form as a string: symlinks resolved, absolute, and
/// without the `\\?\` prefix Windows' canonicalisation adds - which no user
/// typed, no shell prints, and which would make a path compare unequal to the
/// same folder spelled normally. Fails when `path` is not a directory.
pub fn canonical_dir(path: &Path) -> io::Result<String> {
    let canonical = canonical(path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("{} does not exist on this machine", path.display()),
        )
    })?;
    if !canonical.is_dir() {
        return Err(io::Error::other(format!(
            "{} is not a directory",
            canonical.display()
        )));
    }
    Ok(canonical.to_string_lossy().into_owned())
}

/// Turns `\\?\C:\x` into `C:\x` and `\\?\UNC\host\share` into
/// `\\host\share`. Anything else is returned unchanged.
pub fn strip_verbatim(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        // Only a drive path is safe to unwrap: a verbatim path of any other
        // shape may not mean the same thing without its prefix.
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return PathBuf::from(rest);
        }
    }
    path
}

/// The form two canonical paths are compared in: as they are on unix, and
/// without regard to case on Windows, whose filesystems ignore it too.
pub fn cwd_key(canonical: &str) -> String {
    if cfg!(windows) {
        canonical.to_lowercase()
    } else {
        canonical.to_owned()
    }
}

/// Whether `inner` is `outer` or below it, both canonical, compared the way
/// [`cwd_key`] compares.
pub fn is_within(outer: &Path, inner: &Path) -> bool {
    let key = |path: &Path| PathBuf::from(cwd_key(&path.to_string_lossy()));
    key(inner).starts_with(key(outer))
}

/// `relative` with `.` dropped and `..` applied, or `None` when it is
/// absolute, has a prefix or root, or climbs above its starting point.
/// A purely lexical check: it says where a path written in a file points
/// before anything on disk is consulted.
pub fn normalize_relative(relative: &Path) -> Option<PathBuf> {
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_config_dir_prefers_the_flag_then_the_variable_then_the_platform() {
        let var = env_var("CONFIG_DIR");
        let none = |_: &str| None;
        assert_eq!(
            config_dir_with(Some(Path::new("/flag")), none).unwrap(),
            PathBuf::from("/flag")
        );
        let with_var = |name: &str| (name == var).then(|| OsString::from("/from-env"));
        assert_eq!(
            config_dir_with(None, with_var).unwrap(),
            PathBuf::from("/from-env")
        );
        let platform = |name: &str| match name {
            "APPDATA" => Some(OsString::from(r"C:\Users\u\AppData\Roaming")),
            "HOME" => Some(OsString::from("/home/u")),
            _ => None,
        };
        let expected = if cfg!(windows) {
            PathBuf::from(r"C:\Users\u\AppData\Roaming").join(APP)
        } else {
            PathBuf::from("/home/u/.config").join(APP)
        };
        assert_eq!(config_dir_with(None, platform).unwrap(), expected);
        // An empty variable counts as unset.
        let empty = |_: &str| Some(OsString::new());
        assert!(config_dir_with(None, empty).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_config_dir_given_with_forward_slashes_prints_with_one_kind() {
        let var = env_var("CONFIG_DIR");
        let with_var = |name: &str| (name == var).then(|| OsString::from("C:/tmp/cfg"));
        let dir = config_dir_with(None, with_var).unwrap();
        assert_eq!(dir.join("mods").display().to_string(), r"C:\tmp\cfg\mods");
        let flag = config_dir_with(Some(Path::new("D:/x/y/")), |_| None).unwrap();
        assert_eq!(flag.join("z").display().to_string(), r"D:\x\y\z");
        assert_eq!(
            native_separators(Path::new("//host/share/a")),
            PathBuf::from(r"\\host\share\a")
        );
    }

    #[test]
    fn the_verbatim_prefix_is_stripped_only_where_it_is_safe() {
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\C:\Users\x")),
            PathBuf::from(r"C:\Users\x")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\UNC\host\share\x")),
            PathBuf::from(r"\\host\share\x")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\Volume{1234}\x")),
            PathBuf::from(r"\\?\Volume{1234}\x")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from("/home/x")),
            PathBuf::from("/home/x")
        );
    }

    #[test]
    fn relative_paths_normalize_and_never_climb_out() {
        assert_eq!(
            normalize_relative(Path::new("./a/../b/.")),
            Some(PathBuf::from("b"))
        );
        assert_eq!(normalize_relative(Path::new(".")), Some(PathBuf::new()));
        assert_eq!(normalize_relative(Path::new("a/../..")), None);
        assert_eq!(normalize_relative(Path::new("../x")), None);
        assert_eq!(normalize_relative(Path::new("/etc")), None);
        #[cfg(windows)]
        {
            assert_eq!(normalize_relative(Path::new(r"C:\x")), None);
            assert_eq!(normalize_relative(Path::new(r"C:x")), None);
            assert_eq!(normalize_relative(Path::new(r"\x")), None);
        }
    }

    #[test]
    fn containment_compares_whole_components() {
        assert!(is_within(Path::new("/a/b"), Path::new("/a/b")));
        assert!(is_within(Path::new("/a/b"), Path::new("/a/b/c")));
        assert!(!is_within(Path::new("/a/b"), Path::new("/a/bc")));
        assert!(!is_within(Path::new("/a/b"), Path::new("/a")));
    }

    #[cfg(windows)]
    #[test]
    fn containment_ignores_case_on_windows() {
        assert!(is_within(Path::new(r"D:\Repo"), Path::new(r"d:\repo\sub")));
    }
}
