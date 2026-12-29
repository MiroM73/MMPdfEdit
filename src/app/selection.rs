//! The selected text: Select All / Select Page, copying it to the clipboard (Ctrl+C and the menu of
//! the Select Text tool) and marking it (Highlight, Underline, Strikeout, #13). The mouse selects in
//! `tools.rs`, the highlight is drawn by `search::text_layer`.
//!
//! A selection may span any number of pages, while the UI keeps the text of a few pages only. When
//! all selected pages are known the text is copied (or marked) at once; otherwise a [`CopyJob`] asks
//! the worker page by page (a few at a time, so rendering is never stuck behind a long copy) and the
//! clipboard is filled, or the marks are made, when the last page arrives. A copy and a mark have a
//! job each, so Ctrl+C does not cancel a mark.

use std::collections::BTreeMap;

use crate::app::document::DocView;
use crate::app::*;
use crate::editing::markups;
use crate::pdf::DocId;
use crate::pdf::annot::MarkupKind;
use crate::pdf::service::{CancelToken, PdfService};
use crate::pdf::text::{Copied, TextLine, join_pages};
use crate::tools::Selection;

/// How many pages of a copy are with the worker at once. The answers go through the UI, so this is
/// also the number of pages per frame; reading a page is cheap, and the jobs are `Background`
/// ones (as the search's), so visible tiles, the pages next to them and thumbnails overtake them
/// and a wide window does not hold them back (#52).
const COPY_WINDOW: usize = 64;

/// What a [`CopyJob`] is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum Purpose {
    Clipboard,
    /// A bookmark from the selected text (#140).
    Bookmark,
    Mark(MarkupKind, [u8; 3]),
}

/// A copy that waits for the text of its pages.
pub(in crate::app) struct CopyJob {
    id: u64,
    doc: DocId,
    selection: Selection,
    purpose: Purpose,
    /// The first and the last page of the copy.
    first: usize,
    last: usize,
    /// The next page to ask for.
    next: usize,
    parts: BTreeMap<usize, Copied>,
    /// Pages the engine could not read.
    failed: usize,
    tokens: Vec<CancelToken>,
}

impl CopyJob {
    /// A copy of `selection` in a document of `pages` pages; `None` if no such page is selected.
    fn new(
        id: u64,
        doc: DocId,
        selection: Selection,
        pages: usize,
        purpose: Purpose,
    ) -> Option<Self> {
        let (first, last) = page_span(selection, pages)?;
        Some(Self {
            id,
            doc,
            selection,
            purpose,
            first,
            last,
            next: first,
            parts: BTreeMap::new(),
            failed: 0,
            tokens: Vec::new(),
        })
    }

    fn total(&self) -> usize {
        self.last - self.first + 1
    }

    /// The pages to ask the worker for now, with their character ranges.
    fn take_wanted(&mut self) -> Vec<(usize, usize, usize)> {
        let mut wanted = Vec::new();
        while self.next <= self.last && self.next - self.first - self.parts.len() < COPY_WINDOW {
            if let Some((from, to)) = self.selection.range_on(self.next) {
                wanted.push((self.next, from, to));
            }
            self.next += 1;
        }
        wanted
    }

    fn send(&mut self, pdf: &PdfService) {
        for (page, from, to) in self.take_wanted() {
            self.tokens
                .push(pdf.copy_text(self.doc, page, self.id, from, to));
        }
    }

    /// The text of a page arrived. `true` when it was the last one.
    fn answer(&mut self, page: usize, result: Result<Copied, PdfError>) -> bool {
        let copied = result.unwrap_or_else(|_| {
            self.failed += 1;
            Copied::default()
        });
        self.parts.insert(page, copied);
        self.parts.len() == self.total()
    }

    /// The text of all pages, in their order.
    fn text(&self) -> String {
        join_pages(self.parts.values().map(|c| c.text.as_str()))
    }

