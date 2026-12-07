//! The worker thread that owns the PDF engine, and the handle the UI uses to talk to it.
//!
//! The UI sends [`Request`]s (never blocking) and polls [`Response`]s once per frame. The worker
//! collects everything that is queued, runs the most urgent job first and drops render jobs whose
//! [`CancelToken`] was cancelled meanwhile (the user scrolled on), so a fast scroll never builds
//! up a queue of pages nobody looks at any more.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use super::text::{Matcher, PageFound, PageText};
use super::{Bitmap, DocId, DocInfo, OutlineItem, PdfBackend, PdfError, PrintId, RenderSpec};
use crate::print::PrintSettings;

/// Cancels a queued job: the worker skips it when it is cancelled before it started.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// How urgent a job is; the worker always runs the most urgent queued job next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// What is on the screen now (visible pages).
    High,
    /// Pages next to the visible ones.
    Normal,
    /// Thumbnails and page previews.
    Low,
    /// Search: many jobs are queued at once and all of them can wait.
    Background,
}

#[derive(Debug)]
pub enum Request {
    Open {
        doc: DocId,
        path: PathBuf,
        password: Option<String>,
    },
    /// The check of [`PdfService::check_before_open`] found the file unreachable: the worker only
    /// answers `Opened` with [`PdfError::Unreachable`], the engine is not asked. (The worker stays
    /// the only sender of answers, so `recv` still ends when it is gone.)
    Unreachable {
        doc: DocId,
        path: PathBuf,
    },
    Render(RenderSpec),
    /// A thumbnail of a page: rendered like a tile, but answered with [`Response::Thumbnail`], so
    /// the UI can never mistake it for a tile of the view (and a failed thumbnail never fails the
    /// document).
    Thumbnail(RenderSpec),
    Outline {
        doc: DocId,
    },
    /// The characters of a page with their boxes (selection, copy, highlighting the hits).
    PageText {
        doc: DocId,
        page: usize,
    },
    /// The text of the characters `from..=to` of a page, for copying a selection that spans more
    /// pages than the UI keeps; one job per page, `copy` is the id of the copy.
    CopyText {
        doc: DocId,
        page: usize,
        copy: u64,
        from: usize,
        to: usize,
    },
    /// Searches one page. The UI sends one such job per page and the next one when the answer
    /// came, so a long search never blocks the view for more than one page; `search` is the id
    /// of the search (answers of an older one are ignored).
    Find {
        doc: DocId,
        page: usize,
        search: u64,
        /// Compiled once for the whole search.
        matcher: Arc<Matcher>,
        /// The hits of the search so far (see [`Matcher::find_with_snippets`]).
        claimed: Arc<AtomicUsize>,
    },
    /// Opens the printer and the document of a print job (see `PdfBackend::print_start`). The UI
    /// sends one [`Request::PrintPage`] at a time, so a long job never blocks the view and can be
    /// cancelled between pages.
    PrintStart {
        id: PrintId,
        doc: DocId,
        settings: PrintSettings,
    },
    PrintPage {
        id: PrintId,
        page: usize,
    },
    PrintEnd {
        id: PrintId,
    },
    /// Cancels a job; has no answer.
    PrintAbort {
        id: PrintId,
    },
    Close {
        doc: DocId,
    },
}

#[derive(Debug)]
struct Job {
    request: Request,
    priority: Priority,
    cancel: CancelToken,
}

