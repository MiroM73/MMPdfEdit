//! The Create PDF window (Convert → Create PDF…, #119): a list of pictures (files, the clipboard),
//! the page size and the way a JPEG is stored, and a new PDF that is written and opened. Files are
//! looked at and converted on threads of their own (`imagepdf`); the window only keeps the list.
//! The scanner is the existing Scan window (a button opens it).

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::document::lexical_key;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::imagepdf::{self, Options, Orientation, Outcome, PageSize, Source};
use crate::imagepdf_read::{Picture, ReadError};
use crate::save::{self, Content};
use crate::splitmerge::{self, Progress};

/// Row ids are never used twice: they name the widgets of a row, which moves with the row.
static NEXT_ROW: AtomicU64 = AtomicU64::new(1);

/// How long a click on *From clipboard* waits for the picture before it says there is none.
const PASTE_WAIT: Duration = Duration::from_millis(900);

/// What a thread tells of a picture added to the list.
struct Loaded {
    width: u32,
    height: u32,
    pages: usize,
    /// A picture that has no file (the clipboard).
    picture: Option<Box<Picture>>,
}

enum State {
    Reading(Receiver<Result<Loaded, ReadError>>),
    Ready {
        width: u32,
        height: u32,
        pages: usize,
    },
    /// Cannot be read: the row stays in the list with its message and is left out.
    Failed(String),
}

struct Row {
    id: u64,
    name: String,
    path: Option<PathBuf>,
    picture: Option<Box<Picture>>,
    state: State,
}

struct Done {
    path: PathBuf,
    pages: usize,
    left_out: usize,
}

/// The PDF is being made and written.
struct Running {
    progress: Arc<Progress>,
    rx: Receiver<Result<Done, String>>,
}

#[derive(Default)]
pub(in crate::app) struct CreatePdfDialog {
    rows: Vec<Row>,
    error: Option<String>,
    running: Option<Running>,
    /// Pictures of the clipboard that arrived at the main window while this one is part of it.
    pub(in crate::app) pasted: Vec<Arc<egui::ColorImage>>,
    paste_asked: Option<Instant>,
    clipboard_pictures: usize,
}

enum Request {
    Add,
    Clipboard,
    Scanner,
    Sort,
    Clear,
    Remove(usize),
    Move(usize, bool),
    Create,
    Cancel,
    Close,
}

/// The settings the window edits, as `Config` keeps them.
#[derive(Clone, PartialEq)]
struct Choice {
    size: u8,
    orientation: u8,
    margin: f32,
    keep_jpeg: bool,
    quality: u8,
}

impl Choice {
    fn options(&self) -> Options {
        Options {
            size: PageSize::from_number(self.size),
            orientation: Orientation::from_number(self.orientation),
            margin_mm: self.margin,
            keep_jpeg: self.keep_jpeg,
            quality: self.quality.clamp(1, 100),
        }
    }
}

fn spawn_reader(
    ctx: &egui::Context,
    work: impl FnOnce() -> Result<Loaded, ReadError> + Send + 'static,
) -> State {
    let (tx, rx) = channel();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("create-pdf-read".into())
        .spawn(move || {
            let _ = tx.send(work());
            repaint.request_repaint();
        });
    match spawned {
        Ok(_) => State::Reading(rx),
        Err(e) => State::Failed(ReadError::Io(e.to_string()).message()),
    }
}

impl CreatePdfDialog {
    /// *From clipboard* was clicked and the picture did not come yet.
    pub(in crate::app) fn waits_for_paste(&self) -> bool {
        self.paste_asked.is_some()
    }

    /// The PDF is being made.
    pub(in crate::app) fn running(&self) -> bool {
        self.running.is_some()
    }

    fn push(&mut self, name: String, path: Option<PathBuf>, state: State) {
        self.rows.push(Row {
            id: NEXT_ROW.fetch_add(1, Ordering::Relaxed),
            name,
            path,
            picture: None,
            state,
        });
        self.error = None;
    }

