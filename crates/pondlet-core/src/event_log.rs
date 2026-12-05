//! `<config>/workspaces/<id>/events.jsonl`: every agent state change in a
//! workspace, one JSON object per line, for the page and for debugging.
//!
//! ```text
//! {"at_ms":1764806400000,"agent":"lead","state":"blocked","source":"report","message":"need the key"}
//! ```
//!
//! Appends happen under `events.lock`, so two writers never interleave
//! within a line. The file is bounded: once it passes [`MAX_LOG`] it is
//! renamed to `events.jsonl.1` (replacing an older one) and a new file is
//! started, so a long-lived workspace keeps at most twice that.
//!
//! A crash or a full disk can leave the last line cut short - in the middle
//! of a multi-byte character, even. Such a line is skipped (and counted:
//! [`JsonlFile::read_counted`]) by every reader, never an error for the
//! whole file; and the next append first ends it with a newline, so the
//! fragment never swallows the record written after it.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::file_lock::FileLock;
use crate::state::{AgentState, Source, StateView};
use crate::store::is_id;

/// Rotation threshold, in bytes.
pub const MAX_LOG: u64 = 1024 * 1024;

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateRecord {
    pub at_ms: u64,
    pub agent: String,
    pub state: AgentState,
    pub source: Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl StateRecord {
    /// The record for `agent` now being in `view`.
    pub fn from_view(agent: &str, view: &StateView) -> Self {
        Self {
            at_ms: view.at_ms.unwrap_or_else(crate::now_ms),
            agent: agent.to_owned(),
            state: view.state,
            source: view.source,
            message: view.message.clone(),
        }
    }
}

/// The log of one workspace.
pub struct EventLog {
    file: JsonlFile,
}

/// An append-only file of JSON lines, written under a sidecar lock and
/// rotated once past a size limit. Shared by the state log and run logs.
#[derive(Debug)]
pub struct JsonlFile {
    path: PathBuf,
    lock: PathBuf,
    limit: u64,
    /// The file's length right after this writer's last append (which
    /// ended in a newline). While the file still has that length nothing
    /// was added since, and its last byte need not be read.
    clean_len: std::sync::Mutex<Option<u64>>,
}

impl EventLog {
    /// The log for `workspace` under `config_dir`. Refuses anything but a
    /// workspace id, so a client-chosen string never becomes a path.
    pub fn open(config_dir: &Path, workspace: &str) -> io::Result<Self> {
        if !is_id(workspace) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("'{workspace}' is not a workspace id"),
            ));
        }
        let dir = config_dir.join("workspaces").join(workspace);
        Ok(Self {
            file: JsonlFile::new(dir.join("events.jsonl"), MAX_LOG),
        })
    }

    /// Lowers the rotation threshold, for tests.
    pub fn with_limit(mut self, limit: u64) -> Self {
        self.file.limit = limit;
        self
    }

    pub fn path(&self) -> &Path {
        &self.file.path
    }

    /// Appends one record as one line.
    pub fn append(&self, record: &StateRecord) -> io::Result<()> {
        self.file.append(record)
    }

    /// Every record in the current file, oldest first.
    pub fn read(&self) -> io::Result<Vec<StateRecord>> {
        self.file.read()
    }
}

