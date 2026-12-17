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
    PageSize, PdfBackend, PdfError, RenderSpec,
    dark::{self, Dark},
    edit::{self, EditError, EditInfo, EditOp, Edited, Snapshot, Stamp, file_stamp},
    fileinfo,
    links::{LinkTarget, MAX_PAGE_LINKS, PageLink},
    pictures::{self, PictureCache},
    text::{MAX_PAGE_CHARS, PageText, TextChar, TextDir, TextRect},
};

#[path = "pdfium_edit.rs"]
mod editing;
#[path = "pdfium_styles.rs"]
mod page_styles;

/// Page points are converted to device units of 1/64 point to keep the precision of PDFium's
/// integer coordinate conversion.
const TEXT_SCALE: f32 = 64.0;

pub struct PdfiumBackend {
    pdfium: &'static Pdfium,
    docs: HashMap<DocId, PdfDocument<'static>>,
    /// How to reopen each document (see [`CACHE_LIMIT`]).
    sources: HashMap<DocId, Source>,
    /// The documents with an edit session (#12); they are shown from memory.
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
                    return Ok(Self::with(pdfium));
                }
                Err(e) => last = format!("{}: {e}", path.display()),
            }
        }
        let name = Pdfium::pdfium_platform_library_name();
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

/// The entry of the outline for a bookmark: the page it points to (its own destination, else the
/// destination of a "go to" action) with the place and zoom of the destination (#94); `None` for
/// anything that is not a page of this document, `kept` for an action of another kind.
fn bookmark_item(
    bookmark: &PdfBookmark<'_>,
    document: &PdfDocument<'_>,
    page_count: usize,
    children: Vec<OutlineItem>,
) -> OutlineItem {
    let action = bookmark.action();
    let local = matches!(action, None | Some(PdfAction::LocalDestination(_)));
    let dest = bookmark.destination().or_else(|| {
        action
            .as_ref()
            .and_then(|a| a.as_local_destination_action())
            .and_then(|a| a.destination().ok())
    });
    let mut item = OutlineItem {
        title: bookmark.title().unwrap_or_default(),
        kept: !local,
        children,
        ..OutlineItem::default()
    };
    if local
        && let Some(LinkTarget::Page { page, at, zoom }) =
            dest.and_then(|d| dest_target(&d, document, page_count))
    {
        item.page = Some(page);
        item.top = at.and_then(|(_, y)| y);
        item.zoom = zoom;
    }
    item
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

/// A point of the user space of `page` in view coordinates (points, top left of the rotated page,
/// y down): PDFium's page -> device conversion at 1/64 pt, as for the text.
fn to_view(page: &PdfPage<'_>, x: PdfPoints, y: PdfPoints) -> Option<(f32, f32)> {
    let config = PdfRenderConfig::new().set_target_size(
        (page.width().value * TEXT_SCALE).round() as i32,
        (page.height().value * TEXT_SCALE).round() as i32,
    );
    page.points_to_pixels(x, y, &config)
        .ok()
        .map(|(px, py)| (px as f32 / TEXT_SCALE, py as f32 / TEXT_SCALE))
}

/// Where a link leads (#93): a destination in the document (`/Dest`, named destinations resolved
/// by PDFium, a GoTo action), a web address or another file. Everything else (JavaScript, named
/// actions, a page that does not exist) is `Unsupported`. The action decides first: PDFium also
/// reports the `/D` of a GoToR action as a destination, which is a page of the *other* file.
fn link_target(link: &PdfLink<'_>, document: &PdfDocument<'_>, page_count: usize) -> LinkTarget {
    let action = link.action();
    if matches!(action, None | Some(PdfAction::LocalDestination(_))) {
        let dest = link.destination().or_else(|| {
            action
                .as_ref()
                .and_then(|a| a.as_local_destination_action())
                .and_then(|a| a.destination().ok())
        });
        return dest
            .and_then(|dest| dest_target(&dest, document, page_count))
            .unwrap_or(LinkTarget::Unsupported);
    }
    match action {
        Some(PdfAction::Uri(uri)) => uri.uri().map_or(LinkTarget::Unsupported, LinkTarget::Uri),
        Some(PdfAction::Launch(launch)) => launch
            .file_path()
            .map_or(LinkTarget::Unsupported, |path| LinkTarget::File { path }),
        Some(PdfAction::RemoteDestination(remote)) => remote
            .file_path()
            .map_or(LinkTarget::Unsupported, |path| LinkTarget::File { path }),
        _ => LinkTarget::Unsupported,
    }
}

/// The page of a destination and, for `/XYZ`, `/FitH`, `/FitV`, the point to show at the top left
/// (converted on the target page; a coordinate the destination leaves out stays `None`).
fn dest_target(
    dest: &PdfDestination<'_>,
    document: &PdfDocument<'_>,
    page_count: usize,
) -> Option<LinkTarget> {
    let index = usize::try_from(dest.page_index().ok()?).ok()?;
    if index >= page_count {
        return None;
    }
    let (ux, uy, zoom) = match dest.view_settings().ok() {
        Some(PdfDestinationViewSettings::SpecificCoordinatesAndZoom(x, y, z)) => {
            (x, y, z.filter(|z| z.is_finite() && *z > 0.0))
        }
        Some(PdfDestinationViewSettings::FitPageHorizontallyToWindow(y)) => (None, y, None),
        Some(PdfDestinationViewSettings::FitPageVerticallyToWindow(x)) => (x, None, None),
        _ => (None, None, None),
    };
    let mut at = None;
    if ux.is_some() || uy.is_some() {
        let page = document.pages().get(i32::try_from(index).ok()?).ok()?;
        let (vx, vy) = to_view(
            &page,
            ux.unwrap_or(PdfPoints::ZERO),
            uy.unwrap_or(page.height()),
        )?;
        // On a page turned by a quarter the user x runs down the view.
        let sideways = matches!(
            page.rotation(),
            Ok(PdfPageRenderRotation::Degrees90 | PdfPageRenderRotation::Degrees270)
        );
        let (x_known, y_known) = if sideways {
            (uy.is_some(), ux.is_some())
        } else {
            (ux.is_some(), uy.is_some())
        };
        at = Some((x_known.then_some(vx), y_known.then_some(vy)));
    }
    Some(LinkTarget::Page {
        page: index,
        at,
        zoom,
    })
}

/// Reads one level of the outline and, below each entry, its children. The tree is walked with
/// explicit `first_child` / `next_sibling` steps and one shared `budget`, so a cycle in a damaged
/// file ends after `MAX_OUTLINE_ITEMS` entries instead of running for ever.
fn read_outline_level(
    first: Option<PdfBookmark<'_>>,
    document: &PdfDocument<'_>,
    page_count: usize,
    depth: usize,
    budget: &mut usize,
) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut node = first;
    while let Some(bookmark) = node {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let children = if depth + 1 < MAX_OUTLINE_DEPTH {
            read_outline_level(
                bookmark.first_child(),
                document,
                page_count,
                depth + 1,
                budget,
            )
        } else {
            Vec::new()
        };
        items.push(bookmark_item(&bookmark, document, page_count, children));
        node = bookmark.next_sibling();
    }
    items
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
        let labels = page_labels(&document);
        let (may_print, may_copy) = (
            document.permissions().print_bit(),
            document.permissions().copy_bit(),
        );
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
            may_print,
            may_copy,
            labels,
            title,
            right_to_left,
        })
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
            let keep = if spec.dark == Dark::KeepImages {
                let boxes = self
                    .pictures
                    .get_or_walk(spec.doc, spec.page, || pictures::picture_boxes(&page));
                pictures::tile_rects(&page, spec, boxes)
            } else {
                Vec::new()
            };
            dark::invert_lightness(&mut rgba, t.w, &keep);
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
        let text = self.read_page_text(doc, page);
        self.trim_caches(doc, page);
        text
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
        // shown from memory, so it is made from memory again.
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
    fn read_page_text(&self, doc: DocId, page: usize) -> Result<PageText, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let page = document
            .pages()
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let text = page.text().map_err(|e| PdfError::Failed(e.to_string()))?;
        // The boxes are in the (unrotated) user space of the page; PDFium's own page -> device
        // conversion applies the rotation and the page box, and gives the top-left, y-down space.
        let config = PdfRenderConfig::new().set_target_size(
            (page.width().value * TEXT_SCALE).round() as i32,
            (page.height().value * TEXT_SCALE).round() as i32,
        );
        let device = |x: PdfPoints, y: PdfPoints| {
            page.points_to_pixels(x, y, &config)
                .ok()
                .map(|(px, py)| (px as f32 / TEXT_SCALE, py as f32 / TEXT_SCALE))
        };
        // How far the page is shown turned clockwise: a glyph's angle is in its user space.
        let rotate = match page.rotation() {
            Ok(PdfPageRenderRotation::Degrees90) => 90,
            Ok(PdfPageRenderRotation::Degrees180) => 180,
            Ok(PdfPageRenderRotation::Degrees270) => 270,
            _ => 0,
        };
        let mut chars = Vec::new();
        for c in text.chars().iter().take(MAX_PAGE_CHARS) {
            let ch = c.unicode_char().unwrap_or(char::REPLACEMENT_CHARACTER);
            let rect = c
                .loose_bounds()
                .ok()
                .and_then(|b| {
                    let (ax, ay) = device(b.left(), b.bottom())?;
                    let (bx, by) = device(b.right(), b.top())?;
                    Some(TextRect {
                        x0: ax.min(bx),
                        y0: ay.min(by),
                        x1: ax.max(bx),
                        y1: ay.max(by),
                    })
                })
                .unwrap_or_default();
            let dir = c
                .angle_degrees()
                .map_or(TextDir::Right, |a| TextDir::from_angle(a, rotate));
            chars.push(TextChar { ch, rect, dir });
        }
        Ok(PageText { chars })
    }

    /// The links of a page (#93): their areas through the same page -> device conversion as the
    /// text, so rotation and the page box are handled alike; a destination point is converted on
    /// its own page.
    fn read_page_links(&self, doc: DocId, page: usize) -> Result<Vec<PageLink>, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let pages = document.pages();
        let page_count = usize::try_from(pages.len()).unwrap_or(0);
        let page = pages
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let mut out = Vec::new();
        for link in page.links().iter().take(MAX_PAGE_LINKS) {
            let Some(rect) = link.rect().ok().and_then(|b| {
                let (ax, ay) = to_view(&page, b.left(), b.bottom())?;
                let (bx, by) = to_view(&page, b.right(), b.top())?;
                Some(TextRect {
                    x0: ax.min(bx),
                    y0: ay.min(by),
                    x1: ax.max(bx),
                    y1: ay.max(by),
                })
            }) else {
                continue;
            };
            let target = link_target(&link, document, page_count);
            out.push(PageLink { rect, target });
        }
        Ok(out)
    }

    /// Drops the caches PDFium built up for `doc` by opening it again, once the process memory
    /// grew by the limit since the last open and the document touched enough pages. Skipped while
    /// a print job uses the document. A reopen that finds a different file (replaced on disk
    /// meanwhile) or fails keeps the old document; the baseline is reset either way, so a failing
    /// reopen is not retried on every page.
    /// A document being edited is reopened from memory (the file with the changes of its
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

