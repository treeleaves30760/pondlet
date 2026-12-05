//! *(step 6, mods)* Where mods live, and the lock file that records each
//! install: the trust decision (the source, the resolved commit, every
//! command line and every permission the user saw) and a digest of the files
//! that were installed.
//!
//! - A user's mods: `<config>/mods/<id>/`.
//! - A workspace's: `<workspace>/.pondlet/mods/<id>/` - committable, shared
//!   with the team like its layouts - and the same id there wins.
//! - The lock file is the user's own, always: `<config>/mods/lock.json`.
//!   A workspace's mod runs for a person only once *they* installed it
//!   (which records it here); one that arrived with a `git pull` is listed
//!   as not installed, and nothing of it runs.
//! - `PONDLET_MOD_CONFIG_DIR`: `<config>/mods-config/<id>/` for a user's
//!   mod, `<workspace>/.pondlet/mods-config/<id>/` for a workspace's (its
//!   settings travel with the team, like its files).
//! - `PONDLET_MOD_STATE_DIR`: `<config>/mods-state/<id>/` for a user's mod,
//!   `<config>/mods-state/<workspace key>/<id>/` for a workspace's - always
//!   the person's own, never in the repository.
//!
//! A mod whose files, permissions or command lines are not what was
//! installed is not run: the trust decision was about those.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use pondlet_core::APP;
use pondlet_core::file_lock::FileLock;
use pondlet_core::mods::{CommandLine, Manifest, Permission};
use serde::{Deserialize, Serialize};

/// The most a mod's folder may hold, and the most files.
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_FILES: usize = 10_000;

pub fn user_mods(config_dir: &Path) -> PathBuf {
    config_dir.join("mods")
}

pub fn workspace_mods(workspace: &Path) -> PathBuf {
    workspace.join(format!(".{APP}")).join("mods")
}

pub fn lock_path(config_dir: &Path) -> PathBuf {
    user_mods(config_dir).join("lock.json")
}

/// `<config>/mods/keys.toml`: the user's key bindings for mod actions.
pub fn keys_path(config_dir: &Path) -> PathBuf {
    user_mods(config_dir).join("keys.toml")
}

/// Where an installed mod's files are.
pub fn root(config_dir: &Path, entry: &LockEntry) -> PathBuf {
    match &entry.workspace {
        Some(workspace) => workspace_mods(Path::new(workspace)).join(&entry.id),
        None => user_mods(config_dir).join(&entry.id),
    }
}

pub fn config_dir_of(config_dir: &Path, entry: &LockEntry) -> PathBuf {
    match &entry.workspace {
        Some(workspace) => Path::new(workspace)
            .join(format!(".{APP}"))
            .join("mods-config")
            .join(&entry.id),
        None => config_dir.join("mods-config").join(&entry.id),
    }
}

pub fn state_dir_of(config_dir: &Path, entry: &LockEntry) -> PathBuf {
    match &entry.workspace {
        Some(workspace) => config_dir
            .join("mods-state")
            .join(pondlet_core::paths::cwd_key(workspace))
            .join(&entry.id),
        None => config_dir.join("mods-state").join(&entry.id),
    }
}

/// Where a mod came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Source {
    /// `owner/repo[@ref]`, fetched with git.
    Github {
        repo: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reference: Option<String>,
    },
    /// A folder, copied.
    Path { path: String },
}

impl Source {
    pub fn describe(&self) -> String {
        match self {
            Self::Github {
                repo,
                reference: Some(reference),
            } => format!("github {repo}@{reference}"),
            Self::Github {
                repo,
                reference: None,
            } => format!("github {repo}"),
            Self::Path { path } => format!("folder {path}"),
        }
    }
}

