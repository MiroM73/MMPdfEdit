//! The way of the changes of a document to the PDF worker and back (#12): reading the file on the
//! first use, sending the outbox, the answers, and undo / redo. Saving is in `saving.rs`.

use crate::app::typewriter::Fonts;
use crate::app::*;
use crate::editing::{Out, Phase, Style};
use crate::fonts::{self, FontEntry, Loaded};
use crate::pdf::appearance::Font;
use crate::pdf::edit::{EditError, EditInfo, EditOp, Edited};

/// What the status bar says about an edit that was refused.
fn message(error: &EditError) -> String {
    match error {
        EditError::Forbidden => t!("edit.error.forbidden"),
        EditError::Changed => t!("edit.error.changed"),
        EditError::Damaged | EditError::Unreadable(_) => t!("edit.error.damaged"),
        EditError::Encrypted => t!("edit.error.encrypted"),
        EditError::Mismatch => t!("edit.error.mismatch"),
        EditError::Printing => t!("edit.error.printing"),
        other => t!("edit.error.other", error = other),
    }
}

impl App {
    /// The document of the active tab is being printed: it must not change.
    pub(in crate::app) fn printing_active(&self) -> bool {
        let job = self.print_job.as_ref();
        self.doc()
            .is_some_and(|d| job.is_some_and(|j| j.doc() == d.id))
    }

    /// Starts reading the file for a click that waits, and does the click once it is read.
    /// `true`: the file has just been asked for, there is nothing else to do this frame.
    pub(in crate::app) fn run_queued(&mut self, style: Option<&Style>, blocked: bool) -> bool {
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return false;
        };

        // The first click on a document reads its file; the click is done afterwards.
        if doc.edit.phase == Phase::Off && doc.edit.has_queued() {
            // A file that could not be prepared is not read again on every click.
            if let Some(error) = &doc.edit.failure {
                let text = message(error);
                doc.edit.take_queued();
                self.info(text);
                return true;
            }
            doc.edit.phase = Phase::Preparing;
            let budget = self.cfg.undo_budget_mb as usize * 1024 * 1024;
            doc.edit.set_history_budget(budget);
            self.pdf.prepare_edit(doc.id);
            self.info(t!("edit.preparing"));
            return true;
        }
        if doc.edit.phase == Phase::Ready
            && let Some(style) = style
            && let Some((page, x, y)) = doc.edit.take_queued()
            && let Some(&size) = doc.pages.get(page)
            && !blocked
        {
            doc.edit.press(page, x, y, 0.0);
            doc.edit.click(page, x, y, style, size);
        }
        false
    }

    /// Sends the changes the pointer and the keys asked for. The changes of a document wait,
    /// all of them to keep their order, until the fonts they need are read.
    pub(in crate::app) fn send_edits(&mut self, ctx: &egui::Context) {
        // The list of the fonts is needed to name them.
        let scanning = matches!(self.typing.fonts, Fonts::Scanning(_));
        let fallback =
            fonts::choose(self.typing.list(), &self.cfg.type_font).map(|f| f.name.clone());
        let replace = |list: &[FontEntry], name: &str| match fonts::find(list, name) {
            Some(font) if font.name == name => None,
            Some(font) => Some(font.name.clone()),
            None => fallback.clone(),
        };
        let mut requests = Vec::new();
        for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
            if !doc.edit.has_outbox() {
                continue;
            }
            let wanted = doc
                .edit
                .outbox_fonts(|name| replace(self.typing.list(), name));
            let mut waits = scanning && !wanted.is_empty();
            for name in &wanted {
                // Every one is asked for, so they are read side by side.
                waits |= matches!(self.typing.font(ctx, name), Loaded::Pending);
            }
            if waits {
                continue;
            }
            let list = self.typing.list();
            for out in doc.edit.take_outbox(|name| replace(list, name)) {
                requests.push((doc.id, out));
            }
        }
        if !requests.is_empty() {
            ctx.request_repaint();
        }
        for (doc, out) in requests {
            let op = match out {
                Out::Apply { changes } => {
                    let mut fonts: Vec<Font> = Vec::new();
                    let notes = changes.iter().filter_map(|c| c.after.as_ref()?.as_text());
                    for note in notes {
                        if let Loaded::Ready(font) = self.typing.font(ctx, &note.font)
                            && !fonts.iter().any(|f| f.name() == font.name())
                        {
                            fonts.push(font);
                        }
                    }
                    EditOp::Apply { changes, fonts }
                }
                Out::Hide(key) => EditOp::Hide(key),
            };
            self.pdf.edit(doc, op);
        }
        // Only now: a saved file has to contain everything sent above.
        self.ask_snapshots();
    }

    /// Finishes the box being typed in the active document and sends it.
    pub(in crate::app) fn finish_typing(&mut self) {
        if let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) {
            doc.edit.finish_typing();
        }
    }

    pub(in crate::app) fn history_step(&mut self, redo: bool) {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return;
        }
        if let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) {
            if redo {
                doc.edit.redo();
            } else {
                doc.edit.undo();
            }
        }
    }

    fn doc_by_id(&mut self, id: DocId) -> Option<&mut document::DocView> {
        self.tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == id)
    }

    pub(in crate::app) fn edit_ready(&mut self, id: DocId, result: Result<EditInfo, EditError>) {
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        match result {
            Ok(info) => {
                let certified = info.certified;
                doc.edit.ready(info);
                let preparing = t!("edit.preparing");
                self.status_info.take_if(|(text, _)| *text == preparing);
                if certified {
                    self.info(t!("edit.certified"));
                }
            }
            Err(error) => {
                doc.edit.phase = Phase::Off;
                doc.edit.take_queued();
                let text = message(&error);
                doc.edit.failure = Some(error);
                self.info(text);
            }
        }
    }

    pub(in crate::app) fn edit_answered(
        &mut self,
        ctx: &egui::Context,
        id: DocId,
        result: Result<Edited, EditError>,
    ) {
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        let lost = doc.edit.answered(&result);
        if result.is_err() {
            self.change_refused(id);
        }
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        match result {
            Ok(edited) => {
                for page in edited.pages {
                    doc.page_changed(page);
                }
            }
            Err(error) => match lost.filter(|text| !text.is_empty()) {
                Some(text) => {
                    ctx.copy_text(text);
                    let reason = message(&error);
                    self.info(t!("edit.error.copied", error = reason));
                }
                None => self.info(message(&error)),
            },
        }
        ctx.request_repaint();
    }
}
