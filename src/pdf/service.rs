//! The worker threads that own the PDF engines, and the handle the UI uses to talk to them: one
//! worker per open document, each with a helper process that runs PDFium (#27, `router.rs`), or one
//! for all documents ([`PdfService::start`]: the tests, and `MMPDFEDIT_ENGINE=inprocess`).
//!
//! The UI sends [`Request`]s (never blocking) and polls [`Response`]s once per frame. The worker
//! collects everything that is queued, runs the most urgent job first and drops render jobs whose
//! [`CancelToken`] was cancelled meanwhile (the user scrolled on), so a fast scroll never builds
//! up a queue of pages nobody looks at any more.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::Duration;

use super::backend::{Backend, PdfiumBackend};
use super::edit::{self, EditError, EditOp, Stamp};
use super::inmemory::Engine;
pub use super::protocol::{CancelToken, Priority, Request, Response};
use super::protocol::{Job, Layouts, failure};
use super::remote::{RemoteEngine, Watch};
use super::router::{Alone, End, Lane, LaneEnd, Router, Shared, closing, opening};
use super::text::Matcher;
use super::{DocId, PdfBackend, PdfError, PrintId, PrintOpened, RenderSpec};
use crate::print::PrintSettings;

const INTERNAL_ERROR: &str = "internal error in the PDF engine";

/// After this long without an answer the user is asked whether to go on waiting (#27).
pub const SLOW: Duration = Duration::from_secs(10);

/// Whether a file can be read: `Ok(false)` = missing, or its drive / share does not answer
/// (Windows says "not found" for both). `Path::try_exists` in the program, fakes in tests.
pub type OpenCheck = fn(&Path) -> std::io::Result<bool>;

/// The UI side: sends jobs to the worker thread and collects its answers.
pub struct PdfService {
    tx: Router,
    rx: Receiver<Response>,
    next_doc: DocId,
    open_check: Option<OpenCheck>,
    /// Documents whose open waits for its check (#58). The check thread sends the `Open` only when
    /// it still finds its id here; `close` of such a document just removes it. Both send under the
    /// lock, so a `Close` never reaches the worker before the `Open` (or `Unreachable`) of its
    /// document.
    checking: Arc<Mutex<HashSet<DocId>>>,
    /// File and password of every document that is open or being opened: a session for editing
    /// reads the file again ([`prepare_edit`](Self::prepare_edit)). In memory only.
    sources: RefCell<HashMap<DocId, (PathBuf, Option<String>)>>,
    /// Signed versions (#173): the worker never gets an edit session of them, and without one it
    /// refuses every change.
    read_only: RefCell<HashSet<DocId>>,
    /// The passwords of the unlock jobs that are not answered yet (#172).
    unlocking: RefCell<HashMap<DocId, edit::Secret>>,
    /// The page layout of each document, shared with the worker (see [`Layouts`]).
    layouts: Layouts,
    /// Opens a printer (the backend's `open_print`); runs on a thread of its own.
    open_print: fn(DocId, &PrintSettings) -> Result<PrintOpened, PdfError>,
}

