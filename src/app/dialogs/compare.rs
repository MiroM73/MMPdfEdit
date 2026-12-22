//! Review → Compare Documents… (#124): the window, the thread that reads and compares, the list of
//! the changes and the overlay on the pages of both documents. The comparison itself is in
//! `compare.rs` (pure); this file only starts it, shows its result and goes to a place.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::links::GotoPlace;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::compare::{self, CompareError, Comparison, Kind, Mark, Side};
use crate::compare_report as report;
use crate::editing::Phase as Session;
use crate::pdf::PdfError;
use crate::pdf::protocol::CancelToken;
use crate::pdf::text::PageText;
use crate::save::{self, Content};

type Marks = Arc<BTreeMap<usize, Vec<Mark>>>;

/// A document to read: its id, the revision it was settled at and the sizes of its pages.
type Source = (DocId, u64, Vec<Option<(f32, f32)>>);

/// What is painted over the pages of one of the two documents.
#[derive(Clone)]
pub(in crate::app) struct Overlay {
    marks: Marks,
    selected: Option<usize>,
}

/// How far the reading is (pages of both documents).
#[derive(Default)]
struct Progress {
    done: AtomicUsize,
    total: AtomicUsize,
}

/// What the thread hands back.
struct Finished {
    cmp: Comparison,
    marks: [BTreeMap<usize, Vec<Mark>>; 2],
}

/// The thread that reads and compares; dropping it cancels it.
struct Running {
    result: Receiver<Result<Finished, CompareError>>,
    cancel: CancelToken,
    progress: Arc<Progress>,
    ids: [(DocId, u64); 2],
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// A result, and the documents (with their `DocEdit::revision`) it is about.
struct Done {
    cmp: Arc<Comparison>,
    marks: [Marks; 2],
    ids: [(DocId, u64); 2],
    names: [String; 2],
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    /// Compare was pressed; the changes of the documents are still on their way to the worker.
    Waiting,
    Running(Running),
    Done(Box<Done>),
    Failed(String),
}

pub(in crate::app) struct CompareDialog {
    older: Option<DocId>,
    newer: Option<DocId>,
    phase: Phase,
    selected: Option<usize>,
    /// The version the window shows when a change is chosen.
    show: Side,
    /// A file opened with *Open file…*: it becomes the older document when it is there.
    opening: Option<String>,
}

impl Default for CompareDialog {
    fn default() -> Self {
        Self {
            older: None,
            newer: None,
            phase: Phase::Idle,
            selected: None,
            show: Side::Newer,
            opening: None,
        }
    }
}

enum Request {
    Compare,
    Cancel,
    Swap,
    OpenFile,
    Select(usize),
    Step(isize),
    Show(Side),
    SaveReport,
    Close,
}

/// The part of the screen data the window needs besides its own state.
struct View {
    /// The open documents: id and name.
    docs: Vec<(DocId, String)>,
    stale: bool,
    /// One of the documents forbids copying text: the report would hold it.
    copy_denied: bool,
}

fn index(side: Side) -> usize {
    match side {
        Side::Older => 0,
        Side::Newer => 1,
    }
}

/// The text colour of a kind and the fill of its marks on the page.
fn kind_colors(kind: Kind) -> (egui::Color32, egui::Color32) {
    match kind {
        Kind::Removed | Kind::PagesRemoved => (
            egui::Color32::from_rgb(200, 50, 50),
            egui::Color32::from_rgba_unmultiplied(230, 40, 40, 90),
        ),
        Kind::Added | Kind::PagesAdded => (
            egui::Color32::from_rgb(40, 150, 70),
            egui::Color32::from_rgba_unmultiplied(40, 180, 70, 90),
        ),
        Kind::Changed => (
            egui::Color32::from_rgb(200, 130, 0),
            egui::Color32::from_rgba_unmultiplied(255, 170, 0, 100),
        ),
    }
}

impl Overlay {
    /// Paints the marks of the pages in view.
    pub(in crate::app) fn paint(&self, ui: &egui::Ui, pages: &[search::PageOnScreen]) {
        let painter = ui.painter();
        let clip = ui.clip_rect();
        for p in pages {
            let Some(marks) = self.marks.get(&p.page) else {
                continue;
            };
            for mark in marks {
                let (strong, fill) = kind_colors(mark.kind);
                let r = p.to_screen(&mark.rect);
                if !r.expand(4.0).intersects(clip) {
                    continue;
                }
                if mark.caret {
                    painter.rect_filled(r.expand(1.0), 0.0, strong);
                } else {
                    painter.rect_filled(r, 1.0, fill);
                }
                if self.selected == Some(mark.change) {
                    let stroke = egui::Stroke::new(2.0, strong);
                    painter.rect_stroke(r.expand(2.0), 2.0, stroke, egui::StrokeKind::Outside);
                }
            }
        }
    }
}

impl App {
    /// Review → Compare Documents…
    pub(in crate::app) fn open_compare_dialog(&mut self) {
        self.finish_typing();
        if !self.compare_win.is_open() {
            // The active document is the newer one, the tab next to it the older one.
            let open: Vec<DocId> = self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref().map(|d| d.id))
                .collect();
            let newer = self.doc().map(|d| d.id);
            let at = open.iter().position(|id| Some(*id) == newer).unwrap_or(0);
            let older = if at > 0 {
                open.get(at - 1)
            } else {
                open.get(at + 1)
            };
            self.compare_dlg = CompareDialog {
                older: older.copied(),
                newer,
                ..CompareDialog::default()
            };
        }
        self.compare_win.open();
    }

