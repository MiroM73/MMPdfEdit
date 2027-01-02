//! The PDF engine behind a trait.
//!
//! PDFium is not thread-safe and native code: a crash of it ends its process. The program therefore
//! runs it in a helper process per open document ([`remote`], #27), and every document has a worker
//! thread that talks to it ([`service::PdfService`]). The UI thread only sends jobs and polls the
//! answers. [`PdfBackend`] is the blocking interface a worker calls; [`backend::Backend`] is the real
//! implementation (edit sessions in this process, PDFium behind [`engine::RawEngine`]),
//! `mock::MockBackend` (tests only) lets everything above it be tested without `pdfium.dll`.

pub mod annot;
pub mod appearance;
pub mod attach;
pub mod backend;
mod bounded_load;
pub mod callout;
mod composite;
pub mod dark;
pub mod edit;
mod edit_parse;
pub(crate) mod engine;
pub(crate) mod field_design;
pub mod field_lock;
pub mod field_order;
pub mod fileinfo;
pub(crate) mod form;
pub(crate) mod form_ap;
pub mod form_format;
pub mod form_script;
pub mod form_sources;
pub mod formdata;
pub(crate) mod formdata_csv;
mod formdata_fdf;
mod formdata_xfdf;
pub mod inmemory;
pub mod links;
pub mod marks;
pub mod markup;
pub mod measure;
pub mod pdfium;
pub mod picture;
mod picture_kind;
mod picture_parts;
mod picture_render;
mod pictures;
pub(crate) mod protocol;
pub mod redactmark;
mod regex_scan;
pub mod remote;
mod router;
pub mod service;
pub mod shape;
pub mod shape_ap;
pub mod shape_measure;
pub mod signature;
pub mod signature_diff;
pub mod signature_raw;
pub mod stamp;
pub mod stamp_ap;
pub mod stamp_form;
mod stream_filters;
pub mod styles;
pub mod text;
pub mod textstyle;
#[cfg(windows)]
pub mod winprint;
pub mod xfdf;
mod xfdf_data;

/// Printing exists on Windows only; the other systems get an empty printer list (the Print
/// command is disabled there), so the UI code needs no `cfg`.
#[cfg(not(windows))]
pub mod winprint {
    pub fn list_printers() -> Vec<String> {
        Vec::new()
    }

    pub fn default_printer() -> Option<String> {
        None
    }

    pub fn printer_properties_for(
        _printer: &str,
        _current: &[u8],
        _prompt: bool,
        _owner: usize,
    ) -> Option<Vec<u8>> {
        None
    }

    pub fn active_window() -> usize {
        0
    }

    pub fn printer_support(_printer: &str) -> super::PrinterSupport {
        super::PrinterSupport::default()
    }
}

/// What a printer can do and its settings (#253); `None` = the driver does not say.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PrinterSupport {
    pub duplex: Option<bool>,
    pub color: Option<bool>,
    /// The default `DEVMODE`; empty when the driver gives none.
    pub defaults: Vec<u8>,
}

/// A printer opened on a thread of its own (`PdfBackend::open_print`): the driver may show a box
/// (the Save dialog of a print-to-file driver) while the document is started, and the worker must
/// not wait for it. Handed to the worker with `PdfBackend::print_start`; dropping it cancels the
/// job.
#[derive(Default)]
pub enum PrintOpened {
    /// No printer (tests).
    #[default]
    Nothing,
    /// Opened in this process.
    #[cfg(windows)]
    Session(Box<winprint::PrintSession>),
    /// Opened in a helper process of its own (#27).
    Process(Box<remote::Client>),
}

impl fmt::Debug for PrintOpened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrintOpened")
    }
}

#[cfg(test)]
pub mod mock;
#[cfg(test)]
pub(crate) use remote::tests::faulty_service;

use std::fmt;
use std::path::Path;

pub use fileinfo::DocProperties;

use crate::print::{PrintSettings, devmode::Sides, layout::Side};

