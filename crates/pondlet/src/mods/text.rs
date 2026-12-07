//! *(step 6, mods)* A mod's output as text. Mods are often `cmd` scripts and
//! Windows tools, which write the system's ANSI code page when their output
//! is a pipe, not UTF-8. Output that is valid UTF-8 is taken as it is (a
//! sequence cut short at the very end still counts when the output was cut,
//! as the 1 MiB cut or a killed program may leave); anything else is decoded
//! from the ANSI code page on Windows (`GetACP`, `MultiByteToWideChar`), and
//! lossily as UTF-8 elsewhere.
//!
//! The short-tail rule needs to know about the cut: an output that ends in a
//! code-page letter, such as the bytes `caf` and `0xE9` (`café` in
//! Windows-1252), is also UTF-8
//! cut short, and when nothing was cut the code page is the right reading.

/// `bytes` as text: UTF-8 if it is, else the system's code page. `cut` says
/// the output was cut off at its end (so a last character left incomplete is
/// UTF-8 cut short, not a code-page character).
pub fn decode(bytes: &[u8], cut: bool) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // Only the last character is incomplete, and the output was cut
        // there: UTF-8, cut short.
        Err(error) if cut && error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(_) => from_code_page(bytes),
    }
}

/// The system's ANSI code page (Windows), for a test or a log line.
#[cfg(windows)]
pub fn code_page() -> u32 {
    // SAFETY: no arguments; reads the process's ANSI code page.
    unsafe { windows_sys::Win32::Globalization::GetACP() }
}

#[cfg(windows)]
fn from_code_page(bytes: &[u8]) -> String {
    use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    let Ok(len) = i32::try_from(bytes.len()) else {
        return String::from_utf8_lossy(bytes).into_owned();
    };
    if len == 0 {
        return String::new();
    }
    // SAFETY: `bytes` is valid for `len` bytes; a null output asks for the
    // length in UTF-16 units.
    let units =
        unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0) };
    if units <= 0 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut wide = vec![0_u16; units as usize];
    // SAFETY: `wide` holds exactly `units` UTF-16 units, as asked above.
    let written =
        unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), units) };
    if written <= 0 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    String::from_utf16_lossy(&wide[..written as usize])
}

#[cfg(not(windows))]
fn from_code_page(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn utf8_is_taken_as_it_is() {
        let text = "café … 你好 ✓\n\x1b[31mred\x1b[0m";
        assert_eq!(decode(text.as_bytes(), false), text);
        assert_eq!(decode(text.as_bytes(), true), text);
        // Cut inside the last character (the 1 MiB cut): still UTF-8.
        let bytes = "ok 你".as_bytes();
        assert_eq!(decode(&bytes[..bytes.len() - 1], true), "ok ");
        assert_eq!(decode(b"", false), "");
    }

    #[test]
    fn an_incomplete_last_character_is_not_utf8_when_nothing_was_cut() {
        // `caf` and `0xE9` are `café` in Windows-1252, and also `caf` plus the first
        // byte of a three-byte UTF-8 sequence. Not cut: it is not UTF-8, so
        // the last byte is read (by the code page on Windows) and not dropped.
        let decoded = decode(&[0x63, 0x61, 0x66, 0xE9], false);
        assert!(decoded.starts_with("caf"), "{decoded:?}");
        assert_eq!(decoded.chars().count(), 4, "{decoded:?}");
    }

    #[cfg(windows)]
    #[test]
    fn the_system_code_page_is_decoded_when_it_is_not_utf8() {
        match super::code_page() {
            // Big5 (zh-TW): what `…` and `你好` are when a tool writes the
            // code page into a pipe; neither is valid UTF-8.
            950 => {
                assert_eq!(decode(&[0xA1, 0x4B], false), "…");
                assert_eq!(decode(&[0xA7, 0x41, 0xA6, 0x6E], false), "你好");
            }
            // Western European.
            1252 => assert_eq!(decode(&[0x63, 0x61, 0x66, 0xE9], false), "café"),
            other => {
                // Whatever the code page, bytes >= 0x80 that are not UTF-8
                // are decoded by it, not replaced.
                let decoded = decode(&[0x41, 0xC0, 0x41], false);
                assert!(
                    !decoded.contains('\u{FFFD}'),
                    "code page {other}: {decoded:?}"
                );
            }
        }
    }
}
