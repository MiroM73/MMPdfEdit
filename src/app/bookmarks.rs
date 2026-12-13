//! Editing the outline (#94): what the Bookmarks pane and the commands ask for becomes a new tree
//! for the edit session (one Undo step each). A request made before the document is prepared for
//! editing waits for the session and is carried out only when the session's tree is the one the
//! pane showed (a damaged outline may be read differently by the engine and by the session).

use crate::app::*;
use crate::editing::Phase;
use crate::panes::OutlineState;
use crate::panes::bookmarks_edit::{self, BookmarkRequest};
use crate::pdf::OutlineItem;
use crate::pdf::edit::outline::{self, OutlineNode, OutlineTarget, TreeOp};

impl App {
    /// Takes what the Bookmarks pane asked for in this frame.
    pub(in crate::app) fn bookmark_requests(&mut self) {
        let request = self.doc_mut().and_then(|d| d.pane.marks.request.take());
        if let Some(request) = request {
            self.bookmark_request(request);
        }
    }

    /// Bookmarks → Add Bookmark (Ctrl+Shift+B): a new bookmark for the place in view, after the
    /// selected one.
    pub(in crate::app) fn add_bookmark(&mut self) {
        let Some(doc) = self.doc() else { return };
        let after = match &doc.pane.outline {
            OutlineState::Loaded(items) => doc
                .pane
                .marks
                .selected
                .and_then(|id| bookmarks_edit::path_of(items, id)),
            _ => None,
        };
        self.bookmark_request(BookmarkRequest::AddHere {
            after,
            child: false,
        });
    }

    fn bookmark_request(&mut self, request: BookmarkRequest) {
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
        let shown = shown.clone();
        if doc.edit.phase != Phase::Ready {
            let id = doc.id;
            doc.outline_queued = Some((request, shown));
            self.prepare_session(id);
            self.info(t!("edit.preparing"));
            return;
        }
        self.send_bookmark(request, &shown);
    }

    /// Turns a request into the new tree and sends it.
    fn send_bookmark(&mut self, request: BookmarkRequest, shown: &[OutlineItem]) {
        let Some(doc) = self.doc_mut() else { return };
        if !bookmarks_edit::same_shape(&doc.edit.outline, shown) {
            // The pane showed another tree than the session has: read it again, do nothing.
            let id = doc.id;
            self.pdf.outline(id);
            self.info(t!("bookmarks.changed"));
            return;
        }
        let order = &doc.edit.pages.order;
        let page = doc.top.page;
        let slot = if order.is_empty() {
            page
        } else {
            order.get(page).copied().unwrap_or(page)
        };
        let here = OutlineTarget::At {
            slot,
            y: doc.top.y.max(0.0),
        };
        let rename = matches!(request, BookmarkRequest::AddHere { .. });
        let op = match request {
            BookmarkRequest::AddHere { after, child } => {
                let node = OutlineNode::new(t!("bookmarks.untitled"), here);
                match (after, child) {
                    (Some(parent), true) => TreeOp::AddChild { parent, node },
                    (after, _) => TreeOp::Add { after, node },
                }
            }
            BookmarkRequest::SetHere { path } => TreeOp::SetTarget { path, target: here },
            BookmarkRequest::Tree(op) => op,
        };
        let Some((tree, path)) = outline::apply(&doc.edit.outline, &op) else {
            return;
        };
        if doc.edit.request_outline(tree) {
            doc.pane.marks.pending_select = Some((path, rename));
        } else {
            self.info(t!("edit.error.busy"));
        }
    }

    /// Every frame: the outline is read again after the session changed it, and a request that
    /// waited for the session is carried out once it is ready.
    pub(in crate::app) fn bookmarks_frame(&mut self) {
        let mut reread = Vec::new();
        for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
            if doc.edit.take_outline_answered() {
                // Every outline answer from now on is the changed tree (the worker answers in
                // the order it works).
                let marks = &mut doc.pane.marks;
                marks.select_after = marks.pending_select.take().or(marks.select_after.take());
                reread.push(doc.id);
            }
        }
        for id in reread {
            self.pdf.outline(id);
        }
        let Some(doc) = self.doc_mut() else { return };
        if doc.outline_queued.is_none() {
            return;
        }
        if doc.edit.failure.is_some() || doc.edit.phase == Phase::Off {
            doc.outline_queued = None;
            return;
        }
        if doc.edit.phase == Phase::Ready
            && let Some((request, shown)) = doc.outline_queued.take()
        {
            self.send_bookmark(request, &shown);
        }
    }
}
