//! View → New Window (#130): one document shown in several main windows, one edit session.
//!
//! Every view is a tab of its own (`DocTab`), with its own view mode, turn and night reading; the
//! views of a document have the same `DocTab::of`. The document itself (`DocView`), and everything
//! that is known of its file, is in exactly one of these tabs and **travels**: the active tab of the
//! current window always has it ([`App::claim_document`], called wherever the current window or its
//! active tab changes). The other tabs are `parked`; what their windows show waits in
//! `DocView::seats`. So the code that works with the active document needs to know nothing of this,
//! and nothing has to be put back afterwards.

use std::collections::HashSet;
use std::ops::Range;

use crate::app::document::DocView;
use crate::app::viewstate::{Split, ViewState};
use crate::app::window_state::{TabKey, WinId, WindowState};
use crate::app::*;
use crate::panes::PaneView;
use crate::pdf::RenderSpec;
use crate::previews;
use crate::view::ZoomMode;

/// What one window shows of a document since its last frame; empty while it shows another tab.
#[derive(Default)]
pub(in crate::app) struct Shown {
    pub wanted: HashSet<RenderSpec>,
    pub in_view: Vec<Range<usize>>,
    pub dark: Dark,
}

/// The view of a tab that does not have the document now.
pub(in crate::app) struct Seat {
    pub key: TabKey,
    pub view: ViewState,
    /// Split View belongs to the window that made it.
    pub split: Option<Split>,
    pub shown: Shown,
    pub pane: PaneView,
}

impl Seat {
    fn new(key: TabKey, view: ViewState) -> Self {
        Self {
            key,
            view,
            split: None,
            shown: Shown::default(),
            pane: PaneView::default(),
        }
    }

    pub fn views_mut(&mut self) -> impl Iterator<Item = &mut ViewState> {
        std::iter::once(&mut self.view).chain(self.split.as_mut().map(|s| &mut s.other))
    }

    pub fn views(&self) -> impl Iterator<Item = &ViewState> {
        std::iter::once(&self.view).chain(self.split.as_ref().map(|s| &s.other))
    }
}

impl DocView {
    fn seat(&self, key: TabKey) -> Option<&Seat> {
        self.seats.iter().find(|s| s.key == key)
    }

    /// The view of the tab `from` goes to its seat, that of the tab `to` leaves its own.
    fn change_view(&mut self, from: TabKey, to: &DocTab) {
        let last = self.pages.len().saturating_sub(1);
        let mut seat = match self.seats.iter().position(|s| s.key == to.key) {
            Some(at) => self.seats.remove(at),
            None => {
                // The document was opened again meanwhile.
                let mut view = ViewState::new(to.start_zoom);
                view.history = crate::pdf::links::History::new(self.view.history.limit());
                view.goto = Some(to.page.min(last));
                view.arriving = true;
                Seat::new(to.key, view)
            }
        };
        seat.key = from;
        std::mem::swap(&mut self.view, &mut seat.view);
        std::mem::swap(&mut self.split, &mut seat.split);
        std::mem::swap(&mut self.shown, &mut seat.shown);
        self.pane.swap_view(&mut seat.pane);
        self.seats.push(seat);
        self.tell_pane();
    }

    /// The thumbnails the panes of the other windows show are kept.
    fn tell_pane(&mut self) {
        let panes = || self.seats.iter().map(|s| &s.pane);
        self.pane.others_want = panes().flat_map(|p| &p.wanted).copied().collect();
        self.pane.others_width = panes().map(|p| p.thumb_width_px).collect();
    }

    /// The tab `key` shows the document no more: what it waited for is not wanted.
    fn view_left(&mut self, key: TabKey) {
        match self.seats.iter_mut().find(|s| s.key == key) {
            Some(seat) => {
                seat.shown = Shown::default();
                seat.pane.wanted.clear();
            }
            None => {
                self.shown = Shown::default();
                self.pane.wanted.clear();
            }
        }
        self.tell_pane();
    }

