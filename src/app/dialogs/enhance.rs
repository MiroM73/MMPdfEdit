//! The Enhance Scans window (Convert → Enhance Scans…, #18): the chosen pages are drawn by the PDF
//! worker (strips, as for OCR, marked with `ENHANCE_REVISION`), put together, and enhanced on a
//! thread of their own (`enhance.rs`: crop the dark edges, deskew, levels, despeckle, black and
//! white). *Preview* does the same for one page at a low resolution and shows it before / after.
//! The result replaces the pages in one `PageOp::Replace` (#90): one undo step, the order and the
//! labels stay. The chosen pages are named by slot id, so pages moved or deleted meanwhile are
//! found where they are (or skipped).

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use super::ocr::{Which, range_message};
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::config::EnhanceSettings;
use crate::enhance::{self, Options};
use crate::export::{self, PageImage};
use crate::pdf::dark::Dark;
use crate::pdf::edit::{ImportSet, PageId, PageOp};
use crate::pdf::service::Priority;
use crate::pdf::{RenderSpec, Tile};
use crate::print::parse_range;
use crate::scan::{self, ColorMode, ScanImage, ScannedPage};

/// The `revision` of the tiles of an enhance run (two below the export's).
pub(in crate::app) const ENHANCE_REVISION: u32 = u32::MAX - 2;

/// At most this many pictures wait for the thread at once (a picture is large).
const MAX_WAITING: usize = 2;
/// The preview is drawn at this resolution and shown at most this large on a side.
const PREVIEW_DPI: u32 = 100;
const PREVIEW_SIDE: u32 = 330;
/// The resolutions offered.
const DPIS: [u32; 3] = [150, 200, 300];

type Thumb = (u32, u32, Vec<u8>);

enum Output {
    Page(Box<ScannedPage>),
    Preview { before: Thumb, after: Thumb },
}

type Answer = (usize, Result<Output, String>);
type Worker = (Sender<(usize, PageImage)>, Receiver<Answer>);

struct Job {
    doc: DocId,
    /// The chosen pages by slot id (see `DocEdit::slot_of`); `pages` holds where they were when
    /// last looked up.
    slots: Vec<PageId>,
    /// The page structure of the document when the strip being waited for was asked: a page
    /// operation drops the requests of the worker without an answer, so the strip is asked again.
    seen: Option<crate::pdf::edit::PageState>,
    pages: Vec<usize>,
    at: usize,
    width: u32,
    height: u32,
    strips: Vec<Tile>,
    strip: usize,
    asked: bool,
    image: PageImage,
    dpi: u32,
    preview: bool,
    to_worker: Sender<(usize, PageImage)>,
    from_worker: Receiver<Answer>,
    waiting: usize,
    done: Vec<(usize, ScannedPage)>,
    shown: Option<(Thumb, Thumb)>,
    error: Option<String>,
}

/// The replacement that is being sent.
struct Replacing {
    doc: DocId,
    op: PageOp,
    /// The revision of the document's edits when the operation was sent.
    sent: Option<u64>,
    count: usize,
    since: std::time::Instant,
}

struct Preview {
    before: egui::TextureHandle,
    after: egui::TextureHandle,
}

#[derive(Default)]
pub(in crate::app) struct EnhanceDialog {
    which: Which,
    range_text: String,
    error: Option<String>,
    job: Option<Job>,
    replacing: Option<Replacing>,
    preview: Option<Preview>,
}

impl EnhanceDialog {
    /// A run is under way.
    pub(in crate::app) fn running(&self) -> bool {
        self.job.is_some() || self.replacing.is_some()
    }
}

enum Request {
    Start,
    Preview,
    Cancel,
    Close,
}

fn options_of(s: &EnhanceSettings) -> Options {
    Options {
        crop_edges: s.crop_edges,
        deskew: s.deskew,
        auto_levels: s.auto_levels,
        brightness: s.brightness,
        contrast: s.contrast,
        despeckle: s.despeckle,
        black_white: ColorMode::from_number(s.mode) == ColorMode::BlackWhite,
        threshold: if s.auto_threshold { 0 } else { s.threshold },
    }
}

/// A picture made grey (for the preview of the grey mode).
fn greyed(mut t: Thumb) -> Thumb {
    for px in t.2.as_chunks_mut::<3>().0 {
        *px = [scan::luma(px); 3];
    }
    t
}

