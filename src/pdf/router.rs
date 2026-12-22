//! Which worker thread gets a job. With the engine in helper processes (#27) every open document has
//! a **lane**: a worker thread with an engine of its own, so a document that takes long, hangs or
//! crashes holds up nobody else. With an engine in this process there is one worker for all
//! documents (PDFium is not thread-safe).

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use super::inmemory::MemoryOp;
use super::protocol::{Job, Request, Response, failure};
use super::remote::Watch;
use super::{DocId, PdfError, PrintId};

/// How long a closed document may go on with a page for the printer.
const CLOSE_GRACE: Duration = Duration::from_secs(10);

/// Sends jobs; cheap to clone into the threads that prepare a job.
#[derive(Clone)]
pub(super) enum Router {
    Single(Sender<Job>),
    Lanes(Arc<Shared>),
}

#[derive(Clone)]
pub(super) struct Lane {
    pub(super) tx: Sender<Job>,
    pub(super) watch: Watch,
}

/// Starts the worker of a lane. It gets a way back to the lanes, to end itself.
type Start = Box<dyn Fn(Weak<Shared>) -> std::io::Result<Lane> + Send + Sync>;

pub(super) struct Shared {
    lanes: Mutex<Lanes>,
    start: Start,
    /// Answers for documents that have no lane.
    answers: Mutex<Sender<Response>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Lanes {
    open: HashMap<DocId, Lane>,
    /// Told to close their document, still doing it.
    closing: HashMap<DocId, Lane>,
    /// Started ahead: the next document need not wait for its process.
    spare: Option<Lane>,
    prints: HashMap<PrintId, DocId>,
}

/// What a request means for the lane of its document.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Opens,
    Closes,
    Uses,
}

