//! The workspace registry: `<config>/workspaces.json`, one entry per folder.
//!
//! A workspace is a folder and the agents running in it. The agents are the
//! daemon's business and live in its memory; the workspace itself has to
//! outlive any one daemon and be visible to every command, including ones run
//! with no daemon at all - so it lives on disk.
//!
//! # Concurrency
//!
//! Every write takes `<config>/workspaces.lock` ([`FileLock`]), reads the file
//! fresh, changes it and writes it back with [`atomic_write`] (temp + rename).
//! Reading the file fresh *under the lock* is the part that matters: two
//! processes that each ensured a workspace from their own cached copy would
//! each mint an id for the same folder, and the second rename would quietly
//! drop the first one's. Readers take no lock, because a rename is atomic and
//! a reader sees either the old file or the new one.
//!
//! Reads are cached and re-read when the file's modification time or length
//! changes, so repeated reads cost a `stat` rather than a parse. A change made
//! by a different process is remembered (`take_foreign_change`), so a daemon
//! can tell its pages about a rename it did not make itself.
//!
//! # Identity
//!
//! Two paths are the same workspace when their canonical forms match:
//! symlinks resolved, `\\?\` stripped on Windows, and compared without regard
//! to case on Windows, whose filesystems do not distinguish it either. Without
//! that, a command run from `d:\github\x` and an agent started from
//! `D:\Github\x` would make two workspaces for one folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::file_lock::{FileLock, LockError};
use crate::fs_util::atomic_write;
use crate::paths::{canonical_dir, cwd_key};

/// The file's own format version. A file naming a newer one is refused rather
/// than rewritten, so an older build never drops fields a newer one added.
const VERSION: u32 = 1;

/// Crockford's alphabet, lower case: no i, l, o or u, so an id read off a
/// screen cannot become a different one.
const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// Characters after `ws-`. 40 bits: not a credential, only a name that must
/// not collide among one person's folders.
const ID_LEN: usize = 8;

/// The longest workspace name, in characters.
pub const MAX_NAME: usize = 80;

/// One workspace as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// `ws-` and eight lower-case Crockford characters.
    pub id: String,
    pub name: String,
    /// Absolute and canonical, without a `\\?\` prefix.
    pub cwd: String,
    /// Seconds since the unix epoch.
    pub created_at: u64,
    pub last_opened_at: u64,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WorkspaceFile {
    version: u32,
    #[serde(default)]
    workspaces: Vec<Workspace>,
}

/// A change to one workspace. `None` leaves a field alone.
#[derive(Debug, Clone, Default)]
pub struct WorkspacePatch {
    pub name: Option<String>,
    pub pinned: Option<bool>,
    /// Sets `last_opened_at` to now.
    pub opened: bool,
}

