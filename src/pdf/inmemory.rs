//! Files in memory on the PDF worker (#108). A thread of the program that has made a file asks the
//! engine about it – its text, a picture of a page – and waits for the answer; the UI and its tabs
//! know nothing of such a document. The worker does what the view needs first.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use super::edit::{Secret, Snapshot};
use super::protocol::{CancelToken, Job, Priority, Request};
use super::router::Router;
use super::text::PageText;
use super::{Bitmap, DocId, PdfBackend, PdfError, RenderSpec};

/// A job of a thread of the program that waits for the engine itself (#108): the answer goes back
/// to the thread and not to the UI.
pub enum MemoryOp {
    /// Opens a file that is in memory under an id of its own.
    Open {
        doc: DocId,
        bytes: Arc<Vec<u8>>,
        password: Option<Secret>,
    },
    /// The text of a page of any open document.
    Text {
        doc: DocId,
        page: usize,
    },
    Render(RenderSpec),
    /// The bytes of a document of the UI with its changes.
    Snapshot {
        doc: DocId,
    },
    Close {
        doc: DocId,
    },
}

pub enum MemoryAnswer {
    /// The number of pages.
    Opened(usize),
    Text(PageText),
    Picture(Bitmap),
    Snapshot(Box<Snapshot>),
    Closed,
}

pub struct MemoryJob {
    pub(super) op: MemoryOp,
    pub(super) answer: Sender<Result<MemoryAnswer, PdfError>>,
}

impl std::fmt::Debug for MemoryJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.op {
            MemoryOp::Open { .. } => "MemoryJob(open)",
            MemoryOp::Text { .. } => "MemoryJob(text)",
            MemoryOp::Render(_) => "MemoryJob(render)",
            MemoryOp::Snapshot { .. } => "MemoryJob(snapshot)",
            MemoryOp::Close { .. } => "MemoryJob(close)",
        })
    }
}

/// The engine as a thread of the program sees it: every call waits for the worker, which does what
/// the view needs first. Never for the UI thread.
#[derive(Clone)]
pub struct Engine {
    tx: Router,
}

/// The ids of the documents in memory; those of the UI count from 1.
static NEXT_IN_MEMORY: AtomicU64 = AtomicU64::new(1 << 48);

impl Engine {
    pub(super) fn new(tx: Router) -> Self {
        Self { tx }
    }

    fn ask(
        &self,
        op: MemoryOp,
        priority: Priority,
        cancel: &CancelToken,
    ) -> Result<MemoryAnswer, PdfError> {
        let (answer, answers) = channel();
        let job = Job {
            request: Request::Memory(MemoryJob { op, answer }),
            priority,
            cancel: cancel.clone(),
            layout: 0,
        };
        let gone = || PdfError::Failed("internal error in the PDF engine".into());
        if !self.tx.send(job) {
            return Err(gone());
        }
        // A cancelled job is dropped by the worker, and with it the sender of the answer.
        // The engine may hang on a running one: it is not waited for either, and closing the document
        // (`InMemory` is dropped by the caller) ends its process (#27).
        loop {
            match answers.recv_timeout(Duration::from_millis(100)) {
                Ok(answer) => return answer,
                Err(_) if cancel.is_cancelled() => return Err(PdfError::Cancelled),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(gone()),
            }
        }
    }

    /// Opens a file that is in memory.
    pub fn open(
        &self,
        bytes: Arc<Vec<u8>>,
        password: Option<&str>,
        cancel: &CancelToken,
    ) -> Result<InMemory, PdfError> {
        let doc = NEXT_IN_MEMORY.fetch_add(1, Ordering::Relaxed);
        let password = password.map(|p| Secret(p.to_owned()));
        let op = MemoryOp::Open {
            doc,
            bytes,
            password,
        };
        // Made first: a document whose answer is not waited for is closed too.
        let mut file = InMemory {
            engine: self.clone(),
            doc,
            pages: 0,
        };
        match self.ask(op, Priority::Low, cancel)? {
            MemoryAnswer::Opened(pages) => {
                file.pages = pages;
                Ok(file)
            }
            _ => Err(PdfError::NoSuchTarget),
        }
    }

