//! Protect → Redact (#108) in the program: the commands, making the marks of a text on a thread
//! (the selection or the hits of *Search and Mark*), and the bar of the Mark Area tool. The windows
//! are `dialogs/redact_search.rs` and `dialogs/redact_apply.rs`.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::*;
use crate::panes::CommentList;
use crate::pdf::annot::Annot;
use crate::pdf::edit::PageState;
use crate::pdf::protocol::CancelToken;
use crate::pdf::redactmark::{RedactMark, text_areas};

/// Characters to mark: the page and, for each mark, the first and the last one.
pub(in crate::app) type Ranges = Vec<(usize, Vec<(usize, usize)>)>;

/// Marks that are being made: the text of their pages is read on a thread.
struct Marking {
    doc: DocId,
    /// The pages when it began. The marks name pages by number, so they are of no use when others
    /// are there meanwhile.
    pages: PageState,
    marks: Receiver<Result<Vec<RedactMark>, PdfError>>,
    cancel: CancelToken,
}

impl Drop for Marking {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
pub(in crate::app) struct RedactState {
    marking: Option<Marking>,
}

impl RedactState {
    pub(in crate::app) fn running(&self) -> bool {
        self.marking.is_some()
    }
}

impl App {
    /// Whether the document has marks; `None`: not known, its comments were not read yet.
    pub(in crate::app) fn has_redactions(&self) -> Option<bool> {
        let doc = self.doc()?;
        if doc.edit.phase == crate::editing::Phase::Ready {
            return Some(doc.edit.redactions().next().is_some());
        }
        match &doc.pane.comments {
            CommentList::Loaded(list) if !doc.edit.has_queued() => {
                let mut annots = list.annots.iter();
                Some(annots.any(|l| matches!(l.annot, Annot::Redact(_))))
            }
            _ => None,
        }
    }

    /// The permissions of the document forbid changing what is on its pages.
    pub(in crate::app) fn redact_denied(&self) -> bool {
        self.doc()
            .is_some_and(|d| d.edit.read_only() || !(d.rights.may_modify && d.rights.may_annotate))
    }

    /// Protect → Mark Area.
    pub(in crate::app) fn redact_tool(&mut self) {
        self.set_tool("redact");
        // The marks of the file are known once it is prepared for editing.
        if let Some(id) = self.doc().map(|d| d.id) {
            self.prepare_session(id);
        }
    }

    /// Protect → Mark Selected Text.
    pub(in crate::app) fn redact_selection(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc() else {
            return;
        };
        let Some(selection) = doc.selection else {
            return;
        };
        let (start, end) = selection.ordered();
        let last = end.page.min(doc.pages.len().saturating_sub(1));
        let ranges: Ranges = (start.page..=last)
            .filter_map(|page| Some((page, vec![selection.range_on(page)?])))
            .collect();
        if self.mark_ranges(ctx, ranges)
            && let Some(doc) = self.doc_mut()
        {
            doc.selection = None;
        }
    }

    /// Marks these characters of the active document, one mark for each range. `false`: it cannot
    /// start (told in the status bar).
    pub(in crate::app) fn mark_ranges(&mut self, ctx: &egui::Context, ranges: Ranges) -> bool {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return false;
        }
        if self.redact_denied() {
            self.info(t!("redact.err.denied"));
            return false;
        }
        let Some(doc) = self.doc() else {
            return false;
        };
        if let Some(error) = &doc.edit.failure {
            let text = edits::message(error);
            self.info(text);
            return false;
        }
        let (id, pages) = (doc.id, doc.edit.pages_or_identity(doc.pages.len()));
        let (engine, cancel) = (self.pdf.engine(), CancelToken::default());
        let (tx, marks) = channel();
        let (asked, repaint) = (cancel.clone(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("redact-marks".into())
            .spawn(move || {
                let read = || {
                    let mut marks = Vec::new();
                    for (page, ranges) in ranges {
                        let text = engine.text(id, page, &asked)?;
                        for (from, to) in ranges {
                            let areas = text_areas(&text, from, to);
                            if !areas.is_empty() {
                                marks.push(RedactMark::new(page, areas));
                            }
                        }
                    }
                    Ok(marks)
                };
                let _ = tx.send(read());
                repaint.request_repaint();
            });
        if let Err(e) = spawned {
            self.info(t!("edit.error.other", error = e));
            return false;
        }
        self.redact.marking = Some(Marking {
            doc: id,
            pages,
            marks,
            cancel,
        });
        // The file is read for editing meanwhile.
        self.prepare_session(id);
        self.info(t!("redact.marking"));
        true
    }

    /// Takes the marks that were made (every frame).
    pub(in crate::app) fn redact_frame(&mut self) {
        let Some(marking) = &self.redact.marking else {
            return;
        };
        let result = match marking.marks.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(PdfError::Cancelled),
        };
        let Some(marking) = self.redact.marking.take() else {
            return;
        };
        let id = marking.doc;
        let printing = self.print_job.as_ref().is_some_and(|j| j.doc() == id);
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        let moved = doc.edit.pages_pending()
            || doc.edit.pages_or_identity(doc.pages.len()) != marking.pages;
        let text = match result {
            _ if printing => t!("edit.error.printing"),
            _ if moved => t!("redact.pages_changed"),
            Err(e) => t!("edit.error.other", error = e),
            Ok(marks) if marks.is_empty() => t!("status.mark_empty"),
            Ok(marks) => {
                let count = marks.len();
                doc.edit.add_redactions(marks);
                t!("redact.marked", count = count)
            }
        };
        self.info(text);
        self.prepare_session(id);
    }

    /// Protect → Remove All Marks.
    pub(in crate::app) fn remove_redactions(&mut self) {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return;
        }
        if let Some(doc) = self.doc_mut() {
            doc.edit.remove_redactions();
            let id = doc.id;
            self.prepare_session(id);
        }
    }

    /// The bar of the Mark Area tool: what marks are, how many there are, and the way on.
    pub(in crate::app) fn redact_bar(&mut self, ui: &mut egui::Ui) {
        let count = self.doc().map_or(0, |d| d.edit.redactions().count());
        let denied = self.redact_denied();
        ui.horizontal(|ui| {
            if denied {
                ui.colored_label(ui.visuals().error_fg_color, t!("redact.err.denied"));
                return;
            }
            let apply = egui::Button::new(t!("protect.redact_apply"));
            if ui.add_enabled(count > 0, apply).clicked() {
                self.open_redact_apply();
            }
            ui.label(t!("redact.count", count = count));
            ui.separator();
            ui.weak(t!("redact.bar_hint"));
            ui.colored_label(ui.visuals().warn_fg_color, t!("redact.only_marks"));
        });
    }
}
