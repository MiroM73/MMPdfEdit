//! Page organisation (#16): the commands of the Organize tab, and what the document view does when
//! the worker has changed the pages (renumbering what is kept per page).

use std::collections::HashMap;

use crate::app::document::DocView;
use crate::app::*;
use crate::pdf::edit::{PageOp, PageState, Reorganised};
use crate::pdf::{PageSize, RenderSpec};
use crate::tools::ClickedPage;

impl DocView {
    /// Forgets what was asked of the worker and not delivered: after an operation on the pages
    /// the requests name pages as they were, and the worker drops them (`Layouts`).
    pub fn forget_in_flight(&mut self) {
        for token in self.pending.values() {
            token.cancel();
        }
        self.pending.clear();
        self.pane.release_requests();
        self.links.release_requests();
        self.previews.rekey(Some);
        self.text.renumber(Some);
    }

    /// The pages changed as `done` says: what is kept per page follows its page (a page whose
    /// picture is still right keeps it), the rest is forgotten and asked for again.
    pub fn reorganised(&mut self, done: &Reorganised) {
        self.forget_in_flight();
        // Only the labels changed (#107): every page is where and as it was.
        let (before, after) = (&done.change.before, &done.change.after);
        if same_look(before, after) {
            self.pane.labels.clone_from(&done.labels);
            return;
        }
        // The new number of each old page that is still there with the same look.
        let to: HashMap<usize, usize> = done
            .from
            .iter()
            .enumerate()
            .filter_map(|(new, old)| Some(((*old)?, new)))
            .collect();
        let page = |old: usize| to.get(&old).copied();

        self.failed_pages.clear();
        // Pages that look different get a revision nothing was rendered with.
        let fresh = self.revisions.values().copied().max().unwrap_or(0) + 1;
        let old = std::mem::take(&mut self.revisions);
        for (new, from) in done.from.iter().enumerate() {
            let revision = from
                .and_then(|from| old.get(&from).copied())
                .or_else(|| from.is_none().then_some(fresh));
            if let Some(revision) = revision {
                self.revisions.insert(new, revision);
            }
        }
        self.tiles.rekey(|spec| {
            Some(RenderSpec {
                page: page(spec.page)?,
                ..*spec
            })
        });
        self.pane.thumbs.rekey(|spec| {
            Some(RenderSpec {
                page: page(spec.page)?,
                ..*spec
            })
        });
        self.previews.rekey(page);
        self.text.renumber(page);
        self.links.clear();
        self.pane.thumb_failed.clear();
        self.pane.labels.clone_from(&done.labels);
        self.pane.last_current = None;
        for seat in &mut self.seats {
            seat.shown = Default::default();
            seat.pane = Default::default();
        }
        self.pane.selected.clear();
        self.pane.anchor = None;

        self.pages = done
            .sizes
            .iter()
            .map(|&(width, height)| PageSize { width, height })
            .collect();
        self.clear_find();
        self.selection = None;
        self.caret = None;
        self.reveal = None;
        self.pick_waiting = None;
        self.comment_pages.clear();
        self.count_waiting = None;
        // Each view stays on the page it was on (that page, wherever it went).
        let count = self.pages.len();
        for view in self.views_mut() {
            view.renumbered(page, count);
        }
    }
}

impl App {
    /// The pages an operation of the Organize tab is about: the ones picked in the Thumbnails pane,
    /// else the page in view.
    pub(in crate::app) fn page_targets(&self) -> Vec<usize> {
        let Some(doc) = self.doc() else {
            return Vec::new();
        };
        if doc.pane.selected.is_empty() {
            vec![doc.view.current]
        } else {
            doc.pane.selected.iter().copied().collect()
        }
    }

