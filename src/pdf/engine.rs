//! The raw engine under [`Backend`](super::backend::Backend) (#27): what only PDFium can do. It knows
//! documents as they are shown and nothing of edit sessions, passwords to remember or files to save.
//!
//! Two engines exist: [`LocalEngine`](super::pdfium::LocalEngine) calls PDFium in this process,
//! [`RemoteEngine`](super::remote::RemoteEngine) asks a helper process that runs a `LocalEngine`.
//! Everything that crosses this trait is plain data, so it can cross the process boundary.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::edit::{Base, Stamp};
use super::links::PageLink;
use super::styles::PageStyles;
use super::text::{PageText, TextRect};
use super::{
    Bitmap, DocId, DocInfo, DocProperties, OutlineItem, PagePicture, PdfError, PrintId,
    PrintOpened, RenderSpec, Rights,
};
use crate::print::{PrintSettings, devmode::Sides, layout::Side};

/// Where the bytes of a document come from; enough to open it again.
#[derive(Clone)]
pub enum Origin {
    /// A file on disk, and the stamp it had when it was opened.
    File { path: PathBuf, stamp: Stamp },
    /// Two parts read as one file: what an edit session was read from and its update (#12), or a
    /// file in memory (#108) with an empty update.
    Parts { base: Arc<Base>, tail: Arc<Vec<u8>> },
}

impl Origin {
    /// The same document is in another file now; one made of parts is not read from it.
    pub fn move_file(&mut self, to: &Path, now: Stamp) {
        if let Self::File { path, stamp } = self {
            *path = to.to_path_buf();
            *stamp = now;
        }
    }
}

/// What is known of a document that was loaded.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    pub pages: usize,
    pub rights: Rights,
}

/// What is compared between the engine and an edit session.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageFacts {
    pub width: f32,
    pub height: f32,
    /// How many annotations of any kind the page has.
    pub annots: usize,
}

/// Which of the two documents of an id is meant: a change is loaded next to the document on screen,
/// looked at, and only then shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Which {
    Shown,
    Loaded,
}

/// The blocking interface of an engine; it lives on one thread.
pub trait RawEngine {
    fn name(&self) -> String;

    /// Opens a file and shows it under `doc`.
    fn open(
        &mut self,
        doc: DocId,
        path: &Path,
        password: Option<&str>,
    ) -> Result<DocInfo, PdfError>;

    /// Loads a document next to the one shown under `doc` (if any), which stays until
    /// [`show`](Self::show); a failure leaves it as it was.
    fn load(
        &mut self,
        doc: DocId,
        origin: &Origin,
        password: Option<&str>,
    ) -> Result<Facts, PdfError>;

    /// Shows what was loaded last under `doc`.
    fn show(&mut self, doc: DocId) -> Result<(), PdfError>;

    /// Forgets what was loaded under `doc` and is not shown.
    fn discard(&mut self, doc: DocId);

    /// Lets go of the file of a document that will be loaded again (it is being moved).
    fn unload(&mut self, doc: DocId);

    /// Opens the shown document again from where it came from, which frees its caches.
    fn reopen(&mut self, doc: DocId);

    /// The pages of `doc` are others now: what is remembered by page number is forgotten.
    fn pages_changed(&mut self, _doc: DocId) {}

    /// What is on the page is other now.
    fn page_changed(&mut self, _doc: DocId, _page: usize) {}

    /// The file of a document is another one now, with the same pages; it is not loaded again.
    fn file_moved(&mut self, doc: DocId, path: &Path, stamp: Stamp);

    fn page_facts(&mut self, doc: DocId, page: usize, of: Which) -> Result<PageFacts, PdfError>;
    fn labels(&mut self, doc: DocId) -> Result<Vec<String>, PdfError>;
    fn render(&mut self, spec: &RenderSpec) -> Result<Bitmap, PdfError>;
    fn outline(&mut self, doc: DocId) -> Result<Vec<OutlineItem>, PdfError>;
    fn page_text(&mut self, doc: DocId, page: usize, styled: bool) -> Result<PageText, PdfError>;
    fn page_pictures(&mut self, doc: DocId, page: usize) -> Result<Vec<PagePicture>, PdfError>;
    fn page_rules(&mut self, doc: DocId, page: usize) -> Result<Vec<TextRect>, PdfError>;
    fn page_snap_points(&mut self, doc: DocId, page: usize) -> Result<Vec<(f32, f32)>, PdfError>;
    fn page_styles(&mut self, doc: DocId, page: usize) -> Result<PageStyles, PdfError>;
    fn page_links(&mut self, doc: DocId, page: usize) -> Result<Vec<PageLink>, PdfError>;
    fn annotation_count(&mut self, doc: DocId, page: usize) -> Result<usize, PdfError>;
    /// Without the size of the file, which the engine does not know.
    fn properties(&mut self, doc: DocId) -> Result<DocProperties, PdfError>;

    /// See `PdfBackend::open_print`: runs on a thread of its own.
    fn open_print(doc: DocId, settings: &PrintSettings) -> Result<PrintOpened, PdfError>
    where
        Self: Sized;
    fn print_start(
        &mut self,
        id: PrintId,
        doc: DocId,
        settings: &PrintSettings,
        opened: PrintOpened,
    ) -> Result<Sides, PdfError>;
    fn print_side(&mut self, id: PrintId, side: &Side) -> Result<(), PdfError>;
    fn print_end(&mut self, id: PrintId) -> Result<(), PdfError>;
    fn print_abort(&mut self, id: PrintId);
    /// A print job uses the document.
    fn is_printing(&self, doc: DocId) -> bool;

    fn close(&mut self, doc: DocId);
}