fn process(
    image: PageImage,
    dpi: u32,
    s: &EnhanceSettings,
    preview: bool,
) -> Result<Output, String> {
    let source = ScanImage {
        width: image.width,
        height: image.height,
        dpi_x: dpi as f32,
        dpi_y: dpi as f32,
        rgb: image.into_rgb(),
    };
    let mode = ColorMode::from_number(s.mode);
    if preview {
        let before = scan::thumbnail_to(&source, PREVIEW_SIDE);
        let done = enhance::enhance(source, &options_of(s));
        let mut after = scan::thumbnail_to(&done, PREVIEW_SIDE);
        if mode == ColorMode::Grey {
            after = greyed(after);
        }
        return Ok(Output::Preview { before, after });
    }
    let done = enhance::enhance(source, &options_of(s));
    scan::encode_page(&done, mode, s.quality).map(|page| Output::Page(Box::new(page)))
}

/// The thread that enhances the pictures it is sent until the job lets go of the sender.
fn spawn_worker(
    ctx: &egui::Context,
    settings: EnhanceSettings,
    dpi: u32,
    preview: bool,
) -> Option<Worker> {
    let (to_worker, pictures) = channel::<(usize, PageImage)>();
    let (answers, from_worker) = channel();
    let repaint = ctx.clone();
    std::thread::Builder::new()
        .name("pdf-enhance".into())
        .spawn(move || {
            while let Ok((page, image)) = pictures.recv() {
                let result = process(image, dpi, &settings, preview);
                if answers.send((page, result)).is_err() {
                    break;
                }
                repaint.request_repaint();
            }
        })
        .ok()?;
    Some((to_worker, from_worker))
}

/// The replacement of the pages as one operation: `done` holds the index into the job's pages
/// and the enhanced page.
fn replace_op(slots: &[PageId], done: Vec<(usize, ScannedPage)>) -> PageOp {
    let mut done = done;
    done.sort_by_key(|(at, _)| *at);
    let targets = done
        .iter()
        .enumerate()
        .map(|(k, (at, _))| (slots[*at], k))
        .collect();
    let pages = done.into_iter().map(|(_, page)| page).collect();
    PageOp::Replace {
        targets,
        set: Arc::new(ImportSet::from_scans(pages)),
    }
}

impl App {
    /// Convert → Enhance Scans…
    pub(in crate::app) fn open_enhance_dialog(&mut self) {
        self.enhance_dlg.error = None;
        self.enhance_win.open();
    }

