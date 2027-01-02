//! What the UI and the PDF worker say to each other: the jobs, their answers, and the answer
//! that reports a job as failed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::edit::{EditError, EditInfo, EditOp, Edited, Listing, Loaded, Secret, Snapshot, Stamp};
use super::inmemory::MemoryJob;
use super::links::{FoundUrl, PageLink};
use super::styles::PageStyles;
use super::text::{Copied, Matcher, PageFound, PageText};
use super::{
    Bitmap, DocId, DocInfo, DocProperties, OutlineItem, PdfError, PrintId, PrintOpened, RenderSpec,
    Rights, UnlockError,
};
use crate::print::{PrintSettings, devmode::Sides};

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
    /// A job of a thread that waits for the engine itself, see `inmemory.rs`.
    Memory(MemoryJob),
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
    /// The characters of a page with their look (bold, italic, family, colour; #194), for the
    /// export to Word: reading the fonts costs more than the text, so the viewer does not ask
    /// for it. Answered with [`Response::StyledText`], which only the export takes.
    StyledText {
        doc: DocId,
        page: usize,
    },
    /// The pictures of a page worth exporting to Word, each drawn alone (#193). Answered with
    /// [`Response::PagePictures`].
    PagePictures {
        doc: DocId,
        page: usize,
    },
    /// The straight rules of a page (#195), for the tables of the export to Word. Answered with
    /// [`Response::PageRules`].
    PageRules {
        doc: DocId,
        page: usize,
    },
    /// The points of a page the measuring tools snap to (#200). Answered with
    /// [`Response::PageSnapPoints`].
    PageSnapPoints {
        doc: DocId,
        page: usize,
    },
    /// The links of a page and where they lead (#93).
    PageLinks {
        doc: DocId,
        page: usize,
    },
    /// The styled lines of a page, for generating bookmarks (#85).
    PageStyles {
        doc: DocId,
        page: usize,
    },
    /// The web addresses in the text of a page (#96).
    PageUrls {
        doc: DocId,
        page: usize,
    },
    /// Whether a page has comments on it (annotations that are not links, popups or form fields):
    /// a click of the Hand tool reads the whole file for the list of comments only when it has
    /// (#70).
    AnnotCount {
        doc: DocId,
        page: usize,
    },
    /// The text of the characters `from..=to` of a page and the rectangles of its lines, for copying
    /// or marking a selection that spans more pages than the UI keeps; one job per page, `copy` is
    /// the id of the copy.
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
    /// The printer of a print job was opened on a thread of its own (`PdfBackend::open_print`;
    /// `PdfService::print_start` starts it): the worker takes it over (`PdfBackend::print_start`)
    /// and answers [`Response::PrintStarted`]. The UI then sends one [`Request::PrintPage`] at a
    /// time, so a long job never blocks the view and can be cancelled between pages.
    PrintOpened {
        id: PrintId,
        doc: DocId,
        settings: PrintSettings,
        result: Result<PrintOpened, PdfError>,
    },
    PrintPage {
        id: PrintId,
        /// `None` = a blank side.
        page: Option<usize>,
    },
    PrintEnd {
        id: PrintId,
    },
    /// Cancels a job; has no answer.
    PrintAbort {
        id: PrintId,
    },
    /// A document was read for editing (by the thread of `PdfService::prepare_edit`, #12).
    EditLoaded {
        doc: DocId,
        result: Result<Loaded, EditError>,
    },
    /// The comments of a document were read (by the thread of `PdfService::list_annotations`,
    /// #13); the worker checks that they belong to the file it shows.
    Listed {
        doc: DocId,
        result: Result<Listing, EditError>,
    },
    /// One change of an annotation. Edits are never cancelled and run in the order they were sent.
    Edit {
        doc: DocId,
        op: Box<EditOp>,
    },
    /// The bytes of a document with its changes, to be written to a file.
    Snapshot {
        doc: DocId,
    },
    /// Opens the document again with its owner password, in place (#172). The password is a
    /// [`Secret`]: it never shows in a `Debug` output.
    Unlock {
        doc: DocId,
        password: Secret,
    },
    /// The document is in another file now (see `PdfBackend::moved`).
    Moved {
        doc: DocId,
        path: PathBuf,
        stamp: Stamp,
    },
    /// The properties of the document (answer: [`Response::Properties`]).
    Properties {
        doc: DocId,
    },
    /// Move the file of the document to `to` (answer: [`Response::Relocated`]).
    Relocate {
        doc: DocId,
        to: PathBuf,
    },
    /// Like `Close`, but answered ([`Response::Released`]): the file of the document is let go of
    /// by then (Move to Trash, #92).
    Release {
        doc: DocId,
    },
    Close {
        doc: DocId,
    },
}

