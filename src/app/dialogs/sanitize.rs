//! The window of Protect → Sanitize Document… (#111). It reads the document as it is now (a
//! thread of its own asks the PDF worker for the bytes, like Apply Redactions does), lists what the
//! file holds of every item, and writes the chosen ones away into a new file through the path of a
//! cleaned copy (`pdf/edit/sanitize.rs`): the open document is not changed.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::comment_files::CopyOutput;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::editing::Phase as Session;
use crate::pdf::edit::{self, Found, Item, Items, Security};
use crate::pdf::protocol::CancelToken;

/// The thread that reads the document; dropping it stops the wait for the worker.
struct Reading {
    result: Receiver<Result<Found, String>>,
    cancel: CancelToken,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
enum Phase {
    /// The changes of the document are still on their way to the worker.
    #[default]
    Waiting,
    Reading(Reading),
    Ready(Found),
    Failed(String),
}

#[derive(Default)]
pub(in crate::app) struct SanitizeDialog {
    doc: Option<DocId>,
    /// `DocEdit::revision` the list was made for.
    revision: u64,
    phase: Phase,
    items: Items,
    /// The list was shown once: what the owner checked is kept when it is made again.
    chosen: bool,
}

enum Request {
    Save,
    Close,
}

/// The label and the hint of an item.
fn names(item: Item) -> (&'static str, &'static str) {
    match item {
        Item::Metadata => ("sanitize.item.metadata", "sanitize.hint.metadata"),
        Item::Attachments => ("sanitize.item.attachments", "sanitize.hint.attachments"),
        Item::Comments => ("sanitize.item.comments", "sanitize.hint.comments"),
        Item::Forms => ("sanitize.item.forms", "sanitize.hint.forms"),
        Item::Scripts => ("sanitize.item.scripts", "sanitize.hint.scripts"),
        Item::Links => ("sanitize.item.links", "sanitize.hint.links"),
        Item::Thumbnails => ("sanitize.item.thumbnails", "sanitize.hint.thumbnails"),
        Item::Bookmarks => ("sanitize.item.bookmarks", "sanitize.hint.bookmarks"),
    }
}

impl App {
    /// Protect → Sanitize Document…
    pub(in crate::app) fn open_sanitize_dialog(&mut self) {
        self.finish_typing();
        self.sanitize_dlg = SanitizeDialog {
            doc: self.doc().map(|d| d.id),
            ..SanitizeDialog::default()
        };
        self.sanitize_win.open();
    }

    pub(in crate::app) fn sanitize_window(&mut self, ctx: &egui::Context) {
        if !self.sanitize_win.is_open() {
            if self.sanitize_dlg.doc.is_some() {
                self.sanitize_dlg = SanitizeDialog::default();
            }
            return;
        }
        // The list is about the document that is shown.
        if self.doc().map(|d| d.id) != self.sanitize_dlg.doc {
            self.sanitize_dlg = SanitizeDialog::default();
            self.sanitize_win.close();
            return;
        }
        self.sanitize_step(ctx);

        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("sanitize.title"),
            default_size: [560.0, 560.0],
            min_size: [420.0, 380.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.sanitize_win, ToolWindow::new("sanitize"));
        let mut state = std::mem::take(&mut self.cfg.sanitize_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.sanitize_dlg);
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = sanitize_ui(ui, &mut dlg);
        });
        self.sanitize_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.sanitize_window = state;
        let items = dlg.items;
        self.sanitize_dlg = dlg;
        match request {
            Some(Request::Save) => {
                // The file dialog is modal; the copy starts when a file is chosen.
                let started = self.start_copy_with(
                    None,
                    Security::Keep,
                    Vec::new(),
                    "dialog.sanitize",
                    "dialog.sanitize_name",
                    CopyOutput::Sanitized(items),
                );
                if started {
                    self.sanitize_win.close();
                }
            }
            Some(Request::Close) => self.sanitize_win.close(),
            None => {}
        }
    }

    /// Goes on with what the window is doing: waits for the changes, reads, takes the answer.
    fn sanitize_step(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc() else {
            return;
        };
        let edit = &doc.edit;
        let settled = edit.settled() && !edit.has_queued() && edit.phase != Session::Preparing;
        let (id, revision) = (doc.id, edit.revision);
        let engine = self.pdf.engine();
        let dlg = &mut self.sanitize_dlg;
        // The document was changed: what was found out is about another one.
        let old = revision != dlg.revision || !settled;
        if old && matches!(dlg.phase, Phase::Ready(_) | Phase::Reading(_)) {
            dlg.phase = Phase::Waiting;
        }
        if settled && matches!(dlg.phase, Phase::Waiting) {
            dlg.revision = revision;
            dlg.phase = match start_survey(engine, ctx, id) {
                Ok(reading) => Phase::Reading(reading),
                Err(e) => Phase::Failed(t!("sanitize.err", error = e)),
            };
        }
        let dlg = &mut self.sanitize_dlg;
        if let Phase::Reading(reading) = &dlg.phase {
            match reading.result.try_recv() {
                Ok(Ok(found)) => {
                    if !dlg.chosen {
                        dlg.items = found.suggested();
                        dlg.chosen = true;
                    }
                    dlg.phase = Phase::Ready(found);
                }
                Ok(Err(e)) => dlg.phase = Phase::Failed(t!("sanitize.err", error = e)),
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => {
                    dlg.phase = Phase::Failed(t!("sanitize.err", error = "internal error"));
                }
            }
        }
    }
}

