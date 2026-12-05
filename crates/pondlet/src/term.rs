//! The user's own terminal, for `attach`: its size, raw mode, and reading
//! keys and resizes from it.
//!
//! Raw mode is restored on every way out: the [`RawMode`] guard's drop
//! (a normal return or an error), a panic (a hook restores first), and a
//! signal or console close (a handler restores and exits). Restoring twice
//! is harmless; [`restore`] is idempotent.

use std::io;
use std::sync::Mutex;

/// What the user's terminal sends while attached.
pub enum Input {
    Bytes(Vec<u8>),
    Resize(u16, u16),
    /// The terminal is going away (a signal, a closed console, end of input).
    Closed,
}

/// The terminal's size in cells, when stdout is one.
pub fn size() -> Option<(u16, u16)> {
    sys::size()
}

static SAVED: Mutex<Option<sys::Saved>> = Mutex::new(None);

/// Puts the terminal in raw mode until the guard drops.
pub struct RawMode(());

impl RawMode {
    pub fn enable() -> io::Result<Self> {
        let saved = sys::enable_raw()?;
        *SAVED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(saved);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
        Ok(Self(()))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        restore();
    }
}

/// Puts the terminal back as it was. Idempotent.
pub fn restore() {
    let saved = SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(saved) = saved {
        sys::restore(&saved);
    }
}

/// Starts reading the terminal on threads of its own; everything it reads
/// arrives on the returned channel.
pub fn input() -> std::sync::mpsc::Receiver<Input> {
    let (sender, receiver) = std::sync::mpsc::channel();
    sys::spawn_input(sender);
    receiver
}

/// One key press as the Windows console reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub virtual_key: u16,
    /// The character the key produced, if any (control characters
    /// included: Ctrl-] is `0x1d`).
    pub character: Option<char>,
    /// `dwControlKeyState`.
    pub control: u32,
}

const RIGHT_ALT: u32 = 0x0001;
const LEFT_ALT: u32 = 0x0002;
const RIGHT_CTRL: u32 = 0x0004;
const LEFT_CTRL: u32 = 0x0008;
const SHIFT: u32 = 0x0010;