    /// The previews to prepare for pages in `in_view`, and the night reading of the other windows
    /// whose previews are not of this look. The windows with the same look have one list, the same
    /// in each of them, and the lists of all looks fit into the cache together: otherwise the windows
    /// would cancel or drop each other's previews for ever.
    pub fn previews_wanted(&self, in_view: &[Range<usize>], dark: Dark) -> (Vec<usize>, Vec<Dark>) {
        let count = self.pages.len();
        let shown = || self.seats.iter().map(|s| &s.shown);
        let shown = || shown().filter(|s| !s.in_view.is_empty());
        if shown().next().is_none() {
            return (previews::order_of_views(in_view, count), Vec::new());
        }
        let mut others: Vec<Dark> = Vec::new();
        let mut views = in_view.to_vec();
        for s in shown() {
            if s.dark == dark {
                views.extend(s.in_view.iter().cloned());
            } else if !others.contains(&s.dark) {
                others.push(s.dark);
            }
        }
        views.sort_unstable_by_key(|r| (r.start, r.end));
        views.dedup();
        let mut pages = previews::order_of_views(&views, count);
        pages.truncate(previews::MAX_WANTED / (others.len() + 1));
        (pages, others)
    }
}

/// The tab that has the document of the tab `index` (it itself, unless it is parked).
pub(in crate::app) fn holder_of(tabs: &[DocTab], index: usize) -> usize {
    match tabs.get(index) {
        Some(tab) if tab.parked => {
            let holder = tabs.iter().position(|t| t.of == tab.of && !t.parked);
            holder.unwrap_or(index)
        }
        _ => index,
    }
}

/// Whether the session remembers the tab: no signed version (#173), and of several views of a
/// document the first one.
pub(in crate::app) fn is_remembered(tabs: &[DocTab], index: usize) -> bool {
    let tab = &tabs[index];
    tabs[holder_of(tabs, index)].signed.is_none()
        && !tabs.iter().any(|t| t.of == tab.of && t.key < tab.key)
}

/// The document, and what is known of its file, goes from the tab `from` to its other view `to`.
fn hand_over(tabs: &mut [DocTab], from: usize, to: usize) {
    let Ok([a, b]) = tabs.get_disjoint_mut([from, to]) else {
        return;
    };
    if let Some(doc) = &a.doc {
        (a.page, a.start_zoom) = (doc.view.current, doc.view.zoom);
    }
    std::mem::swap(a, b);
    // What belongs to the view stays.
    std::mem::swap(&mut a.key, &mut b.key);
    std::mem::swap(&mut a.window, &mut b.window);
    std::mem::swap(&mut a.start_zoom, &mut b.start_zoom);
    std::mem::swap(&mut a.view, &mut b.view);
    std::mem::swap(&mut a.turn, &mut b.turn);
    std::mem::swap(&mut a.rtl, &mut b.rtl);
    std::mem::swap(&mut a.page, &mut b.page);
    std::mem::swap(&mut a.dark, &mut b.dark);
    if let Some(mut doc) = b.doc.take() {
        doc.change_view(a.key, b);
        b.doc = Some(doc);
    }
}

impl App {
    // ---- looking views up ------------------------------------------------------------------

    pub(in crate::app) fn holder(&self, index: usize) -> usize {
        holder_of(&self.tabs, index)
    }

    /// The document of a tab, wherever it is now.
    pub(in crate::app) fn doc_of(&self, index: usize) -> Option<&DocView> {
        self.tabs.get(self.holder(index))?.doc.as_ref()
    }

    /// The page and the zoom of a tab.
    pub(in crate::app) fn place_of(&self, index: usize) -> (usize, ZoomMode) {
        let tab = &self.tabs[index];
        match self.doc_of(index).and_then(|d| d.seat(tab.key)) {
            Some(seat) => (seat.view.current, seat.view.zoom),
            None => (tab.page(), tab.zoom()),
        }
    }

    /// The other views of the document of a tab.
    fn other_views(&self, index: usize) -> Vec<usize> {
        let of = self.tabs.get(index).map(|t| t.of);
        let same = |i: &usize| *i != index && Some(self.tabs[*i].of) == of;
        (0..self.tabs.len()).filter(same).collect()
    }

    /// The document stays open when this tab is closed.
    pub(in crate::app) fn has_other_views(&self, index: usize) -> bool {
        !self.other_views(index).is_empty()
    }