#[derive(Debug)]
pub enum Response {
    /// The engine started; `engine` is its name.
    Ready { engine: String },
    /// The engine could not start (e.g. `pdfium.dll` is missing); every job will fail with this.
    Unavailable(PdfError),
    Opened {
        doc: DocId,
        path: PathBuf,
        result: Result<DocInfo, PdfError>,
    },
    Rendered {
        spec: RenderSpec,
        result: Result<Bitmap, PdfError>,
    },
    Thumbnail {
        spec: RenderSpec,
        result: Result<Bitmap, PdfError>,
    },
    Outline {
        doc: DocId,
        result: Result<Vec<OutlineItem>, PdfError>,
    },
    PageText {
        doc: DocId,
        page: usize,
        result: Result<PageText, PdfError>,
    },
    CopiedText {
        doc: DocId,
        copy: u64,
        page: usize,
        result: Result<String, PdfError>,
    },
    Found {
        doc: DocId,
        page: usize,
        search: u64,
        /// Characters on the page (0 for a page without text, or one that could not be read).
        chars: usize,
        result: Result<PageFound, PdfError>,
    },
    PrintStarted {
        id: PrintId,
        result: Result<(), PdfError>,
    },
    PrintedPage {
        id: PrintId,
        result: Result<(), PdfError>,
    },
    PrintFinished {
        id: PrintId,
        result: Result<(), PdfError>,
    },
}

/// Whether a file can be read: `Ok(false)` = missing, or its drive / share does not answer
/// (Windows says "not found" for both). `Path::try_exists` in the program, fakes in tests.
pub type OpenCheck = fn(&Path) -> std::io::Result<bool>;

