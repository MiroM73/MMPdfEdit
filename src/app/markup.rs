//! The comments on the page (#13): what the markup and Sticky Note tools do besides the pointer –
//! the keys of the picked comment, Edit comment from its menu, and showing the Comments pane when
//! a comment is to be written there. Marking the selection is in `selection.rs`, the pane in
//! `panes/comments.rs`, the state in `editing/comments.rs`.

use crate::app::*;
use crate::pdf::edit::AnnotKey;

/// The tools that pick comments on the page.
const COMMENT_TOOLS: [&str; 4] = ["highlight", "underline", "strikeout", "sticky_note"];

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
        // Keys of the comment picked on the page (a text field keeps its own).
        if !tool_picks || ctx.text_edit_focused() {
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
                doc.edit.delete_comment(key);
            }
        }
    }

    /// Edit comment in the menu of a comment on the page: its field in the Comments pane.
    pub(in crate::app) fn edit_comment(&mut self, key: AnnotKey) {
        if let Some(doc) = self.doc_mut() {
            doc.edit.pick(Some(key));
            doc.edit.begin_comment(key);
            doc.edit.focus_comment = Some(key);
        }
    }
}