    /// Looks at the files on threads of their own: the list shows what each one is.
    pub(in crate::app) fn add_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        for path in paths {
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            let probe = path.clone();
            let state = spawn_reader(ctx, move || {
                imagepdf::probe_file(&probe).map(|info| Loaded {
                    width: info.width,
                    height: info.height,
                    pages: info.pages,
                    picture: None,
                })
            });
            self.push(name, Some(path), state);
        }
    }

    /// A picture of the clipboard (made ready on a thread: deflating a screenshot takes a while).
    pub(in crate::app) fn add_clipboard(
        &mut self,
        ctx: &egui::Context,
        image: Arc<egui::ColorImage>,
    ) {
        self.paste_asked = None;
        self.clipboard_pictures += 1;
        let name = t!("create_pdf.clip_name", number = self.clipboard_pictures);
        let state = spawn_reader(ctx, move || {
            let [w, h] = image.size;
            let size = |v: usize| {
                u32::try_from(v).map_err(|_| ReadError::TooBig {
                    width: w as u64,
                    height: h as u64,
                })
            };
            let rgba: Vec<u8> = image
                .pixels
                .iter()
                .flat_map(|p| p.to_srgba_unmultiplied())
                .collect();
            let picture = Picture::from_rgba(size(w)?, size(h)?, &rgba)?;
            Ok(Loaded {
                width: picture.width,
                height: picture.height,
                pages: 1,
                picture: Some(Box::new(picture)),
            })
        });
        self.push(name, None, state);
    }

    /// Takes the answers of the threads that looked at the pictures.
    fn poll_rows(&mut self) {
        for row in &mut self.rows {
            let State::Reading(rx) = &row.state else {
                continue;
            };
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => Err(ReadError::Io("internal error".into())),
            };
            row.state = match result {
                Ok(loaded) => {
                    row.picture = loaded.picture;
                    State::Ready {
                        width: loaded.width,
                        height: loaded.height,
                        pages: loaded.pages,
                    }
                }
                Err(e) => State::Failed(e.message()),
            };
        }
    }

    fn reading(&self) -> bool {
        self.rows
            .iter()
            .any(|r| matches!(r.state, State::Reading(_)))
    }

    fn ready_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| matches!(r.state, State::Ready { .. }))
            .count()
    }

    /// What goes into the PDF, in the order of the list; the rows that cannot be read are left out.
    fn sources(&self) -> Vec<Source> {
        self.rows
            .iter()
            .filter(|r| matches!(r.state, State::Ready { .. }))
            .filter_map(|r| match (&r.path, &r.picture) {
                (Some(path), _) => Some(Source::File(path.clone())),
                (None, Some(picture)) => Some(Source::Picture(picture.clone())),
                (None, None) => None,
            })
            .collect()
    }

    fn sort_by_name(&mut self) {
        self.rows
            .sort_by(|a, b| imagepdf::natural_cmp(&a.name, &b.name));
    }
}

/// Makes the PDF of `sources` and writes `target`.
fn start(
    ctx: &egui::Context,
    sources: Vec<Source>,
    options: Options,
    target: PathBuf,
) -> Result<Running, String> {
    let progress = Arc::new(Progress::default());
    let (tx, rx) = channel();
    let repaint = ctx.clone();
    let shared = progress.clone();
    std::thread::Builder::new()
        .name("create-pdf".into())
        .spawn(move || {
            let made = match imagepdf::convert(&sources, &options, &shared, true) {
                Outcome::Done {
                    pdf,
                    pages,
                    skipped,
                } => save::write(&target, &Content::Bytes(pdf), None)
                    .map_err(|e| t!("create_pdf.err.write", error = splitmerge::save_message(&e)))
                    .map(|_| Done {
                        path: target.clone(),
                        pages,
                        left_out: skipped.len(),
                    }),
                Outcome::Cancelled => Err(t!("create_pdf.cancelled")),
                Outcome::Empty => Err(t!("create_pdf.err.none")),
                Outcome::Failed(f) => Err(f.error.message()),
                Outcome::Write(e) => Err(t!("create_pdf.err.build", error = e)),
            };
            let _ = tx.send(made);
            repaint.request_repaint();
        })
        .map_err(|_| t!("create_pdf.err.thread"))?;
    Ok(Running { progress, rx })
}

impl App {
    /// Convert → Create PDF…
    pub(in crate::app) fn open_create_pdf_dialog(&mut self) {
        self.create_pdf_dlg.error = None;
        self.create_pdf_win.open();
    }

    /// Pictures dropped on the main window or given in another way: the window opens with them.
    pub(in crate::app) fn add_to_create_pdf(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        self.open_create_pdf_dialog();
        self.create_pdf_dlg.add_files(ctx, paths);
    }

    /// Closing forgets the list and stops the work on its way.
    fn close_create_pdf(&mut self) {
        if let Some(running) = &self.create_pdf_dlg.running {
            running.progress.cancel.store(true, Ordering::Relaxed);
        }
        self.create_pdf_dlg = CreatePdfDialog::default();
        self.create_pdf_win.close();
    }

