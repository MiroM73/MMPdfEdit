//! Text on the pages: the text of the pages, the highlighted selection and hits, Ctrl+C and Find
//! (the search in the background, next / previous). The mouse selects through the Select Text tool
//! (`tools.rs`).
//!
//! The text of a page (characters with boxes) is asked from the worker only for pages that are
//! shown and need it, and kept for a few pages around the current one. A search is one worker job
//! per page, chained: the answer for a page sends the job for the next one, so the view's own jobs
//! are never stuck behind a long search and a new search just changes the id the answers are
//! compared with.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::app::document::DocView;
use crate::app::*;
use crate::pdf::service::CancelToken;
use crate::pdf::text::{Found, Hit, PageText, SearchOptions, Snippet};
use crate::pdf::{DocId, PageSize};
use crate::tools::{self, Selection};

/// How many pages of text are kept per document (the ones nearest to the current page).
const KEEP_TEXT_PAGES: usize = 24;
/// How many pages of a search are with the worker at once: the answers go through the UI, so
/// one at a time would limit the speed to a page per frame.
const FIND_WINDOW: usize = 4;
/// The pages whose text is known, and the ones it was asked for.
#[derive(Default)]
pub(in crate::app) struct TextState {
    pages: HashMap<usize, PageText>,
    pending: HashSet<usize>,
    /// The pages in view in the last frame: their text is never dropped (else it would be asked
    /// for again and again).
    shown: HashSet<usize>,
}

/// Bring this hit into view (the page text is needed for its position, so it may wait).
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct Reveal {
    pub page: usize,
    pub start: usize,
}

/// The search of one document.
#[derive(Default)]
pub(in crate::app) struct FindState {
    /// Id of the search the answers belong to (0 = none yet).
    pub search: u64,
    pub query: String,
    pub options: SearchOptions,
    /// The search starts at the current page; `sent` pages were asked for so far.
    started_at: usize,
    sent: usize,
    answered: usize,
    pub running: bool,
    /// Hits by page, in page order.
    pub hits: BTreeMap<usize, Vec<Hit>>,
    /// The text around every hit (same shape as `hits`), for the results list.
    pub snippets: BTreeMap<usize, Vec<Snippet>>,
    /// The hit the view is at: page and index in that page's list.
    pub current: Option<(usize, usize)>,
    /// Show the hit starting at this char of this page when it arrives (a click in the results of
    /// a folder search); until then no other hit is revealed.
    pub want: Option<(usize, usize)>,
    /// The jobs sent (the oldest ones are long done); all are cancelled with the search.
    tokens: VecDeque<CancelToken>,
}

impl FindState {
    pub fn total(&self) -> usize {
        self.hits.values().map(Vec::len).sum()
    }

    /// The 1-based number of the current hit among all hits found so far.
    pub fn current_number(&self) -> usize {
        let Some((page, index)) = self.current else {
            return 0;
        };
        let before: usize = self.hits.range(..page).map(|(_, v)| v.len()).sum();
        before + index + 1
    }

    /// The hit after (or before) the current one, wrapping around the document.
    fn step(&self, forward: bool) -> Option<(usize, usize)> {
        let all: Vec<(usize, usize)> = self
            .hits
            .iter()
            .flat_map(|(p, v)| (0..v.len()).map(move |i| (*p, i)))
            .collect();
        if all.is_empty() {
            return None;
        }
        let Some(pos) = self.current.and_then(|c| all.iter().position(|x| *x == c)) else {
            return Some(if forward { all[0] } else { all[all.len() - 1] });
        };
        let next = if forward {
            (pos + 1) % all.len()
        } else {
            (pos + all.len() - 1) % all.len()
        };
        Some(all[next])
    }

    fn hit(&self, at: (usize, usize)) -> Option<Hit> {
        self.hits.get(&at.0).and_then(|v| v.get(at.1)).copied()
    }

    /// A search that has the query, the options and the hits of `query` for these hits.
    pub fn is_for(&self, query: &str, options: SearchOptions) -> bool {
        self.search != 0 && self.query == query && self.options == options
    }
}

impl FindState {
    /// A search that starts at page `started_at`.
    pub fn new(search: u64, query: String, options: SearchOptions, started_at: usize) -> Self {
        Self {
            search,
            query,
            options,
            started_at,
            running: true,
            ..Self::default()
        }
    }

    /// Sends the job for the next page of the search (pages in order from where it started).
    fn send_next(&mut self, doc: DocId, pages: usize, pdf: &crate::pdf::service::PdfService) {
        let page = (self.started_at + self.sent) % pages;
        self.sent += 1;
        self.tokens
            .push_back(pdf.find(doc, page, self.search, self.query.clone(), self.options));
        if self.tokens.len() > 4 * FIND_WINDOW {
            self.tokens.pop_front();
        }
    }

