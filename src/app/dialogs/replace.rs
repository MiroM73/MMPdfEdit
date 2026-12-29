//! The Replace Pages window (Organize → Replace Pages…, #103): pages of another PDF file take the
//! places of pages of the active document (`PageOp::Replace`, one undo step, the order and the page
//! labels stay). The file is read on a thread of its own, as for Insert Pages; keeping the comments
//! of the old pages goes on in `page_copy.rs`.

use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use super::insert::{Failure, message, read_pages};
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::page_copy::CopyJob;
use crate::app::*;
use crate::pdf::edit::{EditError, ImportSet, PageId, PageOp};
use crate::print::{RangeError, parse_range};

/// The pages (0-based) a range like `1-3, 5` names, in the order shown and once each.
fn targets(text: &str, count: usize) -> Result<Vec<usize>, RangeError> {
    let mut pages = parse_range(text, count)?;
    pages.sort_unstable();
    pages.dedup();
    Ok(pages)
}

/// The range that names `pages` (0-based, sorted, once each): `1-3, 5`.
fn range_of(pages: &[usize]) -> String {
    let mut parts = Vec::new();
    let mut at = 0;
    while at < pages.len() {
        let mut end = at;
        while end + 1 < pages.len() && pages[end + 1] == pages[end] + 1 {
            end += 1;
        }
        parts.push(if end == at {
            format!("{}", pages[at] + 1)
        } else {
            format!("{}-{}", pages[at] + 1, pages[end] + 1)
        });
        at = end + 1;
    }
    parts.join(", ")
}

/// The other file is being read.
struct Reading {
    doc: DocId,
    /// The pages to replace, by slot: the user may reorder meanwhile.
    slots: Vec<PageId>,
    keep_comments: bool,
    rx: Receiver<Result<ImportSet, Failure>>,
}

#[derive(Default)]
pub(in crate::app) struct ReplaceDialog {
    pub(in crate::app) path: Option<PathBuf>,
    /// The pages of the document to replace; filled when the window opens.
    pub(in crate::app) target_text: String,
    /// The pages of the other file; empty: its first ones, as many as are replaced.
    source_text: String,
    error: Option<String>,
    reading: Option<Reading>,
    /// As in Insert Pages (#73): shown after a refusal, never saved or logged.
    password: String,
    ask_password: bool,
    password_epoch: u32,
}

impl ReplaceDialog {
    fn forget_password(&mut self) {
        self.clear_password();
        self.ask_password = false;
    }

    fn clear_password(&mut self) {
        self.password.clear();
        self.password_epoch = self.password_epoch.wrapping_add(1);
    }
}

impl ReplaceDialog {
    /// The other file is read until the sender is dropped.
    #[cfg(test)]
    pub(in crate::app) fn pretend_reading(&mut self, doc: DocId) -> Box<dyn std::any::Any> {
        let (tx, rx) = channel();
        self.reading = Some(Reading {
            doc,
            slots: vec![1],
            keep_comments: false,
            rx,
        });
        Box::new(tx)
    }
}

enum Request {
    Browse,
    Replace,
    Close,
}

impl App {
    /// Organize → Replace Pages…: the picked pages (else the page in view) are filled in.
    pub(in crate::app) fn open_replace_dialog(&mut self) {
        if self.replace_dlg.reading.is_some() {
            // The fields are those of the pages on their way.
            self.replace_win.open();
            return;
        }
        let mut pages = self.page_targets();
        pages.sort_unstable();
        self.replace_dlg.target_text = range_of(&pages);
        self.replace_dlg.error = None;
        self.replace_win.open_for(self.here(), false);
    }

