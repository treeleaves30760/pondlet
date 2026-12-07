//! A terminal's whole process tree, so it can be ended as one.
//!
//! **Windows:** the process is put in a job object as soon as it exists, and
//! every process it starts afterwards is in the job too. `kill` terminates
//! the job. The job is created with `KILL_ON_JOB_CLOSE`, so when the tree is
//! dropped - the terminal is gone, or the daemon itself died - anything still
//! in it is ended by the OS: nothing outlives its terminal.
//!
//! A process can start a child in the instant between its own creation and
//! its assignment to the job, and that child would escape. `kill` closes the
//! gap by also walking the process table for descendants of the root (by
//! parent id, and only processes created after the root, so a recycled pid
//! is never mistaken for one) and ending those as well.
//!
//! **Unix:** the PTY makes the process a session and process-group leader,
//! and its descendants inherit the group. `kill` sends `SIGKILL` to the group.
//! Dropping the tree does the same to the group (only the group: the process
//! itself may already be reaped), so a program that exits by itself leaves
//! nothing it started in the background, as on Windows. That holds for a
//! process that was a group leader when it was adopted; for any other, the
//! group is not its own and is never signalled. A descendant that
//! deliberately leaves the group (`setsid`, a daemon) is out of reach, as on
//! any Unix. A group id is not reused while the group has a member, so the
//! signal reaches only what the process left behind.

use std::io;

/// One terminal's process tree.
pub struct ProcessTree {
    pid: u32,
    #[cfg(windows)]
    job: windows::Job,
    #[cfg(windows)]
    created: u64,
    /// The process led its own process group when it was adopted.
    #[cfg(unix)]
    leads_group: bool,
}

