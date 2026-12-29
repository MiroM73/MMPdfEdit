//! Bookmarks → Generate Bookmarks… (#85): the pages are read on the worker (styled lines, a window
//! of jobs at the lowest priority like a search), `crate::outline_gen` makes the bookmarks on a
//! thread of its own whenever an option changes, and this tool window shows them for review –
//! keep or leave out, rename, change the page, move, indent – before they are applied (one Undo
//! step).

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, channel};

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::outline_gen::{self, GenItem, Method, Options, Zone};
use crate::panes::bookmarks_edit::BookmarkRequest;
use crate::pdf::edit::PageState;
use crate::pdf::service::CancelToken;
use crate::pdf::styles::PageStyles;

/// How many pages are with the worker at once.
const READ_WINDOW: usize = 16;

/// A generation while its window is open.
pub(in crate::app) struct GenDialog {
    pub doc: DocId,
    pages: Vec<Option<PageStyles>>,
    next: usize,
    answered: usize,
    tokens: VecDeque<CancelToken>,
    /// The pages as they were when the reading started: the result is for them only.
    state: PageState,
    /// The pages changed meanwhile (an operation of the Organize tab).
    stale: bool,
    labels: Vec<String>,
    options: Options,
    items: Vec<GenItem>,
    /// The generation running on its thread.
    computing: Option<Receiver<Vec<GenItem>>>,
    /// The options changed while it ran: it runs again.
    again: bool,
    /// It ran once (after every page was read).
    started: bool,
    /// Every page read, shared with the threads that generate (built once).
    all: Option<std::sync::Arc<Vec<PageStyles>>>,
    /// The pages have no text (a scan): only a bookmark per page can be made.
    scan: bool,
    /// A page with text was read.
    has_text: bool,
    append: bool,
}

impl GenDialog {
    /// Pages are being read or the bookmarks made.
    pub(in crate::app) fn running(&self) -> bool {
        self.computing.is_some() || !self.tokens.is_empty()
    }

    fn read_all(&self) -> bool {
        self.answered == self.pages.len()
    }

    fn cancel(&mut self) {
        for token in self.tokens.drain(..) {
            token.cancel();
        }
    }

    /// Keeps `READ_WINDOW` page jobs with the worker.
    fn fill(&mut self, pdf: &PdfService) {
        while self.tokens.len() < READ_WINDOW && self.next < self.pages.len() {
            self.tokens.push_back(pdf.page_styles(self.doc, self.next));
            self.next += 1;
        }
    }

    /// Runs the generation on a thread (normalising tens of thousands of lines is a visible stop
    /// on the UI thread).
    fn compute(&mut self, ctx: &egui::Context) {
        if self.computing.is_some() {
            self.again = true;
            return;
        }
        // Every page read: shared once, not copied for every run.
        let pages = self
            .all
            .get_or_insert_with(|| {
                let all: Vec<PageStyles> = self
                    .pages
                    .iter_mut()
                    .map(|p| p.take().unwrap_or_default())
                    .collect();
                std::sync::Arc::new(all)
            })
            .clone();
        let labels = self.labels.clone();
        let mut options = self.options.clone();
        if self.scan {
            options.method = Method::Pages;
        }
        let titles: Vec<String> = (0..pages.len())
            .map(|p| {
                let label = labels.get(p).filter(|l| !l.is_empty()).cloned();
                t!(
                    "bookmarks.page_title",
                    page = label.unwrap_or_else(|| (p + 1).to_string())
                )
            })
            .collect();
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let items = outline_gen::generate(&pages, &labels, &options, &|p| titles[p].clone());
            let _ = send.send(items);
            ctx.request_repaint();
        });
        self.computing = Some(receive);
    }
}

