//! The open document: opening (dialog, drag and drop, command line), the answers of the PDF
//! worker (opened, rendered tile), page navigation and zoom commands.
//!
//! One document at a time for now; the document tabs (#4) turn `App::doc` into a list.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::app::*;
use crate::pdf::service::CancelToken;
use crate::pdf::{DocId, PageSize, RenderSpec};
use crate::tilecache::TileCache;
use crate::view::{self, ViewMode, ZoomMode};

/// How many tile requests may be waiting in the worker at once.
pub(in crate::app) const MAX_PENDING_TILES: usize = 96;

/// A document shown in the view.
pub(in crate::app) struct DocView {
    pub id: DocId,
    pub path: PathBuf,
    pub pages: Vec<PageSize>,
    /// The page shown (single mode) or the one in the middle of the view (continuous mode).
    pub current: usize,
    /// Rendered tiles as textures, bounded by `Config::tile_cache_mb`.
    pub tiles: TileCache<RenderSpec, egui::TextureHandle>,
    /// Tiles asked for and not delivered yet.
    pub pending: HashMap<RenderSpec, CancelToken>,
    /// Scroll position and content size of the last frame (to keep the place when zooming).
    pub scroll: egui::Vec2,
    pub content: egui::Vec2,
    /// The zoom (percent) of the last frame.
    pub percent: f32,
    /// Scroll to this offset in the next frame.
    pub jump: Option<egui::Vec2>,
    /// Show this page in the next frame (resolved when the layout is known).
    pub goto: Option<usize>,
    /// After a jump to a page: that page stays the current one until the user scrolls away from
    /// the vertical offset the jump ended at (a page at the top of the view is "the" page even when
    /// shorter than the view, or when the end of the document stops the scrolling short).
    pub sticky: Option<(usize, f32)>,
}

impl DocView {
    fn new(id: DocId, path: PathBuf, pages: Vec<PageSize>, cache_bytes: usize) -> Self {
        Self {
            id,
            path,
            pages,
            current: 0,
            tiles: TileCache::new(cache_bytes),
            pending: HashMap::new(),
            scroll: egui::Vec2::ZERO,
            content: egui::Vec2::ZERO,
            percent: 0.0,
            jump: None,
            goto: None,
            sticky: None,
        }
    }

    /// File name for messages and the window title.
    pub fn name(&self) -> String {
        file_name(&self.path)
    }
}

pub(in crate::app) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl App {
    /// Asks the worker to open a file; the document appears when the answer arrives.
    pub(in crate::app) fn open_file(&mut self, path: PathBuf) {
        self.opening = Some(self.pdf.open(path, None));
    }

    /// File → Open: the file dialog, then `open_file`.
    pub(in crate::app) fn open_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("dialog.open_pdf"))
            .add_filter(t!("filter.pdf"), &["pdf"]);
        if let Some(dir) = self.doc.as_ref().and_then(|d| d.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open_file(path);
        }
    }

    /// Opens the first PDF dropped on the window.
    pub(in crate::app) fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let pdf = dropped
            .into_iter()
            .map(|f| f.path().to_path_buf())
            .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")));
        if let Some(path) = pdf {
            self.open_file(path);
        }
    }

    /// Takes the answers the PDF worker has queued (called every frame, cheap when there are none).
    pub(in crate::app) fn poll_pdf(&mut self, ctx: &egui::Context) {
        while let Some(response) = self.pdf.poll() {
            match response {
                Response::Ready { engine } => {
                    self.info(t!("status.pdf_engine", engine = engine));
                }
                Response::Unavailable(e) => {
                    self.info(t!("error.pdf_engine", error = e));
                }
                Response::Opened { doc, path, result } => {
                    self.document_opened(ctx, doc, path, result)
                }
                Response::Rendered { spec, result } => self.tile_rendered(ctx, spec, result),
            }
        }
    }

    fn document_opened(
        &mut self,
        ctx: &egui::Context,
        id: DocId,
        path: PathBuf,
        result: Result<crate::pdf::DocInfo, PdfError>,
    ) {
        if self.opening != Some(id) {
            // Superseded by a newer open: forget it.
            if result.is_ok() {
                self.pdf.close(id);
            }
            return;
        }
        self.opening = None;
        let name = file_name(&path);
        match result {
            Ok(info) => {
                self.close_document();
                let cache = self.cfg.tile_cache_mb as usize * 1024 * 1024;
                let doc = DocView::new(id, path, info.pages, cache);
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                    "{} – {}",
                    doc.name(),
                    base_title()
                )));
                self.doc = Some(doc);
            }
            Err(PdfError::NotPdf) => self.info(t!("error.not_pdf", file = name)),
            Err(PdfError::Password) => self.info(t!("error.pdf_password", file = name)),
            Err(e) => self.info(t!("error.open_pdf", file = name, error = e)),
        }
    }

    fn tile_rendered(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<crate::pdf::Bitmap, PdfError>,
    ) {
        let Some(doc) = self.doc.as_mut().filter(|d| d.id == spec.doc) else {
            return;
        };
        doc.pending.remove(&spec);
        let Ok(bmp) = result else { return };
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [bmp.width as usize, bmp.height as usize],
            &bmp.rgba,
        );
        let name = format!("tile {} {} {:?}", spec.doc, spec.page, spec.tile);
        let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
        doc.tiles.insert(spec, texture, bmp.rgba.len());
    }

    /// Closes the open document (frees its textures and its memory in the worker).
    pub(in crate::app) fn close_document(&mut self) {
        if let Some(doc) = self.doc.take() {
            for token in doc.pending.values() {
                token.cancel();
            }
            self.pdf.close(doc.id);
        }
    }

    /// The zoom mode as set in the view settings.
    pub(in crate::app) fn zoom_mode(&self) -> ZoomMode {
        ZoomMode::from_config(&self.cfg.zoom_mode, self.cfg.zoom_percent)
    }

    pub(in crate::app) fn view_mode(&self) -> ViewMode {
        if self.cfg.view_continuous {
            ViewMode::Continuous
        } else {
            ViewMode::Single
        }
    }

    pub(in crate::app) fn set_zoom_mode(&mut self, mode: ZoomMode) {
        let (name, percent) = mode.to_config();
        self.cfg.zoom_mode = name.to_owned();
        self.cfg.zoom_percent = percent;
        self.cfg_dirty = true;
    }

    /// Zoom In / Zoom Out: from the zoom shown now to the next step.
    pub(in crate::app) fn step_zoom(&mut self, up: bool) {
        let Some(doc) = &self.doc else { return };
        let target = view::step_zoom(doc.percent, up);
        self.set_zoom_mode(ZoomMode::Percent(target));
    }

    pub(in crate::app) fn set_continuous(&mut self, continuous: bool) {
        if self.cfg.view_continuous == continuous {
            return;
        }
        self.cfg.view_continuous = continuous;
        self.cfg_dirty = true;
        if let Some(doc) = &mut self.doc {
            // Stay on the page that is shown.
            doc.goto = Some(doc.current);
        }
    }

    /// Shows the page `index` (clamped); resolved by the viewer once the layout is known.
    pub(in crate::app) fn go_to_page(&mut self, index: usize) {
        if let Some(doc) = &mut self.doc {
            doc.goto = Some(index.min(doc.pages.len().saturating_sub(1)));
        }
    }

    pub(in crate::app) fn go_relative(&mut self, delta: isize) {
        if let Some(doc) = &self.doc {
            let target = doc.goto.unwrap_or(doc.current).saturating_add_signed(delta);
            self.go_to_page(target);
        }
    }
}