#[derive(Debug)]
pub(super) struct Job {
    pub(super) request: Request,
    pub(super) priority: Priority,
    pub(super) cancel: CancelToken,
    /// The page layout of the document the UI had when it sent a request that names pages (0 for
    /// the others). See [`Layouts`].
    pub(super) layout: u32,
}

/// The page layout of every document, counted up by each page operation (#16). A job that names
/// pages and was sent before the pages changed would name other pages when it runs after the
/// change: the worker drops it (it never answers), and the UI forgets what it waited for when the
/// pages change.
#[derive(Clone, Debug, Default)]
pub(super) struct Layouts(Arc<Mutex<HashMap<DocId, u32>>>);

impl Layouts {
    pub(super) fn of(&self, doc: DocId) -> u32 {
        self.0
            .lock()
            .map_or(0, |map| map.get(&doc).copied().unwrap_or(0))
    }

    /// The pages of `doc` are about to change.
    pub(super) fn bump(&self, doc: DocId) {
        if let Ok(mut map) = self.0.lock() {
            *map.entry(doc).or_insert(0) += 1;
        }
    }
}

impl Request {
    /// The document of a request whose pages are numbered as the UI sees them: `Some` for jobs
    /// that name pages (they go stale when the pages change).
    pub(super) fn page_bound(&self) -> Option<DocId> {
        match self {
            Self::Render(spec) | Self::Thumbnail(spec) => Some(spec.doc),
            Self::Outline { doc }
            | Self::PageText { doc, .. }
            | Self::StyledText { doc, .. }
            | Self::PagePictures { doc, .. }
            | Self::PageRules { doc, .. }
            | Self::PageSnapPoints { doc, .. }
            | Self::PageLinks { doc, .. }
            | Self::PageStyles { doc, .. }
            | Self::PageUrls { doc, .. }
            | Self::AnnotCount { doc, .. }
            | Self::CopyText { doc, .. }
            | Self::Find { doc, .. } => Some(*doc),
            _ => None,
        }
    }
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
    Properties {
        doc: DocId,
        result: Result<DocProperties, PdfError>,
    },
    /// The document is closed and its file is not held by the engine any more.
    Released { doc: DocId },
    /// The file was moved to `to`; `Ok` holds its stamp.
    Relocated {
        doc: DocId,
        to: PathBuf,
        result: Result<Stamp, PdfError>,
    },
    PageText {
        doc: DocId,
        page: usize,
        result: Result<PageText, PdfError>,
    },
    /// The answer to [`Request::StyledText`].
    StyledText {
        doc: DocId,
        page: usize,
        result: Result<PageText, PdfError>,
    },
    /// The answer to [`Request::PagePictures`].
    PagePictures {
        doc: DocId,
        page: usize,
        result: Result<Vec<super::PagePicture>, PdfError>,
    },
    /// The answer to [`Request::PageRules`]: thin rectangles in the space of the page text.
    PageRules {
        doc: DocId,
        page: usize,
        result: Result<Vec<super::text::TextRect>, PdfError>,
    },
    /// The answer to [`Request::PageSnapPoints`]: points in the space of the page as shown.
    PageSnapPoints {
        doc: DocId,
        page: usize,
        result: Result<Vec<(f32, f32)>, PdfError>,
    },
    PageLinks {
        doc: DocId,
        page: usize,
        result: Result<Vec<PageLink>, PdfError>,
    },
    PageStyles {
        doc: DocId,
        page: usize,
        result: Result<PageStyles, PdfError>,
    },
    PageUrls {
        doc: DocId,
        page: usize,
        result: Result<Vec<FoundUrl>, PdfError>,
    },
    AnnotCount {
        doc: DocId,
        page: usize,
        /// How many comments the page has.
        result: Result<usize, PdfError>,
    },
    CopiedText {
        doc: DocId,
        copy: u64,
        page: usize,
        result: Result<Copied, PdfError>,
    },
    Found {
        doc: DocId,
        page: usize,
        search: u64,
        /// Characters on the page (0 for a page without text, or one that could not be read).
        chars: usize,
        result: Result<PageFound, PdfError>,
    },
    /// The sides of the sheets the printer uses: the order of more copies depends on them.
    PrintStarted {
        id: PrintId,
        result: Result<Sides, PdfError>,
    },
    PrintedPage {
        id: PrintId,
        result: Result<(), PdfError>,
    },
    PrintFinished {
        id: PrintId,
        result: Result<(), PdfError>,
    },
    EditReady {
        doc: DocId,
        result: Result<EditInfo, EditError>,
    },
    Edited {
        doc: DocId,
        result: Result<Edited, EditError>,
    },
    Snapshot {
        doc: DocId,
        result: Result<Snapshot, EditError>,
    },
    /// The answer to [`Request::Unlock`].
    Unlocked {
        doc: DocId,
        result: Result<Rights, UnlockError>,
    },
    /// The comments of a document without an edit session; with one, the session's.
    Annotations {
        doc: DocId,
        result: Result<Listing, EditError>,
    },
}

