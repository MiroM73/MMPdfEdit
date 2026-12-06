//! The worker thread that owns the PDF engine, and the handle the UI uses to talk to it.
//!
//! The UI sends [`Request`]s (never blocking) and polls [`Response`]s once per frame. The worker
//! collects everything that is queued, runs the most urgent job first and drops render jobs whose
//! [`CancelToken`] was cancelled meanwhile (the user scrolled on), so a fast scroll never builds
//! up a queue of pages nobody looks at any more.

#![allow(dead_code)] // the document view (#3) is the first user of render / close / priorities

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use super::{Bitmap, DocId, DocInfo, PdfBackend, PdfError};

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
    /// Background work (thumbnails, search).
    Low,
}

#[derive(Debug)]
pub enum Request {
    Open {
        doc: DocId,
        path: PathBuf,
        password: Option<String>,
    },
    Render {
        doc: DocId,
        page: usize,
        width: u32,
        height: u32,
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
        doc: DocId,
        page: usize,
        width: u32,
        height: u32,
        result: Result<Bitmap, PdfError>,
    },
}

/// The UI side: sends jobs to the worker thread and collects its answers.
pub struct PdfService {
    tx: Sender<Job>,
    rx: Receiver<Response>,
    next_doc: DocId,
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
        }
    }

    /// Opens a document; the answer ([`Response::Opened`]) carries the returned id.
    pub fn open(&mut self, path: PathBuf, password: Option<String>) -> DocId {
        let doc = self.next_doc;
        self.next_doc += 1;
        self.send(
            Request::Open {
                doc,
                path,
                password,
            },
            Priority::High,
            CancelToken::default(),
        );
        doc
    }

    /// Asks for a page bitmap. Cancel the returned token when the page is not needed any more.
    pub fn render(
        &self,
        doc: DocId,
        page: usize,
        width: u32,
        height: u32,
        priority: Priority,
    ) -> CancelToken {
        let cancel = CancelToken::default();
        self.send(
            Request::Render {
                doc,
                page,
                width,
                height,
            },
            priority,
            cancel.clone(),
        );
        cancel
    }

    pub fn close(&self, doc: DocId) {
        self.send(
            Request::Close { doc },
            Priority::High,
            CancelToken::default(),
        );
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

/// The answer that reports `error` for a job (`None` for jobs that have no answer).
fn failure(request: &Request, error: PdfError) -> Option<Response> {
    match request {
        Request::Open { doc, path, .. } => Some(Response::Opened {
            doc: *doc,
            path: path.clone(),
            result: Err(error),
        }),
        Request::Render {
            doc,
            page,
            width,
            height,
        } => Some(Response::Rendered {
            doc: *doc,
            page: *page,
            width: *width,
            height: *height,
            result: Err(error),
        }),
        Request::Close { .. } => None,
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
        Request::Render {
            doc,
            page,
            width,
            height,
        } => Some(Response::Rendered {
            doc: *doc,
            page: *page,
            width: *width,
            height: *height,
            result: b.render(*doc, *page, *width, *height),
        }),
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
    use crate::pdf::mock::MockBackend;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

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
        svc.render(doc, 1, 4, 2, Priority::High);
        let Response::Rendered { result, .. } =
            wait_for(&svc, |r| matches!(r, Response::Rendered { .. }))
        else {
            unreachable!()
        };
        let bmp = result.unwrap();
        assert_eq!((bmp.width, bmp.height, bmp.rgba.len()), (4, 2, 32));
        assert!(wakes.load(Ordering::Relaxed) >= 1);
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
        };
        let mut svc = PdfService::start(move || Ok(backend), || {});
        let doc = svc.open("a.pdf".into(), None);
        wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
        // The first render blocks in the mock until the gate opens.
        svc.render(doc, 0, 1, 1, Priority::Low);
        thread::sleep(Duration::from_millis(100));
        svc.render(doc, 1, 1, 1, Priority::Low);
        let dropped = svc.render(doc, 2, 1, 1, Priority::Normal);
        svc.render(doc, 3, 1, 1, Priority::High);
        dropped.cancel();
        gate_tx.send(()).unwrap();
        for _ in 0..3 {
            wait_for(&svc, |r| matches!(r, Response::Rendered { .. }));
        }
        thread::sleep(Duration::from_millis(100));
        assert_eq!(*log.lock().unwrap(), vec![0, 3, 1]);
    }
}
