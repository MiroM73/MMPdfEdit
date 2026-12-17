//! The documents: opening (dialog, drag and drop, command line, other instances), the answers of
//! the PDF worker (opened, rendered tile), page navigation and zoom commands. Every document lives
//! in a tab (`DocTab`, tab strip and session in `tabs.rs`); a problem with one document stays in
//! its tab and never touches the others.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::app::*;
use crate::panes::{OutlineState, PaneState};
use crate::pdf::service::CancelToken;
use crate::pdf::{DocId, OutlineItem, PageSize, RenderSpec};
use crate::previews::Previews;
use crate::tilecache::TileCache;
use crate::tools::{Selection, TextPos};
use crate::view::{self, ViewMode, ZoomMode};

/// How many tile requests may be waiting in the worker at once.
pub(in crate::app) const MAX_PENDING_TILES: usize = 96;

/// A document shown in the view.
pub(in crate::app) struct DocView {
    pub id: DocId,
    pub pages: Vec<PageSize>,
    /// The page shown (single mode) or the one in the middle of the view (continuous mode).
    pub current: usize,
    /// The point of a page in the middle of the view (#101: where a paste goes).
    pub view_centre: Option<crate::tools::PagePos>,
    /// The view of the pages on the screen and the page point the pointer was over last (#115:
    /// the Zoom tool and the loupe).
    pub view_rect: egui::Rect,
    pub hover: Option<crate::tools::PagePos>,
    /// Rendered tiles as textures, bounded by `Config::tile_cache_mb`.
    pub tiles: TileCache<RenderSpec, egui::TextureHandle>,
    /// Tiles asked for and not delivered yet.
    pub pending: HashMap<RenderSpec, CancelToken>,
    /// Small pictures of the pages around the view, shown until their tiles arrive.
    pub previews: Previews<egui::TextureHandle>,
    /// Scroll position and content size of the last frame (to keep the place when zooming).
    pub scroll: egui::Vec2,
    pub content: egui::Vec2,
    /// The zoom (percent) of the last frame.
    pub percent: f32,
    /// Scroll to this offset in the next frame.
    pub jump: Option<egui::Vec2>,
    /// Show this page in the next frame (resolved when the layout is known).
    pub goto: Option<usize>,
    /// Show this point of a page (view coordinates) in the next frame.
    pub goto_point: Option<(usize, f32, f32)>,
    /// After a jump to a page: that page stays the current one until the user scrolls away from
    /// the vertical offset the jump ended at (a page at the top of the view is "the" page even when
    /// shorter than the view, or when the end of the document stops the scrolling short).
    pub sticky: Option<(usize, f32)>,
    /// Single page mode: how far the wheel / keys pushed against the end of the page (points,
    /// down positive); enough of it turns the page.
    pub overscroll: f32,
    /// After turning back to the previous page, show its end (not its top).
    pub to_bottom: bool,
    /// What the side panes keep for this document (thumbnails, outline, ...).
    pub pane: PaneState,
    /// The text of the pages (selection, hits), the selection, the search and the hit to show.
    pub text: search::TextState,
    pub selection: Option<Selection>,
    /// Where the last click on the text was (Shift+click selects from there).
    pub caret: Option<TextPos>,
    pub find: search::FindState,
    pub reveal: Option<search::Reveal>,
    /// How often each page was changed (editing, #12); pages that were not are not listed.
    pub revisions: HashMap<usize, u32>,
    /// The text annotations and what the typewriter is doing with them.
    pub edit: crate::editing::DocEdit,
    /// A click of the Hand tool that waits for the Comments pane's list of the file (#68).
    pub pick_waiting: Option<crate::tools::PagePos>,
    /// Whether a page has comments, as far as it was asked (#70): a click on a page without any
    /// does not read the file.
    pub comment_pages: HashMap<usize, bool>,
    /// A click that waits for that answer.
    pub count_waiting: Option<crate::tools::PagePos>,
    /// The document has form fields to fill (#15): their list is read from the file at once.
    pub has_form: bool,
    /// The title of the document information; empty when there is none (tab title style, #92).
    pub title: String,
    /// The form has scripts the program does not run (#76); the status bar marks it.
    pub scripts: bool,
    /// The form is an XFA form the program does not show (#79); the status bar marks it.
    pub xfa: bool,
    /// The permissions of the file forbid printing / copying (#81).
    pub print_denied: bool,
    pub copy_denied: bool,
    /// The links of the pages near the view (#93).
    pub links: crate::app::links::LinkCache,
    /// The places the view jumped away from (links, bookmarks): Back / Forward.
    pub history: crate::pdf::links::History,
    /// Where the top of the view is (set every frame by the viewer).
    pub top: crate::pdf::links::ViewPlace,
    /// Show this place in the next frame (a link, Back / Forward).
    pub goto_place: Option<crate::app::links::GotoPlace>,
    /// A change of the outline asked for before the session was ready, with the outline the
    /// pane showed then (#94).
    pub outline_queued: Option<(
        crate::panes::bookmarks_edit::BookmarkRequest,
        Vec<crate::pdf::OutlineItem>,
    )>,
}