/// Why a store operation was refused.
#[derive(Debug)]
pub enum StoreError {
    /// No workspace has that id.
    NotFound,
    /// The request itself was wrong: a name too long, a folder that is not
    /// one. The message says what to fix.
    Invalid(String),
    /// The registry is held by another writer past the lock timeout.
    Busy(String),
    /// Anything else - the file could not be read, parsed or written.
    Io(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("no workspace has that id"),
            Self::Invalid(message) | Self::Busy(message) | Self::Io(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for StoreError {}

impl From<LockError> for StoreError {
    fn from(error: LockError) -> Self {
        match error {
            LockError::Timeout { .. } => Self::Busy(error.to_string()),
            LockError::Io { .. } => Self::Io(error.to_string()),
        }
    }
}

fn io_error(what: &str, path: &Path, error: io::Error) -> StoreError {
    StoreError::Io(format!("failed to {what} {}: {error}", path.display()))
}

/// What a file looked like when it was last read, to tell whether it has
/// changed since without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

#[derive(Default)]
struct Cache {
    /// Whether `file` holds a read at all yet.
    loaded: bool,
    /// `None` while the file does not exist.
    stamp: Option<Stamp>,
    file: WorkspaceFile,
    /// Set when a re-read found a file this store did not write.
    foreign_change: bool,
}

/// The store. Cheap to construct; holds a parsed copy of the file.
pub struct WorkspaceStore {
    path: PathBuf,
    lock: PathBuf,
    cache: Mutex<Cache>,
}

impl WorkspaceStore {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            path: config_dir.join("workspaces.json"),
            lock: config_dir.join("workspaces.lock"),
            cache: Mutex::new(Cache::default()),
        }
    }

    /// Every workspace, in file order.
    pub fn list(&self) -> Result<Vec<Workspace>, StoreError> {
        Ok(self.current()?.workspaces)
    }

    pub fn get(&self, id: &str) -> Result<Option<Workspace>, StoreError> {
        Ok(self
            .list()?
            .into_iter()
            .find(|workspace| workspace.id == id))
    }

    /// The workspace whose folder is `cwd`, if there is one.
    pub fn find_by_cwd(&self, cwd: &Path) -> Result<Option<Workspace>, StoreError> {
        let canonical =
            canonical_dir(cwd).map_err(|error| StoreError::Invalid(error.to_string()))?;
        let key = cwd_key(&canonical);
        Ok(self
            .list()?
            .into_iter()
            .find(|workspace| cwd_key(&workspace.cwd) == key))
    }

    /// The workspace for `cwd`, creating it if there is none. Returns it and
    /// whether it was created.
    ///
    /// An existing workspace is returned as it is: `name` only seeds a new
    /// one, so an agent started in a folder never renames the workspace
    /// somebody already named.
    pub fn ensure(&self, cwd: &Path, name: Option<&str>) -> Result<(Workspace, bool), StoreError> {
        let canonical =
            canonical_dir(cwd).map_err(|error| StoreError::Invalid(error.to_string()))?;
        if let Some(name) = name {
            validate_name(name)?;
        }
        let key = cwd_key(&canonical);
        // Checked without the lock first: starting an agent in a folder that
        // already has a workspace - the common case - should not queue
        // behind every other writer.
        if let Some(found) = self
            .list()?
            .into_iter()
            .find(|workspace| cwd_key(&workspace.cwd) == key)
        {
            return Ok((found, false));
        }
        self.mutate(|file| {
            if let Some(found) = file
                .workspaces
                .iter()
                .find(|workspace| cwd_key(&workspace.cwd) == key)
            {
                return Ok((found.clone(), false));
            }
            let now = crate::now_secs();
            let workspace = Workspace {
                id: unique_id(file)?,
                name: name
                    .map(|name| name.trim().to_owned())
                    .unwrap_or_else(|| default_name(&canonical)),
                cwd: canonical.clone(),
                created_at: now,
                last_opened_at: now,
                pinned: false,
            };
            file.workspaces.push(workspace.clone());
            Ok((workspace, true))
        })
    }

    /// Applies `patch` to one workspace and returns the result.
    pub fn update(&self, id: &str, patch: WorkspacePatch) -> Result<Workspace, StoreError> {
        if let Some(name) = &patch.name {
            validate_name(name)?;
        }
        self.mutate(|file| {
            let workspace = file
                .workspaces
                .iter_mut()
                .find(|workspace| workspace.id == id)
                .ok_or(StoreError::NotFound)?;
            if let Some(name) = patch.name {
                workspace.name = name.trim().to_owned();
            }
            if let Some(pinned) = patch.pinned {
                workspace.pinned = pinned;
            }
            if patch.opened {
                workspace.last_opened_at = crate::now_secs();
            }
            Ok(workspace.clone())
        })
    }

    /// Forgets a workspace. Its folder is not touched.
    pub fn remove(&self, id: &str) -> Result<(), StoreError> {
        self.mutate(|file| {
            let before = file.workspaces.len();
            file.workspaces.retain(|workspace| workspace.id != id);
            if file.workspaces.len() == before {
                return Err(StoreError::NotFound);
            }
            Ok(())
        })
    }

    /// Whether a re-read since the last call found a file some other process
    /// wrote. Checks the file now, so a daemon can call this on a slow clock
    /// and learn about an edit made with no daemon involved.
    pub fn take_foreign_change(&self) -> bool {
        let _ = self.current();
        self.cache
            .lock()
            .map(|mut cache| std::mem::take(&mut cache.foreign_change))
            .unwrap_or(false)
    }

    /// The file as it is now: the cached copy when the file has not changed
    /// since it was read, a fresh parse when it has.
    fn current(&self) -> Result<WorkspaceFile, StoreError> {
        let stamp = stamp(&self.path)?;
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| StoreError::Io("the workspace cache lock was poisoned".to_owned()))?;
        if cache.loaded && cache.stamp == stamp {
            return Ok(cache.file.clone());
        }
        let file = read_file(&self.path)?;
        // The first read is not a change anybody needs telling about; a
        // later one that finds different contents is.
        if cache.loaded && workspaces_differ(&cache.file, &file) {
            cache.foreign_change = true;
        }
        cache.loaded = true;
        cache.stamp = stamp;
        cache.file = file.clone();
        Ok(file)
    }

