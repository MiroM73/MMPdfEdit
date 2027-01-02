//! The [`PdfBackend`] of the program: the edit sessions, the files and passwords of the documents
//! (all plain Rust, in this process) on top of a [`RawEngine`] that runs PDFium – in a helper
//! process in the program (#27), in this process in most tests. A crash of the engine therefore
//! never takes unsaved changes with it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::edit::{self, EditError, EditInfo, EditOp, Edited, Snapshot, Stamp, file_stamp};
use super::engine::{Origin, RawEngine};
use super::text::{PageText, TextRect};
use super::{
    Bitmap, DocId, DocInfo, DocProperties, OutlineItem, PagePicture, PdfBackend, PdfError, PrintId,
    PrintOpened, RenderSpec, Rights, fileinfo, links::PageLink, styles::PageStyles,
};
use crate::print::{PrintSettings, devmode::Sides, layout::Side};

#[path = "backend_edit.rs"]
mod editing;

/// PDFium in this process.
#[cfg_attr(not(test), allow(dead_code))]
pub type PdfiumBackend = Backend<super::pdfium::LocalEngine>;

pub struct Backend<E> {
    pub(super) engine: E,
    /// The documents opened from a file (not those in memory, #108).
    sources: HashMap<DocId, Source>,
    /// The documents with an edit session (#12); shown as base + update.
    edits: HashMap<DocId, editing::Editing>,
}

struct Source {
    path: PathBuf,
    password: Option<String>,
    /// The file stamp at open: whoever reads the file again must find the same document.
    stamp: Stamp,
    /// The number of pages and the permissions of the document as it is shown.
    pages: usize,
    rights: Rights,
}

impl<E: RawEngine> Backend<E> {
    pub fn new(engine: E) -> Self {
        Self {
            engine,
            sources: HashMap::new(),
            edits: HashMap::new(),
        }
    }
}

impl PdfiumBackend {
    /// Loads the library into this process. Every call must then come from one thread.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load() -> Result<Self, PdfError> {
        super::pdfium::LocalEngine::load().map(Self::new)
    }
}

impl<E: RawEngine> PdfBackend for Backend<E> {
    fn name(&self) -> String {
        self.engine.name()
    }

    fn open(
        &mut self,
        doc: DocId,
        path: &Path,
        password: Option<&str>,
    ) -> Result<DocInfo, PdfError> {
        let info = self.engine.open(doc, path, password)?;
        self.sources.insert(
            doc,
            Source {
                path: path.to_path_buf(),
                password: password.map(str::to_owned),
                stamp: file_stamp(path),
                pages: info.pages.len(),
                rights: info.rights,
            },
        );
        Ok(info)
    }

    /// Opens a file that is in memory (#108). It has no source and no edit session.
    fn open_memory(
        &mut self,
        doc: DocId,
        bytes: &Arc<Vec<u8>>,
        password: Option<&str>,
    ) -> Result<usize, PdfError> {
        let origin = Origin::Parts {
            base: Arc::new(edit::Base::Memory(bytes.clone())),
            tail: Arc::default(),
        };
        let facts = self.engine.load(doc, &origin, password)?;
        self.engine.show(doc)?;
        Ok(facts.pages)
    }

    fn render(&mut self, spec: &RenderSpec) -> Result<Bitmap, PdfError> {
        self.engine.render(spec)
    }

    fn outline(&mut self, doc: DocId) -> Result<Vec<OutlineItem>, PdfError> {
        // An edited document shows the outline of its session (#94): the pane edits that tree,
        // and a damaged outline may be read differently by the engine.
        match self.edited_outline(doc) {
            Some(items) => Ok(items),
            None => self.engine.outline(doc),
        }
    }

    fn page_text(&mut self, doc: DocId, page: usize) -> Result<PageText, PdfError> {
        self.engine.page_text(doc, page, false)
    }

    fn page_text_styled(&mut self, doc: DocId, page: usize) -> Result<PageText, PdfError> {
        self.engine.page_text(doc, page, true)
    }

    fn page_pictures(&mut self, doc: DocId, page: usize) -> Result<Vec<PagePicture>, PdfError> {
        self.engine.page_pictures(doc, page)
    }

    fn page_rules(&mut self, doc: DocId, page: usize) -> Result<Vec<TextRect>, PdfError> {
        self.engine.page_rules(doc, page)
    }

