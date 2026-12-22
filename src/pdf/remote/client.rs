//! The program's side of one helper process: starts it, sends a call, waits for the answer (#27).

use std::io::{self, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use super::wire::{self, Answer, Call, Hello, Reply, WireOrigin};
use crate::pdf::edit::Base;
use crate::pdf::engine::{Facts, Origin};
use crate::pdf::{DocId, PdfError};

/// The hidden option that makes the program a helper.
pub const OPTION: &str = "--pdf-engine";

/// How much of a base is sent at once.
const CHUNK: usize = 1 << 20;

/// The helper is gone: it crashed, was stopped, or said something that makes no sense.
#[derive(Debug)]
pub(super) struct Gone;

/// The process, shared with whoever may have to stop it while its answer is waited for.
pub(super) type Process = Arc<Mutex<Child>>;

pub(super) fn lock(process: &Process) -> MutexGuard<'_, Child> {
    process.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Client {
    process: Process,
    input: ChildStdin,
    output: ChildStdout,
    /// The base the helper has.
    base: Weak<Base>,
    pub(super) engine: String,
    /// A document is open in the spooler: it is cancelled before the process ends.
    pub(super) printing: bool,
}

/// How long a helper may take to start (a virus scanner may look at it first).
const START_LIMIT: Duration = Duration::from_secs(60);
/// How long cancelling a print job may take when its process is given up.
const ABORT_LIMIT: Duration = Duration::from_secs(5);

/// Runs `work`, which waits for the process, and ends the process when that takes longer than
/// `limit`; `work` then sees that it is gone.
pub(super) fn with_limit<T>(process: Process, limit: Duration, work: impl FnOnce() -> T) -> T {
    let (done, waiting) = channel::<()>();
    let _ = std::thread::Builder::new()
        .name("pdf-start-limit".into())
        .spawn(move || {
            if waiting.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                let _ = lock(&process).kill();
            }
        });
    let result = work();
    drop(done);
    result
}