    /// Runs `change` on a fresh read of the file, under the lock, and writes
    /// the result back. Nothing is written when `change` fails.
    fn mutate<T>(
        &self,
        change: impl FnOnce(&mut WorkspaceFile) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let _lock = FileLock::acquire(&self.lock)?;
        let mut file = read_file(&self.path)?;
        let before = file.clone();
        let outcome = change(&mut file)?;
        file.version = VERSION;
        if workspaces_differ(&before, &file) || before.version != VERSION {
            let text = serde_json::to_string_pretty(&file)
                .map_err(|error| StoreError::Io(format!("failed to encode workspaces: {error}")))?;
            atomic_write(&self.path, text.as_bytes())
                .map_err(|error| io_error("write", &self.path, error))?;
        }
        // Remember what this process wrote, so the next read does not report
        // its own write back to it as somebody else's.
        if let Ok(mut cache) = self.cache.lock() {
            // A change somebody else made before this write and that this
            // store never read is still a change nobody has been told of.
            if cache.loaded && workspaces_differ(&cache.file, &before) {
                cache.foreign_change = true;
            }
            cache.loaded = true;
            cache.stamp = stamp(&self.path)?;
            cache.file = file;
        }
        Ok(outcome)
    }
}

fn workspaces_differ(left: &WorkspaceFile, right: &WorkspaceFile) -> bool {
    left.workspaces != right.workspaces
}

fn stamp(path: &Path) -> Result<Option<Stamp>, StoreError> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some(Stamp {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error("read", path, error)),
    }
}

/// Reads the file, or an empty store when there is none yet.
///
/// A file that does not parse is an error, never an empty store: writing back
/// "no workspaces" over a file somebody mistyped by hand would lose every one
/// of them.
fn read_file(path: &Path) -> Result<WorkspaceFile, StoreError> {
    let empty = || WorkspaceFile {
        version: VERSION,
        workspaces: Vec::new(),
    };
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(empty()),
        Err(error) => return Err(io_error("read", path, error)),
    };
    if text.trim().is_empty() {
        return Ok(empty());
    }
    let file: WorkspaceFile = serde_json::from_str(&text).map_err(|error| {
        StoreError::Io(format!(
            "failed to parse {}: {error}; fix or delete it",
            path.display()
        ))
    })?;
    if file.version > VERSION {
        return Err(StoreError::Io(format!(
            "{} was written by a newer version (format {}); this one understands format {VERSION}",
            path.display(),
            file.version
        )));
    }
    Ok(file)
}