/// The bytes a VT terminal sends for `key`: its character (with ESC in
/// front when Alt alone is held), or the VT sequence of a cursor, editing or
/// function key, with xterm's modifier parameter. A key with neither (a bare
/// modifier, a key with no VT meaning) sends nothing.
pub fn key_bytes(key: &Key) -> Vec<u8> {
    let alt = key.control & (LEFT_ALT | RIGHT_ALT) != 0;
    let ctrl = key.control & (LEFT_CTRL | RIGHT_CTRL) != 0;
    let shift = key.control & SHIFT != 0;
    if let Some(character) = key.character {
        let mut out = Vec::new();
        // Ctrl+Alt is AltGr on many layouts: the character is what it typed.
        if alt && !ctrl {
            out.push(0x1b);
        }
        let mut buffer = [0_u8; 4];
        out.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
        return out;
    }
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let letter = |final_byte: char| -> Vec<u8> {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{final_byte}").into_bytes()
        } else {
            format!("\x1b[{final_byte}").into_bytes()
        }
    };
    let tilde = |number: u8| -> Vec<u8> {
        if modifier > 1 {
            format!("\x1b[{number};{modifier}~").into_bytes()
        } else {
            format!("\x1b[{number}~").into_bytes()
        }
    };
    let function = |final_byte: char| -> Vec<u8> {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{final_byte}").into_bytes()
        } else {
            format!("\x1bO{final_byte}").into_bytes()
        }
    };
    match key.virtual_key {
        0x26 => letter('A'),
        0x28 => letter('B'),
        0x27 => letter('C'),
        0x25 => letter('D'),
        0x24 => letter('H'),
        0x23 => letter('F'),
        0x2D => tilde(2),
        0x2E => tilde(3),
        0x21 => tilde(5),
        0x22 => tilde(6),
        0x70 => function('P'),
        0x71 => function('Q'),
        0x72 => function('R'),
        0x73 => function('S'),
        0x74 => tilde(15),
        0x75 => tilde(17),
        0x76 => tilde(18),
        0x77 => tilde(19),
        0x78 => tilde(20),
        0x79 => tilde(21),
        0x7A => tilde(23),
        0x7B => tilde(24),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(virtual_key: u16, character: Option<char>, control: u32) -> Vec<u8> {
        key_bytes(&Key {
            virtual_key,
            character,
            control,
        })
    }

    #[test]
    fn characters_pass_through_control_ones_included() {
        assert_eq!(key(0x41, Some('a'), 0), b"a");
        assert_eq!(key(0xDD, Some('\u{1d}'), LEFT_CTRL), b"\x1d");
        assert_eq!(key(0x0D, Some('\r'), 0), b"\r");
        assert_eq!(key(0, Some('語'), 0), "語".as_bytes());
        assert_eq!(key(0x41, Some('a'), LEFT_ALT), b"\x1ba");
        // AltGr (Ctrl+Alt) types the character, no ESC.
        assert_eq!(key(0x51, Some('@'), RIGHT_ALT | LEFT_CTRL), b"@");
    }

    #[test]
    fn special_keys_become_vt_sequences() {
        assert_eq!(key(0x26, None, 0), b"\x1b[A");
        assert_eq!(key(0x25, None, LEFT_CTRL), b"\x1b[1;5D");
        assert_eq!(key(0x2E, None, 0), b"\x1b[3~");
        assert_eq!(key(0x22, None, SHIFT), b"\x1b[6;2~");
        assert_eq!(key(0x70, None, 0), b"\x1bOP");
        assert_eq!(key(0x7B, None, 0), b"\x1b[24~");
        // A bare modifier sends nothing.
        assert!(key(0x11, None, LEFT_CTRL).is_empty());
    }
}

#[cfg(unix)]
mod sys {
    use super::*;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::mpsc::Sender;

    pub struct Saved(libc::termios);

