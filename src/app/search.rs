//! Text on the pages: the Select Text tool (selection, copy) and Find (the find bar, the search in
//! the background, the highlighted hits, next / previous).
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

/// How many pages of text are kept per document (the ones nearest to the current page).
const KEEP_TEXT_PAGES: usize = 24;
/// How many pages of a search are with the worker at once: the answers go through the UI, so
/// one at a time would limit the speed to a page per frame.
const FIND_WINDOW: usize = 4;
/// A press this close (points) to a character starts a selection.
const PICK_DISTANCE: f32 = 20.0;

/// A selection of text on one page: characters from `anchor` to `head` (either may be the first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct Selection {
    pub page: usize,
    pub anchor: usize,
    pub head: usize,
}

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

/// Sends the job for the next page of the search (pages in order from where it started).
fn send_next(doc: &mut DocView, pdf: &crate::pdf::service::PdfService) {
    let f = &mut doc.find;
    let page = (f.started_at + f.sent) % doc.pages.len();
    f.sent += 1;
    f.tokens
        .push_back(pdf.find(doc.id, page, f.search, f.query.clone(), f.options));
    if f.tokens.len() > 4 * FIND_WINDOW {
        f.tokens.pop_front();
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

    fn to_page(&self, pos: egui::Pos2) -> (f32, f32) {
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

/// What the select tool does with the pointer this frame, and what is painted over the pages
/// (hits, selection). `pages` are the pages in view.
pub(in crate::app) fn text_layer(
    doc: &mut DocView,
    ui: &egui::Ui,
    response: &egui::Response,
    pages: &[PageOnScreen],
    select_tool: bool,
    pdf: &crate::pdf::service::PdfService,
) -> Option<usize> {
    doc.text.shown = pages.iter().map(|p| p.page).collect();
    for p in pages {
        let hits = doc.find.hits.contains_key(&p.page);
        if hits || select_tool {
            want_text(doc, pdf, p.page);
        }
    }
    let mut copied = None;
    if select_tool {
        pointer(doc, ui, response, pages);
        copied = selection_menu(doc, ui, response, pages);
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
    copied
}

/// The right-click menu of the selected text (more actions can be added here later). Opens only
/// when the click was on the selection. Returns the number of characters copied, if Copy was used.
fn selection_menu(
    doc: &DocView,
    ui: &egui::Ui,
    response: &egui::Response,
    pages: &[PageOnScreen],
) -> Option<usize> {
    let flag = response.id.with("menu_on_selection");
    if response.secondary_clicked() {
        let over = response.interact_pointer_pos().is_some_and(|pos| {
            let Some(sel) = doc.selection else {
                return false;
            };
            let (Some(p), Some(text)) = (
                pages.iter().find(|p| p.page == sel.page),
                doc.text.pages.get(&sel.page),
            ) else {
                return false;
            };
            text.line_rects(sel.anchor, sel.head)
                .iter()
                .any(|r| p.to_screen(r).contains(pos))
        });
        ui.data_mut(|d| d.insert_temp(flag, over));
    }
    let mut copied = None;
    if ui.data(|d| d.get_temp::<bool>(flag)).unwrap_or(false)
        && let Some(text) = doc.selected_text()
    {
        response.context_menu(|ui| {
            if ui.button(t!("menu.copy")).clicked() {
                copied = Some(text.chars().count());
                ui.ctx().copy_text(text);
                ui.close();
            }
        });
    }
    copied
}

fn pointer(doc: &mut DocView, ui: &egui::Ui, response: &egui::Response, pages: &[PageOnScreen]) {
    let hover = response.hover_pos();
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    let under = |pos: egui::Pos2| pages.iter().find(|p| p.rect.contains(pos));
    let pressed = ui.input(|i| i.pointer.primary_pressed());
    if pressed && let Some(pos) = hover {
        doc.selection = under(pos).and_then(|p| {
            let (x, y) = p.to_page(pos);
            let at = doc.text.pages.get(&p.page)?.char_at(x, y, PICK_DISTANCE)?;
            Some(Selection {
                page: p.page,
                anchor: at,
                head: at,
            })
        });
    }
    if response.double_clicked()
        && let Some(sel) = doc.selection
        && let Some(text) = doc.text.pages.get(&sel.page)
    {
        let (a, b) = word_around(text, sel.anchor);
        doc.selection = Some(Selection {
            anchor: a,
            head: b,
            ..sel
        });
        return;
    }
    if response.clicked() {
        // A click without a drag only places the cursor: nothing stays selected.
        doc.selection = None;
    } else if response.dragged()
        && let Some(sel) = doc.selection
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        && let Some(p) = pages.iter().find(|p| p.page == sel.page)
    {
        let (x, y) = p.to_page(pos);
        if let Some(head) = doc
            .text
            .pages
            .get(&sel.page)
            .and_then(|t| t.char_at(x, y, f32::INFINITY))
        {
            doc.selection = Some(Selection { head, ..sel });
        }
    }
}

/// The first and the last character of the word the character `at` is in.
fn word_around(text: &PageText, at: usize) -> (usize, usize) {
    let is_word = |i: usize| text.chars.get(i).is_some_and(|c| !c.ch.is_whitespace());
    let (mut a, mut b) = (at, at);
    while a > 0 && is_word(a - 1) {
        a -= 1;
    }
    while is_word(b + 1) {
        b += 1;
    }
    (a, b)
}

impl DocView {
    /// The selected text, if any.
    pub fn selected_text(&self) -> Option<String> {
        let sel = self.selection?;
        let text = self
            .text
            .pages
            .get(&sel.page)?
            .text_between(sel.anchor, sel.head);
        (!text.is_empty()).then_some(text)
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
    pub(in crate::app) fn select_tool_active(&self) -> bool {
        self.cfg.tool == "select_text"
    }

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

    /// Starts a search for the text of the find box in the active document (at its current page).
    pub(in crate::app) fn start_find(&mut self) {
        self.stop_find_everywhere();
        let options = SearchOptions {
            match_case: self.cfg.find_match_case,
        };
        let query = self.find_input.trim().to_owned();
        if query.is_empty() || self.doc().is_none() {
            return;
        }
        if self.cfg.find_all_documents {
            self.start_find_all(options);
        } else {
            self.begin_find(self.active, query, options);
        }
    }

    /// Forgets the hits of every document and ends the search in all documents.
    pub(in crate::app) fn stop_find_everywhere(&mut self) {
        for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
            doc.clear_find();
        }
        self.find_all.reset();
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
        doc.find = FindState {
            search: id,
            query,
            options,
            started_at: doc.current,
            running: true,
            ..FindState::default()
        };
        while doc.find.sent < FIND_WINDOW.min(doc.pages.len()) {
            send_next(doc, &self.pdf);
        }
        true
    }

    /// F3 / Shift+F3 and the buttons of the bar: the next or the previous hit. Without a search
    /// for the current text the search is started (the first hit is shown when it arrives).
    pub(in crate::app) fn find_step(&mut self, forward: bool) {
        if !self.find_open {
            self.open_find();
            return;
        }
        let (query, case) = (self.find_input.trim().to_owned(), self.cfg.find_match_case);
        let options = SearchOptions { match_case: case };
        let stale = self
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
        if let Ok(found) = result
            && !found.is_empty()
        {
            let (hits, snippets) = found.into_iter().map(|f| (f.hit, f.snippet)).unzip();
            doc.find.hits.insert(page, hits);
            doc.find.snippets.insert(page, snippets);
            if doc.find.current.is_none() && active_id == Some(doc_id) {
                doc.show_hit((page, 0));
            }
        }
        doc.find.answered += 1;
        if doc.find.sent < doc.pages.len() {
            send_next(doc, &self.pdf);
        }
        doc.find.running = doc.find.answered < doc.pages.len();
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

    /// Ctrl+C with the Select Text tool: the selected text goes to the clipboard.
    pub(in crate::app) fn copy_selection(&mut self, ctx: &egui::Context) {
        if !self.select_tool_active() || ctx.text_edit_focused() {
            return;
        }
        let copy = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        if copy && let Some(text) = self.doc().and_then(DocView::selected_text) {
            let count = text.chars().count();
            ctx.copy_text(text);
            self.info(t!("status.copied", count = count));
        }
    }

    /// The find bar under the tabs.
    pub(in crate::app) fn find_bar(&mut self, ui: &mut egui::Ui) {
        let mut restart = false;
        let mut step = None;
        let mut close = false;
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(&mut self.find_input)
                .hint_text(t!("find.placeholder"))
                .desired_width(220.0);
            let response = ui.add(field);
            if std::mem::take(&mut self.find_focus) {
                response.request_focus();
            }
            if response.changed() {
                restart = true;
            }
            if response.has_focus() || response.lost_focus() {
                let (enter, shift, escape) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::Enter),
                        i.modifiers.shift,
                        i.key_pressed(egui::Key::Escape),
                    )
                });
                if enter {
                    step = Some(!shift);
                    response.request_focus();
                }
                close |= escape;
            }
            if ui
                .checkbox(&mut self.cfg.find_match_case, t!("find.match_case"))
                .changed()
            {
                self.cfg_dirty = true;
                restart = true;
            }
            let scope = if self.cfg.find_all_documents {
                t!("find.scope_all")
            } else {
                t!("find.scope_doc")
            };
            egui::ComboBox::from_id_salt("find_scope")
                .selected_text(scope)
                .width(150.0)
                .show_ui(ui, |ui| {
                    for (all, key) in [(false, "find.scope_doc"), (true, "find.scope_all")] {
                        if ui
                            .selectable_value(&mut self.cfg.find_all_documents, all, t!(key))
                            .clicked()
                        {
                            self.cfg_dirty = true;
                            restart = true;
                            if all {
                                self.find_results.open();
                            }
                        }
                    }
                });
            for (forward, icon, key) in [
                (false, "prev_page", "find.prev"),
                (true, "next_page", "find.next"),
            ] {
                let tint = ui.visuals().text_color();
                if let Some(img) = crate::icons::image(icon, 14.0, tint)
                    && ui
                        .add(egui::Button::image(img))
                        .on_hover_text(t!(key))
                        .clicked()
                {
                    step = Some(forward);
                }
            }
            if ui.button(t!("find.results")).clicked() {
                self.find_results.open();
            }
            if self.cfg.find_all_documents && self.find_all.started {
                ui.label(self.find_all_summary());
                if self.find_all.running() {
                    ui.add(egui::Spinner::new().size(14.0));
                }
            } else if let Some(doc) = self.doc() {
                let find = &doc.find;
                let query = self.find_input.trim();
                if find.is_for(
                    query,
                    SearchOptions {
                        match_case: self.cfg.find_match_case,
                    },
                ) {
                    let text = if find.total() == 0 {
                        if find.running {
                            String::new()
                        } else {
                            t!("find.none")
                        }
                    } else if find.running {
                        t!(
                            "find.count_running",
                            current = find.current_number(),
                            total = find.total()
                        )
                    } else {
                        t!(
                            "find.count",
                            current = find.current_number(),
                            total = find.total()
                        )
                    };
                    ui.label(text);
                    if find.running {
                        ui.add(egui::Spinner::new().size(14.0));
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("✕").on_hover_text(t!("find.close")).clicked() {
                    close = true;
                }
            });
        });
        if close {
            self.close_find();
        } else if restart {
            self.start_find();
        } else if let Some(forward) = step {
            self.find_step(forward);
        }
    }
}

impl DocView {
    /// Forgets the hits of the last search (and stops it).
    pub fn clear_find(&mut self) {
        for token in self.find.tokens.drain(..) {
            token.cancel();
        }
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
        assert!(!f.is_for("a", SearchOptions { match_case: true }));
    }

    #[test]
    fn word_selection_stops_at_spaces() {
        let t = sample("ab cde f");
        assert_eq!(word_around(&t, 4), (3, 5));
        assert_eq!(word_around(&t, 0), (0, 1));
        assert_eq!(word_around(&t, 7), (7, 7));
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