    pub(in crate::app) fn create_pdf_window(&mut self, ctx: &egui::Context) {
        self.poll_create_pdf(ctx);
        if !self.create_pdf_win.is_open() {
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        for image in std::mem::take(&mut self.create_pdf_dlg.pasted) {
            self.create_pdf_dlg.add_clipboard(ctx, image);
        }
        self.create_pdf_dlg.poll_rows();
        if let Some(asked) = self.create_pdf_dlg.paste_asked {
            if asked.elapsed() > PASTE_WAIT {
                self.create_pdf_dlg.paste_asked = None;
                self.create_pdf_dlg.error = Some(t!("create_pdf.paste_none"));
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let spec = ToolSpec {
            title: t!("create_pdf.title"),
            default_size: [640.0, 560.0],
            min_size: [520.0, 420.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.create_pdf_win, ToolWindow::new("create_pdf"));
        let mut state = std::mem::take(&mut self.cfg.create_pdf_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.create_pdf_dlg);
        let mut choice = Choice {
            size: self.cfg.create_pdf_size,
            orientation: self.cfg.create_pdf_orientation,
            margin: self.cfg.create_pdf_margin,
            keep_jpeg: self.cfg.create_pdf_keep_jpeg,
            quality: self.cfg.create_pdf_quality,
        };
        let before_choice = choice.clone();
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = create_pdf_ui(ui, &mut dlg, &mut choice, native);
        });
        let closed = !window.is_open() || matches!(request, Some(Request::Close));
        self.create_pdf_win = window;
        if state != before || choice != before_choice {
            self.cfg_dirty = true;
        }
        self.cfg.create_pdf_window = state;
        self.cfg.create_pdf_size = choice.size;
        self.cfg.create_pdf_orientation = choice.orientation;
        self.cfg.create_pdf_margin = choice.margin;
        self.cfg.create_pdf_keep_jpeg = choice.keep_jpeg;
        self.cfg.create_pdf_quality = choice.quality;
        let busy = dlg.running.is_some();
        match request {
            Some(Request::Add) if !busy => {
                let dialog = rfd::FileDialog::new()
                    .set_title(t!("create_pdf.add_title"))
                    .add_filter(
                        t!("filter.pictures"),
                        &["jpg", "jpeg", "png", "bmp", "tif", "tiff"],
                    );
                if let Some(paths) = crate::modal::pick_files(dialog) {
                    dlg.add_files(ctx, paths);
                }
            }
            Some(Request::Clipboard) if !busy => {
                dlg.paste_asked = Some(Instant::now());
                dlg.error = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            Some(Request::Scanner) => self.open_scan_dialog(),
            Some(Request::Sort) if !busy => dlg.sort_by_name(),
            Some(Request::Clear) if !busy => dlg.rows.clear(),
            Some(Request::Remove(at)) if !busy && at < dlg.rows.len() => {
                dlg.rows.remove(at);
            }
            Some(Request::Move(at, up)) if !busy => {
                let to = if up { at.wrapping_sub(1) } else { at + 1 };
                if at < dlg.rows.len() && to < dlg.rows.len() {
                    dlg.rows.swap(at, to);
                }
            }
            Some(Request::Create) if !busy => self.start_create_pdf(ctx, &mut dlg, &choice),
            Some(Request::Cancel) => {
                if let Some(running) = &dlg.running {
                    running.progress.cancel.store(true, Ordering::Relaxed);
                }
            }
            _ => {}
        }
        self.create_pdf_dlg = dlg;
        if closed {
            self.close_create_pdf();
        }
    }

    fn start_create_pdf(
        &mut self,
        ctx: &egui::Context,
        dlg: &mut CreatePdfDialog,
        choice: &Choice,
    ) {
        let sources = dlg.sources();
        let Some(first) = dlg
            .rows
            .iter()
            .find(|r| matches!(r.state, State::Ready { .. }))
        else {
            return;
        };
        let stem = first
            .path
            .as_deref()
            .map_or_else(|| t!("create_pdf.save_name"), splitmerge::stem);
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("create_pdf.save"))
            .add_filter(t!("filter.pdf"), &["pdf"])
            .set_file_name(format!("{stem}.pdf"));
        let folder = PathBuf::from(&self.cfg.create_pdf_folder);
        if folder.is_dir() {
            dialog = dialog.set_directory(folder);
        } else if let Some(dir) = first.path.as_deref().and_then(Path::parent) {
            dialog = dialog.set_directory(dir);
        } else if let Some(dir) = dirs::document_dir() {
            dialog = dialog.set_directory(dir);
        }
        let Some(mut target) = crate::modal::save_file(dialog) else {
            // The list stays: nothing was lost.
            return;
        };
        if target.extension().is_none() {
            target.set_extension("pdf");
        }
        let key = lexical_key(&target);
        // Not over a document that is open, nor over one of the pictures.
        if self.open_elsewhere(&target)
            || self.tabs.iter().any(|t| t.lexical == key)
            || dlg
                .rows
                .iter()
                .any(|r| r.path.as_deref().is_some_and(|p| lexical_key(p) == key))
        {
            dlg.error = Some(t!("save.error.open"));
            return;
        }
        match start(ctx, sources, choice.options(), target) {
            Ok(running) => {
                dlg.error = None;
                dlg.running = Some(running);
            }
            Err(e) => dlg.error = Some(e),
        }
    }

    /// Takes the answer of the thread that made the PDF: the new file is opened.
    fn poll_create_pdf(&mut self, ctx: &egui::Context) {
        let Some(running) = &self.create_pdf_dlg.running else {
            return;
        };
        let result = match running.rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => Err("internal error".into()),
        };
        self.create_pdf_dlg.running = None;
        match result {
            Ok(done) => {
                if let Some(dir) = done.path.parent() {
                    self.cfg.create_pdf_folder = dir.to_string_lossy().into_owned();
                    self.cfg_dirty = true;
                }
                self.close_create_pdf();
                let path = done.path.display();
                self.info(if done.left_out == 0 {
                    t!("create_pdf.created", path = path, pages = done.pages)
                } else {
                    t!(
                        "create_pdf.created_left_out",
                        path = path,
                        pages = done.pages,
                        count = done.left_out
                    )
                });
                self.open_file(done.path, true);
            }
            Err(e) => self.create_pdf_dlg.error = Some(e),
        }
    }
}

fn size_name(size: PageSize) -> String {
    match size {
        PageSize::Own => t!("create_pdf.size.own"),
        PageSize::A4 => t!("create_pdf.size.a4"),
        PageSize::Letter => t!("create_pdf.size.letter"),
    }
}

fn orientation_name(orientation: Orientation) -> String {
    match orientation {
        Orientation::Auto => t!("create_pdf.orientation.auto"),
        Orientation::Portrait => t!("create_pdf.orientation.portrait"),
        Orientation::Landscape => t!("create_pdf.orientation.landscape"),
    }
}

fn create_pdf_ui(
    ui: &mut egui::Ui,
    dlg: &mut CreatePdfDialog,
    choice: &mut Choice,
    native: bool,
) -> Option<Request> {
    let mut request = None;
    let idle = dlg.running.is_none();
    // Pictures dropped on this window, and one pasted with Ctrl+V while it has the focus (inside
    // the main window the main window passes the pasted ones on).
    let (dropped, pasted): (Vec<PathBuf>, Vec<Arc<egui::ColorImage>>) = ui.ctx().input(|i| {
        let files = i
            .raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect();
        let images = i
            .events
            .iter()
            .filter_map(|e| match e {
                egui::Event::PasteImage(image) => Some(image.clone()),
                _ => None,
            })
            .collect();
        (files, images)
    });
    if idle {
        if !dropped.is_empty() {
            dlg.add_files(ui.ctx(), dropped);
        }
        if native {
            for image in pasted {
                dlg.add_clipboard(ui.ctx(), image);
            }
        }
    }
    let progress = dlg.running.as_ref().map(|r| r.progress.clone());
    let ready = dlg.ready_count();
    // The settings and the buttons first (at the bottom), the list takes the rest.
    egui::Panel::bottom("create_pdf_bottom")
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.add_enabled_ui(idle, |ui| options_ui(ui, choice));
            if let Some(error) = &dlg.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if let Some(progress) = &progress {
                let done = progress.done.load(Ordering::Relaxed);
                let total = progress.total.load(Ordering::Relaxed).max(1);
                ui.add(
                    egui::ProgressBar::new(done as f32 / total as f32)
                        .text(format!("{} {done} / {total}", t!("create_pdf.working"))),
                );
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t!("insert.close")).clicked() {
                        request = Some(Request::Close);
                    }
                    if progress.is_some() {
                        if ui.button(t!("split.cancel")).clicked() {
                            request = Some(Request::Cancel);
                        }
                    } else {
                        let run = egui::Button::new(t!("create_pdf.run"));
                        if ui.add_enabled(ready > 0 && !dlg.reading(), run).clicked() {
                            request = Some(Request::Create);
                        }
                    }
                });
            });
        });
    ui.label(t!("create_pdf.note"));
    ui.add_space(4.0);
    ui.add_enabled_ui(idle, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (key, what, enabled) in [
                ("create_pdf.add", Request::Add, true),
                ("create_pdf.clipboard", Request::Clipboard, true),
                ("create_pdf.scanner", Request::Scanner, cfg!(windows)),
                ("create_pdf.sort", Request::Sort, dlg.rows.len() > 1),
                ("create_pdf.clear", Request::Clear, !dlg.rows.is_empty()),
            ] {
                if ui
                    .add_enabled(enabled, egui::Button::new(t!(key)))
                    .clicked()
                {
                    request = Some(what);
                }
            }
        });
    });
    ui.separator();
    if dlg.rows.is_empty() {
        ui.weak(t!("create_pdf.empty"));
        return request;
    }
    let count = dlg.rows.len();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_enabled_ui(idle, |ui| {
                for (at, row) in dlg.rows.iter().enumerate() {
                    ui.push_id(row.id, |ui| {
                        if let Some(r) = row_ui(ui, row, at, count) {
                            request = Some(r);
                        }
                    });
                }
            });
        });
    request
}