/// Mints an id no workspace in `file` already has.
fn unique_id(file: &WorkspaceFile) -> Result<String, StoreError> {
    for _ in 0..16 {
        let id = generate_id();
        if !file.workspaces.iter().any(|workspace| workspace.id == id) {
            return Ok(id);
        }
    }
    Err(StoreError::Io(
        "failed to mint a workspace id that is not already taken".to_owned(),
    ))
}

/// `ws-` and eight lower-case Crockford characters.
pub fn generate_id() -> String {
    let suffix: String = random_bytes()
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(byte >> 3)]))
        .collect();
    format!("ws-{suffix}")
}

/// Eight unpredictable bytes without a randomness crate: std's `RandomState`
/// is keyed from the OS's random source once per thread and stepped for every
/// new instance, and the clock, the process id and a counter are mixed in so
/// two calls in one instant still differ. An id is a name, not a credential;
/// this only has to make collisions among one person's folders negligible.
fn random_bytes() -> [u8; ID_LEN] {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u32(std::process::id());
    if let Ok(since) = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) {
        hasher.write_u128(since.as_nanos());
    }
    hasher.finish().to_le_bytes()
}

/// Whether `id` has the shape of a workspace id. Checked before an id from a
/// client is used for anything, including a lookup or a path.
pub fn is_id(id: &str) -> bool {
    id.strip_prefix("ws-").is_some_and(|suffix| {
        suffix.len() == ID_LEN && suffix.bytes().all(|byte| ALPHABET.contains(&byte))
    })
}

/// The name a new workspace gets: its folder's own name, which is what the
/// user calls the project.
pub fn default_name(canonical: &str) -> String {
    Path::new(canonical)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| canonical.to_owned())
}

/// A workspace name is shown on a page and typed on a command line. Free
/// text, because a folder's own name may be anything, but bounded and free of
/// control characters.
pub fn validate_name(name: &str) -> Result<(), StoreError> {
    name_problem(name).map_or(Ok(()), |problem| Err(StoreError::Invalid(problem)))
}

