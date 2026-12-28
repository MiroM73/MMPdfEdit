//! What belongs to one main window of the program (#130): its active tab, its tab strip, ribbon,
//! find bar and status bar. Jobs, dialogs, tools, the clipboard and the settings are of the program
//! and stay in `App`, and so does the one list of all tabs (`App::tabs`).
//!
//! `App::win` is the window being drawn or worked with. Nothing here may refer to a tab by its index
//! for longer than a frame or a drag: the active tab is a [`TabKey`], which stays right when other
//! tabs are closed or moved.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::app::document::DocView;
use crate::app::*;

/// Names a tab for as long as it exists; never used again for another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::app) struct TabKey(u64);

impl TabKey {
    /// A key no other tab has.
    pub fn next() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self(LAST.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

/// The last compiled find query: text, options and the matcher or the error of a pattern.
type CompiledFind = (String, SearchOptions, Result<Arc<Matcher>, String>);

pub(in crate::app) struct WindowState {
    /// The tab shown; `None` only while the window has no tab.
    pub active: Option<TabKey>,
    /// The window title last sent.
    pub title: String,
    /// The handle of the window, for a PIN prompt (0 = not known).
    pub window_handle: isize,
    /// Full screen / presentation (#116); never saved. Dropping it drops its guard that keeps the
    /// screen awake.
    pub full_screen: Option<fullscreen::FullScreen>,
    /// A minimised ribbon shows the content of this tab over the document until a command runs (#117).
    pub ribbon_popup: Option<commands::Tab>,
    pub quick: quicklaunch::QuickLaunch,
    /// Bring the active tab into view in the tab strip (many tabs scroll).
    pub scroll_to_active_tab: bool,
    /// Text typed into the Show Sorted Tabs list to narrow it down.
    pub tab_filter: String,
    /// The tab being dragged in the strip, and where the tabs were when the drag began (#86).
    pub tab_drag: Option<tabs::TabDrag>,
    /// Where the tabs were drawn in the last frame.
    pub tab_rects: Vec<egui::Rect>,
    /// Text typed into the filter of the Recent Files list (cleared when the list closes).
    pub recent_filter: String,
    /// The last frame of this window the Recent Files list was shown in.
    pub recent_shown: u64,
    /// Text of the page number box in the status bar.
    pub page_input: String,
    /// The find bar: shown, the focus goes to its box, its text.
    pub find_open: bool,
    pub find_focus: bool,
    pub find_input: String,
    pub find_compiled: Option<CompiledFind>,
}

impl WindowState {
    pub fn new() -> Self {
        Self {
            active: None,
            title: String::new(),
            window_handle: 0,
            full_screen: None,
            ribbon_popup: None,
            quick: Default::default(),
            scroll_to_active_tab: true,
            tab_filter: String::new(),
            tab_drag: None,
            tab_rects: Vec::new(),
            recent_filter: String::new(),
            recent_shown: 0,
            page_input: String::new(),
            find_open: false,
            find_focus: false,
            find_input: String::new(),
            find_compiled: None,
        }
    }

    // The look-ups take the list of the tabs, so that a caller may use other parts of `App` while
    // it holds the tab (`self.win.doc_mut(&mut self.tabs)` borrows only these two fields).

    /// Where the active tab is in `tabs`.
    pub fn active_index(&self, tabs: &[DocTab]) -> Option<usize> {
        let key = self.active?;
        tabs.iter().position(|t| t.key == key)
    }

    /// The active tab.
    pub fn tab<'a>(&self, tabs: &'a [DocTab]) -> Option<&'a DocTab> {
        tabs.get(self.active_index(tabs)?)
    }

    pub fn tab_mut<'a>(&self, tabs: &'a mut [DocTab]) -> Option<&'a mut DocTab> {
        let index = self.active_index(tabs)?;
        tabs.get_mut(index)
    }

    /// The document of the active tab, if it is open.
    pub fn doc<'a>(&self, tabs: &'a [DocTab]) -> Option<&'a DocView> {
        self.tab(tabs)?.doc.as_ref()
    }

    pub fn doc_mut<'a>(&self, tabs: &'a mut [DocTab]) -> Option<&'a mut DocView> {
        self.tab_mut(tabs)?.doc.as_mut()
    }

    /// A tab was added: the first one of the window is its active one at once.
    pub fn tab_added(&mut self, key: TabKey) {
        self.active.get_or_insert(key);
    }

    /// The tab `closed` was taken out of the list at `index`; `left` are the tabs that remain. When
    /// it was the active one, the tab after it takes its place, for the last tab the one before.
    pub fn tab_closed(&mut self, left: &[DocTab], closed: TabKey, index: usize) {
        if self.active == Some(closed) {
            self.active = left.get(index).or(left.last()).map(|t| t.key);
        }
    }
}