/// The labels of the pages of `document` as the user interface shows them (#80): none when no
/// page has a label of its own.
/// Whether the NUL-terminated name of `/Direction` is `R2L`.
fn is_right_to_left(name: &[u8]) -> bool {
    name.split(|&b| b == 0).next() == Some(b"R2L")
}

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
mod tests {
    use super::*;
    use crate::pdf::Tile;

    /// Page 1: 200 x 100, left half red. Page 2: the same page rotated by 90 degrees.
    const MINIMAL_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>endobj
4 0 obj<</Length 36>>stream
1 0 0 rg 0 0 100 100 re f
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Rotate 90/Contents 4 0 R>>endobj
trailer<</Root 1 0 R/Size 6>>
%%EOF
";

    /// A one-page file encrypted with the standard handler (RC4 40 bit); the user password is
    /// "secret", the owner password "owner". The page has no content, so only the /O and /U
    /// strings are encrypted.
    const ENCRYPTED_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
4 0 obj<</Filter/Standard/V 1/R 2/P -4
/O<92FE0F4454AD4C9644693F33C07CB54F587DCE1E2682FE9ECEA6107A1EF630DD>
/U<A2D98DD93474875EC95C60445C51FE1DF35FFAAC7DA1BACA629058B1C08A8E39>>>endobj
trailer<</Root 1 0 R/Size 5/Encrypt 4 0 R/ID[<000102030405060708090A0B0C0D0E0F><000102030405060708090A0B0C0D0E0F>]>>
%%EOF
";

