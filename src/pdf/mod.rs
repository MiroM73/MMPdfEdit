//! The PDF engine behind a trait.
//!
//! PDFium is not thread-safe, so **every** call runs on one worker thread that owns the library and
//! all open documents ([`service::PdfService`]). The UI thread only sends jobs and polls the
//! answers; it never touches the library. [`PdfBackend`] is the blocking interface the worker
//! calls; [`pdfium::PdfiumBackend`] is the real implementation, `mock::MockBackend` (tests only)
//! lets everything above it be tested without `pdfium.dll`.

pub mod pdfium;
pub mod service;

#[cfg(test)]
pub mod mock;

use std::fmt;
use std::path::Path;

/// Identifies an open document for the whole run of the program (handed out by the service).
pub type DocId = u64;

/// The size of a page in PDF points (1/72 inch), after the page rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

/// What the UI needs to know about a document right after opening it.
#[derive(Clone, Debug, PartialEq)]
pub struct DocInfo {
    pub pages: Vec<PageSize>,
}

/// A rendered page: tightly packed RGBA, row after row, straight alpha.
#[derive(Clone, Debug, PartialEq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PdfError {
    /// The document is encrypted and no password (or a wrong one) was given.
    Password,
    /// The PDF library (`pdfium.dll`) could not be loaded.
    Library(String),
    /// The file could not be read or is not a valid PDF.
    Open(String),
    /// A job named a document or page that does not exist (any more).
    NoSuchTarget,
    /// Rendering or another operation failed.
    Failed(String),
}

impl fmt::Display for PdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password => f.write_str("password required or wrong"),
            Self::Library(e) => write!(f, "PDF library not available: {e}"),
            Self::Open(e) => write!(f, "cannot open the file: {e}"),
            Self::NoSuchTarget => f.write_str("no such document or page"),
            Self::Failed(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for PdfError {}

/// The blocking engine interface. It lives on the worker thread only (hence no `Send` bound – the
/// service creates it there). Later issues extend it: text with positions (#7), outline (#6),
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

    /// Renders one page into a bitmap of exactly `width` x `height` pixels.
    fn render(
        &mut self,
        doc: DocId,
        page: usize,
        width: u32,
        height: u32,
    ) -> Result<Bitmap, PdfError>;

    /// Forgets the document and frees its memory.
    fn close(&mut self, doc: DocId);
}