impl App {
    /// Opens the window for the active document and starts reading its pages.
    pub(in crate::app) fn open_bookmark_gen(&mut self) {
        if let Some(old) = self.bookmark_gen.as_mut() {
            old.cancel();
        }
        let Some(doc) = self.doc() else { return };
        let options = Options {
            method: self.cfg.gen_method,
            max_levels: usize::from(self.cfg.gen_max_levels.clamp(1, 6)),
            min_len: usize::from(self.cfg.gen_min_len),
            skip_running: self.cfg.gen_skip_running,
            skip_title: self.cfg.gen_skip_title,
        };
        let mut dialog = GenDialog {
            doc: doc.id,
            pages: vec![None; doc.pages.len()],
            next: 0,
            answered: 0,
            tokens: VecDeque::new(),
            state: doc.edit.pages.clone(),
            stale: false,
            labels: doc.pane.labels.clone(),
            options,
            items: Vec::new(),
            computing: None,
            again: false,
            started: false,
            all: None,
            scan: false,
            has_text: false,
            append: false,
        };
        dialog.fill(&self.pdf);
        self.bookmark_gen = Some(dialog);
        self.bookmark_gen_win.open_from(self.win.id, false);
    }

    pub(in crate::app) fn styles_received(
        &mut self,
        doc: DocId,
        page: usize,
        result: Result<PageStyles, PdfError>,
    ) {
        let Some(dialog) = self
            .bookmark_gen
            .as_mut()
            .filter(|d| d.doc == doc && !d.stale)
        else {
            return;
        };
        if page >= dialog.pages.len() || dialog.pages[page].is_some() {
            return;
        }
        dialog.tokens.pop_front();
        // A page that cannot be read has no lines.
        let styles = result.unwrap_or_default();
        if !styles.lines.is_empty() {
            dialog.has_text = true;
        }
        dialog.pages[page] = Some(styles);
        dialog.answered += 1;
        if dialog.read_all() {
            dialog.scan = !dialog.has_text;
        }
        dialog.fill(&self.pdf);
    }

    /// The pages of a document were changed: a generation of it is for pages that are gone.
    pub(in crate::app) fn bookmark_gen_pages_changed(&mut self, doc: DocId) {
        if let Some(dialog) = self.bookmark_gen.as_mut().filter(|d| d.doc == doc) {
            dialog.cancel();
            dialog.stale = true;
        }
    }

    pub(in crate::app) fn bookmark_gen_window(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.bookmark_gen.take() else {
            return;
        };
        // The result of the thread; the first one once every page is read.
        if let Some(items) = state.computing.as_ref().and_then(|r| r.try_recv().ok()) {
            state.items = items;
            state.computing = None;
            if std::mem::take(&mut state.again) {
                state.compute(ctx);
            }
        }
        if state.read_all() && !state.started && !state.stale {
            state.started = true;
            state.compute(ctx);
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("bookmarks.gen_title"),
            default_size: [620.0, 600.0],
            min_size: [440.0, 360.0],
            on_top: false,
        };
        let mut window =
            std::mem::replace(&mut self.bookmark_gen_win, ToolWindow::new("bookmarks_gen"));
        let mut geometry = std::mem::take(&mut self.cfg.bookmark_gen_window);
        let before = geometry.clone();
        let (mut apply, mut close) = (false, false);
        let before_options = state.options.clone();
        let pages = state.pages.len();
        let scan = state.scan;
        window.show(ctx, native, &spec, &mut geometry, |ui| {
            if state.stale {
                ui.colored_label(
                    egui::Color32::from_rgb(230, 150, 40),
                    t!("bookmarks.gen_stale"),
                );
            } else if !state.read_all() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t!(
                        "bookmarks.gen_reading",
                        page = state.answered,
                        pages = pages
                    ));
                });
            }
            options_ui(ui, &mut state.options, scan);
            ui.separator();
            if state.computing.is_some() {
                ui.spinner();
            }
            let kept = state.items.iter().filter(|i| i.keep).count();
            ui.label(t!("bookmarks.gen_count", count = kept));
            let footer = 70.0;
            egui::ScrollArea::vertical()
                .id_salt("bookmarks_gen_list")
                .max_height((ui.available_height() - footer).max(80.0))
                .auto_shrink([false, false])
                .show(ui, |ui| items_ui(ui, &mut state.items, pages));
            ui.separator();
            ui.checkbox(&mut state.append, t!("bookmarks.import_append"));
            ui.horizontal(|ui| {
                apply = ui
                    .add_enabled(
                        kept > 0 && !state.stale && state.computing.is_none(),
                        egui::Button::new(t!("bookmarks.gen_apply")),
                    )
                    .clicked();
                close = ui.button(t!("bookmarks.cancel")).clicked();
            });
        });
        if state.options != before_options {
            self.cfg.gen_method = state.options.method;
            self.cfg.gen_max_levels = state.options.max_levels as u8;
            self.cfg.gen_min_len = state.options.min_len as u8;
            self.cfg.gen_skip_running = state.options.skip_running;
            self.cfg.gen_skip_title = state.options.skip_title;
            self.cfg_dirty = true;
            if state.started {
                state.compute(ctx);
            }
        }
        if !state.read_all() && !state.stale || state.computing.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if apply {
            let same = self.doc().is_some_and(|d| {
                d.id == state.doc && same_pages(&d.edit.pages, &state.state, pages)
            });
            if same {
                let nodes = outline_gen::to_tree(&state.items);
                self.bookmark_request(
                    ctx,
                    BookmarkRequest::Generated {
                        nodes,
                        append: state.append,
                    },
                );
                close = true;
            } else {
                self.info(t!("bookmarks.gen_stale"));
            }
        }
        // The document is gone: nothing to generate for.
        if close
            || !self
                .tabs
                .iter()
                .any(|t| t.doc.as_ref().is_some_and(|d| d.id == state.doc))
        {
            state.cancel();
            window.close();
        }
        if geometry != before {
            self.cfg_dirty = true;
        }
        self.cfg.bookmark_gen_window = geometry;
        self.bookmark_gen = window.is_open().then_some(state);
        self.bookmark_gen_win = window;
    }
}