/// Identifies an open document for the whole run of the program (handed out by the service).
pub type DocId = u64;

/// Identifies one print job (handed out by the UI, unique for the run of the program).
pub type PrintId = u64;

/// How deep and how large an outline may get; a malformed file can contain a cycle.
pub const MAX_OUTLINE_DEPTH: usize = 64;
pub const MAX_OUTLINE_ITEMS: usize = 10_000;
/// How many points of a page the measuring tools may snap to (#200).
pub const MAX_SNAP_POINTS: usize = 100_000;

/// The size of a page in PDF points (1/72 inch), after the page rotation.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

/// What the UI needs to know about a document right after opening it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DocInfo {
    pub pages: Vec<PageSize>,
    /// The document has an AcroForm (form fields to fill, #15).
    pub has_form: bool,
    /// The form is an XFA form (Adobe LiveCycle), which this program cannot show (#79).
    pub xfa: bool,
    /// The number of signature fields of a document with a form, signed or empty (PDFium's count,
    /// #109, #199); 0 for a document without a form. The Signatures window and its command are
    /// offered for them, as the window also lists the empty ones.
    pub signature_fields: usize,
    /// How many of those fields hold a signature (a non-empty `/Contents`, #199); the "Signed"
    /// hint of the status bar. Only a hint: nothing is verified when a file is opened.
    pub signatures: usize,
    /// The permissions of the file allow printing and copying text and pictures (#81); the owner
    /// password allows everything.
    pub may_print: bool,
    pub may_copy: bool,
    /// Everything the permissions can forbid (#172); the owner password allows all of it.
    pub rights: Rights,
    /// The label of every page (`/PageLabels`, #80); empty when no page has one of its own.
    pub labels: Vec<String>,
    /// The title of the document information (`/Info /Title`); empty when there is none (#92).
    pub title: String,
    /// The document asks for right-to-left spreads (`/ViewerPreferences /Direction /R2L`, #158).
    pub right_to_left: bool,
}

/// What an open document allows after its owner password was entered (#172): everything the
/// permissions can forbid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rights {
    pub may_print: bool,
    pub may_copy: bool,
    /// Inserting, turning and deleting pages (and with it Split Document).
    pub may_assemble: bool,
    /// Changing what is on the pages (marks, redaction).
    pub may_modify: bool,
    /// Adding and changing comments.
    pub may_annotate: bool,
    pub may_fill: bool,
}

impl Rights {
    pub const ALL: Self = Self {
        may_print: true,
        may_copy: true,
        may_assemble: true,
        may_modify: true,
        may_annotate: true,
        may_fill: true,
    };

    /// Nothing is forbidden.
    pub fn all(self) -> bool {
        self == Self::ALL
    }

    /// The translation keys of what is forbidden, for the window that asks for the owner password.
    pub fn denied(self) -> Vec<&'static str> {
        [
            (self.may_print, "unlock.denied.print"),
            (self.may_copy, "unlock.denied.copy"),
            (self.may_assemble, "unlock.denied.assemble"),
            (self.may_modify, "unlock.denied.modify"),
            (self.may_annotate, "unlock.denied.annotate"),
            (self.may_fill, "unlock.denied.fill"),
        ]
        .into_iter()
        .filter_map(|(allowed, key)| (!allowed).then_some(key))
        .collect()
    }
}

/// Why a document could not be unlocked with a password; nothing about the document changed.
#[derive(Clone, Debug, PartialEq)]
pub enum UnlockError {
    /// Not the owner password (a user password, or a wrong one, belongs here too).
    Password,
    /// The file on disk is not the one that was opened: the document would change under the user.
    Changed,
    /// The document is being printed.
    #[cfg_attr(not(windows), allow(dead_code))]
    Printing,
    Other(PdfError),
}

