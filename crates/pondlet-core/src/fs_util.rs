//! Writing a file so that a reader sees either the old contents or the new,
//! never half of either; and the config directory, kept the user's alone.
//!
//! *(Unix)* "Your OS account is the boundary" (design 5.3): the config
//! directory is `0700` and every file written here `0600`, since mail, run
//! logs (the brain's prompts), the board and the daemon's log are the
//! user's. Windows is unchanged: the files inherit the user profile's ACL.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Writes `bytes` to `path` through a temp file beside it and a rename.
///
/// The temp name is the predictable `.<name>.tmp`: callers write under a lock
/// (`file_lock`), so two writers never share it, and a crashed write leaves a
/// file a person can recover by hand. *(Unix)* The file is `0600`.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other(format!("{} has no parent directory", path.display())))?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other(format!("{} has no UTF-8 file name", path.display())))?;
    let temp = parent.join(format!(".{file_name}.tmp"));

    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);

    // `rename` replaces an existing file on every supported platform - on
    // Windows through `MOVEFILE_REPLACE_EXISTING` - so no remove comes first:
    // it would only open a moment with no file at `path`.
    rename_replacing(&temp, path)
}

/// Creates the config directory `dir` if need be and makes sure it is the
/// user's alone. *(Unix)* It must belong to this user - one that belongs to
/// someone else is refused, since whoever owns it can read everything in it -
/// and is set to `0700` when its mode is anything else. On Windows it is
/// only created. The error is said for a person, naming the directory.
pub fn private_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let metadata = fs::metadata(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        // SAFETY: a plain query with no arguments.
        let me = unsafe { libc::geteuid() };
        if metadata.uid() != me {
            return Err(format!(
                "{} belongs to another user (uid {}; you are uid {me}), who could read every \
                 message, run log and board in it; {} keeps its state only in a directory of your \
                 own: choose one with --config-dir or {}",
                dir.display(),
                metadata.uid(),
                crate::APP,
                crate::env_var("CONFIG_DIR")
            ));
        }
        if metadata.permissions().mode() & 0o777 != 0o700 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|error| {
                format!("cannot make {} private (mode 0700): {error}", dir.display())
            })?;
        }
    }
    Ok(())
}

/// `fs::rename`, retried briefly on Windows when the target is held open by a
/// reader that did not allow deletion (an editor, a virus scanner). Those
/// holds last milliseconds; giving up at once would fail a write for nothing.
fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    let attempts = if cfg!(windows) { 20 } else { 1 };
    let mut last = None;
    for attempt in 0..attempts {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                last = Some(error);
                if attempt + 1 < attempts {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
            }
            Err(error) => {
                let _ = fs::remove_file(from);
                return Err(error);
            }
        }
    }
    let _ = fs::remove_file(from);
    Err(last.unwrap_or_else(|| io::Error::other("rename failed")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_replaces_an_existing_file_and_leaves_no_temp() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("nested").join("data.json");
        atomic_write(&path, b"first").unwrap();
        atomic_write(&path, b"second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        let strays: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(strays.is_empty(), "left {} temp files", strays.len());
    }

    #[test]
    fn the_config_directory_is_created() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("a").join("config");
        private_dir(&dir).unwrap();
        assert!(dir.is_dir());
        // Again, on one that exists, is fine.
        private_dir(&dir).unwrap();
        let file = temp.path().join("file");
        fs::write(&file, b"x").unwrap();
        let error = private_dir(&file).unwrap_err();
        assert!(error.contains(&file.display().to_string()), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn on_unix_the_tree_is_the_users_alone() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("config");
        private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        // An existing directory of the user's, too open, is tightened.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        let path = dir.join("workspaces").join("mail.jsonl");
        atomic_write(&path, b"x").unwrap();
        assert_eq!(mode(&path), 0o600);
        // A directory that is not the user's is refused (as root, `/` is
        // the user's; then a directory owned by another uid is needed and
        // cannot be made without root, so the check is skipped).
        // SAFETY: a plain query.
        if unsafe { libc::geteuid() } != 0 {
            let error = private_dir(Path::new("/")).unwrap_err();
            assert!(error.contains("belongs to another user"), "{error}");
        }
    }

    #[test]
    fn a_reader_holding_the_file_does_not_block_the_write() {
        // std opens files with FILE_SHARE_DELETE on Windows, so a reader of
        // the old contents does not stop the replace.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("data.json");
        atomic_write(&path, b"old").unwrap();
        let reader = fs::File::open(&path).unwrap();
        atomic_write(&path, b"new").unwrap();
        drop(reader);
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }
}
