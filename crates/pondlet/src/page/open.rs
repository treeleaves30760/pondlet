//! Opening the page in the person's browser - the one process `pondlet
//! page` starts, once per run of the command (never per request; `--no-open`
//! starts none).
//!
//! The sign-in address carries a one-time key, and a command line can be
//! read by other users on some systems (`/proc/<pid>/cmdline` on Linux). So
//! the browser is not handed the address: it is handed a file in the
//! config directory's `run/` folder that redirects to it (`<meta
//! http-equiv="refresh">`, no script). The file is readable by the user
//! alone - mode 0600 on Unix, *(review)* a protected DACL granting only the
//! user's SID on Windows, whatever its folder would give it - and it never
//! outlives its key: the daemon removes it when the key is spent, when the
//! key expires (even if the browser was already signed in and never traded
//! it) and at `page stop`.

use std::path::Path;

/// Writes the redirect file for `sign_in` and opens it in the default
/// browser. Returns why it could not, if it could not.
pub fn open(config_dir: &Path, sign_in: &str) -> Result<(), String> {
    let file = super::open_file(config_dir);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    // The address is ours (loopback, a port, a hex key): nothing in it
    // needs escaping, but it is checked rather than trusted.
    if !sign_in
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || ":/.#=[]".contains(c))
    {
        return Err("the address has unexpected characters".to_owned());
    }
    let html = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\">\
         <meta http-equiv=\"refresh\" content=\"0; url={sign_in}\"><title>pondlet</title>"
    );
    write_private(&file, &html).map_err(|error| error.to_string())?;
    launch(&file)
}

/// *(review)* Removes the redirect file: with `key`, only if it holds that
/// key (a newer `pondlet page` may have written one for a newer key);
/// without, whatever it holds.
pub fn remove_open_file(config_dir: &Path, key: Option<&str>) {
    let file = super::open_file(config_dir);
    let holds = match key {
        None => true,
        Some(key) => std::fs::read_to_string(&file).is_ok_and(|text| text.contains(key)),
    };
    if holds {
        let _ = std::fs::remove_file(&file);
    }
}

#[cfg(unix)]
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(path);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())
}

/// *(review)* Created new with a protected DACL that grants the current
/// user, and nobody else, access: the folder's inheritable entries (a
/// config directory outside the profile, on `D:\`, may give every user
/// read) do not reach it.
#[cfg(windows)]
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::ptr;
    use windows_sys::Win32::Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL};

    let sddl: Vec<u16> = format!("D:P(A;;FA;;;{})", windows::current_user_sid()?)
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: a NUL-terminated SDDL string and an out-pointer, freed with
    // LocalFree below.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let _ = std::fs::remove_file(path);
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated path and attributes that outlive the call.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_WRITE,
            0,
            &attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        )
    };
    let created = if handle == INVALID_HANDLE_VALUE {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(handle)
    };
    // SAFETY: allocated by ConvertStringSecurityDescriptor…; CreateFileW
    // copied what it needed.
    unsafe { LocalFree(descriptor) };
    // SAFETY: a file handle this function owns from here on.
    let mut file = unsafe { std::fs::File::from_raw_handle(created?) };
    file.write_all(text.as_bytes())
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::ptr;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// The current user's SID as a string (`S-1-5-21-…`), as the endpoint
    /// builds its pipe's DACL from.
    pub fn current_user_sid() -> io::Result<String> {
        let mut token = ptr::null_mut();
        // SAFETY: the pseudo-handle and an out-pointer; the token is
        // closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut needed = 0_u32;
        // SAFETY: a size query with a null buffer.
        unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed) };
        // u64s: aligned for TOKEN_USER.
        let mut buffer = vec![0_u64; (needed as usize).div_ceil(8).max(1)];
        // SAFETY: the buffer is at least `needed` bytes.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        };
        let error = io::Error::last_os_error();
        // SAFETY: opened above.
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(error);
        }
        // SAFETY: the buffer holds a TOKEN_USER written above.
        let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut text = ptr::null_mut();
        // SAFETY: a valid SID and an out-pointer, freed with LocalFree.
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a NUL-terminated wide string from the call above.
        let string = unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
        };
        // SAFETY: allocated by ConvertSidToStringSidW.
        unsafe { LocalFree(text.cast()) };
        Ok(string)
    }
}

fn launch(file: &Path) -> Result<(), String> {
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler").arg(file);
        command
    } else if cfg!(target_os = "macos") {
        let mut command = std::process::Command::new("open");
        command.arg(file);
        command
    } else {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(file);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_goes_only_with_its_own_key() {
        let temp = tempfile::tempdir().unwrap();
        let file = crate::page::open_file(temp.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        write_private(&file, "url=http://127.0.0.1:1/#k=aaaa").unwrap();
        remove_open_file(temp.path(), Some("bbbb"));
        assert!(file.exists(), "removed for another key");
        remove_open_file(temp.path(), Some("aaaa"));
        assert!(!file.exists(), "kept past its key");
        write_private(&file, "url=http://127.0.0.1:1/#k=cccc").unwrap();
        remove_open_file(temp.path(), None);
        assert!(!file.exists(), "kept past page stop");
        // Nothing there: nothing to do, nothing fails.
        remove_open_file(temp.path(), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_the_users_alone() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("page-open.html");
        write_private(&file, "x").unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// The DACL of the file is protected and has one entry: the user's.
    #[cfg(windows)]
    #[test]
    fn the_file_is_the_users_alone() {
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::{
            ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
        };
        use windows_sys::Win32::Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce,
            GetSecurityDescriptorControl, SE_DACL_PROTECTED,
        };
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("page-open.html");
        write_private(&file, "x").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
        let wide: Vec<u16> = file.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut dacl: *mut ACL = ptr::null_mut();
        let mut descriptor = ptr::null_mut();
        // SAFETY: a NUL-terminated path and out-pointers; freed below.
        let status = unsafe {
            GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(status, 0);
        let mut control = 0_u16;
        let mut revision = 0_u32;
        // SAFETY: a descriptor from the call above.
        unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) };
        assert_ne!(control & SE_DACL_PROTECTED, 0, "the DACL inherits");
        let mut sids = Vec::new();
        // SAFETY: `dacl` points into `descriptor`.
        let count = unsafe { (*dacl).AceCount };
        for index in 0..u32::from(count) {
            let mut ace = ptr::null_mut();
            // SAFETY: index < AceCount.
            assert_ne!(unsafe { GetAce(dacl, index, &mut ace) }, 0);
            // SAFETY: every ACE starts with a header.
            let header = unsafe { *(ace as *const ACE_HEADER) };
            assert_eq!(header.AceType, 0, "only an access-allowed entry");
            let allowed = ace as *const ACCESS_ALLOWED_ACE;
            // SAFETY: the SID starts at SidStart.
            let sid = unsafe { (&raw const (*allowed).SidStart).cast_mut() };
            let mut text = ptr::null_mut();
            // SAFETY: a valid SID; freed with LocalFree.
            assert_ne!(unsafe { ConvertSidToStringSidW(sid.cast(), &mut text) }, 0);
            // SAFETY: NUL-terminated.
            let string = unsafe {
                let len = (0..).take_while(|&i| *text.add(i) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
            };
            // SAFETY: allocated by the call above.
            unsafe { LocalFree(text.cast()) };
            sids.push(string);
        }
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(descriptor) };
        assert_eq!(sids, vec![windows::current_user_sid().unwrap()]);
    }
}
