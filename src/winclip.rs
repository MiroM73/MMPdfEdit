//! The Windows clipboard, written in one transaction: several formats at once (a file for
//! Explorer, #92; the picture and the text of a snapshot, #161). egui writes text and image as two
//! separate clipboard writes and the second replaces the first, so a snapshot cannot go through it.
//! The Win32 calls are declared directly (see `fileassoc.rs`); other systems get a stand-in that
//! reports "unsupported". The byte layouts are pure functions, tested on every platform.

// The pure helpers are only called by the Windows code (and tested on every platform).
#![cfg_attr(not(windows), allow(dead_code))]

use std::io;

pub const CF_DIB: u32 = 8;
pub const CF_UNICODETEXT: u32 = 13;
pub const CF_HDROP: u32 = 15;

/// The `CF_DIB` content of a picture: a `BITMAPINFOHEADER` (40 bytes) and the pixels as 24 bits
/// per pixel, blue-green-red, bottom row first, every row padded to 4 bytes. `rgb` are the rows of
/// the picture from the top, three bytes per pixel. `dpi` fills the pixels per metre. `None` when
/// the size does not match or does not fit what the format can hold.
pub fn dib_bytes(width: u32, height: u32, rgb: &[u8], dpi: u32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    let row_in = w.checked_mul(3)?;
    if rgb.len() != row_in.checked_mul(h)? {
        return None;
    }
    let row_out = row_in.checked_add(3)? & !3;
    let image = row_out.checked_mul(h)?;
    let total = image.checked_add(40)?;
    // The header holds signed 32-bit sizes; the clipboard block is limited to 2 GB.
    if i32::try_from(width).is_err() || i32::try_from(height).is_err() || total > i32::MAX as usize
    {
        return None;
    }
    // Pixels per metre = pixels per inch / 0.0254.
    let per_metre = (f64::from(dpi) / 0.0254).round() as i32;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(width as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&(height as i32).to_le_bytes()); // biHeight: positive = bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&24u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    out.extend_from_slice(&(image as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&per_metre.to_le_bytes()); // biXPelsPerMeter
    out.extend_from_slice(&per_metre.to_le_bytes()); // biYPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant
    let pad = row_out - row_in;
    for row in rgb.chunks_exact(row_in).rev() {
        for pixel in row.as_chunks::<3>().0 {
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
        out.extend(std::iter::repeat_n(0u8, pad));
    }
    Some(out)
}

/// The `CF_UNICODETEXT` content: UTF-16, every line end `\r\n`, a terminating NUL. `None` for an
/// empty text.
pub fn unicode_text_bytes(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() {
        return None;
    }
    let text = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n");
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    Some(units.iter().flat_map(|u| u.to_le_bytes()).collect())
}

#[cfg(windows)]
pub use os::set_clipboard;

#[cfg(not(windows))]
pub fn set_clipboard(_items: &[(u32, &[u8])]) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(windows)]
mod os {
    use super::io;
    use std::ffi::c_void;

    type Handle = isize;

    const GMEM_MOVEABLE: u32 = 0x0002;
    /// Another process may hold the clipboard for a moment: this many tries, this long apart.
    const OPEN_TRIES: u32 = 5;
    const OPEN_PAUSE: std::time::Duration = std::time::Duration::from_millis(10);