    fn compare_doc(&self, id: DocId) -> Option<&document::DocView> {
        self.tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .find(|d| d.id == id)
    }

    fn tab_of_doc(&self, id: DocId) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.doc.as_ref().is_some_and(|d| d.id == id))
    }

    /// The name of the file; with its folder when another open document has the same name (two
    /// versions of a file often do).
    fn compare_name(&self, id: DocId) -> String {
        let Some(path) = self.tab_of_doc(id).map(|i| &self.tabs[i].path) else {
            return String::new();
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let shared = self
            .tabs
            .iter()
            .filter(|t| t.path.file_name() == path.file_name())
            .count()
            > 1;
        match path.parent() {
            Some(folder) if shared => format!("{name} ({})", folder.display()),
            _ => name,
        }
    }

    /// A document was edited or closed since the result was made.
    fn compare_stale(&self, done: &Done) -> bool {
        done.ids.iter().any(|(id, rev)| {
            self.compare_doc(*id)
                .is_none_or(|d| d.edit.revision != *rev)
        })
    }

    /// What the view of document `id` paints for the comparison, if it is one of the two.
    pub(in crate::app) fn compare_overlay(&self, id: DocId) -> Option<Overlay> {
        if !self.compare_win.is_open() {
            return None;
        }
        let Phase::Done(done) = &self.compare_dlg.phase else {
            return None;
        };
        let side = done.ids.iter().position(|(d, _)| *d == id)?;
        if self.compare_stale(done) {
            return None;
        }
        Some(Overlay {
            marks: done.marks[side].clone(),
            selected: self.compare_dlg.selected,
        })
    }

    pub(in crate::app) fn compare_window(&mut self, ctx: &egui::Context) {
        if !self.compare_win.is_open() {
            // Closing forgets the result (and stops a comparison on its way).
            if !matches!(self.compare_dlg.phase, Phase::Idle) || self.compare_dlg.opening.is_some()
            {
                self.compare_dlg = CompareDialog::default();
            }
            return;
        }
        self.compare_step(ctx);
        let docs: Vec<(DocId, String)> = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref().map(|d| (d.id, self.compare_name(d.id))))
            .collect();
        let (stale, copy_denied) = match &self.compare_dlg.phase {
            Phase::Done(done) => (
                self.compare_stale(done),
                done.ids
                    .iter()
                    .any(|(id, _)| self.compare_doc(*id).is_some_and(|d| d.copy_denied)),
            ),
            _ => (false, false),
        };
        let view = View {
            docs,
            stale,
            copy_denied,
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("compare.title"),
            default_size: [660.0, 560.0],
            min_size: [520.0, 400.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.compare_win, ToolWindow::new("compare"));
        let mut state = std::mem::take(&mut self.cfg.compare_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.compare_dlg);
        let mut leave_out = self.cfg.compare_leave_out_edges;
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = compare_ui(ui, &mut dlg, &view, &mut leave_out);
        });
        self.compare_win = window;
        self.compare_dlg = dlg;
        if state != before || leave_out != self.cfg.compare_leave_out_edges {
            self.cfg_dirty = true;
        }
        self.cfg.compare_window = state;
        self.cfg.compare_leave_out_edges = leave_out;
        match request {
            Some(Request::Compare) => self.compare_dlg.phase = Phase::Waiting,
            Some(Request::Cancel) => {
                self.compare_dlg.phase = Phase::Idle;
                self.compare_dlg.selected = None;
            }
            Some(Request::Swap) => {
                let dlg = &mut self.compare_dlg;
                std::mem::swap(&mut dlg.older, &mut dlg.newer);
                dlg.phase = Phase::Idle;
                dlg.selected = None;
            }
            Some(Request::OpenFile) => {
                let dialog = rfd::FileDialog::new()
                    .set_title(t!("compare.open_file"))
                    .add_filter(t!("filter.pdf"), &["pdf"]);
                if let Some(path) = crate::modal::pick_file(dialog) {
                    self.compare_dlg.opening = Some(document::lexical_key(&path));
                    self.open_file_at(path, false, None);
                }
            }
            Some(Request::Select(i)) => self.show_change(i),
            Some(Request::Step(by)) => {
                let count = match &self.compare_dlg.phase {
                    Phase::Done(done) => done.cmp.changes.len(),
                    _ => 0,
                };
                let at = self.compare_dlg.selected;
                let next = match at {
                    Some(i) => i.saturating_add_signed(by).min(count.saturating_sub(1)),
                    None if by < 0 => count.saturating_sub(1),
                    None => 0,
                };
                if count > 0 {
                    self.show_change(next);
                }
            }
            Some(Request::Show(side)) => {
                self.compare_dlg.show = side;
                if let Some(i) = self.compare_dlg.selected {
                    self.show_change(i);
                }
            }
            Some(Request::SaveReport) => self.save_compare_report(),
            Some(Request::Close) => self.compare_win.close(),
            None => {}
        }
    }

    /// Goes on with what the window is doing: waits for the changes, starts, takes the answer.
    fn compare_step(&mut self, ctx: &egui::Context) {
        // A file opened with the button becomes the older document as soon as it is open.
        if let Some(key) = self.compare_dlg.opening.clone() {
            match self.tabs.iter().find(|t| t.matches(&key)) {
                Some(tab) if tab.doc.is_some() => {
                    self.compare_dlg.older = tab.doc.as_ref().map(|d| d.id);
                    self.compare_dlg.opening = None;
                }
                Some(tab) if tab.error.is_some() => self.compare_dlg.opening = None,
                None => self.compare_dlg.opening = None,
                _ => ctx.request_repaint_after(Duration::from_millis(200)),
            }
        }
        match &self.compare_dlg.phase {
            Phase::Waiting => match self.compare_inputs() {
                Err(error) => self.compare_dlg.phase = Phase::Failed(error),
                Ok(None) => ctx.request_repaint_after(Duration::from_millis(100)),
                Ok(Some(inputs)) => {
                    self.compare_dlg.phase = match self.start_compare(ctx, inputs) {
                        Ok(running) => Phase::Running(running),
                        Err(e) => Phase::Failed(t!("compare.err", error = e)),
                    };
                }
            },
            Phase::Running(running) => match running.result.try_recv() {
                Ok(answer) => {
                    let ids = running.ids;
                    self.compare_dlg.phase = match answer {
                        Ok(finished) => self.finish_compare(finished, ids),
                        Err(CompareError::Cancelled) => Phase::Idle,
                        Err(CompareError::NoText) => Phase::Failed(t!("compare.err.no_text")),
                    };
                    self.compare_dlg.selected = None;
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => {
                    self.compare_dlg.phase =
                        Phase::Failed(t!("compare.err", error = "internal error"));
                }
            },
            _ => {}
        }
    }

    /// The two documents with their revisions and page sizes once both are settled; `None` while
    /// their changes are still on the way to the worker; an error text when they cannot be compared.
    fn compare_inputs(&self) -> Result<Option<[Source; 2]>, String> {
        let dlg = &self.compare_dlg;
        let (Some(older), Some(newer)) = (dlg.older, dlg.newer) else {
            return Err(t!("compare.err.choose"));
        };
        if older == newer {
            return Err(t!("compare.err.same"));
        }
        let (Some(a), Some(b)) = (self.compare_doc(older), self.compare_doc(newer)) else {
            return Err(t!("compare.err.closed"));
        };
        let settled = |d: &document::DocView| {
            let e = &d.edit;
            e.settled() && !e.has_queued() && e.phase != Session::Preparing
        };
        if !(settled(a) && settled(b)) {
            return Ok(None);
        }
        let of = |d: &document::DocView| {
            let sizes = d.pages.iter().map(|p| Some((p.width, p.height))).collect();
            (d.id, d.edit.revision, sizes)
        };
        Ok(Some([of(a), of(b)]))
    }

    fn start_compare(&self, ctx: &egui::Context, inputs: [Source; 2]) -> std::io::Result<Running> {
        let engine = self.pdf.engine();
        let leave_out = self.cfg.compare_leave_out_edges;
        let cancel = CancelToken::default();
        let progress = Arc::new(Progress::default());
        let total: usize = inputs.iter().map(|i| i.2.len()).sum();
        progress.total.store(total, Ordering::Relaxed);
        let ids = [(inputs[0].0, inputs[0].1), (inputs[1].0, inputs[1].1)];
        let (token, repaint, shown) = (cancel.clone(), ctx.clone(), progress.clone());
        let (tx, result) = channel();
        std::thread::Builder::new()
            .name("compare".into())
            .spawn(move || {
                let read = |(id, _, sizes): &Source| {
                    compare::read_words(
                        sizes.len(),
                        |p| sizes[p],
                        |p| match engine.text(*id, p, &token) {
                            Ok(text) => Ok(text),
                            Err(PdfError::Cancelled) => Err(CompareError::Cancelled),
                            Err(_) if token.is_cancelled() => Err(CompareError::Cancelled),
                            // A page that cannot be read counts as a page without text.
                            Err(_) => Ok(PageText::default()),
                        },
                        leave_out,
                        |_| {
                            shown.done.fetch_add(1, Ordering::Relaxed);
                            repaint.request_repaint_after(Duration::from_millis(100));
                        },
                    )
                };
                let made = || -> Result<Finished, CompareError> {
                    let older = read(&inputs[0])?;
                    let newer = read(&inputs[1])?;
                    let cmp = compare::compare(older, newer, leave_out, &|| token.is_cancelled())?;
                    let marks = [cmp.marks(Side::Older), cmp.marks(Side::Newer)];
                    Ok(Finished { cmp, marks })
                };
                let _ = tx.send(made());
                repaint.request_repaint();
            })?;
        Ok(Running {
            result,
            cancel,
            progress,
            ids,
        })
    }

    fn finish_compare(&self, finished: Finished, ids: [(DocId, u64); 2]) -> Phase {
        let [older, newer] = finished.marks;
        Phase::Done(Box::new(Done {
            cmp: Arc::new(finished.cmp),
            marks: [Arc::new(older), Arc::new(newer)],
            ids,
            names: [self.compare_name(ids[0].0), self.compare_name(ids[1].0)],
        }))
    }

    /// Selects a change, puts both documents at it and shows the one chosen with *Show*.
    fn show_change(&mut self, at: usize) {
        let show = self.compare_dlg.show;
        let Phase::Done(done) = &self.compare_dlg.phase else {
            return;
        };
        let Some(change) = done.cmp.changes.get(at) else {
            return;
        };
        let target = done.ids[index(show)].0;
        let places: Vec<(DocId, GotoPlace)> = [Side::Older, Side::Newer]
            .into_iter()
            .map(|side| {
                let (page, x, y) = match done.cmp.place(change, side) {
                    Some((page, r)) => (page, Some(r.x0), Some(r.y0)),
                    None => (done.cmp.pages_of(change, side).start, None, None),
                };
                let place = GotoPlace {
                    page,
                    x,
                    y,
                    upright: true,
                    centred: true,
                    restored: false,
                };
                (done.ids[index(side)].0, place)
            })
            .collect();
        self.compare_dlg.selected = Some(at);
        for (id, place) in places {
            let presenting = self.presenting();
            let Some(tab) = self.tab_of_doc(id) else {
                continue;
            };
            if let Some(doc) = self.tabs[tab].doc.as_mut() {
                // So Back leads out of the place (only for the one that is shown).
                if id == target && !presenting {
                    doc.record_jump();
                }
                doc.view.goto_place = Some(place);
            }
        }
        if let Some(tab) = self.tab_of_doc(target) {
            self.activate_tab(tab);
        }
    }

    /// *Save report…*: HTML or text, as the name of the file says.
    fn save_compare_report(&mut self) {
        let Phase::Done(done) = &self.compare_dlg.phase else {
            return;
        };
        let dialog = rfd::FileDialog::new()
            .set_title(t!("compare.save_report"))
            .set_file_name("comparison.html")
            .add_filter(t!("compare.filter.html"), &["html"])
            .add_filter(t!("compare.filter.text"), &["txt"]);
        let Some(path) = crate::modal::save_file(dialog) else {
            return;
        };
        let text = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
        let [older, newer] = &done.names;
        let content = if text {
            report::text_report(&done.cmp, older, newer)
        } else {
            report::html_report(&done.cmp, older, newer)
        };
        match save::write(&path, &Content::Bytes(content.into_bytes()), None) {
            Ok(_) => self.info(t!("compare.report_saved", path = path.display())),
            Err(e) => self.info(t!("compare.report_failed", error = e)),
        }
    }
}

