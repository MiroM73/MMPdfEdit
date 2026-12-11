//! The Enhance Scans window (Convert → Enhance Scans…, #18): the chosen pages are drawn by the PDF
//! worker (strips, as for OCR, marked with `ENHANCE_REVISION`), put together, and enhanced on a
//! thread of their own (`enhance.rs`: crop the dark edges, deskew, levels, despeckle, black and
//! white). *Preview* does the same for one page at a low resolution and shows it before / after.
//! The result replaces the pages: each run of chosen pages is a `PageOp::Insert` of the enhanced
//! pictures followed by a `PageOp::Delete` of the originals (two undo steps per run), sent one at
//! a time because the edit session takes one page operation at once.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use super::ocr::{Which, range_message};
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::config::EnhanceSettings;
use crate::enhance::{self, Options};
use crate::export::{self, PageImage};
use crate::pdf::dark::Dark;
use crate::pdf::edit::{ImportSet, PageOp};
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
    total: usize,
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

/// One page operation of the replacement and the page counts around it.
struct Step {
    op: PageOp,
    before: usize,
    after: usize,
}

/// The replacement that is being sent, operation after operation.
struct Replacing {
    doc: DocId,
    steps: VecDeque<Step>,
    sent: bool,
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

/// The replacement of the pages as page operations: for each run of consecutive pages (the last
/// run first, so that the numbers of the earlier ones stay) the enhanced pages are inserted before
/// the run and the originals, which moved behind them, are deleted.
fn replacement_steps(total: usize, mut done: Vec<(usize, ScannedPage)>) -> VecDeque<Step> {
    done.sort_by_key(|(page, _)| *page);
    let mut runs: Vec<Vec<(usize, ScannedPage)>> = Vec::new();
    for item in done {
        match runs.last_mut() {
            Some(run) if run.last().is_some_and(|(p, _)| p + 1 == item.0) => run.push(item),
            _ => runs.push(vec![item]),
        }
    }
    let mut steps = VecDeque::new();
    for run in runs.into_iter().rev() {
        let (start, n) = (run[0].0, run.len());
        let pages = run.into_iter().map(|(_, page)| page).collect();
        steps.push_back(Step {
            op: PageOp::Insert {
                set: Arc::new(ImportSet::from_scans(pages)),
                at: start,
            },
            before: total,
            after: total + n,
        });
        steps.push_back(Step {
            op: PageOp::Delete {
                pages: (start + n..start + 2 * n).collect(),
            },
            before: total + n,
            after: total,
        });
    }
    steps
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
        let (id, total) = (doc.id, doc.pages.len());
        self.enhance_dlg.error = None;
        self.enhance_dlg.job = Some(Job {
            doc: id,
            total,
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
            return;
        }
        if job.waiting >= MAX_WAITING {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let page = job.pages[job.at];
        if job.strips.is_empty() {
            let Some(size) = self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .find(|d| d.id == job.doc)
                .filter(|d| d.pages.len() == job.total)
                .and_then(|d| d.pages.get(page).copied())
            else {
                self.enhance_dlg.job = None;
                self.enhance_dlg.error = Some(t!("export.err.moved"));
                return;
            };
            // Never above what a picture may be (very large pages are drawn coarser).
            job.dpi = job.dpi.min(crate::ocr::dpi_for(size.width, size.height));
            let Ok((w, h)) = export::page_pixels(size.width, size.height, job.dpi) else {
                self.enhance_dlg.job = None;
                self.enhance_dlg.error = Some(t!("enhance.err.large", page = page + 1));
                return;
            };
            (job.width, job.height) = (w, h);
            job.strips = export::strips(w, h);
            job.strip = 0;
            job.image = PageImage::new(w, h);
        }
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
            if job.to_worker.send((spec.page, image)).is_ok() {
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
        let still_same = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .any(|d| d.id == job.doc && d.pages.len() == job.total);
        if !still_same {
            self.enhance_dlg.error = Some(t!("export.err.moved"));
            return;
        }
        let count = job.done.len();
        self.enhance_dlg.replacing = Some(Replacing {
            doc: job.doc,
            steps: replacement_steps(job.total, job.done),
            sent: false,
            count,
            since: std::time::Instant::now(),
        });
        ctx.request_repaint();
    }

    /// Sends the next page operation of the replacement when the one before has been answered
    /// (every operation changes the number of pages, which tells that it was).
    fn enhance_replace_step(&mut self, ctx: &egui::Context) {
        let Some(mut replacing) = self.enhance_dlg.replacing.take() else {
            return;
        };
        let Some(doc) = self.doc_by_id(replacing.doc) else {
            self.enhance_dlg.error = Some(t!("export.err.moved"));
            return;
        };
        let len = doc.pages.len();
        loop {
            let Some(step) = replacing.steps.front() else {
                let count = replacing.count;
                self.info(t!("enhance.done", count = count));
                self.enhance_win.close();
                return;
            };
            if replacing.sent && len == step.after {
                replacing.steps.pop_front();
                replacing.sent = false;
                continue;
            }
            if replacing.sent {
                // Still on its way (or refused: that does not come back, so stop waiting).
                if len != step.before || replacing.since.elapsed().as_secs() > 30 {
                    self.enhance_dlg.error = Some(t!("enhance.err.replace"));
                    return;
                }
            } else if len != step.before {
                self.enhance_dlg.error = Some(t!("enhance.err.replace"));
                return;
            } else if doc.edit.request_pages(step.op.clone()) {
                replacing.sent = true;
                replacing.since = std::time::Instant::now();
            }
            break;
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
    fn each_run_of_pages_is_inserted_and_then_deleted_last_run_first() {
        let done = vec![(5, page()), (1, page()), (2, page())];
        let steps: Vec<Step> = replacement_steps(8, done).into();
        assert_eq!(steps.len(), 4);
        let shape = |s: &Step| match &s.op {
            PageOp::Insert { at, .. } => (true, vec![*at], s.before, s.after),
            PageOp::Delete { pages } => (false, pages.clone(), s.before, s.after),
            _ => unreachable!(),
        };
        // The run {5}: insert before 5 (8 -> 9 pages), delete the original, now page 6.
        assert_eq!(shape(&steps[0]), (true, vec![5], 8, 9));
        assert_eq!(shape(&steps[1]), (false, vec![6], 9, 8));
        // The run {1, 2}: insert before 1 (8 -> 10), delete the originals, now pages 3 and 4.
        assert_eq!(shape(&steps[2]), (true, vec![1], 8, 10));
        assert_eq!(shape(&steps[3]), (false, vec![3, 4], 10, 8));
    }
}
