//! The real engine: PDFium through `pdfium-render`.
//!
//! `pdfium.dll` (Linux: `libpdfium.so`) is loaded at run time from next to the exe. Documents
//! borrow the `Pdfium` handle, so the handle is leaked once (it lives as long as the process, and
//! the process has exactly one worker thread using it) and the documents are `'static`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use crate::pageview::Turn;

#[cfg(windows)]
use super::PrintId;

use super::{
    Bitmap, DocId, DocInfo, DocProperties, MAX_OUTLINE_DEPTH, MAX_OUTLINE_ITEMS, OutlineItem,
    PagePicture, PageSize, PdfBackend, PdfError, RenderSpec,
    edit::{self, EditError, EditInfo, EditOp, Edited, Snapshot, Stamp, file_stamp},
    fileinfo,
    links::{LinkTarget, MAX_PAGE_LINKS, PageLink},
    pictures::{self, PictureCache},
    text::{MAX_PAGE_CHARS, PageText, TextChar, TextDir, TextRect},
};

#[cfg(test)]
use super::dark::Dark;

#[path = "pdfium_edit.rs"]
mod editing;
#[path = "pdfium_styles.rs"]
mod page_styles;
#[path = "pdfium_read.rs"]
mod reading;
#[path = "pdfium_pictures.rs"]
mod word_pictures;
#[path = "pdfium_rules.rs"]
mod word_rules;
use reading::read_outline_level;

/// Page points are converted to device units of 1/64 point to keep the precision of PDFium's
/// integer coordinate conversion.
const TEXT_SCALE: f32 = 64.0;

pub struct PdfiumBackend {
    pdfium: &'static Pdfium,
    docs: HashMap<DocId, PdfDocument<'static>>,
    /// How to reopen each document (see [`CACHE_LIMIT`]).
    sources: HashMap<DocId, Source>,
    /// The documents with an edit session (#12); shown as base + update.
    edits: HashMap<DocId, editing::Editing>,
    cache_limit: u64,
    min_pages: usize,
    /// Where the pictures are on the pages rendered dark with the pictures kept.
    pictures: PictureCache,
    #[cfg(test)]
    reopens: u32,
    /// The running print jobs (Windows only, see `winprint.rs`).
    #[cfg(windows)]
    prints: HashMap<PrintId, super::winprint::PrintSession>,
    /// The copy of a document that a print job without comments draws from: the form fields
    /// stay, everything else is taken off its pages as they are printed (#41).
    #[cfg(windows)]
    print_copies: HashMap<PrintId, (PdfDocument<'static>, bool)>,
}

/// PDFium keeps the decoded images, fonts and page data of every page that was touched until the
/// document is closed (about 0.5 MB per page on a scanned file, issue #26). When the process
/// memory has grown by more than this much since a document was (re)opened, the document is closed
/// and opened again, which frees all of it. Nothing is lost: the program only reads documents.
const CACHE_LIMIT: u64 = 256 * 1024 * 1024;

/// What is needed to open a document again, and the process memory at that moment.
struct Source {
    path: PathBuf,
    password: Option<String>,
    /// The page count and the file stamp at open: a reopen must find the same document.
    pages: usize,
    stamp: Stamp,
    /// The process memory at the last (re)open.
    baseline: u64,
    /// The pages touched since then; only a document that touched many is worth reopening (the
    /// memory counter is process-wide and also holds the UI's caches and other documents).
    touched: std::collections::HashSet<usize>,
}

/// A document that touched fewer distinct pages than this since its last open is never reopened.
const MIN_PAGES_TOUCHED: usize = 64;

/// The memory the process has committed for itself (private bytes), `None` when it is unknown.
pub fn process_memory() -> Option<u64> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Counters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set: usize,
            working_set: usize,
            quota_peak_paged: usize,
            quota_paged: usize,
            quota_peak_non_paged: usize,
            quota_non_paged: usize,
            pagefile: usize,
            peak_pagefile: usize,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
        }
        let mut c = Counters {
            cb: std::mem::size_of::<Counters>() as u32,
            page_fault_count: 0,
            peak_working_set: 0,
            working_set: 0,
            quota_peak_paged: 0,
            quota_paged: 0,
            quota_peak_non_paged: 0,
            quota_non_paged: 0,
            pagefile: 0,
            peak_pagefile: 0,
        };
        // SAFETY: `c` is a valid, correctly sized PROCESS_MEMORY_COUNTERS that lives through the
        // call; -1 is the pseudo handle of the current process, it needs no closing.
        let ok = unsafe { K32GetProcessMemoryInfo(-1, &mut c, c.cb) };
        (ok != 0).then_some(c.pagefile as u64)
    }
    #[cfg(not(windows))]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb * 1024)
    }
}