    fn page_snap_points(&mut self, doc: DocId, page: usize) -> Result<Vec<(f32, f32)>, PdfError> {
        self.engine.page_snap_points(doc, page)
    }

    fn page_styles(&mut self, doc: DocId, page: usize) -> Result<PageStyles, PdfError> {
        self.engine.page_styles(doc, page)
    }

    fn page_links(&mut self, doc: DocId, page: usize) -> Result<Vec<PageLink>, PdfError> {
        self.engine.page_links(doc, page)
    }

    fn annotation_count(&mut self, doc: DocId, page: usize) -> Result<usize, PdfError> {
        self.engine.annotation_count(doc, page)
    }

    fn open_print(doc: DocId, settings: &PrintSettings) -> Result<PrintOpened, PdfError> {
        E::open_print(doc, settings)
    }

    fn print_start(
        &mut self,
        id: PrintId,
        doc: DocId,
        settings: &PrintSettings,
        opened: PrintOpened,
    ) -> Result<Sides, PdfError> {
        self.engine.print_start(id, doc, settings, opened)
    }

    fn print_side(&mut self, id: PrintId, side: &Side) -> Result<(), PdfError> {
        self.engine.print_side(id, side)
    }

    fn print_end(&mut self, id: PrintId) -> Result<(), PdfError> {
        self.engine.print_end(id)
    }

    fn print_abort(&mut self, id: PrintId) {
        self.engine.print_abort(id);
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
    /// changed or deleted); an edited one is read from its session and only its record changes.
    fn moved(&mut self, doc: DocId, path: &Path, stamp: Stamp) {
        let Some(source) = self.sources.get_mut(&doc) else {
            return;
        };
        source.path = path.to_path_buf();
        source.stamp = stamp;
        if self.engine.is_printing(doc) {
            self.engine.file_moved(doc, path, stamp);
        } else if !self.edits.contains_key(&doc) {
            let _ = self.show_file(doc);
        }
    }

    fn unlock(&mut self, doc: DocId, password: &str) -> Result<Rights, super::UnlockError> {
        self.unlock_document(doc, password)
    }

    fn properties(&mut self, doc: DocId) -> Result<DocProperties, PdfError> {
        let mut properties = self.engine.properties(doc)?;
        properties.file_size = self
            .sources
            .get(&doc)
            .and_then(|s| std::fs::metadata(&s.path).ok())
            .map(|m| m.len());
        Ok(properties)
    }

    fn relocate(&mut self, doc: DocId, to: &Path) -> Result<Stamp, PdfError> {
        let source = self.sources.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let from = source.path.clone();
        if self.engine.is_printing(doc) {
            return Err(PdfError::Failed("the document is being printed".into()));
        }
        // PDFium reads the file as it goes and keeps it open: let go of it. An edited document is
        // shown from its session, so it is made from that again.
        let edited = self.edits.contains_key(&doc);
        if edited {
            self.engine.reopen(doc);
        } else {
            self.engine.unload(doc);
        }
        let moved = fileinfo::move_file(&from, to);
        if moved.is_ok()
            && let Some(source) = self.sources.get_mut(&doc)
        {
            source.path = to.to_path_buf();
            source.stamp = file_stamp(to);
        }
        if !edited {
            let _ = self.show_file(doc);
        }
        moved.map_err(|e| PdfError::Failed(e.to_string()))?;
        Ok(self.sources.get(&doc).and_then(|s| s.stamp))
    }

    fn close(&mut self, doc: DocId) {
        self.engine.close(doc);
        self.sources.remove(&doc);
        self.edits.remove(&doc);
    }
}

impl<E: RawEngine> Backend<E> {
    /// Shows a document without an edit session from its file as recorded.
    fn show_file(&mut self, doc: DocId) -> Result<(), PdfError> {
        let source = self.sources.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let origin = Origin::File {
            path: source.path.clone(),
            stamp: source.stamp,
        };
        self.engine.load(doc, &origin, source.password.as_deref())?;
        self.engine.show(doc)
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
        settings: &PrintSettings,
    ) -> Result<Sides, PdfError> {
        let job = settings.clone();
        let opened = std::thread::spawn(move || Self::open_print(doc, &job))
            .join()
            .expect("the thread of the printer")?;
        self.print_start(id, doc, settings, opened)
    }
}