impl DocView {
    /// The `revision` of the render jobs of a page.
    pub fn revision(&self, page: usize) -> u32 {
        self.revisions.get(&page).copied().unwrap_or(0)
    }

    /// A page looks different now: it is rendered again (the old pictures stand in meanwhile).
    pub fn page_changed(&mut self, page: usize) {
        *self.revisions.entry(page).or_insert(0) += 1;
        self.links.forget(page);
        self.pane.thumb_failed.remove(&page);
    }
}

/// A document tab. Without `doc` the tab is not shown yet: it is being opened, waits for its first
/// activation (restored session) or failed (`error`).
pub(in crate::app) struct DocTab {
    pub path: PathBuf,
    /// `lexical_key` of `path`: found without touching the file system (#57).
    pub lexical: String,
    /// `path_key` of `path` (canonical), known once the worker opened the file – the file system is
    /// asked only then, when the drive or share has just answered.
    pub canonical: Option<String>,
    pub doc: Option<DocView>,
    /// The worker is opening the file.
    pub opening: Option<DocId>,
    /// Why the document cannot be shown; the tab offers to open it again.
    pub error: Option<String>,
    /// Zoom of this document.
    pub zoom: ZoomMode,
    /// Single page, continuous or two pages: each document has its own (#112).
    pub view: ViewMode,
    /// Rotate View (#113): how the pages of this document are turned on the screen (the file is
    /// not changed). A new document starts upright.
    pub turn: Turn,
    /// Page to show once the document is open (restored session), 0-based.
    pub page: usize,
    /// Night reading of this document.
    pub dark: Dark,
    /// The file needs a password: the form shown in the tab. Never stored anywhere (not in the
    /// settings, not in the session); it only travels in the open request.
    pub password: Option<PasswordPrompt>,
    /// A recovered document (#62) is read from a file made for it, while this tab has the path of
    /// the original.
    pub read_from: Option<PathBuf>,
    pub restored: Option<recover::Restored>,
    /// The file is being moved or renamed (#87).
    pub relocating: bool,
}

/// The state of the password form of a tab.
#[derive(Default)]
pub(in crate::app) struct PasswordPrompt {
    /// What is typed (the characters are hidden in the box); emptied when it is sent.
    pub input: String,
    /// The last password sent was wrong.
    pub wrong: bool,
    /// Put the cursor into the box in the next frame.
    pub focus: bool,
}

impl DocTab {
    pub fn new(path: PathBuf, zoom: ZoomMode, view: ViewMode, page: usize) -> Self {
        Self {
            lexical: lexical_key(&path),
            canonical: None,
            path,
            doc: None,
            opening: None,
            error: None,
            zoom,
            view,
            turn: Turn::R0,
            page,
            dark: Dark::Off,
            password: None,
            read_from: None,
            restored: None,
            relocating: false,
        }
    }