    /// Fills the window of jobs with the worker (the start of a search).
    pub fn fill_window(&mut self, doc: DocId, pages: usize, pdf: &crate::pdf::service::PdfService) {
        while self.sent < FIND_WINDOW.min(pages) {
            self.send_next(doc, pages, pdf);
        }
    }

    /// An answer for `page`: keeps its hits, asks for the next page, updates `running`.
    pub fn answer(
        &mut self,
        doc: DocId,
        pages: usize,
        page: usize,
        found: Vec<Found>,
        pdf: &crate::pdf::service::PdfService,
    ) {
        if !found.is_empty() {
            let (hits, snippets) = found.into_iter().map(|f| (f.hit, f.snippet)).unzip();
            self.hits.insert(page, hits);
            self.snippets.insert(page, snippets);
        }
        self.answered += 1;
        if self.sent < pages {
            self.send_next(doc, pages, pdf);
        }
        self.running = self.answered < pages;
        if !self.running {
            self.want = None;
        }
    }

    pub fn cancel(&mut self) {
        for token in self.tokens.drain(..) {
            token.cancel();
        }
    }
}

/// Asks the worker for the text of a page unless it is known or already asked for.
pub(in crate::app) fn want_text(
    doc: &mut DocView,
    pdf: &crate::pdf::service::PdfService,
    page: usize,
) {
    if !doc.text.pages.contains_key(&page) && doc.text.pending.insert(page) {
        pdf.page_text(doc.id, page);
    }
}

/// Where a page is on the screen: page index, its rectangle and screen points per PDF point.
pub(in crate::app) struct PageOnScreen {
    pub page: usize,
    pub rect: egui::Rect,
    pub scale: f32,
}

impl PageOnScreen {
    pub fn new(page: usize, rect: egui::Rect, size: PageSize) -> Self {
        Self {
            page,
            rect,
            scale: rect.width() / size.width.max(1.0),
        }
    }

    pub fn to_page(&self, pos: egui::Pos2) -> (f32, f32) {
        let v = (pos - self.rect.min) / self.scale;
        (v.x, v.y)
    }

    fn to_screen(&self, r: &crate::pdf::text::TextRect) -> egui::Rect {
        egui::Rect::from_min_max(
            self.rect.min + egui::vec2(r.x0, r.y0) * self.scale,
            self.rect.min + egui::vec2(r.x1, r.y1) * self.scale,
        )
    }
}

const SELECTION_COLOR: egui::Color32 = egui::Color32::from_rgba_unmultiplied_const(40, 90, 200, 90);
const HIT_COLOR: egui::Color32 = egui::Color32::from_rgba_unmultiplied_const(255, 200, 0, 110);
const CURRENT_HIT_COLOR: egui::Color32 =
    egui::Color32::from_rgba_unmultiplied_const(255, 120, 0, 170);

/// What is painted over the pages for the document: the hits and the selection. `pages` are the
/// pages in view; `uses_text` = the active tool needs their text.
pub(in crate::app) fn text_layer(
    doc: &mut DocView,
    ui: &egui::Ui,
    pages: &[PageOnScreen],
    uses_text: bool,
    pdf: &crate::pdf::service::PdfService,
) {
    doc.text.shown = pages.iter().map(|p| p.page).collect();
    for p in pages {
        let hits = doc.find.hits.contains_key(&p.page);
        if hits || uses_text {
            want_text(doc, pdf, p.page);
        }
    }
    let painter = ui.painter();
    for p in pages {
        let Some(text) = doc.text.pages.get(&p.page) else {
            continue;
        };
        if let Some(hits) = doc.find.hits.get(&p.page) {
            for (i, hit) in hits.iter().enumerate() {
                let color = if doc.find.current == Some((p.page, i)) {
                    CURRENT_HIT_COLOR
                } else {
                    HIT_COLOR
                };
                for r in text.line_rects(hit.start, hit.start + hit.len.saturating_sub(1)) {
                    painter.rect_filled(p.to_screen(&r), 1.0, color);
                }
            }
        }
        if let Some(sel) = doc.selection.filter(|s| s.page == p.page) {
            for r in text.line_rects(sel.anchor, sel.head) {
                painter.rect_filled(p.to_screen(&r), 0.0, SELECTION_COLOR);
            }
        }
    }
}

impl DocView {
    /// The selected text, if any.
    pub fn selected_text(&self) -> Option<String> {
        tools::selected_text(&self.text.pages, self.selection)
    }

    /// What the mouse tool works with: the known page texts and the selection.
    pub fn tool_state(&mut self) -> (&HashMap<usize, PageText>, &mut Option<Selection>) {
        (&self.text.pages, &mut self.selection)
    }