    /// A form with an `/AcroForm /XFA` entry (#79); PDFium rebuilds the missing cross-reference table.
    const XFA_PDF: &str = "%PDF-1.7
1 0 obj<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[]/XFA[(template) 5 0 R]>>>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]>>endobj
5 0 obj<</Length 6>>stream
<xdp/>
endstream endobj
trailer<</Root 1 0 R/Size 6>>
%%EOF
";

    /// Needs `pdfium.dll` (skipped without it): an XFA form is recognised, a plain file is not.
    #[test]
    fn xfa_form_is_recognised() {
        let _engine = lock_engine();
        let mut backend = match PdfiumBackend::load() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("skipped, no PDFium: {e}");
                return;
            }
        };
        let xfa = write_temp("xfa", XFA_PDF);
        assert!(backend.open(1, &xfa, None).unwrap().xfa);
        let plain = write_temp("plain-xfa", MINIMAL_PDF);
        assert!(!backend.open(2, &plain, None).unwrap().xfa);
    }

    /// Needs `pdfium.dll` (skipped without it): PDFium reads what #19 writes - the passwords of an
    /// AES-256 file (also with diacritics), restrictions without a password (annotations forbidden), and a file without
    /// security after Remove.
    #[test]
    fn pdfium_reads_the_security_that_was_set() {
        use crate::pdf::edit::{NewSecurity, Security, SecurityChange, clean_with};
        use lopdf::{Document, Permissions, dictionary};
        let _engine = lock_engine();
        let mut backend = match PdfiumBackend::load() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("skipped, no PDFium: {e}");
                return;
            }
        };
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        });
        doc.objects.insert(
            pages,
            dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into(),
        );
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", root);
        let mut plain = Vec::new();
        doc.save_to(&mut plain).unwrap();
        let security = |current: &str, new: Option<(&str, &str, Permissions)>| {
            Security::Change(SecurityChange {
                current_owner: current.into(),
                new: new.map(|(open, owner, permissions)| NewSecurity {
                    open: open.into(),
                    owner: owner.into(),
                    permissions,
                }),
            })
        };
        let make = |name: &str, bytes: &[u8]| {
            let path = TempPdf::new(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        // Passwords to open.
        let locked = clean_with(
            &plain,
            None,
            None,
            &security("", Some(("heslo-ščť", "majiteľ", Permissions::all()))),
        )
        .unwrap()
        .bytes;
        let path = make("sec-locked", &locked);
        assert_eq!(
            backend.open(1, &path, None).unwrap_err(),
            PdfError::Password
        );
        assert_eq!(
            backend.open(2, &path, Some("zle")).unwrap_err(),
            PdfError::Password
        );
        assert_eq!(
            backend
                .open(3, &path, Some("heslo-ščť"))
                .unwrap()
                .pages
                .len(),
            1
        );
        assert_eq!(
            backend.open(4, &path, Some("majiteľ")).unwrap().pages.len(),
            1
        );
        // Restrictions only: opens without a password, copying is forbidden.
        let restricted = clean_with(
            &plain,
            None,
            None,
            &security(
                "",
                Some(("", "majitel", Permissions::all() - Permissions::ANNOTABLE)),
            ),
        )
        .unwrap()
        .bytes;
        let path = make("sec-restricted", &restricted);
        backend.open(5, &path, None).unwrap();
        let permissions = backend.docs.get(&5).unwrap().permissions();
        assert!(!permissions.annotation_bit());
        assert!(permissions.assemble_bit());
        // Remove: no password, no restriction.
        let opened = clean_with(&restricted, None, None, &security("majitel", None))
            .unwrap()
            .bytes;
        let path = make("sec-removed", &opened);
        backend.open(6, &path, None).unwrap();
        let permissions = backend.docs.get(&6).unwrap().permissions();
        assert!(permissions.annotation_bit());
        // Printing and copying (#81), also with AES-256: allowed by default, forbidden when
        // switched off, everything allowed again with the owner password.
        let no_print_copy = clean_with(
            &plain,
            None,
            None,
            &security(
                "",
                Some((
                    "",
                    "majitel",
                    Permissions::all() - Permissions::PRINTABLE - Permissions::COPYABLE,
                )),
            ),
        )
        .unwrap()
        .bytes;
        let path = make("sec-no-print", &no_print_copy);
        let info = backend.open(7, &path, None).unwrap();
        assert!(!info.may_print && !info.may_copy);
        let info = backend.open(8, &path, Some("majitel")).unwrap();
        assert!(info.may_print && info.may_copy);
        let info = backend.open(9, &make("sec-plain", &plain), None).unwrap();
        assert!(info.may_print && info.may_copy);
    }

    /// Needs `pdfium.dll` (skipped without it): no password and a wrong one are reported as
    /// `PdfError::Password`, the right one (user or owner) opens the file.
    #[test]
    fn encrypted_file_needs_its_password() {
        let _engine = lock_engine();
        let path = write_temp("enc", ENCRYPTED_PDF);
        let mut backend = match PdfiumBackend::load() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("skipped, no PDFium: {e}");
                return;
            }
        };
        assert_eq!(
            backend.open(1, &path, None).unwrap_err(),
            PdfError::Password
        );
        assert_eq!(
            backend.open(2, &path, Some("wrong")).unwrap_err(),
            PdfError::Password
        );
        assert_eq!(
            backend.open(3, &path, Some("secret")).unwrap().pages.len(),
            1
        );
        assert_eq!(
            backend.open(4, &path, Some("owner")).unwrap().pages.len(),
            1
        );
    }

    /// The whole print path into a file through the "Microsoft Print to PDF" driver: two pages in,
    /// two pages out, the red half of the page really drawn. Needs `pdfium.dll` and that driver
    /// (a Windows feature); skipped where either is missing.
    #[cfg(windows)]
    #[test]
    fn prints_into_a_pdf_through_the_print_driver() {
        use crate::print::{PrintSettings, Scaling};
        const DRIVER: &str = "Microsoft Print to PDF";
        let _engine = lock_engine();
        let path = write_temp("print-in", MINIMAL_PDF);
        let out = TempPdf::new("print-out");
        let aborted = TempPdf::new("print-abort");
        let mut backend = match PdfiumBackend::load() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("skipped, no PDFium: {e}");
                return;
            }
        };
        if !crate::pdf::winprint::list_printers()
            .iter()
            .any(|p| p == DRIVER)
        {
            eprintln!("skipped, no {DRIVER}");
            return;
        }
        backend.open(1, &path, None).unwrap();
        let settings = PrintSettings {
            printer: DRIVER.into(),
            devmode: Vec::new(),
            scaling: Scaling::Fit,
            annotations: true,
            auto_rotate: true,
            job_name: "MM PdfEdit test".into(),
            output: Some(out.to_path_buf()),
        };
        backend.print_start_threaded(7, 1, &settings).unwrap();
        backend.print_page(7, 0).unwrap();
        backend.print_page(7, 1).unwrap();
        backend.print_end(7).unwrap();
        assert!(backend.prints.is_empty());
        let info = backend.open(2, &out, None).unwrap();
        assert_eq!(info.pages.len(), 2);
        let (w, h) = (
            info.pages[0].width as u32 / 4,
            info.pages[0].height as u32 / 4,
        );
        let spec = RenderSpec {
            doc: 2,
            page: 0,
            width: w,
            height: h,
            tile: Tile { x: 0, y: 0, w, h },
            dark: Default::default(),
            revision: 0,
            turn: crate::pageview::Turn::R0,
        };
        let bitmap = backend.render(&spec).unwrap();
        let red = bitmap
            .rgba
            .chunks(4)
            .filter(|p| p[0] > 200 && p[1] < 80 && p[2] < 80)
            .count();
        assert!(
            red > 100,
            "the red half of the page was not printed ({red} red pixels)"
        );
        // An aborted job leaves nothing behind and no file.
        let settings = PrintSettings {
            output: Some(aborted.to_path_buf()),
            ..settings
        };
        backend.print_start_threaded(8, 1, &settings).unwrap();
        backend.print_page(8, 0).unwrap();
        backend.print_abort(8);
        assert!(backend.prints.is_empty());
    }

    /// A form field prints with and without "Print annotations" (#41); a comment only with it. A
    /// black text field and a yellow highlight are printed through "Microsoft Print to PDF" and the
    /// result is looked at. Skipped without the driver or `pdfium.dll`.
    #[cfg(windows)]
    #[test]
    fn form_fields_print_without_the_comments() {
        use crate::print::{PrintSettings, Scaling};
        const DRIVER: &str = "Microsoft Print to PDF";
        const FORM: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[5 0 R]>>>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Annots[5 0 R 7 0 R]>>endobj
5 0 obj<</Type/Annot/Subtype/Widget/FT/Tx/T(a)/V(x)/F 4/Rect[10 10 90 90]/AP<</N 6 0 R>>>>endobj
6 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 80 80]/Length 24>>stream
0 0 0 rg 0 0 80 80 re f
endstream
endobj
7 0 obj<</Type/Annot/Subtype/Highlight/F 4/Rect[110 10 190 90]/QuadPoints[110 90 190 90 110 10 190 10]/C[1 1 0]/AP<</N 8 0 R>>>>endobj
8 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 80 80]/Length 24>>stream
1 1 0 rg 0 0 80 80 re f
endstream
endobj
trailer<</Root 1 0 R/Size 9>>
";
        let _engine = lock_engine();
        let path = write_temp("print-form-in", FORM);
        let Ok(mut backend) = PdfiumBackend::load() else {
            return;
        };
        if !crate::pdf::winprint::list_printers()
            .iter()
            .any(|p| p == DRIVER)
        {
            eprintln!("skipped, no {DRIVER}");
            return;
        }
        backend.open(1, &path, None).unwrap();
        for (annotations, comment) in [(true, true), (false, false)] {
            let out = TempPdf::new(&format!("print-form-out-{annotations}"));
            let settings = PrintSettings {
                printer: DRIVER.into(),
                devmode: Vec::new(),
                scaling: Scaling::Fit,
                annotations,
                auto_rotate: true,
                job_name: "MM PdfEdit test".into(),
                output: Some(out.to_path_buf()),
            };
            backend.print_start_threaded(9, 1, &settings).unwrap();
            backend.print_page(9, 0).unwrap();
            backend.print_end(9).unwrap();
            assert!(backend.print_copies.is_empty());
            let info = backend.open(2, &out, None).unwrap();
            let (w, h) = (
                info.pages[0].width as u32 / 4,
                info.pages[0].height as u32 / 4,
            );
            let spec = RenderSpec {
                doc: 2,
                page: 0,
                width: w,
                height: h,
                tile: Tile { x: 0, y: 0, w, h },
                dark: Default::default(),
                revision: 0,
                turn: crate::pageview::Turn::R0,
            };
            let bitmap = backend.render(&spec).unwrap();
            let count =
                |keep: &dyn Fn(&[u8]) -> bool| bitmap.rgba.chunks(4).filter(|p| keep(p)).count();
            let black = count(&|p| p[0] < 60 && p[1] < 60 && p[2] < 60);
            let yellow = count(&|p| p[0] > 200 && p[1] > 200 && p[2] < 80);
            assert!(black > 100, "annotations {annotations}: no field ({black})");
            assert_eq!(
                yellow > 100,
                comment,
                "annotations {annotations}: {yellow} yellow"
            );
            backend.close(2);
        }
    }

    /// The `DEVMODE` path: the driver's defaults are changed to landscape (`dmOrientation`), sent
    /// back through the driver (the `DM_IN_BUFFER` round trip of the property box, without the
    /// box) and used for the device context; the printed page is wider than high although the
    /// source page is portrait and scaling is "actual size". Skipped without the driver / PDFium.
    #[cfg(windows)]
    #[test]
    fn prints_with_a_devmode_from_the_driver() {
        use crate::print::{PrintSettings, Scaling};
        const DRIVER: &str = "Microsoft Print to PDF";
        let _engine = lock_engine();
        let path = write_temp("print-devmode-in", MINIMAL_PDF);
        let out = TempPdf::new("print-devmode");
        let Ok(mut backend) = PdfiumBackend::load() else {
            return;
        };
        if !crate::pdf::winprint::list_printers()
            .iter()
            .any(|p| p == DRIVER)
        {
            return;
        }
        let defaults = crate::pdf::winprint::printer_properties(DRIVER, &[], false)
            .expect("the driver returns its default DEVMODE");
        let mut devmode = defaults.clone();
        // DEVMODEW: dmFields (u32) at 72, dmOrientation (i16) at 76; DM_ORIENTATION = 1.
        devmode[72] |= 1;
        devmode[76..78].copy_from_slice(&2i16.to_le_bytes());
        let devmode = crate::pdf::winprint::printer_properties(DRIVER, &devmode, false)
            .expect("the driver accepts the changed DEVMODE");
        assert_eq!(i16::from_le_bytes([devmode[76], devmode[77]]), 2);
        backend.open(1, &path, None).unwrap();
        let settings = PrintSettings {
            printer: DRIVER.into(),
            devmode,
            scaling: Scaling::Actual,
            annotations: true,
            auto_rotate: false,
            job_name: "MM PdfEdit devmode test".into(),
            output: Some(out.to_path_buf()),
        };
        backend.print_start_threaded(9, 1, &settings).unwrap();
        // Page 2 of the sample file is the landscape page turned by 90 degrees: portrait.
        backend.print_page(9, 1).unwrap();
        backend.print_end(9).unwrap();
        let info = backend.open(2, &out, None).unwrap();
        let page = info.pages[0];
        assert!(
            page.width > page.height,
            "landscape was not applied: {page:?}"
        );
    }

    /// Needs `pdfium.dll`: skipped (with a note) where the library is not available, e.g. on CI.
    /// A scan-like file: `n` pages, each with its own 1700 x 2200 grey picture (run-length coded).
    fn scan_pdf(n: usize) -> Vec<u8> {
        let (w, h) = (1700usize, 2200usize);
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        let mut obj = |out: &mut Vec<u8>, body: Vec<u8>| {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
            out.extend_from_slice(&body);
            out.extend_from_slice(b"\nendobj\n");
        };
        let kids: String = (0..n).map(|i| format!("{} 0 R ", 3 + i * 3)).collect();
        obj(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
        obj(
            &mut out,
            format!("<< /Type /Pages /Kids [{kids}] /Count {n} >>").into_bytes(),
        );
        for i in 0..n {
            let page = 3 + i * 3;
            obj(
                &mut out,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 780] /Contents {} 0 R \
                     /Resources << /XObject << /Im {} 0 R >> >> >>",
                    page + 1,
                    page + 2
                )
                .into_bytes(),
            );
            let content = b"q 600 0 0 780 0 0 cm /Im Do Q".to_vec();
            let mut c = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
            c.extend_from_slice(&content);
            c.extend_from_slice(b"\nendstream");
            obj(&mut out, c);
            let mut data = Vec::new();
            for y in 0..h {
                for run in 0..w.div_ceil(128) {
                    let len = (w - run * 128).min(128);
                    data.push((257 - len) as u8);
                    data.push(((i * 7 + y / 40 * 3 + run * 13) % 256) as u8);
                }
            }
            let mut c = format!(
                "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /RunLengthDecode /Length {} >>\nstream\n",
                data.len()
            )
            .replace("\\n", "\n")
            .into_bytes();
            c.extend_from_slice(&data);
            c.extend_from_slice(b"\nendstream");
            obj(&mut out, c);
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
        );
        for o in &offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                offsets.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    /// Measurement for issue #26 (run by hand): `PROBE_LIMIT_MB=0` leaves the trimming off, any
    /// other value sets the limit. `cargo test probe_cache -- --ignored --nocapture` (a release run needs `pdfium.dll`
    /// copied into `target/release/deps`).
    #[test]
    #[ignore]
    fn probe_cache_growth() {
        let _engine = lock_engine();
        let path = TempPdf::new("probe-scan");
        let mut backend = PdfiumBackend::load().expect("PDFium");
        let limit_mb: u64 = std::env::var("PROBE_LIMIT_MB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        backend.cache_limit = if limit_mb == 0 {
            u64::MAX
        } else {
            limit_mb << 20
        };
        let pages = 400;
        std::fs::write(&path, scan_pdf(pages)).unwrap();
        let mb = |b: u64| b as f64 / 1048576.0;
        println!(
            "file {:.0} MB, limit {limit_mb} MB",
            mb(path.metadata().unwrap().len())
        );
        let t0 = std::time::Instant::now();
        backend.open(1, &path, None).unwrap();
        println!(
            "open {:?}, memory {:.0} MB",
            t0.elapsed(),
            mb(process_memory().unwrap())
        );
        let mut slowest = std::time::Duration::ZERO;
        for p in 0..pages {
            let spec = RenderSpec {
                doc: 1,
                page: p,
                width: 1200,
                height: 1560,
                tile: Tile {
                    x: 0,
                    y: 0,
                    w: 1200,
                    h: 1560,
                },
                dark: Default::default(),
                revision: 0,
                turn: crate::pageview::Turn::R0,
            };
            let t = std::time::Instant::now();
            let bmp = backend.render(&spec).unwrap();
            slowest = slowest.max(t.elapsed());
            // The picture is not blank and the page is the one asked for.
            assert!(bmp.rgba.chunks(4).any(|px| px[0] != 255));
            if p % 25 == 24 {
                println!(
                    "page {:3}: memory {:.0} MB, reopens {}",
                    p + 1,
                    mb(process_memory().unwrap()),
                    backend.reopens
                );
            }
        }
        println!("slowest render {slowest:?}");
        let t = std::time::Instant::now();
        let _ = backend.pdfium.load_pdf_from_file(&path, None).unwrap();
        println!("one load_pdf_from_file: {:?}", t.elapsed());
    }

    #[test]
    fn keeps_the_document_when_the_file_changed_on_disk() {
        let _engine = lock_engine();
        let path = TempPdf::new("swap");
        let other = TempPdf::new("swap-new");
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        std::fs::write(&path, scan_pdf(2)).unwrap();
        backend.open(1, &path, None).unwrap();
        backend.cache_limit = 0;
        backend.min_pages = 1;
        // Another program replaces the file by one with a different page count.
        std::fs::write(&other, scan_pdf(3)).unwrap();
        std::fs::rename(&other, &path).unwrap();
        let spec = RenderSpec {
            doc: 1,
            page: 1,
            width: 100,
            height: 130,
            tile: Tile {
                x: 0,
                y: 0,
                w: 100,
                h: 130,
            },
            dark: Default::default(),
            revision: 0,
            turn: crate::pageview::Turn::R0,
        };
        backend.render(&spec).unwrap();
        assert_eq!(backend.reopens, 0, "the old document is kept");
    }

    #[test]
    fn reopens_the_document_when_the_caches_grew() {
        let _engine = lock_engine();
        let path = write_temp("cache", MINIMAL_PDF);
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        backend.open(1, &path, None).unwrap();
        let spec = RenderSpec {
            doc: 1,
            page: 0,
            width: 200,
            height: 100,
            tile: Tile {
                x: 0,
                y: 0,
                w: 200,
                h: 100,
            },
            dark: Default::default(),
            revision: 0,
            turn: crate::pageview::Turn::R0,
        };
        // The normal limit is far away: nothing is reopened.
        backend.render(&spec).unwrap();
        assert_eq!(backend.reopens, 0);
        // A limit of zero reopens after every render (when the memory is measurable) and the
        // document keeps working.
        backend.cache_limit = 0;
        backend.min_pages = 1;
        for _ in 0..3 {
            let bmp = backend.render(&spec).unwrap();
            assert_eq!(&bmp.rgba[(50 * 200 + 50) * 4..][..4], [255, 0, 0, 255]);
        }
        if process_memory().is_some() {
            assert_eq!(backend.reopens, 3);
        }
    }

    /// #80: the labels of `/PageLabels` come with the document; a document without any (or with
    /// only the plain numbers) has none.
    #[test]
    fn direction_names() {
        assert!(is_right_to_left(b"R2L\0xx"));
        assert!(!is_right_to_left(b"L2R\0"));
        assert!(!is_right_to_left(b"\0"));
        assert!(!is_right_to_left(b"R2L2"));
    }

    #[test]
    fn the_reading_direction_comes_with_the_document() {
        const R2L: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/ViewerPreferences<</Direction/R2L>>>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
trailer<</Root 1 0 R/Size 4>>
";
        let _engine = lock_engine();
        let Ok(mut backend) = PdfiumBackend::load() else {
            return;
        };
        let book = write_temp("direction-r2l", R2L);
        assert!(backend.open(1, &book, None).unwrap().right_to_left);
        let plain = write_temp("direction-none", MINIMAL_PDF);
        assert!(!backend.open(2, &plain, None).unwrap().right_to_left);
    }

    #[test]
    fn page_labels_come_with_the_document() {
        const LABELLED: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/PageLabels<</Nums[0<</S/r>>2<</S/D/P(A-)>>]>>>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 4 0 R 5 0 R]/Count 3>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