impl App {
    /// The index of the active tab in `App::tabs`; `None` without tabs.
    pub(in crate::app) fn active(&self) -> Option<usize> {
        self.win.active_index(&self.tabs)
    }

    pub(in crate::app) fn active_tab(&self) -> Option<&DocTab> {
        self.win.tab(&self.tabs)
    }

    /// Adds a tab at the end and returns its index. It is shown only when it is the first one
    /// (`activate_tab` shows it otherwise).
    pub(in crate::app) fn push_tab(&mut self, tab: DocTab) -> usize {
        self.win.tab_added(tab.key);
        self.tabs.push(tab);
        self.tabs.len() - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{ViewMode, ZoomMode};

    fn tab(name: &str) -> DocTab {
        DocTab::new(name.into(), ZoomMode::FitWidth, ViewMode::Single, 0)
    }

    /// A window with the tabs `names`, the one at `active` shown.
    fn window(names: &[&str], active: usize) -> (WindowState, Vec<DocTab>) {
        let tabs: Vec<DocTab> = names.iter().map(|n| tab(n)).collect();
        let mut win = WindowState::new();
        win.active = Some(tabs[active].key);
        (win, tabs)
    }

    fn close(win: &mut WindowState, tabs: &mut Vec<DocTab>, index: usize) {
        let closed = tabs.remove(index);
        win.tab_closed(tabs, closed.key, index);
    }

    #[test]
    fn every_tab_has_its_own_key() {
        // The same file twice: still two tabs.
        assert_ne!(tab("a").key, tab("a").key);
    }

    #[test]
    fn without_tabs_nothing_is_active_and_the_first_tab_is_at_once() {
        let mut win = WindowState::new();
        let mut tabs = Vec::new();
        assert_eq!(win.active_index(&tabs), None);
        assert!(win.tab(&tabs).is_none() && win.tab_mut(&mut tabs).is_none());
        for name in ["a", "b", "c"] {
            let t = tab(name);
            win.tab_added(t.key);
            tabs.push(t);
            // The tabs added later do not take the place of the first one.
            assert_eq!(win.active_index(&tabs), Some(0));
        }
    }

    /// The indices are those the program had when the active tab was an index.
    #[test]
    fn closing_a_tab_keeps_or_replaces_the_active_one() {
        for count in 1..6 {
            for active in 0..count {
                for closed in 0..count {
                    let names = &["a", "b", "c", "d", "e"][..count];
                    let (mut win, mut tabs) = window(names, active);
                    close(&mut win, &mut tabs, closed);
                    let mut old = active;
                    if closed < old || old >= tabs.len() {
                        old = old.saturating_sub(1);
                    }
                    let expected = (count > 1).then_some(old);
                    let case = format!("{count} tabs, active {active}, closed {closed}");
                    assert_eq!(win.active_index(&tabs), expected, "{case}");
                }
            }
        }
    }

    #[test]
    fn the_next_tab_follows_the_closed_active_one() {
        let name = |win: &WindowState, tabs: &[DocTab]| win.tab(tabs).map(DocTab::name);
        let (mut win, mut tabs) = window(&["a", "b", "c"], 1);
        close(&mut win, &mut tabs, 1);
        assert_eq!(name(&win, &tabs).as_deref(), Some("c"));
        // There is none after the last one: the tab before it.
        close(&mut win, &mut tabs, 1);
        assert_eq!(name(&win, &tabs).as_deref(), Some("a"));
        close(&mut win, &mut tabs, 0);
        assert_eq!(win.active, None);
        // A tab opened into the empty window is active again.
        let t = tab("d");
        win.tab_added(t.key);
        tabs.push(t);
        assert_eq!(name(&win, &tabs).as_deref(), Some("d"));
    }
}
