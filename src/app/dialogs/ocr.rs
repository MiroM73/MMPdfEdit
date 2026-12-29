//! The OCR window (Convert → OCR…, #20): the chosen pages of the active document are drawn by the
//! PDF worker (strips, as for Export Images, marked with `OCR_REVISION`), put together, and read
//! by the OCR engine on a thread of its own. The result is a searchable copy of the document
//! (the text as an invisible layer, `pdf/edit/ocrlayer.rs`), or just the text (clipboard / file).

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::export::{self, PageImage};
use crate::ocr::{self, OcrLanguage, OcrPage};
use crate::pdf::dark::Dark;
use crate::pdf::edit::Security;
use crate::pdf::service::Priority;
use crate::pdf::{RenderSpec, Tile};
use crate::print::{RangeError, parse_range};

/// The `revision` of the tiles of an OCR run (one below the export's).
pub(in crate::app) const OCR_REVISION: u32 = u32::MAX - 1;

/// At most this many pictures wait for the engine at once (a picture is large).
const MAX_WAITING: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Which {
    #[default]
    All,
    Current,
    Range,
}

/// What is done with the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Output {
    /// A copy of the document with the text as an invisible layer.
    #[default]
    Searchable,
    Clipboard,
    TextFile,
}

impl Output {
    pub(in crate::app) fn from_number(n: u8) -> Self {
        match n {
            1 => Self::Clipboard,
            2 => Self::TextFile,
            _ => Self::Searchable,
        }
    }

    fn number(self) -> u8 {
        match self {
            Self::Searchable => 0,
            Self::Clipboard => 1,
            Self::TextFile => 2,
        }
    }
}

type Engine = (Sender<(usize, PageImage)>, Receiver<Answer>);
type Answer = (usize, Result<OcrPage, String>);

struct Job {
    doc: DocId,
    /// How many pages the document had at the start: the pages are named by their index, so a
    /// document that changed meanwhile is not written.
    total: usize,
    pages: Vec<usize>,
    /// Index into `pages` of the page that is drawn.
    at: usize,
    width: u32,
    height: u32,
    strips: Vec<Tile>,
    strip: usize,
    asked: bool,
    image: PageImage,
    dpi: u32,
    output: Output,
    /// Pictures for the engine thread; dropping it ends the thread.
    to_engine: Sender<(usize, PageImage)>,
    from_engine: Receiver<Answer>,
    waiting: usize,
    done: Vec<(usize, OcrPage)>,
    error: Option<String>,
}

#[derive(Default)]
pub(in crate::app) struct OcrDialog {
    which: Which,
    range_text: String,
    languages: Option<Vec<OcrLanguage>>,
    error: Option<String>,
    job: Option<Job>,
}

impl OcrDialog {
    /// A run is under way.
    pub(in crate::app) fn running(&self) -> bool {
        self.job.is_some()
    }
}

enum Request {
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

/// The thread of the engine: reads the pictures it is sent until the job lets go of the sender.
fn spawn_engine(ctx: &egui::Context, language: String) -> Option<Engine> {
    let (to_engine, pictures) = channel::<(usize, PageImage)>();
    let (answers, from_engine) = channel();
    let repaint = ctx.clone();
    std::thread::Builder::new()
        .name("pdf-ocr".into())
        .spawn(move || {
            let engine = ocr::system_engine();
            while let Ok((page, image)) = pictures.recv() {
                let result = match &engine {
                    Some(engine) => engine.recognize(&image, &language),
                    None => Err("no OCR engine".to_owned()),
                };
                if answers.send((page, result)).is_err() {
                    break;
                }
                repaint.request_repaint();
            }
        })
        .ok()?;
    Some((to_engine, from_engine))
}

impl App {
    /// Convert → OCR…
    pub(in crate::app) fn open_ocr_dialog(&mut self) {
        self.ocr_dlg.error = None;
        if self.ocr_dlg.languages.is_none() {
            self.ocr_dlg.languages = Some(
                ocr::system_engine()
                    .map(|e| e.languages())
                    .unwrap_or_default(),
            );
        }
        if let Some(languages) = &self.ocr_dlg.languages
            && !languages.iter().any(|l| l.tag == self.cfg.ocr_language)
        {
            self.cfg.ocr_language =
                ocr::default_language(languages, &self.cfg.language).unwrap_or_default();
        }
        let busy = self.ocr_dlg.running();
        self.ocr_win.open_for(self.here(), busy);
    }