    /// The page text of the hit to reveal is known: the position to scroll to (points on the page).
    pub fn take_reveal(&mut self) -> Option<(usize, f32, f32)> {
        let reveal = self.reveal?;
        let text = self.text.pages.get(&reveal.page)?;
        self.reveal = None;
        let first = text
            .line_rects(reveal.start, reveal.start)
            .first()
            .copied()
            .unwrap_or_default();
        Some((reveal.page, first.x0, first.y0))
    }
}

impl App {
    pub(in crate::app) fn set_tool(&mut self, id: &str) {
        if self.cfg.tool != id {
            self.cfg.tool = id.to_owned();
            self.cfg_dirty = true;
        }
    }

    /// Ctrl+F: shows the find bar with the focus in the box.
    pub(in crate::app) fn open_find(&mut self) {
        self.find_open = true;
        self.find_focus = true;
    }

    pub(in crate::app) fn close_find(&mut self) {
        self.find_open = false;
        self.stop_find_everywhere();
    }

    /// The options of the find bar.
    pub(in crate::app) fn find_options(&self) -> SearchOptions {
        SearchOptions {
            match_case: self.cfg.find_match_case,
            whole_words: self.cfg.find_whole_words,
        }
    }

    /// Starts a search for the text of the find box in the active document (at its current page).
    pub(in crate::app) fn start_find(&mut self) {
        self.stop_find_everywhere();
        let options = self.find_options();
        let query = self.find_input.trim().to_owned();
        if query.is_empty() || self.doc().is_none() {
            return;
        }
        match self.cfg.find_scope {
            FindScope::Document => {
                self.begin_find(self.active, query, options);
            }
            FindScope::AllOpen => self.start_find_all(options),
            // A folder is searched on Enter / the Search button (`start_folder_find`), not on
            // every key.
            FindScope::Folder => {}
        }
    }

    /// Forgets the hits of every document and ends the search in all documents.
    pub(in crate::app) fn stop_find_everywhere(&mut self) {
        for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
            doc.clear_find();
        }
        self.find_all.reset();
        self.reset_folder_find();
    }

    /// Starts the search of the document of tab `index` at its current page (the answers are
    /// chained in `found_received`). Returns false when there is nothing to search.
    pub(in crate::app) fn begin_find(
        &mut self,
        index: usize,
        query: String,
        options: SearchOptions,
    ) -> bool {
        self.next_search += 1;
        let id = self.next_search;
        let Some(doc) = self.tabs.get_mut(index).and_then(|t| t.doc.as_mut()) else {
            return false;
        };
        doc.clear_find();
        if doc.pages.is_empty() {
            return false;
        }
        doc.find = FindState::new(id, query, options, doc.current);
        doc.find.fill_window(doc.id, doc.pages.len(), &self.pdf);
        true
    }

    /// F3 / Shift+F3 and the buttons of the bar: the next or the previous hit. Without a search
    /// for the current text the search is started (the first hit is shown when it arrives).
    pub(in crate::app) fn find_step(&mut self, forward: bool) {
        if !self.find_open {
            self.open_find();
            return;
        }
        let (query, options) = (self.find_input.trim().to_owned(), self.find_options());
        let stale = self.cfg.find_scope != FindScope::Folder
            && self
                .doc()
                .is_some_and(|d| !query.is_empty() && !d.find.is_for(&query, options));
        if stale {
            self.start_find();
            return;
        }
        if let Some(doc) = self.doc_mut()
            && let Some(at) = doc.find.step(forward)
        {
            doc.show_hit(at);
        }
    }

    /// An answer of the search: remember the hits, show the first one, ask for the next page.
    pub(in crate::app) fn found_received(
        &mut self,
        doc_id: DocId,
        page: usize,
        search: u64,
        result: Result<Vec<Found>, PdfError>,
    ) {
        // Only the shown document jumps to its first hit; the others of a search in all
        // documents just collect theirs (the view would move behind the user's back).
        let active_id = self.doc().map(|d| d.id);
        let Some(doc) = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == doc_id)
        else {
            return;
        };
        if doc.find.search != search {
            return; // an answer of an older search
        }
        // A page that could not be read is skipped; the search goes on.
        let want = doc.find.want;
        let wanted_here = want.is_some_and(|(p, _)| p == page);
        doc.find.answer(
            doc_id,
            doc.pages.len(),
            page,
            result.unwrap_or_default(),
            &self.pdf,
        );
        if let Some(hits) = doc.find.hits.get(&page) {
            if let Some((_, start)) = want.filter(|_| wanted_here) {
                let i = hits.iter().position(|h| h.start == start).unwrap_or(0);
                doc.find.want = None;
                doc.show_hit((page, i));
            } else if doc.find.current.is_none()
                && doc.find.want.is_none()
                && active_id == Some(doc_id)
            {
                doc.show_hit((page, 0));
            }
        }
        if !doc.find.running {
            self.find_all_finished(doc_id);
        }
    }

    pub(in crate::app) fn text_received(
        &mut self,
        doc_id: DocId,
        page: usize,
        result: Result<PageText, PdfError>,
    ) {
        let Some(doc) = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == doc_id)
        else {
            return;
        };
        doc.text.pending.remove(&page);
        // A page without readable text counts as a page without text.
        doc.text.pages.insert(page, result.unwrap_or_default());
        if doc.text.pages.len() > KEEP_TEXT_PAGES {
            let current = doc.current;
            let mut keep: Vec<usize> = doc.text.pages.keys().copied().collect();
            keep.sort_by_key(|p| p.abs_diff(current));
            keep.truncate(KEEP_TEXT_PAGES / 2);
            let shown = &doc.text.shown;
            doc.text
                .pages
                .retain(|p, _| keep.contains(p) || shown.contains(p) || *p == page);
        }
    }

    /// Ctrl+C with a tool that works with text (Select Text): the selection goes to the clipboard.
    pub(in crate::app) fn copy_selection(&mut self, ctx: &egui::Context) {
        let uses_text = tools::find(&mut self.tools, &self.cfg.tool).uses_text();
        if !uses_text || ctx.text_edit_focused() {
            return;
        }
        let copy = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        if copy && let Some(text) = self.doc().and_then(DocView::selected_text) {
            let count = text.chars().count();
            ctx.copy_text(text);
            self.info(t!("status.copied", count = count));
        }
    }
}

