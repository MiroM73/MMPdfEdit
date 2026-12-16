//! The system's file and message dialogs, shown from inside a frame (#151).
//!
//! A dialog runs its own message loop on the UI thread, so it is called while winit is inside the
//! program's event handler. A `WM_PAINT` of one of the program's windows that arrives then (the
//! window was restored or resized while the dialog is open) is one winit cannot serve: it asks
//! for it again at once, and that loop keeps a processor core busy until the dialog closes.
//! While a dialog is shown, the paint messages of the windows that were there before it are
//! therefore answered here and never reach winit; afterwards those windows are painted again.
//!
//! Every dialog is shown through these functions (`clippy.toml` refuses the calls of `rfd`
//! elsewhere).
#![allow(clippy::disallowed_methods)]

use std::path::PathBuf;

use rfd::{FileDialog, MessageDialog, MessageDialogResult};

pub fn pick_file(dialog: FileDialog) -> Option<PathBuf> {
    run(|| dialog.pick_file())
}

pub fn pick_files(dialog: FileDialog) -> Option<Vec<PathBuf>> {
    run(|| dialog.pick_files())
}

pub fn pick_folder(dialog: FileDialog) -> Option<PathBuf> {
    run(|| dialog.pick_folder())
}

pub fn save_file(dialog: FileDialog) -> Option<PathBuf> {
    run(|| dialog.save_file())
}

pub fn message(dialog: MessageDialog) -> MessageDialogResult {
    run(|| dialog.show())
}

fn run<R>(dialog: impl FnOnce() -> R) -> R {
    #[cfg(windows)]
    let _held = win::HoldPaints::new();
    dialog()
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    type Hwnd = *mut c_void;
    type SubclassProc = unsafe extern "system" fn(Hwnd, u32, usize, isize, usize, usize) -> isize;

    const WM_PAINT: u32 = 0x000F;
    /// Tells this subclass from the others of a window.
    const ID: usize = 0x4d4d_5044;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumThreadWindows(
            thread: u32,
            call: unsafe extern "system" fn(Hwnd, isize) -> i32,
            data: isize,
        ) -> i32;
        fn IsWindowVisible(window: Hwnd) -> i32;
        fn ValidateRect(window: Hwnd, rect: *const c_void) -> i32;
        fn InvalidateRect(window: Hwnd, rect: *const c_void, erase: i32) -> i32;
    }

    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(window: Hwnd, proc: SubclassProc, id: usize, data: usize) -> i32;
        fn RemoveWindowSubclass(window: Hwnd, proc: SubclassProc, id: usize) -> i32;
        fn DefSubclassProc(window: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    /// Holds back the paint messages of the visible windows of this thread until it is dropped.
    pub struct HoldPaints(Vec<Hwnd>);

    impl HoldPaints {
        pub fn new() -> Self {
            let mut windows: Vec<Hwnd> = Vec::new();
            // SAFETY: `collect` is called only during this call, with `data` pointing to
            // `windows`, which outlives it.
            unsafe {
                EnumThreadWindows(GetCurrentThreadId(), collect, (&raw mut windows) as isize);
            }
            // SAFETY: windows of this thread (a subclass may only be set by the owning thread);
            // `hold` has the signature of a subclass procedure and lives as long as the program.
            windows.retain(|&w| unsafe { SetWindowSubclass(w, hold, ID, 0) } != 0);
            Self(windows)
        }
    }

    impl Drop for HoldPaints {
        fn drop(&mut self) {
            for &window in &self.0 {
                // SAFETY: the subclass set in `new`, on the same thread; a window destroyed
                // meanwhile makes both calls fail without harm. The invalidation makes the
                // window be painted once the frame has returned.
                unsafe {
                    RemoveWindowSubclass(window, hold, ID);
                    InvalidateRect(window, std::ptr::null(), 0);
                }
            }
        }
    }

    unsafe extern "system" fn collect(window: Hwnd, data: isize) -> i32 {
        // SAFETY: `data` is the vector of `HoldPaints::new`, borrowed by nobody else during the
        // enumeration; a minimized window counts as visible.
        unsafe {
            if IsWindowVisible(window) != 0 {
                (*(data as *mut Vec<Hwnd>)).push(window);
            }
        }
        1
    }

    unsafe extern "system" fn hold(
        window: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
        _id: usize,
        _data: usize,
    ) -> isize {
        // SAFETY: the window and the message the system passed in.
        unsafe {
            if message == WM_PAINT {
                ValidateRect(window, std::ptr::null());
                return 0;
            }
            DefSubclassProc(window, message, wparam, lparam)
        }
    }
}
