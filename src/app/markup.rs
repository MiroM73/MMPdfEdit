//! The comments on the page (#13): what the markup, Sticky Note and Hand tools do besides the
//! pointer – the keys of the picked comment, Edit comment from its menu, a click of the Hand tool
//! that waits for the list of comments (#68), and showing the Comments pane when a comment is to be
//! written there. Marking the selection is in `selection.rs`, the pane in
//! `panes/comments.rs`, the state in `editing/comments.rs`.

use crate::app::document::DocView;
use crate::app::*;
use crate::editing::{CommentOp, Phase};
use crate::panes::CommentList;
use crate::pdf::edit::{AnnotKey, Stamp};
use crate::tools::PagePos;

/// The tools that pick comments on the page.
const COMMENT_TOOLS: [&str; 19] = [
    "attach",
    "highlight",
    "underline",
    "strikeout",
    "sticky_note",
    "rectangle",
    "oval",
    "line",
    "arrow",
    "distance",
    "perimeter",
    "area",
    "calibrate",
    "pencil",
    "eraser",
    "stamp",
    "redact",
    "hand",
    "link",
];

/// The file the keys of the picked comments come from: `None` for the edit session, else the file
/// the Comments pane listed (an action with them waits for the session, #68).
fn key_stamp(doc: &DocView) -> Option<Stamp> {
    match &doc.pane.comments {
        CommentList::Loaded(listing) if doc.edit.phase != Phase::Ready => Some(listing.stamp),
        _ => None,
    }
}

impl App {
    /// Called every frame before the panels.
    pub(in crate::app) fn comments_frame(&mut self, ctx: &egui::Context) {
        let printing = self.printing_active();
        let tool_picks = COMMENT_TOOLS.contains(&self.cfg.tool.as_str());
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return;
        };
        // A comment is to be written in the pane: show it.
        if doc.edit.focus_comment.is_some()
            && (!self.cfg.side_pane_visible || self.cfg.side_pane_active != "comments")
        {
            self.cfg.side_pane_visible = true;
            "comments".clone_into(&mut self.cfg.side_pane_active);
            self.cfg_dirty = true;
        }
        // A click of the Hand tool waits for the list of the file.
        let mut want_list = false;
        if let Some(at) = doc.pick_waiting {
            let listed = match &doc.pane.comments {
                CommentList::Loaded(listing) => Some(listing),
                _ => None,
            };
            match (doc.edit.phase, &doc.pane.comments) {
                (Phase::Ready, _) | (_, CommentList::Loaded(_)) => {
                    let key = doc.edit.hit_listed(listed, at.page, at.x, at.y);
                    doc.edit.pick(key);
                    doc.pick_waiting = None;
                }
                (Phase::Preparing, _) => {
                    doc.edit.pick_at(at.page, at.x, at.y);
                    doc.pick_waiting = None;
                }
                (_, CommentList::Failed(_)) => doc.pick_waiting = None,
                _ => want_list = true,
            }
        }
        if want_list {
            self.want_comments();
        }
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return;
        };
        // Keys of the comment picked on the page (a text field keeps its own).
        if !tool_picks || ctx.text_edit_focused() {
            return;
        }
        // A perimeter or an area being placed (#125): Enter finishes, Backspace takes the last
        // vertex back, Escape drops it.
        if doc.edit.measuring() {
            let (enter, back, escape) = ctx.input_mut(|i| {
                let none = egui::Modifiers::NONE;
                (
                    i.consume_key(none, egui::Key::Enter),
                    i.consume_key(none, egui::Key::Backspace),
                    i.consume_key(none, egui::Key::Escape),
                )
            });
            if enter {
                doc.edit.measure_finish();
            } else if back {
                doc.edit.measure_back();
            } else if escape {
                doc.edit.cancel_measure();
            }
            if enter || back || escape {
                return;
            }
        }
        // Escape while a shape is drawn or dragged drops it, before it lets the pick go.
        if doc.edit.shaping().is_some()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            doc.edit.cancel_shape();
            return;
        }
        if doc.edit.redacting().is_some()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            doc.edit.cancel_redact();
            return;
        }
        let Some(key) = doc.edit.picked() else {
            return;
        };
        let (delete, escape) = ctx.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            (
                i.consume_key(none, egui::Key::Delete),
                i.consume_key(none, egui::Key::Escape),
            )
        });
        if escape {
            doc.edit.pick(None);
        } else if delete {
            if printing {
                self.info(t!("edit.error.printing"));
            } else {
                // Without a session (picked by the Hand tool) it waits for the file to be read.
                let stamp = key_stamp(doc);
                doc.edit.request(CommentOp::Delete(key), stamp);
            }
        }
    }

    /// Edit comment in the menu of a comment on the page: its field in the Comments pane.
    pub(in crate::app) fn edit_comment(&mut self, key: AnnotKey) {
        if let Some(doc) = self.doc_mut() {
            let stamp = key_stamp(doc);
            doc.edit.pick(Some(key));
            doc.edit.request(CommentOp::Edit(key), stamp);
            doc.edit.focus_comment = Some(key);
        }
    }

    /// A click of the Hand tool on a document whose comments are not known yet: the list of the
    /// file is asked for and the click is resolved when it is there (`comments_frame`), so the
    /// file is not prepared for editing.
    pub(in crate::app) fn pick_listed(&mut self, at: PagePos) {
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return;
        };
        // Whether the page has comments at all is cheap to ask; the list reads the whole file.
        if doc.pane.comments == CommentList::Unknown {
            match doc.comment_pages.get(&at.page) {
                Some(false) => return,
                Some(true) => {}
                None => {
                    doc.count_waiting = Some(at);
                    self.pdf.annotation_count(doc.id, at.page);
                    return;
                }
            }
        }
        doc.pick_waiting = Some(at);
        self.want_comments();
    }

    /// The answer to "does this page have comments": the click that waited for it goes on with
    /// the list of the file, or ends.
    pub(in crate::app) fn annotation_counted(
        &mut self,
        id: DocId,
        page: usize,
        result: Result<usize, PdfError>,
    ) {
        let Some(doc) = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == id)
        else {
            return;
        };
        // A failed question is "some": the list answers it.
        let some = result.map_or(true, |n| n > 0);
        doc.comment_pages.insert(page, some);
        if doc.count_waiting.is_some_and(|at| at.page == page) {
            let at = doc.count_waiting.take();
            if some && let Some(at) = at {
                self.pick_listed(at);
            }
        }
    }
}