/// The two combo boxes and what goes with them.
fn pickers(ui: &mut egui::Ui, dlg: &mut CompareDialog, view: &View, request: &mut Option<Request>) {
    let name = |id: Option<DocId>| {
        id.and_then(|id| view.docs.iter().find(|(d, _)| *d == id))
            .map_or_else(|| t!("compare.choose"), |(_, n)| n.clone())
    };
    egui::Grid::new("compare_pick")
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            for (label, id, key) in [
                (t!("compare.older"), &mut dlg.older, "compare_older"),
                (t!("compare.newer"), &mut dlg.newer, "compare_newer"),
            ] {
                ui.label(label);
                egui::ComboBox::from_id_salt(key)
                    .width(360.0)
                    .selected_text(name(*id))
                    .show_ui(ui, |ui| {
                        for (doc, n) in &view.docs {
                            ui.selectable_value(id, Some(*doc), n);
                        }
                    });
                ui.end_row();
            }
        });
    ui.horizontal(|ui| {
        if ui.button(t!("compare.swap")).clicked() {
            *request = Some(Request::Swap);
        }
        if ui.button(t!("compare.open_file")).clicked() {
            *request = Some(Request::OpenFile);
        }
    });
}

/// A row of the list: pages, and the old text struck through in red, the new one in green.
fn row_job(
    ui: &egui::Ui,
    font: &egui::FontId,
    cmp: &Comparison,
    at: usize,
    selected: bool,
) -> egui::text::LayoutJob {
    let change = &cmp.changes[at];
    // Red and green cannot be read on the selection colour: the selected row has one colour, the
    // sign and the line through the old text still tell the sides apart.
    let on_selection = selected.then(|| ui.visuals().selection.stroke.color);
    let format = |color: egui::Color32, strike: bool| {
        let color = on_selection.unwrap_or(color);
        egui::TextFormat {
            font_id: font.clone(),
            color,
            strikethrough: if strike {
                egui::Stroke::new(1.0, color)
            } else {
                egui::Stroke::NONE
            },
            ..Default::default()
        }
    };
    let (strong, _) = kind_colors(change.kind);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.append(
        &t!("results.page", page = report::pages_text(change)),
        0.0,
        format(ui.visuals().weak_text_color(), false),
    );
    job.append("  ", 0.0, format(strong, false));
    let sign = match change.kind {
        Kind::Added | Kind::PagesAdded => "+",
        Kind::Removed | Kind::PagesRemoved => "−",
        Kind::Changed => "~",
    };
    job.append(sign, 0.0, format(strong, false));
    job.append(" ", 0.0, format(strong, false));
    if matches!(change.kind, Kind::PagesAdded | Kind::PagesRemoved) {
        let words = change.a.len() + change.b.len();
        let label = t!(report::kind_label(change.kind));
        job.append(&format!("{label} ({words}) "), 0.0, format(strong, false));
    }
    let (red, green) = (kind_colors(Kind::Removed).0, kind_colors(Kind::Added).0);
    let old = cmp.text_of(change, Side::Older, 70);
    if !old.is_empty() {
        job.append(&old, 0.0, format(red, true));
        job.append(" ", 0.0, format(red, false));
    }
    let new = cmp.text_of(change, Side::Newer, 70);
    job.append(&new, 0.0, format(green, false));
    job
}