    /// The line rectangles of every page, in their order.
    fn rects(&mut self) -> Vec<(usize, Vec<TextLine>)> {
        std::mem::take(&mut self.parts)
            .into_iter()
            .map(|(page, c)| (page, c.rects))
            .collect()
    }

    fn cancel(&mut self) {
        for token in self.tokens.drain(..) {
            token.cancel();
        }
    }
}

/// The first and the last selected page that the document has.
fn page_span(selection: Selection, pages: usize) -> Option<(usize, usize)> {
    let (start, end) = selection.ordered();
    (start.page < pages).then(|| (start.page, end.page.min(pages - 1)))
}

impl DocView {
    /// The selected text if the text of every selected page is known.
    pub(in crate::app) fn known_selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        let (first, last) = page_span(selection, self.pages.len())?;
        let mut parts = Vec::new();
        for page in first..=last {
            let (from, to) = selection.range_on(page)?;
            parts.push(self.text.pages.get(&page)?.text_between(from, to));
        }
        Some(join_pages(parts.iter().map(String::as_str)))
    }

    /// The line rectangles of the selection if the text of every selected page is known.
    pub(in crate::app) fn known_selected_rects(&self) -> Option<Vec<(usize, Vec<TextLine>)>> {
        let selection = self.selection?;
        let (first, last) = page_span(selection, self.pages.len())?;
        (first..=last)
            .map(|page| {
                let (from, to) = selection.range_on(page)?;
                Some((page, self.text.pages.get(&page)?.lines(from, to)))
            })
            .collect()
    }
}

impl App {
    /// Ctrl+A: the whole document. The Select Text tool is switched on, so the selection is
    /// shown and Ctrl+C copies it.
    pub(in crate::app) fn select_all(&mut self) {
        let Some(last) = self.doc().and_then(|d| d.pages.len().checked_sub(1)) else {
            return;
        };
        self.select_pages(0, last);
    }

    /// Ctrl+Shift+A: the current page.
    pub(in crate::app) fn select_page(&mut self) {
        let Some(page) = self.doc().map(|d| d.view.current) else {
            return;
        };
        self.select_pages(page, page);
    }

    fn select_pages(&mut self, first: usize, last: usize) {
        self.set_tool("select_text");
        if let Some(doc) = self.doc_mut() {
            doc.selection = Some(Selection::pages(first, last));
        }
    }

    /// Copies the selection of the active document: at once, or by a [`CopyJob`] that replaces
    /// the one still running.
    pub(in crate::app) fn start_copy(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc() else {
            return;
        };
        if doc.copy_denied {
            self.info(t!("status.copy_denied"));
            return;
        }
        let Some(selection) = doc.selection else {
            return;
        };
        let (id, pages, known) = (doc.id, doc.pages.len(), doc.known_selected_text());
        if let Some(mut old) = self.copy_job.take() {
            old.cancel();
        }
        if let Some(text) = known {
            self.finish_copy(ctx, text, 0);
            return;
        }
        self.next_copy += 1;
        let job = CopyJob::new(self.next_copy, id, selection, pages, Purpose::Clipboard);
        if let Some(mut job) = job {
            job.send(&self.pdf);
            self.info(t!("status.copying", done = 0, total = job.total()));
            self.copy_job = Some(job);
        }
    }