/// One installed mod: what the user was shown and said yes to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub id: String,
    /// The workspace folder (canonical) for a workspace's mod; `None` for
    /// the user's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub name: String,
    pub version: String,
    pub source: Source,
    /// The commit git resolved the ref to; `None` for a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// A digest of the files installed: `sha256:` and the SHA-256 of an
    /// unambiguous framing of every file's path, executable bit, size and
    /// contents ([`digest_dir`]). Not a signature: it says the files are
    /// the ones installed, not who wrote them. A lock written before it
    /// holds `fnv1a64:` digests, which are refused ([`LEGACY_DIGEST`]).
    pub digest: String,
    pub installed_at_ms: u64,
    pub permissions: Vec<Permission>,
    pub commands: Vec<CommandLine>,
    /// Its `[[events]]` run: off until the user turns them on.
    #[serde(default)]
    pub events: bool,
}

impl LockEntry {
    pub fn scope(&self) -> &'static str {
        if self.workspace.is_some() {
            "workspace"
        } else {
            "user"
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    #[serde(default)]
    pub mods: Vec<LockEntry>,
}

impl Lock {
    pub fn read(config_dir: &Path) -> Result<Self, String> {
        let path = lock_path(config_dir);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|error| format!("{}: not a lock file: {error}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    pub fn find(&self, id: &str, workspace: Option<&str>) -> Option<&LockEntry> {
        self.mods
            .iter()
            .find(|entry| entry.id == id && entry.workspace.as_deref() == workspace)
    }

    /// Replaces the entry of the same id and scope, or adds it.
    pub fn put(&mut self, entry: LockEntry) {
        self.mods
            .retain(|old| !(old.id == entry.id && old.workspace == entry.workspace));
        self.mods.push(entry);
        self.mods
            .sort_by(|a, b| (&a.workspace, &a.id).cmp(&(&b.workspace, &b.id)));
    }
}

/// Changes the lock file under its own file lock.
pub fn edit_lock<T>(
    config_dir: &Path,
    change: impl FnOnce(&mut Lock) -> Result<T, String>,
) -> Result<T, String> {
    let dir = user_mods(config_dir);
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let _held = FileLock::acquire_timeout(
        &dir.join("lock.json.lock"),
        std::time::Duration::from_secs(10),
    )
    .map_err(|error| format!("the mods' lock file is busy: {error}"))?;
    let mut lock = Lock::read(config_dir)?;
    let out = change(&mut lock)?;
    let text = serde_json::to_string_pretty(&lock).map_err(|error| error.to_string())?;
    pondlet_core::fs_util::atomic_write(&lock_path(config_dir), text.as_bytes())
        .map_err(|error| format!("{}: {error}", lock_path(config_dir).display()))?;
    Ok(out)
}

/// A mod as found on disk, with whether it may run.
#[derive(Debug, Clone)]
pub struct Installed {
    pub entry: LockEntry,
    pub root: PathBuf,
    pub manifest: Option<Manifest>,
    /// Why it does not run; `None`: it runs.
    pub problem: Option<String>,
}

impl Installed {
    pub fn runnable(&self) -> Option<&Manifest> {
        if self.problem.is_some() {
            return None;
        }
        self.manifest.as_ref()
    }
}

/// The digest a lock written by an older pondlet holds: a 64-bit FNV-1a,
/// which appended bytes can steer. A mod recorded with one is not run until
/// it is installed again ([`legacy_problem`]).
pub const LEGACY_DIGEST: &str = "fnv1a64:";

/// The digest [`digest_dir`] writes.
pub const DIGEST: &str = "sha256:";

/// Whether a lock entry's digest is the old, steerable kind.
pub fn is_legacy(entry: &LockEntry) -> bool {
    entry.digest.starts_with(LEGACY_DIGEST)
}

/// What to run for a mod whose lock entry an older pondlet wrote: install
/// it again, which shows the whole trust screen and asks.
pub fn legacy_problem(entry: &LockEntry) -> String {
    let source = match &entry.source {
        Source::Path { path } => path.clone(),
        Source::Github {
            repo,
            reference: Some(reference),
        } => format!("{repo}@{reference}"),
        Source::Github {
            repo,
            reference: None,
        } => repo.clone(),
    };
    format!(
        "it was installed by an older {APP}, whose record of its files could be fooled, so it is not run: look at it and install it again with `{APP} mod install {}{}`",
        if source.contains(' ') {
            format!("\"{source}\"")
        } else {
            source
        },
        if entry.workspace.is_some() {
            " --workspace"
        } else {
            ""
        }
    )
}

/// Why a mod's files are not the ones installed (`None`: they are): the
/// check every command makes right before it starts. A lock entry an older
/// pondlet wrote, a folder that is a link, a file added, gone or changed.
pub fn files_problem(config_dir: &Path, entry: &LockEntry, root: &Path) -> Option<String> {
    if is_legacy(entry) {
        return Some(legacy_problem(entry));
    }
    match verify_files(root) {
        Ok(now) if now == entry.digest => None,
        Ok(_) => Some(format!(
            "its files changed since it was installed; {}",
            what_update_does(config_dir, entry)
        )),
        Err(error) => Some(error),
    }
}

/// Checks an installed mod against what its lock entry recorded. With
/// `digest`, also its files ([`verify_files`]): what every command does
/// before it starts - an action, a panel and an event alike.
pub fn check(config_dir: &Path, entry: &LockEntry, digest: bool) -> Installed {
    let root = root(config_dir, entry);
    let fail = |manifest: Option<Manifest>, problem: String| Installed {
        entry: entry.clone(),
        root: root.clone(),
        manifest,
        problem: Some(problem),
    };
    if is_legacy(entry) {
        return fail(pondlet_core::mods::load(&root).ok(), legacy_problem(entry));
    }
    // A mod's folder that is a link (or a junction) could be pointed
    // elsewhere after the check: refused before anything is read in it.
    if let Err(problem) = refuse_link_root(&root) {
        return fail(None, problem);
    }
    let manifest = match pondlet_core::mods::load(&root) {
        Ok(manifest) => manifest,
        Err(errors) => {
            return fail(
                None,
                format!(
                    "its manifest no longer reads: {}",
                    errors
                        .0
                        .first()
                        .map(ToString::to_string)
                        .unwrap_or_default()
                ),
            );
        }
    };
    if manifest.id != entry.id {
        return fail(
            Some(manifest.clone()),
            format!("its manifest now says id '{}'", manifest.id),
        );
    }
    if manifest.permissions != entry.permissions || manifest.command_lines() != entry.commands {
        return fail(
            Some(manifest),
            format!(
                "its permissions or command lines changed since it was installed; {}",
                what_update_does(config_dir, entry)
            ),
        );
    }
    if let Err(why) = manifest.compatible(env!("CARGO_PKG_VERSION")) {
        return fail(Some(manifest), why);
    }
    if digest && let Some(problem) = files_problem(config_dir, entry, &root) {
        return fail(Some(manifest), problem);
    }
    Installed {
        entry: entry.clone(),
        root,
        manifest: Some(manifest),
        problem: None,
    }
}

/// What `mod update <id>` does for a mod whose installed copy changed - said
/// only as far as it is true for this mod (`mod update` is what makes it so;
/// `tests/mods.rs` holds each case to it).
fn what_update_does(config_dir: &Path, entry: &LockEntry) -> String {
    let id = &entry.id;
    match &entry.source {
        // A workspace's mod installed where it is: the copy is the source.
        Source::Path { path } if Path::new(path) == root(config_dir, entry) => format!(
            "`{APP} mod update {id}` shows what changed and trusts it as it is now (asking first if it would run or do more)"
        ),
        Source::Path { path } if !Path::new(path).is_dir() => format!(
            "the folder it was installed from ({path}) is gone, so `{APP} mod update` cannot restore it: install it again from a folder that holds it (`{APP} mod install <folder>`)"
        ),
        _ => format!(
            "`{APP} mod update {id}` installs it again from {} (asking first if that would run or do more than you said yes to)",
            entry.source.describe()
        ),
    }
}

/// The mods that run for `workspace` (or, with `None`, the user's alone):
/// the workspace's own, then the user's whose id it does not use. Each is
/// checked against its lock entry, files included.
pub fn installed(config_dir: &Path, workspace: Option<&Path>) -> Result<Vec<Installed>, String> {
    let lock = Lock::read(config_dir)?;
    let workspace = workspace.map(|dir| dir.to_string_lossy().into_owned());
    let mut out: BTreeMap<String, Installed> = BTreeMap::new();
    if let Some(workspace) = &workspace {
        for entry in lock
            .mods
            .iter()
            .filter(|entry| entry.workspace.as_deref() == Some(workspace.as_str()))
        {
            out.insert(entry.id.clone(), check(config_dir, entry, true));
        }
    }
    for entry in lock.mods.iter().filter(|entry| entry.workspace.is_none()) {
        out.entry(entry.id.clone())
            .or_insert_with(|| check(config_dir, entry, true));
    }
    Ok(out.into_values().collect())
}

/// A workspace's mods on disk that this user has not installed: listed, not
/// run.
pub fn untrusted(config_dir: &Path, workspace: &Path) -> Vec<String> {
    let lock = Lock::read(config_dir).unwrap_or_default();
    let key = workspace.to_string_lossy();
    let Ok(dir) = std::fs::read_dir(workspace_mods(workspace)) else {
        return Vec::new();
    };
    let mut out: Vec<String> = dir
        .flatten()
        .filter(|entry| {
            entry
                .path()
                .join(pondlet_core::mods::manifest_name())
                .is_file()
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|id| lock.find(id, Some(&key)).is_none())
        .collect();
    out.sort();
    out
}

/// A mod's folder that is itself a link or a junction is refused: the
/// files under it could be swapped for others by pointing it elsewhere,
/// and the walk below refuses links only beneath the folder.
pub fn refuse_link_root(dir: &Path) -> Result<(), String> {
    let meta =
        std::fs::symlink_metadata(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "{} is a link (or a junction); a mod's folder is copied, never linked",
            dir.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    Ok(())
}

/// One file as the walk found it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    /// Its path within the mod's folder, `/`-separated.
    relative: String,
    path: PathBuf,
    /// Whether it is executable (Unix; always `false` on Windows).
    executable: bool,
    /// What the file system says of it: size, times, identity
    /// ([`stamp`]). A change to the file moves at least one of them.
    stamp: [u64; 8],
    /// Changed so lately that a change within the same tick of the clock
    /// could leave the stamp as it is: never taken from the cache.
    recent: bool,
}

/// How recent a change is too recent to trust a stamp for: a file system
/// whose clock ticks coarsely (FAT: 2 s) could keep a stamp across a
/// change made within the same tick.
const RACY: std::time::Duration = std::time::Duration::from_secs(3);

#[cfg(unix)]
fn stamp(meta: &std::fs::Metadata, now: std::time::SystemTime) -> ([u64; 8], bool, bool) {
    use std::os::unix::fs::MetadataExt;
    let as_u64 = |value: i64| u64::from_ne_bytes(value.to_ne_bytes());
    let stamp = [
        meta.size(),
        meta.dev(),
        meta.ino(),
        as_u64(meta.mtime()),
        as_u64(meta.mtime_nsec()),
        as_u64(meta.ctime()),
        as_u64(meta.ctime_nsec()),
        u64::from(meta.mode()),
    ];
    // The change time cannot be set back by a program, as the modified
    // time can: either one recent and the stamp is not trusted.
    let now_s = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let changed = u64::try_from(meta.ctime().max(meta.mtime())).unwrap_or(u64::MAX);
    let recent = changed.saturating_add(RACY.as_secs()) >= now_s;
    (stamp, recent, meta.mode() & 0o111 != 0)
}

#[cfg(windows)]
fn stamp(meta: &std::fs::Metadata, now: std::time::SystemTime) -> ([u64; 8], bool, bool) {
    use std::os::windows::fs::MetadataExt;
    let stamp = [
        meta.file_size(),
        meta.creation_time(),
        meta.last_write_time(),
        u64::from(meta.file_attributes()),
        0,
        0,
        0,
        0,
    ];
    let recent = meta
        .modified()
        .ok()
        .is_none_or(|modified| now.duration_since(modified).map_or(true, |age| age < RACY));
    (stamp, recent, false)
}

/// Every file of a mod's folder in path order, `.git` left out; a link
/// anywhere beneath it, or a name that is not UTF-8, is refused.
fn walk_all(dir: &Path) -> Result<Vec<Found>, String> {
    let now = std::time::SystemTime::now();
    let mut files = Vec::new();
    walk(dir, dir, now, &mut files)?;
    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(files)
}

fn walk(
    base: &Path,
    dir: &Path,
    now: std::time::SystemTime,
    out: &mut Vec<Found>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("{}: {error}", dir.display()))?;
        let path = entry.path();
        // Asked of the file itself, not read from the folder's listing
        // (which Windows may update late): a link is not followed.
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let kind = meta.file_type();
        if kind.is_symlink() {
            return Err(format!(
                "{} is a link; a mod's files are copied, never linked",
                path.display()
            ));
        }
        if kind.is_dir() {
            if entry.file_name() == ".git" {
                continue;
            }
            walk(base, &path, now, out)?;
        } else {
            let mut parts = Vec::new();
            for part in path
                .strip_prefix(base)
                .map_err(|error| error.to_string())?
                .components()
            {
                parts.push(part.as_os_str().to_str().ok_or_else(|| {
                    format!(
                        "{}: a mod's file names are UTF-8, and this one is not",
                        path.display()
                    )
                })?);
            }
            let (stamp, recent, executable) = stamp(&meta, now);
            out.push(Found {
                relative: parts.join("/"),
                path,
                executable,
                stamp,
                recent,
            });
        }
        if out.len() > MAX_FILES {
            return Err(format!(
                "{} holds more than {MAX_FILES} files",
                base.display()
            ));
        }
    }
    Ok(())
}

/// The digest of the files found: SHA-256 over a framing in which no two
/// different folders read the same - a tag, the number of files, then per
/// file (in path order) the length of its path, the path, its executable
/// bit, its size and the SHA-256 of its contents.
///
/// In: every file's path, contents and (on Unix) executable bit. Out: `.git`
/// (never copied), empty folders (nothing is read from one; a folder with a
/// file is in through the file's path), the other permission bits, owners
/// and times (a copy changes them, and none of them is code).
fn hash_found(files: &[Found]) -> Result<String, String> {
    use super::sha256::{Sha256, hex};
    let mut whole = Sha256::new();
    whole.update(format!("{APP}-mod-digest/1\n").as_bytes());
    whole.update(&(files.len() as u64).to_be_bytes());
    let mut buffer = vec![0_u8; 64 * 1024];
    for found in files {
        let mut contents = Sha256::new();
        let mut size = 0_u64;
        let mut file = std::fs::File::open(&found.path)
            .map_err(|error| format!("{}: {error}", found.path.display()))?;
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|error| format!("{}: {error}", found.path.display()))?;
            if read == 0 {
                break;
            }
            contents.update(&buffer[..read]);
            size += read as u64;
        }
        whole.update(&(found.relative.len() as u64).to_be_bytes());
        whole.update(found.relative.as_bytes());
        whole.update(&[u8::from(found.executable)]);
        whole.update(&size.to_be_bytes());
        whole.update(&contents.finish());
    }
    Ok(format!("{DIGEST}{}", hex(&whole.finish())))
}

