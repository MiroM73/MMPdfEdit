//! Text on the pages: the text of the pages, the highlighted selection and hits and Find (the
//! search in the background, next / previous). The mouse selects through the Select Text tool
//! (`tools.rs`); copying the selection is `selection.rs`.
//!
//! The text of a page (characters with boxes) is asked from the worker only for pages that are
//! shown and need it, and kept for a few pages around the current one. A search is one worker job
//! per page, chained: the answer for a page sends the job for the next one, so the view's own jobs
//! are never stuck behind a long search and a new search just changes the id the answers are
//! compared with.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::AtomicUsize;

use crate::app::document::DocView;
use crate::app::window_state::WinId;
use crate::app::*;
use crate::pageview::{PageTransform, Turn};
use crate::pdf::service::CancelToken;
use crate::pdf::text::{Hit, MAX_HITS, Matcher, PageFound, PageText, SearchOptions, Snippet};
use crate::pdf::{DocId, PageSize};
use crate::tools::{Selection, TextPos};

/// How many pages of text are kept per document (the ones nearest to the current page).
const KEEP_TEXT_PAGES: usize = 24;
/// How many pages of a search are with the worker at once. The answers go through the UI, which
/// asks for the next pages once per frame, so the window is also the most pages searched per frame
/// (#50). It can be large: search jobs have the lowest priority.
const FIND_WINDOW: usize = 64;
/// The pages whose text is known, and the ones it was asked for.
#[derive(Default)]
pub(in crate::app) struct TextState {
    pub(in crate::app) pages: HashMap<usize, PageText>,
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
    /// What is searched for (`None` = no search yet).
    pub matcher: Option<Arc<Matcher>>,
    /// The window whose find bar the search is of (#130). A search in all documents or in a folder
    /// also searches documents of other windows.
    pub by: WinId,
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
    /// The hits the worker has built for the search, shared with its jobs.
    claimed: Arc<AtomicUsize>,
    /// How many more hits fit under [`MAX_HITS`].
    room: usize,
    /// There are more hits than the limit: the search stopped there.
    pub limited: bool,
    /// Pages that were searched only in part.
    pub cut_pages: usize,
}

impl FindState {
    /// Whether the hits go when the window `me` stops searching: those of its own documents
    /// (`window` is the one the document is in), and those it found elsewhere.
    fn ends_with(&self, me: WinId, window: WinId) -> bool {
        window == me || (self.matcher.is_some() && self.by == me)
    }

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
        self.search != 0
            && self
                .matcher
                .as_ref()
                .is_some_and(|m| m.query() == query && m.options() == options)
    }
}

impl FindState {
    /// A search that starts at page `started_at`. `kept` are the hits the same search already
    /// has in other documents (they count against [`MAX_HITS`]).
    pub fn new(search: u64, matcher: Arc<Matcher>, started_at: usize, kept: usize) -> Self {
        Self {
            search,
            matcher: Some(matcher),
            started_at,
            running: true,
            claimed: Arc::new(AtomicUsize::new(kept)),
            room: MAX_HITS.saturating_sub(kept),
            ..Self::default()
        }
    }