    /// The document of the tab is shown in a tab of another window than these.
    pub(in crate::app) fn lives_outside(&self, index: usize, windows: &[WinId]) -> bool {
        let others = self.other_views(index).into_iter();
        others
            .into_iter()
            .any(|i| !windows.contains(&self.tabs[i].window))
    }

    /// The number of the view for the title and the tab (`name:2`), while there are several.
    fn view_number(&self, index: usize) -> Option<usize> {
        let key = self.tabs.get(index)?.key;
        let others = self.other_views(index);
        let before = others.iter().filter(|&&i| self.tabs[i].key < key).count();
        (!others.is_empty()).then_some(before + 1)
    }

    /// `name` with the number of the view.
    pub(in crate::app) fn numbered(&self, index: usize, name: String) -> String {
        match self.view_number(index) {
            Some(n) => format!("{name}:{n}"),
            None => name,
        }
    }

    /// The view of the document of the tab `index` in the current window, else that tab.
    pub(in crate::app) fn view_here(&self, index: usize) -> usize {
        self.view_in(self.win.id, index)
    }

    /// The same for the window `id`.
    pub(in crate::app) fn view_in(&self, id: WinId, index: usize) -> usize {
        let views = std::iter::once(index).chain(self.other_views(index));
        let mut views = views.filter(|&i| self.tabs[i].window == id);
        views.next().unwrap_or(index)
    }

    /// The windows that show the document `of`, the one used last at the end.
    fn windows_of(&self, of: TabKey) -> Vec<&WindowState> {
        let shows = |w: &&WindowState| w.tab(&self.tabs).is_some_and(|t| t.of == of);
        let mut windows: Vec<_> = self.all_windows().filter(shows).collect();
        windows.sort_by_key(|w| w.used);
        windows
    }

    /// The window shows the document (its tab is the active one there).
    pub(in crate::app) fn shows(&self, window: WinId, doc: DocId) -> bool {
        self.tab_of(doc).is_some_and(|i| {
            let windows = self.windows_of(self.tabs[i].of);
            windows.iter().any(|w| w.id == window)
        })
    }

    /// The window that shows the document: the current one if it does, else the one used last.
    pub(in crate::app) fn window_showing(&self, doc: DocId) -> Option<WinId> {
        let windows = self.windows_of(self.tabs[self.tab_of(doc)?].of);
        let here = windows.iter().find(|w| w.id == self.win.id);
        here.or(windows.last()).map(|w| w.id)
    }

    /// Every document a window shows, once.
    pub(in crate::app) fn shown_docs(&mut self) -> impl Iterator<Item = &mut DocView> {
        let shown = self.all_windows().filter_map(|w| w.tab(&self.tabs));
        let shown: Vec<TabKey> = shown.map(|t| t.of).collect();
        let tabs = self.tabs.iter_mut().filter(move |t| shown.contains(&t.of));
        tabs.filter_map(|t| t.doc.as_mut())
    }

    /// What is typed into the active document belongs to the current window: of the windows that show
    /// it, it is the one used last. There is one editor of a text box or a field at a time.
    pub(in crate::app) fn types_here(&self) -> bool {
        let Some(tab) = self.active_tab() else {
            return true;
        };
        let last = self.windows_of(tab.of).last().map(|w| w.used);
        last.is_none_or(|used| self.win.used >= used)
    }

    /// A found text is shown in the current window: in the one that searched, if it shows the
    /// document, else in the one used last.
    pub(in crate::app) fn reveals_here(&self) -> bool {
        let Some(doc) = self.doc() else {
            return false;
        };
        match doc.reveal_in.filter(|w| self.shows(*w, doc.id)) {
            Some(window) => window == self.win.id,
            None => self.types_here(),
        }
    }

    // ---- the document travels --------------------------------------------------------------

    /// The active tab of the current window has its document.
    pub(in crate::app) fn claim_document(&mut self) {
        if let Some(index) = self.active() {
            self.bring_document(index);
        }
    }

    /// The document goes to the tab `index`, one of its views.
    pub(in crate::app) fn bring_document(&mut self, index: usize) {
        let from = self.holder(index);
        if from != index {
            hand_over(&mut self.tabs, from, index);
        }
    }

