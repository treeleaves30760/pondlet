//! Small, process-safe advisory locks.
//!
//! The lock file is deliberately never removed: unlinking it would let a new
//! caller lock a different inode while another caller still owns the old one.
//! The lock is released when the [`FileLock`] is dropped, and by the OS when
//! the holding process dies, so a crash never leaves a stale lock behind.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const RETRY_INTERVAL: Duration = Duration::from_millis(25);

/// Why a lock was not taken.
#[derive(Debug)]
pub enum LockError {
    /// Another holder kept the lock for the whole timeout. The one failure a
    /// caller may report as "busy, try again".
    Timeout { path: PathBuf },
    /// Anything else: a directory that cannot be created, a planted link, an
    /// OS error from the lock call itself.
    Io { path: PathBuf, error: io::Error },
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout { path } => write!(f, "timed out waiting for lock {}", path.display()),
            Self::Io { path, error } => write!(f, "could not lock {}: {error}", path.display()),
        }
    }
}

impl std::error::Error for LockError {}

#[derive(Debug)]
pub struct FileLock {
    file: File,
}

impl FileLock {
    /// Takes the lock at `path`, waiting up to 30 seconds for another holder.
    pub fn acquire(path: &Path) -> Result<Self, LockError> {
        Self::acquire_timeout(path, DEFAULT_TIMEOUT)
    }

    pub fn acquire_timeout(path: &Path, timeout: Duration) -> Result<Self, LockError> {
        let io_err = |error: io::Error| LockError::Io {
            path: path.to_owned(),
            error,
        };
        let parent = path
            .parent()
            .ok_or_else(|| io_err(io::Error::other("lock path has no parent directory")))?;
        fs::create_dir_all(parent).map_err(io_err)?;
        // Resolve the directory, not the leaf: a planted lock-file symlink is
        // rejected rather than followed to an unrelated lock.
        let parent = fs::canonicalize(parent).map_err(io_err)?;
        let name = path
            .file_name()
            .ok_or_else(|| io_err(io::Error::other("lock path has no file name")))?;
        let path = parent.join(name);
        let io_err = |error: io::Error| LockError::Io {
            path: path.clone(),
            error,
        };
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options.open(&path).map_err(io_err)?;
        let metadata = file.metadata().map_err(io_err)?;
        if !metadata.is_file() {
            return Err(io_err(io::Error::other("lock is not a regular file")));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(io_err(io::Error::other("lock is a reparse point")));
            }
        }
        let started = Instant::now();
        loop {
            match try_lock(&file) {
                Ok(true) => return Ok(Self { file }),
                Ok(false) if started.elapsed() < timeout => {
                    thread::sleep(RETRY_INTERVAL.min(timeout.saturating_sub(started.elapsed())));
                }
                Ok(false) => return Err(LockError::Timeout { path }),
                Err(error) => return Err(io_err(error)),
            }
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // Closing the file also releases the OS lock, even after a crash.
        let _ = unlock(&self.file);
    }
}

#[cfg(unix)]
fn try_lock(file: &File) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor belongs to `file` and remains open for the call.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    ) {
        Ok(false)
    } else {
        Err(error)
    }
}

#[cfg(unix)]
fn unlock(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor belongs to `file` and remains open for the call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn try_lock(file: &File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::LockFile;
    // LockFile is nonblocking and needs no OVERLAPPED.
    // SAFETY: the handle belongs to `file`; locking a single byte is valid even
    // for an empty file and does not change its contents.
    if unsafe { LockFile(file.as_raw_handle(), 0, 0, 1, 0) } != 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        Ok(false)
    } else {
        Err(error)
    }
}

#[cfg(windows)]
fn unlock(file: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::UnlockFile;
    // SAFETY: this is the same live handle and range `try_lock` used.
    if unsafe { UnlockFile(file.as_raw_handle(), 0, 0, 1, 0) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_contention_is_bounded_and_drop_releases_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transaction.lock");
        let first = FileLock::acquire(&path).unwrap();
        let error = FileLock::acquire_timeout(&path, Duration::from_millis(30)).unwrap_err();
        assert!(error.to_string().contains("timed out"), "{error}");
        assert!(matches!(error, LockError::Timeout { .. }));
        drop(first);
        FileLock::acquire_timeout(&path, Duration::ZERO).unwrap();
        assert!(path.is_file());
    }

    #[test]
    fn only_contention_is_a_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a-file");
        fs::write(&file, b"").unwrap();
        // The lock's directory would have to be created under a regular file.
        let error = FileLock::acquire_timeout(&file.join("x.lock"), Duration::ZERO).unwrap_err();
        assert!(matches!(error, LockError::Io { .. }), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn planted_lock_symlinks_are_rejected() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        fs::write(&victim, b"unchanged").unwrap();
        let lock = dir.path().join("lock");
        symlink(&victim, &lock).unwrap();
        assert!(FileLock::acquire(&lock).is_err());
        assert_eq!(fs::read(victim).unwrap(), b"unchanged");
    }
}