/// One entry of the outline (bookmarks) of a document. `page` is 0-based; it is `None` when the
/// entry points nowhere inside the document (no destination, another file, a web address).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OutlineItem {
    pub title: String,
    pub page: Option<usize>,
    /// The place on the page to put at the top of the view (view points), when the destination
    /// names one (#94).
    pub top: Option<f32>,
    /// The zoom the destination asks for (1.0 = 100 %).
    pub zoom: Option<f32>,
    /// The file shows its children (a positive `/Count`); known from the edit session only.
    pub open: bool,
    /// Its action is one the program does not change (web address, launch, script …).
    pub kept: bool,
    #[serde(deserialize_with = "remote::bytes::nested")]
    pub children: Vec<OutlineItem>,
}

/// A rectangle of pixels inside a page rendered at some size (a tile).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// What to render: `tile` of `page` as it looks when the whole page is `width` x `height` pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct RenderSpec {
    pub doc: DocId,
    pub page: usize,
    pub width: u32,
    pub height: u32,
    pub tile: Tile,
    /// Night reading: the rendered tile gets its lightness inverted (see [`dark`]).
    pub dark: dark::Dark,
    /// Counts the changes of the page (editing, #12): a tile of an older revision shows the page
    /// as it was. The engine ignores it; it keeps the caches of the UI apart.
    pub revision: u32,
    /// Rotate View (#113): the page is rendered turned clockwise; `width` x `height` and `tile` are
    /// then of the turned page. Only the viewer turns; print, thumbnails, exports keep `R0`.
    pub turn: crate::pageview::Turn,
}

/// A rendered page or tile: tightly packed RGBA, row after row, straight alpha.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    #[serde(with = "remote::bytes")]
    pub rgba: Vec<u8>,
}

/// A picture of a page for the export to Word (#193): drawn alone, as it is seen on the page.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PagePicture {
    /// Where it is on the page: the space of [`text::PageText`] (points, top left, after the
    /// rotation of the page).
    pub rect: text::TextRect,
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA, row after row, straight alpha.
    #[serde(with = "remote::bytes")]
    pub rgba: Vec<u8>,
    /// Every pixel is opaque (the picture may be stored as a JPEG).
    pub opaque: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum PdfError {
    /// The document is encrypted and no password (or a wrong one) was given.
    Password,
    /// The PDF library (`pdfium.dll`) could not be loaded.
    Library(String),
    /// The file is not a PDF (or too damaged to be read as one).
    NotPdf,
    /// The file could not be opened for another reason (missing, no access, …).
    Open(String),
    /// A job named a document or page that does not exist (any more).
    NoSuchTarget,
    /// The user cancelled (e.g. the Save dialog of a "print to file" driver).
    Cancelled,
    /// The file is missing, or its drive / share does not answer (Windows cannot tell them apart);
    /// found before the worker was asked (#58).
    Unreachable,
    /// The helper process that ran PDFium for the document ended unexpectedly (#27). It is started
    /// again for the next job; the job that ended it is not tried again.
    Crashed,
    /// The user (or the time limit of the command line) ended a job that did not answer (#27).
    Stopped,
    /// Rendering or another operation failed.
    Failed(String),
}

impl PdfError {
    /// The engine did not survive the job.
    pub fn is_crash(&self) -> bool {
        matches!(self, Self::Crashed | Self::Stopped)
    }
}