impl Client {
    pub(super) fn start() -> Result<Self, PdfError> {
        let failed = |e: io::Error| {
            PdfError::Library(format!("the process of the PDF engine did not start: {e}"))
        };
        let mut child = command().map_err(failed)?.spawn().map_err(failed)?;
        let (Some(input), Some(mut output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(failed(io::ErrorKind::BrokenPipe.into()));
        };
        let process = Arc::new(Mutex::new(child));
        let hello = with_limit(process.clone(), START_LIMIT, || {
            wire::skip_to_magic(&mut output).and_then(|()| wire::read::<Hello>(&mut output))
        });
        // From here on dropping the client ends the process.
        let mut client = Self {
            process,
            input,
            output,
            base: Weak::new(),
            engine: String::new(),
            printing: false,
        };
        let hello = hello.map_err(failed)?;
        if hello.version != env!("CARGO_PKG_VERSION") {
            return Err(PdfError::Library(format!(
                "the program was updated to {}, start it again",
                hello.version
            )));
        }
        client.engine = hello.engine?;
        Ok(client)
    }

    pub(super) fn process(&self) -> Process {
        self.process.clone()
    }

    pub(super) fn is_alive(&self) -> bool {
        matches!(lock(&self.process).try_wait(), Ok(None))
    }

    /// How the process ended, for the log. Only after [`Gone`].
    pub(super) fn ended(&self) -> String {
        let mut child = lock(&self.process);
        // It may only have closed the pipe, or answer nonsense.
        if let Ok(None) = child.try_wait() {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let _ = child.kill();
        }
        child
            .wait()
            .map_or_else(|e| e.to_string(), |status| status.to_string())
    }

    fn send(&mut self, message: &[u8]) -> Result<(), Gone> {
        self.input
            .write_all(message)
            .and_then(|()| self.input.flush())
            .map_err(|_| Gone)
    }

    pub(super) fn ask(&mut self, call: &Call) -> Result<Result<Reply, PdfError>, Gone> {
        let message = match wire::encode(call) {
            Ok(message) => message,
            Err(e) => return Ok(Err(PdfError::Failed(e))),
        };
        self.send(&message)?;
        Ok(match wire::read(&mut self.output).map_err(|_| Gone)? {
            Answer::Ok(reply) => Ok(reply),
            Answer::Err(error) => Err(error),
            Answer::Panicked(text) => {
                crate::diag::error("engine", format!("a panic in the engine process: {text}"));
                Err(PdfError::Failed("internal error in the PDF engine".into()))
            }
        })
    }

    pub(super) fn load(
        &mut self,
        doc: DocId,
        origin: &Origin,
        password: Option<&str>,
    ) -> Result<Result<Facts, PdfError>, Gone> {
        let origin = match origin {
            Origin::File { path, stamp } => WireOrigin::File {
                path: path.clone(),
                stamp: wire::stamp_to_wire(*stamp),
            },
            Origin::Parts { base, tail } => {
                if let Err(e) = self.send_base(base)? {
                    return Ok(Err(PdfError::Failed(e)));
                }
                WireOrigin::Parts(tail.to_vec())
            }
        };
        let call = Call::Load {
            doc,
            origin,
            password: password.map(str::to_owned),
        };
        Ok(match self.ask(&call)? {
            Ok(Reply::Facts(facts)) => Ok(facts),
            Ok(_) => return Err(Gone),
            Err(e) => Err(e),
        })
    }

    /// Gives the helper the base of a document, unless it has it. A large file on disk goes as a
    /// handle (`edit/base.rs`: its bytes cannot change), anything else as its bytes.
    fn send_base(&mut self, base: &Arc<Base>) -> Result<Result<(), String>, Gone> {
        let weak = Arc::downgrade(base);
        if self.base.ptr_eq(&weak) {
            return Ok(Ok(()));
        }
        self.base = Weak::new();
        let start = wire::encode(&Call::BaseStart).map_err(|_| Gone)?;
        self.send(&start)?;
        if let Some(call) = self.as_handle(base) {
            let message = wire::encode(&call).map_err(|_| Gone)?;
            self.send(&message)?;
        } else {
            let mut at = 0;
            while at < base.len() {
                let mut part = vec![0; CHUNK.min(base.len() - at)];
                if let Err(e) = base.read_exact_at(at, &mut part) {
                    return Ok(Err(e.to_string()));
                }
                at += part.len();
                let message = wire::encode(&Call::BaseBytes(part)).map_err(|_| Gone)?;
                self.send(&message)?;
            }
        }
        self.base = weak;
        Ok(Ok(()))
    }

    #[cfg(windows)]
    fn as_handle(&self, base: &Base) -> Option<Call> {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn DuplicateHandle(
                from: *mut c_void,
                handle: *mut c_void,
                to: *mut c_void,
                made: *mut *mut c_void,
                access: u32,
                inherit: i32,
                options: u32,
            ) -> i32;
        }
        const DUPLICATE_SAME_ACCESS: u32 = 2;
        let Base::Disk { file, len, last } = base else {
            return None;
        };
        let child = lock(&self.process);
        let mut made = std::ptr::null_mut();
        // SAFETY: both process handles and the file handle are open for the length of the call
        // (`file` and `child` are borrowed), `made` is a valid place for the result. The new
        // handle belongs to the helper: it is told about it and closes it.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                file.as_raw_handle(),
                child.as_raw_handle(),
                &mut made,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        (ok != 0).then_some(Call::BaseFile {
            handle: made as usize as u64,
            len: *len,
            last: *last,
        })
    }

    #[cfg(not(windows))]
    fn as_handle(&self, _base: &Base) -> Option<Call> {
        None
    }

    /// Lets the window a printer driver opens in the helper come to the front.
    pub(super) fn allow_foreground(&self) {
        crate::instance::allow_foreground(lock(&self.process).id());
    }
}

impl Drop for Client {
    /// Nothing the helper has is worth saving; its files are free when this returns.
    fn drop(&mut self) {
        if self.printing && self.is_alive() {
            let _ = with_limit(self.process(), ABORT_LIMIT, || {
                self.ask(&Call::PrintAbort(0))
            });
        }
        let mut child = lock(&self.process);
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// The program itself as a helper.
fn command() -> io::Result<Command> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    arguments(&mut command);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(command)
}

#[cfg(not(test))]
fn arguments(command: &mut Command) {
    command.arg(OPTION);
}

/// The test program has no `main` of ours: the helper is a test that never returns.
#[cfg(test)]
fn arguments(command: &mut Command) {
    command
        .args(["--exact", super::tests::HELPER, "--nocapture", "--ignored"])
        .env(super::tests::IS_HELPER, "1");
    super::tests::FAULT.with_borrow(|fault| {
        if let Some(fault) = fault {
            command.env(super::server::FAULT, fault);
        }
    });
}

/// Whether the command line asks for a helper.
pub fn is_helper() -> bool {
    std::env::args_os().nth(1).is_some_and(|a| a == *OPTION)
}

/// The library the helpers load, for the report of a problem.
pub(super) fn note_library(path: Option<&Path>) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if let Some(path) = path {
        ONCE.call_once(|| crate::diag::pdfium_loaded(path));
    }
}