    /// An answer of the worker for a copy.
    pub(in crate::app) fn copied_received(
        &mut self,
        ctx: &egui::Context,
        doc: DocId,
        copy: u64,
        page: usize,
        result: Result<Copied, PdfError>,
    ) {
        let ours = |j: &&mut CopyJob| j.id == copy && j.doc == doc;
        let marking = self.mark_job.as_mut().filter(ours).is_some();
        let slot = if marking {
            &mut self.mark_job
        } else {
            &mut self.copy_job
        };
        let Some(job) = slot.as_mut().filter(ours) else {
            return; // an older copy, or its document was closed
        };
        if !job.answer(page, result) {
            job.send(&self.pdf);
            let (done, total) = (job.parts.len(), job.total());
            let key = if marking {
                "status.marking"
            } else {
                "status.copying"
            };
            self.info(t!(key, done = done, total = total));
            return;
        }
        let Some(mut job) = slot.take() else {
            return;
        };
        match job.purpose {
            Purpose::Clipboard => {
                let text = job.text();
                self.finish_copy(ctx, text, job.failed);
            }
            Purpose::Bookmark => {
                let text = job.text();
                let start = job.selection.ordered().0.page;
                let rects = job.rects();
                self.finish_bookmark(ctx, doc, text, start, &rects);
            }
            Purpose::Mark(kind, color) => {
                let rects = job.rects();
                self.finish_mark(doc, rects, kind, color, job.failed);
            }
        }
    }

    /// Add Bookmark in the menu of the selected text (#140): a bookmark titled with the text,
    /// leading to the top of its first line, put among the others by that place. The text comes
    /// at once when its pages are known, else from the worker like a copy; the selection stays.
    /// Not when copying is forbidden (the title would be the text).
    pub(in crate::app) fn start_bookmark_from_selection(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc() else {
            return;
        };
        if doc.copy_denied {
            self.info(t!("status.copy_denied"));
            return;
        }
        let Some(selection) = doc.selection else {
            return;
        };
        let (id, pages) = (doc.id, doc.pages.len());
        let start = selection.ordered().0.page;
        if let (Some(text), Some(rects)) = (doc.known_selected_text(), doc.known_selected_rects()) {
            self.finish_bookmark(ctx, id, text, start, &rects);
            return;
        }
        if let Some(mut old) = self.copy_job.take() {
            old.cancel();
        }
        self.next_copy += 1;
        let job = CopyJob::new(self.next_copy, id, selection, pages, Purpose::Bookmark);
        if let Some(mut job) = job {
            job.send(&self.pdf);
            self.info(t!("status.copying", done = 0, total = job.total()));
            self.copy_job = Some(job);
        }
    }

    /// The text and the lines of a selection are known: the bookmark is requested for the top
    /// of the first line (`start` is the page the selection begins on, for text without lines).
    fn finish_bookmark(
        &mut self,
        ctx: &egui::Context,
        doc: DocId,
        text: String,
        start: usize,
        rects: &[(usize, Vec<TextLine>)],
    ) {
        // Made in the window that shows the document; the answer comes in any of them.
        let Some(view) = self.window_showing(doc).and_then(|_| self.doc_by_id(doc)) else {
            return;
        };
        let (page, y) = rects
            .iter()
            .find_map(|(page, lines)| lines.first().map(|l| (*page, l.rect.y0)))
            .unwrap_or((start, 0.0));
        let height = view.pages.get(page).map_or(f32::MAX, |p| p.height);
        let title = crate::panes::bookmarks_edit::title_from_text(&text, &t!("bookmarks.untitled"));
        let request = crate::panes::bookmarks_edit::BookmarkRequest::AddAt {
            title,
            page,
            y: y.clamp(0.0, height),
        };
        self.status_info = None;
        if let Some(window) = self.window_showing(doc) {
            self.in_window(window, |app| app.bookmark_request(ctx, request));
        }
    }