fn list(ui: &mut egui::Ui, done: &Done, selected: Option<usize>, request: &mut Option<Request>) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let spacing = ui.spacing();
    let height = spacing
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Body) + 2.0 * spacing.button_padding.y);
    let width = ui.available_width();
    egui::ScrollArea::vertical().auto_shrink(false).show_rows(
        ui,
        height,
        done.cmp.changes.len(),
        |ui, range| {
            for at in range {
                let job = row_job(ui, &font, &done.cmp, at, selected == Some(at));
                let button = egui::Button::selectable(selected == Some(at), job)
                    .min_size(egui::vec2(width, height));
                if ui.add(button).clicked() {
                    *request = Some(Request::Select(at));
                }
            }
        },
    );
}

fn compare_ui(
    ui: &mut egui::Ui,
    dlg: &mut CompareDialog,
    view: &View,
    leave_out: &mut bool,
) -> Option<Request> {
    let mut request = None;
    let busy = matches!(dlg.phase, Phase::Waiting | Phase::Running(_));
    ui.add_enabled_ui(!busy, |ui| {
        pickers(ui, dlg, view, &mut request);
        ui.checkbox(leave_out, t!("compare.leave_out_edges"));
    });
    ui.horizontal(|ui| {
        if busy {
            if ui.button(t!("compare.cancel")).clicked() {
                request = Some(Request::Cancel);
            }
            match &dlg.phase {
                Phase::Running(running) => {
                    let total = running.progress.total.load(Ordering::Relaxed);
                    let done = running.progress.done.load(Ordering::Relaxed);
                    let part = if total == 0 {
                        0.0
                    } else {
                        done as f32 / total as f32
                    };
                    ui.add(egui::ProgressBar::new(part).text(t!(
                        "compare.progress",
                        done = done,
                        total = total
                    )));
                }
                _ => {
                    ui.spinner();
                    ui.label(t!("compare.waiting"));
                }
            }
        } else {
            let ready = dlg.older.is_some() && dlg.newer.is_some() && dlg.older != dlg.newer;
            if ui
                .add_enabled(ready, egui::Button::new(t!("compare.compare")))
                .clicked()
            {
                request = Some(Request::Compare);
            }
        }
    });
    ui.separator();
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            if ui.button(t!("compare.close")).clicked() {
                request = Some(Request::Close);
            }
            let done = matches!(dlg.phase, Phase::Done(_));
            let button = ui.add_enabled(
                done && !view.copy_denied && !view.stale,
                egui::Button::new(t!("compare.save_report")),
            );
            if button.clicked() {
                request = Some(Request::SaveReport);
            }
            if view.copy_denied {
                button.on_disabled_hover_text(t!("compare.report_denied"));
            }
        });
        ui.separator();
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            match &dlg.phase {
                Phase::Failed(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                Phase::Done(done) => {
                    results(ui, dlg.selected, dlg.show, done, view.stale, &mut request)
                }
                _ => {
                    ui.label(egui::RichText::new(t!("compare.intro")).weak());
                }
            }
        });
    });
    request
}

