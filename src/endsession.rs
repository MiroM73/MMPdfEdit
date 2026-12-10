//! Windows ending the session (shutdown, logoff) while documents have unsaved changes (#62).
//!
//! Windows sends `WM_QUERYENDSESSION` and then `WM_ENDSESSION` and may end the process as soon
//! as the second returns; the window never gets a close request, so "Save the changes?" is not
//! seen. The recovery copies (`recovery.rs`) are written a few seconds after a change; this module
//! makes sure the last ones are not lost:
//!
//! - `WM_QUERYENDSESSION`: the answer is TRUE at once (Microsoft: respect the user's wish). When a
//!   record is out of date, a shutdown block reason is created so Windows waits and shows
//!   why, and the UI is woken: [`ending`] tells it to write the records without the usual delay.
//!   It calls [`finished`] when they are written (or after [`BLOCK_LIMIT`]).
//! - `WM_ENDSESSION` (really ending): waits a little for writer threads that already run.
//! - `WM_ENDSESSION` with FALSE (cancelled): everything goes back to normal.
//!
//! The window procedure runs on the UI thread and touches only atomics; it cannot run an egui
//! frame or talk to the PDF worker, so everything else happens in the frame loop.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

static ENDING: AtomicBool = AtomicBool::new(false);
static WRITERS: AtomicUsize = AtomicUsize::new(0);

/// How long a block reason may hold the shutdown: a stuck write must not do it forever.
pub const BLOCK_LIMIT: Duration = Duration::from_secs(10);

/// Windows asked the program whether it may end, or told it to: the recovery copies are written
/// at once, without the usual delay.
pub fn ending() -> bool {
    ENDING.load(Ordering::Relaxed)
}

/// How many recovery writer threads are running.
pub fn writers() -> usize {
    WRITERS.load(Ordering::SeqCst)
}

/// A recovery writer thread that is running (counted, so `WM_ENDSESSION` can wait for it).
pub struct Writer;

impl Writer {
    pub fn new() -> Self {
        WRITERS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        WRITERS.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(windows)]
pub use imp::{finished, install, set_stale};

#[cfg(not(windows))]
pub fn finished() {}
#[cfg(not(windows))]
pub fn set_stale(_stale: bool) {}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    use eframe::egui;

    use super::{ENDING, WRITERS};

    const WM_QUERYENDSESSION: u32 = 0x0011;
    const WM_ENDSESSION: u32 = 0x0016;
    const GWLP_WNDPROC: i32 = -4;

    type Proc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
        fn CallWindowProcW(prev: isize, hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
        fn ShutdownBlockReasonCreate(hwnd: isize, reason: *const u16) -> i32;
        fn ShutdownBlockReasonDestroy(hwnd: isize) -> i32;
    }

    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    static PREVIOUS: AtomicIsize = AtomicIsize::new(0);
    /// Some record of an unsaved document is out of date (set by the frame loop).
    static STALE: AtomicBool = AtomicBool::new(false);
    static BLOCKED: AtomicBool = AtomicBool::new(false);
    static WAKE: OnceLock<egui::Context> = OnceLock::new();
    static REASON: Mutex<Vec<u16>> = Mutex::new(Vec::new());

    /// Takes the window procedure of the main window (`hwnd`) over. `reason` is shown by Windows
    /// while the shutdown waits for the recovery copies.
    pub fn install(hwnd: isize, ctx: egui::Context, reason: &str) {
        if WINDOW.swap(hwnd, Ordering::SeqCst) != 0 {
            return;
        }
        let _ = WAKE.set(ctx);
        *REASON.lock().unwrap_or_else(|e| e.into_inner()) =
            reason.encode_utf16().chain(Some(0)).collect();
        let hook: Proc = window_proc;
        // SAFETY: `hwnd` is the main window of this thread; `window_proc` has the signature of a
        // window procedure and stays valid for the life of the process, and the previous
        // procedure is kept to pass every other message on.
        let previous = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, hook as usize as isize) };
        PREVIOUS.store(previous, Ordering::SeqCst);
    }

    /// The frame loop tells whether a record is out of date (read when Windows asks).
    pub fn set_stale(stale: bool) {
        STALE.store(stale, Ordering::Relaxed);
    }

    /// The records are written, or the wait is over: the shutdown may go on.
    pub fn finished() {
        if BLOCKED.swap(false, Ordering::SeqCst) {
            let hwnd = WINDOW.load(Ordering::SeqCst);
            // SAFETY: called on the UI thread that created the window, as the function requires.
            unsafe { ShutdownBlockReasonDestroy(hwnd) };
        }
    }

    unsafe extern "system" fn window_proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
        match msg {
            WM_QUERYENDSESSION => {
                ENDING.store(true, Ordering::SeqCst);
                if STALE.load(Ordering::Relaxed) && !BLOCKED.swap(true, Ordering::SeqCst) {
                    let reason = REASON.lock().unwrap_or_else(|e| e.into_inner());
                    // SAFETY: the string ends with a zero and lives through the call; this is
                    // the window procedure of the window, so the thread is the right one.
                    unsafe { ShutdownBlockReasonCreate(hwnd, reason.as_ptr()) };
                }
                if let Some(ctx) = WAKE.get() {
                    ctx.request_repaint();
                }
                // TRUE: the user's wish is respected, the block reason is what makes Windows wait.
                return 1;
            }
            WM_ENDSESSION => {
                if w == 0 {
                    // The shutdown was cancelled by somebody.
                    ENDING.store(false, Ordering::SeqCst);
                    finished();
                } else {
                    // Writers that already run get a moment; the frame loop cannot run here.
                    for _ in 0..200 {
                        if WRITERS.load(Ordering::SeqCst) == 0 {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
            }
            _ => {}
        }
        let previous = PREVIOUS.load(Ordering::SeqCst);
        // SAFETY: `previous` is the procedure that was installed before ours.
        unsafe { CallWindowProcW(previous, hwnd, msg, w, l) }
    }
}