    /// Marks the selected text of the active document (Highlight, Underline, Strikeout): at once
    /// when the text of its pages is known, otherwise by a [`CopyJob`]. The selection is cleared.
    pub(in crate::app) fn start_mark(&mut self, kind: MarkupKind) {
        let color = self.mark_color(kind);
        let blocked = self.printing_active();
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return;
        };
        let Some(selection) = doc.selection else {
            return;
        };
        if blocked {
            self.info(t!("edit.error.printing"));
            return;
        }
        // A file that cannot be edited is not walked through for nothing.
        if let Some(error) = &doc.edit.failure {
            let text = edits::message(error);
            self.info(text);
            return;
        }
        doc.selection = None;
        let (id, pages, known) = (doc.id, doc.pages.len(), doc.known_selected_rects());
        if let Some(mut old) = self.mark_job.take() {
            old.cancel();
        }
        if let Some(rects) = known {
            self.finish_mark(id, rects, kind, color, 0);
            return;
        }
        // The file is read while the pages are walked.
        self.prepare_session(id);
        self.next_copy += 1;
        let purpose = Purpose::Mark(kind, color);
        if let Some(mut job) = CopyJob::new(self.next_copy, id, selection, pages, purpose) {
            job.send(&self.pdf);
            self.info(t!("status.marking", done = 0, total = job.total()));
            self.mark_job = Some(job);
        }
    }

    /// The colour new marks of a kind get.
    pub(in crate::app) fn mark_color(&self, kind: MarkupKind) -> [u8; 3] {
        match kind {
            MarkupKind::Highlight => self.cfg.highlight_color,
            MarkupKind::Underline => self.cfg.underline_color,
            MarkupKind::StrikeOut => self.cfg.strikeout_color,
        }
    }

    /// The rectangles of a mark are known: the marks are made (or wait for the session).
    fn finish_mark(
        &mut self,
        doc: DocId,
        rects: Vec<(usize, Vec<TextLine>)>,
        kind: MarkupKind,
        color: [u8; 3],
        failed: usize,
    ) {
        let printing = self.print_job.as_ref().is_some_and(|j| j.doc() == doc);
        let Some(view) = self.tab_of(doc).and_then(|i| self.tabs[i].doc.as_mut()) else {
            return;
        };
        if printing {
            self.info(t!("edit.error.printing"));
            return;
        }
        let marks = markups(rects, kind, color);
        if marks.is_empty() {
            self.info(t!("status.mark_empty"));
            return;
        }
        view.edit.mark(marks);
        if failed > 0 {
            self.info(t!("status.marked_partly", failed = failed));
        } else {
            self.status_info = None;
        }
        // Not ready yet: the session is read and the marks are made then.
        self.prepare_session(doc);
    }

    /// The document is closed: a copy or a mark of it will not be finished.
    pub(in crate::app) fn copy_closed(&mut self, doc: DocId) {
        for slot in [&mut self.copy_job, &mut self.mark_job] {
            if let Some(job) = slot.as_mut().filter(|j| j.doc == doc) {
                job.cancel();
                *slot = None;
                self.status_info = None;
            }
        }
    }

    /// Puts the text on the clipboard (an empty one leaves the clipboard alone) and says so.
    fn finish_copy(&mut self, ctx: &egui::Context, text: String, failed: usize) {
        if text.is_empty() {
            self.info(t!("status.copy_empty"));
            return;
        }
        let count = text.chars().count();
        ctx.copy_text(text);
        if failed == 0 {
            self.info(t!("status.copied", count = count));
        } else {
            self.info(t!("status.copied_partly", count = count, failed = failed));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::PageSize;
    use crate::pdf::text::sample;
    use crate::tools::TextPos;

    fn select(from: (usize, usize), to: (usize, usize)) -> Selection {
        let pos = |(page, index)| TextPos { page, index };
        Selection {
            anchor: pos(from),
            head: pos(to),
        }
    }

    #[test]
    fn known_pages_are_copied_at_once() {
        let mut doc = DocView::for_test();
        let size = PageSize {
            width: 100.0,
            height: 100.0,
        };
        doc.pages = vec![size; 3];
        doc.text.pages.insert(0, sample("Hello world"));
        assert_eq!(doc.known_selected_text(), None, "nothing selected");
        doc.selection = Some(select((0, 4), (0, 0)));
        assert_eq!(doc.known_selected_text().as_deref(), Some("Hello"));
        doc.selection = Some(select((0, 6), (2, 1)));
        assert_eq!(doc.known_selected_text(), None, "pages 2 and 3 not read");
        doc.text.pages.insert(1, sample("middle"));
        doc.text.pages.insert(2, sample("end"));
        assert_eq!(
            doc.known_selected_text().as_deref(),
            Some("world\r\nmiddle\r\nen")
        );
    }

    fn copied(text: &str, page: usize) -> Result<Copied, PdfError> {
        let y = page as f32;
        Ok(Copied {
            text: text.into(),
            rects: vec![TextLine::from(crate::pdf::text::TextRect {
                x0: 0.0,
                y0: y,
                x1: 10.0,
                y1: y + 5.0,
            })],
        })
    }

    #[test]
    fn a_long_copy_asks_for_a_few_pages_at_a_time() {
        // A little more than the window, so the window matters.
        let pages_in_doc = COPY_WINDOW + 4;
        let all = Selection::pages(0, pages_in_doc + 80);
        let mut job = CopyJob::new(1, 1, all, pages_in_doc, Purpose::Clipboard).unwrap();
        assert_eq!(
            job.total(),
            pages_in_doc,
            "not past the end of the document"
        );
        let pages = |w: Vec<(usize, usize, usize)>| w.iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(
            pages(job.take_wanted()),
            (0..COPY_WINDOW).collect::<Vec<_>>()
        );
        assert!(job.take_wanted().is_empty(), "the window is full");
        // The answers may come in any order; the text keeps the order of the pages.
        assert!(!job.answer(1, copied("p1", 1)));
        assert_eq!(pages(job.take_wanted()), [COPY_WINDOW]);
        assert!(!job.answer(0, copied("p0", 0)));
        assert!(!job.answer(2, Err(PdfError::NoSuchTarget)));
        let mut done = false;
        for page in 3..pages_in_doc {
            job.take_wanted();
            done = job.answer(page, copied(&format!("p{page}"), page));
        }
        assert!(done);
        let expected: Vec<String> = (0..pages_in_doc)
            .filter(|p| *p != 2)
            .map(|p| format!("p{p}"))
            .collect();
        assert_eq!(job.text(), expected.join("\r\n"));
        assert_eq!(job.failed, 1);
        // The rectangles in the order of the pages; the page that failed has none.
        let rects = job.rects();
        let order: Vec<usize> = rects.iter().map(|(p, _)| *p).collect();
        assert_eq!(order, (0..pages_in_doc).collect::<Vec<_>>());
        assert!(rects[2].1.is_empty() && rects[3].1[0].rect.y0 == 3.0);
        let marks = markups(rects, MarkupKind::Highlight, [1, 2, 3]);
        assert_eq!(marks.len(), pages_in_doc - 1);
        assert!(
            CopyJob::new(
                1,
                1,
                Selection::pages(pages_in_doc, pages_in_doc + 2),
                pages_in_doc,
                Purpose::Clipboard
            )
            .is_none()
        );
    }

    #[test]
    fn known_pages_are_marked_at_once() {
        let mut doc = DocView::for_test();
        let size = PageSize {
            width: 100.0,
            height: 100.0,
        };
        doc.pages = vec![size; 3];
        doc.text.pages.insert(0, sample("Hello world"));
        doc.text.pages.insert(1, sample(""));
        doc.selection = Some(select((0, 6), (2, 1)));
        assert_eq!(doc.known_selected_rects(), None, "page 3 not read");
        doc.text.pages.insert(2, sample("end"));
        let rects = doc.known_selected_rects().unwrap();
        assert_eq!(rects.len(), 3);
        assert_eq!(rects[0].1.len(), 1);
        assert_eq!(
            (rects[0].1[0].rect.x0, rects[0].1[0].rect.x1),
            (60.0, 110.0)
        );
        // The empty page marks nothing.
        let marks = markups(rects, MarkupKind::Underline, [0; 3]);
        let pages: Vec<usize> = marks.iter().map(|m| m.page).collect();
        assert_eq!(pages, [0, 2]);
    }
}