/// The places where the PDFium library is looked for, in order: next to the exe and, in debug
/// builds only, the current directory and the folder of the spike download (`target/spike`). The
/// current directory is not searched in release builds (it may be the folder of a document the
/// program was started for – a DLL could be planted there).
pub fn library_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        dirs.push(dir);
    }
    if cfg!(debug_assertions) {
        if let Ok(cwd) = std::env::current_dir() {
            dirs.push(cwd);
        }
        dirs.push(PathBuf::from("target").join("spike"));
    }
    dirs
}

/// The process-wide PDFium handle (see [`PdfiumBackend::load`]).
static SHARED: std::sync::OnceLock<&'static Pdfium> = std::sync::OnceLock::new();

/// The handle of the loaded library (tests that need PDFium's own calls).
#[cfg(test)]
pub(crate) fn shared() -> &'static Pdfium {
    SHARED.get().expect("PdfiumBackend::load succeeded")
}

impl PdfiumBackend {
    /// The document asks for right-to-left spreads (`/ViewerPreferences /Direction /R2L`, #158).
    /// pdfium-render does not hand out the handle of a loaded document, so the file is loaded a
    /// second time through the bindings (PDFium reads only the trailer and the catalog) just for
    /// `FPDF_VIEWERREF_GetName`. Any failure means left to right.
    fn reads_right_to_left(&self, path: &Path, password: Option<&str>) -> bool {
        use pdfium_render::prelude::PdfiumLibraryBindingsAccessor;
        let Some(path) = path.to_str() else {
            return false;
        };
        let bindings = self.pdfium.bindings();
        let mut buffer = [0 as std::os::raw::c_char; 16];
        // SAFETY: we are on the worker thread that owns the library; the handle is checked for
        // null, used only for the calls below and closed before the function ends; the buffer is
        // as long as the length passed.
        let written = unsafe {
            let handle = bindings.FPDF_LoadDocument(path, password);
            if handle.is_null() {
                return false;
            }
            let n = bindings.FPDF_VIEWERREF_GetName(
                handle,
                "Direction",
                buffer.as_mut_ptr(),
                buffer.len() as _,
            );
            bindings.FPDF_CloseDocument(handle);
            n as usize
        };
        let bytes: Vec<u8> = buffer.iter().map(|&c| c as u8).collect();
        written > 0 && written <= bytes.len() && is_right_to_left(&bytes)
    }

    fn with(pdfium: &'static Pdfium) -> Self {
        Self {
            pdfium,
            docs: HashMap::new(),
            sources: HashMap::new(),
            edits: HashMap::new(),
            cache_limit: CACHE_LIMIT,
            min_pages: MIN_PAGES_TOUCHED,
            pictures: PictureCache::default(),
            #[cfg(test)]
            reopens: 0,
            #[cfg(windows)]
            prints: HashMap::new(),
            #[cfg(windows)]
            print_copies: HashMap::new(),
        }
    }

    /// Loads the library; an error (no library found) is reported to the user, the program keeps
    /// running without a PDF engine.
    pub fn load() -> Result<Self, PdfError> {
        // pdfium-render binds the library once per process (a second bind fails), so the first
        // handle is kept and reused: the tests create several backends.
        if let Some(&pdfium) = SHARED.get() {
            return Ok(Self::with(pdfium));
        }
        let mut last = String::from("not found");
        for dir in library_dirs() {
            let path = Pdfium::pdfium_platform_library_name_at_path(&dir);
            if !path.exists() {
                continue;
            }
            match Pdfium::bind_to_library(&path) {
                Ok(bindings) => {
                    let pdfium: &'static Pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
                    let _ = SHARED.set(pdfium);
                    crate::diag::pdfium_loaded(&path);
                    return Ok(Self::with(pdfium));
                }
                Err(e) => last = format!("{}: {e}", path.display()),
            }
        }
        let name = Pdfium::pdfium_platform_library_name();
        crate::diag::pdfium_failed(&last);
        Err(PdfError::Library(format!(
            "{} ({last})",
            name.to_string_lossy()
        )))
    }
}