/// The UI side: sends jobs to the worker thread and collects its answers.
pub struct PdfService {
    tx: Sender<Job>,
    rx: Receiver<Response>,
    next_doc: DocId,
    open_check: Option<OpenCheck>,
    /// Documents whose open waits for its check (#58). The check thread sends the `Open` only when
    /// it still finds its id here; `close` of such a document just removes it. Both send under the
    /// lock, so a `Close` never reaches the worker before the `Open` (or `Unreachable`) of its
    /// document.
    checking: Arc<Mutex<HashSet<DocId>>>,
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
        let spawned = thread::Builder::new()
            .name("pdf-worker".into())
            .spawn(move || worker(make, &jobs, &answers, &wake));
        if let Err(e) = spawned {
            // No thread, no engine: the channels are dropped, every send will fail quietly.
            eprintln!("cannot start the PDF worker thread: {e}");
        }
        Self {
            tx,
            rx,
            next_doc: 1,
            open_check: None,
            checking: Arc::default(),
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
        self.send(request, Priority::Normal, cancel.clone());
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
    pub fn print_start(&self, id: PrintId, doc: DocId, settings: PrintSettings) {
        let request = Request::PrintStart { id, doc, settings };
        self.send(request, Priority::Normal, CancelToken::default());
    }

    /// Prints one page of a started job (answer: [`Response::PrintedPage`]).
    pub fn print_page(&self, id: PrintId, page: usize) {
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

    /// The next answer of the worker, waiting for it (the command line `--print`); `None` when
    /// the worker is gone (it panicked or never started).
    pub fn recv(&self) -> Option<Response> {
        self.rx.recv().ok()
    }

    /// The next answer of the worker, if there is one.
    pub fn poll(&self) -> Option<Response> {
        self.rx.try_recv().ok()
    }

    fn send(&self, request: Request, priority: Priority, cancel: CancelToken) {
        // A send fails only when the worker is gone (it panicked or never started).
        let _ = self.tx.send(Job {
            request,
            priority,
            cancel,
        });
    }
}

fn worker<B: PdfBackend>(
    make: impl FnOnce() -> Result<B, PdfError>,
    jobs: &Receiver<Job>,
    answers: &Sender<Response>,
    wake: &impl Fn(),
) {
    let mut backend = match make() {
        Ok(b) => {
            let _ = answers.send(Response::Ready { engine: b.name() });
            Some(b)
        }
        Err(e) => {
            let _ = answers.send(Response::Unavailable(e.clone()));
            None
        }
    };
    wake();

    let mut queue: Vec<Job> = Vec::new();
    // Ends when the UI side (the sender) is dropped.
    while let Ok(first) = jobs.recv() {
        queue.push(first);
        loop {
            // Collect what arrived meanwhile, so a more urgent job can overtake.
            queue.extend(jobs.try_iter());
            queue.retain(|j| !j.cancel.is_cancelled());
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
            if let Request::PrintAbort { id } = job.request {
                // The abort overtakes the queued steps of its job (#56): a start that has not run
                // yet must not open a spooler job (or a driver's Save dialog) after the cancel.
                for dropped in take_print_steps(&mut queue, id) {
                    if let Some(a) = failure(&dropped, PdfError::Cancelled) {
                        let _ = answers.send(a);
                    }
                }
            }
            let answer = run(backend.as_mut(), job.request);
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
            Request::PrintStart { id: i, .. }
                | Request::PrintPage { id: i, .. }
                | Request::PrintEnd { id: i } if i == id
        )
    });
    *queue = rest;
    steps.into_iter().map(|j| j.request).collect()
}

/// The answer that reports `error` for a job (`None` for jobs that have no answer).
fn failure(request: &Request, error: PdfError) -> Option<Response> {
    match request {
        Request::Open { doc, path, .. } | Request::Unreachable { doc, path } => {
            Some(Response::Opened {
                doc: *doc,
                path: path.clone(),
                result: Err(error),
            })
        }
        Request::Render(spec) => Some(Response::Rendered {
            spec: *spec,
            result: Err(error),
        }),
        Request::Thumbnail(spec) => Some(Response::Thumbnail {
            spec: *spec,
            result: Err(error),
        }),
        Request::Outline { doc } => Some(Response::Outline {
            doc: *doc,
            result: Err(error),
        }),
        Request::PageText { doc, page } => Some(Response::PageText {
            doc: *doc,
            page: *page,
            result: Err(error),
        }),
        Request::CopyText {
            doc, page, copy, ..
        } => Some(Response::CopiedText {
            doc: *doc,
            copy: *copy,
            page: *page,
            result: Err(error),
        }),
        Request::Find {
            doc, page, search, ..
        } => Some(Response::Found {
            doc: *doc,
            page: *page,
            search: *search,
            chars: 0,
            result: Err(error),
        }),
        Request::PrintStart { id, .. } => Some(Response::PrintStarted {
            id: *id,
            result: Err(error),
        }),
        Request::PrintPage { id, .. } => Some(Response::PrintedPage {
            id: *id,
            result: Err(error),
        }),
        Request::PrintEnd { id } => Some(Response::PrintFinished {
            id: *id,
            result: Err(error),
        }),
        Request::PrintAbort { .. } | Request::Close { .. } => None,
    }
}

/// Runs one job; a panic inside the engine becomes an error answer instead of killing the worker.
fn run<B: PdfBackend>(backend: Option<&mut B>, request: Request) -> Option<Response> {
    let Some(b) = backend else {
        let e = PdfError::Library("the PDF engine did not start".into());
        return failure(&request, e);
    };
    let result = catch_unwind(AssertUnwindSafe(|| match &request {
        Request::Open {
            doc,
            path,
            password,
        } => Some(Response::Opened {
            doc: *doc,
            path: path.clone(),
            result: b.open(*doc, path, password.as_deref()),
        }),
        // Found by the check: the engine is not asked.
        Request::Unreachable { doc, path } => Some(Response::Opened {
            doc: *doc,
            path: path.clone(),
            result: Err(PdfError::Unreachable),
        }),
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
        Request::PageText { doc, page } => Some(Response::PageText {
            doc: *doc,
            page: *page,
            result: b.page_text(*doc, *page),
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
            result: b.page_text(*doc, *page).map(|t| t.text_between(*from, *to)),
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
        Request::PrintStart { id, doc, settings } => Some(Response::PrintStarted {
            id: *id,
            result: b.print_start(*id, *doc, settings),
        }),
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
        Request::Close { doc } => {
            b.close(*doc);
            None
        }
    }));
    result.unwrap_or_else(|_| {
        failure(
            &request,
            PdfError::Failed("internal error in the PDF engine".into()),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::Tile;
    use crate::pdf::mock::MockBackend;
    use std::sync::Mutex;
    use std::time::Duration;

    fn matcher(query: &str) -> Arc<Matcher> {
        Arc::new(Matcher::new(query, Default::default()).unwrap())
    }

    /// A render job for a whole page of `w` x `h` pixels.
    fn spec(doc: DocId, page: usize, w: u32, h: u32) -> RenderSpec {
        RenderSpec {
            doc,
            page,
            width: w,
            height: h,
            tile: Tile { x: 0, y: 0, w, h },
            dark: Default::default(),
        }
    }

    fn wait_for(svc: &PdfService, mut want: impl FnMut(&Response) -> bool) -> Response {
        for _ in 0..500 {
            while let Some(r) = svc.poll() {
                if want(&r) {
                    return r;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("no matching answer from the worker");
    }

    #[test]
    fn open_and_render_roundtrip() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let mut svc = PdfService::start(
            || Ok(MockBackend::default()),
            move || {
                w.fetch_add(1, Ordering::Relaxed);
            },
        );
        let doc = svc.open("a.pdf".into(), None);
        let Response::Opened { result, .. } =
            wait_for(&svc, |r| matches!(r, Response::Opened { .. }))
        else {
            unreachable!()
        };
        assert_eq!(result.unwrap().pages.len(), 3);
        svc.render(spec(doc, 1, 4, 2), Priority::High);
        let Response::Rendered { result, .. } =
            wait_for(&svc, |r| matches!(r, Response::Rendered { .. }))
        else {
            unreachable!()
        };
        let bmp = result.unwrap();
        assert_eq!((bmp.width, bmp.height, bmp.rgba.len()), (4, 2, 32));
        assert!(wakes.load(Ordering::Relaxed) >= 1);
    }

    /// Waits for the answer to a thumbnail job and to an outline job (they may come in any order).
    fn thumbnail_and_outline_answers(
        svc: &PdfService,
    ) -> (
        Result<crate::pdf::Bitmap, PdfError>,
        Result<Vec<crate::pdf::OutlineItem>, PdfError>,
    ) {
        let (mut thumbnail, mut outline) = (None, None);
        while thumbnail.is_none() || outline.is_none() {
            match wait_for(svc, |r| {
                matches!(r, Response::Thumbnail { .. } | Response::Outline { .. })
            }) {
                Response::Thumbnail { result, .. } => thumbnail = Some(result),
                Response::Outline { result, .. } => outline = Some(result),
                _ => unreachable!(),
            }
        }
        (thumbnail.unwrap(), outline.unwrap())
    }

    /// A thumbnail is answered as a `Thumbnail` (never as a `Rendered` tile) and the outline
    /// comes back from the engine.
    #[test]
    fn thumbnail_and_outline_have_their_own_answers() {
        let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
        let doc = svc.open("a.pdf".into(), None);
        wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        svc.thumbnail(spec(doc, 2, 3, 4));
        svc.outline(doc);
        let (thumbnail, outline) = thumbnail_and_outline_answers(&svc);
        assert_eq!(thumbnail.unwrap().rgba.len(), 48);
        let outline = outline.unwrap();
        assert_eq!(outline.len(), 3);
        assert_eq!(outline[0].children[0].page, Some(1));
        assert_eq!(outline[2].page, None);
        // Nothing was answered as a tile.
        thread::sleep(Duration::from_millis(50));
        while let Some(r) = svc.poll() {
            assert!(!matches!(r, Response::Rendered { .. }));
        }
    }

    /// A page is searched by its own job, the answer carries the id of the search, and the text of
    /// a page can be asked for too.
    #[test]
    fn find_and_page_text_answers() {
        let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
        let doc = svc.open("a.pdf".into(), None);
        wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        svc.find(doc, 1, 7, matcher("HELLO"), Default::default());
        match wait_for(&svc, |r| matches!(r, Response::Found { .. })) {
            Response::Found {
                page,
                search,
                result,
                ..
            } => {
                assert_eq!((page, search), (1, 7));
                let found = result.unwrap().found;
                assert_eq!(found.len(), 1);
                assert_eq!(found[0].hit, crate::pdf::text::Hit { start: 7, len: 5 });
            }
            _ => unreachable!(),
        }
        svc.page_text(doc, 0);
        match wait_for(&svc, |r| matches!(r, Response::PageText { .. })) {
            Response::PageText { result, .. } => assert_eq!(result.unwrap().chars.len(), 11),
            _ => unreachable!(),
        }
        svc.copy_text(doc, 0, 7, 6, usize::MAX);
        match wait_for(&svc, |r| matches!(r, Response::CopiedText { .. })) {
            Response::CopiedText { copy, result, .. } => {
                assert_eq!(copy, 7);
                assert_eq!(result.unwrap().chars().count(), 5);
            }
            _ => unreachable!(),
        }
    }

    fn print_settings(printer: &str) -> PrintSettings {
        PrintSettings {
            printer: printer.into(),
            devmode: Vec::new(),
            scaling: crate::print::Scaling::Fit,
            annotations: true,
            auto_rotate: true,
            job_name: "test".into(),
            output: None,
        }
    }

    /// A print job runs as start, one job per page, end; each step has its own answer, and an
    /// abort has none but reaches the engine.
    #[test]
    fn print_job_runs_page_by_page() {
        let backend = MockBackend::default();
        let prints = backend.prints.clone();
        let mut svc = PdfService::start(move || Ok(backend), || {});
        let doc = svc.open("a.pdf".into(), None);
        wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        svc.print_start(5, doc, print_settings("p"));
        let r = wait_for(&svc, |r| matches!(r, Response::PrintStarted { .. }));
        assert!(matches!(
            r,
            Response::PrintStarted {
                id: 5,
                result: Ok(())
            }
        ));
        for page in [2, 0] {
            svc.print_page(5, page);
            let r = wait_for(&svc, |r| matches!(r, Response::PrintedPage { .. }));
            assert!(matches!(
                r,
                Response::PrintedPage {
                    id: 5,
                    result: Ok(())
                }
            ));
        }
        svc.print_end(5);
        let r = wait_for(&svc, |r| matches!(r, Response::PrintFinished { .. }));
        assert!(matches!(
            r,
            Response::PrintFinished {
                id: 5,
                result: Ok(())
            }
        ));
        svc.print_start(6, doc, print_settings("p"));
        wait_for(&svc, |r| matches!(r, Response::PrintStarted { .. }));
        svc.print_abort(6);
        svc.print_start(7, doc, print_settings("broken"));
        let r = wait_for(&svc, |r| matches!(r, Response::PrintStarted { .. }));
        assert!(matches!(
            r,
            Response::PrintStarted {
                id: 7,
                result: Err(_)
            }
        ));
        let log = prints.lock().unwrap().clone();
        assert_eq!(log, ["start", "page 2", "page 0", "end", "start", "abort"]);
    }

    /// When the worker is gone, `recv` ends with `None` (the `--print` loop must not hang), also
    /// with the file check turned on: nothing but the worker holds the answer channel (#58).
    #[test]
    fn recv_ends_when_the_worker_is_gone() {
        let mut svc = PdfService::start(
            || -> Result<MockBackend, PdfError> { panic!("engine start failed") },
            || {},
        );
        svc.check_before_open(fake_check);
        svc.open("gone.pdf".into(), None);
        let (tx, rx) = channel();
        thread::spawn(move || {
            let mut answers = 0;
            while svc.recv().is_some() {
                answers += 1;
            }
            let _ = tx.send(answers);
        });
        let answers = rx.recv_timeout(Duration::from_secs(2));
        assert_eq!(answers, Ok(0), "recv did not end");
    }

    /// The fake file check of the tests: "gone" files are unreachable, "slow" ones take 300 ms.
    fn fake_check(path: &std::path::Path) -> std::io::Result<bool> {
        let name = path.to_string_lossy();
        if name.contains("slow") {
            thread::sleep(Duration::from_millis(300));
        }
        Ok(!name.contains("gone"))
    }

    /// A file that cannot be reached is answered without the engine (#58).
    #[test]
    fn an_unreachable_file_never_reaches_the_engine() {
        let backend = MockBackend::default();
        let docs = backend.docs.clone();
        let mut svc = PdfService::start(move || Ok(backend), || {});
        svc.check_before_open(fake_check);
        let gone = svc.open("gone.pdf".into(), None);
        let r = wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        assert!(matches!(
            r,
            Response::Opened { doc, result: Err(PdfError::Unreachable), .. } if doc == gone
        ));
        let ok = svc.open("a.pdf".into(), None);
        let r = wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        assert!(matches!(r, Response::Opened { doc, result: Ok(_), .. } if doc == ok));
        assert_eq!(*docs.lock().unwrap(), ["open a.pdf"]);
    }

    /// While a file is being checked the worker serves the other documents (#58).
    #[test]
    fn a_slow_check_does_not_hold_up_other_documents() {
        let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
        svc.check_before_open(fake_check);
        let a = svc.open("a.pdf".into(), None);
        wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        let slow = svc.open("slow.pdf".into(), None);
        svc.render(spec(a, 0, 2, 2), Priority::High);
        let first = wait_for(&svc, |r| {
            matches!(r, Response::Rendered { .. } | Response::Opened { .. })
        });
        assert!(matches!(first, Response::Rendered { .. }), "{first:?}");
        let r = wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        assert!(matches!(r, Response::Opened { doc, result: Ok(_), .. } if doc == slow));
    }

    /// A document closed while its file is checked is never opened, and its close never reaches the
    /// engine before an open (#58: the close of Find in a folder that is stopped).
    #[test]
    fn a_close_during_the_check_cancels_the_open() {
        let backend = MockBackend::default();
        let docs = backend.docs.clone();
        let mut svc = PdfService::start(move || Ok(backend), || {});
        svc.check_before_open(fake_check);
        let slow = svc.open("slow.pdf".into(), None);
        svc.close(slow);
        let a = svc.open("a.pdf".into(), None);
        wait_for(
            &svc,
            |r| matches!(r, Response::Opened { doc, .. } if *doc == a),
        );
        thread::sleep(Duration::from_millis(500));
        assert!(
            !std::iter::from_fn(|| svc.poll())
                .any(|r| matches!(r, Response::Opened { doc, .. } if doc == slow))
        );
        assert_eq!(*docs.lock().unwrap(), ["open a.pdf"]);
    }

    /// An abort that overtakes the still queued start of its job drops the start, which is answered
    /// as cancelled and never reaches the engine (#56); other jobs stay.
    #[test]
    fn an_abort_drops_the_queued_start_of_its_job() {
        let (gate_tx, gate_rx) = channel::<()>();
        let backend = MockBackend {
            gate: Some(Mutex::new(gate_rx)),
            ..Default::default()
        };
        let prints = backend.prints.clone();
        let mut svc = PdfService::start(move || Ok(backend), || {});
        let doc = svc.open("a.pdf".into(), None);
        wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        // The worker is busy with this render while the print requests arrive.
        svc.render(spec(doc, 0, 1, 1), Priority::Low);
        thread::sleep(Duration::from_millis(100));
        svc.print_start(8, doc, print_settings("p"));
        svc.print_start(9, doc, print_settings("p"));
        svc.print_abort(8);
        gate_tx.send(()).unwrap();
        let r = wait_for(&svc, |r| matches!(r, Response::PrintStarted { id: 8, .. }));
        assert!(matches!(
            r,
            Response::PrintStarted {
                id: 8,
                result: Err(PdfError::Cancelled)
            }
        ));
        let r = wait_for(&svc, |r| matches!(r, Response::PrintStarted { id: 9, .. }));
        assert!(matches!(
            r,
            Response::PrintStarted {
                id: 9,
                result: Ok(())
            }
        ));
        // Job 8 never started; the engine only saw the (harmless) abort of an unknown id.
        assert_eq!(*prints.lock().unwrap(), ["abort", "start"]);
    }

    /// Without an engine the new jobs are answered with the error too (the UI never waits for ever).
    #[test]
    fn thumbnail_and_outline_fail_without_an_engine() {
        let svc = PdfService::start(
            || -> Result<MockBackend, PdfError> { Err(PdfError::Library("no dll".into())) },
            || {},
        );
        svc.thumbnail(spec(1, 0, 2, 2));
        svc.outline(1);
        let (thumbnail, outline) = thumbnail_and_outline_answers(&svc);
        assert!(matches!(thumbnail, Err(PdfError::Library(_))));
        assert!(matches!(outline, Err(PdfError::Library(_))));
    }

    #[test]
    fn password_error_is_reported() {
        let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
        svc.open("locked.pdf".into(), None);
        let Response::Opened { result, .. } =
            wait_for(&svc, |r| matches!(r, Response::Opened { .. }))
        else {
            unreachable!()
        };
        assert_eq!(result.unwrap_err(), PdfError::Password);
    }

    #[test]
    fn missing_library_fails_every_job_but_keeps_running() {
        let mut svc = PdfService::start(
            || -> Result<MockBackend, PdfError> { Err(PdfError::Library("no dll".into())) },
            || {},
        );
        assert!(matches!(
            wait_for(&svc, |r| matches!(r, Response::Unavailable(_))),
            Response::Unavailable(PdfError::Library(_))
        ));
        svc.open("a.pdf".into(), None);
        let Response::Opened { result, .. } =
            wait_for(&svc, |r| matches!(r, Response::Opened { .. }))
        else {
            unreachable!()
        };
        assert!(matches!(result, Err(PdfError::Library(_))));
    }

    /// While the worker is busy, an urgent job overtakes older low priority ones and a cancelled
    /// job is never run.
    #[test]
    fn priority_order_and_cancellation() {
        let (gate_tx, gate_rx) = channel::<()>();
        let log = Arc::new(Mutex::new(Vec::new()));
        let backend = MockBackend {
            gate: Some(Mutex::new(gate_rx)),
            log: log.clone(),
            ..Default::default()
        };
        let mut svc = PdfService::start(move || Ok(backend), || {});
        let doc = svc.open("a.pdf".into(), None);
        wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        // The first render blocks in the mock until the gate opens.
        svc.render(spec(doc, 0, 1, 1), Priority::Low);
        thread::sleep(Duration::from_millis(100));
        svc.render(spec(doc, 1, 1, 1), Priority::Low);
        let dropped = svc.render(spec(doc, 2, 1, 1), Priority::Normal);
        svc.render(spec(doc, 3, 1, 1), Priority::High);
        dropped.cancel();
        gate_tx.send(()).unwrap();
        for _ in 0..3 {
            wait_for(&svc, |r| matches!(r, Response::Rendered { .. }));
        }
        thread::sleep(Duration::from_millis(100));
        assert_eq!(*log.lock().unwrap(), vec![0, 3, 1]);
    }

    /// A thumbnail asked for after the pages of a search does not wait for them (#50).
    #[test]
    fn a_search_lets_thumbnails_go_first() {
        let (gate_tx, gate_rx) = channel::<()>();
        let backend = MockBackend {
            gate: Some(Mutex::new(gate_rx)),
            ..Default::default()
        };
        let mut svc = PdfService::start(move || Ok(backend), || {});
        let doc = svc.open("a.pdf".into(), None);
        wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        // The worker is busy with this one while the others arrive.
        svc.render(spec(doc, 0, 1, 1), Priority::High);
        thread::sleep(Duration::from_millis(100));
        for page in 0..2 {
            svc.find(doc, page, 1, matcher("hello"), Default::default());
        }
        svc.thumbnail(spec(doc, 1, 1, 1));
        gate_tx.send(()).unwrap();
        wait_for(&svc, |r| matches!(r, Response::Rendered { .. }));
        let next = wait_for(&svc, |_| true);
        assert!(matches!(next, Response::Thumbnail { .. }), "{next:?}");
        wait_for(&svc, |r| matches!(r, Response::Found { page: 1, .. }));
    }
}
