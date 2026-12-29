//! Editing the outline (#94): what the Bookmarks pane and the commands ask for becomes a new tree
//! for the edit session (one Undo step each). A request made before the document is prepared for
//! editing waits for the session and is carried out only when the session's tree is the one the
//! pane showed (a damaged outline may be read differently by the engine and by the session).

use crate::app::*;
use crate::editing::{OutlineWait, Phase};
use crate::panes::OutlineState;
use crate::panes::bookmarks_edit::{self, BookmarkRequest};
use crate::pdf::edit::outline::{self, OutlineNode, OutlineTarget, TreeOp};

/// Generated bookmarks (#85) as nodes of the outline: each goes to its place on its page.
fn generated(
    list: &[crate::outline_gen::GenNode],
    slot_of: &dyn Fn(usize) -> usize,
) -> Vec<OutlineNode> {
    list.iter()
        .map(|n| OutlineNode {
            children: generated(&n.children, slot_of),
            ..OutlineNode::new(
                n.item.title.clone(),
                OutlineTarget::At {
                    slot: slot_of(n.item.page),
                    y: n.item.y,
                },
            )
        })
        .collect()
}

/// Bookmarks read from text as nodes of the outline: a page (1-based) becomes the top of that
/// page, given by its slot.
fn imported(
    list: &[crate::outline_text::TextBookmark],
    slot_of: &dyn Fn(usize) -> usize,
) -> Vec<OutlineNode> {
    list.iter()
        .map(|b| {
            let target = match b.page {
                Some(page) => OutlineTarget::At {
                    slot: slot_of(page - 1),
                    y: 0.0,
                },
                None => OutlineTarget::None,
            };
            OutlineNode {
                children: imported(&b.children, slot_of),
                ..OutlineNode::new(b.title.clone(), target)
            }
        })
        .collect()
}

/// What became of a request for the outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Sent {
    Yes,
    /// It changes nothing (the first bookmark moved up).
    Nothing,
    /// It is not made; the user was told why.
    Refused,
}

impl App {
    /// Takes what the Bookmarks pane asked for in this frame.
    pub(in crate::app) fn bookmark_requests(&mut self, ctx: &egui::Context) {
        let request = self.doc_mut().and_then(|d| d.pane.marks.request.take());
        if let Some(request) = request {
            self.bookmark_request(ctx, request);
        }
    }

    /// Bookmarks → Add Bookmark (Ctrl+Shift+B): a new bookmark for the place in view, after the
    /// selected one.
    pub(in crate::app) fn add_bookmark(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc() else { return };
        let after = match &doc.pane.outline {
            OutlineState::Loaded(items) => doc
                .pane
                .marks
                .selected
                .and_then(|id| bookmarks_edit::path_of(items, id)),
            _ => None,
        };
        self.bookmark_request(
            ctx,
            BookmarkRequest::AddHere {
                after,
                child: false,
            },
        );
    }

