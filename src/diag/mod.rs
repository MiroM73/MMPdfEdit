//! Diagnostics (#126): a small rolling log file of our own (`log\mmpdfedit.log` in the settings
//! folder) and the facts the *Report a Problem* window shows.
//!
//! * **Safe everywhere:** the functions can be called from every thread, never panic, never wait
//!   for long and do nothing when the folder cannot be written or [`init`] was not called (the unit
//!   tests never call it, so they never touch the real settings folder; tests use a [`Log`] of
//!   their own in a temporary folder).
//! * **Several processes** (the window, `--print`, `--convert`, a forwarded second start) may write
//!   at once: every line is one `write` on a file opened for appending; a failed roll-over (the
//!   file is held by another process) is not an error.
//! * **Privacy:** nothing the document says is logged (no text, title, password, comment, user
//!   name). A document is `doc 3`, a number of this run; its file name only when *Write file names
//!   to the log* is on, and then only the name, never the folder. Every text goes through
//!   [`scrub::scrub_with`], which turns paths into `<path>`.
//! * **Line breaks** and other control characters in a value are escaped, so a file name cannot
//!   forge a log line.

pub mod report;
pub mod scrub;
mod sys;

use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::Duration;

pub use scrub::{Scrubber, scrub_report};
pub use sys::{file_version, windows_version};

/// The log is rolled over to `*.old.log` when it would grow beyond this.
pub const MAX_LOG_BYTES: u64 = 512 * 1024;
/// A longer line is cut (a runaway error text must not fill the file).
const MAX_LINE_CHARS: usize = 2000;
/// A file this large that cannot be rolled over (held open by another process) is emptied.
const GIVE_UP_FACTOR: u64 = 4;
/// The folder of the log inside the settings folder.
pub const LOG_FOLDER: &str = "log";
const LOG_NAME: &str = "mmpdfedit.log";
const OLD_NAME: &str = "mmpdfedit.old.log";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn text(self) -> &'static str {
        match self {
            Self::Info => "INFO ",
            Self::Warn => "WARN ",
            Self::Error => "ERROR",
        }
    }
}

