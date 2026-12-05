//! Each workspace's status board.
//!
//! The board is a Markdown file an agent keeps for the human - goal, plan,
//! what is done, what is blocked - at `<config>/workspaces/<id>/board.md`.
//! A file rather than daemon memory because it should survive the daemon:
//! every read goes to the file, so two processes sharing one config directory
//! cannot disagree about it, and a command run with no daemon at all can
//! still write it. What only one process knows is who wrote it last, which is
//! a courtesy on a card rather than a record.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::file_lock::FileLock;
use crate::fs_util::atomic_write;
use crate::store::is_id;

/// The largest board kept. A status board a person reads at a glance has no
/// business being larger, and a page renders the whole of it.
pub const MAX_BOARD: usize = 256 * 1024;

/// How a write treats what is already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BoardMode {
    /// Replace the board.
    Set,
    /// Add to the end, on a line of its own.
    Append,
}

impl BoardMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "set" => Some(Self::Set),
            "append" => Some(Self::Append),
            _ => None,
        }
    }
}

/// A board as read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Board {
    pub markdown: String,
    /// Seconds since the epoch the file last changed; 0 for no board.
    pub updated_at: u64,
    /// Who wrote it last, when this process saw that happen.
    pub by: Option<String>,
}

#[derive(Debug)]
pub enum BoardError {
    /// The id is not a workspace id; nothing was touched.
    InvalidWorkspace(String),
    /// The board would be larger than [`MAX_BOARD`]; nothing was written.
    TooLarge { size: usize },
    /// The file could not be read, locked or written.
    Io(String),
}

impl std::fmt::Display for BoardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidWorkspace(id) => write!(f, "'{id}' is not a workspace id"),
            Self::TooLarge { size } => write!(
                f,
                "a board can be at most {} KiB and this one would be {} KiB; rewrite it shorter \
                 rather than appending",
                MAX_BOARD / 1024,
                size.div_ceil(1024)
            ),
            Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for BoardError {}

fn io_error(path: &Path, error: impl std::fmt::Display) -> BoardError {
    BoardError::Io(format!("board {}: {error}", path.display()))
}

/// Where a workspace's board lives. Refuses anything but a workspace id, so
/// a client-chosen string can never become a path.
pub fn board_path(config_dir: &Path, workspace: &str) -> Result<PathBuf, BoardError> {
    if !is_id(workspace) {
        return Err(BoardError::InvalidWorkspace(workspace.to_owned()));
    }
    Ok(config_dir
        .join("workspaces")
        .join(workspace)
        .join("board.md"))
}

/// Every workspace's board, plus who wrote each last.
pub struct Boards {
    config_dir: PathBuf,
    by: Mutex<BTreeMap<String, Option<String>>>,
}

impl Boards {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            config_dir: config_dir.to_owned(),
            by: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn get(&self, workspace: &str) -> Result<Board, BoardError> {
        let mut board = read_board(&self.config_dir, workspace)?;
        board.by = self
            .by
            .lock()
            .ok()
            .and_then(|by| by.get(workspace).cloned().flatten());
        Ok(board)
    }

    /// Replaces or extends the board, and records who did it.
    pub fn write(
        &self,
        workspace: &str,
        mode: BoardMode,
        markdown: &str,
        by: Option<&str>,
    ) -> Result<Board, BoardError> {
        let mut board = write_board(&self.config_dir, workspace, mode, markdown)?;
        self.remember(workspace, by);
        board.by = by.map(str::to_owned);
        Ok(board)
    }

    /// Empties the board.
    pub fn clear(&self, workspace: &str, by: Option<&str>) -> Result<Board, BoardError> {
        self.write(workspace, BoardMode::Set, "", by)
    }

    fn remember(&self, workspace: &str, by: Option<&str>) {
        if let Ok(mut map) = self.by.lock() {
            map.insert(workspace.to_owned(), by.map(str::to_owned));
        }
    }
}

/// Reads a board straight from its file.
pub fn read_board(config_dir: &Path, workspace: &str) -> Result<Board, BoardError> {
    let path = board_path(config_dir, workspace)?;
    let markdown = match std::fs::read(&path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Board {
                markdown: String::new(),
                updated_at: 0,
                by: None,
            });
        }
        Err(error) => return Err(io_error(&path, error)),
    };
    Ok(Board {
        markdown,
        updated_at: modified(&path),
        by: None,
    })
}

