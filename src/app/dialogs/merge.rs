//! The Merge Files window (Organize / Convert → Merge Files…, #105): a list of PDF files, each
//! with its pages and password, put together into a new file that is then opened. Files are read
//! and written on threads of their own (`splitmerge`).

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::document::lexical_key;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::edit::EditError;
use crate::save::{self, Content};
use crate::splitmerge::{self, InputError, MergeInput, MergeOptions, Progress};

/// Row ids are never used twice, not even by a later window: egui keeps the undo history of a
/// text field under its id, and that of a password field holds the password (#73).
static NEXT_ROW: AtomicU64 = AtomicU64::new(1);

/// What is known of a file in the list.
enum State {
    Reading(Receiver<Result<usize, InputError>>),
    Pages(usize),
    /// The password is missing or wrong.
    Locked(String),
    Failed(String),
}

struct Row {
    /// Names the widgets of the row: it moves with the row.
    id: u64,
    path: PathBuf,
    range: String,
    /// Never saved or logged; gone with the row.
    password: String,
    locked: bool,
    state: State,
}

/// The files are being put together.
struct Running {
    progress: Arc<Progress>,
    rx: Receiver<Result<PathBuf, String>>,
}

#[derive(Default)]
pub(in crate::app) struct MergeDialog {
    rows: Vec<Row>,
    options: MergeOptions,
    error: Option<String>,
    running: Option<Running>,
}

enum Request {
    Add,
    Dropped(Vec<PathBuf>),
    Unlock(usize),
    Remove(usize),
    Move(usize, bool),
    Merge,
    Cancel,
    Close,
}

fn read(ctx: &egui::Context, path: PathBuf, password: Option<String>) -> State {
    let (tx, rx) = channel();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("pdf-merge-read".into())
        .spawn(move || {
            let input = MergeInput {
                path,
                password,
                ..MergeInput::default()
            };
            let _ = tx.send(splitmerge::page_count(&input));
            repaint.request_repaint();
        });
    match spawned {
        Ok(_) => State::Reading(rx),
        Err(e) => State::Failed(t!("insert.err.read", error = e)),
    }
}

impl MergeDialog {
    /// Files are being merged.
    pub(in crate::app) fn running(&self) -> bool {
        self.running.is_some()
    }

    fn add(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        for path in paths {
            self.rows.push(Row {
                id: NEXT_ROW.fetch_add(1, Ordering::Relaxed),
                state: read(ctx, path.clone(), None),
                path,
                range: String::new(),
                password: String::new(),
                locked: false,
            });
        }
        self.error = None;
    }

    /// Takes the answers of the reading threads.
    fn poll_rows(&mut self) {
        for row in &mut self.rows {
            let State::Reading(rx) = &row.state else {
                continue;
            };
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => Err(InputError::Pdf(EditError::Unreadable(
                    "internal error".into(),
                ))),
            };
            row.state = match result {
                Ok(pages) => State::Pages(pages),
                Err(e) => {
                    // The owner password allows what the permissions forbid (#166), so the field
                    // is offered for a forbidden file as well.
                    let text = match e {
                        InputError::Pdf(EditError::PagesForbidden) => t!("merge.err.forbidden"),
                        _ => splitmerge::input_message(&e),
                    };
                    if matches!(
                        e,
                        InputError::Pdf(
                            EditError::Encrypted
                                | EditError::WrongPassword
                                | EditError::PagesForbidden
                        )
                    ) {
                        row.locked = true;
                        State::Locked(text)
                    } else {
                        State::Failed(text)
                    }
                }
            };
        }
    }

    fn ready(&self) -> bool {
        !self.rows.is_empty()
            && self
                .rows
                .iter()
                .all(|row| matches!(row.state, State::Pages(_)))
    }

    fn inputs(&self) -> Vec<MergeInput> {
        self.rows
            .iter()
            .map(|row| MergeInput {
                path: row.path.clone(),
                range: row.range.clone(),
                password: row.locked.then(|| row.password.clone()),
            })
            .collect()
    }
}

