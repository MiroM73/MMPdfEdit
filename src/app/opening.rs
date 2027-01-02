//! Opening documents (dialog, drag and drop, command line, other instances) and the answers of
//! the PDF worker (opened, rendered tile, thumbnail, outline). A problem with one document stays
//! in its tab and never touches the others.

use std::path::{Path, PathBuf};

use crate::app::document::{DocView, duplicate_tab, file_name, lexical_key, path_key};
use crate::app::*;
use crate::panes::OutlineState;
use crate::pdf::{DocId, OutlineItem, RenderSpec};

impl App {
    /// Opens a file in a tab (or shows the tab it is already open in). `activate`: show it.
    pub(in crate::app) fn open_file(&mut self, path: PathBuf, activate: bool) {
        self.open_file_at(path, activate, None);
    }

    /// Like `open_file`, showing the page `page` (0-based, clamped once the document is open) –
    /// also when the file is already open in a tab.
    pub(in crate::app) fn open_file_at(
        &mut self,
        path: PathBuf,
        activate: bool,
        page: Option<usize>,
    ) {
        // Text only: the file system is not asked on this thread (#57); another name of a file
        // that is open already is found once the worker opened it (`document_opened`).
        let key = lexical_key(&path);
        if let Some(i) = self.tabs.iter().position(|t| t.matches(&key)) {
            let i = self.view_here(i);
            if activate {
                self.activate_tab(i);
            }
            if let Some(page) = page {
                self.show_page_of_tab(i, page);
            }
            return;
        }
        // The same file in another spelling (case, ./) is one entry.
        self.cfg
            .recent_files
            .retain(|p| lexical_key(Path::new(p)) != key);
        self.cfg.push_recent(&path.to_string_lossy());
        self.cfg_dirty = true;
        let zoom = self.zoom_for(&path);
        let mut tab = DocTab::new(path, zoom, self.default_view_mode(), page.unwrap_or(0));
        tab.dark = Dark::new(self.cfg.dark_start, self.cfg.dark_keep_images);
        let index = self.push_tab(tab);
        if activate {
            self.activate_tab(index);
        }
        self.start_opening(index);
    }

    /// Shows the page `page` (0-based) of the tab `index`: at once when its document is open,
    /// otherwise as soon as it is (`document_opened`).
    fn show_page_of_tab(&mut self, index: usize, page: usize) {
        self.bring_document(index);
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        tab.page = page;
        if let Some(doc) = tab.doc.as_mut() {
            doc.view.goto = Some(page.min(doc.pages.len().saturating_sub(1)));
            doc.view.arriving = true;
        }
    }

    /// Asks the worker to open the file of a tab; the document appears when the answer arrives.
    pub(in crate::app) fn start_opening(&mut self, index: usize) {
        self.start_opening_with(index, None);
    }