    pub(in crate::app) fn enhance_window(&mut self, ctx: &egui::Context) {
        self.enhance_step(ctx);
        self.enhance_replace_step(ctx);
        if !self.enhance_win.is_open() {
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("enhance.title"),
            default_size: [560.0, 640.0],
            min_size: [480.0, 480.0],
            on_top: false,
        };
        let (pages, current) = self.doc().map_or((0, 0), |d| (d.pages.len(), d.current));
        let mut window = std::mem::replace(&mut self.enhance_win, ToolWindow::new("enhance"));
        let mut state = std::mem::take(&mut self.cfg.enhance_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.enhance_dlg);
        let mut settings = self.cfg.enhance.clone();
        let before_settings = settings.clone();
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = enhance_ui(ui, &mut dlg, &mut settings, pages, current);
        });
        self.enhance_win = window;
        if state != before || settings != before_settings {
            self.cfg_dirty = true;
        }
        self.cfg.enhance_window = state;
        self.cfg.enhance = settings;
        self.enhance_dlg = dlg;
        match request {
            Some(Request::Start) => self.enhance_start(ctx, false),
            Some(Request::Preview) => self.enhance_start(ctx, true),
            // Only the drawing and enhancing stops: once the replacement has begun it goes on to
            // the end (stopped between an insertion and its deletion it would leave both pages).
            Some(Request::Cancel) => {
                self.enhance_dlg.job = None;
                self.info(t!("enhance.cancelled"));
            }
            Some(Request::Close) => {
                self.enhance_dlg.job = None;
                if self.enhance_dlg.replacing.is_none() {
                    self.enhance_win.close();
                }
            }
            None => {}
        }
    }

    fn enhance_start(&mut self, ctx: &egui::Context, preview: bool) {
        if self.printing_active() {
            self.enhance_dlg.error = Some(t!("edit.error.printing"));
            return;
        }
        let Some(doc) = self.tabs.get(self.active).and_then(|t| t.doc.as_ref()) else {
            return;
        };
        if !preview && !doc.edit.pages_allowed {
            self.enhance_dlg.error = Some(t!("edit.error.pages_forbidden"));
            return;
        }
        let dlg = &self.enhance_dlg;
        let mut pages: Vec<usize> = match dlg.which {
            Which::All => (0..doc.pages.len()).collect(),
            Which::Current => vec![doc.current],
            Which::Range => match parse_range(&dlg.range_text, doc.pages.len()) {
                Ok(pages) => pages,
                Err(e) => {
                    self.enhance_dlg.error = Some(range_message(&e));
                    return;
                }
            },
        };
        if preview {
            // One page: the one in view when it is among the chosen ones, else the first.
            let first = pages.contains(&doc.current).then_some(doc.current);
            pages = vec![first.unwrap_or(pages[0])];
        }
        let settings = self.cfg.enhance.clone();
        let dpi = if preview {
            PREVIEW_DPI
        } else {
            settings.dpi.clamp(DPIS[0], DPIS[DPIS.len() - 1])
        };
        let Some((to_worker, from_worker)) = spawn_worker(ctx, settings, dpi, preview) else {
            self.enhance_dlg.error = Some(t!("enhance.err.thread"));
            return;
        };
        let id = doc.id;
        let slots: Vec<PageId> = pages.iter().map(|&p| doc.edit.slot_of(p)).collect();
        self.enhance_dlg.error = None;
        self.enhance_dlg.job = Some(Job {
            doc: id,
            slots,
            seen: None,
            pages,
            at: 0,
            width: 0,
            height: 0,
            strips: Vec::new(),
            strip: 0,
            asked: false,
            image: PageImage::new(1, 1),
            dpi,
            preview,
            to_worker,
            from_worker,
            waiting: 0,
            done: Vec::new(),
            shown: None,
            error: None,
        });
        ctx.request_repaint();
    }

    /// Takes what the thread made and asks for the next strip; finishes the run.
    fn enhance_step(&mut self, ctx: &egui::Context) {
        let Some(job) = self.enhance_dlg.job.as_mut() else {
            return;
        };
        loop {
            match job.from_worker.try_recv() {
                Ok((page, result)) => {
                    job.waiting = job.waiting.saturating_sub(1);
                    match result {
                        Ok(Output::Page(made)) => job.done.push((page, *made)),
                        Ok(Output::Preview { before, after }) => job.shown = Some((before, after)),
                        Err(e) => job.error = Some(e),
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    job.error
                        .get_or_insert_with(|| "the enhancing thread ended".into());
                    job.waiting = 0;
                    break;
                }
            }
        }
        if let Some(e) = job.error.take() {
            self.enhance_dlg.job = None;
            self.enhance_dlg.error = Some(t!("enhance.err.failed", error = e));
            return;
        }
        if job.at >= job.pages.len() {
            if job.waiting == 0 {
                self.enhance_finish(ctx);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        }
        if job.asked {
            let now = self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .find(|d| d.id == job.doc)
                .map(|d| &d.edit.pages);
            if now.is_some_and(|p| job.seen.as_ref() != Some(p)) {
                // The pages were reorganised: ask again for this page (found by its slot).
                job.asked = false;
                job.strips.clear();
                ctx.request_repaint();
            }
            return;
        }
        if job.waiting >= MAX_WAITING {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if job.strips.is_empty() {
            // The page is where its slot is now (it may have been moved); one that is gone is
            // skipped.
            let slot = job.slots[job.at];
            let doc = self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .find(|d| d.id == job.doc);
            let Some(doc) = doc else {
                self.enhance_dlg.job = None;
                self.enhance_dlg.error = Some(t!("export.err.moved"));
                return;
            };
            let Some(view) = doc.edit.view_of_slot(slot) else {
                job.at += 1;
                ctx.request_repaint();
                return;
            };
            job.pages[job.at] = view;
            let Some(size) = doc.pages.get(view).copied() else {
                job.at += 1;
                ctx.request_repaint();
                return;
            };
            // Never above what a picture may be (very large pages are drawn coarser).
            job.dpi = job.dpi.min(crate::ocr::dpi_for(size.width, size.height));
            let Ok((w, h)) = export::page_pixels(size.width, size.height, job.dpi) else {
                self.enhance_dlg.job = None;
                self.enhance_dlg.error = Some(t!("enhance.err.large", page = view + 1));
                return;
            };
            (job.width, job.height) = (w, h);
            job.strips = export::strips(w, h);
            job.strip = 0;
            job.image = PageImage::new(w, h);
        }
        let page = job.pages[job.at];
        let spec = RenderSpec {
            doc: job.doc,
            page,
            width: job.width,
            height: job.height,
            tile: job.strips[job.strip],
            dark: Dark::Off,
            revision: ENHANCE_REVISION,
        };
        job.asked = true;
        job.seen = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .find(|d| d.id == job.doc)
            .map(|d| d.edit.pages.clone());
        self.pdf.render(spec, Priority::Normal);
    }

    /// A strip of the run arrived.
    pub(in crate::app) fn enhance_tile(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<crate::pdf::Bitmap, PdfError>,
    ) {
        let Some(job) = self.enhance_dlg.job.as_mut() else {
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
                self.enhance_dlg.job = None;
                self.enhance_dlg.error = Some(t!("export.err.render", error = format!("{e:?}")));
                return;
            }
        };
        job.image.put(spec.tile, &bitmap);
        job.strip += 1;
        if job.strip >= job.strips.len() {
            let image = std::mem::replace(&mut job.image, PageImage::new(1, 1));
            if job.to_worker.send((job.at, image)).is_ok() {
                job.waiting += 1;
            }
            job.at += 1;
            job.strips.clear();
        }
        ctx.request_repaint();
    }

    /// Every page is made: show the preview, or start the replacement.
    fn enhance_finish(&mut self, ctx: &egui::Context) {
        let Some(job) = self.enhance_dlg.job.take() else {
            return;
        };
        if job.preview {
            if let Some((before, after)) = job.shown {
                let texture = |name: &str, (w, h, rgb): Thumb| {
                    ctx.load_texture(
                        name,
                        egui::ColorImage::from_rgb([w as usize, h as usize], &rgb),
                        egui::TextureOptions::LINEAR,
                    )
                };
                self.enhance_dlg.preview = Some(Preview {
                    before: texture("enhance_before", before),
                    after: texture("enhance_after", after),
                });
            }
            return;
        }
        if job.done.is_empty() {
            self.enhance_dlg.error = Some(t!("export.err.moved"));
            return;
        }
        let count = job.done.len();
        self.enhance_dlg.replacing = Some(Replacing {
            doc: job.doc,
            op: replace_op(&job.slots, job.done),
            sent: None,
            count,
            since: std::time::Instant::now(),
        });
        ctx.request_repaint();
    }

    /// Sends the replacement when the session takes it, then waits for the answer (the revision
    /// of the document's edits moves on when it was done; a refusal does not move it).
    fn enhance_replace_step(&mut self, ctx: &egui::Context) {
        let Some(mut replacing) = self.enhance_dlg.replacing.take() else {
            return;
        };
        let Some(doc) = self.doc_by_id(replacing.doc) else {
            self.enhance_dlg.error = Some(t!("export.err.moved"));
            return;
        };
        match replacing.sent {
            None => {
                if doc.edit.request_pages(replacing.op.clone()) {
                    replacing.sent = Some(doc.edit.revision);
                    replacing.since = std::time::Instant::now();
                } else if replacing.since.elapsed().as_secs() > 30 {
                    self.enhance_dlg.error = Some(t!("enhance.err.replace"));
                    return;
                }
            }
            Some(revision) => {
                if !doc.edit.pages_pending() {
                    if doc.edit.revision == revision {
                        self.enhance_dlg.error = Some(t!("enhance.err.replace"));
                    } else {
                        let count = replacing.count;
                        self.info(t!("enhance.done", count = count));
                        self.enhance_win.close();
                    }
                    return;
                }
                if replacing.since.elapsed().as_secs() > 30 {
                    self.enhance_dlg.error = Some(t!("enhance.err.replace"));
                    return;
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        self.enhance_dlg.replacing = Some(replacing);
    }
}

fn enhance_ui(
    ui: &mut egui::Ui,
    dlg: &mut EnhanceDialog,
    s: &mut EnhanceSettings,
    pages: usize,
    current: usize,
) -> Option<Request> {
    let mut request = None;
    let busy = dlg.job.is_some() || dlg.replacing.is_some();
    egui::Grid::new("enhance_grid")
        .num_columns(2)
        .spacing([14.0, 8.0])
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
                                .desired_width(150.0),
                        );
                        if edit.changed() {
                            dlg.which = Which::Range;
                        }
                    });
                });
            });
            ui.end_row();

            ui.label(t!("enhance.steps"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.vertical(|ui| {
                    ui.checkbox(&mut s.crop_edges, t!("enhance.crop"));
                    ui.checkbox(&mut s.deskew, t!("enhance.deskew"));
                    ui.checkbox(&mut s.auto_levels, t!("enhance.levels"));
                    ui.checkbox(&mut s.despeckle, t!("enhance.despeckle"));
                });
            });
            ui.end_row();

            ui.label(t!("enhance.brightness"));
            ui.add_enabled(!busy, egui::Slider::new(&mut s.brightness, -100..=100));
            ui.end_row();
            ui.label(t!("enhance.contrast"));
            ui.add_enabled(!busy, egui::Slider::new(&mut s.contrast, -100..=100));
            ui.end_row();

            ui.label(t!("scan.mode"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    for (mode, name) in [
                        (ColorMode::Colour, t!("scan.mode.colour")),
                        (ColorMode::Grey, t!("scan.mode.grey")),
                        (ColorMode::BlackWhite, t!("scan.mode.bw")),
                    ] {
                        ui.selectable_value(&mut s.mode, mode.number(), name);
                    }
                });
            });
            ui.end_row();

            let bw = ColorMode::from_number(s.mode) == ColorMode::BlackWhite;
            ui.label(t!("enhance.threshold"));
            ui.add_enabled_ui(!busy && bw, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.auto_threshold, t!("enhance.threshold.auto"));
                    ui.add_enabled(
                        !s.auto_threshold,
                        egui::Slider::new(&mut s.threshold, 1..=254),
                    );
                });
            });
            ui.end_row();

            ui.label(t!("scan.quality"));
            ui.add_enabled(!busy && !bw, egui::Slider::new(&mut s.quality, 40..=100));
            ui.end_row();

            ui.label(t!("scan.resolution"));
            ui.add_enabled_ui(!busy, |ui| {
                egui::ComboBox::from_id_salt("enhance_dpi")
                    .selected_text(t!("scan.dpi", dpi = s.dpi))
                    .show_ui(ui, |ui| {
                        for d in DPIS {
                            ui.selectable_value(&mut s.dpi, d, t!("scan.dpi", dpi = d));
                        }
                    });
            });
            ui.end_row();
        });
    ui.add_space(4.0);
    ui.label(egui::RichText::new(t!("enhance.note")).weak());
    ui.add_space(6.0);
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    if let Some(job) = &dlg.job {
        let drawn = job.at as f32 + job.strip as f32 / job.strips.len().max(1) as f32;
        ui.add(
            egui::ProgressBar::new(drawn / job.pages.len().max(1) as f32).text(t!(
                "export.progress",
                page = (job.at + 1).min(job.pages.len()),
                count = job.pages.len()
            )),
        );
    } else if dlg.replacing.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(t!("enhance.replacing"));
        });
    }
    ui.horizontal(|ui| {
        if busy {
            // Not while the pages are being replaced (see `enhance_window`).
            if ui
                .add_enabled(
                    dlg.replacing.is_none(),
                    egui::Button::new(t!("export.cancel")),
                )
                .clicked()
            {
                request = Some(Request::Cancel);
            }
        } else {
            if ui
                .add_enabled(pages > 0, egui::Button::new(t!("enhance.preview")))
                .clicked()
            {
                request = Some(Request::Preview);
            }
            if ui
                .add_enabled(pages > 0, egui::Button::new(t!("enhance.start")))
                .clicked()
            {
                request = Some(Request::Start);
            }
        }
        if ui
            .add_enabled(
                dlg.replacing.is_none(),
                egui::Button::new(t!("insert.close")),
            )
            .clicked()
        {
            request = Some(Request::Close);
        }
    });
    if let Some(preview) = &dlg.preview {
        ui.separator();
        egui::ScrollArea::both().show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for (title, texture) in [
                    (t!("enhance.before"), &preview.before),
                    (t!("enhance.after"), &preview.after),
                ] {
                    ui.vertical(|ui| {
                        ui.label(title);
                        ui.add(egui::Image::new((texture.id(), texture.size_vec2())));
                    });
                }
            });
        });
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> ScannedPage {
        let image = ScanImage {
            width: 4,
            height: 4,
            dpi_x: 150.0,
            dpi_y: 150.0,
            rgb: vec![255; 48],
        };
        scan::encode_page(&image, ColorMode::Colour, 80).unwrap()
    }

    #[test]
    fn the_replacement_names_the_pages_by_slot_in_the_order_of_the_job() {
        let done = vec![(2, page()), (0, page()), (1, page())];
        // The job's pages were slots 7, 3 and 9.
        let PageOp::Replace { targets, set } = replace_op(&[7, 3, 9], done) else {
            unreachable!()
        };
        assert_eq!(targets, vec![(7, 0), (3, 1), (9, 2)]);
        assert_eq!(set.len(), 3);
    }
}