/// Puts the files together and writes `target`.
fn start(
    ctx: &egui::Context,
    inputs: Vec<MergeInput>,
    options: MergeOptions,
    target: PathBuf,
) -> Result<Running, String> {
    let progress = Arc::new(Progress::default());
    let (tx, rx) = channel();
    let repaint = ctx.clone();
    let shared = progress.clone();
    std::thread::Builder::new()
        .name("pdf-merge".into())
        .spawn(move || {
            let made = || {
                let bytes =
                    splitmerge::merge(&inputs, options, &shared, &|| repaint.request_repaint())
                        .map_err(|e| match &e {
                            splitmerge::MergeError::Input(i, _) => format!(
                                "{}: {}",
                                inputs[*i].path.display(),
                                splitmerge::merge_message(&e)
                            ),
                            _ => splitmerge::merge_message(&e),
                        })?;
                if shared.cancel.load(Ordering::Relaxed) {
                    return Err(t!("copy.cancelled"));
                }
                save::write(&target, &Content::Bytes(bytes), None)
                    .map_err(|e| splitmerge::save_message(&e))?;
                Ok(target.clone())
            };
            let _ = tx.send(made());
            repaint.request_repaint();
        })
        .map_err(|e| e.to_string())?;
    Ok(Running { progress, rx })
}

impl App {
    /// Organize / Convert → Merge Files…
    pub(in crate::app) fn open_merge_dialog(&mut self) {
        let busy = self.merge_dlg.running();
        self.merge_win.open_from(self.win.id, busy);
    }

    /// Closing forgets the list with its passwords and stops a merge on its way.
    fn close_merge(&mut self) {
        if let Some(running) = &self.merge_dlg.running {
            running.progress.cancel.store(true, Ordering::Relaxed);
        }
        self.merge_dlg = MergeDialog::default();
        self.merge_win.close();
    }

    pub(in crate::app) fn merge_window(&mut self, ctx: &egui::Context) {
        self.poll_merge(ctx);
        if !self.merge_win.is_open() {
            return;
        }
        self.merge_dlg.poll_rows();
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("merge.title"),
            default_size: [640.0, 440.0],
            min_size: [520.0, 320.0],
            on_top: false,
        };
        // Files open with changes that are not saved: the merge reads the file, not the tab.
        let unsaved: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| t.doc.as_ref().is_some_and(|d| d.edit.unsaved()))
            .map(|t| t.lexical.clone())
            .collect();
        let mut window = std::mem::replace(&mut self.merge_win, ToolWindow::new("merge"));
        let mut state = std::mem::take(&mut self.cfg.merge_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.merge_dlg);
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = merge_ui(ui, &mut dlg, &unsaved);
        });
        let closed = !window.is_open() || matches!(request, Some(Request::Close));
        self.merge_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.merge_window = state;
        match request {
            Some(Request::Add) => {
                let dialog = rfd::FileDialog::new()
                    .set_title(t!("merge.add"))
                    .add_filter(t!("filter.pdf"), &["pdf"]);
                if let Some(paths) = crate::modal::pick_files(dialog) {
                    dlg.add(ctx, paths);
                }
            }
            Some(Request::Dropped(paths)) => dlg.add(ctx, paths),
            Some(Request::Unlock(at)) => {
                let row = &mut dlg.rows[at];
                row.state = read(ctx, row.path.clone(), Some(row.password.clone()));
            }
            Some(Request::Remove(at)) => {
                dlg.rows.remove(at);
            }
            Some(Request::Move(at, up)) => {
                let to = if up { at - 1 } else { at + 1 };
                dlg.rows.swap(at, to);
            }
            Some(Request::Merge) => self.start_merge(ctx, &mut dlg),
            Some(Request::Cancel) => {
                if let Some(running) = &dlg.running {
                    running.progress.cancel.store(true, Ordering::Relaxed);
                }
            }
            Some(Request::Close) | None => {}
        }
        self.merge_dlg = dlg;
        if closed {
            self.close_merge();
        }
    }

    fn start_merge(&mut self, ctx: &egui::Context, dlg: &mut MergeDialog) {
        let Some(first) = dlg.rows.first() else {
            return;
        };
        let name = t!("merge.name", name = splitmerge::stem(&first.path));
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("merge.save"))
            .add_filter(t!("filter.pdf"), &["pdf"])
            .set_file_name(format!("{name}.pdf"));
        if let Some(dir) = first.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(target) = self.save_target(dialog) else {
            return;
        };
        let inputs = dlg.inputs();
        let key = lexical_key(&target);
        // Not over a file that is open, nor over one of its own sources.
        if self.open_elsewhere(&target)
            || self.tabs.iter().any(|t| t.lexical == key)
            || inputs.iter().any(|i| same_name(&i.path, &target))
        {
            dlg.error = Some(t!("save.error.open"));
            return;
        }
        match start(ctx, inputs, dlg.options, target) {
            Ok(running) => {
                dlg.error = None;
                dlg.running = Some(running);
            }
            Err(e) => dlg.error = Some(e),
        }
    }

    /// Takes the answer of the merging thread: the new file is opened.
    fn poll_merge(&mut self, ctx: &egui::Context) {
        let Some(running) = &self.merge_dlg.running else {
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
        self.merge_dlg.running = None;
        match result {
            Ok(path) => {
                self.close_merge();
                self.info(t!("merge.done", path = path.display()));
                self.open_file_at(path, true, None);
            }
            Err(e) => self.merge_dlg.error = Some(e),
        }
    }
}