/// The same pages: before the edit session exists the state is empty, which is the pages as the
/// file has them.
fn same_pages(a: &PageState, b: &PageState, count: usize) -> bool {
    let norm = |s: &PageState| {
        if s.order.is_empty() {
            PageState::identity(count)
        } else {
            s.clone()
        }
    };
    norm(a) == norm(b)
}

fn options_ui(ui: &mut egui::Ui, options: &mut Options, scan: bool) {
    if scan {
        ui.colored_label(
            egui::Color32::from_rgb(230, 150, 40),
            t!("bookmarks.gen_scan"),
        );
    }
    ui.horizontal(|ui| {
        ui.label(t!("bookmarks.gen_method"));
        let name = |m: Method| match m {
            Method::Headings => t!("bookmarks.gen_headings"),
            Method::Contents => t!("bookmarks.gen_contents"),
            Method::Pages => t!("bookmarks.gen_pages"),
        };
        egui::ComboBox::from_id_salt(egui::Id::unique("gen_method"))
            .selected_text(name(if scan { Method::Pages } else { options.method }))
            .show_ui(ui, |ui| {
                for m in [Method::Headings, Method::Contents, Method::Pages] {
                    ui.add_enabled_ui(!scan || m == Method::Pages, |ui| {
                        ui.selectable_value(&mut options.method, m, name(m));
                    });
                }
            });
    });
    if options.method == Method::Pages || scan {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(t!("bookmarks.gen_levels"));
        ui.add(egui::DragValue::new(&mut options.max_levels).range(1..=6));
        ui.label(t!("bookmarks.gen_min_len"));
        ui.add(egui::DragValue::new(&mut options.min_len).range(1..=40));
    });
    ui.checkbox(&mut options.skip_running, t!("bookmarks.gen_skip_running"));
    if options.method == Method::Headings {
        ui.checkbox(&mut options.skip_title, t!("bookmarks.gen_skip_title"));
    }
}

/// The row being dragged and the end of its block (the row and the deeper rows below it).
struct DraggedRow(usize, usize);

