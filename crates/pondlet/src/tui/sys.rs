//! The user's terminal while the TUI owns it: entering and leaving the
//! full-screen mode, raw input, the size, and putting everything back on
//! every way out - a normal quit, a panic, Ctrl-C, a closed console window
//! or a signal.
//!
//! Entering writes [`ENTER`]: the alternate screen, the cursor hidden, SGR
//! mouse reports (`?1000` clicks and the wheel, `?1006` coordinates past
//! column 223), bracketed paste (`?2004`) and autowrap off (`?7l`, so a
//! frame wider than a tiny terminal is cut instead of wrapping). Leaving
//! writes [`LEAVE`], which undoes each of them in reverse, then puts the
//! console or tty modes back as they were. Leaving is idempotent; the panic
//! hook and the console's close handler call it too.
//!
//! On Windows the console is read as records, never left with a read
//! pending that matters: one thread blocks in `ReadConsoleInputW` (no
//! timer, no polling - an idle TUI does not wake). Input is in
//! virtual-terminal mode, so each key arrives as the characters of the
//! sequence a VT terminal sends - the same bytes an attached agent wants -
//! and a key that comes as a bare virtual-key code is turned into those
//! bytes ([`crate::term::key_bytes`]). Mouse records (conhost) are turned
//! into SGR reports; Windows Terminal sends SGR reports itself. Quick edit
//! is switched off while the TUI runs, so clicks reach it, and back on (if
//! it was) when it leaves. On Unix the tty is in raw mode
//! ([`crate::term::RawMode`]) and read by [`crate::term::input`], whose
//! signal handling turns SIGTERM and SIGHUP into the end of input.

use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use crate::term::Input;

pub const ENTER: &str =
    "\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?7l\x1b[H\x1b[2J";
pub const LEAVE: &str = "\x1b[?7h\x1b[?2004l\x1b[?1006l\x1b[?1000l\x1b[0m\x1b[?25h\x1b[?1049l";

/// Whether the screen is in the TUI's mode (so leaving has work to do).
static ENTERED: AtomicBool = AtomicBool::new(false);
/// Whether mouse records become SGR reports (off while attached).
pub static MOUSE: AtomicBool = AtomicBool::new(false);
static SAVED: Mutex<Option<imp::Saved>> = Mutex::new(None);

/// The terminal's size in cells.
pub fn size() -> Option<(u16, u16)> {
    crate::term::size()
}

/// Puts the console or tty in raw mode, installs the panic hook and the
/// close handler. The screen is not touched yet: [`mark_entered`] follows
/// the write of [`ENTER`].
pub fn raw() -> io::Result<()> {
    let saved = imp::enable()?;
    *SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(saved);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        emergency_leave();
        previous(info);
    }));
    Ok(())
}

/// The screen is now in the TUI's mode.
pub fn mark_entered(entered: bool) {
    ENTERED.store(entered, Ordering::SeqCst);
    MOUSE.store(entered, Ordering::SeqCst);
}

/// Puts the console or tty modes back. Idempotent.
pub fn restore_modes() {
    let saved = SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(saved) = saved {
        imp::restore(&saved);
    }
}

/// Leaves from anywhere (a panic, a closed console): writes [`LEAVE`]
/// straight to the terminal if the screen is still the TUI's, then puts
/// the modes back.
pub fn emergency_leave() {
    if ENTERED.swap(false, Ordering::SeqCst) {
        imp::write_raw(LEAVE.as_bytes());
    }
    restore_modes();
}

/// Starts reading input; everything arrives on the channel.
pub fn input() -> Receiver<Input> {
    imp::input()
}

/// Local time minus UTC, in seconds, for the clock: asked of
/// [`crate::localtime`], which every local time `pondlet` prints uses.
pub fn utc_offset_s() -> i64 {
    crate::localtime::local(pondlet_core::now_ms()).offset_s
}

#[cfg(unix)]
mod imp {
    use super::*;