    /// Like `start_opening`, with the password the user typed.
    pub(in crate::app) fn start_opening_with(&mut self, index: usize, password: Option<String>) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        tab.error = None;
        let path = tab.read_from.as_ref().unwrap_or(&tab.path).clone();
        tab.opening = Some(if tab.signed.is_some() {
            self.pdf.open_read_only(path, password)
        } else {
            self.pdf.open(path, password)
        });
    }

    /// File → Open: the file dialog (several files at once), then `open_file` for each.
    pub(in crate::app) fn open_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("dialog.open_pdf"))
            .add_filter(t!("filter.pdf"), &["pdf"]);
        if let Some(dir) = self.active_tab().and_then(|t| t.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(paths) = crate::modal::pick_files(dialog) {
            self.open_files(paths);
        }
    }

    /// Opens the files in tabs; the last one is shown.
    pub(in crate::app) fn open_files(&mut self, paths: Vec<PathBuf>) {
        self.open_files_at(paths, None);
    }

    /// Like `open_files`; `page` (0-based) is the page to show of the first file.
    pub(in crate::app) fn open_files_at(&mut self, paths: Vec<PathBuf>, page: Option<usize>) {
        let last = paths.len().saturating_sub(1);
        for (i, path) in paths.into_iter().enumerate() {
            self.open_file_at(path, i == last, if i == 0 { page } else { None });
        }
    }

    /// Opens the PDFs dropped on the window.
    pub(in crate::app) fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        // Inside the main window the Merge window takes what is dropped while it is open (the
        // system does not tell where the drop landed). A window of its own gets its own drops.
        if self.merge_win.is_open() && self.hosts(ctx, &self.merge_win) {
            return;
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let (pdfs, others): (Vec<PathBuf>, Vec<PathBuf>) = dropped
            .into_iter()
            .map(|f| f.path().to_path_buf())
            .partition(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")));
        self.open_files(pdfs);
        // Pictures (found by their first bytes, not by their name) go to the Create PDF window,
        // which inside the main window takes its own drops while it is open.
        if self.create_pdf_win.is_open() && self.hosts(ctx, &self.create_pdf_win) {
            return;
        }
        let pictures: Vec<PathBuf> = others
            .into_iter()
            .filter(|p| crate::imagepdf::is_picture_file(p))
            .collect();
        if !pictures.is_empty() {
            self.add_to_create_pdf(ctx, pictures);
        }
    }

    /// Takes the answers the PDF worker has queued (called every frame, cheap when there are none).
    pub(in crate::app) fn poll_pdf(&mut self, ctx: &egui::Context) {
        while let Some(response) = self.pdf.poll() {
            match response {
                Response::Ready { engine } => {
                    // Does not replace a message that is already there (e.g. the crash notice).
                    if self.status_info.is_none() {
                        self.info(t!("status.pdf_engine", engine = engine));
                    }
                }
                Response::Unavailable(e) => {
                    self.info(t!("error.pdf_engine", error = e));
                }
                Response::EditReady { doc, result } => self.edit_ready(doc, result),
                Response::Unlocked { doc, result } => self.unlocked(doc, result),
                Response::Annotations { doc, result } => self.comments_listed(doc, result),
                Response::Edited { doc, result } => self.edit_answered(ctx, doc, result),
                Response::Snapshot { doc, result } => self.snapshot_received(ctx, doc, result),
                Response::Opened { doc, path, result } => {
                    if !self.folder_opened(doc, &result) {
                        let opened = result.is_ok();
                        self.document_opened(doc, path, result);
                        if opened {
                            self.look_for_lost_signatures(ctx, doc);
                        }
                        self.apply_pending_hit();
                    }
                }
                Response::Rendered { spec, result }
                    if spec.revision == dialogs::EXPORT_REVISION =>
                {
                    self.export_tile(ctx, spec, result)
                }
                Response::Rendered { spec, result }
                    if spec.revision == super::snapshot::SNAPSHOT_REVISION =>
                {
                    self.snapshot_tile(ctx, spec, result)
                }
                Response::Rendered { spec, result }
                    if spec.revision == super::loupe::LOUPE_REVISION =>
                {
                    self.loupe_tile(ctx, spec, result)
                }
                Response::Rendered { spec, result } if spec.revision == dialogs::OCR_REVISION => {
                    self.ocr_tile(ctx, spec, result)
                }
                Response::Rendered { spec, result } if spec.revision == dialogs::CROP_REVISION => {
                    self.crop_picture(ctx, spec, result)
                }
                Response::Rendered { spec, result }
                    if spec.revision == dialogs::ENHANCE_REVISION =>
                {
                    self.enhance_tile(ctx, spec, result)
                }
                Response::Rendered { spec, result } => self.tile_rendered(ctx, spec, result),
                Response::Thumbnail { spec, result } => self.thumb_rendered(ctx, spec, result),
                Response::Outline { doc, result } => self.outline_received(doc, result),
                Response::Properties { doc, result } => self.properties_received(doc, result),
                Response::Relocated { doc, to, result } => self.relocated(doc, to, result),
                Response::Released { doc } => self.released(doc),
                Response::PageText { doc, page, result } => self.text_received(doc, page, result),
                Response::StyledText { doc, page, result } => {
                    if !self.tables_text_received(doc, page, &result) {
                        self.word_text_received(doc, page, result)
                    }
                }
                Response::PagePictures { doc, page, result } => {
                    self.word_pictures_received(ctx, doc, page, result)
                }
                Response::PageRules { doc, page, result } => {
                    if !self.tables_rules_received(ctx, doc, page, &result) {
                        self.word_rules_received(ctx, doc, page, result)
                    }
                }
                Response::PageSnapPoints { doc, page, result } => {
                    if let Some(doc) = self.doc_by_id(doc) {
                        doc.edit.snap_received(page, result.ok());
                    }
                }
                Response::PageLinks { doc, page, result } => {
                    if !self.word_links_received(doc, page, &result) {
                        self.links_received(doc, page, result);
                    }
                }
                Response::PageStyles { doc, page, result } => {
                    self.styles_received(doc, page, result)
                }
                Response::PageUrls { doc, page, result } => self.urls_received(doc, page, result),
                Response::AnnotCount { doc, page, result } => {
                    self.annotation_counted(doc, page, result)
                }
                Response::CopiedText {
                    doc,
                    copy,
                    page,
                    result,
                } => self.copied_received(ctx, doc, copy, page, result),
                Response::Found {
                    doc,
                    page,
                    search,
                    chars,
                    result,
                } => {
                    if !self.folder_found(doc, page, search, chars, &result)
                        && !self.redact_search_found(doc, page, search, &result)
                    {
                        self.found_received(doc, page, search, result);
                    }
                }
                Response::PrintStarted { id, result } => self.print_started(id, result),
                Response::PrintedPage { id, result } => self.print_page_done(id, result),
                Response::PrintFinished { id, result } => self.print_finished(id, result),
            }
        }
    }

    pub(in crate::app) fn document_opened(
        &mut self,
        id: DocId,
        path: PathBuf,
        result: Result<crate::pdf::DocInfo, PdfError>,
    ) {
        let Some(index) = self.tabs.iter().position(|t| t.opening == Some(id)) else {
            // The tab was closed meanwhile: forget the document.
            if result.is_ok() {
                self.pdf.close(id);
            }
            return;
        };
        self.tabs[index].opening = None;
        // A signed version is no other name of a file (#173).
        let own_file = self.tabs[index].signed.is_none();
        if own_file && matches!(result, Ok(_) | Err(PdfError::Password)) {
            // The worker has just read the file, so its drive or share answers: now the file
            // system may be asked for the canonical name on this thread (#57).
            let canonical = path_key(&self.tabs[index].path);
            if let Some(other) = duplicate_tab(&self.tabs, index, &canonical) {
                if result.is_ok() {
                    self.pdf.close(id);
                }
                self.merge_into(index, other);
                return;
            }
            self.tabs[index].canonical = Some(canonical);
        }
        // The places remembered of the document (#175), before `tab` borrows the tabs.
        let history = match &result {
            Ok(info) => self.opening_history(&self.tabs[index], info.pages.len()),
            Err(_) => Default::default(),
        };
        let tab = &mut self.tabs[index];
        let name = if own_file {
            file_name(&path)
        } else {
            tab.name()
        };
        let error = match result {
            Ok(info) => {
                let cache = self.cfg.tile_cache_mb as usize * 1024 * 1024;
                let thumbs = self.cfg.thumb_cache_mb as usize * 1024 * 1024;
                let mut doc = DocView::new(id, info.pages, tab.start_zoom, cache, thumbs);
                doc.has_form = info.has_form;
                doc.title = info.title;
                tab.doc_right_to_left = info.right_to_left;
                let xfa = info.xfa;
                doc.xfa = xfa;
                doc.signatures = info.signatures;
                doc.print_denied = !info.may_print;
                doc.copy_denied = !info.may_copy;
                doc.rights = info.rights;
                doc.pane.labels = info.labels;
                doc.edit.restored = tab.restored.is_some();
                if tab.signed.is_some() {
                    doc.edit.make_read_only();
                }
                if tab.page > 0 {
                    doc.view.goto = Some(tab.page.min(doc.pages.len().saturating_sub(1)));
                    // Where a document opens is no move of the reader (#175).
                    doc.view.arriving = true;
                }
                doc.view.history = history;
                tab.from_session = false;
                tab.doc = Some(doc);
                tab.password = None;
                let restored = tab.restored.is_some();
                self.pdf.outline(id);
                if restored {
                    // The records of its changes and Save need the session.
                    self.prepare_session(id);
                }
                if xfa {
                    self.info(t!("status.form_xfa"));
                }
                return;
            }
            Err(PdfError::Password) => {
                // Not an error: the tab asks for the password (again, when it was wrong).
                tab.password_needed();
                return;
            }
            Err(PdfError::NotPdf) => t!("error.not_pdf", file = name),
            Err(PdfError::Unreachable) => t!("error.file_unreachable", file = name),
            Err(e) => t!("error.open_pdf", file = name, error = engine_error(&e)),
        };
        tab.password = None;
        // The file stays in its tab with the reason; the other tabs are not affected.
        tab.error = Some(error.clone());
        self.info(error);
    }

    /// The tab `index` turned out to show the same file as the tab `other` under another name
    /// (8.3 short name, mapped drive and share, link): it is closed and `other` takes its place –
    /// what `open_file_at` does for a name it recognises at once.
    fn merge_into(&mut self, index: usize, other: usize) {
        let tab = &self.tabs[index];
        let (page, window) = (tab.page, tab.window);
        let was_active = self
            .window(tab.window)
            .is_some_and(|w| w.active == Some(tab.key));
        let from = self.tabs[index].lexical.clone();
        let key = self.tabs[other].key;
        self.close_document(index);
        let Some(other) = self.tabs.iter().position(|t| t.key == key) else {
            return;
        };
        // The view of the window the file was opened in, as when its name is known (`open_file_at`).
        let other = self.view_in(window, other);
        if was_active {
            self.activate_tab(other);
        }
        if page > 0 {
            self.show_page_of_tab(other, page);
        }
        let other = self.holder(other);
        let to = self.tabs[other].lexical.clone();
        self.folder_find.tab_merged(&from, &to);
    }

    pub(in crate::app) fn tile_rendered(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<crate::pdf::Bitmap, PdfError>,
    ) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|t| t.doc.as_ref().is_some_and(|d| d.id == spec.doc))
        else {
            return;
        };
        let tab = &mut self.tabs[index];
        let Some(doc) = tab.doc.as_mut() else { return };
        // A tile nobody waits for any more (the view moved on, or the tab was left and released
        // its textures while the tile was being rendered) is not kept.
        let wanted = doc.pending.remove(&spec).is_some();
        let bmp = match result {
            Ok(_) if !wanted => return,
            Ok(bmp) => bmp,
            // A page that is not there any more: nothing to show, nothing wrong.
            Err(PdfError::NoSuchTarget) => return,
            // The engine did not survive the page: the other pages go on in a new process (#27).
            // With unsaved changes that is so for any error, the document must stay.
            Err(e) if e.is_crash() || doc.edit.unsaved() => {
                let reason = engine_error(&e);
                let message = t!("tab.page_failed", page = spec.page + 1, error = reason);
                doc.failed_pages.insert(spec.page, message.clone());
                self.info(message);
                return;
            }
            Err(e) => {
                // The engine failed (or panicked) on this document: the tab shows the problem and
                // offers to open it again, the other tabs go on.
                let message = t!("tab.failed", file = tab.name(), error = e);
                self.fail_tab(index, message);
                return;
            }
        };
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [bmp.width as usize, bmp.height as usize],
            &bmp.rgba,
        );
        let name = format!("tile {} {} {:?}", spec.doc, spec.page, spec.tile);
        let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
        doc.tiles.insert(spec, texture, bmp.rgba.len());
    }

    /// A thumbnail or a page preview arrived. It is routed apart
    /// from the tiles of the view (its own request and answer type), and whatever happens to it, the document is never failed because of it.
    pub(in crate::app) fn thumb_rendered(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<crate::pdf::Bitmap, PdfError>,
    ) {
        // First the previews of the windows: their document may have no tab. Each takes only what
        // it asked for, one answer per request, so the pane and the view still get theirs.
        let previews = self.page_previews().into_iter();
        if let Some(preview) = { previews }.find(|p| p.is_waiting_for(&spec)) {
            preview.accept(ctx, spec, result);
            return;
        }
        let Some(doc) = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == spec.doc)
        else {
            return;
        };
        // The preview of the view and the pane use the same job; each gets the answer it waits for.
        let preview = doc.previews.is_waiting_for(&spec);
        let bmp = if preview {
            doc.previews.accept(&spec, result)
        } else if doc.pane.accept_thumb(&spec, &result) {
            result.ok()
        } else {
            None
        };
        let Some(bmp) = bmp else { return };
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [bmp.width as usize, bmp.height as usize],
            &bmp.rgba,
        );
        let name = format!("thumb {} {} {}", spec.doc, spec.page, spec.width);
        let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
        if preview {
            doc.previews.insert(spec, texture, bmp.rgba.len());
        } else {
            // The pictures from before a change of the page are not needed any more.
            doc.pane
                .thumbs
                .retain(|k| k.page != spec.page || k.revision >= spec.revision);
            doc.pane.thumbs.insert(spec, texture, bmp.rgba.len());
        }
    }

    /// The outline of a document arrived (an answer for a document that is gone is ignored). A
    /// failure only shows in the Bookmarks pane.
    fn outline_received(&mut self, id: DocId, result: Result<Vec<OutlineItem>, PdfError>) {
        let Some(doc) = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == id)
        else {
            return;
        };
        let Ok(items) = result else {
            doc.pane.outline = OutlineState::Failed;
            return;
        };
        crate::panes::bookmarks_edit::outline_replaced(&mut doc.pane, &items);
        for seat in &mut doc.seats {
            seat.pane.follow.reset();
        }
        doc.pane.outline = OutlineState::Loaded(items);
    }

    /// Puts a tab into the failed state: its document is closed (the handle may be in a bad state)
    /// and the message is shown in the tab and the status bar.
    fn fail_tab(&mut self, index: usize, message: String) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        // Closing the document would throw away the changes: only report the error.
        if tab.doc.as_ref().is_some_and(|d| d.edit.unsaved()) {
            self.info(message);
            return;
        }
        if let Some(mut doc) = tab.doc.take() {
            tab.page = doc.view.current;
            for token in doc.pending.values() {
                token.cancel();
            }
            doc.previews.release();
            doc.pane.release_thumbs();
            self.pdf.close(doc.id);
            tab.error = Some(message.clone());
            self.keep_places(&doc);
        } else {
            tab.error = Some(message.clone());
        }
        self.info(message);
    }
}

/// An error of the engine for the user; the crash and the stop of its process are translated.
pub(in crate::app) fn engine_error(error: &PdfError) -> String {
    match error {
        PdfError::Crashed => t!("error.engine_crashed"),
        PdfError::Stopped => t!("error.engine_stopped"),
        other => other.to_string(),
    }
}