/// The answer that reports `error` for a job (`None` for jobs that have no answer).
pub(super) fn failure(request: &Request, error: PdfError) -> Option<Response> {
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
        Request::Properties { doc } => Some(Response::Properties {
            doc: *doc,
            result: Err(error),
        }),
        Request::Relocate { doc, to } => Some(Response::Relocated {
            doc: *doc,
            to: to.clone(),
            result: Err(error),
        }),
        Request::PageText { doc, page } => Some(Response::PageText {
            doc: *doc,
            page: *page,
            result: Err(error),
        }),
        Request::StyledText { doc, page } => Some(Response::StyledText {
            doc: *doc,
            page: *page,
            result: Err(error),
        }),
        Request::PagePictures { doc, page } => Some(Response::PagePictures {
            doc: *doc,
            page: *page,
            result: Err(error),
        }),
        Request::PageRules { doc, page } => Some(Response::PageRules {
            doc: *doc,
            page: *page,
            result: Err(error),
        }),
        Request::PageSnapPoints { doc, page } => Some(Response::PageSnapPoints {
            doc: *doc,
            page: *page,
            result: Err(error),
        }),
        Request::PageLinks { doc, page } => Some(Response::PageLinks {
            doc: *doc,
            page: *page,
            result: Err(error),
        }),
        Request::PageStyles { doc, page } => Some(Response::PageStyles {
            doc: *doc,
            page: *page,
            result: Err(error),
        }),
        Request::PageUrls { doc, page } => Some(Response::PageUrls {
            doc: *doc,
            page: *page,
            result: Err(error),
        }),
        Request::AnnotCount { doc, page } => Some(Response::AnnotCount {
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
        Request::PrintOpened { id, .. } => Some(Response::PrintStarted {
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
        Request::EditLoaded { doc, .. } => Some(Response::EditReady {
            doc: *doc,
            result: Err(EditError::Engine(error.to_string())),
        }),
        Request::Listed { doc, .. } => Some(Response::Annotations {
            doc: *doc,
            result: Err(EditError::Engine(error.to_string())),
        }),
        Request::Edit { doc, .. } => Some(Response::Edited {
            doc: *doc,
            result: Err(EditError::Engine(error.to_string())),
        }),
        Request::Snapshot { doc } => Some(Response::Snapshot {
            doc: *doc,
            result: Err(EditError::Engine(error.to_string())),
        }),
        Request::Unlock { doc, .. } => Some(Response::Unlocked {
            doc: *doc,
            result: Err(UnlockError::Other(error)),
        }),
        Request::Release { doc } => Some(Response::Released { doc: *doc }),
        Request::Memory(job) => {
            let _ = job.answer.send(Err(error));
            None
        }
        Request::PrintAbort { .. } | Request::Moved { .. } | Request::Close { .. } => None,
    }
}