    /// Asks the worker for an operation on the pages of the active document. Says whether the
    /// request was sent (a refusal is told to the user).
    pub(in crate::app) fn request_pages(&mut self, op: PageOp) -> bool {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return false;
        }
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return false;
        };
        // A perimeter or an area being placed would end up on the wrong page (#125).
        doc.edit.cancel_measure();
        if !doc.edit.pages_allowed {
            self.info(t!("edit.error.pages_forbidden"));
            false
        } else if !doc.edit.request_pages(op) {
            self.info(t!("edit.error.busy"));
            false
        } else {
            true
        }
    }

    /// Organize → Rotate Left / Right: a quarter turn.
    pub(in crate::app) fn rotate_pages(&mut self, quarters: i32) {
        let pages = self.page_targets();
        self.request_pages(PageOp::Rotate { pages, quarters });
    }

    /// Organize → Delete Pages…: the window, filled in with the pages the command is about.
    pub(in crate::app) fn delete_pages(&mut self) {
        let pages = self.page_targets();
        self.open_delete_dialog(pages);
    }

    /// The clicked page, if pages can still be deleted and it is still there (#255).
    fn clicked_page(&mut self, clicked: ClickedPage) -> Option<usize> {
        if self.refuse_read_only() {
            return None;
        }
        // As for a command of the registry.
        if let Some(doc) = self.doc_mut() {
            doc.edit.finish_form_nudge();
        }
        let doc = self.doc()?;
        let count = doc.pages.len();
        clicked
            .still(&doc.edit, count)
            .filter(|_| count > 1 && doc.edit.pages_allowed)
    }

    /// Page menu → Delete Page: that page at once.
    pub(in crate::app) fn delete_clicked_page(&mut self, clicked: ClickedPage) {
        if let Some(page) = self.clicked_page(clicked)
            && self.pages_may_change()
        {
            self.request_pages(PageOp::Delete { pages: vec![page] });
        }
    }

    /// Page menu → Delete Pages…: the window, filled in with that page.
    pub(in crate::app) fn open_delete_on(&mut self, clicked: ClickedPage) {
        if let Some(page) = self.clicked_page(clicked)
            && !self.printing_active()
        {
            self.open_delete_dialog(vec![page]);
        }
    }

    /// What follows an answer to a page operation (also a refused one): the document forgets what
    /// it waited for, the outline is read again (its destinations are page numbers) and a search
    /// is run again.
    pub(in crate::app) fn pages_answered(&mut self, id: DocId, reorganised: Option<&Reorganised>) {
        let by = self.doc_by_id(id).map(|d| d.find.by);
        let by = by.filter(|w| self.shows(*w, id));
        let shown_in = by.or_else(|| self.window_showing(id));
        for preview in self.page_previews() {
            preview.forget(id);
        }
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        let searching = doc.find.matcher.is_some();
        // Its queued pages are not answered: a search that runs could never end (it is started
        // again below when it is in view).
        if doc.find.running {
            doc.clear_find();
        }
        let moved = reorganised.is_some_and(|d| !same_look(&d.change.before, &d.change.after));
        match reorganised {
            Some(done) => {
                doc.reorganised(done);
                // Pages that came (an insertion, a redo of one) are shown.
                let (before, after) = (&done.change.before, &done.change.after);
                if after.len() > before.len() {
                    let first = after
                        .order
                        .iter()
                        .position(|slot| !before.order.contains(slot));
                    doc.view.goto = first.or(doc.view.goto);
                }
            }
            None => doc.forget_in_flight(),
        }
        doc.pane.outline = crate::panes::OutlineState::Loading;
        self.pdf.outline(id);
        // A copy or a mark of the old numbering would wait for answers that never come.
        self.copy_closed(id);
        self.bookmark_gen_pages_changed(id);
        self.link_urls_pages_changed(id);
        // Runs that draw page by page wait for a strip the worker may have dropped (#152).
        self.export_pages_answered(id, moved);
        self.ocr_pages_answered(id, moved);
        self.enhance_pages_answered(id);
        self.crop_pages_answered(id);
        self.redact_search_pages_changed(id);
        // A search over all documents must not wait for this one.
        self.find_all_closed(id);
        if let Some(window) = shown_in.filter(|_| searching) {
            self.in_window(window, |app| {
                if app.win.find_open {
                    app.start_find();
                }
            });
        }
    }
}

/// Every page is where it was and looks as it did (only the labels may differ, #107).
fn same_look(a: &PageState, b: &PageState) -> bool {
    a.order == b.order
        && a.turn == b.turn
        && a.crop == b.crop
        && a.marks == b.marks
        && a.stripped == b.stripped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_or_moved_page_is_another_look() {
        let pages = PageState::identity(3);
        assert!(same_look(&pages, &pages.clone()));
        let mut moved = pages.clone();
        moved.order.swap(0, 1);
        assert!(!same_look(&pages, &moved));
        let mut turned = pages.clone();
        turned.turn.insert(turned.order[0], 1);
        assert!(!same_look(&pages, &turned));
    }
}