fn options_ui(ui: &mut egui::Ui, choice: &mut Choice) {
    egui::Grid::new("create_pdf_grid")
        .num_columns(2)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.label(t!("create_pdf.size"));
            let size = PageSize::from_number(choice.size);
            egui::ComboBox::from_id_salt("create_pdf_size")
                .selected_text(size_name(size))
                .show_ui(ui, |ui| {
                    for s in PageSize::ALL {
                        ui.selectable_value(&mut choice.size, s.number(), size_name(s));
                    }
                });
            ui.end_row();

            // The page of the own size follows the picture: nothing to turn.
            ui.label(t!("create_pdf.orientation"));
            ui.add_enabled_ui(size != PageSize::Own, |ui| {
                egui::ComboBox::from_id_salt("create_pdf_orientation")
                    .selected_text(orientation_name(Orientation::from_number(
                        choice.orientation,
                    )))
                    .show_ui(ui, |ui| {
                        for o in Orientation::ALL {
                            ui.selectable_value(
                                &mut choice.orientation,
                                o.number(),
                                orientation_name(o),
                            );
                        }
                    });
            });
            ui.end_row();

            ui.label(t!("create_pdf.margin"));
            ui.add(
                egui::DragValue::new(&mut choice.margin)
                    .range(0.0..=100.0)
                    .speed(0.5)
                    .suffix(" mm"),
            );
            ui.end_row();

            ui.label(t!("create_pdf.quality"));
            ui.add_enabled(
                !choice.keep_jpeg,
                egui::Slider::new(&mut choice.quality, 10..=100),
            );
            ui.end_row();
        });
    ui.checkbox(&mut choice.keep_jpeg, t!("create_pdf.keep_jpeg"));
}