impl PdfService {
    /// Starts the worker. `make` creates the backend **on the worker thread** (the engine need not
    /// be `Send`); `wake` is called after answers were queued, to repaint the UI.
    pub fn start<B: PdfBackend + 'static>(
        make: impl FnOnce() -> Result<B, PdfError> + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, jobs) = channel::<Job>();
        let (answers, rx) = channel::<Response>();
        let layouts = Layouts::default();
        let shared = layouts.clone();
        let spawned = thread::Builder::new()
            .name("pdf-worker".into())
            .spawn(move || worker(make, &jobs, &answers, &wake, &shared, &Alone));
        if let Err(e) = spawned {
            // No thread, no engine: the channels are dropped, every send will fail quietly.
            eprintln!("cannot start the PDF worker thread: {e}");
        }
        Self::with(Router::Single(tx), rx, layouts, B::open_print)
    }

    /// Starts PDFium in helper processes, one for every open document (#27). `limit` ends a job
    /// that takes longer; the window has none and asks the user ([`waiting`](Self::waiting)).
    pub fn start_engine(wake: impl Fn() + Send + Sync + 'static, limit: Option<Duration>) -> Self {
        if std::env::var_os("MMPDFEDIT_ENGINE").is_some_and(|v| v == "inprocess") {
            return Self::start(PdfiumBackend::load, wake);
        }
        if let Some(limit) = limit {
            super::remote::limit_printer(limit);
        }
        Self::start_lanes(
            |watch| RemoteEngine::start(watch).map(Backend::new),
            wake,
            limit,
        )
    }

    /// Starts a worker for every document. `make` creates the backend of each on its thread.
    pub(super) fn start_lanes<B: PdfBackend + 'static>(
        make: impl Fn(Watch) -> Result<B, PdfError> + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
        limit: Option<Duration>,
    ) -> Self {
        let (answers, rx) = channel::<Response>();
        let layouts = Layouts::default();
        let (make, wake) = (Arc::new(make), Arc::new(wake));
        // The first worker says whether there is an engine, the others need not repeat it.
        let first = AtomicBool::new(true);
        let start = {
            let (answers, wake, layouts) =
                (Mutex::new(answers.clone()), wake.clone(), layouts.clone());
            move |lanes: Weak<Shared>| {
                let (tx, jobs) = channel::<Job>();
                let watch = Watch::default();
                let lane = LaneEnd {
                    lanes,
                    announce: first.swap(false, Ordering::Relaxed),
                };
                let answers = answers.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let (make, wake, layouts) = (make.clone(), wake.clone(), layouts.clone());
                let seen = watch.clone();
                thread::Builder::new()
                    .name("pdf-worker".into())
                    .spawn(move || {
                        worker(move || make(seen), &jobs, &answers, &*wake, &layouts, &lane)
                    })?;
                Ok(Lane { tx, watch })
            }
        };
        let router = Router::lanes(Box::new(start), answers, wake).unwrap_or_else(|e| {
            eprintln!("cannot start the PDF worker thread: {e}");
            Router::Single(channel().0)
        });
        if let Router::Lanes(shared) = &router {
            let shared = Arc::downgrade(shared);
            let _ = thread::Builder::new()
                .name("pdf-slow".into())
                .spawn(move || {
                    while let Some(shared) = shared.upgrade() {
                        match limit {
                            Some(limit) => shared.stop_slow(limit),
                            None => shared.report_slow(SLOW),
                        }
                        shared.stop_closing();
                        drop(shared);
                        thread::sleep(Duration::from_secs(1));
                    }
                });
        }
        Self::with(router, rx, layouts, B::open_print)
    }

    fn with(
        tx: Router,
        rx: Receiver<Response>,
        layouts: Layouts,
        open_print: fn(DocId, &PrintSettings) -> Result<PrintOpened, PdfError>,
    ) -> Self {
        Self {
            tx,
            rx,
            next_doc: 1,
            open_check: None,
            checking: Arc::default(),
            sources: RefCell::default(),
            read_only: RefCell::default(),
            unlocking: RefCell::default(),
            layouts,
            open_print,
        }
    }

    /// How long the engine has been busy with one job of `doc`; `None` when it is not (or when it
    /// cannot be stopped because it runs in this process).
    pub fn waiting(&self, doc: DocId) -> Option<Duration> {
        self.tx.watch(doc)?.waiting()
    }

    /// Ends the job of `doc` the engine has been busy with for at least `at_least`: it fails with
    /// [`PdfError::Stopped`], the document goes on in a new process.
    pub fn stop(&self, doc: DocId, at_least: Duration) {
        if let Some(watch) = self.tx.watch(doc) {
            watch.stop(at_least);
        }
    }

    /// From now on every file is checked with `check` on a short-lived thread before its open goes
    /// to the worker (#58): opening a file on a server that does not answer takes ~20 s, and the
    /// single worker would serve no other document meanwhile. A file found unreachable is answered
    /// with [`PdfError::Unreachable`] without the engine. (A share that goes down between the check
    /// and the open still holds up the worker.)
    pub fn check_before_open(&mut self, check: OpenCheck) {
        self.open_check = Some(check);
    }

    /// Opens a document; the answer ([`Response::Opened`]) carries the returned id.
    pub fn open(&mut self, path: PathBuf, password: Option<String>) -> DocId {
        let doc = self.next_doc;
        self.next_doc += 1;
        self.sources
            .borrow_mut()
            .insert(doc, (path.clone(), password.clone()));
        let Some(check) = self.open_check else {
            self.send(
                open_job(doc, path, password),
                Priority::High,
                CancelToken::default(),
            );
            return doc;
        };
        lock(&self.checking).insert(doc);
        let (tx, checking) = (self.tx.clone(), self.checking.clone());
        let (job_path, job_password) = (path.clone(), password.clone());
        let spawned = thread::Builder::new()
            .name("pdf-open-check".into())
            .spawn(move || {
                // An error (e.g. no access) is not "unreachable": the engine tells the reason.
                let reachable = !matches!(check(&job_path), Ok(false));
                // Sent while the lock is held: see `checking`.
                let mut pending = lock(&checking);
                if !pending.remove(&doc) {
                    return; // closed meanwhile: nothing to open
                }
                let request = if reachable {
                    open_job(doc, job_path, job_password)
                } else {
                    Request::Unreachable {
                        doc,
                        path: job_path,
                    }
                };
                let _ = tx.send(Job {
                    request,
                    priority: Priority::High,
                    cancel: CancelToken::default(),
                    layout: 0,
                });
            });
        if spawned.is_err() {
            lock(&self.checking).remove(&doc);
            self.send(
                open_job(doc, path, password),
                Priority::High,
                CancelToken::default(),
            );
        }
        doc
    }

    /// Opens a document that is never changed (#173). The answer is that of [`open`](Self::open).
    pub fn open_read_only(&mut self, path: PathBuf, password: Option<String>) -> DocId {
        let doc = self.open(path, password);
        self.read_only.borrow_mut().insert(doc);
        doc
    }

    /// Asks for a page bitmap. Cancel the returned token when the page is not needed any more.
    pub fn render(&self, spec: RenderSpec, priority: Priority) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(Request::Render(spec), priority, cancel.clone());
        cancel
    }

    /// Asks for the thumbnail of a page (`spec` is the whole page at thumbnail size). Background
    /// work: it never overtakes what the view needs. Cancel the token when it is not needed.
    pub fn thumbnail(&self, spec: RenderSpec) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(Request::Thumbnail(spec), Priority::Low, cancel.clone());
        cancel
    }

    /// Asks for the outline (bookmarks) of an open document.
    pub fn outline(&self, doc: DocId) {
        self.send(
            Request::Outline { doc },
            Priority::Normal,
            CancelToken::default(),
        );
    }

    /// Asks for the properties of an open document (answer: [`Response::Properties`]).
    pub fn properties(&self, doc: DocId) {
        self.send(
            Request::Properties { doc },
            Priority::Normal,
            CancelToken::default(),
        );
    }

    /// Asks for an answer ([`Response::Released`]) once the engine has let go of the file of a
    /// closed document: the file can then be moved to the Recycle Bin.
    pub fn release(&self, doc: DocId) {
        self.send(
            Request::Release { doc },
            Priority::High,
            CancelToken::default(),
        );
    }

    /// The answer to [`relocate`](Self::relocate) came: the file of the document is `path` now
    /// (the service keeps the path for the jobs that read the file on a thread of their own).
    pub fn relocated(&self, doc: DocId, path: PathBuf) {
        if let Some(source) = self.sources.borrow_mut().get_mut(&doc) {
            source.0 = path;
        }
    }

    /// Moves the file of an open document (rename, move): answer [`Response::Relocated`]. The
    /// worker lets go of the file, moves it and reads it from the new place.
    pub fn relocate(&self, doc: DocId, to: PathBuf) {
        self.send(
            Request::Relocate { doc, to },
            Priority::High,
            CancelToken::default(),
        );
    }

    /// Asks for the text of a page (Normal priority: the user is selecting or looking at hits).
    pub fn page_text(&self, doc: DocId, page: usize) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(
            Request::PageText { doc, page },
            Priority::Normal,
            cancel.clone(),
        );
        cancel
    }

    /// Asks for the text of a page with the look of its letters (#194), for the export to Word;
    /// answered with `Response::StyledText`, never mixed up with the text of the viewer.
    pub fn page_text_styled(&self, doc: DocId, page: usize) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(
            Request::StyledText { doc, page },
            Priority::Normal,
            cancel.clone(),
        );
        cancel
    }

    /// Asks for the pictures of a page, each drawn alone (#193), for the export to Word;
    /// answered with `Response::PagePictures`.
    pub fn page_pictures(&self, doc: DocId, page: usize) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(
            Request::PagePictures { doc, page },
            Priority::Normal,
            cancel.clone(),
        );
        cancel
    }

    /// Asks for the straight rules of a page (#195), for the tables of the export to Word;
    /// answered with `Response::PageRules`.
    pub fn page_rules(&self, doc: DocId, page: usize) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(
            Request::PageRules { doc, page },
            Priority::Normal,
            cancel.clone(),
        );
        cancel
    }

    /// Asks for the points of a page the measuring tools snap to (#200); answered with
    /// `Response::PageSnapPoints`. The priority of the rules of a page, below the drawing of tiles.
    pub fn page_snap_points(&self, doc: DocId, page: usize) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(
            Request::PageSnapPoints { doc, page },
            Priority::Normal,
            cancel.clone(),
        );
        cancel
    }

    /// Asks for the links of a page (Normal priority, like its text).
    pub fn page_links(&self, doc: DocId, page: usize) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(
            Request::PageLinks { doc, page },
            Priority::Normal,
            cancel.clone(),
        );
        cancel
    }

    /// Asks for the styled lines of a page (Background priority: a whole document is read, and
    /// tiles must overtake it).
    pub fn page_styles(&self, doc: DocId, page: usize) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(
            Request::PageStyles { doc, page },
            Priority::Background,
            cancel.clone(),
        );
        cancel
    }

    /// Asks for the web addresses of a page (Background priority).
    pub fn page_urls(&self, doc: DocId, page: usize) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(
            Request::PageUrls { doc, page },
            Priority::Background,
            cancel.clone(),
        );
        cancel
    }

    /// Asks whether a page has comments (see [`Request::AnnotCount`]).
    pub fn annotation_count(&self, doc: DocId, page: usize) {
        self.send(
            Request::AnnotCount { doc, page },
            Priority::Normal,
            CancelToken::default(),
        );
    }

    /// Asks for a piece of the text of a page (see [`Request::CopyText`]).
    pub fn copy_text(
        &self,
        doc: DocId,
        page: usize,
        copy: u64,
        from: usize,
        to: usize,
    ) -> CancelToken {
        let cancel = CancelToken::default();
        let request = Request::CopyText {
            doc,
            page,
            copy,
            from,
            to,
        };
        self.send(request, Priority::Background, cancel.clone());
        cancel
    }

    /// Asks for the hits of `matcher` on one page (see [`Request::Find`]); background work that
    /// everything else overtakes.
    pub fn find(
        &self,
        doc: DocId,
        page: usize,
        search: u64,
        matcher: Arc<Matcher>,
        claimed: Arc<AtomicUsize>,
    ) -> CancelToken {
        let cancel = CancelToken::default();
        let request = Request::Find {
            doc,
            page,
            search,
            matcher,
            claimed,
        };
        self.send(request, Priority::Background, cancel.clone());
        cancel
    }

    /// Starts a print job (answer: [`Response::PrintStarted`]).
    ///
    /// The printer is opened on a thread of its own: a driver may show a box there (the Save
    /// dialog of "Microsoft Print to PDF") and wait for the user, and the worker must go on with
    /// the tiles, thumbnails and searches meanwhile (#40). The result comes back as a request.
    pub fn print_start(&self, id: PrintId, doc: DocId, settings: PrintSettings) {
        self.tx.print_of(id, doc);
        let (tx, open) = (self.tx.clone(), self.open_print);
        let job = settings.clone();
        let spawned = thread::Builder::new()
            .name("pdf-print-open".into())
            .spawn(move || {
                let result =
                    catch_unwind(AssertUnwindSafe(|| open(doc, &job))).unwrap_or_else(|_| {
                        caught("opening the printer");
                        Err(PdfError::Failed(INTERNAL_ERROR.into()))
                    });
                let request = Request::PrintOpened {
                    id,
                    doc,
                    settings: job,
                    result,
                };
                let _ = tx.send(Job {
                    request,
                    priority: Priority::Normal,
                    cancel: CancelToken::default(),
                    layout: 0,
                });
            });
        if let Err(e) = spawned {
            let result = Err(PdfError::Failed(e.to_string()));
            let request = Request::PrintOpened {
                id,
                doc,
                settings,
                result,
            };
            self.send(request, Priority::Normal, CancelToken::default());
        }
    }

    /// Prints one page (`None` = a blank side) of a started job (answer: [`Response::PrintedPage`]).
    pub fn print_page(&self, id: PrintId, page: Option<usize>) {
        let request = Request::PrintPage { id, page };
        self.send(request, Priority::Normal, CancelToken::default());
    }

    /// Ends a job after its last page (answer: [`Response::PrintFinished`]).
    pub fn print_end(&self, id: PrintId) {
        self.send(
            Request::PrintEnd { id },
            Priority::Normal,
            CancelToken::default(),
        );
    }

    /// Cancels a job; it overtakes the queued pages.
    pub fn print_abort(&self, id: PrintId) {
        self.send(
            Request::PrintAbort { id },
            Priority::High,
            CancelToken::default(),
        );
    }

    /// Closes a document; one whose open still waits for its check is just never opened.
    pub fn close(&self, doc: DocId) {
        self.sources.borrow_mut().remove(&doc);
        self.read_only.borrow_mut().remove(&doc);
        self.unlocking.borrow_mut().remove(&doc);
        let mut pending = lock(&self.checking);
        if pending.remove(&doc) {
            return;
        }
        // Sent under the lock, so it cannot overtake the `Open` a check thread is sending now.
        self.send(
            Request::Close { doc },
            Priority::High,
            CancelToken::default(),
        );
    }

    /// A document was written to `path` (Save, Save As): it is read from there from now on.
    /// `stamp` is the file as written. No answer.
    pub fn moved(&self, doc: DocId, path: PathBuf, stamp: Stamp) {
        if let Some(source) = self.sources.borrow_mut().get_mut(&doc) {
            source.0 = path.clone();
        }
        let request = Request::Moved { doc, path, stamp };
        self.send(request, Priority::High, CancelToken::default());
    }

    /// Makes a document ready for editing (answer: [`Response::EditReady`]). The file is read and
    /// parsed on a thread of its own: it needs no engine, and a large file or a share that stopped
    /// answering must not hold up the worker (as in #58).
    pub fn prepare_edit(&self, doc: DocId) {
        let failed = |error| {
            let result = Err(error);
            let request = Request::EditLoaded { doc, result };
            self.send(request, Priority::High, CancelToken::default());
        };
        if self.read_only.borrow().contains(&doc) {
            return failed(EditError::SignedVersion);
        }
        let Some((path, password)) = self.sources.borrow().get(&doc).cloned() else {
            return failed(EditError::NoSuchTarget);
        };
        let tx = self.tx.clone();
        let spawned = thread::Builder::new()
            .name("pdf-edit-load".into())
            .spawn(move || {
                let load = || edit::load_file(&path, password.as_deref());
                let result = catch_unwind(AssertUnwindSafe(load)).unwrap_or_else(|_| {
                    caught("reading a document for editing");
                    Err(EditError::Unreadable("internal error while reading".into()))
                });
                let _ = tx.send(Job {
                    request: Request::EditLoaded { doc, result },
                    priority: Priority::High,
                    cancel: CancelToken::default(),
                    layout: 0,
                });
            });
        if let Err(e) = spawned {
            failed(EditError::Engine(e.to_string()));
        }
    }

    /// The file and password a document was opened with (the signature check reads the file).
    pub fn source_of(&self, doc: DocId) -> Option<(PathBuf, Option<String>)> {
        self.sources.borrow().get(&doc).cloned()
    }

    /// Reads the comments of a document without an edit session (answer:
    /// [`Response::Annotations`]). Like [`prepare_edit`](Self::prepare_edit) on a thread of its
    /// own; the document is dropped once listed, so looking at the comments of a file does not
    /// keep the memory an edit session takes (#13, #64).
    pub fn list_annotations(&self, doc: DocId) {
        let failed = |error| {
            let result = Err(error);
            let request = Request::Listed { doc, result };
            self.send(request, Priority::Normal, CancelToken::default());
        };
        let Some((path, password)) = self.sources.borrow().get(&doc).cloned() else {
            return failed(EditError::NoSuchTarget);
        };
        let tx = self.tx.clone();
        let spawned = thread::Builder::new()
            .name("pdf-annot-list".into())
            .spawn(move || {
                let list = || edit::list_file(&path, password.as_deref());
                let result = catch_unwind(AssertUnwindSafe(list)).unwrap_or_else(|_| {
                    caught("listing the comments");
                    Err(EditError::Unreadable("internal error while reading".into()))
                });
                let _ = tx.send(Job {
                    request: Request::Listed { doc, result },
                    priority: Priority::Normal,
                    cancel: CancelToken::default(),
                    layout: 0,
                });
            });
        if let Err(e) = spawned {
            failed(EditError::Engine(e.to_string()));
        }
    }

    /// Reads an attached file out of a document, on a thread of its own (#100).
    pub fn attached_file(
        &self,
        doc: DocId,
        stream: (u32, u16),
        done: impl FnOnce(Result<Vec<u8>, EditError>) + Send + 'static,
    ) {
        let Some((path, password)) = self.sources.borrow().get(&doc).cloned() else {
            return done(Err(EditError::NoSuchTarget));
        };
        // A thread that does not start drops `done`: its receiver sees the channel closed.
        let _ = thread::Builder::new()
            .name("pdf-attachment".into())
            .spawn(move || {
                let read = || edit::extract_file(&path, password.as_deref(), stream);
                done(catch_unwind(AssertUnwindSafe(read)).unwrap_or_else(|_| {
                    caught("reading an attachment");
                    Err(EditError::Unreadable("internal error while reading".into()))
                }));
            });
    }

    /// One change of a document that is ready for editing (answer: [`Response::Edited`]).
    pub fn edit(&self, doc: DocId, op: EditOp) {
        // What was asked before names pages as they were: the worker drops it from now on.
        if matches!(op, EditOp::Pages(_)) {
            self.layouts.bump(doc);
        }
        let op = Box::new(op);
        let request = Request::Edit { doc, op };
        self.send(request, Priority::High, CancelToken::default());
    }

    /// Asks for the bytes of a changed document (answer: [`Response::Snapshot`]).
    pub fn snapshot(&self, doc: DocId) {
        let request = Request::Snapshot { doc };
        self.send(request, Priority::Normal, CancelToken::default());
    }

    /// Asks the worker to open the document again with `password`, in place (answer:
    /// [`Response::Unlocked`], #172). The password stays here until the answer: when it was the
    /// owner password it replaces the one the file and the threads that read it again are opened
    /// with ([`source_of`](Self::source_of)); it is never kept otherwise.
    pub fn unlock(&self, doc: DocId, password: String) {
        self.unlocking
            .borrow_mut()
            .insert(doc, edit::Secret(password.clone()));
        let request = Request::Unlock {
            doc,
            password: edit::Secret(password),
        };
        self.send(request, Priority::High, CancelToken::default());
    }

    /// Looks at an answer on its way to the UI: a successful unlock changes the password of the
    /// document.
    fn seen(&self, response: Response) -> Response {
        if let Response::Unlocked { doc, result } = &response {
            let password = self.unlocking.borrow_mut().remove(doc);
            if let (Ok(_), Some(password), Some(source)) =
                (result, password, self.sources.borrow_mut().get_mut(doc))
            {
                source.1 = Some(password.0);
            }
        }
        response
    }

    /// The next answer of the worker, waiting for it (the command line `--print`); `None` when
    /// the worker is gone (it panicked or never started).
    pub fn recv(&self) -> Option<Response> {
        self.rx.recv().ok().map(|r| self.seen(r))
    }

    /// The next answer of the worker, if there is one.
    pub fn poll(&self) -> Option<Response> {
        self.rx.try_recv().ok().map(|r| self.seen(r))
    }

    /// The engine for a thread that works on files in memory and waits for the answers (#108).
    pub fn engine(&self) -> Engine {
        Engine::new(self.tx.clone())
    }

    fn send(&self, request: Request, priority: Priority, cancel: CancelToken) {
        // A send fails only when the worker is gone (it panicked or never started).
        let layout = request.page_bound().map_or(0, |doc| self.layouts.of(doc));
        let _ = self.tx.send(Job {
            request,
            priority,
            cancel,
            layout,
        });
    }
}

