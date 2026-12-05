//! Windows job objects, to count every process a command or the daemon
//! ever starts - including ones that exited at once, which no snapshot of
//! the process table would see. A process is started suspended, put in a
//! fresh job, then resumed, so not even its first instruction runs outside
//! the job.

use std::process::{Child, Command};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenThread, PROCESS_SET_QUOTA, PROCESS_TERMINATE, ResumeThread,
    THREAD_SUSPEND_RESUME,
};

pub struct Job(HANDLE);

// SAFETY: a job handle may be used from any thread.
unsafe impl Send for Job {}
// SAFETY: as above.
unsafe impl Sync for Job {}

impl Job {
    /// A job that ends everything in it when the test lets go of it.
    pub fn new() -> Self {
        // SAFETY: null attributes and name create an anonymous job.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        assert!(!job.is_null(), "CreateJobObjectW failed");
        // SAFETY: an all-zero limit struct is valid.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: pointer and size describe `limits`.
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        };
        assert_ne!(ok, 0, "SetInformationJobObject failed");
        Self(job)
    }

    pub fn assign(&self, pid: u32) {
        // SAFETY: plain calls; handles are closed.
        unsafe {
            let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            assert!(!process.is_null(), "OpenProcess({pid}) failed");
            let ok = AssignProcessToJobObject(self.0, process);
            CloseHandle(process);
            assert_ne!(
                ok,
                0,
                "AssignProcessToJobObject failed: {}",
                std::io::Error::last_os_error()
            );
        }
    }

    /// Every process that has ever been in the job.
    pub fn total_processes(&self) -> u32 {
        // SAFETY: an all-zero struct is a valid out-buffer.
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: pointer and size describe `info`.
        let ok = unsafe {
            QueryInformationJobObject(
                self.0,
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                std::mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(ok, 0, "QueryInformationJobObject failed");
        info.TotalProcesses
    }

    /// Starts `command` suspended, puts it in this job, resumes it.
    pub fn spawn(&self, command: &mut Command) -> Child {
        use std::os::windows::process::CommandExt;
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        // No console of its own: a console host would be one more process
        // in the job that the command did not start.
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(CREATE_SUSPENDED | DETACHED_PROCESS);
        let child = command.spawn().expect("spawn suspended");
        self.assign(child.id());
        resume(child.id());
        child
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: owned handle; closing it ends what is left in the job.
        unsafe { CloseHandle(self.0) };
    }
}

fn resume(pid: u32) {
    // SAFETY: a thread snapshot, walked and closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        assert!(snapshot != INVALID_HANDLE_VALUE, "thread snapshot failed");
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        let mut resumed = 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    ResumeThread(thread);
                    CloseHandle(thread);
                    resumed += 1;
                }
            }
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        assert!(resumed > 0, "no thread of {pid} to resume");
    }
}

/// A process's CPU time (user + kernel) so far, in milliseconds.
pub fn cpu_ms(pid: u32) -> f64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain calls; the handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        assert!(!process.is_null(), "OpenProcess({pid}) failed");
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let ok = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        CloseHandle(process);
        assert_ne!(ok, 0, "GetProcessTimes failed");
        let ticks =
            |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        (ticks(kernel) + ticks(user)) as f64 / 10_000.0
    }
}