/// A digest of a mod's folder, read whole ([`hash_found`]): what `install`
/// and `update` record. A folder that is a link, or holds one, is refused:
/// a link would let the files change after the trust decision.
pub fn digest_dir(dir: &Path) -> Result<String, String> {
    refuse_link_root(dir)?;
    hash_found(&walk_all(dir)?)
}

/// What a folder's files were when they were last read whole, and their
/// digest then.
struct Cached {
    files: Vec<(String, bool, [u64; 8])>,
    digest: String,
}

type Shared<T> = std::sync::Mutex<std::collections::HashMap<PathBuf, T>>;

fn cache() -> &'static Shared<Cached> {
    static CACHE: std::sync::OnceLock<Shared<Cached>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn reads() -> &'static Shared<u64> {
    static READS: std::sync::OnceLock<Shared<u64>> = std::sync::OnceLock::new();
    READS.get_or_init(Default::default)
}

/// How many times [`verify_files`] read `dir` whole because what it
/// remembered could not answer: what the tests and the bench count.
pub fn full_reads(dir: &Path) -> u64 {
    reads()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(dir)
        .copied()
        .unwrap_or(0)
}

/// The digest of a mod's folder as it is now, for the check before every
/// run (an action, a panel, an event). Each file is asked what it is
/// (size, times, identity - no contents read); when every one is as it was
/// at the last full read, and none had changed just before it, that read's
/// digest stands. Otherwise - a file added, gone, renamed or changed in any
/// of those - the folder is read whole again. So an event storm on an
/// unchanged mod costs a directory walk per event, not a read of its files.
pub fn verify_files(dir: &Path) -> Result<String, String> {
    refuse_link_root(dir)?;
    let files = walk_all(dir)?;
    let seen: Vec<(String, bool, [u64; 8])> = files
        .iter()
        .map(|found| (found.relative.clone(), found.executable, found.stamp))
        .collect();
    {
        let cache = cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cached) = cache.get(dir)
            && cached.files == seen
        {
            return Ok(cached.digest.clone());
        }
    }
    let digest = hash_found(&files)?;
    *reads()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(dir.to_owned())
        .or_default() += 1;
    let mut cache = cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if files.iter().any(|found| found.recent) {
        cache.remove(dir);
    } else {
        cache.insert(
            dir.to_owned(),
            Cached {
                files: seen,
                digest: digest.clone(),
            },
        );
    }
    Ok(digest)
}

