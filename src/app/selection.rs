//! The selected text: Select All / Select Page and copying it to the clipboard (Ctrl+C and the
//! menu of the Select Text tool). The mouse selects in `tools.rs`, the highlight is drawn by
//! `search::text_layer`.
//!
//! A selection may span any number of pages, while the UI keeps the text of a few pages only. When
//! all selected pages are known the text is copied at once; otherwise a [`CopyJob`] asks the worker
//! page by page (a few at a time, so rendering is never stuck behind a long copy) and the clipboard
//! is filled when the last page arrives.

use std::collections::BTreeMap;

use crate::app::document::DocView;
use crate::app::*;
use crate::pdf::DocId;
use crate::pdf::service::{CancelToken, PdfService};
use crate::pdf::text::join_pages;
use crate::tools::{self, Selection};

/// How many pages of a copy are with the worker at once. The answers go through the UI, so this is
/// also the number of pages per frame; reading a page is cheap and visible tiles overtake it.
const COPY_WINDOW: usize = 16;

/// A copy that waits for the text of its pages.
pub(in crate::app) struct CopyJob {
    id: u64,
    doc: DocId,
    selection: Selection,
    /// The first and the last page of the copy.
    first: usize,
    last: usize,
    /// The next page to ask for.
    next: usize,
    parts: BTreeMap<usize, String>,
    /// Pages the engine could not read.
    failed: usize,
    tokens: Vec<CancelToken>,
}

impl CopyJob {
    /// A copy of `selection` in a document of `pages` pages; `None` if no such page is selected.
    fn new(id: u64, doc: DocId, selection: Selection, pages: usize) -> Option<Self> {
        let (first, last) = page_span(selection, pages)?;
        Some(Self {
            id,
            doc,
            selection,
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

    /// The text of a page arrived. Returns the whole text when it was the last one.
    fn answer(&mut self, page: usize, result: Result<String, PdfError>) -> Option<String> {
        let text = result.unwrap_or_else(|_| {
            self.failed += 1;
            String::new()
        });
        self.parts.insert(page, text);
        (self.parts.len() == self.total())
            .then(|| join_pages(self.parts.values().map(String::as_str)))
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
        let Some(page) = self.doc().map(|d| d.current) else {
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

    /// Ctrl+C with a tool that works with text (Select Text): the selection goes to the clipboard.
    pub(in crate::app) fn copy_selection(&mut self, ctx: &egui::Context) {
        let uses_text = tools::find(&mut self.tools, &self.cfg.tool).uses_text();
        if !uses_text || ctx.text_edit_focused() {
            return;
        }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            self.start_copy(ctx);
        }
    }

    /// Copies the selection of the active document: at once, or by a [`CopyJob`] that replaces
    /// the one still running.
    pub(in crate::app) fn start_copy(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc() else {
            return;
        };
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
        if let Some(mut job) = CopyJob::new(self.next_copy, id, selection, pages) {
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
        result: Result<String, PdfError>,
    ) {
        let Some(job) = self
            .copy_job
            .as_mut()
            .filter(|j| j.id == copy && j.doc == doc)
        else {
            return; // an older copy, or its document was closed
        };
        match job.answer(page, result) {
            Some(text) => {
                let failed = job.failed;
                self.copy_job = None;
                self.finish_copy(ctx, text, failed);
            }
            None => {
                job.send(&self.pdf);
                let (done, total) = (job.parts.len(), job.total());
                self.info(t!("status.copying", done = done, total = total));
            }
        }
    }

    /// The document is closed: a copy of it will not be finished.
    pub(in crate::app) fn copy_closed(&mut self, doc: DocId) {
        if let Some(job) = self.copy_job.as_mut().filter(|j| j.doc == doc) {
            job.cancel();
            self.copy_job = None;
            self.status_info = None;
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

    #[test]
    fn a_long_copy_asks_for_a_few_pages_at_a_time() {
        let mut job = CopyJob::new(1, 1, Selection::pages(0, 99), 20).unwrap();
        assert_eq!(job.total(), 20, "not past the end of the document");
        let pages = |w: Vec<(usize, usize, usize)>| w.iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(
            pages(job.take_wanted()),
            (0..COPY_WINDOW).collect::<Vec<_>>()
        );
        assert!(job.take_wanted().is_empty(), "the window is full");
        // The answers may come in any order; the text keeps the order of the pages.
        assert_eq!(job.answer(1, Ok("p1".into())), None);
        assert_eq!(pages(job.take_wanted()), [COPY_WINDOW]);
        assert_eq!(job.answer(0, Ok("p0".into())), None);
        assert_eq!(job.answer(2, Err(PdfError::NoSuchTarget)), None);
        let mut done = None;
        for page in 3..20 {
            job.take_wanted();
            done = job.answer(page, Ok(format!("p{page}")));
        }
        let expected: Vec<String> = (0..20)
            .filter(|p| *p != 2)
            .map(|p| format!("p{p}"))
            .collect();
        assert_eq!(done, Some(expected.join("\r\n")));
        assert_eq!(job.failed, 1);
        assert!(CopyJob::new(1, 1, Selection::pages(20, 22), 20).is_none());
    }
}