fn worker<B: PdfBackend>(
    make: impl FnOnce() -> Result<B, PdfError>,
    jobs: &Receiver<Job>,
    answers: &Sender<Response>,
    wake: &impl Fn(),
    layouts: &Layouts,
    end: &impl End,
) {
    let mut backend = make();
    if end.announces() {
        let _ = answers.send(match &backend {
            Ok(b) => Response::Ready { engine: b.name() },
            Err(e) => Response::Unavailable(e.clone()),
        });
        wake();
    }

    let mut queue: Vec<Job> = Vec::new();
    // The print jobs that were aborted: a printer that was still being opened (a driver's box
    // open) is dropped when it arrives, which cancels it (#40).
    let mut aborted_prints: HashSet<PrintId> = HashSet::new();
    // Ends when the UI side (the sender) is dropped.
    while let Ok(first) = jobs.recv() {
        queue.push(first);
        loop {
            // Collect what arrived meanwhile, so a more urgent job can overtake.
            queue.extend(jobs.try_iter());
            queue.retain(|j| !j.cancel.is_cancelled());
            // Asked for pages that are others now (#16): no answer, the UI asks again.
            queue.retain(|j| {
                j.request
                    .page_bound()
                    .is_none_or(|doc| layouts.of(doc) == j.layout)
            });
            // `min_by_key` keeps the first of equal keys: FIFO inside one priority.
            let Some(i) = queue
                .iter()
                .enumerate()
                .min_by_key(|(_, j)| j.priority)
                .map(|(i, _)| i)
            else {
                break;
            };
            let job = queue.remove(i);
            if let Request::PrintOpened { id, .. } = &job.request
                && aborted_prints.remove(id)
            {
                if let Some(a) = failure(&job.request, PdfError::Cancelled) {
                    let _ = answers.send(a);
                }
                continue;
            }
            if let Request::PrintAbort { id } = job.request {
                aborted_prints.insert(id);
                // The abort overtakes the queued steps of its job (#56): a start that has not run
                // yet must not open a spooler job (or a driver's Save dialog) after the cancel.
                for dropped in take_print_steps(&mut queue, id) {
                    if let Some(a) = failure(&dropped, PdfError::Cancelled) {
                        let _ = answers.send(a);
                    }
                }
            }
            let closes = closing(&job.request);
            let opens = opening(&job.request);
            let answer = run(&mut backend, job.request);
            // A document that did not open is never closed.
            let failed = matches!(&answer, Some(Response::Opened { result: Err(_), .. }));
            if let Some(doc) = closes.or(opens.filter(|_| failed)) {
                end.closed(doc);
            }
            if let Some(a) = answer {
                let _ = answers.send(a);
                // After every answer: with a long queue of background jobs an urgent answer must
                // not wait for the queue to drain (egui merges repaint requests).
                wake();
            }
            if queue.is_empty() {
                break;
            }
        }
        wake();
    }
}