/// Copies a mod's folder: files and folders only (a link is refused), `.git`
/// left out, at most [`MAX_BYTES`] in [`MAX_FILES`] files. On Unix the
/// permission bits come along (a script stays executable).
pub fn copy_dir(source: &Path, destination: &Path) -> Result<(), String> {
    let mut total = 0_u64;
    let mut files = 0_usize;
    copy_into(source, destination, &mut total, &mut files)
}

fn copy_into(
    source: &Path,
    destination: &Path,
    total: &mut u64,
    files: &mut usize,
) -> Result<(), String> {
    std::fs::create_dir_all(destination)
        .map_err(|error| format!("{}: {error}", destination.display()))?;
    let entries =
        std::fs::read_dir(source).map_err(|error| format!("{}: {error}", source.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("{}: {error}", source.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let target = destination.join(entry.file_name());
        if kind.is_symlink() {
            return Err(format!(
                "{} is a link; a mod's files are copied, never linked (a link could change after you said yes)",
                path.display()
            ));
        }
        if kind.is_dir() {
            if entry.file_name() == ".git" {
                continue;
            }
            copy_into(&path, &target, total, files)?;
        } else {
            *files += 1;
            *total += entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            if *files > MAX_FILES || *total > MAX_BYTES {
                return Err(format!(
                    "{} is larger than a mod may be ({MAX_FILES} files, {} MiB)",
                    source.display(),
                    MAX_BYTES / 1024 / 1024
                ));
            }
            std::fs::copy(&path, &target)
                .map_err(|error| format!("{}: {error}", path.display()))?;
        }
    }
    Ok(())
}

/// Deletes a mod's folder, trying again for up to `retry` while something
/// holds a file in it. On failure: the file (or folder) that could not be
/// deleted, and why.
pub fn remove_tree(
    root: &Path,
    retry: std::time::Duration,
) -> Result<(), (PathBuf, std::io::Error)> {
    let deadline = std::time::Instant::now() + retry;
    loop {
        match remove_walk(root) {
            Ok(()) => return Ok(()),
            Err((_, error)) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(failed) => {
                if std::time::Instant::now() >= deadline {
                    return Err(failed);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
}

/// Deletes a folder's files and folders one at a time, so a failure can
/// name the one that stayed.
fn remove_walk(dir: &Path) -> Result<(), (PathBuf, std::io::Error)> {
    let entries = std::fs::read_dir(dir).map_err(|error| (dir.to_owned(), error))?;
    for entry in entries {
        let entry = entry.map_err(|error| (dir.to_owned(), error))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| (path.clone(), error))?;
        if kind.is_dir() {
            remove_walk(&path)?;
        } else {
            remove_file(&path).map_err(|error| (path.clone(), error))?;
        }
    }
    std::fs::remove_dir(dir).map_err(|error| (dir.to_owned(), error))
}

/// Removes a file, read-only or not (a copied mod keeps its files' bits).
fn remove_file(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            let mut permissions = std::fs::symlink_metadata(path)?.permissions();
            if !permissions.readonly() {
                return Err(error);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            std::fs::set_permissions(path, permissions)?;
            std::fs::remove_file(path)
        }
        other => other,
    }
}

/// The user's key bindings for mod actions: `<config>/mods/keys.toml`,
/// `[keys]` mapping one character to `<mod>/<action>`. Keys pondlet itself
/// uses are left out, and said so.
pub fn keys(config_dir: &Path) -> (BTreeMap<char, String>, Vec<String>) {
    let mut keys = BTreeMap::new();
    let mut problems = Vec::new();
    let path = keys_path(config_dir);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return (keys, problems);
    };
    let table: toml::Table = match text.parse() {
        Ok(table) => table,
        Err(error) => {
            problems.push(format!(
                "{}: not valid TOML: {}",
                path.display(),
                error.message()
            ));
            return (keys, problems);
        }
    };
    for key in table.keys() {
        if key != "keys" {
            problems.push(format!(
                "{}: {key}: unknown key; the key here is keys",
                path.display()
            ));
        }
    }
    let Some(toml::Value::Table(bindings)) = table.get("keys") else {
        return (keys, problems);
    };
    for (key, target) in bindings {
        let mut chars = key.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            problems.push(format!(
                "{}: keys.{key}: a binding is one character",
                path.display()
            ));
            continue;
        };
        if RESERVED_KEYS.contains(c) {
            problems.push(format!(
                "{}: keys.{key}: '{c}' is one of {APP}'s own keys",
                path.display()
            ));
            continue;
        }
        match target.as_str() {
            Some(target) if target.split_once('/').is_some() => {
                keys.insert(c, target.to_owned());
            }
            _ => problems.push(format!(
                "{}: keys.{key}: name the action as \"<mod>/<action>\"",
                path.display()
            )),
        }
    }
    (keys, problems)
}

/// The TUI's own keys, which a binding may not take.
pub const RESERVED_KEYS: &str = "qQ?kjgGLwvamcsxudrRbSiMn123456789 ";

/// One mod as it runs for `workspace` (the workspace's own wins), checked
/// against its lock entry, files included; `None` when it is not installed.
pub fn find(
    config_dir: &Path,
    workspace: Option<&Path>,
    id: &str,
) -> Result<Option<Installed>, String> {
    let lock = Lock::read(config_dir)?;
    let key = workspace.map(|dir| dir.to_string_lossy().into_owned());
    let entry = key
        .as_deref()
        .and_then(|key| lock.find(id, Some(key)))
        .or_else(|| lock.find(id, None));
    Ok(entry.map(|entry| check(config_dir, entry, true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, contents) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        dir
    }

    /// The old digest hashed `path \0 contents \xff` for each file, so one
    /// file could read as two: `a` = `X` and `b` = `Y` hashed as one file
    /// `a` = `X\xffb\0Y`. Each file's path and contents are framed by their
    /// lengths now, and the number of files is in.
    #[test]
    fn two_files_never_read_as_one() {
        let two = folder(&[("a", b"X"), ("b", b"Y")]);
        let one = folder(&[("a", b"X\xffb\0Y")]);
        let two = digest_dir(two.path()).unwrap();
        let one = digest_dir(one.path()).unwrap();
        assert_ne!(two, one);
        assert!(two.starts_with("sha256:"), "{two}");
        assert_eq!(two.len(), "sha256:".len() + 64, "{two}");
    }

    #[test]
    fn what_the_digest_covers() {
        let base = folder(&[("run.sh", b"echo hi\n"), ("lib/x.sh", b"x\n")]);
        let digest = digest_dir(base.path()).unwrap();
        // The same files elsewhere: the same digest.
        let copy = folder(&[("lib/x.sh", b"x\n"), ("run.sh", b"echo hi\n")]);
        assert_eq!(digest_dir(copy.path()).unwrap(), digest);
        // `.git` and an empty folder are out.
        std::fs::create_dir_all(copy.path().join(".git")).unwrap();
        std::fs::write(copy.path().join(".git").join("HEAD"), "x").unwrap();
        std::fs::create_dir_all(copy.path().join("empty")).unwrap();
        assert_eq!(digest_dir(copy.path()).unwrap(), digest);
        // A byte appended, a file renamed, a file added: each is another
        // digest.
        let appended = folder(&[("run.sh", b"echo hi\n\n"), ("lib/x.sh", b"x\n")]);
        let renamed = folder(&[("run.sh", b"echo hi\n"), ("lib/y.sh", b"x\n")]);
        let added = folder(&[("run.sh", b"echo hi\n"), ("lib/x.sh", b"x\n"), ("z", b"")]);
        for other in [&appended, &renamed, &added] {
            assert_ne!(digest_dir(other.path()).unwrap(), digest);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = copy.path().join("run.sh");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_ne!(
                digest_dir(copy.path()).unwrap(),
                digest,
                "the executable bit is in"
            );
        }
    }

    fn age(path: &Path) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    /// On Unix a file's change time cannot be set back: a file just aged is
    /// "recent" until RACY has passed.
    fn settle() {
        #[cfg(unix)]
        std::thread::sleep(RACY + std::time::Duration::from_secs(1));
    }

    /// The check before every run reads a mod's folder whole only when a
    /// file moved: an unchanged mod is answered from what was remembered.
    #[test]
    fn the_check_reads_the_files_again_only_when_one_moved() {
        let dir = folder(&[("run.sh", b"echo hi\n"), ("lib/x.sh", b"x\n")]);
        let root = dir.path();
        for file in ["run.sh", "lib/x.sh"] {
            age(&root.join(file));
        }
        settle();
        let installed = digest_dir(root).unwrap();
        assert_eq!(verify_files(root).unwrap(), installed);
        assert_eq!(full_reads(root), 1);
        for _ in 0..50 {
            assert_eq!(verify_files(root).unwrap(), installed);
        }
        assert_eq!(full_reads(root), 1, "an unchanged mod was read again");
        // The same size, other bytes: its times moved, so it is read again.
        std::fs::write(root.join("run.sh"), b"echo yo\n").unwrap();
        assert_ne!(verify_files(root).unwrap(), installed);
        assert_eq!(full_reads(root), 2);
        // Just changed: too recent to trust its stamp, read every time.
        assert_ne!(verify_files(root).unwrap(), installed);
        assert_eq!(full_reads(root), 3);
        // Back as it was, aged: remembered again. A file gone is seen by
        // the walk, and the folder is read again.
        std::fs::write(root.join("run.sh"), b"echo hi\n").unwrap();
        age(&root.join("run.sh"));
        settle();
        assert_eq!(verify_files(root).unwrap(), installed);
        let reads = full_reads(root);
        assert_eq!(verify_files(root).unwrap(), installed);
        assert_eq!(full_reads(root), reads);
        std::fs::remove_file(root.join("lib/x.sh")).unwrap();
        assert_ne!(verify_files(root).unwrap(), installed);
        assert_eq!(full_reads(root), reads + 1);
    }
}
