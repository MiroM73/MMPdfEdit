//! The Export Images window (Convert → Export Images…, #21): the chosen pages of the active
//! document as PNG or JPEG files in a folder. The pages are rendered by the PDF worker in strips
//! (as tiles of the viewer, marked with `EXPORT_REVISION`, so the viewer ignores them), put
//! together by `export.rs` and encoded and written on a thread of their own, so the window stays
//! alive and the worker is free for the view between two strips.

use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::export::{self, Format, PageImage};
use crate::pdf::dark::Dark;
use crate::pdf::service::Priority;
use crate::pdf::{RenderSpec, Tile};
use crate::print::{RangeError, parse_range};

/// The `revision` of the tiles of an export; a page is never edited this many times.
pub(in crate::app) const EXPORT_REVISION: u32 = u32::MAX;

/// At most this many encoded pages wait for their file at once.
const MAX_WRITING: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Which {
    #[default]
    All,
    Current,
    Range,
}

/// An export on its way.
struct Job {
    doc: DocId,
    pages: Vec<usize>,
    /// How many pages the document has (the width of the numbers in the names).
    total: usize,
    /// Index into `pages` of the page that is rendered.
    at: usize,
    width: u32,
    height: u32,
    strips: Vec<Tile>,
    /// The strip asked for (index into `strips`).
    strip: usize,
    asked: bool,
    image: PageImage,
    format: Format,
    quality: u8,
    dpi: u32,
    folder: PathBuf,
    stem: String,
    count: usize,
    writing: Vec<Receiver<Result<(), String>>>,
    errors: Vec<String>,
}

#[derive(Default)]
pub(in crate::app) struct ExportDialog {
    which: Which,
    range_text: String,
    folder: Option<PathBuf>,
    error: Option<String>,
    job: Option<Job>,
}

impl ExportDialog {
    /// A run is under way.
    pub(in crate::app) fn running(&self) -> bool {
        self.job.is_some()
    }

    /// The document that is exported.
    #[cfg(test)]
    pub(in crate::app) fn job_doc(&self) -> Option<DocId> {
        self.job.as_ref().map(|j| j.doc)
    }
}

enum Request {
    Browse,
    Start,
    Cancel,
    Close,
}

pub(super) fn range_message(e: &RangeError) -> String {
    match e {
        RangeError::Empty => t!("print.err.empty"),
        RangeError::Syntax(part) => t!("print.err.syntax", part = part),
        RangeError::OutOfRange { page, count } => {
            t!("print.err.out_of_range", page = page, count = count)
        }
        RangeError::Reversed(part) => t!("print.err.reversed", part = part),
    }
}

impl App {
    /// Convert → Export Images…
    pub(in crate::app) fn open_export_dialog(&mut self) {
        self.export_dlg.error = None;
        let busy = self.export_dlg.running();
        self.export_win.open_for(self.here(), busy);
    }