fn map_open_error(e: PdfiumError) -> PdfError {
    match e {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            PdfError::Password
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => {
            PdfError::NotPdf
        }
        // One line, whatever the wrapper puts into the message.
        other => PdfError::Open(
            format!("{other:?}")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        ),
    }
}

/// How a page of `spec` is rendered: at its pixel size, turned by Rotate View (#113). PDFium turns
/// the page into a bitmap of `spec.width` x `spec.height`, which is then the size of the turned
/// page (the size is handed to `FPDF_RenderPageBitmap` as it is; the rotation is its `rotate`).
pub(super) fn page_config(spec: &RenderSpec) -> Result<PdfRenderConfig, PdfError> {
    let to_px = |v: u32| i32::try_from(v).map_err(|_| PdfError::Failed("page too large".into()));
    let rotation = match spec.turn {
        Turn::R0 => PdfPageRenderRotation::None,
        Turn::R90 => PdfPageRenderRotation::Degrees90,
        Turn::R180 => PdfPageRenderRotation::Degrees180,
        Turn::R270 => PdfPageRenderRotation::Degrees270,
    };
    Ok(PdfRenderConfig::new()
        .set_target_size(to_px(spec.width)?, to_px(spec.height)?)
        .rotate(rotation, false))
}

impl PdfBackend for PdfiumBackend {
    fn name(&self) -> String {
        "PDFium".into()
    }