/// The rows of the result: keep, the title (indented by level), the page and the buttons that
/// move or indent it.
fn items_ui(ui: &mut egui::Ui, items: &mut Vec<GenItem>, pages: usize) {
    enum Act {
        Up,
        Down,
        Indent,
        Outdent,
        Delete,
    }
    let mut act: Option<(usize, Act)> = None;
    let mut dropped: Option<(usize, usize, Zone)> = None;
    let count = items.len();
    let ends: Vec<usize> = (0..count)
        .map(|i| outline_gen::block_end(items, i))
        .collect();
    for (i, item) in items.iter_mut().enumerate() {
        let line = ui.horizontal(|ui| {
            ui.checkbox(&mut item.keep, "");
            let grip = ui
                .add(
                    egui::Label::new("≡")
                        .selectable(false)
                        .sense(egui::Sense::drag()),
                )
                .on_hover_cursor(egui::CursorIcon::Grab)
                .on_hover_text(t!("bookmarks.gen_drag"));
            grip.dnd_set_drag_payload(DraggedRow(i, ends[i]));
            // The indentation comes out of the title, so the columns after it stay aligned.
            let indent = (item.level as f32 * 16.0).min(96.0);
            ui.add_space(indent);
            let mut edit = egui::TextEdit::singleline(&mut item.title)
                .desired_width(uizoom::px(ui.ctx(), 280.0 - indent));
            if !item.keep {
                edit = edit.text_color(ui.visuals().weak_text_color());
            }
            ui.add(edit);
            let mut shown = item.page + 1;
            if ui
                .add(egui::DragValue::new(&mut shown).range(1..=pages.max(1)))
                .on_hover_text(t!("bookmarks.gen_page"))
                .changed()
            {
                item.page = shown - 1;
                item.y = 0.0;
                item.verified = true;
            }
            if !item.verified {
                ui.weak("?").on_hover_text(t!("bookmarks.gen_unverified"));
            }
            let mut button = |ui: &mut egui::Ui, text: &str, tip: &str, what: Act| {
                if ui.small_button(text).on_hover_text(t!(tip)).clicked() {
                    act = Some((i, what));
                }
            };
            button(ui, "↑", "bookmarks.move_up", Act::Up);
            button(ui, "↓", "bookmarks.move_down", Act::Down);
            button(ui, "←", "bookmarks.outdent", Act::Outdent);
            button(ui, "→", "bookmarks.indent", Act::Indent);
            button(ui, "✕", "bookmarks.delete", Act::Delete);
        });
        // A row dragged over this one: the upper quarter puts it before the row, the lower
        // quarter after it, the middle makes it the last child (as in the Bookmarks pane).
        let rect = line.response.rect;
        if let Some(dragged) = line.response.dnd_hover_payload::<DraggedRow>()
            && dragged.0 != i
            && let Some(pos) = ui.ctx().pointer_interact_pos()
        {
            let t = (pos.y - rect.top()) / rect.height().max(1.0);
            let zone = if t < 0.25 {
                Zone::Before
            } else if t > 0.75 {
                Zone::After
            } else {
                Zone::Into
            };
            // Over its own block nothing can be dropped, so nothing is drawn either.
            if i < dragged.0 || i >= dragged.1 {
                let stroke = egui::Stroke::new(2.0, ui.visuals().selection.stroke.color);
                match zone {
                    Zone::Before => {
                        ui.painter().hline(rect.x_range(), rect.top(), stroke);
                    }
                    Zone::After => {
                        ui.painter().hline(rect.x_range(), rect.bottom(), stroke);
                    }
                    Zone::Into => {
                        ui.painter()
                            .rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Inside);
                    }
                }
                if line.response.dnd_release_payload::<DraggedRow>().is_some() {
                    dropped = Some((dragged.0, i, zone));
                }
            }
        }
    }
    if let Some((from, onto, zone)) = dropped {
        outline_gen::move_to(items, from, onto, zone);
    }
    match act {
        Some((i, Act::Up)) if i > 0 => items.swap(i, i - 1),
        Some((i, Act::Down)) if i + 1 < count => items.swap(i, i + 1),
        Some((i, Act::Indent)) => outline_gen::indent(items, i),
        Some((i, Act::Outdent)) => outline_gen::outdent(items, i),
        Some((i, Act::Delete)) => {
            items.remove(i);
        }
        _ => {}
    }
}