fn open_job(doc: DocId, path: PathBuf, password: Option<String>) -> Request {
    Request::Open {
        doc,
        path,
        password,
    }
}

/// Locks the set of documents being checked; a panic of another holder does not poison it for
/// good (the set stays consistent: every change is a single insert or remove).
fn lock(set: &Mutex<HashSet<DocId>>) -> std::sync::MutexGuard<'_, HashSet<DocId>> {
    set.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Removes the queued start, page and end requests of the print job `id` and returns them.
fn take_print_steps(queue: &mut Vec<Job>, id: PrintId) -> Vec<Request> {
    let (steps, rest): (Vec<Job>, Vec<Job>) = std::mem::take(queue).into_iter().partition(|j| {
        matches!(
            j.request,
            Request::PrintOpened { id: i, .. }
                | Request::PrintPage { id: i, .. }
                | Request::PrintEnd { id: i } if i == id
        )
    });
    *queue = rest;
    steps.into_iter().map(|j| j.request).collect()
}

/// Runs one job; a panic inside the engine becomes an error answer instead of killing the worker.
fn run<B: PdfBackend>(backend: &mut Result<B, PdfError>, request: Request) -> Option<Response> {
    let b = match backend {
        Ok(b) => b,
        Err(e) => return failure(&request, e.clone()),
    };
    // The loaded session moves into the engine, so this job cannot be borrowed like the others.
    let request = match request {
        Request::EditLoaded { doc, result } => {
            let install = || result.and_then(|loaded| b.edit_install(doc, loaded));
            let result = catch_unwind(AssertUnwindSafe(install)).unwrap_or_else(|_| {
                caught("starting an edit session");
                Err(EditError::Engine(INTERNAL_ERROR.into()))
            });
            return Some(Response::EditReady { doc, result });
        }
        Request::PrintOpened {
            id,
            doc,
            settings,
            result,
        } => {
            let start = || result.and_then(|opened| b.print_start(id, doc, &settings, opened));
            let result = catch_unwind(AssertUnwindSafe(start)).unwrap_or_else(|_| {
                caught("starting a print job");
                Err(PdfError::Failed(INTERNAL_ERROR.into()))
            });
            return Some(Response::PrintStarted { id, result });
        }
        Request::Listed { doc, result } => {
            let check = || result.and_then(|listing| b.listed(doc, listing));
            let result = catch_unwind(AssertUnwindSafe(check)).unwrap_or_else(|_| {
                caught("listing the comments");
                Err(EditError::Engine(INTERNAL_ERROR.into()))
            });
            return Some(Response::Annotations { doc, result });
        }
        other => other,
    };
    let result = catch_unwind(AssertUnwindSafe(|| match &request {
        Request::Open {
            doc,
            path,
            password,
        } => {
            let started = std::time::Instant::now();
            let result = b.open(*doc, path, password.as_deref());
            log_open(*doc, path, password.is_some(), started.elapsed(), &result);
            Some(Response::Opened {
                doc: *doc,
                path: path.clone(),
                result,
            })
        }
        // Found by the check: the engine is not asked.
        Request::Unreachable { doc, path } => {
            crate::diag::warn(
                "open",
                format!("{} is unreachable", crate::diag::doc_label(*doc, path)),
            );
            Some(Response::Opened {
                doc: *doc,
                path: path.clone(),
                result: Err(PdfError::Unreachable),
            })
        }
        Request::Memory(job) => {
            let _ = job.answer.send(super::inmemory::run(b, &job.op));
            None
        }
        Request::Render(spec) => Some(Response::Rendered {
            spec: *spec,
            result: b.render(spec),
        }),
        Request::Thumbnail(spec) => Some(Response::Thumbnail {
            spec: *spec,
            result: b.render(spec),
        }),
        Request::Outline { doc } => Some(Response::Outline {
            doc: *doc,
            result: b.outline(*doc),
        }),
        Request::Properties { doc } => Some(Response::Properties {
            doc: *doc,
            result: b.properties(*doc),
        }),
        Request::Relocate { doc, to } => Some(Response::Relocated {
            doc: *doc,
            to: to.clone(),
            result: b.relocate(*doc, to),
        }),
        Request::PageText { doc, page } => Some(Response::PageText {
            doc: *doc,
            page: *page,
            result: b.page_text(*doc, *page),
        }),
        Request::StyledText { doc, page } => Some(Response::StyledText {
            doc: *doc,
            page: *page,
            result: b.page_text_styled(*doc, *page),
        }),
        Request::PagePictures { doc, page } => Some(Response::PagePictures {
            doc: *doc,
            page: *page,
            result: b.page_pictures(*doc, *page),
        }),
        Request::PageRules { doc, page } => Some(Response::PageRules {
            doc: *doc,
            page: *page,
            result: b.page_rules(*doc, *page),
        }),
        Request::PageSnapPoints { doc, page } => Some(Response::PageSnapPoints {
            doc: *doc,
            page: *page,
            result: b.page_snap_points(*doc, *page),
        }),
        Request::PageLinks { doc, page } => Some(Response::PageLinks {
            doc: *doc,
            page: *page,
            result: b.page_links(*doc, *page),
        }),
        Request::PageStyles { doc, page } => Some(Response::PageStyles {
            doc: *doc,
            page: *page,
            result: b.page_styles(*doc, *page),
        }),
        Request::PageUrls { doc, page } => Some(Response::PageUrls {
            doc: *doc,
            page: *page,
            result: b.page_urls(*doc, *page),
        }),
        Request::AnnotCount { doc, page } => Some(Response::AnnotCount {
            doc: *doc,
            page: *page,
            result: b.annotation_count(*doc, *page),
        }),
        Request::CopyText {
            doc,
            page,
            copy,
            from,
            to,
        } => Some(Response::CopiedText {
            doc: *doc,
            copy: *copy,
            page: *page,
            result: b.page_text(*doc, *page).map(|t| t.copy(*from, *to)),
        }),
        Request::Find {
            doc,
            page,
            search,
            matcher,
            claimed,
        } => {
            let (chars, result) = match b.page_text(*doc, *page) {
                Ok(t) => (t.chars.len(), Ok(matcher.find_with_snippets(&t, claimed))),
                Err(e) => (0, Err(e)),
            };
            Some(Response::Found {
                doc: *doc,
                page: *page,
                search: *search,
                chars,
                result,
            })
        }
        Request::PrintOpened { .. } => None,
        Request::PrintPage { id, page } => Some(Response::PrintedPage {
            id: *id,
            result: b.print_page(*id, *page),
        }),
        Request::PrintEnd { id } => Some(Response::PrintFinished {
            id: *id,
            result: b.print_end(*id),
        }),
        Request::PrintAbort { id } => {
            b.print_abort(*id);
            None
        }
        Request::Moved { doc, path, stamp } => {
            b.moved(*doc, path, *stamp);
            None
        }
        Request::Close { doc } => {
            b.close(*doc);
            None
        }
        Request::Release { doc } => {
            b.close(*doc);
            Some(Response::Released { doc: *doc })
        }
        Request::Edit { doc, op } => Some(Response::Edited {
            doc: *doc,
            result: b.edit(*doc, op),
        }),
        Request::Snapshot { doc } => Some(Response::Snapshot {
            doc: *doc,
            result: b.snapshot(*doc),
        }),
        Request::Unlock { doc, password } => {
            let result = b.unlock(*doc, &password.0);
            crate::diag::info(
                "unlock",
                format!(
                    "document {doc}: {}",
                    if result.is_ok() {
                        "unlocked"
                    } else {
                        "refused"
                    }
                ),
            );
            Some(Response::Unlocked { doc: *doc, result })
        }
        // Taken out above.
        Request::EditLoaded { .. } | Request::Listed { .. } => None,
    }));
    result.unwrap_or_else(|_| {
        caught("a job of the worker");
        failure(&request, PdfError::Failed(INTERNAL_ERROR.into()))
    })
}