    /// Whether `key` (a `lexical_key` or a `path_key`) names the file of this tab.
    pub fn matches(&self, key: &str) -> bool {
        self.lexical == key || self.canonical.as_deref() == Some(key)
    }

    /// The worker says the file needs a password (none was sent, or a wrong one): shows the form,
    /// marking the repeated failure as a wrong password.
    pub fn password_needed(&mut self) {
        let wrong = self.password.is_some();
        self.password = Some(PasswordPrompt {
            input: String::new(),
            wrong,
            focus: true,
        });
    }

    /// Takes the typed password for sending (the form stays, so that a failure is a wrong
    /// password); `None` when nothing is typed.
    pub fn take_password(&mut self) -> Option<String> {
        let prompt = self.password.as_mut()?;
        let typed = std::mem::take(&mut prompt.input);
        (!typed.is_empty()).then_some(typed)
    }

    pub fn name(&self) -> String {
        file_name(&self.path)
    }

    /// `name` with the mark of unsaved changes.
    pub fn marked_name(&self, name: String) -> String {
        if self.doc.as_ref().is_some_and(|d| d.edit.unsaved()) {
            format!("*{name}")
        } else {
            name
        }
    }

    /// The page shown now (or to be shown).
    pub fn page(&self) -> usize {
        self.doc.as_ref().map_or(self.page, |d| d.current)
    }

    /// Frees the textures of a tab that is no longer shown (the memory of many open tabs stays
    /// small); they are rendered again when the tab is shown.
    pub fn release_tiles(&mut self) {
        if let Some(doc) = &mut self.doc {
            for token in doc.pending.values() {
                token.cancel();
            }
            doc.pending.clear();
            doc.tiles.retain(|_| false);
            doc.previews.release();
            doc.pane.release_thumbs();
        }
    }
}

/// Another tab than `index` that shows the file with the canonical key `canonical`.
pub(in crate::app) fn duplicate_tab(
    tabs: &[DocTab],
    index: usize,
    canonical: &str,
) -> Option<usize> {
    tabs.iter()
        .enumerate()
        .position(|(i, t)| i != index && t.matches(canonical))
}