thread_local! {
    /// This thread is inside the logger: a panic there (the panic hook logs too) or a log call
    /// made by the logger itself must not come back in and wait for the lock it already holds.
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// Sets `BUSY` and clears it again, also when the logger panics.
struct Busy;

impl Busy {
    fn enter() -> Option<Self> {
        // Lazy: a `Busy` made and dropped here would clear the flag of the caller above.
        (!BUSY.replace(true)).then(|| Self)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.set(false);
    }
}

/// One log: the files of a folder and what is written to them. The program uses one global
/// instance ([`init`]); the tests make their own in a temporary folder.
pub struct Log {
    path: PathBuf,
    old: PathBuf,
    max: u64,
    scrubber: Scrubber,
    names: AtomicBool,
    /// Keeps the threads of this process from rolling over at the same time.
    gate: Mutex<()>,
}

impl Log {
    /// A log in `dir` (the folder is created at the first line, not here).
    pub fn new(dir: &Path, max: u64, scrubber: Scrubber) -> Self {
        Self {
            path: dir.join(LOG_NAME),
            old: dir.join(OLD_NAME),
            max,
            scrubber,
            names: AtomicBool::new(false),
            gate: Mutex::new(()),
        }
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether file names (not paths) of the documents may be written.
    pub fn set_file_names(&self, on: bool) {
        self.names.store(on, Ordering::Relaxed);
    }

    pub fn file_names(&self) -> bool {
        self.names.load(Ordering::Relaxed)
    }

    /// The line as it is written, without the line break.
    pub fn format_line(&self, level: Level, area: &str, text: &str) -> String {
        self.line_at(
            &chrono::Local::now()
                .format("%Y-%m-%d %H:%M:%S%.3f")
                .to_string(),
            level,
            area,
            text,
        )
    }

    fn line_at(&self, time: &str, level: Level, area: &str, text: &str) -> String {
        let text = scrub::scrub_with(text, &self.scrubber, self.file_names());
        let area: String = escape(area).replace(' ', "_");
        let mut line = format!(
            "{time} {} {:>5} {area}: {}",
            level.text(),
            std::process::id(),
            escape(&text)
        );
        if let Some((cut, _)) = line.char_indices().nth(MAX_LINE_CHARS) {
            line.truncate(cut);
            line.push_str("...");
        }
        line
    }

    /// Writes one line; waits for other threads of this process.
    pub fn write(&self, level: Level, area: &str, text: &str) {
        let Some(_busy) = Busy::enter() else {
            return;
        };
        let line = self.format_line(level, area, text);
        let _gate = lock(&self.gate);
        self.append(&line);
    }

    /// Writes one line for the panic hook: never waits long (the thread that panicked may hold the
    /// lock itself), and does nothing when the logger is already running on this thread.
    pub fn write_panic(&self, text: &str) {
        let Some(_busy) = Busy::enter() else {
            return;
        };
        let line = self.format_line(Level::Error, "panic", text);
        for _ in 0..20 {
            match self.gate.try_lock() {
                Ok(_gate) => return self.append(&line),
                Err(TryLockError::Poisoned(p)) => {
                    let _gate = p.into_inner();
                    return self.append(&line);
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    /// Appends the line (and a line break) in one write; rolls the file over first when it is full.
    fn append(&self, line: &str) {
        let mut data = Vec::with_capacity(line.len() + 2);
        data.extend_from_slice(line.as_bytes());
        data.push(b'\n');
        let Some(dir) = self.path.parent() else {
            return;
        };
        let _ = fs::create_dir_all(dir);
        let open = || {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
        };
        let Ok(mut file) = open() else {
            return;
        };
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        if size > 0 && size + data.len() as u64 > self.max {
            drop(file);
            // Another process may have rolled over meanwhile or hold the file: not an error.
            if fs::rename(&self.path, &self.old).is_err() && size > self.max * GIVE_UP_FACTOR {
                let _ = fs::write(&self.path, b"");
            }
            match open() {
                Ok(f) => file = f,
                Err(_) => return,
            }
        }
        let _ = file.write_all(&data);
    }

    /// The last `count` lines of the log (also from the old file when the log is short).
    pub fn tail(&self, count: usize) -> Vec<String> {
        let mut lines = read_tail(&self.path, count);
        if lines.len() < count {
            let mut older = read_tail(&self.old, count - lines.len());
            older.append(&mut lines);
            lines = older;
        }
        lines
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The last `count` lines of a file (it reads only its last 128 KB).
fn read_tail(path: &Path, count: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(128 * 1024);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(from)).is_err() || file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    if from > 0 && !lines.is_empty() {
        lines.remove(0); // cut in the middle
    }
    let skip = lines.len().saturating_sub(count);
    lines[skip..].iter().map(|l| (*l).to_owned()).collect()
}

/// Control characters, line breaks and the Unicode line separators as visible escapes.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                out.push_str(&format!("\\u{{{:04x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

// ---- the global log -----------------------------------------------------------------------

static GLOBAL: OnceLock<Log> = OnceLock::new();

/// Starts the log of the program in `<settings folder>\log`. Until it is called every logging
/// function does nothing.
pub fn init(settings_dir: &Path) {
    let _ = GLOBAL.set(Log::new(
        &settings_dir.join(LOG_FOLDER),
        MAX_LOG_BYTES,
        Scrubber::system(),
    ));
}

/// The folder of the log files (`<settings folder>\log`), also before anything was written.
pub fn log_dir() -> Option<PathBuf> {
    crate::config::Config::dir().map(|d| d.join(LOG_FOLDER))
}

/// *Write file names to the log* (Preferences).
pub fn set_file_names(on: bool) {
    if let Some(log) = GLOBAL.get() {
        log.set_file_names(on);
    }
}

pub fn log(level: Level, area: &str, text: impl AsRef<str>) {
    if let Some(log) = GLOBAL.get() {
        log.write(level, area, text.as_ref());
    }
}

pub fn info(area: &str, text: impl AsRef<str>) {
    log(Level::Info, area, text);
}

pub fn warn(area: &str, text: impl AsRef<str>) {
    log(Level::Warn, area, text);
}

pub fn error(area: &str, text: impl AsRef<str>) {
    log(Level::Error, area, text);
}

/// The last lines of the log for the report (empty before [`init`]).
pub fn tail(count: usize) -> Vec<String> {
    GLOBAL.get().map(|l| l.tail(count)).unwrap_or_default()
}

/// `doc 3`, or `doc 3 (name.pdf)` when file names are allowed. Never the folder.
pub fn doc_label(doc: u64, path: &Path) -> String {
    let named = GLOBAL.get().is_some_and(|l| l.file_names());
    match path.file_name() {
        Some(name) if named => format!("doc {doc} ({})", name.to_string_lossy()),
        _ => format!("doc {doc}"),
    }
}

/// What kind of error an I/O error is, without its text (which names a path).
pub fn io_kind(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(code) => format!("{:?} (os error {code})", e.kind()),
        None => format!("{:?}", e.kind()),
    }
}

// ---- facts of this run (for the report) ----------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// "OpenGL (glow)", "wgpu", ...
    pub renderer: String,
    /// The version of `pdfium.dll`, or why it is not there.
    pub pdfium: String,
}

static FACTS: Mutex<Facts> = Mutex::new(Facts {
    renderer: String::new(),
    pdfium: String::new(),
});

pub fn facts() -> Facts {
    lock(&FACTS).clone()
}

/// The renderer that is really used (also after the OpenGL to wgpu fallback).
pub fn set_renderer(name: &str) {
    lock(&FACTS).renderer = name.to_owned();
    info("start", format!("renderer: {name}"));
}

/// `pdfium.dll` was loaded from `path`.
pub fn pdfium_loaded(path: &Path) {
    let version = file_version(path).unwrap_or_else(|| "version unknown".into());
    lock(&FACTS).pdfium = version.clone();
    info("engine", format!("PDFium loaded, {version}"));
}

/// The PDF library could not be loaded; `reason` is the error of the loader (scrubbed when written).
pub fn pdfium_failed(reason: &str) {
    lock(&FACTS).pdfium = "not available".into();
    error("engine", format!("PDFium could not be loaded: {reason}"));
}

// ---- panics --------------------------------------------------------------------------------

/// Writes every panic of every thread to the log, then calls the hook that was there before (the
/// message on the console, the OpenGL fallback of `main.rs` that catches the unwind, and the exit
/// behaviour stay as they were). Call it once, right after [`init`].
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(log) = GLOBAL.get() {
            log.write_panic(&panic_text(info));
        }
        previous(info);
    }));
}

pub(crate) fn panic_text(info: &std::panic::PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into());
    let place = info
        .location()
        .map(|l| format!("{}:{}", short_location(l.file()), l.line()))
        .unwrap_or_else(|| "?".into());
    let thread = std::thread::current();
    // Only with RUST_BACKTRACE set; a release build is stripped and shows addresses at best.
    let trace = std::backtrace::Backtrace::capture();
    let trace = if matches!(trace.status(), std::backtrace::BacktraceStatus::Captured) {
        short_backtrace(&trace.to_string())
    } else {
        String::new()
    };
    describe_panic(thread.name().unwrap_or("?"), &message, &place, &trace)
}