    fn open(
        &mut self,
        doc: DocId,
        path: &Path,
        password: Option<&str>,
    ) -> Result<DocInfo, PdfError> {
        let document = self
            .pdfium
            .load_pdf_from_file(path, password)
            .map_err(map_open_error)?;
        let pages = (0..document.pages().len())
            .map(|i| {
                document
                    .pages()
                    .page_size(i)
                    .map(|r| PageSize {
                        width: r.width().value,
                        height: r.height().value,
                    })
                    .map_err(|e| PdfError::Open(e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let has_form = document
            .form()
            .is_some_and(|f| f.form_type() == PdfFormType::Acrobat);
        // PDFium reports an XFA form from `/AcroForm /XFA` alone (also in a build without XFA).
        let xfa = document.form().is_some_and(|f| {
            matches!(
                f.form_type(),
                PdfFormType::XfaFull | PdfFormType::XfaForeground
            )
        });
        // PDFium visits every object to count, so a document without a form is not asked (a
        // signature field belongs to the form).
        let (signature_fields, signatures) = if document.form().is_some() {
            let all = document.signatures();
            // An empty field has no /Contents; a damaged one that PDFium cannot read counts as empty.
            let signed = all.iter().filter(|s| !s.bytes().is_empty()).count();
            (usize::from(all.len()), signed)
        } else {
            (0, 0)
        };
        let labels = page_labels(&document);
        let (may_print, may_copy) = (
            document.permissions().print_bit(),
            document.permissions().copy_bit(),
        );
        let rights = editing::rights_of(document.permissions());
        let title = document
            .metadata()
            .get(PdfDocumentMetadataTagType::Title)
            .map(|t| t.value().trim().to_owned())
            .unwrap_or_default();
        let right_to_left = self.reads_right_to_left(path, password);
        self.pictures.forget(doc);
        self.docs.insert(doc, document);
        self.sources.insert(
            doc,
            Source {
                path: path.to_path_buf(),
                password: password.map(str::to_owned),
                pages: pages.len(),
                stamp: file_stamp(path),
                touched: Default::default(),
                baseline: process_memory().unwrap_or(0),
            },
        );
        Ok(DocInfo {
            pages,
            has_form,
            xfa,
            signature_fields,
            signatures,
            may_print,
            may_copy,
            rights,
            labels,
            title,
            right_to_left,
        })
    }

    fn open_memory(
        &mut self,
        doc: DocId,
        bytes: &std::sync::Arc<Vec<u8>>,
        password: Option<&str>,
    ) -> Result<usize, PdfError> {
        self.load_memory(doc, bytes, password)
    }

    fn render(&mut self, spec: &RenderSpec) -> Result<Bitmap, PdfError> {
        let t = spec.tile;
        if t.w == 0 || t.h == 0 || t.x + t.w > spec.width || t.y + t.h > spec.height {
            return Err(PdfError::Failed("tile outside the page".into()));
        }
        let to_px =
            |v: u32| i32::try_from(v).map_err(|_| PdfError::Failed("page too large".into()));
        let document = self.docs.get(&spec.doc).ok_or(PdfError::NoSuchTarget)?;
        let page = document
            .pages()
            .get(i32::try_from(spec.page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        // The destination bitmap is only as large as the tile; the page is positioned so that the
        // tile falls into it (PDFium clips the rest and never allocates the whole page).
        let mut bitmap = PdfBitmap::empty(to_px(t.w)?, to_px(t.h)?, PdfBitmapFormat::BGRA)
            .map_err(|e| PdfError::Failed(e.to_string()))?;
        let config = page_config(spec)?
            .set_origin(-to_px(t.x)?, -to_px(t.y)?)
            .set_clear_color(PdfColor::WHITE)
            .render_form_data(true);
        page.render_into_bitmap_with_config(&mut bitmap, &config)
            .map_err(|e| PdfError::Failed(e.to_string()))?;
        let mut rgba = bitmap.as_rgba_bytes();
        if spec.dark.is_on() {
            pictures::dark_tile(&mut self.pictures, &page, spec, &mut rgba);
        }
        drop(page);
        self.trim_caches(spec.doc, spec.page);
        Ok(Bitmap {
            width: t.w,
            height: t.h,
            rgba,
        })
    }

    fn outline(&mut self, doc: DocId) -> Result<Vec<OutlineItem>, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        // An edited document shows the outline of its session (#94): the pane edits that tree,
        // and a damaged outline may be read differently by the engine.
        if let Some(items) = self.edited_outline(doc) {
            return Ok(items);
        }
        let page_count = usize::try_from(document.pages().len()).unwrap_or(0);
        let mut budget = MAX_OUTLINE_ITEMS;
        Ok(read_outline_level(
            document.bookmarks().root(),
            document,
            page_count,
            0,
            &mut budget,
        ))
    }

    fn page_text(&mut self, doc: DocId, page: usize) -> Result<PageText, PdfError> {
        let text = self.read_page_text(doc, page, false);
        self.trim_caches(doc, page);
        text
    }

    fn page_text_styled(&mut self, doc: DocId, page: usize) -> Result<PageText, PdfError> {
        let text = self.read_page_text(doc, page, true);
        self.trim_caches(doc, page);
        text
    }

    fn page_pictures(&mut self, doc: DocId, page: usize) -> Result<Vec<PagePicture>, PdfError> {
        let pictures = self.read_page_pictures(doc, page);
        self.trim_caches(doc, page);
        pictures
    }

    fn page_rules(&mut self, doc: DocId, page: usize) -> Result<Vec<TextRect>, PdfError> {
        let rules = self.read_page_rules(doc, page);
        self.trim_caches(doc, page);
        rules
    }

    fn page_styles(
        &mut self,
        doc: DocId,
        page: usize,
    ) -> Result<crate::pdf::styles::PageStyles, PdfError> {
        let styles = self.read_page_styles(doc, page);
        self.trim_caches(doc, page);
        styles
    }

    fn page_links(&mut self, doc: DocId, page: usize) -> Result<Vec<PageLink>, PdfError> {
        let links = self.read_page_links(doc, page);
        self.trim_caches(doc, page);
        links
    }

    fn annotation_count(&mut self, doc: DocId, page: usize) -> Result<usize, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let page = document
            .pages()
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let count = page
            .annotations()
            .iter()
            .filter(|a| {
                !matches!(
                    a.annotation_type(),
                    PdfPageAnnotationType::Link
                        | PdfPageAnnotationType::Popup
                        | PdfPageAnnotationType::Widget
                )
            })
            .count();
        Ok(count)
    }

    #[cfg(windows)]
    fn open_print(
        doc: DocId,
        settings: &crate::print::PrintSettings,
    ) -> Result<super::PrintOpened, PdfError> {
        use super::winprint::{PrintSession, render_page_fn};
        let render = render_page_fn()
            .ok_or_else(|| PdfError::Failed("the PDF library cannot print".into()))?;
        PrintSession::start(settings, doc, render).map(|s| super::PrintOpened(Some(Box::new(s))))
    }

    #[cfg(windows)]
    fn print_start(
        &mut self,
        id: PrintId,
        doc: DocId,
        settings: &crate::print::PrintSettings,
        opened: super::PrintOpened,
    ) -> Result<(), PdfError> {
        // Dropping `opened` (the document is gone, the copy fails) cancels the job in the spooler.
        let session = opened
            .0
            .ok_or_else(|| PdfError::Failed("the printer was not opened".into()))?;
        if !self.docs.contains_key(&doc) {
            return Err(PdfError::NoSuchTarget);
        }
        // PDFium draws form fields only through the form-fill layer, never with the page: a
        // document with a form is printed from a copy whose pages are flattened (the fields
        // become page content). Without "Print annotations" the copy first loses all but the
        // widgets (Acrobat prints the fields then too).
        let with_form = self.docs.get(&doc).is_some_and(|d| {
            d.form()
                .is_some_and(|f| f.form_type() == PdfFormType::Acrobat)
        });
        let copy = if with_form {
            Some(self.print_copy(doc)?)
        } else {
            None
        };
        if let Some(copy) = copy {
            self.print_copies.insert(id, (copy, settings.annotations));
        }
        self.prints.insert(id, *session);
        Ok(())
    }

    #[cfg(windows)]
    fn print_page(&mut self, id: PrintId, page: usize) -> Result<(), PdfError> {
        let session = self.prints.get_mut(&id).ok_or(PdfError::NoSuchTarget)?;
        let document = match self.print_copies.get(&id) {
            Some((copy, _)) => copy,
            None => self.docs.get(&session.doc).ok_or(PdfError::NoSuchTarget)?,
        };
        let mut page = document
            .pages()
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        if let Some((_, annotations)) = self.print_copies.get(&id) {
            if !annotations {
                keep_widgets(&mut page);
            }
            page.flatten()
                .map_err(|e| PdfError::Failed(format!("the form fields cannot be printed: {e}")))?;
        }
        // SAFETY: the handle belongs to `page`, which is alive, of the library this session's
        // render function comes from; we are on the worker thread.
        unsafe {
            session.print_page(
                page.page_handle() as *mut std::ffi::c_void,
                page.width().value,
                page.height().value,
            )
        }
    }

    #[cfg(windows)]
    fn print_end(&mut self, id: PrintId) -> Result<(), PdfError> {
        self.print_copies.remove(&id);
        self.prints
            .remove(&id)
            .ok_or(PdfError::NoSuchTarget)?
            .finish()
    }

    #[cfg(windows)]
    fn print_abort(&mut self, id: PrintId) {
        // Dropping the session aborts the document.
        self.print_copies.remove(&id);
        self.prints.remove(&id);
    }

    fn edit_install(&mut self, doc: DocId, loaded: edit::Loaded) -> Result<EditInfo, EditError> {
        self.install_session(doc, loaded)
    }

    fn edit(&mut self, doc: DocId, op: &EditOp) -> Result<Edited, EditError> {
        self.apply_edit(doc, op)
    }

    fn snapshot(&mut self, doc: DocId) -> Result<Snapshot, EditError> {
        self.edit_snapshot(doc)
    }

    fn listed(&mut self, doc: DocId, listing: edit::Listing) -> Result<edit::Listing, EditError> {
        self.check_listing(doc, listing)
    }

    /// A document that is not edited is read from its new file from now on (the old one may be
    /// changed or deleted); an edited one is in memory and only its record changes.
    fn moved(&mut self, doc: DocId, path: &Path, stamp: Stamp) {
        let Some(source) = self.sources.get_mut(&doc) else {
            return;
        };
        source.path = path.to_path_buf();
        source.stamp = stamp;
        #[cfg(windows)]
        if self.prints.values().any(|p| p.doc == doc) {
            return;
        }
        if !self.edits.contains_key(&doc)
            && let Ok(document) = self
                .pdfium
                .load_pdf_from_file(path, source.password.as_deref())
        {
            self.docs.insert(doc, document);
            self.pictures.forget(doc);
        }
    }

    fn unlock(&mut self, doc: DocId, password: &str) -> Result<super::Rights, super::UnlockError> {
        self.unlock_document(doc, password)
    }

    fn properties(&mut self, doc: DocId) -> Result<DocProperties, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let meta = document.metadata();
        let text = |tag| {
            meta.get(tag)
                .map(|t| t.value().trim().to_owned())
                .unwrap_or_default()
        };
        let date = |tag| {
            let raw = text(tag);
            fileinfo::pdf_date_text(&raw).unwrap_or(raw)
        };
        let version = match document.version() {
            PdfDocumentVersion::Pdf1_0 => "1.0".to_owned(),
            PdfDocumentVersion::Pdf1_1 => "1.1".to_owned(),
            PdfDocumentVersion::Pdf1_2 => "1.2".to_owned(),
            PdfDocumentVersion::Pdf1_3 => "1.3".to_owned(),
            PdfDocumentVersion::Pdf1_4 => "1.4".to_owned(),
            PdfDocumentVersion::Pdf1_5 => "1.5".to_owned(),
            PdfDocumentVersion::Pdf1_6 => "1.6".to_owned(),
            PdfDocumentVersion::Pdf1_7 => "1.7".to_owned(),
            // PDFium numbers later versions as 20, 21 … (2.0 = 20).
            PdfDocumentVersion::Other(n) if n >= 10 => format!("{}.{}", n / 10, n % 10),
            _ => String::new(),
        };
        let file_size = self
            .sources
            .get(&doc)
            .and_then(|s| std::fs::metadata(&s.path).ok())
            .map(|m| m.len());
        Ok(DocProperties {
            title: text(PdfDocumentMetadataTagType::Title),
            author: text(PdfDocumentMetadataTagType::Author),
            subject: text(PdfDocumentMetadataTagType::Subject),
            keywords: text(PdfDocumentMetadataTagType::Keywords),
            creator: text(PdfDocumentMetadataTagType::Creator),
            producer: text(PdfDocumentMetadataTagType::Producer),
            created: date(PdfDocumentMetadataTagType::CreationDate),
            modified: date(PdfDocumentMetadataTagType::ModificationDate),
            version,
            file_size,
        })
    }

    fn relocate(&mut self, doc: DocId, to: &Path) -> Result<Stamp, PdfError> {
        let source = self.sources.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let (from, password) = (source.path.clone(), source.password.clone());
        #[cfg(windows)]
        if self.prints.values().any(|p| p.doc == doc) {
            return Err(PdfError::Failed("the document is being printed".into()));
        }
        // PDFium reads the file as it goes and keeps it open: let go of it. An edited document is
        // shown from its session, so it is made from that again.
        let edited = self.edits.contains_key(&doc);
        if edited {
            self.reopen_edited(doc);
        } else {
            self.docs.remove(&doc);
        }
        let moved = fileinfo::move_file(&from, to);
        if !edited {
            let now = if moved.is_ok() { to } else { &from };
            if let Ok(document) = self.pdfium.load_pdf_from_file(now, password.as_deref()) {
                self.docs.insert(doc, document);
                self.pictures.forget(doc);
            }
        }
        moved.map_err(|e| PdfError::Failed(e.to_string()))?;
        let stamp = file_stamp(to);
        if let Some(source) = self.sources.get_mut(&doc) {
            source.path = to.to_path_buf();
            source.stamp = stamp;
        }
        Ok(stamp)
    }

    fn close(&mut self, doc: DocId) {
        #[cfg(windows)]
        {
            let gone: Vec<PrintId> = self
                .prints
                .iter()
                .filter(|(_, p)| p.doc == doc)
                .map(|(id, _)| *id)
                .collect();
            for id in gone {
                self.print_copies.remove(&id);
            }
            self.prints.retain(|_, p| p.doc != doc);
        }
        self.docs.remove(&doc);
        self.sources.remove(&doc);
        self.edits.remove(&doc);
        self.pictures.forget(doc);
    }
}

/// Takes every annotation but the form fields off a page of a print copy.
#[cfg(windows)]
fn keep_widgets(page: &mut PdfPage<'_>) {
    let annotations = page.annotations_mut();
    for index in (0..annotations.len()).rev() {
        let Ok(annotation) = annotations.get(index) else {
            continue;
        };
        if annotation.annotation_type() != PdfPageAnnotationType::Widget {
            let _ = annotations.delete_annotation(annotation);
        }
    }
}

#[cfg(all(test, windows))]
impl PdfiumBackend {
    /// A print job started as the service does it: the printer is opened on a thread of its own
    /// and handed to the backend (#40).
    pub(super) fn print_start_threaded(
        &mut self,
        id: PrintId,
        doc: DocId,
        settings: &crate::print::PrintSettings,
    ) -> Result<(), PdfError> {
        let job = settings.clone();
        let opened = std::thread::spawn(move || Self::open_print(doc, &job))
            .join()
            .expect("the thread of the printer")?;
        self.print_start(id, doc, settings, opened)
    }
}

impl PdfiumBackend {
    /// Drops the caches PDFium built up for `doc` by opening it again, once the process memory
    /// grew by the limit since the last open and the document touched enough pages. Skipped while
    /// a print job uses the document. A reopen that finds a different file (replaced on disk
    /// meanwhile) or fails keeps the old document; the baseline is reset either way, so a failing
    /// reopen is not retried on every page.
    /// A document being edited is reopened from its session (the file with the changes of its
    /// session), whatever happened to the file on disk.
    fn trim_caches(&mut self, doc: DocId, page: usize) {
        let Some(source) = self.sources.get_mut(&doc) else {
            return;
        };
        source.touched.insert(page);
        if source.touched.len() < self.min_pages {
            return;
        }
        let Some(now) = process_memory() else { return };
        if now.saturating_sub(source.baseline) < self.cache_limit {
            return;
        }
        #[cfg(windows)]
        if self.prints.values().any(|p| p.doc == doc) {
            return;
        }
        source.touched.clear();
        source.baseline = now;
        if self.edits.contains_key(&doc) {
            self.reopen_edited(doc);
            return;
        }
        let Some(source) = self.sources.get(&doc) else {
            return;
        };
        let Ok(document) = self
            .pdfium
            .load_pdf_from_file(&source.path, source.password.as_deref())
        else {
            return;
        };
        if document.pages().len() as usize != source.pages
            || file_stamp(&source.path) != source.stamp
        {
            return;
        }
        #[cfg(test)]
        {
            self.reopens += 1;
        }
        self.docs.insert(doc, document); // drops the old one and its caches
        if let Some(source) = self.sources.get_mut(&doc) {
            source.baseline = process_memory().unwrap_or(now);
        }
    }
}

/// The tests that load the real library run one at a time: PDFium is single-threaded (the program
/// calls it from one worker), `cargo test` runs tests on several threads.
#[cfg(test)]
pub(crate) fn lock_engine() -> std::sync::MutexGuard<'static, ()> {
    static ENGINE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ENGINE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the NUL-terminated name of `/Direction` is `R2L`.
fn is_right_to_left(name: &[u8]) -> bool {
    name.split(|&b| b == 0).next() == Some(b"R2L")
}

/// The labels of the pages of `document` as the user interface shows them (#80): none when no
/// page has a label of its own.
pub(crate) fn page_labels(document: &PdfDocument) -> Vec<String> {
    let count = document.pages().len() as u32;
    crate::pagelabels::worth_showing((0..count).map(|i| document.page_label(i)).collect())
}

#[cfg(test)]
#[path = "pdfium_ocr_tests.rs"]
mod ocr_tests;

#[cfg(test)]
#[path = "pdfium_turn_tests.rs"]
mod turn_tests;

#[cfg(test)]
#[path = "pdfium_imagepdf_tests.rs"]
mod imagepdf_tests;

#[cfg(test)]
#[path = "pdfium_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "pdfium_print_tests.rs"]
mod print_tests;

#[cfg(test)]
#[path = "pdfium_reopen_tests.rs"]
mod reopen_tests;

#[cfg(test)]
#[path = "pdfium_dark_tests.rs"]
mod dark_tests;

#[cfg(test)]
#[path = "pdfium_dark_picture_tests.rs"]
mod dark_picture_tests;

#[cfg(test)]
#[path = "pdfium_dark_strips_tests.rs"]
mod dark_strips_tests;

#[cfg(test)]
#[path = "pdfium_dark_ink_tests.rs"]
mod dark_ink_tests;

#[cfg(test)]
#[path = "pdfium_dark_real_tests.rs"]
mod dark_real_tests;

#[cfg(test)]
#[path = "pdfium_links_tests.rs"]
mod links_tests;
