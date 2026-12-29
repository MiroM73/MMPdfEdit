//! The way of the changes of a document to the PDF worker and back (#12): reading the file on the
//! first use, sending the outbox, the answers, and undo / redo. Saving is in `saving/`.

use crate::app::bookmarks::Sent;
use crate::app::typewriter::Fonts;
use crate::app::*;
use crate::editing::{Dropped, Out, Phase, Style, cover_missing_letters};
use crate::fonts::{self, FontEntry, Loaded};
use crate::panes::CommentList;
use crate::pdf::appearance::Font;
use crate::pdf::edit::{EditError, EditInfo, EditOp, Edited, FormLock, Listing};

/// What the status bar says about an edit that was refused.
pub(in crate::app) fn message(error: &EditError) -> String {
    match error {
        EditError::Forbidden => t!("edit.error.forbidden"),
        EditError::Changed => t!("edit.error.changed"),
        EditError::Damaged | EditError::Unreadable(_) => t!("edit.error.damaged"),
        EditError::Encrypted | EditError::WrongPassword => t!("edit.error.encrypted"),
        EditError::Undecrypted => t!("edit.error.undecrypted"),
        EditError::Mismatch => t!("edit.error.mismatch"),
        EditError::Printing => t!("edit.error.printing"),
        EditError::SignedVersion => t!("signed.read_only"),
        EditError::PagesForbidden => t!("edit.error.pages_forbidden"),
        EditError::Unchanged => t!("edit.error.unchanged"),
        EditError::FormLocked(FormLock::Signed) => t!("edit.error.form_signed"),
        EditError::FormLocked(FormLock::Xfa) => t!("edit.error.form_xfa"),
        EditError::FormLocked(FormLock::Damaged) => t!("edit.error.form_damaged"),
        EditError::FormLocked(FormLock::Field(why)) => crate::app::lock_text::blocked_text(why),
        EditError::FieldName(name) => t!("edit.error.field_name", name = name),
        EditError::AddedReadable => t!("edit.error.added_readable"),
        EditError::AttachmentReadable => t!("edit.error.attachment_readable"),
        EditError::TextReadable => t!("edit.error.text_readable"),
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

    /// What waited for the session could not all be done.
    fn tell_dropped(&mut self, id: DocId, dropped: Dropped) {
        if dropped.any {
            self.info(t!("comments.changed"));
        }
        self.queued_lost(id, dropped.changes);
    }

    /// Changes that waited for the session were dropped (`lost`): nothing is saved or closed as if
    /// they were made.
    fn queued_lost(&mut self, id: DocId, lost: bool) {
        if lost {
            self.change_refused(id);
        }
    }

    /// Starts reading the file for a click or an action of the Comments pane that waits, and does
    /// them once it is read. `style` is there while the typewriter is the tool: a click of another
    /// tool is dropped. `true`: the file has just been asked for, there is nothing else to do this
    /// frame.
    pub(in crate::app) fn run_queued(&mut self, style: Option<&Style>, blocked: bool) -> bool {
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return false;
        };

        let id = doc.id;
        if self.begin_queued(id, blocked) {
            return true;
        }
        if let Some(doc) = self.win.doc_mut(&mut self.tabs)
            && doc.edit.phase == Phase::Ready
            && let Some((page, x, y)) = doc.edit.take_click()
            && let Some(style) = style
            && let Some(&size) = doc.pages.get(page)
        {
            doc.edit.press(page, x, y, 0.0);
            doc.edit.click(page, x, y, style, size);
        }
        false
    }

    /// The changes that wait in any document, also in one that is not shown: asked for each frame.
    pub(in crate::app) fn waiting_frame(&mut self) {
        let docs = self.tabs.iter().filter_map(|t| t.doc.as_ref());
        let waits = docs.filter(|d| d.edit.change_waits()).map(|d| d.id);
        for id in waits.collect::<Vec<_>>() {
            let printing = self.print_job.as_ref().is_some_and(|j| j.doc() == id);
            self.begin_queued(id, printing);
        }
    }

    /// Reads the file for what waits in a document, or does it when it is read. `true`: the session
    /// is not there.
    fn begin_queued(&mut self, id: DocId, blocked: bool) -> bool {
        let Some(doc) = self.doc_by_id(id) else {
            return false;
        };
        // The first click on a document reads its file; the click is done afterwards.
        if doc.edit.phase == Phase::Off && doc.edit.has_queued() {
            // A file that could not be prepared is not read again on every click.
            if let Some(error) = &doc.edit.failure {
                let text = message(error);
                let lost = doc.edit.drop_queued();
                self.info(text);
                self.queued_lost(id, lost);
                return true;
            }
            self.prepare_session(id);
            self.info(t!("edit.preparing"));
            return true;
        }
        if doc.edit.phase != Phase::Ready || !doc.edit.has_queued() {
            return false;
        }
        if blocked {
            let lost = doc.edit.drop_queued();
            self.info(t!("edit.error.printing"));
            self.queued_lost(id, lost);
            return false;
        }
        self.do_queued(id);
        false
    }

    /// Does what waited for the session or for the last answer, as far as it can be done now.
    fn do_queued(&mut self, id: DocId) {
        loop {
            let Some(doc) = self.doc_by_id(id) else {
                return;
            };
            let dropped = doc.edit.run_queued_ops();
            let outline = doc.edit.take_outline();
            self.tell_dropped(id, dropped);
            let Some(wait) = outline else {
                return;
            };
            // Before the new bookmark is remembered as the one to select in the next outline.
            self.read_changed_outline(id);
            match self.send_bookmark(id, wait) {
                Sent::Yes => {
                    if let Some(doc) = self.doc_by_id(id) {
                        doc.edit.waited_outline_sent();
                    }
                    return;
                }
                Sent::Nothing => {}
                Sent::Refused => self.queued_lost(id, true),
            }
        }
    }

    /// Starts reading the file of a document for editing, unless it is read or being read, or
    /// could not be read before.
    pub(in crate::app) fn prepare_session(&mut self, id: DocId) {
        let budget = self.cfg.undo_budget_mb as usize * 1024 * 1024;
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        if doc.edit.phase != Phase::Off || doc.edit.failure.is_some() {
            return;
        }
        doc.edit.phase = Phase::Preparing;
        doc.edit.set_history_budget(budget);
        self.pdf.prepare_edit(id);
    }

    /// The Eraser needs the edit session at its first press, and the Stamp tool to pick a stamp of
    /// the file instead of putting another one on it (#132): while one of them is the tool, the
    /// session of the active document is prepared at once (#134). A no-op once started or failed.
    /// The measuring tools need it for their scale (#125); they also learn the unit here, and a
    /// perimeter or area being placed is dropped when the tool or the document is another.
    pub(in crate::app) fn prepare_for_tool(&mut self) {
        let unit = self.cfg.measure_unit;
        let (window, active) = (self.win.id, self.win.active);
        let tool = self.cfg.tool.clone();
        for tab in self.tabs.iter_mut().filter(|t| t.window == window) {
            if let Some(doc) = tab.doc.as_mut() {
                doc.edit.set_measure_unit(unit);
                let here = Some(tab.key) == active;
                let wanted = doc.edit.placing_kind().is_some_and(|k| k.id() == tool);
                if !here || !wanted {
                    doc.edit.cancel_placing();
                }
                if !here || tool != "calibrate" {
                    doc.edit.drop_calibration_drawing();
                }
            }
        }
        if let Some(doc) = self.doc_mut()
            && doc.edit.take_measure_denied()
            && let Some(error) = doc.edit.failure.clone()
        {
            let text = message(&error);
            self.info(text);
        }
        if !matches!(
            tool.as_str(),
            "eraser" | "stamp" | "redact" | "distance" | "perimeter" | "area" | "calibrate"
        ) && !crate::tools::form_design::is_form_tool(&tool)
        {
            return;
        }
        let Some(doc) = self.doc() else {
            return;
        };
        if doc.edit.phase == Phase::Off && doc.edit.failure.is_none() {
            let id = doc.id;
            self.prepare_session(id);
        }
    }

    /// Sends the changes the pointer and the keys asked for. The changes of a document wait,
    /// all of them to keep their order, until the fonts they need are read.
    pub(in crate::app) fn send_edits(&mut self, ctx: &egui::Context) {
        // The list of the fonts is needed to name them. It may not have been asked for yet: a
        // box can be pasted or imported before any text tool was chosen.
        let unread = matches!(self.typing.fonts, Fonts::Unknown | Fonts::Scanning(_));
        let mut read = false;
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
            let mut wanted = doc
                .edit
                .outbox_fonts(|name| replace(self.typing.list(), name));
            // A field whose own font lacks a letter is drawn with the usual one (#211).
            if !wanted.is_empty() {
                wanted.extend(fallback.clone());
            }
            let mut waits = unread && !wanted.is_empty();
            read |= waits;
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
        if read {
            self.read_fonts(ctx, true);
        }
        if !requests.is_empty() {
            ctx.request_repaint();
        }
        for (doc, out) in requests {
            let op = match out {
                Out::Apply { mut changes } => {
                    if let Some(usual) = &fallback {
                        cover_missing_letters(&mut changes, usual, |name| {
                            match self.typing.font(ctx, name) {
                                Loaded::Ready(font) => Some(font),
                                _ => None,
                            }
                        });
                    }
                    let mut fonts: Vec<Font> = Vec::new();
                    let names = changes.iter().filter_map(|c| c.after.as_ref()?.font());
                    for name in names.filter(|n| !n.is_empty()) {
                        if let Loaded::Ready(font) = self.typing.font(ctx, name)
                            && !fonts.iter().any(|f| f.name() == font.name())
                        {
                            fonts.push(font);
                        }
                    }
                    let author = self.cfg.comment_author.trim().to_owned();
                    EditOp::Apply {
                        changes,
                        fonts,
                        author,
                    }
                }
                Out::Hide(key) => EditOp::Hide(key),
                Out::Pages(op) => EditOp::Pages(op),
                Out::Info(fields) => EditOp::Info(fields),
                Out::Outline(tree) => EditOp::Outline(tree),
                Out::Import(items) => {
                    let fallback = fonts::choose(self.typing.list(), &self.cfg.type_font)
                        .map(|f| f.name.clone())
                        .unwrap_or_default();
                    let mut fonts: Vec<Font> = Vec::new();
                    let names = items.iter().filter_map(crate::pdf::xfdf::font_of);
                    for name in names.chain([fallback.clone()]) {
                        if let Loaded::Ready(font) = self.typing.font(ctx, &name)
                            && !fonts.iter().any(|f| f.name() == font.name())
                        {
                            fonts.push(font);
                        }
                    }
                    EditOp::Import {
                        items,
                        fonts,
                        fallback,
                        author: self.cfg.comment_author.trim().to_owned(),
                    }
                }
            };
            self.pdf.edit(doc, op);
        }
        // Only now: a saved file has to contain everything sent above.
        self.ask_snapshots();
    }

    /// Finishes the box being typed and the comment being written in the active document.
    pub(in crate::app) fn finish_typing(&mut self) {
        if let Some(doc) = self.win.doc_mut(&mut self.tabs) {
            doc.edit.finish_all();
        }
    }

    pub(in crate::app) fn history_step(&mut self, redo: bool) {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return;
        }
        if let Some(doc) = self.win.doc_mut(&mut self.tabs) {
            if redo {
                doc.edit.redo();
            } else {
                doc.edit.undo();
            }
        }
    }

    pub(in crate::app) fn doc_by_id(&mut self, id: DocId) -> Option<&mut document::DocView> {
        self.tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == id)
    }

    pub(in crate::app) fn edit_ready(&mut self, id: DocId, result: Result<EditInfo, EditError>) {
        let printing = self.print_job.as_ref().is_some_and(|j| j.doc() == id);
        // A recovered document is saved over its original: the file that was read is a copy.
        let original = self
            .tab_of(id)
            .and_then(|i| self.tabs[i].restored.as_ref().map(|r| r.stamp));
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        match result {
            Ok(info) => {
                let certified = info.certified;
                doc.edit.ready(info);
                if let Some(stamp) = original {
                    doc.edit.stamp = stamp;
                }
                // The pane shows the session's list from now on.
                doc.pane.comments = CommentList::Unknown;
                // Marks and actions of the pane that waited, also in a tab that is not the active
                // one (a typewriter click waits for its tool, see `run_queued`).
                let blocked = printing && doc.edit.has_queued();
                let lost = blocked && doc.edit.drop_queued();
                let preparing = t!("edit.preparing");
                self.status_info.take_if(|(text, _)| *text == preparing);
                if certified {
                    self.info(t!("edit.certified"));
                }
                if blocked {
                    self.info(t!("edit.error.printing"));
                    self.queued_lost(id, lost);
                } else {
                    self.do_queued(id);
                }
            }
            Err(error) => {
                doc.edit.phase = Phase::Off;
                let lost = doc.edit.drop_queued();
                let text = message(&error);
                doc.edit.fail(error);
                self.info(text);
                self.queued_lost(id, lost);
            }
        }
    }

    /// Asks for the comments of the active document while the Comments pane shows them and the
    /// document has no edit session (one document at a time).
    pub(in crate::app) fn want_comments(&mut self) {
        if self.listing.is_some() {
            return;
        }
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return;
        };
        if doc.edit.phase == Phase::Off && doc.pane.comments == CommentList::Unknown {
            doc.pane.comments = CommentList::Loading;
            self.listing = Some(doc.id);
            self.pdf.list_annotations(doc.id);
        }
    }

    /// A document with form fields needs the list of them before it has a session, so the first
    /// click on a field is known (#15). The file is read the way the Comments pane reads it.
    pub(in crate::app) fn want_form_fields(&mut self) {
        if self.doc().is_some_and(|d| d.has_form) {
            self.want_comments();
        }
    }

    pub(in crate::app) fn comments_listed(
        &mut self,
        id: DocId,
        result: Result<Listing, EditError>,
    ) {
        if self.listing == Some(id) {
            self.listing = None;
        }
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        // A form with scripts: said once per document, whatever list is used (#76).
        let scripts = matches!(&result, Ok(l) if l.scripts) && !doc.scripts;
        doc.scripts |= scripts;
        // The session's list is newer.
        if doc.edit.phase == Phase::Ready {
            doc.pane.comments = CommentList::Unknown;
        } else {
            doc.pane.comments = match result {
                Ok(mut listing) => {
                    if doc.edit.read_only() {
                        // Offered, every change would be refused (#173).
                        let annots = listing.annots.iter_mut();
                        annots.for_each(|a| a.access = crate::pdf::annot::Access::View);
                    }
                    CommentList::Loaded(listing)
                }
                Err(error) => CommentList::Failed(error),
            };
        }
        if scripts {
            self.info(t!("status.form_scripts"));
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
        let pages = doc.edit.take_pages_answered();
        if result.is_err() {
            self.change_refused(id);
        }
        if pages {
            let done = result.as_ref().ok().and_then(|e| e.reorganised.as_deref());
            self.pages_answered(id, done);
        }
        // What waited for this answer goes now, whatever tab is shown.
        self.do_queued(id);
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        let mut reread = false;
        match result {
            Ok(edited) => {
                let title = edited.info.as_ref().map(|c| c.after.title.clone());
                if let Some(title) = title {
                    doc.title = title;
                    reread = true;
                }
                for page in edited.pages {
                    doc.page_changed(page);
                }
                if let Some(done) = edited.imported {
                    self.info(t!(
                        "xfdf.imported",
                        added = done.added,
                        present = done.present,
                        unsupported = done.unsupported
                    ));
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
        if reread && self.properties.as_ref().is_some_and(|p| p.doc == id) {
            self.pdf.properties(id);
        }
        ctx.request_repaint();
    }
}