impl JsonlFile {
    /// `path`, locked through `<path minus extension>.lock`, rotated to
    /// `<path>.1` past `limit` bytes (`u64::MAX`: never).
    pub fn new(path: PathBuf, limit: u64) -> Self {
        Self {
            lock: path.with_extension("lock"),
            path,
            limit,
            clean_len: std::sync::Mutex::new(None),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one value as one line. A file whose last line was cut short
    /// (it does not end in a newline) has that line ended first, so the
    /// fragment stays a bad line of its own and this record a good one.
    pub fn append<T: Serialize>(&self, value: &T) -> io::Result<()> {
        self.append_len(value).map(|_| ())
    }

    /// [`JsonlFile::append`], and how many bytes it wrote.
    pub fn append_len<T: Serialize>(&self, value: &T) -> io::Result<u64> {
        let mut line = serde_json::to_vec(value).map_err(io::Error::other)?;
        line.push(b'\n');
        let _held = FileLock::acquire(&self.lock).map_err(io::Error::other)?;
        if fs::metadata(&self.path).is_ok_and(|metadata| metadata.len() >= self.limit) {
            let mut rotated = self.path.clone().into_os_string();
            rotated.push(".1");
            fs::rename(&self.path, PathBuf::from(rotated))?;
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            // Only the user reads these files (design 5.3).
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&self.path)?;
        let len = file.metadata()?.len();
        let mut clean_len = self
            .clean_len
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The last byte is read only when the file is not as this writer
        // left it: another writer, a crash, or this writer's first append.
        if len != 0 && *clean_len != Some(len) && !ends_in_newline(&self.path, len)? {
            line.insert(0, b'\n');
        }
        // One write per line: with the lock held and append mode, a reader
        // tailing the file never sees half a line from two writers.
        let written = file.write_all(&line);
        *clean_len = written.is_ok().then_some(len + line.len() as u64);
        written?;
        Ok(line.len() as u64)
    }

    /// Every value in the current file, oldest first. Lines that are not a
    /// record (a torn write after a crash, cut even inside a character) are
    /// skipped.
    pub fn read<T: serde::de::DeserializeOwned>(&self) -> io::Result<Vec<T>> {
        self.read_counted().map(|(records, _)| records)
    }

    /// [`JsonlFile::read`], and how many non-empty lines were skipped
    /// because they are not a record, for the caller to say so.
    pub fn read_counted<T: serde::de::DeserializeOwned>(&self) -> io::Result<(Vec<T>, usize)> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((Vec::new(), 0));
            }
            Err(error) => return Err(error),
        };
        Ok(parse_lines(&bytes))
    }
}

/// Whether the last byte of `path`, `len` (at least 1) bytes long, is a
/// newline.
fn ends_in_newline(path: &Path, len: u64) -> io::Result<bool> {
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(len - 1))?;
    let mut last = [0_u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] == b'\n')
}