    /// What the pane or a command asks for.
    pub(in crate::app) fn bookmark_request(
        &mut self,
        ctx: &egui::Context,
        request: BookmarkRequest,
    ) {
        // What only reads the outline (#95).
        match request {
            BookmarkRequest::OpenImport => return self.open_bookmark_import(),
            BookmarkRequest::OpenGenerate => return self.open_bookmark_gen(),
            BookmarkRequest::CopyText => return self.copy_bookmarks(ctx),
            BookmarkRequest::ExportFile => return self.export_bookmarks(),
            _ => {}
        }
        let request = match request {
            BookmarkRequest::DeleteAll => {
                let sure = crate::modal::message(
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Warning)
                        .set_title(t!("bookmarks.delete_all"))
                        .set_description(t!("bookmarks.delete_all_ask"))
                        .set_buttons(rfd::MessageButtons::YesNo),
                ) == rfd::MessageDialogResult::Yes;
                if !sure {
                    return;
                }
                BookmarkRequest::Tree(TreeOp::Replace(Vec::new()))
            }
            other => other,
        };
        self.change_bookmarks(request);
    }

    /// Changes the outline of the active document.
    pub(in crate::app) fn change_bookmarks(&mut self, request: BookmarkRequest) {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return;
        }
        let Some(doc) = self.doc_mut() else { return };
        if let Some(error) = doc.edit.failure.as_ref() {
            let text = edits::message(error);
            self.info(text);
            return;
        }
        if !doc.edit.pages_allowed {
            self.info(t!("edit.error.pages_forbidden"));
            return;
        }
        let OutlineState::Loaded(shown) = &doc.pane.outline else {
            return;
        };
        let wait = OutlineWait {
            request,
            shown: shown.clone(),
            here: (doc.view.top.page, doc.view.top.y.max(0.0)),
        };
        let id = doc.id;
        if doc.edit.phase == Phase::Ready {
            self.send_bookmark(id, wait);
        } else if doc.edit.wait_outline(wait) {
            self.prepare_session(id);
            self.info(t!("edit.preparing"));
        } else {
            self.info(t!("edit.error.busy"));
        }
    }

    /// Turns a request into the new tree and sends it.
    pub(in crate::app) fn send_bookmark(&mut self, id: DocId, wait: OutlineWait) -> Sent {
        let visible = self.window_showing(id).is_some();
        let Some(doc) = self.doc_by_id(id) else {
            return Sent::Refused;
        };
        let OutlineWait {
            request,
            shown,
            here: (page, y),
        } = wait;
        let shown = shown.as_slice();
        if !bookmarks_edit::same_shape(&doc.edit.outline, shown) {
            // The pane showed another tree than the session has: read it again, do nothing.
            self.pdf.outline(id);
            self.info(t!("bookmarks.changed"));
            return Sent::Refused;
        }
        let order = &doc.edit.pages.order;
        let slot = if order.is_empty() {
            page
        } else {
            order.get(page).copied().unwrap_or(page)
        };
        let here = OutlineTarget::At { slot, y };
        let rename = matches!(
            request,
            BookmarkRequest::AddHere { .. } | BookmarkRequest::AddAt { .. }
        );
        let from_text = matches!(request, BookmarkRequest::AddAt { .. });
        let op = match request {
            BookmarkRequest::AddAt { title, page, y } => {
                let slot = if order.is_empty() {
                    page
                } else {
                    order.get(page).copied().unwrap_or(page)
                };
                let node = OutlineNode::new(title, OutlineTarget::At { slot, y });
                TreeOp::Insert {
                    path: bookmarks_edit::place_for(shown, page, y),
                    node,
                }
            }
            BookmarkRequest::AddHere { after, child } => {
                let node = OutlineNode::new(t!("bookmarks.untitled"), here);
                match (after, child) {
                    (Some(parent), true) => TreeOp::AddChild { parent, node },
                    (after, _) => TreeOp::Add { after, node },
                }
            }
            BookmarkRequest::SetHere { path } => TreeOp::SetTarget { path, target: here },
            BookmarkRequest::Tree(op) => op,
            BookmarkRequest::Import { bookmarks, append } => {
                let slot_of = |page: usize| {
                    if order.is_empty() {
                        page
                    } else {
                        order.get(page).copied().unwrap_or(page)
                    }
                };
                let mut tree = if append {
                    doc.edit.outline.clone()
                } else {
                    Vec::new()
                };
                tree.extend(imported(&bookmarks, &slot_of));
                TreeOp::Replace(tree)
            }
            BookmarkRequest::Generated { nodes, append } => {
                let slot_of = |page: usize| {
                    if order.is_empty() {
                        page
                    } else {
                        order.get(page).copied().unwrap_or(page)
                    }
                };
                let mut tree = if append {
                    doc.edit.outline.clone()
                } else {
                    Vec::new()
                };
                tree.extend(generated(&nodes, &slot_of));
                TreeOp::Replace(tree)
            }
            // Handled above.
            BookmarkRequest::DeleteAll
            | BookmarkRequest::OpenImport
            | BookmarkRequest::OpenGenerate
            | BookmarkRequest::CopyText
            | BookmarkRequest::ExportFile => return Sent::Nothing,
        };
        let Some((tree, path)) = outline::apply(&doc.edit.outline, &op) else {
            return Sent::Nothing;
        };
        if doc.edit.request_outline(tree) {
            doc.pane.marks.pending_select = Some((path, rename));
            if from_text && visible {
                // The new bookmark is to be seen and its title changed: show the pane.
                self.cfg.side_pane_visible = true;
                "bookmarks".clone_into(&mut self.cfg.side_pane_active);
                self.cfg_dirty = true;
            }
            Sent::Yes
        } else {
            self.info(t!("edit.error.busy"));
            Sent::Refused
        }
    }

    /// The outline of the active document as text (`Title<TAB>page`, #95), `None` while it is
    /// not read.
    fn bookmarks_text(&self) -> Option<String> {
        match &self.doc()?.pane.outline {
            OutlineState::Loaded(items) => Some(crate::outline_text::export(items)),
            _ => None,
        }
    }

    /// Bookmarks → Copy Bookmarks as Text.
    pub(in crate::app) fn copy_bookmarks(&mut self, ctx: &egui::Context) {
        let Some(text) = self.bookmarks_text() else {
            return;
        };
        ctx.copy_text(text);
        self.info(t!("bookmarks.copied"));
    }

    /// Bookmarks → Export Bookmarks…: the text into a file.
    pub(in crate::app) fn export_bookmarks(&mut self) {
        let Some(text) = self.bookmarks_text() else {
            return;
        };
        let name = self
            .active_tab()
            .and_then(|t| t.path.file_stem())
            .map(|s| {
                format!(
                    "{} - {}.txt",
                    s.to_string_lossy(),
                    t!("bookmarks.file_suffix")
                )
            })
            .unwrap_or_else(|| "bookmarks.txt".into());
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("bookmarks.export"))
            .add_filter(t!("filter.txt"), &["txt"])
            .set_file_name(name);
        if let Some(dir) = self.active_tab().and_then(|t| t.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = self.save_target(dialog) else {
            return;
        };
        match std::fs::write(&path, text) {
            Ok(()) => self.info(t!("bookmarks.exported", path = path.display())),
            Err(e) => self.info(t!("bookmarks.file_error", error = e)),
        }
    }

    /// Every frame: the outlines are read again after the sessions changed them.
    pub(in crate::app) fn bookmarks_frame(&mut self) {
        let docs = self.tabs.iter().filter_map(|t| t.doc.as_ref());
        for id in docs.map(|d| d.id).collect::<Vec<_>>() {
            self.read_changed_outline(id);
        }
    }

    /// Reads the outline of the document again if its session changed it.
    pub(in crate::app) fn read_changed_outline(&mut self, id: DocId) {
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        if doc.edit.take_outline_answered() {
            // Every outline answer from now on is the changed tree (the worker answers in the
            // order it works).
            let marks = &mut doc.pane.marks;
            marks.select_after = marks.pending_select.take().or(marks.select_after.take());
            self.pdf.outline(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_bookmarks_go_to_the_top_of_their_pages() {
        let parsed = crate::outline_text::parse("A\t2\n\tB\t1\nC\n", 3);
        // The pages were reordered: page 1 shown is slot 2.
        let order = [2, 0, 1];
        let nodes = imported(&parsed.bookmarks, &|page| order[page]);
        assert_eq!(nodes[0].title, "A");
        assert_eq!(nodes[0].target, OutlineTarget::At { slot: 0, y: 0.0 });
        assert_eq!(
            nodes[0].children[0].target,
            OutlineTarget::At { slot: 2, y: 0.0 }
        );
        assert_eq!(nodes[1].target, OutlineTarget::None);
    }
}