fn row_ui(ui: &mut egui::Ui, row: &Row, at: usize, count: usize) -> Option<Request> {
    let mut request = None;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(at > 0, egui::Button::new("↑"))
            .on_hover_text(t!("merge.up"))
            .clicked()
        {
            request = Some(Request::Move(at, true));
        }
        if ui
            .add_enabled(at + 1 < count, egui::Button::new("↓"))
            .on_hover_text(t!("merge.down"))
            .clicked()
        {
            request = Some(Request::Move(at, false));
        }
        if ui.button("✕").on_hover_text(t!("merge.remove")).clicked() {
            request = Some(Request::Remove(at));
        }
        let label = ui.add(egui::Label::new(format!("{}. {}", at + 1, row.name)).truncate());
        if let Some(path) = &row.path {
            label.on_hover_text(path.display().to_string());
        }
        match &row.state {
            State::Reading(_) => {
                ui.spinner();
            }
            State::Ready {
                width,
                height,
                pages,
            } => {
                ui.weak(t!("create_pdf.pixels", width = *width, height = *height));
                if *pages > 1 {
                    ui.weak(t!("merge.pages", count = *pages));
                }
            }
            State::Failed(text) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    t!("create_pdf.left_out", error = text),
                );
            }
        }
    });
    request
}