    #[link(name = "user32")]
    unsafe extern "system" {
        #[link_name = "GetActiveWindow"]
        fn active_window() -> *mut c_void;
        fn OpenClipboard(owner: Handle) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, memory: Handle) -> Handle;
        fn CloseClipboard() -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> Handle;
        fn GlobalLock(memory: Handle) -> *mut c_void;
        fn GlobalUnlock(memory: Handle) -> i32;
        fn GlobalFree(memory: Handle) -> Handle;
    }

    /// A movable global block holding a copy of `bytes`.
    fn block(bytes: &[u8]) -> io::Result<Handle> {
        // SAFETY: GlobalAlloc returns a movable block of `bytes.len()` bytes or 0.
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) };
        if memory == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `memory` is a valid movable block of at least `bytes.len()` bytes, locked
        // while it is written and unlocked right after.
        let filled = unsafe {
            let target = GlobalLock(memory).cast::<u8>();
            if target.is_null() {
                false
            } else {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
                GlobalUnlock(memory);
                true
            }
        };
        if filled {
            Ok(memory)
        } else {
            let error = io::Error::last_os_error();
            // SAFETY: the block is ours and was never given to the clipboard.
            unsafe { GlobalFree(memory) };
            Err(error)
        }
    }

    /// Replaces the content of the clipboard by `items` (format, bytes), all in one go. The
    /// clipboard is opened for the active window of this thread: with no owner window
    /// `SetClipboardData` fails after `EmptyClipboard`. When a format cannot be set the clipboard
    /// keeps what was set before it and the error is returned.
    pub fn set_clipboard(items: &[(u32, &[u8])]) -> io::Result<()> {
        // SAFETY: the window handle is only passed on; a 0 handle is refused below.
        let owner = unsafe { active_window() as Handle };
        if owner == 0 {
            return Err(io::Error::other("no active window"));
        }
        let mut opened = false;
        for attempt in 0..OPEN_TRIES {
            // SAFETY: plain call; the clipboard is closed again on every path below.
            if unsafe { OpenClipboard(owner) } != 0 {
                opened = true;
                break;
            }
            if attempt + 1 < OPEN_TRIES {
                std::thread::sleep(OPEN_PAUSE);
            }
        }
        if !opened {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the clipboard is open.
        unsafe { EmptyClipboard() };
        let mut result = Ok(());
        for (format, bytes) in items {
            let memory = match block(bytes) {
                Ok(memory) => memory,
                Err(e) => {
                    result = Err(e);
                    break;
                }
            };
            // SAFETY: the clipboard is open and `memory` is a movable block of ours. After a
            // successful call it belongs to the clipboard; it is freed only when the call fails.
            unsafe {
                if SetClipboardData(*format, memory) == 0 {
                    result = Err(io::Error::last_os_error());
                    GlobalFree(memory);
                    break;
                }
            }
        }
        // SAFETY: the clipboard was opened above.
        unsafe { CloseClipboard() };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn the_dib_is_bottom_up_bgr_with_padded_rows() {
        // 2 x 2: top row red, green; bottom row blue, white.
        let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let dib = dib_bytes(2, 2, &rgb, 150).unwrap();
        assert_eq!(u32_at(&dib, 0), 40);
        assert_eq!(u32_at(&dib, 4), 2);
        assert_eq!(u32_at(&dib, 8), 2); // positive: bottom-up
        assert_eq!(u16::from_le_bytes([dib[12], dib[13]]), 1);
        assert_eq!(u16::from_le_bytes([dib[14], dib[15]]), 24);
        assert_eq!(u32_at(&dib, 16), 0); // BI_RGB
        // A row of 6 bytes is padded to 8.
        assert_eq!(u32_at(&dib, 20), 16);
        assert_eq!(dib.len(), 40 + 16);
        // 150 pixels per inch = 5906 per metre.
        assert_eq!(u32_at(&dib, 24), 5906);
        assert_eq!(u32_at(&dib, 28), 5906);
        let pixels = &dib[40..];
        // The bottom row first, blue-green-red.
        assert_eq!(pixels[..8], [255, 0, 0, 255, 255, 255, 0, 0]);
        assert_eq!(pixels[8..], [0, 0, 255, 0, 255, 0, 0, 0]);
    }

    #[test]
    fn a_row_that_is_a_multiple_of_four_has_no_padding() {
        let rgb = vec![7u8; 4 * 3 * 3];
        let dib = dib_bytes(4, 3, &rgb, 96).unwrap();
        assert_eq!(dib.len(), 40 + 12 * 3);
    }

    #[test]
    fn a_wrong_size_gives_no_dib() {
        assert!(dib_bytes(0, 5, &[], 96).is_none());
        assert!(dib_bytes(2, 2, &[0; 11], 96).is_none());
        assert!(dib_bytes(2, 2, &[0; 13], 96).is_none());
        // Sizes that overflow the header or the arithmetic are refused without allocating.
        assert!(dib_bytes(u32::MAX, u32::MAX, &[], 96).is_none());
    }

    fn units(bytes: &[u8]) -> Vec<u16> {
        bytes
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect()
    }

    #[test]
    fn the_text_is_utf16_with_crlf_and_a_nul() {
        let bytes = unicode_text_bytes("a\nb\r\nc\rč😀").unwrap();
        let u = units(&bytes);
        assert_eq!(u.last(), Some(&0));
        let text = String::from_utf16(&u[..u.len() - 1]).unwrap();
        assert_eq!(text, "a\r\nb\r\nc\r\nč😀");
        assert!(unicode_text_bytes("").is_none());
    }
}