    pub(in crate::app) fn export_window(&mut self, ctx: &egui::Context) {
        self.export_step(ctx);
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("export.title"),
            default_size: [460.0, 400.0],
            min_size: [400.0, 340.0],
            on_top: false,
        };
        let (pages, current) = self
            .doc()
            .map_or((0, 0), |d| (d.pages.len(), d.view.current));
        let mut window = std::mem::replace(&mut self.export_win, ToolWindow::new("export"));
        let mut state = std::mem::take(&mut self.cfg.export_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.export_dlg);
        let mut cfg = (
            self.cfg.export_png,
            self.cfg.export_dpi,
            self.cfg.export_quality,
        );
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = export_ui(ui, &mut dlg, &mut cfg, pages, current);
        });
        self.export_win = window;
        if state != before
            || cfg
                != (
                    self.cfg.export_png,
                    self.cfg.export_dpi,
                    self.cfg.export_quality,
                )
        {
            self.cfg_dirty = true;
        }
        self.cfg.export_window = state;
        (
            self.cfg.export_png,
            self.cfg.export_dpi,
            self.cfg.export_quality,
        ) = cfg;
        self.export_dlg = dlg;
        match request {
            Some(Request::Browse) => {
                let mut dialog = rfd::FileDialog::new().set_title(t!("export.pick"));
                if let Some(dir) = &self.export_dlg.folder {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(folder) = crate::modal::pick_folder(dialog) {
                    self.export_dlg.folder = Some(folder);
                }
            }
            Some(Request::Start) => self.export_start(ctx),
            Some(Request::Cancel) => {
                self.export_dlg.job = None;
                self.info(t!("export.cancelled"));
            }
            Some(Request::Close) => {
                self.export_dlg.job = None;
                self.export_win.close();
            }
            None => {}
        }
    }

    fn export_start(&mut self, ctx: &egui::Context) {
        if let Some(error) = self.other_document(&self.export_win) {
            self.export_dlg.error = Some(error);
            return;
        }
        let Some(tab) = self.win.tab(&self.tabs) else {
            return;
        };
        let Some(doc) = tab.doc.as_ref() else {
            return;
        };
        let dlg = &self.export_dlg;
        let pages = match dlg.which {
            Which::All => (0..doc.pages.len()).collect(),
            Which::Current => vec![doc.view.current],
            Which::Range => match parse_range(&dlg.range_text, doc.pages.len()) {
                Ok(pages) => pages,
                Err(e) => {
                    self.export_dlg.error = Some(range_message(&e));
                    return;
                }
            },
        };
        let folder = dlg
            .folder
            .clone()
            .or_else(|| tab.path.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let stem = tab
            .path
            .file_stem()
            .map_or_else(|| "document".into(), |s| s.to_string_lossy().into_owned());
        let (format, dpi) = (
            if self.cfg.export_png {
                Format::Png
            } else {
                Format::Jpeg
            },
            self.cfg
                .export_dpi
                .clamp(*export::DPI_RANGE.start(), *export::DPI_RANGE.end()),
        );
        // A page too large for the resolution is told before anything is written.
        for &page in &pages {
            let size = doc.pages[page];
            if let Err(export::ExportError::TooLarge { width, height }) =
                export::page_pixels(size.width, size.height, dpi)
            {
                self.export_dlg.error = Some(t!(
                    "export.err.too_large",
                    page = page + 1,
                    width = width,
                    height = height
                ));
                return;
            }
        }
        if let Err(e) = std::fs::create_dir_all(&folder) {
            self.export_dlg.error = Some(t!("export.err.folder", error = e));
            return;
        }
        let id = doc.id;
        self.export_dlg.error = None;
        self.export_dlg.job = Some(Job {
            doc: id,
            pages,
            total: doc.pages.len(),
            at: 0,
            width: 0,
            height: 0,
            strips: Vec::new(),
            strip: 0,
            asked: false,
            image: PageImage::new(1, 1),
            format,
            quality: self.cfg.export_quality.clamp(1, 100),
            dpi,
            folder,
            stem,
            count: 0,
            writing: Vec::new(),
            errors: Vec::new(),
        });
        ctx.request_repaint();
    }

    /// Takes the answers of the writing threads and asks for the next strip.
    fn export_step(&mut self, ctx: &egui::Context) {
        let Some(job) = self.export_dlg.job.as_mut() else {
            return;
        };
        job.writing.retain(|rx| match rx.try_recv() {
            Ok(result) => {
                match result {
                    Ok(()) => job.count += 1,
                    Err(e) => job.errors.push(e),
                }
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                job.errors.push("internal error".into());
                false
            }
        });
        if job.at >= job.pages.len() {
            if job.writing.is_empty() {
                let (count, errors, folder) = (job.count, job.errors.clone(), job.folder.clone());
                self.export_dlg.job = None;
                match errors.first() {
                    Some(e) => self.export_dlg.error = Some(t!("export.err.write", error = e)),
                    None => {
                        self.info(t!("export.done", count = count, folder = folder.display()));
                        self.export_win.close();
                    }
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            return;
        }
        if job.asked {
            return;
        }
        let page = job.pages[job.at];
        if job.strips.is_empty() {
            // A new page: its size, its strips.
            let Some(size) = self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .find(|d| d.id == job.doc)
                .and_then(|d| d.pages.get(page).copied())
            else {
                self.export_dlg.job = None;
                self.export_dlg.error = Some(t!("export.err.moved"));
                return;
            };
            let Ok((w, h)) = export::page_pixels(size.width, size.height, job.dpi) else {
                self.export_dlg.job = None;
                return;
            };
            (job.width, job.height) = (w, h);
            job.strips = export::strips(w, h);
            job.strip = 0;
            job.image = PageImage::new(w, h);
        }
        if job.writing.len() >= MAX_WRITING {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        let spec = RenderSpec {
            doc: job.doc,
            page,
            width: job.width,
            height: job.height,
            tile: job.strips[job.strip],
            dark: Dark::Off,
            revision: EXPORT_REVISION,
            turn: crate::pageview::Turn::R0,
        };
        job.asked = true;
        self.pdf.render(spec, Priority::Normal);
    }

    /// An operation on the pages of `doc` was answered. A run that still draws pages is stopped
    /// when they moved (they are named by number); else the strip is asked for again, the worker
    /// may have dropped it.
    pub(in crate::app) fn export_pages_answered(&mut self, doc: DocId, moved: bool) {
        let Some(job) = self
            .export_dlg
            .job
            .as_mut()
            .filter(|job| job.doc == doc && job.at < job.pages.len())
        else {
            return;
        };
        if moved {
            self.export_dlg.job = None;
            self.export_dlg.error = Some(t!("job.err.pages_changed"));
        } else {
            job.asked = false;
        }
    }

    /// A strip of the export arrived.
    pub(in crate::app) fn export_tile(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<crate::pdf::Bitmap, PdfError>,
    ) {
        let Some(job) = self.export_dlg.job.as_mut() else {
            return;
        };
        let wanted = job.asked
            && job.pages.get(job.at) == Some(&spec.page)
            && job.strips.get(job.strip) == Some(&spec.tile)
            && job.doc == spec.doc;
        if !wanted {
            return;
        }
        job.asked = false;
        let bitmap = match result {
            Ok(bitmap) => bitmap,
            Err(e) => {
                self.export_dlg.job = None;
                self.export_dlg.error = Some(t!("export.err.render", error = format!("{e:?}")));
                return;
            }
        };
        job.image.put(spec.tile, &bitmap);
        job.strip += 1;
        if job.strip >= job.strips.len() {
            // The page is whole: encoded and written on a thread of its own.
            let image = std::mem::replace(&mut job.image, PageImage::new(1, 1));
            let name = export::file_name(&job.stem, spec.page, job.total, job.format);
            let path = job.folder.join(name);
            let (format, quality, dpi) = (job.format, job.quality, job.dpi);
            let (tx, rx) = channel();
            let repaint = ctx.clone();
            let spawned = std::thread::Builder::new()
                .name("pdf-export".into())
                .spawn(move || {
                    let written = image
                        .encode(format, quality, Some(dpi))
                        .map_err(|e| format!("{e:?}"))
                        .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
                    let _ = tx.send(written);
                    repaint.request_repaint();
                });
            match spawned {
                Ok(_) => job.writing.push(rx),
                Err(e) => job.errors.push(e.to_string()),
            }
            job.at += 1;
            job.strips.clear();
        }
        ctx.request_repaint();
    }
}

fn export_ui(
    ui: &mut egui::Ui,
    dlg: &mut ExportDialog,
    cfg: &mut (bool, u32, u8),
    pages: usize,
    current: usize,
) -> Option<Request> {
    let mut request = None;
    let busy = dlg.job.is_some();
    egui::Grid::new("export_grid")
        .num_columns(2)
        .spacing([14.0, 10.0])
        .show(ui, |ui| {
            ui.label(t!("export.pages"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.vertical(|ui| {
                    ui.radio_value(&mut dlg.which, Which::All, t!("export.all", count = pages));
                    ui.radio_value(
                        &mut dlg.which,
                        Which::Current,
                        t!("export.current", page = current + 1),
                    );
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut dlg.which, Which::Range, t!("export.range"));
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut dlg.range_text)
                                .hint_text(t!("insert.pages.hint"))
                                .desired_width(uizoom::px(ui.ctx(), 150.0)),
                        );
                        if edit.changed() {
                            dlg.which = Which::Range;
                        }
                    });
                });
            });
            ui.end_row();

            ui.label(t!("export.format"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut cfg.0, true, "PNG");
                    ui.radio_value(&mut cfg.0, false, "JPEG");
                });
            });
            ui.end_row();

            ui.label(t!("export.dpi"));
            ui.add_enabled(
                !busy,
                egui::DragValue::new(&mut cfg.1)
                    .range(export::DPI_RANGE)
                    .suffix(" dpi"),
            );
            ui.end_row();

            if !cfg.0 {
                ui.label(t!("export.quality"));
                ui.add_enabled(!busy, egui::Slider::new(&mut cfg.2, 10..=100));
                ui.end_row();
            }

            ui.label(t!("export.folder"));
            ui.horizontal(|ui| {
                let text = dlg
                    .folder
                    .as_ref()
                    .map_or_else(|| t!("export.folder.same"), |p| p.display().to_string());
                ui.add(egui::Label::new(text).truncate());
                if ui
                    .add_enabled(!busy, egui::Button::new(t!("insert.browse")))
                    .clicked()
                {
                    request = Some(Request::Browse);
                }
            });
            ui.end_row();
        });
    ui.add_space(4.0);
    ui.label(egui::RichText::new(t!("export.note")).weak());
    ui.add_space(8.0);
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    if let Some(job) = &dlg.job {
        let done = job.at as f32 + job.strip as f32 / job.strips.len().max(1) as f32;
        ui.add(
            egui::ProgressBar::new(done / job.pages.len().max(1) as f32).text(t!(
                "export.progress",
                page = (job.at + 1).min(job.pages.len()),
                count = job.pages.len()
            )),
        );
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            if busy {
                if ui.button(t!("export.cancel")).clicked() {
                    request = Some(Request::Cancel);
                }
            } else if ui
                .add_enabled(pages > 0, egui::Button::new(t!("export.start")))
                .clicked()
            {
                request = Some(Request::Start);
            }
            if ui.button(t!("insert.close")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}