impl DocView {
    /// Forgets the hits of the last search (and stops it).
    pub fn clear_find(&mut self) {
        self.find.cancel();
        self.find = FindState::default();
    }

    pub(in crate::app) fn show_hit(&mut self, at: (usize, usize)) {
        if let Some(hit) = self.find.hit(at) {
            self.find.current = Some(at);
            self.reveal = Some(Reveal {
                page: at.0,
                start: hit.start,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::text::sample;

    fn state(hits: &[(usize, usize)]) -> FindState {
        let mut f = FindState::default();
        for (page, count) in hits {
            f.hits.insert(
                *page,
                (0..*count).map(|i| Hit { start: i, len: 1 }).collect(),
            );
        }
        f
    }

    #[test]
    fn stepping_goes_through_the_pages_and_wraps() {
        let mut f = state(&[(1, 2), (4, 1)]);
        assert_eq!(f.total(), 3);
        assert_eq!(f.step(true), Some((1, 0)), "no current hit: the first");
        assert_eq!(f.step(false), Some((4, 0)), "no current hit: the last");
        f.current = Some((1, 1));
        assert_eq!(f.current_number(), 2);
        assert_eq!(f.step(true), Some((4, 0)));
        f.current = Some((4, 0));
        assert_eq!(f.current_number(), 3);
        assert_eq!(f.step(true), Some((1, 0)), "wraps to the start");
        f.current = Some((1, 0));
        assert_eq!(f.step(false), Some((4, 0)), "wraps to the end");
        assert_eq!(FindState::default().step(true), None);
    }

    #[test]
    fn a_search_is_recognised_by_its_query_and_options() {
        let mut f = FindState::default();
        assert!(!f.is_for("a", SearchOptions::default()), "no search yet");
        f.search = 3;
        f.query = "a".into();
        assert!(f.is_for("a", SearchOptions::default()));
        assert!(!f.is_for("b", SearchOptions::default()));
        for (match_case, whole_words) in [(true, false), (false, true)] {
            let options = SearchOptions {
                match_case,
                whole_words,
            };
            assert!(!f.is_for("a", options));
        }
    }

    #[test]
    fn reveal_waits_for_the_page_text() {
        let mut doc = DocView::for_test();
        doc.reveal = Some(Reveal { page: 2, start: 3 });
        assert!(doc.take_reveal().is_none(), "no text yet");
        assert!(doc.reveal.is_some(), "kept until the text arrives");
        doc.text.pages.insert(2, sample("abcdef"));
        assert_eq!(doc.take_reveal(), Some((2, 30.0, 0.0)));
        assert!(doc.reveal.is_none());
    }

    #[test]
    fn copied_text_is_the_selection() {
        let mut doc = DocView::for_test();
        doc.text.pages.insert(0, sample("Hello world"));
        assert_eq!(doc.selected_text(), None);
        doc.selection = Some(Selection {
            page: 0,
            anchor: 6,
            head: 10,
        });
        assert_eq!(doc.selected_text().as_deref(), Some("world"));
        doc.selection = Some(Selection {
            page: 0,
            anchor: 4,
            head: 0,
        });
        assert_eq!(doc.selected_text().as_deref(), Some("Hello"));
    }
}
