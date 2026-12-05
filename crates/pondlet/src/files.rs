//! The daemon's files under the config directory, and its log.
//!
//! - `<config>/serve.json` - the state file: who is serving, where, since
//!   when. Written once the endpoint listens; removed when the daemon exits.
//!   Liveness is never read from it (a reused pid must not read as running):
//!   it says what to clean up when nothing answers on the endpoint.
//! - `<config>/serve.log` - the daemon's log, rotated to `serve.log.1` at
//!   1 MiB.
//! - `<config>/run/serve.lock` - held by the daemon for its life, so two
//!   daemons for one config directory cannot both start.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Sender, SyncSender, TrySendError};

use serde::{Deserialize, Serialize};

pub const LOG_LIMIT: u64 = 1024 * 1024;

pub fn state_file(config_dir: &Path) -> PathBuf {
    config_dir.join("serve.json")
}

pub fn log_file(config_dir: &Path) -> PathBuf {
    config_dir.join("serve.log")
}

pub fn lock_file(config_dir: &Path) -> PathBuf {
    config_dir.join("run").join("serve.lock")
}

/// What the state file holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeState {
    pub pid: u32,
    pub endpoint: String,
    pub version: String,
    pub log: String,
    pub started_at_ms: u64,
    pub on_demand: bool,
}