    /// The start of a frame: when the active document is typed into in another window than before,
    /// the typing in that one ends.
    pub(in crate::app) fn settle_typing(&mut self) {
        let here = self.types_here();
        let Some(tab) = self.win.tab_mut(&mut self.tabs) else {
            return;
        };
        let key = tab.key;
        let Some(doc) = tab.doc.as_ref().filter(|_| here) else {
            return;
        };
        let (id, before) = (doc.id, doc.typing_in);
        if before == Some(key) {
            return;
        }
        if before.is_some() {
            self.end_typing_in(id);
        }
        if let Some(doc) = self.doc_by_id(id) {
            doc.typing_in = Some(key);
        }
    }

    /// What is being typed into the document is taken, before another view gets it.
    fn end_typing_in(&mut self, id: DocId) {
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        doc.finish_typed();
        // The pane that would hand it on may not be shown any more.
        if let Some(request) = doc.pane.marks.request.take() {
            self.with_doc(id, |app| app.change_bookmarks(request));
        }
    }

    /// The same when it is typed into in the tab `key`, which is left or closed.
    fn end_typing_of(&mut self, key: TabKey) {
        let typed = |d: &&DocView| d.typing_in == Some(key);
        let mut docs = self.tabs.iter().filter_map(|t| t.doc.as_ref());
        if let Some(id) = docs.find(typed).map(|d| d.id) {
            self.end_typing_in(id);
        }
    }

