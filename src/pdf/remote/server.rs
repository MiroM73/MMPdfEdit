//! The helper process (`mmpdfedit --pdf-engine`, started only by the program itself): runs PDFium for
//! one document or one print job and answers the calls of the program (#27). It opens no window,
//! reads no settings and writes no log.
//!
//! One thread reads the calls, one works. When the program is gone (closed or crashed) its end of
//! the pipe closes and the reading thread ends the process, also when PDFium hangs.

use std::fs::File;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(debug_assertions)]
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use super::wire::{self, Answer, Call, Hello, MAGIC, Reply, WireOrigin};
use crate::pdf::edit::Base;
use crate::pdf::engine::{Origin, RawEngine};
use crate::pdf::pdfium::LocalEngine;
use crate::pdf::{PdfError, PrintOpened, RenderSpec, winprint};

/// PDFium goes deep into nested objects; only what is used takes memory.
const STACK: usize = 64 << 20;

/// The text of the last panic, taken by the answer that reports it.
static PANIC: Mutex<Option<String>> = Mutex::new(None);

/// Runs the helper until the program closes the pipe.
pub fn serve() -> ! {
    no_error_boxes();
    std::panic::set_hook(Box::new(|info| {
        let text = crate::diag::panic_text(info);
        *PANIC.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
    }));
    let worker = std::thread::Builder::new()
        .name("pdf-engine".into())
        .stack_size(STACK)
        .spawn(work);
    let ended = worker.map(|thread| thread.join().is_ok());
    std::process::exit(if matches!(ended, Ok(true)) { 0 } else { 1 })
}

fn work() {
    let Some((mut input, mut output)) = streams() else {
        return;
    };
    let engine = LocalEngine::load();
    let hello = Hello {
        version: env!("CARGO_PKG_VERSION").into(),
        engine: engine.as_ref().map(RawEngine::name).map_err(Clone::clone),
    };
    let Ok(hello) = wire::encode(&hello) else {
        return;
    };
    if output.write_all(&MAGIC).is_err() || wire::write(&mut output, &hello).is_err() {
        return;
    }
    let Ok(engine) = engine else { return };
    let (tx, calls) = channel::<Call>();
    let reader = std::thread::Builder::new()
        .name("pdf-calls".into())
        .spawn(move || {
            while let Ok(call) = wire::read(&mut input) {
                if tx.send(call).is_err() {
                    break;
                }
            }
            std::process::exit(0);
        });
    if reader.is_ok() {
        let mut server = Server {
            engine,
            base: Arc::default(),
            printer: PrintOpened::Nothing,
        };
        server.run(&calls, &mut output);
    }
}

/// The pipes themselves: `Stdout` looks for line ends in what it writes.
fn streams() -> Option<(File, File)> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Some((
            std::io::stdin()
                .as_handle()
                .try_clone_to_owned()
                .ok()?
                .into(),
            std::io::stdout()
                .as_handle()
                .try_clone_to_owned()
                .ok()?
                .into(),
        ))
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Some((
            std::io::stdin().as_fd().try_clone_to_owned().ok()?.into(),
            std::io::stdout().as_fd().try_clone_to_owned().ok()?.into(),
        ))
    }
}

struct Server {
    engine: LocalEngine,
    /// The base of the documents loaded from parts.
    base: Arc<Base>,
    printer: PrintOpened,
}

impl Server {
    fn run(&mut self, calls: &Receiver<Call>, output: &mut File) {
        while let Ok(call) = calls.recv() {
            let done = catch_unwind(AssertUnwindSafe(|| self.call(call)));
            let answer = match done {
                Ok(None) => continue,
                Ok(Some(Ok(reply))) => Answer::Ok(reply),
                Ok(Some(Err(error))) => Answer::Err(error),
                Err(_) => Answer::Panicked(
                    PANIC
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take()
                        .unwrap_or_default(),
                ),
            };
            let bytes = wire::encode(&answer)
                .or_else(|e| wire::encode(&Answer::Err(PdfError::Failed(e))))
                .unwrap_or_default();
            if wire::write(output, &bytes).is_err() {
                return;
            }
        }
    }