fn same_name(a: &Path, b: &Path) -> bool {
    lexical_key(a) == lexical_key(b)
}

fn merge_ui(ui: &mut egui::Ui, dlg: &mut MergeDialog, unsaved: &[String]) -> Option<Request> {
    let mut request = None;
    // Files dropped on this window.
    let dropped: Vec<PathBuf> = ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
            .collect()
    });
    if !dropped.is_empty() && dlg.running.is_none() {
        request = Some(Request::Dropped(dropped));
    }
    let running = dlg.running.as_ref().map(|r| r.progress.clone());
    // The buttons first (at the bottom), the list takes the rest.
    egui::Panel::bottom("merge_buttons")
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.add_enabled_ui(running.is_none(), |ui| {
                ui.checkbox(&mut dlg.options.keep_bookmarks, t!("merge.keep_bookmarks"));
                ui.checkbox(&mut dlg.options.file_bookmarks, t!("merge.file_bookmarks"));
            });
            if let Some(error) = &dlg.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if let Some(progress) = &running {
                let done = progress.done.load(Ordering::Relaxed);
                let total = progress.total.load(Ordering::Relaxed).max(1);
                let fraction = done as f32 / total as f32;
                ui.add(egui::ProgressBar::new(fraction).text(format!("{done} / {total}")));
            }
            ui.horizontal(|ui| {
                let add = egui::Button::new(t!("merge.add"));
                if ui.add_enabled(running.is_none(), add).clicked() {
                    request = Some(Request::Add);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t!("insert.close")).clicked() {
                        request = Some(Request::Close);
                    }
                    if running.is_some() {
                        if ui.button(t!("split.cancel")).clicked() {
                            request = Some(Request::Cancel);
                        }
                    } else {
                        let merge = egui::Button::new(t!("merge.run"));
                        if ui.add_enabled(dlg.ready(), merge).clicked() {
                            request = Some(Request::Merge);
                        }
                    }
                });
            });
        });
    if dlg.rows.is_empty() {
        ui.weak(t!("merge.empty"));
        return request;
    }
    let count = dlg.rows.len();
    let idle = running.is_none();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_enabled_ui(idle, |ui| {
                for (at, row) in dlg.rows.iter_mut().enumerate() {
                    ui.push_id(row.id, |ui| {
                        if let Some(r) = row_ui(ui, row, at, count, unsaved) {
                            request = Some(r);
                        }
                    });
                    ui.separator();
                }
            });
        });
    request
}

fn row_ui(
    ui: &mut egui::Ui,
    row: &mut Row,
    at: usize,
    count: usize,
    unsaved: &[String],
) -> Option<Request> {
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
        let name = row.path.file_name().unwrap_or_default().to_string_lossy();
        ui.add(egui::Label::new(format!("{}. {name}", at + 1)).truncate())
            .on_hover_text(row.path.display().to_string());
    });
    ui.horizontal(|ui| match &row.state {
        State::Reading(_) => {
            ui.spinner();
            ui.label(t!("insert.reading"));
        }
        State::Pages(pages) => {
            ui.label(t!("merge.pages", count = *pages));
            ui.add(
                egui::TextEdit::singleline(&mut row.range)
                    .hint_text(t!("merge.all_pages"))
                    .desired_width(uizoom::px(ui.ctx(), 160.0)),
            );
            if unsaved.contains(&lexical_key(&row.path)) {
                ui.colored_label(ui.visuals().warn_fg_color, t!("merge.unsaved"));
            }
        }
        State::Locked(text) => {
            let text = text.clone();
            let field = ui.add(
                egui::TextEdit::singleline(&mut row.password)
                    .password(true)
                    .hint_text(t!("merge.password"))
                    .desired_width(uizoom::px(ui.ctx(), 160.0)),
            );
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button(t!("merge.unlock")).clicked() || enter {
                request = Some(Request::Unlock(at));
            }
            ui.colored_label(ui.visuals().error_fg_color, text);
        }
        State::Failed(text) => {
            ui.colored_label(ui.visuals().error_fg_color, text);
        }
    });
    request
}