/// The records in `bytes`, one per line, and how many non-empty lines are
/// not one. Bytes, not text: a line cut inside a multi-byte character is one
/// bad line, not a reason to give up on the rest.
fn parse_lines<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> (Vec<T>, usize) {
    let mut records = Vec::new();
    let mut skipped = 0;
    for line in bytes.split(|&byte| byte == b'\n') {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice(line) {
            Ok(record) => records.push(record),
            Err(_) => skipped += 1,
        }
    }
    (records, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = "ws-7qk2m9xb";

    fn record(agent: &str, state: AgentState) -> StateRecord {
        StateRecord {
            at_ms: 1_000,
            agent: agent.to_owned(),
            state,
            source: Source::Report,
            message: None,
        }
    }

    #[test]
    fn records_are_one_json_object_per_line_where_the_design_says() {
        let temp = tempfile::tempdir().unwrap();
        let log = EventLog::open(temp.path(), WS).unwrap();
        log.append(&record("lead", AgentState::Working)).unwrap();
        let mut blocked = record("lead", AgentState::Blocked);
        blocked.message = Some("need the key".to_owned());
        log.append(&blocked).unwrap();

        let path = temp.path().join("workspaces").join(WS).join("events.jsonl");
        assert_eq!(log.path(), path);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "{\"at_ms\":1000,\"agent\":\"lead\",\"state\":\"working\",\"source\":\"report\"}\n\
             {\"at_ms\":1000,\"agent\":\"lead\",\"state\":\"blocked\",\"source\":\"report\",\"message\":\"need the key\"}\n"
        );
        assert_eq!(
            log.read().unwrap(),
            vec![record("lead", AgentState::Working), blocked]
        );
    }

    #[test]
    fn the_log_rotates_and_stays_bounded() {
        let temp = tempfile::tempdir().unwrap();
        let log = EventLog::open(temp.path(), WS).unwrap().with_limit(200);
        for _ in 0..20 {
            log.append(&record("lead", AgentState::Idle)).unwrap();
        }
        let current = fs::metadata(log.path()).unwrap().len();
        let rotated = log.path().with_file_name("events.jsonl.1");
        assert!(rotated.is_file());
        assert!(current < 200 + 100, "{current}");
        assert!(fs::metadata(&rotated).unwrap().len() < 200 + 100);
        assert!(!log.read().unwrap().is_empty());
    }

    #[test]
    fn a_torn_line_is_skipped_and_a_bad_id_refused() {
        let temp = tempfile::tempdir().unwrap();
        let log = EventLog::open(temp.path(), WS).unwrap();
        log.append(&record("a", AgentState::Done)).unwrap();
        let mut file = OpenOptions::new().append(true).open(log.path()).unwrap();
        file.write_all(b"{\"at_ms\":1,\"ag").unwrap();
        drop(file);
        assert_eq!(log.read().unwrap().len(), 1);
        assert!(EventLog::open(temp.path(), "../../etc").is_err());
    }

    /// A record with text in it, as the owner writes: Chinese, three bytes a
    /// character.
    fn noted(message: &str) -> StateRecord {
        let mut record = record("lead", AgentState::Blocked);
        record.message = Some(message.to_owned());
        record
    }

    #[test]
    fn a_tail_cut_inside_a_character_is_skipped_not_fatal() {
        let temp = tempfile::tempdir().unwrap();
        let log = EventLog::open(temp.path(), WS).unwrap();
        log.append(&noted("先修解析器")).unwrap();
        log.append(&noted("再跑測試")).unwrap();
        // A crash cuts the second line inside its first Chinese character.
        let mut bytes = fs::read(log.path()).unwrap();
        let second = bytes[..bytes.len() - 1]
            .iter()
            .rposition(|&byte| byte == b'\n')
            .unwrap()
            + 1;
        let inside = second
            + bytes[second..]
                .windows("再".len())
                .position(|window| window == "再".as_bytes())
                .unwrap()
            + 1;
        bytes.truncate(inside);
        assert!(
            std::str::from_utf8(&bytes).is_err(),
            "cut inside a character"
        );
        fs::write(log.path(), &bytes).unwrap();

        let (records, skipped) = log.file.read_counted::<StateRecord>().unwrap();
        assert_eq!(records, [noted("先修解析器")]);
        assert_eq!(skipped, 1);
        assert_eq!(log.read().unwrap(), [noted("先修解析器")]);
    }

    #[test]
    fn an_append_after_a_tail_with_no_newline_is_kept() {
        let temp = tempfile::tempdir().unwrap();
        let log = EventLog::open(temp.path(), WS).unwrap();
        log.append(&noted("一")).unwrap();
        // A torn tail: no newline, and invalid UTF-8 at its end.
        let mut file = OpenOptions::new().append(true).open(log.path()).unwrap();
        file.write_all(b"{\"at_ms\":1,\"agent\":\"\xe5\x85")
            .unwrap();
        drop(file);
        log.append(&noted("二")).unwrap();
        log.append(&noted("三")).unwrap();
        let (records, skipped) = log.file.read_counted::<StateRecord>().unwrap();
        assert_eq!(records, [noted("一"), noted("二"), noted("三")]);
        assert_eq!(skipped, 1, "only the fragment");
        let bytes = fs::read(log.path()).unwrap();
        assert!(bytes.ends_with(b"\n"));
    }

    #[test]
    fn an_empty_or_blank_file_is_no_records_and_nothing_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let log = EventLog::open(temp.path(), WS).unwrap();
        assert_eq!(log.file.read_counted::<StateRecord>().unwrap(), (vec![], 0));
        fs::create_dir_all(log.path().parent().unwrap()).unwrap();
        fs::write(log.path(), b"").unwrap();
        assert_eq!(log.file.read_counted::<StateRecord>().unwrap(), (vec![], 0));
        // An empty file gets no stray newline in front of its first record.
        log.append(&noted("一")).unwrap();
        assert!(fs::read(log.path()).unwrap().starts_with(b"{"));
        fs::write(log.path(), b"\n\r\n  \n").unwrap();
        assert_eq!(log.file.read_counted::<StateRecord>().unwrap(), (vec![], 0));
    }

    #[cfg(unix)]
    #[test]
    fn appended_files_are_the_users_alone() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let log = EventLog::open(temp.path(), WS).unwrap();
        fs::create_dir_all(log.path().parent().unwrap()).unwrap();
        log.append(&noted("一")).unwrap();
        let mode = fs::metadata(log.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    }

    #[test]
    fn concurrent_appends_keep_whole_lines() {
        let temp = tempfile::tempdir().unwrap();
        let handles: Vec<_> = (0..8)
            .map(|index| {
                let dir = temp.path().to_owned();
                std::thread::spawn(move || {
                    let log = EventLog::open(&dir, WS).unwrap();
                    for _ in 0..25 {
                        log.append(&record(&format!("agent-{index}"), AgentState::Working))
                            .unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        let log = EventLog::open(temp.path(), WS).unwrap();
        assert_eq!(log.read().unwrap().len(), 200);
    }
}