/// Reads the document on a thread of its own: asks the worker for the bytes and surveys them.
fn start_survey(
    engine: crate::pdf::inmemory::Engine,
    ctx: &egui::Context,
    id: DocId,
) -> std::io::Result<Reading> {
    let cancel = CancelToken::default();
    let (token, repaint) = (cancel.clone(), ctx.clone());
    let (tx, result) = channel();
    std::thread::Builder::new()
        .name("sanitize-survey".into())
        .spawn(move || {
            let made = || -> Result<Found, String> {
                let snapshot = engine.snapshot(id, &token).map_err(|e| e.to_string())?;
                let bytes = snapshot.bytes().map_err(|e| e.to_string())?;
                let password = snapshot.password.as_ref().map(|s| s.0.as_str());
                edit::survey(&bytes, password).map_err(|e| e.to_string())
            };
            let _ = tx.send(made());
            repaint.request_repaint();
        })?;
    Ok(Reading { result, cancel })
}

fn sanitize_ui(ui: &mut egui::Ui, dlg: &mut SanitizeDialog) -> Option<Request> {
    let mut request = None;
    ui.label(t!("sanitize.intro"));
    ui.add_space(8.0);
    match &dlg.phase {
        Phase::Waiting | Phase::Reading(_) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t!("sanitize.reading"));
            });
        }
        Phase::Failed(error) => {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        Phase::Ready(found) => {
            egui::Grid::new("sanitize_grid")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    for item in Item::ALL {
                        let (label, hint) = names(item);
                        let count = found.count(item);
                        let mut on = dlg.items.contains(item);
                        let changed = ui
                            .add_enabled(count > 0, egui::Checkbox::new(&mut on, t!(label)))
                            .on_hover_text(t!(hint))
                            .changed();
                        if changed {
                            dlg.items.set(item, on);
                        }
                        ui.label(if count > 0 {
                            t!("sanitize.found", count = count)
                        } else {
                            t!("sanitize.none")
                        });
                        ui.end_row();
                    }
                });
            ui.add_space(8.0);
            ui.label(if found.previous_revisions > 0 {
                t!("sanitize.revisions", count = found.previous_revisions)
            } else {
                t!("sanitize.revisions.none")
            });
        }
    }
    ui.add_space(4.0);
    ui.label(egui::RichText::new(t!("sanitize.limits")).weak());
    ui.add_space(8.0);
    let ready = matches!(dlg.phase, Phase::Ready(_)) && !dlg.items.is_empty();
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(ready, egui::Button::new(t!("sanitize.save")))
                .clicked()
            {
                request = Some(Request::Save);
            }
            if ui.button(t!("sanitize.close")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}