    pub fn size() -> Option<(u16, u16)> {
        // SAFETY: TIOCGWINSZ fills a winsize; zeroed is a valid start.
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: fd 1 and a valid out-pointer.
        let ok = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut size) } == 0;
        (ok && size.ws_col > 0 && size.ws_row > 0).then_some((size.ws_col, size.ws_row))
    }

    pub fn enable_raw() -> io::Result<Saved> {
        // SAFETY: a zeroed termios is a valid out-buffer.
        let mut original: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: fd 0 and a valid out-pointer.
        if unsafe { libc::tcgetattr(0, &mut original) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw = original;
        // SAFETY: cfmakeraw only edits the struct.
        unsafe { libc::cfmakeraw(&mut raw) };
        // SAFETY: fd 0 and a valid termios.
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Saved(original))
    }

    pub fn restore(saved: &Saved) {
        // SAFETY: fd 0 and the termios read at enable.
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &saved.0) };
    }

    static SIGNAL_PIPE: AtomicI32 = AtomicI32::new(-1);

    extern "C" fn on_signal(signal: libc::c_int) {
        let fd = SIGNAL_PIPE.load(Ordering::Relaxed);
        if fd >= 0 {
            let byte: u8 = if signal == libc::SIGWINCH { b'w' } else { b'q' };
            // SAFETY: write is async-signal-safe.
            unsafe { libc::write(fd, (&raw const byte).cast(), 1) };
        }
    }

    pub fn spawn_input(sender: Sender<Input>) {
        let mut fds = [0; 2];
        // SAFETY: an out-array of two fds.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } == 0 {
            SIGNAL_PIPE.store(fds[1], Ordering::Relaxed);
            let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            // SAFETY: a handler that only writes one byte to a pipe.
            unsafe {
                libc::signal(libc::SIGWINCH, handler);
                libc::signal(libc::SIGTERM, handler);
                libc::signal(libc::SIGHUP, handler);
            }
            let signals = sender.clone();
            let read_end = fds[0];
            std::thread::spawn(move || {
                let mut byte = 0_u8;
                loop {
                    // SAFETY: a blocking one-byte read from our own pipe.
                    let read = unsafe { libc::read(read_end, (&raw mut byte).cast(), 1) };
                    if read == 0 {
                        return;
                    }
                    if read < 0 {
                        continue;
                    }
                    let message = if byte == b'w' {
                        match size() {
                            Some((cols, rows)) => Input::Resize(cols, rows),
                            None => continue,
                        }
                    } else {
                        // Restore before anything else can go wrong.
                        super::restore();
                        Input::Closed
                    };
                    if signals.send(message).is_err() {
                        return;
                    }
                }
            });
        }
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            loop {
                // SAFETY: fd 0 and a buffer of the length passed.
                let read = unsafe { libc::read(0, buffer.as_mut_ptr().cast(), buffer.len()) };
                if read == 0 {
                    let _ = sender.send(Input::Closed);
                    return;
                }
                if read < 0 {
                    if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    let _ = sender.send(Input::Closed);
                    return;
                }
                let bytes = buffer[..read as usize].to_vec();
                if sender.send(Input::Bytes(bytes)).is_err() {
                    return;
                }
            }
        });
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::sync::mpsc::Sender;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT,
        CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
        ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT, GetConsoleCP, GetConsoleMode,
        GetConsoleOutputCP, GetConsoleScreenBufferInfo, GetStdHandle, INPUT_RECORD, KEY_EVENT,
        ReadConsoleInputW, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCP,
        SetConsoleCtrlHandler, SetConsoleMode, SetConsoleOutputCP, WINDOW_BUFFER_SIZE_EVENT,
    };

    pub struct Saved {
        input_mode: CONSOLE_MODE,
        output_mode: CONSOLE_MODE,
        input_cp: u32,
        output_cp: u32,
    }

    fn handles() -> (HANDLE, HANDLE) {
        // SAFETY: plain calls; the handles are the process's own.
        unsafe {
            (
                GetStdHandle(STD_INPUT_HANDLE),
                GetStdHandle(STD_OUTPUT_HANDLE),
            )
        }
    }

    pub fn size() -> Option<(u16, u16)> {
        let (_, output) = handles();
        // SAFETY: a zeroed info is a valid out-buffer.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the stdout handle and a valid out-pointer.
        if unsafe { GetConsoleScreenBufferInfo(output, &mut info) } == 0 {
            return None;
        }
        let window = info.srWindow;
        let cols = u16::try_from(window.Right - window.Left + 1).ok()?;
        let rows = u16::try_from(window.Bottom - window.Top + 1).ok()?;
        (cols > 0 && rows > 0).then_some((cols, rows))
    }

    unsafe extern "system" fn on_ctrl(kind: u32) -> windows_sys::core::BOOL {
        if matches!(
            kind,
            CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT | CTRL_BREAK_EVENT
        ) {
            restore_saved();
        }
        0
    }

    fn restore_saved() {
        super::restore();
    }

    pub fn enable_raw() -> io::Result<Saved> {
        let (input, output) = handles();
        let mut input_mode = 0;
        let mut output_mode = 0;
        // SAFETY: console handles and out-pointers.
        unsafe {
            if GetConsoleMode(input, &mut input_mode) == 0
                || GetConsoleMode(output, &mut output_mode) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let saved = Saved {
            input_mode,
            output_mode,
            // SAFETY: plain calls.
            input_cp: unsafe { GetConsoleCP() },
            // SAFETY: plain call.
            output_cp: unsafe { GetConsoleOutputCP() },
        };
        // Key events are read as records and turned into bytes here
        // (`key_bytes`), not with ENABLE_VIRTUAL_TERMINAL_INPUT: under a
        // pseudo console that mode can hand the program win32-input-mode
        // sequences (`ESC [ 17;29;0;1;8;1 _`) instead of the bytes typed.
        let raw_input = (input_mode
            & !(ENABLE_LINE_INPUT
                | ENABLE_ECHO_INPUT
                | ENABLE_PROCESSED_INPUT
                | ENABLE_VIRTUAL_TERMINAL_INPUT))
            | ENABLE_WINDOW_INPUT;
        let raw_output = output_mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING | ENABLE_PROCESSED_OUTPUT;
        // SAFETY: console handles and modes; a failure is reported after
        // putting back what was changed.
        unsafe {
            if SetConsoleMode(input, raw_input) == 0 {
                return Err(io::Error::last_os_error());
            }
            if SetConsoleMode(output, raw_output) == 0 {
                let error = io::Error::last_os_error();
                SetConsoleMode(input, input_mode);
                return Err(error);
            }
            SetConsoleCP(65001);
            SetConsoleOutputCP(65001);
            SetConsoleCtrlHandler(Some(on_ctrl), 1);
        }
        Ok(saved)
    }

    pub fn restore(saved: &Saved) {
        let (input, output) = handles();
        // SAFETY: console handles and the modes read at enable.
        unsafe {
            SetConsoleMode(input, saved.input_mode);
            SetConsoleMode(output, saved.output_mode);
            SetConsoleCP(saved.input_cp);
            SetConsoleOutputCP(saved.output_cp);
            SetConsoleCtrlHandler(Some(on_ctrl), 0);
        }
    }

    pub fn spawn_input(sender: Sender<Input>) {
        std::thread::spawn(move || {
            let (input, _) = handles();
            // SAFETY: zeroed INPUT_RECORDs are valid out-buffers.
            let mut records: [INPUT_RECORD; 64] = unsafe { std::mem::zeroed() };
            let mut pending_high: Option<u16> = None;
            loop {
                let mut count = 0_u32;
                // SAFETY: the console input handle and a buffer of 64 records.
                let ok = unsafe {
                    ReadConsoleInputW(
                        input,
                        records.as_mut_ptr(),
                        records.len() as u32,
                        &mut count,
                    )
                };
                if ok == 0 {
                    let _ = sender.send(Input::Closed);
                    return;
                }
                let mut bytes = Vec::new();
                for record in &records[..count as usize] {
                    match u32::from(record.EventType) {
                        KEY_EVENT_TYPE => {
                            // SAFETY: the event type says which union field is set.
                            let key = unsafe { record.Event.KeyEvent };
                            // SAFETY: as above.
                            let unit = unsafe { key.uChar.UnicodeChar };
                            if key.bKeyDown == 0 {
                                continue;
                            }
                            // A character outside the BMP arrives as two
                            // records, one surrogate each.
                            let character = match (pending_high.take(), unit) {
                                (None, 0xD800..=0xDBFF) => {
                                    pending_high = Some(unit);
                                    continue;
                                }
                                (Some(high), 0xDC00..=0xDFFF) => {
                                    char::decode_utf16([high, unit]).next().and_then(Result::ok)
                                }
                                (_, 0) => None,
                                (_, unit) => char::from_u32(u32::from(unit)),
                            };
                            let typed = super::key_bytes(&super::Key {
                                virtual_key: key.wVirtualKeyCode,
                                character,
                                control: key.dwControlKeyState,
                            });
                            for _ in 0..key.wRepeatCount.max(1) {
                                bytes.extend_from_slice(&typed);
                            }
                        }
                        RESIZE_TYPE => {
                            if let Some((cols, rows)) = size()
                                && sender.send(Input::Resize(cols, rows)).is_err()
                            {
                                return;
                            }
                        }
                        _ => {}
                    }
                }
                if !bytes.is_empty() && sender.send(Input::Bytes(bytes)).is_err() {
                    return;
                }
            }
        });
    }

    const KEY_EVENT_TYPE: u32 = KEY_EVENT;
    const RESIZE_TYPE: u32 = WINDOW_BUFFER_SIZE_EVENT;
}