/// Writes a board file, under a lock so an append from one process and a set
/// from another cannot interleave into a board neither wrote.
pub fn write_board(
    config_dir: &Path,
    workspace: &str,
    mode: BoardMode,
    markdown: &str,
) -> Result<Board, BoardError> {
    let path = board_path(config_dir, workspace)?;
    if markdown.len() > MAX_BOARD {
        return Err(BoardError::TooLarge {
            size: markdown.len(),
        });
    }
    let lock = path.with_file_name("board.lock");
    let _held = FileLock::acquire(&lock).map_err(|error| io_error(&path, error))?;
    let next = match mode {
        BoardMode::Set => markdown.to_owned(),
        BoardMode::Append => appended(&read_board(config_dir, workspace)?.markdown, markdown),
    };
    if next.len() > MAX_BOARD {
        return Err(BoardError::TooLarge { size: next.len() });
    }
    atomic_write(&path, next.as_bytes()).map_err(|error| io_error(&path, error))?;
    Ok(Board {
        updated_at: modified(&path),
        markdown: next,
        by: None,
    })
}

/// `addition` on a line of its own after `current`.
fn appended(current: &str, addition: &str) -> String {
    if current.is_empty() || current.ends_with('\n') {
        format!("{current}{addition}")
    } else {
        format!("{current}\n{addition}")
    }
}

fn modified(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = "ws-7qk2m9xb";

    #[test]
    fn a_board_is_set_appended_cleared_and_read_back_from_its_file() {
        let temp = tempfile::tempdir().unwrap();
        let boards = Boards::new(temp.path());
        let empty = boards.get(WS).unwrap();
        assert_eq!(
            empty,
            Board {
                markdown: String::new(),
                updated_at: 0,
                by: None
            }
        );

        let set = boards
            .write(WS, BoardMode::Set, "# Goal\nship it", Some("lead"))
            .unwrap();
        assert_eq!(set.markdown, "# Goal\nship it");
        assert_eq!(set.by.as_deref(), Some("lead"));
        assert!(set.updated_at > 0);

        let appended = boards.write(WS, BoardMode::Append, "- done", None).unwrap();
        assert_eq!(appended.markdown, "# Goal\nship it\n- done");
        assert_eq!(appended.by, None);

        // On disk where the design says, and read by a fresh process too.
        let path = temp.path().join("workspaces").join(WS).join("board.md");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# Goal\nship it\n- done"
        );
        let other = Boards::new(temp.path());
        assert_eq!(other.get(WS).unwrap().markdown, appended.markdown);
        assert_eq!(
            other.get(WS).unwrap().by,
            None,
            "who wrote it is not stored"
        );

        let cleared = boards.clear(WS, Some("lead")).unwrap();
        assert_eq!(cleared.markdown, "");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn the_board_is_capped_on_set_and_on_append() {
        let temp = tempfile::tempdir().unwrap();
        let boards = Boards::new(temp.path());
        let exactly = "x".repeat(MAX_BOARD);
        boards.write(WS, BoardMode::Set, &exactly, None).unwrap();

        let error = boards.write(WS, BoardMode::Append, "y", None).unwrap_err();
        assert!(matches!(error, BoardError::TooLarge { .. }), "{error}");
        // The refused append left the board as it was.
        assert_eq!(boards.get(WS).unwrap().markdown.len(), MAX_BOARD);

        let error = boards
            .write(WS, BoardMode::Set, &"z".repeat(MAX_BOARD + 1), None)
            .unwrap_err();
        assert!(matches!(error, BoardError::TooLarge { .. }));
        assert_eq!(boards.get(WS).unwrap().markdown, exactly);
    }

    #[test]
    fn only_a_workspace_id_becomes_a_path() {
        let temp = tempfile::tempdir().unwrap();
        let boards = Boards::new(temp.path());
        for bad in ["../x", "ws-../../a", "", "ws-ABCDEFGH", "board"] {
            assert!(
                matches!(
                    boards.write(bad, BoardMode::Set, "x", None),
                    Err(BoardError::InvalidWorkspace(_))
                ),
                "{bad}"
            );
            assert!(boards.get(bad).is_err(), "{bad}");
        }
        assert!(!temp.path().join("workspaces").exists());
    }

    #[test]
    fn concurrent_appends_lose_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let handles: Vec<_> = (0..8)
            .map(|index| {
                let dir = temp.path().to_owned();
                std::thread::spawn(move || {
                    write_board(&dir, WS, BoardMode::Append, &format!("line {index}\n")).unwrap();
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        let board = read_board(temp.path(), WS).unwrap();
        for index in 0..8 {
            assert!(board.markdown.contains(&format!("line {index}\n")));
        }
        assert_eq!(board.markdown.lines().count(), 8);
    }
}