4 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
trailer<</Root 1 0 R/Size 6>>
";
        let _engine = lock_engine();
        let Ok(mut backend) = PdfiumBackend::load() else {
            return;
        };
        let labelled = write_temp("labels", LABELLED);
        let info = backend.open(1, &labelled, None).unwrap();
        assert_eq!(info.labels, ["i", "ii", "A-1"]);
        let plain = write_temp("labels-none", MINIMAL_PDF);
        assert!(backend.open(2, &plain, None).unwrap().labels.is_empty());
    }

    /// Needs `pdfium.dll` (skipped without it): the file of an open document can be renamed
    /// (Windows does not rename a file that is open), the document is read from the new place and
    /// a target that exists is refused (#87).
    #[test]
    fn the_file_of_an_open_document_is_moved() {
        let _engine = lock_engine();
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        let from = write_temp("reloc-from", MINIMAL_PDF);
        let to = TempPdf::new("reloc-to");
        let other = write_temp("reloc-other", MINIMAL_PDF);
        backend.open(1, &from, None).unwrap();
        assert!(backend.relocate(1, &other).is_err());
        assert!(from.exists());
        let stamp = backend.relocate(1, &to).unwrap();
        assert_eq!(stamp, file_stamp(&to));
        assert!(!from.exists() && to.exists());
        // Still shown, now from the new file.
        let page = backend.outline(1).map(|o| o.len());
        assert_eq!(page, Ok(0));
        let props = backend.properties(1).unwrap();
        assert_eq!(props.file_size, Some(MINIMAL_PDF.len() as u64));
        assert_eq!(props.title, "");
        assert_eq!(backend.relocate(2, &from), Err(PdfError::NoSuchTarget));
    }

    #[test]
    fn open_and_render_a_minimal_file() {
        let _engine = lock_engine();
        let path = write_temp("test", MINIMAL_PDF);
        let mut backend = match PdfiumBackend::load() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("skipped, no PDFium: {e}");
                return;
            }
        };
        let info = backend.open(1, &path, None).unwrap();
        assert_eq!(info.pages.len(), 2);
        assert_eq!(
            info.pages[0],
            PageSize {
                width: 200.0,
                height: 100.0
            }
        );
        let whole = |doc, page, w, h| RenderSpec {
            doc,
            page,
            width: w,
            height: h,
            tile: Tile { x: 0, y: 0, w, h },
            dark: Default::default(),
            revision: 0,
            turn: crate::pageview::Turn::R0,
        };
        let bmp = backend.render(&whole(1, 0, 200, 100)).unwrap();
        assert_eq!((bmp.width, bmp.height), (200, 100));
        let px = |x: usize, y: usize| &bmp.rgba[(y * 200 + x) * 4..(y * 200 + x) * 4 + 4];
        assert_eq!(
            px(50, 50),
            [255, 0, 0, 255],
            "left half is red (RGBA order)"
        );
        assert_eq!(px(150, 50), [255, 255, 255, 255], "right half is white");
        // Night reading: white paper turns black, the red stays red.
        let night = backend
            .render(&RenderSpec {
                dark: Dark::Invert,
                ..whole(1, 0, 200, 100)
            })
            .unwrap();
        assert_eq!(&night.rgba[(50 * 200 + 50) * 4..][..4], [255, 0, 0, 255]);
        assert_eq!(&night.rgba[(50 * 200 + 150) * 4..][..4], [0, 0, 0, 255]);
        // The size is exactly what was asked for (the aspect ratio is not kept) ...
        let squashed = backend.render(&whole(1, 0, 200, 200)).unwrap();
        assert_eq!((squashed.width, squashed.height), (200, 200));
        // ... a tile is the same part of the picture as in the whole page ...
        let tile = Tile {
            x: 80,
            y: 10,
            w: 50,
            h: 40,
        };
        let part = backend
            .render(&RenderSpec {
                tile,
                ..whole(1, 0, 200, 100)
            })
            .unwrap();
        assert_eq!((part.width, part.height), (50, 40));
        for y in 0..40usize {
            for x in 0..50usize {
                assert_eq!(
                    part.rgba[(y * 50 + x) * 4..(y * 50 + x) * 4 + 4],
                    bmp.rgba[((y + 10) * 200 + x + 80) * 4..((y + 10) * 200 + x + 80) * 4 + 4],
                    "tile pixel ({x}, {y})"
                );
            }
        }
        // ... a tile outside the page is refused ...
        let outside = Tile {
            x: 180,
            y: 0,
            w: 50,
            h: 40,
        };
        assert!(
            backend
                .render(&RenderSpec {
                    tile: outside,
                    ..whole(1, 0, 200, 100)
                })
                .is_err()
        );
        // ... and a rotated page reports its size after the rotation.
        assert_eq!(
            info.pages[1],
            PageSize {
                width: 100.0,
                height: 200.0
            }
        );
        assert_eq!(
            backend.render(&whole(1, 5, 10, 10)),
            Err(PdfError::NoSuchTarget)
        );
        backend.close(1);
        assert_eq!(
            backend.render(&whole(1, 0, 10, 10)),
            Err(PdfError::NoSuchTarget)
        );
    }

    /// Two pages; "Chapter 1" (page 1, with the section "Section" on page 2) and "Chapter 2"
    /// (page 2, given by a go-to action instead of a destination).
    const OUTLINE_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/Outlines 6 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