    pub(in crate::app) fn ocr_window(&mut self, ctx: &egui::Context) {
        self.ocr_step(ctx);
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("ocr.title"),
            default_size: [480.0, 420.0],
            min_size: [420.0, 360.0],
            on_top: false,
        };
        let (pages, current) = self
            .doc()
            .map_or((0, 0), |d| (d.pages.len(), d.view.current));
        let mut window = std::mem::replace(&mut self.ocr_win, ToolWindow::new("ocr"));
        let mut state = std::mem::take(&mut self.cfg.ocr_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.ocr_dlg);
        let mut cfg = (self.cfg.ocr_language.clone(), self.cfg.ocr_output);
        let before_cfg = cfg.clone();
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = ocr_ui(ui, &mut dlg, &mut cfg, pages, current);
        });
        self.ocr_win = window;
        if state != before || cfg != before_cfg {
            self.cfg_dirty = true;
        }
        self.cfg.ocr_window = state;
        (self.cfg.ocr_language, self.cfg.ocr_output) = cfg;
        self.ocr_dlg = dlg;
        match request {
            Some(Request::Start) => self.ocr_start(ctx),
            Some(Request::Cancel) => {
                self.ocr_dlg.job = None;
                self.info(t!("ocr.cancelled"));
            }
            Some(Request::Close) => {
                self.ocr_dlg.job = None;
                self.ocr_win.close();
            }
            None => {}
        }
    }

    fn ocr_start(&mut self, ctx: &egui::Context) {
        if let Some(error) = self.other_document(&self.ocr_win) {
            self.ocr_dlg.error = Some(error);
            return;
        }
        let Some(doc) = self.win.doc(&self.tabs) else {
            return;
        };
        let dlg = &self.ocr_dlg;
        let pages = match dlg.which {
            Which::All => (0..doc.pages.len()).collect(),
            Which::Current => vec![doc.view.current],
            Which::Range => match parse_range(&dlg.range_text, doc.pages.len()) {
                Ok(pages) => pages,
                Err(e) => {
                    self.ocr_dlg.error = Some(range_message(&e));
                    return;
                }
            },
        };
        let language = self.cfg.ocr_language.clone();
        if language.is_empty() {
            self.ocr_dlg.error = Some(t!("ocr.err.no_language"));
            return;
        }
        let Some((to_engine, from_engine)) = spawn_engine(ctx, language) else {
            self.ocr_dlg.error = Some(t!("ocr.err.thread"));
            return;
        };
        let (id, total) = (doc.id, doc.pages.len());
        self.ocr_dlg.error = None;
        self.ocr_dlg.job = Some(Job {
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
            dpi: ocr::OCR_DPI,
            output: Output::from_number(self.cfg.ocr_output),
            to_engine,
            from_engine,
            waiting: 0,
            done: Vec::new(),
            error: None,
        });
        ctx.request_repaint();
    }

    /// Takes what the engine read and asks for the next strip; finishes the run.
    fn ocr_step(&mut self, ctx: &egui::Context) {
        let Some(job) = self.ocr_dlg.job.as_mut() else {
            return;
        };
        loop {
            match job.from_engine.try_recv() {
                Ok((page, result)) => {
                    job.waiting = job.waiting.saturating_sub(1);
                    match result {
                        Ok(read) => job.done.push((page, read)),
                        Err(e) => job.error = Some(e),
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    job.error
                        .get_or_insert_with(|| "the OCR thread ended".into());
                    job.waiting = 0;
                    break;
                }
            }
        }
        if let Some(e) = job.error.take() {
            self.ocr_dlg.job = None;
            self.ocr_dlg.error = Some(t!("ocr.err.engine", error = e));
            return;
        }
        if job.at >= job.pages.len() {
            if job.waiting == 0 {
                // The result is of the document that was read, whatever is shown now.
                let doc = job.doc;
                if self.with_doc(doc, |app| app.ocr_finish(ctx)).is_none() {
                    self.ocr_dlg.job = None;
                    self.ocr_dlg.error = Some(t!("export.err.moved"));
                }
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
                self.ocr_dlg.job = None;
                self.ocr_dlg.error = Some(t!("export.err.moved"));
                return;
            };
            job.dpi = ocr::dpi_for(size.width, size.height);
            let Ok((w, h)) = export::page_pixels(size.width, size.height, job.dpi) else {
                self.ocr_dlg.job = None;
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
            revision: OCR_REVISION,
            turn: crate::pageview::Turn::R0,
        };
        job.asked = true;
        self.pdf.render(spec, Priority::Normal);
    }

    /// An operation on the pages of `doc` was answered. The run is stopped when the pages moved
    /// (the text is put on them by number); else the strip is asked for again, the worker may have
    /// dropped it.
    pub(in crate::app) fn ocr_pages_answered(&mut self, doc: DocId, moved: bool) {
        let Some(job) = self.ocr_dlg.job.as_mut().filter(|job| job.doc == doc) else {
            return;
        };
        if moved {
            self.ocr_dlg.job = None;
            self.ocr_dlg.error = Some(t!("job.err.pages_changed"));
        } else {
            job.asked = false;
        }
    }

    /// A strip of the run arrived.
    pub(in crate::app) fn ocr_tile(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<crate::pdf::Bitmap, PdfError>,
    ) {
        let Some(job) = self.ocr_dlg.job.as_mut() else {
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
                self.ocr_dlg.job = None;
                self.ocr_dlg.error = Some(t!("export.err.render", error = format!("{e:?}")));
                return;
            }
        };
        job.image.put(spec.tile, &bitmap);
        job.strip += 1;
        if job.strip >= job.strips.len() {
            let image = std::mem::replace(&mut job.image, PageImage::new(1, 1));
            if job.to_engine.send((spec.page, image)).is_ok() {
                job.waiting += 1;
            }
            job.at += 1;
            job.strips.clear();
        }
        ctx.request_repaint();
    }

    /// The folder and the name offered for the text of the active document.
    pub(in crate::app) fn ocr_text_place(&self) -> (Option<PathBuf>, String) {
        let path = self.active_tab().map(|t| t.path.clone());
        let path = path.unwrap_or_default();
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        (path.parent().map(Path::to_path_buf), format!("{stem}.txt"))
    }

    /// A run for the clipboard whose only page was read, without an engine; it ends when the
    /// returned value is dropped.
    #[cfg(test)]
    pub(in crate::app) fn pretend_ocr(
        &mut self,
        doc: DocId,
        total: usize,
        page: OcrPage,
    ) -> Box<dyn std::any::Any> {
        let (to_engine, _) = channel();
        let (answers, from_engine) = channel();
        answers.send((0, Ok(page))).expect("the receiver is here");
        self.ocr_dlg.job = Some(Job {
            doc,
            total,
            pages: vec![0],
            at: 1,
            width: 0,
            height: 0,
            strips: Vec::new(),
            strip: 0,
            asked: false,
            image: PageImage::new(1, 1),
            dpi: ocr::OCR_DPI,
            output: Output::Clipboard,
            to_engine,
            from_engine,
            waiting: 1,
            done: Vec::new(),
            error: None,
        });
        Box::new(answers)
    }

    /// Every page is read: the result goes where the user wanted it. Runs with the document that was
    /// read as the active one.
    fn ocr_finish(&mut self, ctx: &egui::Context) {
        let Some(mut job) = self.ocr_dlg.job.take() else {
            return;
        };
        job.done.sort_by_key(|(page, _)| *page);
        let still_same = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .any(|d| d.id == job.doc && d.pages.len() == job.total);
        if !still_same {
            self.ocr_dlg.error = Some(t!("export.err.moved"));
            return;
        }
        let empty = job.done.iter().all(|(_, p)| p.is_empty());
        if empty {
            self.ocr_dlg.error = Some(t!("ocr.err.nothing"));
            return;
        }
        match job.output {
            Output::Searchable => {
                let pdf = crate::app::comment_files::CopyOutput::Pdf {
                    flatten: crate::pdf::edit::Flatten::NOTHING,
                };
                if self.start_copy_with(
                    None,
                    Security::Keep,
                    job.done,
                    "ocr.save",
                    "ocr.save_name",
                    pdf,
                ) {
                    self.ocr_win.close();
                }
            }
            Output::Clipboard => {
                let text = joined_text(&job.done);
                ctx.copy_text(text);
                self.info(t!("ocr.copied", count = job.done.len()));
                self.ocr_win.close();
            }
            Output::TextFile => {
                let text = joined_text(&job.done);
                let (folder, name) = self.ocr_text_place();
                let mut dialog = rfd::FileDialog::new()
                    .set_title(t!("ocr.save_text"))
                    .add_filter(t!("filter.txt"), &["txt"]);
                if let Some(dir) = folder {
                    dialog = dialog.set_directory(dir);
                }
                dialog = dialog.set_file_name(name);
                let Some(path) = self.save_target(dialog) else {
                    self.info(t!("ocr.cancelled"));
                    return;
                };
                match write_text(&path, &text) {
                    Ok(()) => {
                        self.info(t!("ocr.saved_text", path = path.display()));
                        self.ocr_win.close();
                    }
                    Err(e) => self.ocr_dlg.error = Some(t!("ocr.err.write", error = e)),
                }
            }
        }
    }
}