    /// The end of the frame of a window: what was done to a document in it is seen in the windows
    /// drawn before in one more frame.
    pub(in crate::app) fn wake_other_views(&self, ctx: &egui::Context) {
        let shared = |t: &DocTab| self.windows_of(t.of).len() > 1;
        if !self.active_tab().is_some_and(shared) {
            return;
        }
        let worked = ctx.input(|i| {
            let moved = |e: &egui::Event| {
                matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerGone
                        | egui::Event::MouseMoved(_)
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::WindowFocused(_)
                )
            };
            i.events.iter().any(|e| !moved(e) || i.pointer.any_down())
        });
        if worked {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    // ---- views come and go -----------------------------------------------------------------

    /// View → New Window: the document of the tab `index` in one more window.
    pub(in crate::app) fn show_in_new_window(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get(index) {
            self.send_tab(tab.key, windows::Goal::SecondView);
        }
    }

    /// Carries out `show_in_new_window` once the windows are drawn: the new view starts as a copy.
    pub(in crate::app) fn add_view(&mut self, ctx: &egui::Context, index: usize) {
        self.bring_document(index);
        let source = &self.tabs[index];
        let Some(doc) = source.doc.as_ref().filter(|_| self.windows.native) else {
            self.claim_document();
            return;
        };
        let mut tab = DocTab::new(PathBuf::new(), doc.view.zoom, source.view, source.page());
        // The file is known by the tab that has the document.
        tab.lexical.clear();
        tab.parked = true;
        tab.of = source.of;
        tab.turn = source.turn;
        tab.rtl = source.rtl;
        tab.dark = source.dark;
        let (seat, from) = (Seat::new(tab.key, doc.view.split_copy()), source.window);
        tab.window = self.new_window(ctx, from, None);
        let window = tab.window;
        if let Some(doc) = self.tabs[index].doc.as_mut() {
            doc.seats.push(seat);
        }
        self.tabs.push(tab);
        self.show_tab(self.tabs.len() - 1);
        self.claim_document();
        self.raise_window(window);
    }

    /// Closes a view of a document that has others: the document goes on in them with everything.
    pub(in crate::app) fn close_view(&mut self, index: usize) {
        let (window, key) = (self.tabs[index].window, self.tabs[index].key);
        let shown = self.window(window).is_some_and(|w| w.active == Some(key));
        self.end_typing_of(key);
        if let Some(doc) = self.tabs[index].doc.as_mut() {
            // What is being typed or drawn ends as when the tab is left.
            doc.edit.finish_all();
        }
        let used = |i: &usize| {
            let (key, id) = (self.tabs[*i].key, self.tabs[*i].window);
            let window = self.window(id);
            window.map(|w| (w.active == Some(key), w.used))
        };
        let others = self.other_views(index).into_iter();
        if let Some(to) = others.max_by_key(used) {
            // The dialogs of the document go on where it is shown.
            let windows = (window, self.tabs[to].window);
            // Those that work with whatever is shown stay when the other view is not shown.
            let shown = shown && used(&to).is_some_and(|(active, _)| active);
            self.dialogs_follow(windows, self.doc_of(index).map(|d| d.id), shown);
            if !self.tabs[index].parked {
                hand_over(&mut self.tabs, index, to);
            }
        }
        let tab = self.tabs.remove(index);
        for doc in self.tabs.iter_mut().filter(|t| t.of == tab.of) {
            if let Some(doc) = doc.doc.as_mut() {
                doc.seats.retain(|s| s.key != tab.key);
                doc.tell_pane();
            }
        }
        self.tab_removed(tab.window, tab.key, index);
        self.free_unshown(tab.of);
        self.session_structure_changed = true;
    }

    /// Closes the document of the tab `index` with all its views.
    pub(in crate::app) fn close_document(&mut self, index: usize) {
        let Some(of) = self.tabs.get(index).map(|t| t.of) else {
            return;
        };
        while let Some(index) = self.tabs.iter().position(|t| t.of == of) {
            self.close_tab(index);
        }
    }

    /// The tab `index` goes to the window `to`. When that one has a view of the document already,
    /// the two become one; `true` then.
    pub(in crate::app) fn join_views(&mut self, index: usize, to: WinId) -> bool {
        let mut others = self.other_views(index).into_iter();
        let Some(other) = others.find(|&i| self.tabs[i].window == to) else {
            return false;
        };
        let key = self.tabs[other].key;
        self.view_goes(index, to);
        self.close_view(index);
        if let Some(other) = self.tabs.iter().position(|t| t.key == key) {
            self.show_tab(other);
        }
        self.raise_window(to);
        true
    }

    /// The tab `index` is about to go to the window `to`: its dialogs go too, and what is being typed
    /// or drawn ends as when the tab is left. The document may be in another view.
    pub(in crate::app) fn view_goes(&mut self, index: usize, to: WinId) {
        let (from, key) = (self.tabs[index].window, self.tabs[index].key);
        let shown = self.window(from).is_some_and(|w| w.active == Some(key));
        self.dialogs_follow((from, to), self.doc_of(index).map(|d| d.id), shown);
        let holder = self.holder(index);
        if let Some(doc) = self.tabs[holder].doc.as_mut().filter(|_| shown) {
            doc.edit.finish_all();
        }
    }

    /// The tab `key` is in another window now (`DocView::other_window`).
    pub(in crate::app) fn view_moved(&mut self, key: TabKey) {
        let Some(index) = self.tabs.iter().position(|t| t.key == key) else {
            return;
        };
        let holder = self.holder(index);
        if let Some(doc) = self.tabs[holder].doc.as_mut() {
            match doc.seats.iter_mut().find(|s| s.key == key) {
                Some(seat) => seat.views_mut().for_each(ViewState::other_window),
                None => doc.other_window(),
            }
        }
    }

    /// The tab `key` is not the active one of its window any more: what was typed in it is taken, and
    /// its textures are freed, unless another window shows the document.
    pub(in crate::app) fn view_left(&mut self, key: TabKey) {
        let Some(index) = self.tabs.iter().position(|t| t.key == key) else {
            return;
        };
        self.end_typing_of(key);
        let holder = self.holder(index);
        if let Some(doc) = self.tabs[holder].doc.as_mut() {
            doc.view_left(key);
        }
        self.free_unshown(self.tabs[index].of);
    }

    fn free_unshown(&mut self, of: TabKey) {
        if self.windows_of(of).is_empty() {
            for tab in self.tabs.iter_mut().filter(|t| t.of == of) {
                tab.release_tiles();
            }
        }
    }

    /// A document that failed is taken out of its tab: its other views open where they were.
    pub(in crate::app) fn keep_places(&mut self, doc: &DocView) {
        for seat in &doc.seats {
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.key == seat.key) {
                (tab.page, tab.start_zoom) = (seat.view.current, seat.view.zoom);
            }
        }
    }
}