impl ProcessTree {
    /// Takes charge of the tree rooted at `pid`, which must be alive.
    pub fn adopt(pid: u32) -> io::Result<Self> {
        #[cfg(windows)]
        {
            let (job, created) = windows::adopt(pid)?;
            Ok(Self { pid, job, created })
        }
        #[cfg(unix)]
        {
            let raw = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
            // SAFETY: a plain query; -1 (no such process) is not a leader.
            let leads_group = unsafe { libc::getpgid(raw) } == raw;
            Ok(Self { pid, leads_group })
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Ends every process in the tree. Returns once the kill is issued.
    pub fn kill(&self) -> io::Result<()> {
        #[cfg(windows)]
        {
            windows::kill(&self.job, self.pid, self.created)
        }
        #[cfg(unix)]
        {
            let pid = libc::pid_t::try_from(self.pid).map_err(io::Error::other)?;
            // SAFETY: plain syscalls on a pid we started; a group that is
            // already gone yields ESRCH, which is not an error here.
            let group = unsafe { libc::kill(-pid, libc::SIGKILL) };
            let own = unsafe { libc::kill(pid, libc::SIGKILL) };
            if group == 0 || own == 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

/// *(Unix)* Ends what the process left running in its group, when the tree
/// is no longer wanted - the terminal retired, or its owner dropped it.
#[cfg(unix)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        if !self.leads_group {
            return;
        }
        if let Ok(pid) = libc::pid_t::try_from(self.pid) {
            // SAFETY: a plain syscall to the group the process led; a group
            // with no member left yields ESRCH, which is what we want.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

/// Whether a process with this pid is running (a zombie counts as gone).
pub fn is_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        windows::is_alive(pid)
    }
    #[cfg(unix)]
    {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // SAFETY: signal 0 only checks for existence and permission.
        let exists = unsafe { libc::kill(pid, 0) } == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !exists {
            return false;
        }
        #[cfg(target_os = "linux")]
        {
            // A zombie still answers signal 0; its state letter is `Z`.
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                && let Some((_, rest)) = stat.rsplit_once(')')
                && rest.trim_start().starts_with('Z')
            {
                return false;
            }
        }
        #[cfg(target_os = "macos")]
        {
            // A zombie still answers signal 0. Asked for its BSD info with a
            // non-zero `arg`, XNU looks among zombies too and says `SZOMB`;
            // a process it cannot find at all (`ESRCH`) has ended since the
            // signal, or is a zombie that lookup skipped: gone either way.
            // SAFETY: `proc_bsdinfo` is plain data, so all-zero is a valid
            // value, and the call writes at most `size` bytes into it.
            let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
            // SAFETY: `info` is valid for writes of `size` bytes.
            let read = unsafe {
                libc::proc_pidinfo(
                    pid,
                    libc::PROC_PIDTBSDINFO,
                    1,
                    (&mut info as *mut libc::proc_bsdinfo).cast(),
                    size,
                )
            };
            if read == size {
                if info.pbi_status == libc::SZOMB {
                    return false;
                }
            } else if io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                return false;
            }
        }
        true
    }
}

/// The pids whose parent is `pid`, where the platform makes that cheap to
/// ask (Windows, Linux); `None` elsewhere.
///
/// Only children created at or after `pid` itself count. A process keeps
/// the pid of its parent after that parent died, and pids are reused: on
/// Windows a stranger's process can name as its parent a pid that now
/// belongs to someone else, and must never be taken for a child (a forced
/// `serve stop` ends what this returns). When `pid`'s own creation time
/// cannot be read, nothing is returned as its child.
pub fn child_pids(pid: u32) -> Option<Vec<u32>> {
    #[cfg(windows)]
    {
        let table = windows::process_table().ok()?;
        let rows = table
            .into_iter()
            .filter(|&(child, parent)| parent == pid && child != pid)
            .map(|(child, parent)| (child, parent, windows::created(child)));
        Some(
            children_of(pid, windows::created(pid), rows)
                .into_iter()
                .filter(|&child| is_alive(child))
                .collect(),
        )
    }
    #[cfg(target_os = "linux")]
    {
        let mut rows = Vec::new();
        for entry in std::fs::read_dir("/proc").ok()?.flatten() {
            let Some(child) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            if let Some((state, parent, started)) = linux_stat(&stat)
                && parent == pid
                && state != "Z"
            {
                rows.push((child, parent, Some(started)));
            }
        }
        let own = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| linux_stat(&stat).map(|(_, _, started)| started));
        Some(children_of(pid, own, rows))
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

/// From `(pid, parent pid, creation time)` rows, the children of `parent`
/// created no earlier than `parent_created` (a row whose time is unknown is
/// not one; with the parent's own time unknown, none is).
#[cfg(any(windows, target_os = "linux", test))]
fn children_of(
    parent: u32,
    parent_created: Option<u64>,
    rows: impl IntoIterator<Item = (u32, u32, Option<u64>)>,
) -> Vec<u32> {
    let Some(born) = parent_created else {
        return Vec::new();
    };
    rows.into_iter()
        .filter(|&(child, of, created)| {
            of == parent && child != parent && created.is_some_and(|time| time >= born)
        })
        .map(|(child, _, _)| child)
        .collect()
}

/// `/proc/<pid>/stat`: (state, parent pid, start time in clock ticks since
/// boot) - fields 3, 4 and 22, counted after the parenthesised command,
/// which may itself hold spaces and parentheses.
#[cfg(target_os = "linux")]
fn linux_stat(stat: &str) -> Option<(&str, u32, u64)> {
    let (_, rest) = stat.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let state = *fields.first()?;
    let parent = fields.get(1)?.parse().ok()?;
    let started = fields.get(19)?.parse().ok()?;
    Some((state, parent, started))
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::mem;
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
        WaitForSingleObject,
    };

    /// An owned handle, closed on drop.
    struct Handle(HANDLE);

    impl Handle {
        fn new(raw: HANDLE) -> io::Result<Self> {
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(raw))
            }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle is owned and closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    // SAFETY: a kernel handle may be used and closed from any thread.
    unsafe impl Send for Handle {}
    // SAFETY: the job APIs used here are thread-safe on one handle.
    unsafe impl Sync for Handle {}

    pub(super) struct Job(Handle);

    const EXIT_KILLED: u32 = 1;

    fn open(pid: u32, access: u32) -> io::Result<Handle> {
        // SAFETY: plain call; a null result is turned into an error.
        Handle::new(unsafe { OpenProcess(access, 0, pid) })
    }

    fn creation_time(process: &Handle) -> io::Result<u64> {
        let mut times = [FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        }; 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: four valid out-pointers and a live process handle.
        if unsafe { GetProcessTimes(process.0, created, exited, kernel, user) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime))
    }

    pub(super) fn adopt(pid: u32) -> io::Result<(Job, u64)> {
        // SAFETY: null attributes and name create an anonymous job.
        let job = Handle::new(unsafe { CreateJobObjectW(ptr::null(), ptr::null()) })?;
        // SAFETY: an all-zero JOBOBJECT_EXTENDED_LIMIT_INFORMATION is valid.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the pointer and size describe `limits`, which outlives the call.
        let set = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                u32::try_from(mem::size_of_val(&limits)).unwrap_or(u32::MAX),
            )
        };
        if set == 0 {
            return Err(io::Error::last_os_error());
        }
        let process = open(
            pid,
            PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
        )?;
        let created = creation_time(&process)?;
        // SAFETY: both handles are live.
        if unsafe { AssignProcessToJobObject(job.0, process.0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((Job(job), created))
    }

    pub(super) fn kill(job: &Job, pid: u32, created: u64) -> io::Result<()> {
        // Look first: once the root is gone its children still name it as
        // their parent, but looking before is simply the safer order.
        let stragglers = descendants(pid, created);
        // SAFETY: the job handle is live.
        let terminated = unsafe { TerminateJobObject(job.0.0, EXIT_KILLED) } != 0;
        let job_error = (!terminated).then(io::Error::last_os_error);
        for straggler in stragglers {
            if let Ok(process) = open(
                straggler,
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            ) && creation_time(&process).is_ok_and(|time| time >= created)
            {
                // SAFETY: live handle opened with PROCESS_TERMINATE.
                unsafe { TerminateProcess(process.0, EXIT_KILLED) };
            }
        }
        match job_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// When `pid` was created, if it can be opened to ask.
    pub(super) fn created(pid: u32) -> Option<u64> {
        open(pid, PROCESS_QUERY_LIMITED_INFORMATION)
            .and_then(|process| creation_time(&process))
            .ok()
    }

    /// `(pid, parent pid)` for every process.
    pub(super) fn process_table() -> io::Result<Vec<(u32, u32)>> {
        // SAFETY: plain call; the result is checked.
        let snapshot = Handle::new(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
        // SAFETY: an all-zero PROCESSENTRY32W with dwSize set is the
        // documented way to start an enumeration.
        let mut entry: PROCESSENTRY32W = unsafe { mem::zeroed() };
        entry.dwSize = u32::try_from(mem::size_of::<PROCESSENTRY32W>()).unwrap_or(0);
        let mut table = Vec::new();
        // SAFETY: a live snapshot handle and a valid entry pointer.
        let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
        while more {
            table.push((entry.th32ProcessID, entry.th32ParentProcessID));
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
        }
        Ok(table)
    }

    /// Every live descendant of `root` created no earlier than `created`.
    fn descendants(root: u32, created: u64) -> Vec<u32> {
        let Ok(table) = process_table() else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let mut frontier = vec![root];
        while let Some(parent) = frontier.pop() {
            for &(pid, ppid) in &table {
                if ppid == parent && pid != root && pid != 0 && !found.contains(&pid) {
                    let young = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)
                        .and_then(|process| creation_time(&process))
                        .is_ok_and(|time| time >= created);
                    if young {
                        found.push(pid);
                        frontier.push(pid);
                    }
                }
            }
        }
        found
    }

    /// Alive until its process object is signaled. Not "until its exit code
    /// is set": `TerminateProcess` sets that at once and returns, while the
    /// process's handles - a named pipe it serves among them - are closed
    /// only afterwards, and on a busy machine that takes a while. A process
    /// read as gone here holds nothing any more. (Also right for a process
    /// whose exit code happens to be 259, `STILL_ACTIVE`.)
    pub(super) fn is_alive(pid: u32) -> bool {
        if let Ok(process) = open(pid, PROCESS_SYNCHRONIZE) {
            // SAFETY: a live handle opened with SYNCHRONIZE; no wait.
            return unsafe { WaitForSingleObject(process.0, 0) } == WAIT_TIMEOUT;
        }
        // Not allowed to wait on it: what its exit code says.
        let Ok(process) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
            return false;
        };
        let mut code = 0_u32;
        // SAFETY: live handle, valid out-pointer.
        let ok = unsafe { GetExitCodeProcess(process.0, &mut code) } != 0;
        ok && code == STILL_ACTIVE as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_zombie_counts_as_gone() {
        // Not waited on, the child stays a zombie once it ends: signal 0
        // still finds it, and `is_alive` must not.
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while is_alive(child.id()) {
            assert!(
                std::time::Instant::now() < deadline,
                "an ended child that was not waited on still reads as alive"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        child.wait().unwrap();
    }

    #[test]
    fn a_child_older_than_its_parent_is_a_stranger() {
        // Process 100 was created at time 50. 7 and 8 are its children;
        // 9 names 100 as its parent but is older: its real parent died and
        // 100 is a reused pid. 10 is someone else's; 11's time is unknown.
        let rows = [
            (7, 100, Some(50)),
            (8, 100, Some(80)),
            (9, 100, Some(49)),
            (10, 200, Some(90)),
            (11, 100, None),
            (100, 100, Some(50)),
        ];
        assert_eq!(children_of(100, Some(50), rows), [7, 8]);
        // A parent whose own time cannot be read has no children it can
        // vouch for.
        assert!(children_of(100, None, rows).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_proc_stat_fields_are_read_past_an_awkward_command() {
        let stat =
            "4242 (a) b (c)) S 17 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654 1000 10";
        assert_eq!(linux_stat(stat), Some(("S", 17, 987_654)));
    }
}