    /// Sends the job for the next page of the search (pages in order from where it started).
    fn send_next(&mut self, doc: DocId, pages: usize, pdf: &crate::pdf::service::PdfService) {
        let Some(matcher) = &self.matcher else { return };
        let page = (self.started_at + self.sent) % pages;
        self.sent += 1;
        let (matcher, claimed) = (matcher.clone(), self.claimed.clone());
        self.tokens
            .push_back(pdf.find(doc, page, self.search, matcher, claimed));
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
        found: PageFound,
        pdf: &crate::pdf::service::PdfService,
    ) {
        if self.limited {
            return; // it was already on its way when the search stopped
        }
        self.keep(page, found);
        if self.limited {
            self.cancel();
            self.running = false;
            self.want = None;
            return;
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

    /// Keeps the hits of a page, as many as there is room for.
    fn keep(&mut self, page: usize, found: PageFound) {
        let PageFound { mut found, cut } = found;
        self.cut_pages += usize::from(cut);
        if found.len() > self.room {
            found.truncate(self.room);
            self.limited = true;
        }
        self.room -= found.len();
        if !found.is_empty() {
            let (hits, snippets) = found.into_iter().map(|f| (f.hit, f.snippet)).unzip();
            self.hits.insert(page, hits);
            self.snippets.insert(page, snippets);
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

/// Where a page is on the screen: page index, its (turned, #113) box and screen points per PDF
/// point. Every page <-> screen mapping of the viewer goes through [`PageTransform`]; nothing adds
/// page coordinates to `rect.min` itself, or a turned view would be missed.
pub(in crate::app) struct PageOnScreen {
    pub page: usize,
    pub rect: egui::Rect,
    pub scale: f32,
    transform: PageTransform,
}

impl PageOnScreen {
    /// `rect`: the turned box on the screen; `size`: the page upright.
    pub fn new(page: usize, rect: egui::Rect, size: PageSize, turn: Turn) -> Self {
        let scale = rect.width() / turn.turned(size).width.max(1.0);
        Self {
            page,
            rect,
            scale,
            transform: PageTransform::new(size, turn, scale, rect.min),
        }
    }

    /// How the view is turned (#113).
    pub fn turn(&self) -> Turn {
        self.transform.turn
    }

    /// The view is turned (text is not typed then, #113).
    pub fn turned(&self) -> bool {
        self.transform.turn != Turn::R0
    }

    pub fn to_page(&self, pos: egui::Pos2) -> (f32, f32) {
        self.transform.to_page(pos)
    }

    /// A point of the page on the screen.
    pub fn point_to_screen(&self, x: f32, y: f32) -> egui::Pos2 {
        self.transform.to_screen(x, y)
    }

    /// A rectangle of the page on the screen.
    pub fn to_screen(&self, r: &crate::pdf::text::TextRect) -> egui::Rect {
        self.transform.rect_to_screen(r)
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
    // Added to: the viewer empties it once a frame, before the views (#114: two of them).
    doc.text.shown.extend(pages.iter().map(|p| p.page));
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
        if let Some((from, to)) = doc.selection.and_then(|s| s.range_on(p.page)) {
            for r in text.line_rects(from, to) {
                painter.rect_filled(p.to_screen(&r), 0.0, SELECTION_COLOR);
            }
        }
    }
}

impl DocView {
    /// What the mouse tool works with: the known page texts, the selection, the caret, the text
    /// annotations, the page sizes and the comments the Comments pane read from the file.
    #[allow(clippy::type_complexity)] // six fields of one struct, borrowed apart
    pub fn tool_state(
        &mut self,
    ) -> (
        &HashMap<usize, PageText>,
        &mut Option<Selection>,
        &mut Option<TextPos>,
        &mut crate::editing::DocEdit,
        &[crate::pdf::PageSize],
        Option<&crate::pdf::edit::Listing>,
    ) {
        // Only without a session: its keys are the ones that count then.
        let listed = match &self.pane.comments {
            crate::panes::CommentList::Loaded(listing)
                if self.edit.phase != crate::editing::Phase::Ready =>
            {
                Some(listing)
            }
            _ => None,
        };
        (
            &self.text.pages,
            &mut self.selection,
            &mut self.caret,
            &mut self.edit,
            &self.pages,
            listed,
        )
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
            let was_form = crate::tools::form_design::is_form_tool(&self.cfg.tool);
            let is_form = crate::tools::form_design::is_form_tool(id);
            self.cfg.tool = id.to_owned();
            self.cfg_dirty = true;
            let is_shape = ShapeKind::from_id(id).is_some();
            // The tool is the one of every window.
            for doc in self.shown_docs() {
                // The Delete key of a form tool belongs to the fields: no comment stays picked, and
                // the fields are let go when the mode ends (#122).
                if is_form {
                    doc.edit.pick(None);
                } else if was_form {
                    doc.edit.form_clear();
                }
                // A shape tool starts with nothing picked: its bar is for what it draws next, not
                // for the shape drawn before (#97).
                if is_shape {
                    doc.edit.pick(None);
                }
            }
        }
    }

    /// Ctrl+F: shows the find bar with the focus in the box.
    pub(in crate::app) fn open_find(&mut self) {
        self.win.find_open = true;
        self.win.find_focus = true;
    }

    pub(in crate::app) fn close_find(&mut self) {
        self.win.find_open = false;
        self.stop_find();
    }

    /// The options of the find bar.
    pub(in crate::app) fn find_options(&self) -> SearchOptions {
        SearchOptions {
            match_case: self.cfg.find_match_case,
            whole_words: self.cfg.find_whole_words,
            regex: self.cfg.find_regex,
        }
    }

    /// The text of the find box as it is searched for: a regular expression is taken as typed.
    pub(in crate::app) fn find_query(&self) -> &str {
        if self.cfg.find_regex {
            &self.win.find_input
        } else {
            self.win.find_input.trim()
        }
    }

    /// The matcher of the find box and its options, compiled again only when they changed. The
    /// error is the message of an invalid regular expression.
    pub(in crate::app) fn find_matcher(&mut self) -> Result<Arc<Matcher>, String> {
        let options = self.find_options();
        let query = self.find_query();
        if let Some((q, o, result)) = &self.win.find_compiled
            && q == query
            && *o == options
        {
            return result.clone();
        }
        let query = query.to_owned();
        let result = Matcher::new(&query, options)
            .map(Arc::new)
            .map_err(|e| e.to_string());
        self.win.find_compiled = Some((query, options, result.clone()));
        result
    }

    /// Starts a search for the text of the find box in the active document (at its current page).
    pub(in crate::app) fn start_find(&mut self) {
        self.stop_find();
        if self.find_query().is_empty() || self.doc().is_none() {
            return;
        }
        // An invalid pattern starts nothing; the find bar says what is wrong.
        let Ok(matcher) = self.find_matcher() else {
            return;
        };
        match self.cfg.find_scope {
            FindScope::Document => {
                if let Some(index) = self.active() {
                    self.begin_find(self.win.id, index, matcher, None, 0);
                }
            }
            FindScope::AllOpen => self.start_find_all(matcher),
            // A folder is searched on Enter / the Search button (`start_folder_find`), not on
            // every key.
            FindScope::Folder => {}
        }
    }

    /// Forgets the hits of the documents of the window, and ends the searches of its find bar in all
    /// documents and in a folder with everything they found. What another window searches for
    /// goes on.
    pub(in crate::app) fn stop_find(&mut self) {
        let me = self.win.id;
        let mut cleared = Vec::new();
        // A document that another window shows too keeps what that one found (#130).
        let views: Vec<_> = self.tabs.iter().map(|t| (t.of, t.window)).collect();
        for tab in &mut self.tabs {
            if let Some(doc) = tab.doc.as_mut()
                && doc.find.ends_with(
                    me,
                    match views.contains(&(tab.of, doc.find.by)) {
                        true => doc.find.by,
                        false => tab.window,
                    },
                )
            {
                doc.clear_find();
                cleared.push(doc.id);
            }
        }
        if self.find_all.by == me {
            self.find_all.reset();
        } else {
            for id in cleared {
                self.find_all_closed(id);
            }
        }
        if self.folder_find.by == me {
            self.reset_folder_find();
        }
    }

    /// The window `from` is called `to` now (`take_over`): its searches stay its own.
    pub(in crate::app) fn find_window_renamed(&mut self, from: WinId, to: WinId) {
        let docs = self.tabs.iter_mut().filter_map(|t| t.doc.as_mut());
        let owners = docs
            .map(|d| &mut d.find.by)
            .chain([&mut self.find_all.by, &mut self.folder_find.by]);
        for by in owners.filter(|by| **by == from) {
            *by = to;
        }
    }

    /// Starts the search of the document of tab `index` at page `from` (else its current page);
    /// the answers are chained in `found_received`. `by` is the window it is of, `kept` as in
    /// `FindState::new`. Returns false when there is nothing to search.
    pub(in crate::app) fn begin_find(
        &mut self,
        by: WinId,
        index: usize,
        matcher: Arc<Matcher>,
        from: Option<usize>,
        kept: usize,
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
        doc.find = FindState::new(id, matcher, from.unwrap_or(doc.view.current), kept);
        doc.find.by = by;
        doc.find.fill_window(doc.id, doc.pages.len(), &self.pdf);
        true
    }

    /// F3 / Shift+F3 and the buttons of the bar: the next or the previous hit. Without a search
    /// for the current text the search is started (the first hit is shown when it arrives).
    pub(in crate::app) fn find_step(&mut self, forward: bool) {
        if !self.win.find_open {
            self.open_find();
            return;
        }
        let (query, options) = (self.find_query().to_owned(), self.find_options());
        let stale = self.cfg.find_scope != FindScope::Folder
            && self
                .doc()
                .is_some_and(|d| !query.is_empty() && !d.find.is_for(&query, options));
        if stale {
            self.start_find();
            return;
        }
        let window = self.win.id;
        if let Some(doc) = self.doc_mut()
            && let Some(at) = doc.find.step(forward)
        {
            doc.show_hit(at);
            doc.reveal_in = Some(window);
        }
    }

    /// An answer of the search: remember the hits, show the first one, ask for the next page.
    pub(in crate::app) fn found_received(
        &mut self,
        doc_id: DocId,
        page: usize,
        search: u64,
        result: Result<PageFound, PdfError>,
    ) {
        let Some(by) = self.doc_by_id(doc_id).map(|d| d.find.by) else {
            return;
        };
        // Only the document shown in the window that searches jumps to its first hit; the others of
        // a search in all documents just collect theirs (the view would move behind the user's
        // back).
        let shown = self.shows(by, doc_id);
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
                doc.reveal_in = Some(by);
            } else if doc.find.current.is_none() && doc.find.want.is_none() && shown {
                doc.show_hit((page, 0));
                doc.reveal_in = Some(by);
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
            // Near either view of a split document (#114).
            let currents: Vec<usize> = doc.views().map(|v| v.current).collect();
            let mut keep: Vec<usize> = doc.text.pages.keys().copied().collect();
            keep.sort_by_key(|p| currents.iter().map(|c| p.abs_diff(*c)).min());
            keep.truncate(KEEP_TEXT_PAGES / 2);
            let shown = &doc.text.shown;
            doc.text
                .pages
                .retain(|p, _| keep.contains(p) || shown.contains(p) || *p == page);
        }
    }
}

impl TextState {
    /// A new frame: the views will say again which pages they show (`text_layer`).
    pub(in crate::app) fn clear_shown(&mut self) {
        self.shown.clear();
    }

    /// The pages were renumbered (#16): `page` gives the new number of a page, `None` drops its
    /// text. What was asked for is forgotten (the answers name the old numbers).
    pub(in crate::app) fn renumber(&mut self, page: impl Fn(usize) -> Option<usize>) {
        let old = std::mem::take(&mut self.pages);
        self.pages = old
            .into_iter()
            .filter_map(|(at, text)| Some((page(at)?, text)))
            .collect();
        self.pending.clear();
        self.shown.clear();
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
            self.reveal_in = None;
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
    fn a_search_keeps_hits_up_to_the_limit() {
        let page = |n: usize, cut| PageFound {
            found: (0..n)
                .map(|i| crate::pdf::text::Found {
                    hit: Hit { start: i, len: 1 },
                    snippet: Snippet::default(),
                })
                .collect(),
            cut,
        };
        let matcher = Arc::new(Matcher::new("a", SearchOptions::default()).unwrap());
        // Another document of the search has all but three hits of the limit.
        let mut f = FindState::new(1, matcher, 0, MAX_HITS - 3);
        f.keep(0, page(2, true));
        f.keep(1, page(1, false));
        assert!(!f.limited, "exactly the limit is not over it");
        assert_eq!((f.total(), f.cut_pages), (3, 1));
        f.keep(2, page(1, false));
        assert!(f.limited);
        assert_eq!(f.total(), 3);
        assert!(!f.hits.contains_key(&2) && !f.snippets.contains_key(&2));
    }

    #[test]
    fn a_window_ends_only_its_own_searches() {
        let [me, other] = [WinId(1), WinId(2)];
        let mut f = FindState::default();
        assert!(f.ends_with(me, me));
        assert!(!f.ends_with(WinId::ROOT, other), "nothing was searched");
        f.matcher = Matcher::new("a", SearchOptions::default())
            .ok()
            .map(Arc::new);
        f.by = other;
        assert!(!f.ends_with(me, other), "the search of the other window");
        assert!(f.ends_with(me, me), "its own document, whoever searched it");
        f.by = me;
        assert!(f.ends_with(me, other), "found by a search in all documents");
    }

    #[test]
    fn a_search_is_recognised_by_its_query_and_options() {
        let mut f = FindState::default();
        assert!(!f.is_for("a", SearchOptions::default()), "no search yet");
        f.search = 3;
        f.matcher = Matcher::new("a", SearchOptions::default())
            .ok()
            .map(Arc::new);
        assert!(f.is_for("a", SearchOptions::default()));
        assert!(!f.is_for("b", SearchOptions::default()));
        for (match_case, whole_words, regex) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let options = SearchOptions {
                match_case,
                whole_words,
                regex,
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
}