/// The summary, the navigation and the list of a result.
fn results(
    ui: &mut egui::Ui,
    selected: Option<usize>,
    show: Side,
    done: &Done,
    stale: bool,
    request: &mut Option<Request>,
) {
    ui.label(egui::RichText::new(report::summary(&done.cmp)).strong());
    for note in report::notes(&done.cmp) {
        ui.label(egui::RichText::new(note).weak());
    }
    if stale {
        ui.colored_label(ui.visuals().warn_fg_color, t!("compare.stale"));
    }
    ui.add_enabled_ui(!stale, |ui| {
        ui.horizontal(|ui| {
            let some = !done.cmp.changes.is_empty();
            if ui
                .add_enabled(some, egui::Button::new(t!("compare.previous")))
                .clicked()
            {
                *request = Some(Request::Step(-1));
            }
            if ui
                .add_enabled(some, egui::Button::new(t!("compare.next")))
                .clicked()
            {
                *request = Some(Request::Step(1));
            }
            ui.separator();
            ui.label(t!("compare.show"));
            for (side, key) in [
                (Side::Older, "compare.older"),
                (Side::Newer, "compare.newer"),
            ] {
                if ui.selectable_label(show == side, t!(key)).clicked() && show != side {
                    *request = Some(Request::Show(side));
                }
            }
        });
        list(ui, done, selected, request);
    });
}