/// What is wrong with `name` as a workspace name, if anything.
pub fn name_problem(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Some("a workspace name cannot be empty".to_owned());
    }
    if trimmed.chars().count() > MAX_NAME {
        return Some(format!(
            "a workspace name cannot be longer than {MAX_NAME} characters"
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Some("a workspace name cannot contain control characters".to_owned());
    }
    None
}

/// Resolves an id or an unambiguous prefix of one, with or without `ws-`.
pub fn resolve_id(workspaces: &[Workspace], wanted: &str) -> Result<String, StoreError> {
    let wanted = wanted.trim().to_ascii_lowercase();
    let bare = wanted.strip_prefix("ws-").unwrap_or(&wanted);
    if bare.is_empty() {
        return Err(StoreError::Invalid("name a workspace id".to_owned()));
    }
    let matches: Vec<&Workspace> = workspaces
        .iter()
        .filter(|workspace| workspace.id.trim_start_matches("ws-").starts_with(bare))
        .collect();
    match matches.as_slice() {
        [single] => Ok(single.id.clone()),
        [] => Err(StoreError::Invalid(format!(
            "no workspace matches '{wanted}'"
        ))),
        many => {
            let list = many
                .iter()
                .map(|workspace| workspace.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            Err(StoreError::Invalid(format!(
                "'{wanted}' matches more than one workspace: {list}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(root: &Path, name: &str) -> PathBuf {
        let path = root.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn an_id_is_ws_and_eight_lowercase_crockford_characters() {
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..256 {
            let id = generate_id();
            assert!(is_id(&id), "{id}");
            assert_eq!(id.len(), 11, "{id}");
            let suffix = &id[3..];
            assert!(
                suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase()),
                "{id}"
            );
            for confusable in ['i', 'l', 'o', 'u'] {
                assert!(!suffix.contains(confusable), "{id}");
            }
            seen.insert(id);
        }
        assert_eq!(seen.len(), 256, "ids minted in a tight loop must differ");
        assert!(!is_id("ws-ABCDEFGH"));
        assert!(!is_id("ws-abcdefg"));
        assert!(!is_id("ws-abcdefgi"));
        assert!(!is_id("xx-abcdefgh"));
        assert!(!is_id("ws-../../x"));
    }

    #[test]
    fn ensuring_a_folder_twice_returns_one_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::new(temp.path());
        let project = folder(temp.path(), "project-a");

        let (first, created) = store.ensure(&project, None).unwrap();
        assert!(created);
        assert_eq!(first.name, "project-a");
        assert!(Path::new(&first.cwd).is_absolute());
        assert!(!first.cwd.starts_with(r"\\?\"), "{}", first.cwd);

        // A second spelling of the same folder - relative parts - is the
        // same workspace.
        let other = project.join(".").join("..").join("project-a");
        let (second, created) = store.ensure(&other, Some("ignored")).unwrap();
        assert!(!created);
        assert_eq!(second, first, "the name only seeds a new workspace");

        // And a fresh store, as another process would have, agrees.
        let fresh = WorkspaceStore::new(temp.path());
        assert_eq!(fresh.list().unwrap(), vec![first.clone()]);
        assert_eq!(fresh.find_by_cwd(&other).unwrap(), Some(first));
    }

    #[test]
    fn the_file_has_the_documented_shape() {
        let temp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::new(temp.path());
        let (workspace, _) = store.ensure(&folder(temp.path(), "p"), None).unwrap();
        let text = fs::read_to_string(temp.path().join("workspaces.json")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["version"], 1);
        let entry = &value["workspaces"][0];
        let mut keys: Vec<&str> = entry
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "created_at",
                "cwd",
                "id",
                "last_opened_at",
                "name",
                "pinned"
            ]
        );
        assert_eq!(entry["id"], workspace.id.as_str());
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_spelled_in_another_case_is_the_same_workspace_on_windows() {
        let temp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::new(temp.path());
        let project = folder(temp.path(), "MixedCase");
        let (first, _) = store.ensure(&project, None).unwrap();
        let shouted = PathBuf::from(project.to_string_lossy().to_uppercase());
        let (second, created) = store.ensure(&shouted, None).unwrap();
        assert!(!created);
        assert_eq!(second.id, first.id);
    }

    #[test]
    fn a_file_or_a_missing_folder_is_not_a_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::new(temp.path());
        let file = temp.path().join("a-file");
        fs::write(&file, b"x").unwrap();
        assert!(matches!(
            store.ensure(&file, None),
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(
            store.ensure(&temp.path().join("missing"), None),
            Err(StoreError::Invalid(_))
        ));
        assert!(store.list().unwrap().is_empty());
    }

    /// Several processes ensuring the same folder at once must converge on
    /// one workspace; several ensuring different folders must each keep
    /// theirs. Threads with a store each stand in for processes: every store
    /// has its own cache, and only the file and its lock are shared.
    #[test]
    fn concurrent_ensures_converge_and_lose_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().to_owned();
        let shared = folder(&config, "shared");
        for index in 0..4 {
            folder(&config, &format!("own-{index}"));
        }

        let handles: Vec<_> = (0..8)
            .map(|index| {
                let config = config.clone();
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let store = WorkspaceStore::new(&config);
                    let (same, _) = store.ensure(&shared, None).unwrap();
                    if index < 4 {
                        store
                            .ensure(&config.join(format!("own-{index}")), None)
                            .unwrap();
                    }
                    same.id
                })
            })
            .collect();
        let ids: Vec<String> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert!(ids.iter().all(|id| id == &ids[0]), "{ids:?}");

        let all = WorkspaceStore::new(&config).list().unwrap();
        assert_eq!(all.len(), 5, "{all:#?}");
        let mut unique: Vec<_> = all.iter().map(|workspace| &workspace.id).collect();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 5);
    }

    #[test]
    fn an_update_changes_only_what_it_names() {
        let temp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::new(temp.path());
        let (workspace, _) = store.ensure(&folder(temp.path(), "p"), None).unwrap();

        let updated = store
            .update(
                &workspace.id,
                WorkspacePatch {
                    name: Some(" Project ".to_owned()),
                    pinned: Some(true),
                    ..WorkspacePatch::default()
                },
            )
            .unwrap();
        assert_eq!(updated.name, "Project");
        assert!(updated.pinned);
        assert_eq!(updated.cwd, workspace.cwd);
        assert_eq!(updated.created_at, workspace.created_at);

        assert!(matches!(
            store.update("ws-00000000", WorkspacePatch::default()),
            Err(StoreError::NotFound)
        ));
        for bad in [" ", "a\nb", &"x".repeat(MAX_NAME + 1)] {
            assert!(matches!(
                store.update(
                    &workspace.id,
                    WorkspacePatch {
                        name: Some(bad.to_owned()),
                        ..WorkspacePatch::default()
                    }
                ),
                Err(StoreError::Invalid(_))
            ));
        }
    }

    #[test]
    fn a_change_from_another_process_is_noticed_and_ones_own_is_not() {
        let temp = tempfile::tempdir().unwrap();
        let daemon = WorkspaceStore::new(temp.path());
        let cli = WorkspaceStore::new(temp.path());
        let (workspace, _) = daemon.ensure(&folder(temp.path(), "p"), None).unwrap();
        assert!(!daemon.take_foreign_change(), "its own write");

        cli.update(
            &workspace.id,
            WorkspacePatch {
                name: Some("renamed".to_owned()),
                ..WorkspacePatch::default()
            },
        )
        .unwrap();
        assert!(daemon.take_foreign_change());
        assert!(!daemon.take_foreign_change(), "reported once");
        assert_eq!(daemon.get(&workspace.id).unwrap().unwrap().name, "renamed");
    }

    #[test]
    fn removing_forgets_the_workspace_and_leaves_the_folder() {
        let temp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::new(temp.path());
        let project = folder(temp.path(), "p");
        let (workspace, _) = store.ensure(&project, None).unwrap();
        store.remove(&workspace.id).unwrap();
        assert!(store.get(&workspace.id).unwrap().is_none());
        assert!(project.is_dir());
        assert!(matches!(
            store.remove(&workspace.id),
            Err(StoreError::NotFound)
        ));
    }

    #[test]
    fn a_damaged_file_is_an_error_and_is_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("workspaces.json");
        fs::write(&path, "{ not json").unwrap();
        let store = WorkspaceStore::new(temp.path());
        assert!(store.list().is_err());
        assert!(store.ensure(&folder(temp.path(), "p"), None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[test]
    fn a_file_from_a_newer_version_is_not_rewritten() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("workspaces.json");
        fs::write(&path, r#"{"version":2,"workspaces":[]}"#).unwrap();
        let store = WorkspaceStore::new(temp.path());
        assert!(store.ensure(&folder(temp.path(), "p"), None).is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"version":2,"workspaces":[]}"#
        );
    }

    #[test]
    fn a_prefix_resolves_with_or_without_the_ws_part() {
        let make = |id: &str| Workspace {
            id: id.to_owned(),
            name: "x".to_owned(),
            cwd: "/x".to_owned(),
            created_at: 0,
            last_opened_at: 0,
            pinned: false,
        };
        let all = vec![
            make("ws-7qk2m9xb"),
            make("ws-7qzzzzzz"),
            make("ws-abcdefgh"),
        ];
        assert_eq!(resolve_id(&all, "ab").unwrap(), "ws-abcdefgh");
        assert_eq!(resolve_id(&all, "WS-7QK").unwrap(), "ws-7qk2m9xb");
        assert!(resolve_id(&all, "7q").is_err());
        assert!(resolve_id(&all, "zz").is_err());
        assert!(resolve_id(&all, "ws-").is_err());
    }
}