impl fmt::Display for PdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password => f.write_str("password required or wrong"),
            Self::Library(e) => write!(f, "PDF library not available: {e}"),
            Self::NotPdf => f.write_str("not a valid PDF file"),
            Self::Open(e) => write!(f, "cannot open the file: {e}"),
            Self::NoSuchTarget => f.write_str("no such document or page"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Unreachable => {
                f.write_str("the file is missing, or its drive or share does not answer")
            }
            Self::Crashed => f.write_str("the PDF engine crashed on this document"),
            Self::Stopped => f.write_str("the PDF engine did not answer and was stopped"),
            Self::Failed(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for PdfError {}

/// The blocking engine interface. It lives on the worker thread only (hence no `Send` bound – the
/// service creates it there). Later issues extend it: text with positions (#7),
/// annotations (#12, #13), incremental save (#14), page operations (#16).
pub trait PdfBackend {
    /// Name of the engine for the status bar and the About box, e.g. "PDFium".
    fn name(&self) -> String;

    /// Opens a document under the given id; `password` is tried for encrypted files.
    fn open(
        &mut self,
        doc: DocId,
        path: &Path,
        password: Option<&str>,
    ) -> Result<DocInfo, PdfError>;

    /// Renders `spec.tile` of a page into a bitmap of exactly the tile size. The tile must lie
    /// inside the page (`width` x `height`); the rest of the page is not rendered, so a huge page
    /// costs only the memory of the visible tiles.
    fn render(&mut self, spec: &RenderSpec) -> Result<Bitmap, PdfError>;

    /// Opens a file that is in memory under the given id and answers its number of pages (#108).
    fn open_memory(
        &mut self,
        _doc: DocId,
        _bytes: &std::sync::Arc<Vec<u8>>,
        _password: Option<&str>,
    ) -> Result<usize, PdfError> {
        Err(PdfError::NoSuchTarget)
    }

    /// The outline (bookmarks) of an open document; empty when it has none. A damaged outline
    /// (cycles, absurd depth) is cut off at [`MAX_OUTLINE_DEPTH`] / [`MAX_OUTLINE_ITEMS`].
    fn outline(&mut self, doc: DocId) -> Result<Vec<OutlineItem>, PdfError>;

    /// The characters of a page with their boxes (see [`text::PageText`]); empty for a page
    /// without text (a scan).
    fn page_text(&mut self, doc: DocId, page: usize) -> Result<text::PageText, PdfError>;

    /// The characters of a page with the look of the letters too (`PageText::styles`, #194);
    /// a backend that does not know it gives the plain text.
    fn page_text_styled(&mut self, doc: DocId, page: usize) -> Result<text::PageText, PdfError> {
        self.page_text(doc, page)
    }

    /// The pictures of a page worth exporting, each drawn alone (#193); none for a backend that
    /// cannot draw them.
    fn page_pictures(&mut self, _doc: DocId, _page: usize) -> Result<Vec<PagePicture>, PdfError> {
        Ok(Vec::new())
    }

    /// The straight horizontal and vertical rules of a page in the space of its text (#195), for
    /// the tables of the export to Word; none for a backend that cannot read them.
    fn page_rules(&mut self, _doc: DocId, _page: usize) -> Result<Vec<text::TextRect>, PdfError> {
        Ok(Vec::new())
    }

    /// The points of a page the measuring tools snap to (#200), in the space of the page as shown;
    /// none for a backend that cannot read them. At most [`MAX_SNAP_POINTS`].
    fn page_snap_points(&mut self, _doc: DocId, _page: usize) -> Result<Vec<(f32, f32)>, PdfError> {
        Ok(Vec::new())
    }

    /// The lines of a page with the size and weight of their text, and its links (#85); empty
    /// without text.
    fn page_styles(&mut self, _doc: DocId, _page: usize) -> Result<styles::PageStyles, PdfError> {
        Ok(styles::PageStyles::default())
    }

    /// The web addresses in the text of a page (#96).
    fn page_urls(&mut self, doc: DocId, page: usize) -> Result<Vec<links::FoundUrl>, PdfError> {
        Ok(links::find_urls(&self.page_text(doc, page)?))
    }

    /// The links of a page with their targets (#93); empty without any. Capped at
    /// [`links::MAX_PAGE_LINKS`].
    fn page_links(&mut self, _doc: DocId, _page: usize) -> Result<Vec<links::PageLink>, PdfError> {
        Ok(Vec::new())
    }

    /// How many comments a page has: annotations that are not links, popups or form fields.
    /// Without an answer of its own a backend says "some", so the list is read.
    fn annotation_count(&mut self, _doc: DocId, _page: usize) -> Result<usize, PdfError> {
        Ok(1)
    }

    /// Opens the printer and starts the document in the spooler (the first half of a print job).
    /// Runs on a **thread of its own**, not on the worker: a driver may show a box here (the Save
    /// dialog of "Microsoft Print to PDF") and wait for the user, and no PDFium call is made.
    fn open_print(_doc: DocId, _settings: &PrintSettings) -> Result<PrintOpened, PdfError>
    where
        Self: Sized,
    {
        Err(PdfError::Failed("printing is not supported here".into()))
    }

    /// Takes the opened printer of a print job of an open document (the second half, on the
    /// worker). The pages follow with [`print_side`](Self::print_side), the end with
    /// [`print_end`](Self::print_end) (or [`print_abort`](Self::print_abort)). The answer says how
    /// the sheets are printed: the order of the copies depends on it.
    fn print_start(
        &mut self,
        _id: PrintId,
        _doc: DocId,
        _settings: &PrintSettings,
        _opened: PrintOpened,
    ) -> Result<Sides, PdfError> {
        Err(PdfError::Failed("printing is not supported here".into()))
    }

    /// Prints one side of a sheet with the pages (0-based) of the document of the job, placed by
    /// the layout of its settings; a side without a page is blank.
    fn print_side(&mut self, _id: PrintId, _side: &Side) -> Result<(), PdfError> {
        Err(PdfError::NoSuchTarget)
    }

    /// Ends the job: the spooler prints what was sent.
    fn print_end(&mut self, _id: PrintId) -> Result<(), PdfError> {
        Err(PdfError::NoSuchTarget)
    }

    /// Cancels the job; nothing stays in the print queue. Unknown ids are ignored.
    fn print_abort(&mut self, _id: PrintId) {}

    /// Takes the edit session of an open document (#12). From now on the document is shown as the
    /// file with the changes of the session.
    fn edit_install(
        &mut self,
        _doc: DocId,
        _loaded: edit::Loaded,
    ) -> Result<edit::EditInfo, edit::EditError> {
        Err(edit::EditError::NoSuchTarget)
    }

    /// Makes one change of a document with an edit session.
    fn edit(&mut self, _doc: DocId, _op: &edit::EditOp) -> Result<edit::Edited, edit::EditError> {
        Err(edit::EditError::NoSuchTarget)
    }

    /// The bytes of a document with its changes.
    fn snapshot(&mut self, _doc: DocId) -> Result<edit::Snapshot, edit::EditError> {
        Err(edit::EditError::NoSuchTarget)
    }

    /// Checks a list of the comments read from the file of a document (#13), see
    /// `PdfService::list_annotations`.
    fn listed(
        &mut self,
        _doc: DocId,
        _listing: edit::Listing,
    ) -> Result<edit::Listing, edit::EditError> {
        Err(edit::EditError::NoSuchTarget)
    }

    /// The document is in `path` now (Save, Save As): `stamp` is that file.
    fn moved(&mut self, _doc: DocId, _path: &std::path::Path, _stamp: edit::Stamp) {}

    /// The properties of an open document: the information entries, the version, the size of the
    /// file (#87).
    fn properties(&mut self, _doc: DocId) -> Result<DocProperties, PdfError> {
        Err(PdfError::NoSuchTarget)
    }

    /// Moves the file of a document (rename, move to another folder) and goes on reading it
    /// from the new place; the file is let go of first, because Windows does not rename a file
    /// that is open. Answers the stamp of the file at `to` (#87).
    fn relocate(&mut self, _doc: DocId, _to: &Path) -> Result<edit::Stamp, PdfError> {
        Err(PdfError::NoSuchTarget)
    }

    /// Opens an open document again with its owner password, in place (#172): the document stays
    /// as it is (edit session, unsaved changes), only its permissions change. Succeeds only when
    /// `password` is the owner password; any failure leaves the document untouched.
    fn unlock(&mut self, _doc: DocId, _password: &str) -> Result<Rights, UnlockError> {
        Err(UnlockError::Other(PdfError::NoSuchTarget))
    }

    /// Forgets the document and frees its memory.
    fn close(&mut self, doc: DocId);
}