    /// The text of a page of a document of the UI (as it is shown now).
    pub fn text(
        &self,
        doc: DocId,
        page: usize,
        cancel: &CancelToken,
    ) -> Result<PageText, PdfError> {
        match self.ask(MemoryOp::Text { doc, page }, Priority::Background, cancel)? {
            MemoryAnswer::Text(text) => Ok(text),
            _ => Err(PdfError::NoSuchTarget),
        }
    }

    /// A picture of the whole page of a document of the UI as it is shown now (all its changes),
    /// `width` x `height` pixels, upright, no dark mode (#201: the visual comparison).
    pub fn render(
        &self,
        doc: DocId,
        page: usize,
        size: (u32, u32),
        cancel: &CancelToken,
    ) -> Result<Bitmap, PdfError> {
        let tile = super::Tile {
            x: 0,
            y: 0,
            w: size.0,
            h: size.1,
        };
        self.render_tile(doc, page, size, tile, Priority::Background, cancel)
    }

    fn render_tile(
        &self,
        doc: DocId,
        page: usize,
        (width, height): (u32, u32),
        tile: super::Tile,
        priority: Priority,
        cancel: &CancelToken,
    ) -> Result<Bitmap, PdfError> {
        let spec = RenderSpec {
            doc,
            page,
            width,
            height,
            tile,
            dark: super::dark::Dark::Off,
            revision: 0,
            turn: crate::pageview::Turn::R0,
        };
        match self.ask(MemoryOp::Render(spec), priority, cancel)? {
            MemoryAnswer::Picture(bitmap) => Ok(bitmap),
            _ => Err(PdfError::NoSuchTarget),
        }
    }

    /// The bytes of a document of the UI, with every change that was sent before.
    pub fn snapshot(&self, doc: DocId, cancel: &CancelToken) -> Result<Snapshot, PdfError> {
        match self.ask(MemoryOp::Snapshot { doc }, Priority::High, cancel)? {
            MemoryAnswer::Snapshot(snapshot) => Ok(*snapshot),
            _ => Err(PdfError::NoSuchTarget),
        }
    }
}

/// A file in memory that the engine has open; dropping it closes it.
pub struct InMemory {
    engine: Engine,
    doc: DocId,
    pub pages: usize,
}

impl InMemory {
    /// A file the engine was never asked to open.
    #[cfg(test)]
    pub fn pretend(engine: Engine, doc: DocId, pages: usize) -> Self {
        Self { engine, doc, pages }
    }

    /// The id the engine knows the file by (for a print job, #136).
    pub fn id(&self) -> DocId {
        self.doc
    }

    pub fn text(&self, page: usize, cancel: &CancelToken) -> Result<PageText, PdfError> {
        self.engine.text(self.doc, page, cancel)
    }

    /// A strip (`tile`) of a page of `width` x `height` pixels.
    pub fn render(
        &self,
        page: usize,
        size: (u32, u32),
        tile: super::Tile,
        cancel: &CancelToken,
    ) -> Result<Bitmap, PdfError> {
        self.engine
            .render_tile(self.doc, page, size, tile, Priority::Low, cancel)
    }
}

impl Drop for InMemory {
    fn drop(&mut self) {
        let (answer, _) = channel();
        let op = MemoryOp::Close { doc: self.doc };
        let _ = self.engine.tx.send(Job {
            request: Request::Memory(MemoryJob { op, answer }),
            priority: Priority::High,
            cancel: CancelToken::default(),
            layout: 0,
        });
    }
}

/// Does a job on the worker.
pub(super) fn run<B: PdfBackend>(b: &mut B, op: &MemoryOp) -> Result<MemoryAnswer, PdfError> {
    match op {
        MemoryOp::Open {
            doc,
            bytes,
            password,
        } => {
            let password = password.as_ref().map(|p| p.0.as_str());
            b.open_memory(*doc, bytes, password)
                .map(MemoryAnswer::Opened)
        }
        MemoryOp::Text { doc, page } => b.page_text(*doc, *page).map(MemoryAnswer::Text),
        MemoryOp::Render(spec) => b.render(spec).map(MemoryAnswer::Picture),
        MemoryOp::Snapshot { doc } => b
            .snapshot(*doc)
            .map(|s| MemoryAnswer::Snapshot(Box::new(s)))
            .map_err(|e| PdfError::Failed(e.to_string())),
        MemoryOp::Close { doc } => {
            b.close(*doc);
            Ok(MemoryAnswer::Closed)
        }
    }
}
