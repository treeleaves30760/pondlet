//! The per-user IPC endpoint and its byte streams.
//!
//! - **Windows:** a named pipe, `\\.\pipe\<APP>-<hash of the config dir>`.
//!   Its DACL grants access to the current user's SID and nobody else
//!   (protected: nothing inherited), it rejects remote clients, and the
//!   daemon creates its first instance with `FILE_FLAG_FIRST_PIPE_INSTANCE`,
//!   so a name somebody else already holds fails the start instead of being
//!   shared. A client checks that the process serving the pipe runs as its
//!   own user before it sends anything, and connects at identification
//!   level, so the server cannot impersonate it.
//! - **Unix:** a socket at `<config>/run/serve.sock` in a directory made
//!   `0700`, the socket itself `0600`, and the daemon checks each peer's uid.
//!   When that path is too long for `sun_path`, the socket goes to
//!   `/tmp/<APP>-<uid>/<hash>.sock`, a `0700` directory it verifies it owns.
//!
//! Both sides use overlapped I/O on Windows, so one thread can read a
//! connection while another writes it (a subscription, an attached
//! terminal); a synchronous pipe handle would serialise the two. A
//! shutdown ends a connection for good on both: a read pending then or
//! issued later returns end-of-stream, a write an error (on Windows each
//! operation also waits on the pipe's "shut" event, set by the shutdown).

use std::io::{self, Read, Write};
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;

use pondlet_core::APP;

/// Where the daemon for one config directory listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// What people and `<APP>_SOCKET` see.
    pub display: String,
    #[cfg(unix)]
    pub path: PathBuf,
}

/// The endpoint for `config_dir`, which must exist (its canonical form is
/// what makes every process agree on the name).
pub fn endpoint_for(config_dir: &Path) -> io::Result<Endpoint> {
    let canonical = pondlet_core::paths::canonical(config_dir)?;
    let key = pondlet_core::paths::cwd_key(&canonical.to_string_lossy());
    let hash = crate::util::fnv1a(key.as_bytes());
    #[cfg(windows)]
    {
        Ok(Endpoint {
            display: format!(r"\\.\pipe\{APP}-{hash:016x}"),
        })
    }
    #[cfg(unix)]
    {
        // sun_path is 108 bytes on Linux and 104 on the BSDs; leave room.
        let preferred = canonical.join("run").join("serve.sock");
        let path = if preferred.as_os_str().len() < 100 {
            preferred
        } else {
            // SAFETY: getuid cannot fail.
            let uid = unsafe { libc::getuid() };
            PathBuf::from(format!("/tmp/{APP}-{uid}")).join(format!("{hash:016x}.sock"))
        };
        Ok(Endpoint {
            display: path.to_string_lossy().into_owned(),
            path,
        })
    }
}

/// One connection. Cheap to clone: clones share the stream, so one thread
/// can read while another writes.
#[derive(Clone)]
pub struct Conn {
    inner: Arc<sys::Stream>,
}

impl Conn {
    /// Ends the connection for both sides; a read blocked on another thread
    /// returns end-of-stream.
    pub fn shutdown(&self) {
        self.inner.shutdown();
    }

    /// The peer's process id, where the platform tells.
    pub fn peer_pid(&self) -> Option<u32> {
        self.inner.peer_pid()
    }
}

impl Read for &Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for &Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The daemon's side.
pub struct Listener {
    inner: sys::Listener,
}

impl Listener {
    /// Starts listening. `AlreadyExists` when another process holds the
    /// endpoint.
    pub fn bind(endpoint: &Endpoint) -> io::Result<Self> {
        Ok(Self {
            inner: sys::Listener::bind(endpoint)?,
        })
    }

    /// The next client. Blocks.
    pub fn accept(&mut self) -> io::Result<Conn> {
        Ok(Conn {
            inner: Arc::new(self.inner.accept()?),
        })
    }
}