    pub(in crate::app) fn replace_window(&mut self, ctx: &egui::Context) {
        self.poll_replace(ctx);
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("replace.title"),
            default_size: [500.0, 300.0],
            min_size: [420.0, 260.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.replace_win, ToolWindow::new("replace"));
        let mut state = std::mem::take(&mut self.cfg.replace_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.replace_dlg);
        let mut keep = self.cfg.replace_keep_comments;
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = replace_ui(ui, &mut dlg, &mut keep);
        });
        self.replace_win = window;
        if state != before || keep != self.cfg.replace_keep_comments {
            self.cfg_dirty = true;
        }
        self.cfg.replace_window = state;
        self.cfg.replace_keep_comments = keep;
        match request {
            Some(Request::Browse) => {
                let mut dialog = rfd::FileDialog::new()
                    .set_title(t!("insert.pick"))
                    .add_filter(t!("filter.pdf"), &["pdf"]);
                if let Some(dir) = dlg.path.as_deref().and_then(Path::parent) {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(path) = crate::modal::pick_file(dialog) {
                    dlg.path = Some(path);
                    dlg.error = None;
                    dlg.forget_password();
                }
            }
            Some(Request::Replace) => self.start_replace(ctx, &mut dlg),
            Some(Request::Close) => {
                dlg.forget_password();
                self.replace_win.close();
            }
            None => {}
        }
        self.replace_dlg = dlg;
    }

    fn start_replace(&mut self, ctx: &egui::Context, dlg: &mut ReplaceDialog) {
        if let Some(error) = self.other_document(&self.replace_win) {
            dlg.error = Some(error);
            return;
        }
        if !self.pages_may_change() {
            return;
        }
        let (Some(path), Some(doc)) = (dlg.path.clone(), self.doc()) else {
            return;
        };
        let pages = match targets(&dlg.target_text, doc.pages.len()) {
            Ok(pages) => pages,
            Err(e) => {
                dlg.error = Some(message(&Failure::Range(e)));
                return;
            }
        };
        let slots = pages.iter().map(|&p| doc.edit.slot_of(p)).collect();
        let id = doc.id;
        let range = if dlg.source_text.trim().is_empty() {
            format!("1-{}", pages.len())
        } else {
            dlg.source_text.clone()
        };
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let password = dlg.ask_password.then(|| dlg.password.clone());
        let spawned = std::thread::Builder::new()
            .name("pdf-import".into())
            .spawn(move || {
                let _ = tx.send(read_pages(&path, &range, password.as_deref()));
                repaint.request_repaint();
            });
        match spawned {
            Ok(_) => {
                dlg.error = None;
                dlg.reading = Some(Reading {
                    doc: id,
                    slots,
                    keep_comments: self.cfg.replace_keep_comments,
                    rx,
                });
            }
            Err(e) => dlg.error = Some(t!("insert.err.read", error = e)),
        }
    }

    fn poll_replace(&mut self, ctx: &egui::Context) {
        let Some(reading) = self.replace_dlg.reading.as_ref() else {
            return;
        };
        let result = match reading.rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(Failure::Io("internal error".into())),
        };
        let Some(reading) = self.replace_dlg.reading.take() else {
            return;
        };
        let set = match result {
            Ok(set) => set,
            Err(failure) => {
                let dlg = &mut self.replace_dlg;
                if matches!(
                    failure,
                    Failure::Edit(
                        EditError::Encrypted | EditError::WrongPassword | EditError::PagesForbidden
                    )
                ) {
                    dlg.ask_password = true;
                    dlg.clear_password();
                }
                dlg.error = Some(message(&failure));
                return;
            }
        };
        // One page takes the place of one page.
        if set.len() != reading.slots.len() {
            self.replace_dlg.error = Some(t!(
                "replace.err.count",
                target = reading.slots.len(),
                source = set.len()
            ));
            return;
        }
        self.replace_dlg.forget_password();
        if self.doc().is_none_or(|d| d.id != reading.doc) {
            self.replace_dlg.error = Some(t!("insert.err.moved"));
            return;
        }
        if !self.pages_may_change() {
            return;
        }
        self.replace_win.close();
        if reading.keep_comments {
            self.start_page_copy(CopyJob::Replace {
                slots: reading.slots,
                set,
            });
            return;
        }
        let count = set.len();
        let op = PageOp::Replace {
            targets: reading.slots.into_iter().zip(0..).collect(),
            set: Arc::new(set),
        };
        if self.request_pages(op) {
            self.info(t!("replace.done", count = count));
        }
    }
}

fn replace_ui(ui: &mut egui::Ui, dlg: &mut ReplaceDialog, keep: &mut bool) -> Option<Request> {
    let mut request = None;
    let busy = dlg.reading.is_some();
    egui::Grid::new("replace_grid")
        .num_columns(2)
        .spacing([14.0, 10.0])
        .show(ui, |ui| {
            ui.label(t!("replace.targets"));
            ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut dlg.target_text)
                    .hint_text(t!("replace.targets.hint"))
                    .desired_width(uizoom::px(ui.ctx(), 200.0)),
            );
            ui.end_row();

            ui.label(t!("insert.file"));
            ui.horizontal(|ui| {
                let name = dlg.path.as_ref().and_then(|p| p.file_name()).map_or_else(
                    || t!("insert.no_file"),
                    |n| n.to_string_lossy().into_owned(),
                );
                ui.add(egui::Label::new(name).truncate());
                if ui
                    .add_enabled(!busy, egui::Button::new(t!("insert.browse")))
                    .clicked()
                {
                    request = Some(Request::Browse);
                }
            });
            ui.end_row();

            ui.label(t!("replace.source"));
            ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut dlg.source_text)
                    .hint_text(t!("replace.source.hint"))
                    .desired_width(uizoom::px(ui.ctx(), 200.0)),
            );
            ui.end_row();

            if dlg.ask_password {
                ui.label(t!("insert.password"));
                let field = ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut dlg.password)
                        .id_salt(("replace_password", dlg.password_epoch))
                        .password(true)
                        .desired_width(uizoom::px(ui.ctx(), 200.0)),
                );
                if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    request = Some(Request::Replace);
                }
                ui.end_row();
            }
        });
    ui.add_space(6.0);
    ui.add_enabled(
        !busy,
        egui::Checkbox::new(keep, t!("replace.keep_comments")),
    );
    ui.add_space(8.0);
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    if busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(t!("insert.reading"));
        });
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            let replace = egui::Button::new(t!("replace.replace"));
            let ready = dlg.path.is_some() && !dlg.target_text.trim().is_empty() && !busy;
            if ui.add_enabled(ready, replace).clicked() {
                request = Some(Request::Replace);
            }
            if ui.button(t!("insert.close")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_to_replace_are_sorted_and_named_once() {
        assert_eq!(targets("5, 2-3, 2", 6), Ok(vec![1, 2, 4]));
        assert!(targets("7", 6).is_err());
        assert!(targets("", 6).is_err());
    }

    #[test]
    fn a_pick_is_written_as_a_range() {
        assert_eq!(range_of(&[0]), "1");
        assert_eq!(range_of(&[0, 1, 2, 4, 6, 7]), "1-3, 5, 7-8");
        assert_eq!(targets(&range_of(&[1, 3, 4]), 5), Ok(vec![1, 3, 4]));
    }
}