/// The key two spellings of a path share without asking the file system: absolute (`.` and `..`
/// resolved as text), without the `\\?\` prefix, on Windows case-insensitive. Safe on the UI
/// thread also for a path on an unreachable share (#57). Other names of the same file (8.3 short
/// names, a mapped drive and its share, links) get other keys – `path_key` tells those apart.
pub(in crate::app) fn lexical_key(path: &Path) -> String {
    // The prefix first: `absolute` leaves a verbatim path as it is (`.` and `..` included).
    let plain = PathBuf::from(strip_verbatim(&path.to_string_lossy()));
    let abs = std::path::absolute(&plain).unwrap_or(plain);
    let text = abs.to_string_lossy().into_owned();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// The key two paths of the same file share: absolute, without the `\\?\` prefix, on Windows
/// case-insensitive. An existing file (canonicalized) and a missing one (its folder canonicalized,
/// else only made absolute) get the same key – also when the folder is spelled with a short 8.3
/// name (`RUNNER~1`). **Asks the file system** (about 20 s for a path on a server that does not
/// answer): on the UI thread only for a file the worker has just opened (#57).
pub(in crate::app) fn path_key(path: &Path) -> String {
    let full = canonical_or_absolute(path);
    let text = strip_verbatim(&full.to_string_lossy());
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

fn canonical_or_absolute(path: &Path) -> PathBuf {
    if let Ok(full) = std::fs::canonicalize(path) {
        return full;
    }
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    if let (Some(parent), Some(name)) = (abs.parent(), abs.file_name())
        && let Ok(parent) = std::fs::canonicalize(parent)
    {
        return parent.join(name);
    }
    abs
}

/// Removes the Windows verbatim prefix `canonicalize` adds: `\\?\C:\a` → `C:\a`,
/// `\\?\UNC\server\share` → `\\server\share`.
pub(in crate::app) fn strip_verbatim(text: &str) -> String {
    if let Some(rest) = text
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| text.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.to_owned()
    }
}

impl DocView {
    #[cfg(test)]
    pub(in crate::app) fn for_test() -> Self {
        Self::new(1, Vec::new(), 1024, 1024)
    }

    fn new(id: DocId, pages: Vec<PageSize>, cache_bytes: usize, thumb_bytes: usize) -> Self {
        Self {
            id,
            pages,
            current: 0,
            view_centre: None,
            view_rect: egui::Rect::NOTHING,
            hover: None,
            tiles: TileCache::new(cache_bytes),
            pending: HashMap::new(),
            previews: Previews::default(),
            scroll: egui::Vec2::ZERO,
            content: egui::Vec2::ZERO,
            percent: 0.0,
            jump: None,
            goto: None,
            goto_point: None,
            sticky: None,
            overscroll: 0.0,
            to_bottom: false,
            pane: PaneState::new(thumb_bytes),
            text: search::TextState::default(),
            selection: None,
            caret: None,
            find: search::FindState::default(),
            reveal: None,
            revisions: HashMap::new(),
            edit: Default::default(),
            pick_waiting: None,
            comment_pages: HashMap::new(),
            count_waiting: None,
            has_form: false,
            title: String::new(),
            scripts: false,
            xfa: false,
            print_denied: false,
            copy_denied: false,
            links: Default::default(),
            history: Default::default(),
            top: crate::pdf::links::ViewPlace {
                page: 0,
                y: 0.0,
                exact: None,
            },
            goto_place: None,
            outline_queued: None,
        }
    }
}

pub(in crate::app) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl App {
    /// The document of the active tab, if it is open.
    pub(in crate::app) fn doc(&self) -> Option<&DocView> {
        self.tabs.get(self.active).and_then(|t| t.doc.as_ref())
    }

    pub(in crate::app) fn doc_mut(&mut self) -> Option<&mut DocView> {
        self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut())
    }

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
        let zoom = ZoomMode::from_config(&self.cfg.zoom_mode, self.cfg.zoom_percent);
        let mut tab = DocTab::new(path, zoom, self.default_view_mode(), page.unwrap_or(0));
        tab.dark = Dark::new(self.cfg.dark_start, self.cfg.dark_keep_images);
        self.tabs.push(tab);
        let index = self.tabs.len() - 1;
        if activate {
            self.activate_tab(index);
        }
        self.start_opening(index);
    }

    /// Shows the page `page` (0-based) of the tab `index`: at once when its document is open,
    /// otherwise as soon as it is (`document_opened`).
    fn show_page_of_tab(&mut self, index: usize, page: usize) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        tab.page = page;
        if let Some(doc) = tab.doc.as_mut() {
            doc.goto = Some(page.min(doc.pages.len().saturating_sub(1)));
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
        tab.opening = Some(self.pdf.open(path, password));
    }

    /// File → Open: the file dialog (several files at once), then `open_file` for each.
    pub(in crate::app) fn open_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("dialog.open_pdf"))
            .add_filter(t!("filter.pdf"), &["pdf"]);
        if let Some(dir) = self.tabs.get(self.active).and_then(|t| t.path.parent()) {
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
        if self.merge_win.is_open() && !(self.cfg.separate_windows && !ctx.embed_viewports()) {
            return;
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let pdfs: Vec<PathBuf> = dropped
            .into_iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
            .collect();
        self.open_files(pdfs);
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
                Response::Annotations { doc, result } => self.comments_listed(doc, result),
                Response::Edited { doc, result } => self.edit_answered(ctx, doc, result),
                Response::Snapshot { doc, result } => self.snapshot_received(ctx, doc, result),
                Response::Opened { doc, path, result } => {
                    if !self.folder_opened(doc, &result) {
                        self.document_opened(doc, path, result);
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
                Response::PageLinks { doc, page, result } => self.links_received(doc, page, result),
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
                    if !self.folder_found(doc, page, search, chars, &result) {
                        self.found_received(doc, page, search, result);
                    }
                }
                Response::PrintStarted { id, result } => self.print_started(id, result),
                Response::PrintedPage { id, result } => self.print_page_done(id, result),
                Response::PrintFinished { id, result } => self.print_finished(id, result),
            }
        }
    }

    fn document_opened(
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
        if matches!(result, Ok(_) | Err(PdfError::Password)) {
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
        let tab = &mut self.tabs[index];
        let name = file_name(&path);
        let error = match result {
            Ok(info) => {
                let cache = self.cfg.tile_cache_mb as usize * 1024 * 1024;
                let thumbs = self.cfg.thumb_cache_mb as usize * 1024 * 1024;
                let mut doc = DocView::new(id, info.pages, cache, thumbs);
                doc.has_form = info.has_form;
                doc.title = info.title;
                let xfa = info.xfa;
                doc.xfa = xfa;
                doc.print_denied = !info.may_print;
                doc.copy_denied = !info.may_copy;
                doc.pane.labels = info.labels;
                doc.edit.restored = tab.restored.is_some();
                if tab.page > 0 {
                    doc.goto = Some(tab.page.min(doc.pages.len().saturating_sub(1)));
                }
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
            Err(e) => t!("error.open_pdf", file = name, error = e),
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
        let (was_active, page) = (self.active == index, self.tabs[index].page);
        let from = self.tabs[index].lexical.clone();
        self.close_tab(index);
        let other = if other > index { other - 1 } else { other };
        if was_active {
            self.activate_tab(other);
        }
        if page > 0 {
            self.show_page_of_tab(other, page);
        }
        let to = self.tabs[other].lexical.clone();
        self.folder_find.tab_merged(&from, &to);
    }

    fn tile_rendered(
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
    fn thumb_rendered(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<crate::pdf::Bitmap, PdfError>,
    ) {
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
            tab.page = doc.current;
            for token in doc.pending.values() {
                token.cancel();
            }
            doc.previews.release();
            doc.pane.release_thumbs();
            self.pdf.close(doc.id);
        }
        tab.error = Some(message.clone());
        self.info(message);
    }

    /// The zoom mode of the active document (the default for a new one when there is none).
    pub(in crate::app) fn zoom_mode(&self) -> ZoomMode {
        // A presentation shows the whole page; the tab keeps its own zoom (#116).
        if self.presenting() {
            return ZoomMode::FitPage;
        }
        self.tabs.get(self.active).map_or_else(
            || ZoomMode::from_config(&self.cfg.zoom_mode, self.cfg.zoom_percent),
            |t| t.zoom,
        )
    }

    /// The view mode of the active document (the default for a new one when there is none).
    pub(in crate::app) fn view_mode(&self) -> ViewMode {
        // A presentation shows one page at a time; the tab keeps its own mode (#116).
        if self.presenting() {
            return ViewMode::Single;
        }
        self.tabs
            .get(self.active)
            .map_or_else(|| self.default_view_mode(), |t| t.view)
    }

    /// The view mode a new document starts with: the last one chosen.
    pub(in crate::app) fn default_view_mode(&self) -> ViewMode {
        ViewMode::from_flags(self.cfg.view_continuous, self.cfg.view_two_pages)
    }

    /// Sets the zoom of the active document; it is also the zoom the next new document starts with.
    pub(in crate::app) fn set_zoom_mode(&mut self, mode: ZoomMode) {
        let (name, percent) = mode.to_config();
        self.cfg.zoom_mode = name.to_owned();
        self.cfg.zoom_percent = percent;
        self.cfg_dirty = true;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.zoom = mode;
        }
    }

    /// Zoom In / Zoom Out: from the zoom shown now to the next step.
    pub(in crate::app) fn step_zoom(&mut self, up: bool) {
        let Some(doc) = self.doc() else { return };
        let target = view::step_zoom(doc.percent, up);
        self.set_zoom_mode(ZoomMode::Percent(target));
    }

    /// Sets the view mode of the active document; it is also the mode the next new document
    /// starts with.
    pub(in crate::app) fn set_view_mode(&mut self, mode: ViewMode) {
        if (self.cfg.view_continuous, self.cfg.view_two_pages) != (mode.scrolls(), mode.two_pages())
        {
            self.cfg.view_continuous = mode.scrolls();
            self.cfg.view_two_pages = mode.two_pages();
            self.cfg_dirty = true;
        }
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if tab.view == mode {
            return;
        }
        tab.view = mode;
        if let Some(doc) = tab.doc.as_mut() {
            // Stay on the page that is shown.
            doc.goto = Some(doc.current);
        }
    }

    /// View -> Show Cover Page in Two-Page View.
    pub(in crate::app) fn toggle_two_page_cover(&mut self) {
        self.cfg.two_page_cover = !self.cfg.two_page_cover;
        self.cfg_dirty = true;
        if !self.view_mode().two_pages() {
            return;
        }
        if let Some(doc) = self.doc_mut() {
            // The pairs change: show the spread of the page shown.
            doc.goto = Some(doc.current);
        }
    }

    /// View -> Dark Pages: night reading of the active document on / off.
    pub(in crate::app) fn toggle_dark_pages(&mut self) {
        if let Some(tab) = self.tabs.get(self.active) {
            self.set_dark(tab.dark.toggled(self.cfg.dark_keep_images));
        }
    }

    /// View -> Keep Pictures: with night reading on, the pictures keep their colours.
    pub(in crate::app) fn toggle_dark_keep_images(&mut self) {
        if let Some(tab) = self.tabs.get(self.active) {
            self.set_dark(tab.dark.toggled_images());
        }
    }

    /// Sets the night reading of the active document and remembers it (on / off and the picture
    /// choice) for the next ones. The tiles are rendered again (they are cached per mode, so the
    /// old ones would only wait for the cache to drop them).
    fn set_dark(&mut self, dark: Dark) {
        self.cfg.dark_start = dark.is_on();
        if dark.is_on() {
            self.cfg.dark_keep_images = dark == Dark::KeepImages;
        }
        self.cfg_dirty = true;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.dark = dark;
            tab.release_tiles();
        }
    }

    /// Shows the page `index` (clamped); resolved by the viewer once the layout is known.
    pub(in crate::app) fn go_to_page(&mut self, index: usize) {
        if let Some(doc) = self.doc_mut() {
            doc.goto = Some(index.min(doc.pages.len().saturating_sub(1)));
        }
    }

    /// Next / Previous Page: by a page, in the two-page modes by a spread (#112).
    pub(in crate::app) fn go_relative(&mut self, delta: isize) {
        let two = self.view_mode().two_pages();
        let cover = self.cfg.two_page_cover;
        if let Some(doc) = self.doc() {
            let from = doc.goto.unwrap_or(doc.current);
            let target = view::step_spread(from, delta, doc.pages.len(), two, cover);
            // No further page / spread: no jump (it would scroll back to the top of the row).
            if target != from {
                self.go_to_page(target);
            }
        }
    }
}

#[cfg(test)]
mod password_tests {
    use super::*;

    fn tab() -> DocTab {
        DocTab::new(
            PathBuf::from("locked.pdf"),
            ZoomMode::FitWidth,
            ViewMode::Continuous,
            0,
        )
    }

    #[test]
    fn first_failure_asks_without_complaint() {
        let mut t = tab();
        t.password_needed();
        let p = t.password.as_ref().unwrap();
        assert!(!p.wrong && p.focus && p.input.is_empty());
    }

    #[test]
    fn failure_after_sending_is_a_wrong_password() {
        let mut t = tab();
        t.password_needed();
        t.password.as_mut().unwrap().input = "nope".into();
        assert_eq!(t.take_password().as_deref(), Some("nope"));
        // The typed text is gone from the form as soon as it is taken.
        assert!(t.password.as_ref().unwrap().input.is_empty());
        t.password_needed();
        assert!(t.password.as_ref().unwrap().wrong);
    }

    #[test]
    fn empty_input_sends_nothing() {
        let mut t = tab();
        assert_eq!(t.take_password(), None);
        t.password_needed();
        assert_eq!(t.take_password(), None);
    }
}