/// The message of a panic without the values in it. The standard library puts the text it worked on
/// into some messages (``byte index 3 is not a char boundary ... of `the text` ``, the `Debug` form of
/// an error or of the sides of `assert_eq!`), and that can be text of a document.
fn without_values(message: &str) -> String {
    let mut text = message.to_owned();
    if let Some(from) = text.find(" of `").map(|i| i + 5) {
        let to = text
            .rfind('`')
            .filter(|&to| to > from)
            .unwrap_or(text.len());
        text.replace_range(from..to, "<text>");
    }
    if let Some(from) = text.find('"').map(|i| i + 1) {
        let to = text
            .rfind('"')
            .filter(|&to| to >= from)
            .unwrap_or(text.len());
        text.replace_range(from..to, "<text>");
    }
    text
}

/// The text of a panic entry.
pub fn describe_panic(thread: &str, message: &str, place: &str, trace: &str) -> String {
    let message = without_values(message);
    let mut text = format!("thread '{thread}' panicked at {place}: {message}");
    if !trace.is_empty() {
        text.push_str(" | backtrace: ");
        text.push_str(trace);
    }
    text
}

/// A source file of a panic location without the folders in front of `src` (a file of a
/// dependency has a long absolute path).
pub fn short_location(file: &str) -> String {
    let parts: Vec<&str> = file.split(['\\', '/']).collect();
    match parts.iter().rposition(|p| *p == "src") {
        Some(i) => parts[i..].join("/"),
        None => parts[parts.len().saturating_sub(2)..].join("/"),
    }
}

/// The first frames of a backtrace as one line: only the lines with the function names.
pub fn short_backtrace(trace: &str) -> String {
    trace
        .lines()
        .map(str::trim)
        .filter(|l| {
            l.split(':')
                .next()
                .is_some_and(|n| n.parse::<u32>().is_ok())
        })
        .take(12)
        .collect::<Vec<_>>()
        .join(" | ")
}

#[cfg(test)]
mod tests;