pub fn read_state(config_dir: &Path) -> Option<ServeState> {
    let text = std::fs::read_to_string(state_file(config_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_state(config_dir: &Path, state: &ServeState) -> io::Result<()> {
    let text = serde_json::to_vec_pretty(state).map_err(io::Error::other)?;
    pondlet_core::fs_util::atomic_write(&state_file(config_dir), &text)
}

/// The last `lines` lines of the log (and of its rotated predecessor, when
/// the current file is shorter).
pub fn log_tail(config_dir: &Path, lines: usize) -> Vec<String> {
    let read = |path: &Path| -> Vec<String> {
        File::open(path)
            .map(|file| {
                io::BufReader::new(file)
                    .lines()
                    .map_while(Result::ok)
                    .collect()
            })
            .unwrap_or_default()
    };
    let current = log_file(config_dir);
    let mut all = read(&current);
    if all.len() < lines {
        let mut rotated = current.into_os_string();
        rotated.push(".1");
        let mut older = read(Path::new(&rotated));
        older.append(&mut all);
        all = older;
    }
    let skip = all.len().saturating_sub(lines);
    all.split_off(skip)
}

/// How many lines a `serve logs -f` follower may fall behind before lines
/// are skipped for it (and it is told how many, once it reads again).
pub const FOLLOW_QUEUE: usize = 1024;

/// One follower of the log.
enum Follower {
    /// Drains its queue itself and lets a slow reader go (the page).
    Unbounded(Sender<String>),
    /// At most [`FOLLOW_QUEUE`] lines queued; past that, lines are counted
    /// as skipped instead of kept.
    Bounded {
        sender: SyncSender<String>,
        skipped: u64,
    },
}

impl Follower {
    /// Hands over one line. `false` once the follower is gone.
    fn offer(&mut self, line: &str) -> bool {
        match self {
            Self::Unbounded(sender) => sender.send(line.to_owned()).is_ok(),
            Self::Bounded { sender, skipped } => {
                if *skipped > 0 {
                    let marker = format!(
                        "{} [{}] ({skipped} log line(s) skipped: this follower fell more than \
                         {FOLLOW_QUEUE} lines behind)",
                        stamp(),
                        std::process::id()
                    );
                    match sender.try_send(marker) {
                        Ok(()) => *skipped = 0,
                        Err(TrySendError::Full(_)) => {
                            *skipped += 1;
                            return true;
                        }
                        Err(TrySendError::Disconnected(_)) => return false,
                    }
                }
                match sender.try_send(line.to_owned()) {
                    Ok(()) => true,
                    Err(TrySendError::Full(_)) => {
                        *skipped += 1;
                        true
                    }
                    Err(TrySendError::Disconnected(_)) => false,
                }
            }
        }
    }
}

/// The daemon's log: a file, and whoever follows it (`serve logs -f`).
pub struct Logger {
    path: PathBuf,
    file: Mutex<Option<File>>,
    followers: Mutex<Vec<(u64, Follower)>>,
}

impl Logger {
    pub fn open(config_dir: &Path) -> Self {
        let path = log_file(config_dir);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok();
        Self {
            path,
            file: Mutex::new(file),
            followers: Mutex::new(Vec::new()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes one line, stamped, and hands it to every follower.
    pub fn line(&self, text: &str) {
        let line = format!("{} [{}] {text}", stamp(), std::process::id());
        if let Ok(mut file) = self.file.lock() {
            let rotate = file
                .as_ref()
                .and_then(|file| file.metadata().ok())
                .is_some_and(|metadata| metadata.len() >= LOG_LIMIT);
            if rotate {
                *file = None;
                let mut rotated = self.path.clone().into_os_string();
                rotated.push(".1");
                let _ = std::fs::rename(&self.path, PathBuf::from(rotated));
                *file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path)
                    .ok();
            }
            if let Some(file) = file.as_mut() {
                let _ = writeln!(file, "{line}");
            }
        }
        if let Ok(mut followers) = self.followers.lock() {
            followers.retain_mut(|(_, follower)| follower.offer(&line));
        }
    }

    /// A follower that drains its own queue (the page's, which lets a slow
    /// reader go).
    pub fn follow(&self, id: u64, sender: Sender<String>) {
        if let Ok(mut followers) = self.followers.lock() {
            followers.push((id, Follower::Unbounded(sender)));
        }
    }

    /// A follower with a bounded queue: past it, lines are skipped and one
    /// line says how many when there is room again.
    pub fn follow_bounded(&self, id: u64, sender: SyncSender<String>) {
        if let Ok(mut followers) = self.followers.lock() {
            followers.push((id, Follower::Bounded { sender, skipped: 0 }));
        }
    }

    pub fn unfollow(&self, id: u64) {
        if let Ok(mut followers) = self.followers.lock() {
            followers.retain(|(held, _)| *held != id);
        }
    }
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ`, from the clock alone.
pub fn stamp() -> String {
    stamp_at(pondlet_core::now_ms())
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ` for `ms` since the epoch.
pub fn stamp_at(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let (year, month, day) = civil(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        ms % 1000
    )
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_are_right() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_426), (2025, 12, 4));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }

    #[test]
    fn the_log_is_tailed_across_rotation() {
        let temp = tempfile::tempdir().unwrap();
        let logger = Logger::open(temp.path());
        for index in 0..5 {
            logger.line(&format!("line {index}"));
        }
        let tail = log_tail(temp.path(), 2);
        assert_eq!(tail.len(), 2);
        assert!(tail[1].ends_with("line 4"), "{tail:?}");
        let (tx, rx) = std::sync::mpsc::channel();
        logger.follow(1, tx);
        logger.line("followed");
        assert!(rx.recv().unwrap().ends_with("followed"));
        logger.unfollow(1);
    }

    /// A `serve logs -f` that stops reading costs at most its queue: the
    /// lines past it are counted, and said once, in one line, when it reads
    /// again.
    #[test]
    fn a_follower_that_stops_reading_is_bounded() {
        let temp = tempfile::tempdir().unwrap();
        let logger = Logger::open(temp.path());
        let (tx, rx) = std::sync::mpsc::sync_channel(FOLLOW_QUEUE);
        logger.follow_bounded(7, tx);
        for index in 0..FOLLOW_QUEUE * 5 {
            logger.line(&format!("line {index}"));
        }
        let queued: Vec<String> = rx.try_iter().collect();
        assert_eq!(queued.len(), FOLLOW_QUEUE);
        assert!(queued[0].ends_with("line 0"));
        logger.line("after");
        let next: Vec<String> = rx.try_iter().collect();
        assert_eq!(next.len(), 2, "{next:?}");
        assert!(
            next[0].ends_with(&format!(
                "({} log line(s) skipped: this follower fell more than {FOLLOW_QUEUE} lines behind)",
                FOLLOW_QUEUE * 4
            )),
            "{next:?}"
        );
        assert!(next[1].ends_with("after"));
        // A follower that is gone is dropped at the next line.
        drop(rx);
        logger.line("nobody");
        assert!(logger.followers.lock().unwrap().is_empty());
    }
}