/// A panic that was caught and became an error answer (the panic hook wrote where and why).
fn caught(what: &str) {
    crate::diag::error("engine", format!("a panic was caught in {what}"));
}

/// The log entry of an open: the number of the document, never its text or title.
fn log_open(
    doc: DocId,
    path: &std::path::Path,
    password: bool,
    took: std::time::Duration,
    result: &Result<super::DocInfo, PdfError>,
) {
    let label = crate::diag::doc_label(doc, path);
    match result {
        Ok(info) => {
            let size = std::fs::metadata(path).map_or_else(
                |_| "size unknown".to_owned(),
                |m| format!("{} bytes", m.len()),
            );
            let mut flags = Vec::new();
            for (on, name) in [
                (password, "password"),
                (info.has_form, "form"),
                (info.xfa, "xfa"),
                (!info.may_print, "printing denied"),
                (!info.may_copy, "copying denied"),
            ] {
                if on {
                    flags.push(name);
                }
            }
            crate::diag::info(
                "open",
                format!(
                    "{label} opened: {} pages, {size}, {} ms{}{}",
                    info.pages.len(),
                    took.as_millis(),
                    if flags.is_empty() { "" } else { ", " },
                    flags.join(", ")
                ),
            );
        }
        // `Password` is a question, not a failure.
        Err(PdfError::Password) => crate::diag::info(
            "open",
            format!(
                "{label} needs a password{}",
                if password { " (wrong)" } else { "" }
            ),
        ),
        Err(e) => crate::diag::warn("open", format!("{label} failed: {e}")),
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