/// Connects to the daemon. `NotFound` or `ConnectionRefused` when none is
/// listening.
pub fn connect(endpoint: &Endpoint) -> io::Result<Conn> {
    Ok(Conn {
        inner: Arc::new(sys::connect(endpoint)?),
    })
}

/// Whether `error` from [`connect`] means "nobody is listening".
pub fn is_not_running(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// Removes what a dead daemon left of its endpoint (a socket file on Unix;
/// nothing on Windows, where a pipe dies with its last handle).
pub fn remove_stale(endpoint: &Endpoint) {
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(&endpoint.path);
    }
    #[cfg(windows)]
    {
        let _ = endpoint;
    }
}

#[cfg(unix)]
mod sys {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};

    pub struct Stream(UnixStream);

    impl Stream {
        pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
            (&self.0).read(buf)
        }
        pub fn write(&self, buf: &[u8]) -> io::Result<usize> {
            (&self.0).write(buf)
        }
        pub fn shutdown(&self) {
            let _ = self.0.shutdown(std::net::Shutdown::Both);
        }
        pub fn peer_pid(&self) -> Option<u32> {
            peer(&self.0).and_then(|(_, pid)| pid)
        }
    }

    /// The peer's uid and, where available, pid.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn peer(stream: &UnixStream) -> Option<(u32, Option<u32>)> {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: a valid fd and an out-buffer of the size passed.
        let result = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut cred).cast(),
                &mut len,
            )
        };
        (result == 0).then(|| (cred.uid, u32::try_from(cred.pid).ok()))
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    fn peer(stream: &UnixStream) -> Option<(u32, Option<u32>)> {
        let mut uid: libc::uid_t = 0;
        let mut gid: libc::gid_t = 0;
        // SAFETY: a valid fd and two out-pointers.
        let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
        (result == 0).then_some((uid, None))
    }

    pub struct Listener {
        listener: UnixListener,
    }

    fn private_dir(dir: &Path) -> io::Result<()> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let metadata = std::fs::symlink_metadata(dir)?;
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        if !metadata.is_dir() || metadata.uid() != me {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not a directory owned by this user", dir.display()),
            ));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }

    impl Listener {
        pub fn bind(endpoint: &Endpoint) -> io::Result<Self> {
            let dir = endpoint
                .path
                .parent()
                .ok_or_else(|| io::Error::other("the socket path has no directory"))?;
            private_dir(dir)?;
            // The caller holds the daemon lock, so a socket file here is a
            // dead daemon's - unless something still answers on it.
            if UnixStream::connect(&endpoint.path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "another daemon is listening",
                ));
            }
            let _ = std::fs::remove_file(&endpoint.path);
            // No umask around the bind: the mask is the whole process's, and
            // a directory another thread created meanwhile came out without
            // its search bit (0700 & !0177 = 0600) and could not be entered.
            // The directory is the user's alone (`private_dir`, 0700), so
            // nobody else reaches the socket before it is made 0600 here.
            let listener = UnixListener::bind(&endpoint.path)?;
            std::fs::set_permissions(&endpoint.path, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self { listener })
        }

        pub fn accept(&mut self) -> io::Result<Stream> {
            loop {
                let (stream, _) = self.listener.accept()?;
                // SAFETY: getuid cannot fail.
                let me = unsafe { libc::getuid() };
                match peer(&stream) {
                    Some((uid, _)) if uid == me => return Ok(Stream(stream)),
                    // Another user got through the directory's permissions
                    // (root, or a misconfigured fallback): drop it unread.
                    _ => drop(stream),
                }
            }
        }
    }

    /// Connects, then checks before anything is sent that the socket's folder
    /// is this user's own and `0700`, and that the process listening runs as
    /// this user - as the daemon checks its peers. The fallback folder in
    /// `/tmp` has a predictable name another local user could create first.
    pub fn connect(endpoint: &Endpoint) -> io::Result<Stream> {
        let stream = UnixStream::connect(&endpoint.path)?;
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        if let Some(dir) = endpoint.path.parent() {
            owner_only_dir(dir, me)?;
        }
        match peer(&stream) {
            Some((uid, _)) if uid == me => Ok(Stream(stream)),
            Some((uid, _)) => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "the endpoint {} is served by another user (uid {uid}); not talking to it",
                    endpoint.display
                ),
            )),
            None => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "cannot tell who serves the endpoint {}; not talking to it",
                    endpoint.display
                ),
            )),
        }
    }

    /// `dir` is a real directory (not a link), owned by `me`, with no access
    /// for group or others.
    pub(super) fn owner_only_dir(dir: &Path, me: libc::uid_t) -> io::Result<()> {
        let metadata = std::fs::symlink_metadata(dir)?;
        if !metadata.is_dir() || metadata.uid() != me || metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} is not a 0700 directory owned by this user (owner uid {}, mode {:o}); \
                     not talking to the endpoint in it",
                    dir.display(),
                    metadata.uid(),
                    metadata.mode() & 0o777
                ),
            ));
        }
        Ok(())
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND,
        ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY,
        ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, GetLastError,
        HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
        GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, INFINITE, OpenProcess, OpenProcessToken,
        PROCESS_QUERY_LIMITED_INFORMATION, SetEvent, WaitForMultipleObjects,
    };

    /// An owned handle, closed on drop.
    pub struct Handle(pub HANDLE);

    impl Handle {
        pub fn new(raw: HANDLE) -> io::Result<Self> {
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(raw))
            }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: owned, closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    // SAFETY: kernel handles may be used from any thread.
    unsafe impl Send for Handle {}
    // SAFETY: overlapped I/O on one handle from several threads is supported,
    // each operation with its own OVERLAPPED and event.
    unsafe impl Sync for Handle {}

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn error(code: u32) -> io::Error {
        io::Error::from_raw_os_error(code as i32)
    }

    pub struct Stream {
        pipe: Handle,
        server: bool,
        /// Set once by [`Stream::shutdown`], never reset: every read and
        /// write waits on it beside its own completion, so one issued after
        /// the shutdown ends at once, as on Unix.
        shut: Handle,
        /// The same, read without a system call before an operation starts.
        is_shut: AtomicBool,
    }

    impl Stream {
        fn new(pipe: Handle, server: bool) -> io::Result<Self> {
            // SAFETY: null attributes and name; manual-reset, unsignalled.
            let shut = Handle::new(unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) })?;
            Ok(Self {
                pipe,
                server,
                shut,
                is_shut: AtomicBool::new(false),
            })
        }

        /// One overlapped read or write, waited for - or ended by a shutdown.
        fn io(&self, read: bool, buf: *mut u8, len: usize) -> io::Result<usize> {
            if self.is_shut.load(Ordering::SeqCst) {
                return finish(read, ERROR_OPERATION_ABORTED);
            }
            let len = u32::try_from(len).unwrap_or(u32::MAX);
            // SAFETY: null attributes and name; manual-reset, unsignalled.
            let event = Handle::new(unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) })?;
            // SAFETY: an all-zero OVERLAPPED is valid; its event is set below.
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event.0;
            // SAFETY: `buf` is valid for `len` bytes for the whole operation,
            // which is waited for before this function returns; the byte
            // count pointer is null as overlapped I/O requires.
            let started = unsafe {
                if read {
                    ReadFile(self.pipe.0, buf, len, ptr::null_mut(), &mut overlapped)
                } else {
                    WriteFile(self.pipe.0, buf, len, ptr::null_mut(), &mut overlapped)
                }
            };
            if started == 0 {
                // SAFETY: plain call.
                let code = unsafe { GetLastError() };
                if code != ERROR_IO_PENDING {
                    return finish(read, code);
                }
                // Pending: its completion or the shutdown, whichever is
                // first. A shutdown that came between the look at
                // `is_shut` and the start cancelled nothing, but its event
                // is set, so this wait ends at once.
                let handles = [event.0, self.shut.0];
                // SAFETY: two live handles; no timeout.
                let woke = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                if woke != WAIT_OBJECT_0 {
                    // SAFETY: this operation's own OVERLAPPED, still live.
                    unsafe { CancelIoEx(self.pipe.0, &overlapped) };
                }
            }
            let mut done = 0_u32;
            // SAFETY: the same handle and OVERLAPPED; the operation has ended
            // or was cancelled, so this waits only for its completion to be
            // posted. What it read before a cancel is still returned.
            if unsafe { GetOverlappedResult(self.pipe.0, &overlapped, &mut done, 1) } == 0 {
                // SAFETY: plain call.
                return finish(read, unsafe { GetLastError() });
            }
            Ok(done as usize)
        }

        pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            self.io(true, buf.as_mut_ptr(), buf.len())
        }

        pub fn write(&self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            // WriteFile does not write through the pointer.
            self.io(false, buf.as_ptr().cast_mut(), buf.len())
        }

        /// Ends this connection's reads and writes for good, from any
        /// thread, as often as called: those pending end now, those issued
        /// later at once (a read with end-of-stream, a write with an error).
        pub fn shutdown(&self) {
            self.is_shut.store(true, Ordering::SeqCst);
            // SAFETY: a live event handle.
            unsafe { SetEvent(self.shut.0) };
            // SAFETY: cancels this handle's pending I/O on every thread.
            unsafe { CancelIoEx(self.pipe.0, ptr::null()) };
        }

        pub fn peer_pid(&self) -> Option<u32> {
            let mut pid = 0_u32;
            // SAFETY: a live pipe handle and an out-pointer.
            let ok = unsafe {
                if self.server {
                    GetNamedPipeClientProcessId(self.pipe.0, &mut pid)
                } else {
                    GetNamedPipeServerProcessId(self.pipe.0, &mut pid)
                }
            };
            (ok != 0).then_some(pid)
        }
    }

    /// End of stream for a read; an error for a write.
    fn finish(read: bool, code: u32) -> io::Result<usize> {
        let closed = matches!(
            code,
            ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA | ERROR_OPERATION_ABORTED
        );
        if read && closed {
            Ok(0)
        } else if closed {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, error(code)))
        } else {
            Err(error(code))
        }
    }

    /// The `TOKEN_USER` of a process, in a buffer aligned for it.
    fn token_user(process: HANDLE) -> io::Result<Vec<u64>> {
        let mut token = ptr::null_mut();
        // SAFETY: a process handle and an out-pointer.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Handle::new(token)?;
        let mut needed = 0_u32;
        // SAFETY: a size query with a null buffer.
        unsafe { GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &mut needed) };
        let mut buffer = vec![0_u64; (needed as usize).div_ceil(8).max(1)];
        // SAFETY: the buffer is at least `needed` bytes.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(buffer)
    }

    fn sid_of(buffer: &[u64]) -> *mut core::ffi::c_void {
        // SAFETY: `buffer` holds a TOKEN_USER written by GetTokenInformation.
        unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    /// The current user's SID as a string (`S-1-5-21-…`).
    pub fn current_user_sid() -> io::Result<String> {
        // SAFETY: the pseudo-handle needs no closing.
        let buffer = token_user(unsafe { GetCurrentProcess() })?;
        let mut text = ptr::null_mut();
        // SAFETY: a valid SID and an out-pointer, freed with LocalFree.
        if unsafe { ConvertSidToStringSidW(sid_of(&buffer), &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a NUL-terminated wide string from the call above.
        let sid = unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
        };
        // SAFETY: allocated by ConvertSidToStringSidW.
        unsafe { LocalFree(text.cast()) };
        Ok(sid)
    }

    /// Whether `pid` runs as the current user.
    fn runs_as_me(pid: u32) -> io::Result<bool> {
        // SAFETY: plain call; the result is checked.
        let process =
            Handle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
        let theirs = token_user(process.0)?;
        // SAFETY: the pseudo-handle needs no closing.
        let mine = token_user(unsafe { GetCurrentProcess() })?;
        // SAFETY: two valid SIDs.
        Ok(unsafe { EqualSid(sid_of(&theirs), sid_of(&mine)) } != 0)
    }

    /// A security descriptor granting the current user, and only them, full
    /// access. Protected, so nothing is inherited into it.
    pub struct Security {
        descriptor: PSECURITY_DESCRIPTOR,
        pub attributes: SECURITY_ATTRIBUTES,
    }

    // SAFETY: the descriptor is immutable after creation and owned here.
    unsafe impl Send for Security {}

    impl Security {
        pub fn owner_only() -> io::Result<Self> {
            let sddl = wide(&format!("D:P(A;;GA;;;{})", current_user_sid()?));
            let mut descriptor = ptr::null_mut();
            // SAFETY: a NUL-terminated SDDL string and an out-pointer, freed
            // with LocalFree on drop.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                descriptor,
                attributes: SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: descriptor,
                    bInheritHandle: 0,
                },
            })
        }
    }

    impl Drop for Security {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptor….
            unsafe { LocalFree(self.descriptor) };
        }
    }

    pub struct Listener {
        name: Vec<u16>,
        security: Security,
        /// The instance the next client will connect to.
        pending: Option<Handle>,
    }

    impl Listener {
        fn instance(&self, first: bool) -> io::Result<Handle> {
            let mut flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
            if first {
                flags |= FILE_FLAG_FIRST_PIPE_INSTANCE;
            }
            // SAFETY: a NUL-terminated name and attributes that outlive the call.
            let raw = unsafe {
                CreateNamedPipeW(
                    self.name.as_ptr(),
                    flags,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    64 * 1024,
                    64 * 1024,
                    0,
                    &self.security.attributes,
                )
            };
            if raw == INVALID_HANDLE_VALUE {
                // SAFETY: plain call.
                let code = unsafe { GetLastError() };
                if first && code == ERROR_ACCESS_DENIED {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "another process holds the endpoint",
                    ));
                }
                return Err(error(code));
            }
            Handle::new(raw)
        }

        pub fn bind(endpoint: &Endpoint) -> io::Result<Self> {
            let mut listener = Self {
                name: wide(&endpoint.display),
                security: Security::owner_only()?,
                pending: None,
            };
            listener.pending = Some(listener.instance(true)?);
            Ok(listener)
        }

        pub fn accept(&mut self) -> io::Result<Stream> {
            let pipe = match self.pending.take() {
                Some(pipe) => pipe,
                None => self.instance(false)?,
            };
            // SAFETY: as in `Stream::io`.
            let event = Handle::new(unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) })?;
            // SAFETY: all-zero is a valid OVERLAPPED.
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event.0;
            // SAFETY: a live pipe and an OVERLAPPED that outlives the wait.
            if unsafe { ConnectNamedPipe(pipe.0, &mut overlapped) } == 0 {
                // SAFETY: plain call.
                match unsafe { GetLastError() } {
                    ERROR_PIPE_CONNECTED => {}
                    ERROR_IO_PENDING => {
                        let mut done = 0;
                        // SAFETY: as above.
                        if unsafe { GetOverlappedResult(pipe.0, &overlapped, &mut done, 1) } == 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    code => return Err(error(code)),
                }
            }
            // A fresh instance before handing this one out, so a client
            // connecting meanwhile waits rather than finds no daemon.
            self.pending = Some(self.instance(false)?);
            Stream::new(pipe, true)
        }
    }

    pub fn connect(endpoint: &Endpoint) -> io::Result<Stream> {
        let name = wide(&endpoint.display);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            // SAFETY: a NUL-terminated name; the result is checked.
            let raw = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    ptr::null_mut(),
                )
            };
            if raw != INVALID_HANDLE_VALUE {
                let stream = Stream::new(Handle::new(raw)?, false)?;
                let pid = stream.peer_pid().ok_or_else(io::Error::last_os_error)?;
                if !runs_as_me(pid).unwrap_or(false) {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!(
                            "the endpoint {} is served by a process (pid {pid}) that does not \
                             run as this user; not talking to it",
                            endpoint.display
                        ),
                    ));
                }
                return Ok(stream);
            }
            // SAFETY: plain call.
            match unsafe { GetLastError() } {
                ERROR_FILE_NOT_FOUND => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "no daemon is listening",
                    ));
                }
                ERROR_PIPE_BUSY if std::time::Instant::now() < deadline => {
                    // Every instance is mid-handover; wait for the next one.
                    // SAFETY: a NUL-terminated name.
                    unsafe { WaitNamedPipeW(name.as_ptr(), 2_000) };
                }
                code => return Err(error(code)),
            }
        }
    }

    #[cfg(test)]
    pub fn pipe_dacl_user_sids(conn: &super::Conn) -> io::Result<Vec<String>> {
        use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
        use windows_sys::Win32::Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce,
        };
        let mut dacl: *mut ACL = ptr::null_mut();
        let mut descriptor = ptr::null_mut();
        // SAFETY: a live handle and out-pointers; the descriptor is freed below.
        let status = unsafe {
            GetSecurityInfo(
                conn.inner.pipe.0,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != 0 {
            return Err(error(status));
        }
        let mut sids = Vec::new();
        // SAFETY: `dacl` points into `descriptor`, alive until LocalFree.
        let count = unsafe { (*dacl).AceCount };
        for index in 0..u32::from(count) {
            let mut ace = ptr::null_mut();
            // SAFETY: index < AceCount.
            if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
                continue;
            }
            // SAFETY: every ACE starts with a header; type 0 is ACCESS_ALLOWED.
            let header = unsafe { *(ace as *const ACE_HEADER) };
            if header.AceType != 0 {
                sids.push(format!("deny-or-other-ace-type-{}", header.AceType));
                continue;
            }
            let allowed = ace as *const ACCESS_ALLOWED_ACE;
            // SAFETY: the SID starts at SidStart.
            let sid = unsafe { (&raw const (*allowed).SidStart).cast_mut() };
            let mut text = ptr::null_mut();
            // SAFETY: a valid SID; freed with LocalFree.
            if unsafe { ConvertSidToStringSidW(sid.cast(), &mut text) } != 0 {
                // SAFETY: NUL-terminated.
                let string = unsafe {
                    let len = (0..).take_while(|&i| *text.add(i) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
                };
                // SAFETY: allocated by the call above.
                unsafe { LocalFree(text.cast()) };
                sids.push(string);
            }
        }
        // SAFETY: allocated by GetSecurityInfo.
        unsafe { LocalFree(descriptor) };
        Ok(sids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    fn pair(config: &Path) -> (Endpoint, std::thread::JoinHandle<Conn>, Listener) {
        let endpoint = endpoint_for(config).unwrap();
        let listener = Listener::bind(&endpoint).unwrap();
        let client_endpoint = endpoint.clone();
        let client = std::thread::spawn(move || connect(&client_endpoint).unwrap());
        (endpoint, client, listener)
    }

    #[test]
    fn a_line_goes_each_way_and_reads_and_writes_overlap() {
        let temp = tempfile::tempdir().unwrap();
        let (_endpoint, client, mut listener) = pair(temp.path());
        let server = listener.accept().unwrap();
        let client = client.join().unwrap();

        // The server blocks in a read on one thread while it writes on
        // another: the shape of a subscription.
        let reading = {
            let server = server.clone();
            std::thread::spawn(move || {
                let mut line = String::new();
                BufReader::new(&server).read_line(&mut line).unwrap();
                line
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        (&server).write_all(b"from server\n").unwrap();
        let mut line = String::new();
        let mut client_reader = BufReader::new(&client);
        client_reader.read_line(&mut line).unwrap();
        assert_eq!(line, "from server\n");
        (&client).write_all(b"from client\n").unwrap();
        assert_eq!(reading.join().unwrap(), "from client\n");

        // Dropping one end is end-of-stream for the other.
        drop(server);
        line.clear();
        assert_eq!(client_reader.read_line(&mut line).unwrap(), 0);
    }

    #[test]
    fn a_second_listener_on_one_endpoint_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let endpoint = endpoint_for(temp.path()).unwrap();
        let _first = Listener::bind(&endpoint).unwrap();
        let second = Listener::bind(&endpoint);
        assert_eq!(
            second.err().map(|error| error.kind()),
            Some(io::ErrorKind::AlreadyExists)
        );
    }

    #[test]
    fn nobody_listening_reads_as_not_running() {
        let temp = tempfile::tempdir().unwrap();
        let endpoint = endpoint_for(temp.path()).unwrap();
        let error = connect(&endpoint).err().unwrap();
        assert!(is_not_running(&error), "{error:?}");
    }

    #[test]
    fn a_shutdown_unblocks_a_reader_on_another_thread() {
        let temp = tempfile::tempdir().unwrap();
        let (_endpoint, client, mut listener) = pair(temp.path());
        let server = listener.accept().unwrap();
        let _client = client.join().unwrap();
        let reader = {
            let server = server.clone();
            within(move || {
                let mut buffer = [0_u8; 8];
                (&server)
                    .read(&mut buffer)
                    .map_err(|error| error.to_string())
            })
        };
        // Usually the read is pending by now; if the reader has not got that
        // far, it starts after the shutdown. Either way it must end.
        std::thread::sleep(std::time::Duration::from_millis(100));
        server.shutdown();
        assert_eq!(answer(&reader, "the read"), Ok(0));
    }

    /// Runs `body` on a thread of its own; [`answer`] waits for its result
    /// with a bound, so an operation that never ends fails the test instead
    /// of hanging it.
    fn within<T: Send + 'static>(
        body: impl FnOnce() -> T + Send + 'static,
    ) -> std::sync::mpsc::Receiver<T> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(body());
        });
        rx
    }

    fn answer<T>(rx: &std::sync::mpsc::Receiver<T>, what: &str) -> T {
        rx.recv_timeout(std::time::Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("{what} did not end in 60 s"))
    }

    #[test]
    fn a_read_after_a_shutdown_is_the_end_of_the_stream() {
        let temp = tempfile::tempdir().unwrap();
        let (_endpoint, client, mut listener) = pair(temp.path());
        let server = listener.accept().unwrap();
        let _client = client.join().unwrap();
        server.shutdown();
        let reader = {
            let server = server.clone();
            within(move || {
                let mut buffer = [0_u8; 8];
                (&server)
                    .read(&mut buffer)
                    .map_err(|error| error.to_string())
            })
        };
        assert_eq!(answer(&reader, "a read after the shutdown"), Ok(0));
    }

    #[test]
    fn a_write_after_a_shutdown_fails() {
        let temp = tempfile::tempdir().unwrap();
        let (_endpoint, client, mut listener) = pair(temp.path());
        let server = listener.accept().unwrap();
        let _client = client.join().unwrap();
        server.shutdown();
        let writer = {
            let server = server.clone();
            within(move || {
                (&server)
                    .write_all(b"too late")
                    .map_err(|error| error.kind())
            })
        };
        assert_eq!(
            answer(&writer, "a write after the shutdown"),
            Err(io::ErrorKind::BrokenPipe)
        );
    }

    #[test]
    fn a_second_shutdown_is_harmless() {
        let temp = tempfile::tempdir().unwrap();
        let (_endpoint, client, mut listener) = pair(temp.path());
        let server = listener.accept().unwrap();
        let _client = client.join().unwrap();
        server.shutdown();
        let other = server.clone();
        within(move || other.shutdown());
        server.shutdown();
        let reader = within(move || {
            let mut buffer = [0_u8; 8];
            (&server)
                .read(&mut buffer)
                .map_err(|error| error.to_string())
        });
        assert_eq!(answer(&reader, "a read after two shutdowns"), Ok(0));
    }

    /// What the daemon's connection guard and the TUI's streams do: a
    /// thread keeps a clone and reads in a loop; another shuts the
    /// connection, here certainly while the reader is between two reads.
    /// The reader must end and let go of its clone, so the pipe closes and
    /// the other side sees the end.
    #[test]
    fn a_reader_between_reads_ends_and_lets_the_connection_close() {
        let temp = tempfile::tempdir().unwrap();
        let (_endpoint, client, mut listener) = pair(temp.path());
        let server = listener.accept().unwrap();
        let client = client.join().unwrap();
        (&client).write_all(b"one").unwrap();
        let (between_tx, between_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let reader = {
            let server = server.clone();
            within(move || {
                let mut buffer = [0_u8; 3];
                let mut reads = Vec::new();
                loop {
                    let read = (&server)
                        .read(&mut buffer)
                        .map_err(|error| error.to_string());
                    let end = !matches!(read, Ok(n) if n > 0);
                    reads.push(read);
                    if end {
                        return reads;
                    }
                    // Between two reads: the shutdown comes now.
                    between_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                }
            })
        };
        between_rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the first read");
        server.shutdown();
        go_tx.send(()).unwrap();
        assert_eq!(answer(&reader, "the reader"), vec![Ok(3), Ok(0)]);
        // The reader's clone is gone: this is the last, and with it the pipe.
        assert_eq!(Arc::strong_count(&server.inner), 1);
        drop(server);
        let peer = within(move || {
            let mut buffer = [0_u8; 8];
            (&client)
                .read(&mut buffer)
                .map_err(|error| error.to_string())
        });
        assert_eq!(answer(&peer, "the other side's read"), Ok(0));
    }

    #[cfg(windows)]
    #[test]
    fn the_pipe_admits_the_current_user_only() {
        let temp = tempfile::tempdir().unwrap();
        let (_endpoint, client, mut listener) = pair(temp.path());
        let _server = listener.accept().unwrap();
        let client = client.join().unwrap();
        let sids = sys::pipe_dacl_user_sids(&client).unwrap();
        assert_eq!(sids, vec![sys::current_user_sid().unwrap()]);
        assert_eq!(client.peer_pid(), Some(std::process::id()));
    }

    #[cfg(unix)]
    #[test]
    fn the_socket_and_its_directory_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let endpoint = endpoint_for(temp.path()).unwrap();
        // A folder that was left open to others is narrowed first: the bind
        // no longer narrows the process's mask, so the folder is what keeps
        // others from the socket until it is made 0600.
        let dir = endpoint.path.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _listener = Listener::bind(&endpoint).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&endpoint.path), 0o600);
        assert_eq!(mode(dir), 0o700);
    }

    /// The client checks the folder and the peer before it sends anything:
    /// a folder others can reach (or another owner's) is refused, as an
    /// error that is not "nobody is listening".
    #[cfg(unix)]
    #[test]
    fn a_client_will_not_talk_through_a_folder_others_can_reach() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let endpoint = endpoint_for(temp.path()).unwrap();
        let _listener = Listener::bind(&endpoint).unwrap();
        let dir = endpoint.path.parent().unwrap().to_owned();
        assert!(connect(&endpoint).is_ok());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = connect(&endpoint).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        assert!(!is_not_running(&error));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        assert!(sys::owner_only_dir(&dir, me).is_ok());
        assert!(sys::owner_only_dir(&dir, me.wrapping_add(1)).is_err());
    }
}