    /// Does one call; `None` for those without an answer.
    fn call(&mut self, call: Call) -> Option<Result<Reply, PdfError>> {
        let e = &mut self.engine;
        Some(match call {
            Call::BaseStart => {
                self.base = Arc::default();
                return None;
            }
            Call::BaseBytes(more) => {
                // Nobody else has the base yet: the documents take it with `Load`.
                if let Some(Base::Memory(bytes)) = Arc::get_mut(&mut self.base)
                    && let Some(bytes) = Arc::get_mut(bytes)
                {
                    bytes.extend_from_slice(&more);
                }
                return None;
            }
            Call::BaseFile { handle, len, last } => {
                if let Some(file) = file_of(handle) {
                    self.base = Arc::new(Base::Disk { file, len, last });
                }
                return None;
            }
            Call::Open {
                doc,
                path,
                password,
            } => {
                fault_open(&path);
                e.open(doc, &path, password.as_deref()).map(Reply::Opened)
            }
            Call::Load {
                doc,
                origin,
                password,
            } => {
                let origin = match origin {
                    WireOrigin::File { path, stamp } => Origin::File {
                        path,
                        stamp: wire::stamp_from_wire(stamp),
                    },
                    WireOrigin::Parts(tail) => Origin::Parts {
                        base: self.base.clone(),
                        tail: Arc::new(tail),
                    },
                };
                e.load(doc, &origin, password.as_deref()).map(Reply::Facts)
            }
            Call::Show(doc) => e.show(doc).map(|()| Reply::Done),
            Call::Discard(doc) => {
                e.discard(doc);
                Ok(Reply::Done)
            }
            Call::Unload(doc) => {
                e.unload(doc);
                Ok(Reply::Done)
            }
            Call::Reopen(doc) => {
                e.reopen(doc);
                Ok(Reply::Done)
            }
            Call::PageFacts { doc, page, of } => e.page_facts(doc, page, of).map(Reply::PageFacts),
            Call::Labels(doc) => e.labels(doc).map(Reply::Labels),
            Call::Render(spec) => {
                fault(&spec);
                e.render(&spec).map(Reply::Bitmap)
            }
            Call::Outline(doc) => e.outline(doc).map(Reply::Outline),
            Call::PageText { doc, page, styled } => {
                fault_text(page);
                e.page_text(doc, page, styled).map(Reply::Text)
            }
            Call::PagePictures(doc, page) => e.page_pictures(doc, page).map(Reply::Pictures),
            Call::PageRules(doc, page) => e.page_rules(doc, page).map(Reply::Rules),
            Call::PageSnapPoints(doc, page) => e.page_snap_points(doc, page).map(Reply::SnapPoints),
            Call::PageStyles(doc, page) => e.page_styles(doc, page).map(Reply::Styles),
            Call::PageLinks(doc, page) => e.page_links(doc, page).map(Reply::Links),
            Call::AnnotationCount(doc, page) => e.annotation_count(doc, page).map(Reply::Count),
            Call::Properties(doc) => e.properties(doc).map(Reply::Properties),
            Call::PrinterSupport(printer) => {
                fault_printer();
                Ok(Reply::PrinterSupport(winprint::printer_support(&printer)))
            }
            Call::PrintOpen(doc, settings) => {
                LocalEngine::open_print(doc, &settings).map(|opened| {
                    self.printer = opened;
                    Reply::Done
                })
            }
            Call::PrintStart(id, doc, settings) => {
                let opened = std::mem::take(&mut self.printer);
                e.print_start(id, doc, &settings, opened)
                    .map(Reply::PrintStarted)
            }
            Call::PrintSide(id, side) => e.print_side(id, &side).map(|()| Reply::Done),
            Call::PrintEnd(id) => e.print_end(id).map(|()| Reply::Done),
            Call::PrintAbort(id) => {
                self.printer = PrintOpened::Nothing;
                e.print_abort(id);
                Ok(Reply::Done)
            }
            Call::Close(doc) => {
                e.close(doc);
                Ok(Reply::Done)
            }
        })
    }
}

/// The file of a handle the program made for this process.
#[cfg(windows)]
fn file_of(handle: u64) -> Option<File> {
    use std::os::windows::io::{FromRawHandle, RawHandle};
    // SAFETY: the program duplicated the handle into this process for this call and told nobody
    // else about it, so this is its only owner.
    Some(unsafe { File::from_raw_handle(handle as usize as RawHandle) })
}

#[cfg(not(windows))]
fn file_of(_handle: u64) -> Option<File> {
    None
}

/// A crash ends the process at once, without the "has stopped working" box of Windows: the program
/// tells the user.
fn no_error_boxes() {
    #[cfg(windows)]
    {
        const SEM_FAILCRITICALERRORS: u32 = 1;
        const SEM_NOGPFAULTERRORBOX: u32 = 2;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetErrorMode(mode: u32) -> u32;
        }
        // SAFETY: a plain call with a value; it only changes this process.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    }
}

/// The name of the variable that makes a debug build fail on purpose: `crash@2` ends the helper
/// that draws page 2 (1-based) as an access violation would, `hang@2` never answers. For work
/// that draws nothing (Find in a folder, #206): `hang-open@name` never answers the opening of a
/// file whose name contains `name`, `hang-text@2` never answers the text of page 2. A printer
/// driver: `crash-printer` and `hang-printer`, when it is asked what the printer can do.
#[cfg(any(test, debug_assertions))]
pub(super) const FAULT: &str = "MMPDFEDIT_ENGINE_FAULT";

#[cfg(debug_assertions)]
fn fault(spec: &RenderSpec) {
    let Ok(wanted) = std::env::var(FAULT) else {
        return;
    };
    let Some((what, page)) = wanted.split_once('@') else {
        return;
    };
    if page.parse() != Ok(spec.page + 1) {
        return;
    }
    match what {
        "crash" => std::process::abort(),
        "hang" => never(),
        "panic" => panic!("a panic on purpose"),
        _ => {}
    }
}

#[cfg(not(debug_assertions))]
fn fault(_spec: &RenderSpec) {}

#[cfg(debug_assertions)]
fn fault_open(path: &Path) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if let Ok(wanted) = std::env::var(FAULT)
        && wanted
            .strip_prefix("hang-open@")
            .is_some_and(|part| !part.is_empty() && name.contains(part))
    {
        never();
    }
}

#[cfg(not(debug_assertions))]
fn fault_open(_path: &std::path::Path) {}

#[cfg(debug_assertions)]
fn fault_text(page: usize) {
    if std::env::var(FAULT).is_ok_and(|wanted| wanted == format!("hang-text@{}", page + 1)) {
        never();
    }
}

#[cfg(not(debug_assertions))]
fn fault_text(_page: usize) {}

#[cfg(debug_assertions)]
fn fault_printer() {
    match std::env::var(FAULT).as_deref() {
        Ok("crash-printer") => std::process::abort(),
        Ok("hang-printer") => never(),
        _ => {}
    }
}

#[cfg(not(debug_assertions))]
fn fault_printer() {}

#[cfg(debug_assertions)]
fn never() -> ! {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}