    pub struct Saved(#[allow(dead_code)] crate::term::RawMode);

    pub fn enable() -> io::Result<Saved> {
        crate::term::RawMode::enable().map(Saved)
    }

    pub fn restore(saved: &Saved) {
        let _ = saved;
        crate::term::restore();
    }

    pub fn write_raw(bytes: &[u8]) {
        // SAFETY: write(2) on fd 1 with a valid buffer; no lock is taken,
        // so this works even from a panic on a thread holding stdout.
        unsafe { libc::write(1, bytes.as_ptr().cast(), bytes.len()) };
    }

    pub fn input() -> Receiver<Input> {
        crate::term::input()
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::mpsc::Sender;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Console::{
        CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT,
        CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT, ENABLE_EXTENDED_FLAGS, ENABLE_MOUSE_INPUT,
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        ENABLE_WINDOW_INPUT, FOCUS_EVENT, GetConsoleCP, GetConsoleMode, GetConsoleOutputCP,
        GetConsoleScreenBufferInfo, GetStdHandle, INPUT_RECORD, KEY_EVENT, MOUSE_EVENT,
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

    unsafe extern "system" fn on_ctrl(kind: u32) -> windows_sys::core::BOOL {
        if matches!(
            kind,
            CTRL_C_EVENT
                | CTRL_BREAK_EVENT
                | CTRL_CLOSE_EVENT
                | CTRL_LOGOFF_EVENT
                | CTRL_SHUTDOWN_EVENT
        ) {
            super::emergency_leave();
        }
        // Not handled: the default handler ends the process.
        0
    }

    pub fn enable() -> io::Result<Saved> {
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
        // No line editing, echo or Ctrl-C processing (Ctrl-C is a key);
        // VT key sequences, mouse and size records; quick edit off
        // (ENABLE_EXTENDED_FLAGS without ENABLE_QUICK_EDIT_MODE), so a click
        // is a click and not the start of a selection.
        let raw_input = ENABLE_VIRTUAL_TERMINAL_INPUT
            | ENABLE_MOUSE_INPUT
            | ENABLE_WINDOW_INPUT
            | ENABLE_EXTENDED_FLAGS;
        let raw_output = output_mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING | ENABLE_PROCESSED_OUTPUT;
        // SAFETY: console handles and modes; a failure puts back what was
        // changed.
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

    pub fn write_raw(bytes: &[u8]) {
        let (_, output) = handles();
        let mut written = 0;
        // SAFETY: the stdout handle and a buffer of the length given.
        unsafe {
            WriteFile(
                output,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            );
        }
    }

    /// The console window's top-left cell in buffer coordinates, which
    /// mouse records are reported in.
    fn window_origin() -> (i32, i32) {
        let (_, output) = handles();
        // SAFETY: a zeroed info is a valid out-buffer.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the stdout handle and a valid out-pointer.
        if unsafe { GetConsoleScreenBufferInfo(output, &mut info) } == 0 {
            return (0, 0);
        }
        (i32::from(info.srWindow.Left), i32::from(info.srWindow.Top))
    }

    fn sgr_mouse(out: &mut Vec<u8>, code: u32, x: i32, y: i32, last: char) {
        out.extend_from_slice(format!("\x1b[<{code};{x};{y}{last}").as_bytes());
    }

    pub fn input() -> Receiver<Input> {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("tui-input".to_owned())
            .spawn(move || read_loop(&sender))
            .ok();
        receiver
    }

    fn read_loop(sender: &Sender<Input>) {
        let (input, _) = handles();
        // SAFETY: zeroed INPUT_RECORDs are valid out-buffers.
        let mut records: [INPUT_RECORD; 128] = unsafe { std::mem::zeroed() };
        let mut high: Option<u16> = None;
        let mut buttons: u32 = 0;
        // A pseudo console may hand keys over as win32-input-mode
        // sequences; they are made plain bytes here, before anyone - the
        // key parser, or an attached agent - sees them.
        let mut win32 = crate::tui::input::Win32Input::default();
        loop {
            let mut count = 0_u32;
            // SAFETY: the console input handle and a buffer of 128 records.
            // Blocks until at least one record is queued: no polling.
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
                    EV_KEY => {
                        // SAFETY: the event type says which union field is set.
                        let key = unsafe { record.Event.KeyEvent };
                        if key.bKeyDown == 0 {
                            continue;
                        }
                        // SAFETY: as above.
                        let unit = unsafe { key.uChar.UnicodeChar };
                        let repeat = key.wRepeatCount.max(1);
                        if unit == 0 {
                            // A key with no character: its VT sequence.
                            let typed = crate::term::key_bytes(&crate::term::Key {
                                virtual_key: key.wVirtualKeyCode,
                                character: None,
                                control: key.dwControlKeyState,
                            });
                            for _ in 0..repeat {
                                bytes.extend_from_slice(&typed);
                            }
                            continue;
                        }
                        let character = match (high.take(), unit) {
                            (None, 0xD800..=0xDBFF) => {
                                high = Some(unit);
                                continue;
                            }
                            (Some(first), 0xDC00..=0xDFFF) => char::decode_utf16([first, unit])
                                .next()
                                .and_then(Result::ok),
                            (_, unit) => char::from_u32(u32::from(unit)),
                        };
                        if let Some(character) = character {
                            let mut buffer = [0_u8; 4];
                            let encoded = character.encode_utf8(&mut buffer).as_bytes().to_vec();
                            for _ in 0..repeat {
                                bytes.extend_from_slice(&encoded);
                            }
                        }
                    }
                    EV_MOUSE => {
                        if !MOUSE.load(Ordering::SeqCst) {
                            continue;
                        }
                        // SAFETY: the event type says which union field is set.
                        let mouse = unsafe { record.Event.MouseEvent };
                        let (left, top) = window_origin();
                        let x = i32::from(mouse.dwMousePosition.X) - left + 1;
                        let y = i32::from(mouse.dwMousePosition.Y) - top + 1;
                        if x < 1 || y < 1 {
                            continue;
                        }
                        const LEFT_BUTTON: u32 = 0x0001;
                        const MOVED: u32 = 0x0001;
                        const WHEELED: u32 = 0x0004;
                        if mouse.dwEventFlags & WHEELED != 0 {
                            let up = (mouse.dwButtonState >> 16) as i16 > 0;
                            sgr_mouse(&mut bytes, if up { 64 } else { 65 }, x, y, 'M');
                        } else if mouse.dwEventFlags & MOVED == 0 {
                            let was = buttons & LEFT_BUTTON != 0;
                            let is = mouse.dwButtonState & LEFT_BUTTON != 0;
                            if is && !was {
                                sgr_mouse(&mut bytes, 0, x, y, 'M');
                            } else if was && !is {
                                sgr_mouse(&mut bytes, 0, x, y, 'm');
                            }
                            buttons = mouse.dwButtonState & 0xffff;
                        }
                    }
                    EV_FOCUS => {
                        // Focus back while the TUI owns the screen (not
                        // while attached: the agent did not ask for it):
                        // the sequence a terminal with focus reporting
                        // sends, so the key parser has one way in.
                        // SAFETY: the event type says which union field is set.
                        let focus = unsafe { record.Event.FocusEvent };
                        if focus.bSetFocus != 0 && MOUSE.load(Ordering::SeqCst) {
                            bytes.extend_from_slice(b"[I");
                        }
                    }
                    EV_RESIZE => {
                        if let Some((cols, rows)) = size()
                            && sender.send(Input::Resize(cols, rows)).is_err()
                        {
                            return;
                        }
                    }
                    _ => {}
                }
            }
            let bytes = crate::tui::input::decode_win32(&bytes, &mut win32);
            if !bytes.is_empty() && sender.send(Input::Bytes(bytes)).is_err() {
                return;
            }
        }
    }

    const EV_KEY: u32 = KEY_EVENT;
    const EV_MOUSE: u32 = MOUSE_EVENT;
    const EV_RESIZE: u32 = WINDOW_BUFFER_SIZE_EVENT;
    const EV_FOCUS: u32 = FOCUS_EVENT;
}