/// The text of the pages one after the other; a page is told by a line with its number.
fn joined_text(pages: &[(usize, OcrPage)]) -> String {
    pages
        .iter()
        .map(|(_, page)| page.text())
        .collect::<Vec<_>>()
        .join("\r\n\r\n")
}

fn write_text(path: &Path, text: &str) -> std::io::Result<()> {
    // UTF-8 with a signature: Notepad of older Windows reads the diacritics right with it.
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(text.as_bytes());
    std::fs::write(path, bytes)
}

fn ocr_ui(
    ui: &mut egui::Ui,
    dlg: &mut OcrDialog,
    cfg: &mut (String, u8),
    pages: usize,
    current: usize,
) -> Option<Request> {
    let mut request = None;
    let busy = dlg.job.is_some();
    let languages = dlg.languages.clone().unwrap_or_default();
    if languages.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, t!("ocr.no_engine"));
        ui.add_space(6.0);
    }
    egui::Grid::new("ocr_grid")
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

            ui.label(t!("ocr.language"));
            ui.add_enabled_ui(!busy && !languages.is_empty(), |ui| {
                let shown = languages
                    .iter()
                    .find(|l| l.tag == cfg.0)
                    .map_or_else(|| cfg.0.clone(), |l| format!("{} ({})", l.name, l.tag));
                egui::ComboBox::from_id_salt("ocr_language")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for l in &languages {
                            ui.selectable_value(
                                &mut cfg.0,
                                l.tag.clone(),
                                format!("{} ({})", l.name, l.tag),
                            );
                        }
                    });
            });
            ui.end_row();

            ui.label(t!("ocr.output"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.vertical(|ui| {
                    let mut output = Output::from_number(cfg.1);
                    ui.radio_value(&mut output, Output::Searchable, t!("ocr.out.pdf"));
                    ui.radio_value(&mut output, Output::Clipboard, t!("ocr.out.clipboard"));
                    ui.radio_value(&mut output, Output::TextFile, t!("ocr.out.file"));
                    cfg.1 = output.number();
                });
            });
            ui.end_row();
        });
    ui.add_space(4.0);
    ui.label(egui::RichText::new(t!("ocr.note")).weak());
    ui.add_space(8.0);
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
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            if busy {
                if ui.button(t!("export.cancel")).clicked() {
                    request = Some(Request::Cancel);
                }
            } else if ui
                .add_enabled(
                    pages > 0 && !languages.is_empty(),
                    egui::Button::new(t!("ocr.start")),
                )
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
