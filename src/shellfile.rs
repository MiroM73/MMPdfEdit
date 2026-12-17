//! Files and the Windows shell (tab menu, #92): put a file on the clipboard so Explorer can paste
//! it (`CF_HDROP`), and move a file to the Recycle Bin. The Win32 calls are declared directly (see
//! `fileassoc.rs`); other systems get stand-ins that report "unsupported" and the commands are
//! disabled there.

// The pure helpers are only called by the Windows code (and tested on every platform).
#![cfg_attr(not(windows), allow(dead_code))]

use std::io;
use std::path::Path;

/// What happened to a file sent to the Recycle Bin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trashed {
    Done,
    /// The user cancelled a question of the shell.
    Cancelled,
}

/// The path as the shell wants it: no `\\?\` prefix, backslashes (a path given on the command line
/// may have slashes).
fn plain_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\")
        .unwrap_or(&text)
        .replace('/', "\\")
}

/// UTF-16 text ending with two NULs (a list of one file name, as `DROPFILES` and
/// `SHFILEOPSTRUCT` expect it).
fn double_nul_list(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0, 0]).collect()
}

/// The `HGLOBAL` content of `CF_HDROP` for one file: a `DROPFILES` header (20 bytes: offset of the
/// list, point 0,0, not in the non-client area, wide characters) and the list of names.
fn dropfiles_bytes(path: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&20u32.to_le_bytes()); // pFiles
    bytes.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    bytes.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    bytes.extend_from_slice(&0u32.to_le_bytes()); // fNC
    bytes.extend_from_slice(&1u32.to_le_bytes()); // fWide
    for unit in double_nul_list(path) {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

#[cfg(all(windows, target_pointer_width = "64"))]
pub use os::*;

#[cfg(not(all(windows, target_pointer_width = "64")))]
pub use other::*;

#[cfg(not(all(windows, target_pointer_width = "64")))]
mod other {
    use super::*;

    /// Whether this system can do the two operations.
    pub const SUPPORTED: bool = false;

    pub fn copy_file_to_clipboard(_path: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    pub fn move_to_recycle_bin(_path: &Path) -> io::Result<Trashed> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    pub fn open_with(_path: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

#[cfg(all(windows, target_pointer_width = "64"))]
mod os {
    use super::*;
    use std::ffi::c_void;

    type Handle = isize;

    const CF_HDROP: u32 = 15;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const GMEM_ZEROINIT: u32 = 0x0040;
    const FO_DELETE: u32 = 3;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_WANTNUKEWARNING: u16 = 0x4000;

    /// `SHFILEOPSTRUCTW` (the layout of 64-bit Windows; the 32-bit one is packed, so this module is
    /// built for 64 bit only).
    #[repr(C)]
    struct ShFileOp {
        hwnd: Handle,
        func: u32,
        from: *const u16,
        to: *const u16,
        flags: u16,
        any_aborted: i32,
        mappings: *mut c_void,
        title: *const u16,
    }
    const _: () = assert!(std::mem::size_of::<ShFileOp>() == 56);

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

    /// `OPENASINFO` of `shobjidl.h`.
    #[repr(C)]
    struct OpenAsInfo {
        file: *const u16,
        class: *const u16,
        flags: u32,
    }

    /// Register the program the user picks for the type, and run the file with it.
    const OAIF_ALLOW_REGISTRATION: u32 = 0x1;
    const OAIF_EXEC: u32 = 0x4;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHFileOperationW(op: *mut ShFileOp) -> i32;
        fn SHOpenWithDialog(owner: *mut c_void, info: *const OpenAsInfo) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *const c_void, flags: u32) -> i32;
        fn CoUninitialize();
    }

    pub const SUPPORTED: bool = true;

    /// Puts the file on the clipboard like Explorer's *Copy* does (Ctrl+V in a folder pastes a
    /// copy). The clipboard is opened for the active window of this thread: with no owner window
    /// `SetClipboardData` fails after `EmptyClipboard`.
    pub fn copy_file_to_clipboard(path: &Path) -> io::Result<()> {
        let bytes = dropfiles_bytes(&plain_path(path));
        // SAFETY: the window handle is only passed on; a 0 handle is refused below.
        let owner = unsafe { active_window() as Handle };
        if owner == 0 {
            return Err(io::Error::other("no active window"));
        }
        // SAFETY: GlobalAlloc returns a movable block of `bytes.len()` bytes or 0.
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) };
        if memory == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `memory` is a valid movable block of `bytes.len()` bytes, locked while it is
        // written and unlocked right after.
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
        if !filled {
            let error = io::Error::last_os_error();
            // SAFETY: the block is ours and was never given to the clipboard.
            unsafe { GlobalFree(memory) };
            return Err(error);
        }
        // SAFETY: every path out closes the clipboard again; the block is freed only when the
        // clipboard did not take it over (after a successful SetClipboardData it belongs to it).
        unsafe {
            if OpenClipboard(owner) == 0 {
                let error = io::Error::last_os_error();
                GlobalFree(memory);
                return Err(error);
            }
            EmptyClipboard();
            let set = SetClipboardData(CF_HDROP, memory);
            let result = if set == 0 {
                let error = io::Error::last_os_error();
                GlobalFree(memory);
                Err(error)
            } else {
                Ok(())
            };
            CloseClipboard();
            result
        }
    }

    /// Share → Open With…: the "Open with" dialog of Windows for the file; the chosen program
    /// runs it. The dialog is modal: call this from a thread of its own (it starts COM there).
    /// A cancelled dialog is not an error.
    pub fn open_with(path: &Path) -> io::Result<()> {
        const HRESULT_CANCELLED: i32 = 0x8007_04C7_u32 as i32;
        let file: Vec<u16> = plain_path(path).encode_utf16().chain([0]).collect();
        let info = OpenAsInfo {
            file: file.as_ptr(),
            class: std::ptr::null(),
            flags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
        };
        // SAFETY: COM is started for this thread and left again afterwards; `info` and the
        // NUL-terminated `file` outlive the call; the dialog has no owner window.
        let code = unsafe {
            let started = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED) >= 0;
            let code = SHOpenWithDialog(std::ptr::null_mut(), &info);
            if started {
                CoUninitialize();
            }
            code
        };
        match code {
            c if c >= 0 || c == HRESULT_CANCELLED => Ok(()),
            c => Err(io::Error::other(format!("Windows shell error 0x{c:X}"))),
        }
    }

    /// Moves the file to the Recycle Bin. A file that cannot go there (a network share, a drive
    /// without a bin) is not deleted silently: `FOF_WANTNUKEWARNING` makes the shell ask.
    pub fn move_to_recycle_bin(path: &Path) -> io::Result<Trashed> {
        let from = double_nul_list(&plain_path(path));
        let mut op = ShFileOp {
            // SAFETY: only the handle of the active window is read.
            hwnd: unsafe { active_window() as Handle },
            func: FO_DELETE,
            from: from.as_ptr(),
            to: std::ptr::null(),
            flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING,
            any_aborted: 0,
            mappings: std::ptr::null_mut(),
            title: std::ptr::null(),
        };
        // SAFETY: `op` is a valid SHFILEOPSTRUCTW and `from` a double-NUL terminated list that
        // outlives the call.
        let code = unsafe { SHFileOperationW(&mut op) };
        if op.any_aborted != 0 {
            return Ok(Trashed::Cancelled);
        }
        match code {
            0 => Ok(Trashed::Done),
            c => Err(io::Error::other(format!("Windows shell error 0x{c:X}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_block_has_a_header_and_a_double_nul_list() {
        let bytes = dropfiles_bytes(r"C:\a b\c.pdf");
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 20);
        // fWide
        assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1);
        let units: Vec<u16> = bytes[20..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let text = r"C:\a b\c.pdf";
        assert_eq!(units.len(), text.encode_utf16().count() + 2);
        assert_eq!(String::from_utf16_lossy(&units[..units.len() - 2]), text);
        assert_eq!(units[units.len() - 2..], [0, 0]);
    }

    #[test]
    fn the_verbatim_prefix_is_dropped() {
        assert_eq!(plain_path(Path::new(r"\\?\D:\x\a.pdf")), r"D:\x\a.pdf");
        assert_eq!(plain_path(Path::new(r"D:\x\a.pdf")), r"D:\x\a.pdf");
        assert_eq!(plain_path(Path::new("D:/x/a.pdf")), r"D:\x\a.pdf");
    }
}