impl Router {
    /// Lanes started by `start`; the first one is started at once.
    pub(super) fn lanes(
        start: Start,
        answers: Sender<Response>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            lanes: Mutex::default(),
            start,
            answers: Mutex::new(answers),
            wake,
        });
        let first = (shared.start)(Arc::downgrade(&shared))?;
        shared.lock().spare = Some(first);
        Ok(Self::Lanes(shared))
    }

    /// Hands a job to its worker; `false` when there is none any more.
    pub(super) fn send(&self, job: Job) -> bool {
        match self {
            Self::Single(tx) => tx.send(job).is_ok(),
            Self::Lanes(shared) => shared.send(job),
        }
    }

    /// The pages and the end of a print job do not name their document.
    pub(super) fn print_of(&self, id: PrintId, doc: DocId) {
        if let Self::Lanes(shared) = self {
            shared.lock().prints.insert(id, doc);
        }
    }

    pub(super) fn watch(&self, doc: DocId) -> Option<Watch> {
        match self {
            Self::Single(_) => None,
            Self::Lanes(shared) => shared.lock().open.get(&doc).map(|lane| lane.watch.clone()),
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send(self: &Arc<Self>, job: Job) -> bool {
        // Sent while the lock is held: a lane that ends itself (`closed`) has every job sent to it.
        let mut lanes = self.lock();
        let Some((doc, step)) = lanes.target(&job.request) else {
            drop(lanes);
            self.refuse(&job.request);
            return true;
        };
        let lane = match step {
            Step::Opens => match self.new_lane(&mut lanes) {
                Ok(lane) => {
                    lanes.open.insert(doc, lane.clone());
                    Some(lane)
                }
                Err(e) => {
                    crate::diag::error("engine", format!("no thread for a document: {e}"));
                    None
                }
            },
            Step::Closes => match lanes.open.remove(&doc) {
                Some(lane) => {
                    lanes.closing.insert(doc, lane.clone());
                    Some(lane)
                }
                None => lanes.closing.get(&doc).cloned(),
            },
            Step::Uses => lanes.open.get(&doc).cloned(),
        };
        let Some(lane) = lane else {
            drop(lanes);
            self.refuse(&job.request);
            return true;
        };
        match lane.tx.send(job) {
            Ok(()) => {
                if step == Step::Closes {
                    lane.watch.close();
                }
                true
            }
            Err(lost) => {
                drop(lanes);
                self.refuse(&lost.0.request);
                false
            }
        }
    }

    /// The lane of a document that is being opened, and the next one in reserve.
    fn new_lane(self: &Arc<Self>, lanes: &mut Lanes) -> std::io::Result<Lane> {
        let start = || (self.start)(Arc::downgrade(self));
        let lane = match lanes.spare.take() {
            Some(lane) => lane,
            None => start()?,
        };
        lanes.spare = start().ok();
        Ok(lane)
    }

    /// Answers a job of a document that is not open. A document that was closed has let go of its
    /// file, which is what `Release` asks.
    fn refuse(&self, request: &Request) {
        if let Some(answer) = failure(request, PdfError::NoSuchTarget) {
            let answers = self.answers.lock().unwrap_or_else(|e| e.into_inner());
            let _ = answers.send(answer);
            drop(answers);
            (self.wake)();
        }
    }

    /// The worker of `doc` has closed it (or could not open it): it gets no more jobs, and ends
    /// after those it has.
    pub(super) fn closed(&self, doc: DocId) {
        let mut lanes = self.lock();
        lanes.closing.remove(&doc);
        lanes.open.remove(&doc);
        lanes.prints.retain(|_, d| *d != doc);
    }

    /// Ends every call that takes longer than `limit` (the command line, where nobody can be
    /// asked).
    pub(super) fn stop_slow(&self, limit: Duration) {
        for lane in self.lock().open.values() {
            lane.watch.stop(limit);
        }
    }

    /// Ends what a closed document is still busy with: a page on its way to the printer gets some
    /// time, see [`Watch::close`].
    pub(super) fn stop_closing(&self) {
        for lane in self.lock().closing.values() {
            lane.watch.stop(CLOSE_GRACE);
        }
    }

    /// Wakes the UI while a call takes longer than `slow`, so that it can ask the user.
    pub(super) fn report_slow(&self, slow: Duration) {
        let is_slow = |lane: &Lane| lane.watch.waiting().is_some_and(|t| t >= slow);
        if self.lock().open.values().any(is_slow) {
            (self.wake)();
        }
    }
}

impl Lanes {
    /// The document of a request; `None` for a print job nobody knows.
    fn target(&mut self, request: &Request) -> Option<(DocId, Step)> {
        let uses = |doc: &DocId| Some((*doc, Step::Uses));
        match request {
            Request::Open { doc, .. } | Request::Unreachable { doc, .. } => {
                Some((*doc, Step::Opens))
            }
            Request::Close { doc } | Request::Release { doc } => Some((*doc, Step::Closes)),
            Request::Memory(job) => match &job.op {
                MemoryOp::Open { doc, .. } => Some((*doc, Step::Opens)),
                MemoryOp::Close { doc } => Some((*doc, Step::Closes)),
                MemoryOp::Text { doc, .. } | MemoryOp::Snapshot { doc } => uses(doc),
                MemoryOp::Render(spec) => uses(&spec.doc),
            },
            Request::Render(spec) | Request::Thumbnail(spec) => uses(&spec.doc),
            Request::Outline { doc }
            | Request::PageText { doc, .. }
            | Request::StyledText { doc, .. }
            | Request::PagePictures { doc, .. }
            | Request::PageRules { doc, .. }
            | Request::PageSnapPoints { doc, .. }
            | Request::PageLinks { doc, .. }
            | Request::PageStyles { doc, .. }
            | Request::PageUrls { doc, .. }
            | Request::AnnotCount { doc, .. }
            | Request::CopyText { doc, .. }
            | Request::Find { doc, .. }
            | Request::PrintOpened { doc, .. }
            | Request::EditLoaded { doc, .. }
            | Request::Listed { doc, .. }
            | Request::Edit { doc, .. }
            | Request::Snapshot { doc }
            | Request::Unlock { doc, .. }
            | Request::Moved { doc, .. }
            | Request::Properties { doc }
            | Request::Relocate { doc, .. } => uses(doc),
            // The end stays known: an abort may still overtake it.
            Request::PrintPage { id, .. } | Request::PrintEnd { id } => {
                self.prints.get(id).and_then(uses)
            }
            Request::PrintAbort { id } => self.prints.remove(id).as_ref().and_then(uses),
        }
    }
}

/// What a worker tells about the end of its work.
pub(super) trait End {
    fn announces(&self) -> bool;
    fn closed(&self, doc: DocId);
}

/// The only worker: it ends with the service.
pub(super) struct Alone;

impl End for Alone {
    fn announces(&self) -> bool {
        true
    }

    fn closed(&self, _doc: DocId) {}
}

/// The worker of one document: it ends when that is closed.
pub(super) struct LaneEnd {
    pub(super) lanes: Weak<Shared>,
    pub(super) announce: bool,
}

impl End for LaneEnd {
    fn announces(&self) -> bool {
        self.announce
    }

    fn closed(&self, doc: DocId) {
        if let Some(lanes) = self.lanes.upgrade() {
            lanes.closed(doc);
        }
    }
}

/// The document a job closes.
pub(super) fn closing(request: &Request) -> Option<DocId> {
    match request {
        Request::Close { doc } | Request::Release { doc } => Some(*doc),
        Request::Memory(job) => match job.op {
            MemoryOp::Close { doc } => Some(doc),
            _ => None,
        },
        _ => None,
    }
}

/// The document a job of the UI opens. (One in memory is closed by its `InMemory` in any case.)
pub(super) fn opening(request: &Request) -> Option<DocId> {
    match request {
        Request::Open { doc, .. } | Request::Unreachable { doc, .. } => Some(*doc),
        _ => None,
    }
}