6 0 obj<</Type/Outlines/First 7 0 R/Last 8 0 R/Count 3>>endobj
7 0 obj<</Title(Chapter 1)/Parent 6 0 R/Next 8 0 R/First 9 0 R/Last 9 0 R/Count 1/Dest[3 0 R/Fit]>>endobj
8 0 obj<</Title(Chapter 2)/Parent 6 0 R/Prev 7 0 R/A<</S/GoTo/D[5 0 R/Fit]>>>>endobj
9 0 obj<</Title(Section)/Parent 7 0 R/Dest[5 0 R/Fit]>>endobj
trailer<</Root 1 0 R/Size 10>>
%%EOF
";

    /// The same, but the first chapter is its own next sibling (a cycle).
    fn cyclic_outline_pdf() -> String {
        OUTLINE_PDF.replace("/Next 8 0 R/First", "/Next 7 0 R/First")
    }

    /// A file of a test in the temporary folder, removed when it goes out of scope, so a failing
    /// test leaves nothing behind either. Declare it **before** the backend: locals are dropped
    /// in reverse order, so the documents are closed by then.
    struct TempPdf(PathBuf);

    impl TempPdf {
        /// The path only; the test (or the code under test) creates the file.
        fn new(name: &str) -> Self {
            let file = format!("mmpdfedit-{name}-{}.pdf", std::process::id());
            let path = std::env::temp_dir().join(file);
            let _ = std::fs::remove_file(&path);
            Self(path)
        }
    }

    impl std::ops::Deref for TempPdf {
        type Target = std::path::Path;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl AsRef<std::path::Path> for TempPdf {
        fn as_ref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempPdf {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn write_temp(name: &str, text: &str) -> TempPdf {
        let path = TempPdf::new(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    /// A light pink picture on the left half of a 200 x 100 page; page 2 is the same rotated.
    const IMAGE_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R/Resources<</XObject<</Im0 6 0 R>>>>>>endobj
4 0 obj<</Length 33>>stream
q 100 0 0 100 0 0 cm /Im0 Do Q
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Rotate 90/Contents 4 0 R/Resources<</XObject<</Im0 6 0 R>>>>>>endobj
6 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/ASCIIHexDecode/Length 7>>stream
FFC8C8>
endstream
endobj
trailer<</Root 1 0 R/Size 7>>
%%EOF
";

    /// Needs `pdfium.dll` (skipped without it): with `KeepImages` the picture keeps its colour while
    /// the paper around it is inverted, also on a rotated page and in a tile that cuts the picture.
    #[test]
    fn dark_pages_keep_the_pictures() {
        let _engine = lock_engine();
        let path = write_temp("image", IMAGE_PDF);
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        backend.open(1, &path, None).unwrap();
        let render = |backend: &mut PdfiumBackend, page, (w, h), tile: Tile, dark| {
            backend
                .render(&RenderSpec {
                    doc: 1,
                    page,
                    width: w,
                    height: h,
                    tile,
                    dark,
                    revision: 0,
                    turn: crate::pageview::Turn::R0,
                })
                .unwrap()
        };
        let px =
            |b: &Bitmap, x: usize, y: usize| b.rgba[(y * b.width as usize + x) * 4..][..4].to_vec();
        let whole = |w, h| Tile { x: 0, y: 0, w, h };
        // Upright page: the picture is the left half.
        let kept = render(
            &mut backend,
            0,
            (200, 100),
            whole(200, 100),
            Dark::KeepImages,
        );
        assert_eq!(px(&kept, 50, 50), [255, 200, 200, 255], "picture kept");
        assert_eq!(px(&kept, 150, 50), [0, 0, 0, 255], "paper inverted");
        let all = render(&mut backend, 0, (200, 100), whole(200, 100), Dark::Invert);
        assert_ne!(
            px(&all, 50, 50),
            [255, 200, 200, 255],
            "Invert touches the picture"
        );
        // A tile that starts inside the picture and ends outside of it.
        let cut = Tile {
            x: 80,
            y: 10,
            w: 50,
            h: 40,
        };
        let part = render(&mut backend, 0, (200, 100), cut, Dark::KeepImages);
        assert_eq!(
            px(&part, 5, 5),
            [255, 200, 200, 255],
            "inside the picture (x 85)"
        );
        assert_eq!(
            px(&part, 40, 5),
            [0, 0, 0, 255],
            "outside the picture (x 120)"
        );
        // Rotated page (100 x 200): the picture is the upper half.
        let turned = render(
            &mut backend,
            1,
            (100, 200),
            whole(100, 200),
            Dark::KeepImages,
        );
        assert_eq!(
            px(&turned, 50, 50),
            [255, 200, 200, 255],
            "picture kept, rotated"
        );
        assert_eq!(
            px(&turned, 50, 150),
            [0, 0, 0, 255],
            "paper inverted, rotated"
        );
        // Two pages, rendered several times with the pictures kept: each was walked once (#35).
        assert_eq!(backend.pictures.walks, 2);
        // Another zoom uses the same boxes.
        let double = render(
            &mut backend,
            0,
            (400, 200),
            whole(400, 200),
            Dark::KeepImages,
        );
        assert_eq!(px(&double, 190, 100), [255, 200, 200, 255], "zoomed");
        assert_eq!(px(&double, 210, 100), [0, 0, 0, 255], "zoomed paper");
        assert_eq!(backend.pictures.walks, 2);
        // A closed document is forgotten.
        backend.close(1);
        backend.open(1, &path, None).unwrap();
        render(
            &mut backend,
            0,
            (200, 100),
            whole(200, 100),
            Dark::KeepImages,
        );
        assert_eq!(backend.pictures.walks, 3);
    }

    /// The picture of `IMAGE_PDF` (left half of a 200 x 100 page) inside two nested forms. Each of
    /// the five transforms on the way (the `cm` and the `/Matrix` at both levels, the `cm` of the
    /// picture) is needed to arrive there. Page 2 is rotated, page 3 turns the outer form by 90
    /// degrees (and still covers the left half).
    const FORM_IMAGE_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R 10 0 R]/Count 3>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R/Resources<</XObject<</A 7 0 R>>>>>>endobj
4 0 obj<</Length 24>>stream
q 5 0 0 5 0 0 cm /A Do Q
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Rotate 90/Contents 4 0 R/Resources<</XObject<</A 7 0 R>>>>>>endobj
6 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/ASCIIHexDecode/Length 7>>stream
FFC8C8>
endstream
endobj
7 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 40 40]/Matrix[1 0 0 1 -10 -10]/Resources<</XObject<</B 8 0 R>>>>/Length 23>>stream
q 2 0 0 2 0 0 cm /B Do Q
endstream
endobj
8 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 10 10]/Matrix[1 0 0 1 5 5]/Resources<</XObject<</Im0 6 0 R>>>>/Length 29>>stream
q 10 0 0 10 0 0 cm /Im0 Do Q
endstream
endobj
9 0 obj<</Length 28>>stream
q 0 5 -5 0 100 0 cm /A Do Q
endstream
endobj
10 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 9 0 R/Resources<</XObject<</A 7 0 R>>>>>>endobj
trailer<</Root 1 0 R/Size 11>>
%%EOF
";

    /// Needs `pdfium.dll` (skipped without it): a picture inside Form XObjects is kept too (#36).
    #[test]
    fn dark_pages_keep_the_pictures_inside_forms() {
        let _engine = lock_engine();
        let path = write_temp("form-image", FORM_IMAGE_PDF);
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        backend.open(1, &path, None).unwrap();
        let mut render = |page, width, height| {
            backend
                .render(&RenderSpec {
                    doc: 1,
                    page,
                    width,
                    height,
                    tile: Tile {
                        x: 0,
                        y: 0,
                        w: width,
                        h: height,
                    },
                    dark: Dark::KeepImages,
                    revision: 0,
                    turn: crate::pageview::Turn::R0,
                })
                .unwrap()
        };
        let px =
            |b: &Bitmap, x: usize, y: usize| b.rgba[(y * b.width as usize + x) * 4..][..4].to_vec();
        let pink = [255, 200, 200, 255];
        let black = [0, 0, 0, 255];
        for (page, what) in [(0, "nested forms"), (2, "turned form")] {
            let b = render(page, 200, 100);
            // All four corners of the picture and the paper right next to it.
            for (x, y) in [(2, 2), (97, 2), (2, 97), (97, 97)] {
                assert_eq!(px(&b, x, y), pink, "{what}: picture at {x},{y}");
            }
            assert_eq!(px(&b, 103, 50), black, "{what}: paper");
        }
        let turned = render(1, 100, 200);
        assert_eq!(px(&turned, 50, 50), pink, "rotated page: picture");
        assert_eq!(px(&turned, 50, 150), black, "rotated page: paper");
    }

    /// A 200 x 100 picture of which a clip path shows the left quarter (page 1), and the same inside
    /// a form whose `/BBox` is the left quarter (page 2) and one that a `/Matrix` moves 100 to the
    /// right (page 3).
    const CLIPPED_IMAGE_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R 10 0 R]/Count 3>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R/Resources<</XObject<</Im0 6 0 R>>>>>>endobj
4 0 obj<</Length 58>>stream
q 0 0 50 100 re W n 200 0 0 100 0 0 cm /Im0 Do Q
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 8 0 R/Resources<</XObject<</A 7 0 R>>>>>>endobj
6 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/ASCIIHexDecode/Length 7>>stream
FFC8C8>
endstream
endobj
7 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 50 100]/Resources<</XObject<</Im0 6 0 R>>>>/Length 33>>stream
q 200 0 0 100 0 0 cm /Im0 Do Q
endstream
endobj
8 0 obj<</Length 9>>stream
/A Do
endstream
endobj
9 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 50 100]/Matrix[1 0 0 1 100 0]/Resources<</XObject<</Im0 6 0 R>>>>/Length 33>>stream
q 200 0 0 100 0 0 cm /Im0 Do Q
endstream
endobj
10 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 11 0 R/Resources<</XObject<</A 9 0 R>>>>>>endobj
11 0 obj<</Length 9>>stream
/A Do
endstream
endobj
trailer<</Root 1 0 R/Size 12>>
%%EOF
";

    /// Needs `pdfium.dll` (skipped without it): only the visible part of a cropped picture keeps its
    /// colour, whether a clip path or the box of a form crops it (#51).
    #[test]
    fn dark_pages_keep_only_the_visible_part_of_a_cropped_picture() {
        let _engine = lock_engine();
        let path = write_temp("clipped", CLIPPED_IMAGE_PDF);
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        backend.open(1, &path, None).unwrap();
        let pink = [255, 200, 200, 255];
        let black = [0, 0, 0, 255];
        for (page, what) in [(0, "clip path"), (1, "form box")] {
            let b = backend
                .render(&RenderSpec {
                    doc: 1,
                    page,
                    width: 200,
                    height: 100,
                    tile: Tile {
                        x: 0,
                        y: 0,
                        w: 200,
                        h: 100,
                    },
                    dark: Dark::KeepImages,
                    revision: 0,
                    turn: crate::pageview::Turn::R0,
                })
                .unwrap();
            let px = |x: usize, y: usize| b.rgba[(y * 200 + x) * 4..][..4].to_vec();
            assert_eq!(px(25, 50), pink, "{what}: the visible part");
            assert_eq!(px(150, 50), black, "{what}: the hidden part is paper");
        }
        // The form is moved 100 to the right by its matrix: the picture shows at 100..150.
        let b = backend
            .render(&RenderSpec {
                doc: 1,
                page: 2,
                width: 200,
                height: 100,
                tile: Tile {
                    x: 0,
                    y: 0,
                    w: 200,
                    h: 100,
                },
                dark: Dark::KeepImages,
                revision: 0,
                turn: crate::pageview::Turn::R0,
            })
            .unwrap();
        let px = |x: usize, y: usize| b.rgba[(y * 200 + x) * 4..][..4].to_vec();
        assert_eq!(px(125, 50), pink, "moved form box: the visible part");
        assert_eq!(px(50, 50), black, "moved form box: left of it");
        assert_eq!(px(175, 50), black, "moved form box: right of it");
    }

    /// Needs `pdfium.dll` (skipped without it): the outline tree with pages, a document without an
    /// outline, and a damaged outline with a cycle that must end.
    #[test]
    fn reads_the_outline() {
        let _engine = lock_engine();
        let path = write_temp("outline", OUTLINE_PDF);
        let plain = write_temp("plain", MINIMAL_PDF);
        let cyclic = write_temp("cyclic", &cyclic_outline_pdf());
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        backend.open(1, &path, None).unwrap();
        let outline = backend.outline(1).unwrap();
        let shape: Vec<(&str, Option<usize>, usize)> = outline
            .iter()
            .map(|i| (i.title.as_str(), i.page, i.children.len()))
            .collect();
        assert_eq!(
            shape,
            vec![("Chapter 1", Some(0), 1), ("Chapter 2", Some(1), 0)]
        );
        assert_eq!(outline[0].children[0].title, "Section");
        assert_eq!(outline[0].children[0].page, Some(1));
        assert_eq!(backend.outline(77), Err(PdfError::NoSuchTarget));

        backend.open(2, &plain, None).unwrap();
        assert_eq!(backend.outline(2).unwrap(), vec![]);

        backend.open(3, &cyclic, None).unwrap();
        assert!(backend.outline(3).unwrap().len() <= crate::pdf::MAX_OUTLINE_ITEMS);
    }
    /// Two pages with "Hello world" at (60, 100) on a MediaBox that does not start at 0, 0; the
    /// second one rotated by 90 degrees.
    fn text_pdf() -> String {
        let content = "BT /F1 20 Tf 60 100 Td (Hello world) Tj ET";
        let font = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>";
        format!(
            "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[50 50 250 150]/Resources<</Font<</F1 {font}>>>>/Contents 4 0 R>>endobj
4 0 obj<</Length {}>>stream
{content}
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[50 50 250 150]/Rotate 90/Resources<</Font<</F1 {font}>>>>/Contents 4 0 R>>endobj
trailer<</Root 1 0 R/Size 6>>
%%EOF
",
            content.len()
        )
    }

    /// Needs `pdfium.dll` (skipped without it): the boxes of the characters are in the space of
    /// the rotated page (top left, y down), also with a page box that does not start at 0, 0.
    #[test]
    fn page_text_boxes_follow_rotation_and_page_box() {
        let _engine = lock_engine();
        let path = write_temp("text", &text_pdf());
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        backend.open(1, &path, None).unwrap();
        let upright = backend.page_text(1, 0).unwrap();
        let text: String = upright.chars.iter().map(|c| c.ch).collect();
        assert!(text.starts_with("Hello world"), "{text:?}");
        assert_eq!(
            crate::pdf::text::find(&upright, "WORLD", Default::default()).len(),
            1
        );
        // "H": left edge 10 pt from the page edge, the baseline 50 pt from the top.
        let h = upright.chars[0].rect;
        assert!((h.x0 - 10.0).abs() < 2.0, "{h:?}");
        assert!(h.y0 > 25.0 && h.y1 < 58.0 && h.y1 > 45.0, "{h:?}");
        // The same page turned by 90 degrees clockwise: (x, y) becomes (100 - y, x).
        let turned = backend.page_text(1, 1).unwrap();
        let r = turned.chars[0].rect;
        assert!(
            (r.y0 - h.x0).abs() < 2.0 && (r.y1 - r.y0 - (h.x1 - h.x0)).abs() < 2.0,
            "{r:?}"
        );
        assert!(
            (r.x0 - (100.0 - h.y1)).abs() < 2.0 && (r.x1 - (100.0 - h.y0)).abs() < 2.0,
            "{r:?}"
        );
        assert_eq!(backend.page_text(1, 9), Err(PdfError::NoSuchTarget));
    }

    /// Needs `pdfium.dll` (skipped without it): what the search relies on for a word divided at
    /// a line end.
    #[test]
    fn a_hyphen_at_a_line_end_is_reported_as_a_marker() {
        let _engine = lock_engine();
        let content = "BT /F1 20 Tf 60 150 Td (We concate-) Tj 0 -24 Td (nate a well-) Tj \
                       0 -24 Td (known fact.) Tj ET";
        let pdf = format!(
            "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 200]/Resources<</Font<</F1 \
<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>/Contents 4 0 R>>endobj
4 0 obj<</Length {}>>stream
{content}
endstream
endobj
trailer<</Root 1 0 R/Size 5>>
%%EOF
",
            content.len()
        );
        let path = write_temp("hyphen", &pdf);
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        backend.open(1, &path, None).unwrap();
        let page = backend.page_text(1, 0).unwrap();
        let text: String = page.chars.iter().map(|c| c.ch).collect();
        assert_eq!(text, "We concate\u{2}nate a well\u{2}known fact.");
        assert_eq!(
            page.text_between(0, usize::MAX),
            "We concate-\r\nnate a well-\r\nknown fact."
        );
        for query in ["concatenate", "well-known"] {
            let hits = crate::pdf::text::find(&page, query, Default::default());
            assert_eq!(hits.len(), 1, "{query}");
            let bars = page.line_rects(hits[0].start, hits[0].start + hits[0].len - 1);
            assert_eq!(bars.len(), 2, "{query}: highlighted on both lines");
        }
    }
}

#[cfg(test)]
#[path = "pdfium_links_tests.rs"]
mod links_tests;
