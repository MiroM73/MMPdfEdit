//! The remembered positions of the documents (#175, `places.rs`): kept in `App`, brought up to
//! date from the open tabs, written off the UI thread and used when a document is opened.

use std::collections::HashMap;
use std::path::Path;

use crate::app::document::lexical_key;
use crate::app::*;
use crate::places::{self, Entry, Places, Writer};
use crate::view::ZoomMode;

/// How long a change waits before it is written (a document that is being read changes with every
/// scroll; closing a document and the exit write at once).
const WRITE_INTERVAL: Duration = Duration::from_secs(5);

/// How long the exit waits for the writer.
const EXIT_WAIT: Duration = Duration::from_secs(3);

pub(in crate::app) struct PlacesState {
    /// Everything remembered, also of documents that are not open now.
    store: Places,
    writer: Writer,
    /// What the open documents had when the list was cleared: *Clear list* empties the store and
    /// the file, but the places of the open documents stay usable in memory (they are in the
    /// views); they are stored again only when something changed after that, not by the next
    /// periodic write.
    baseline: HashMap<String, Entry>,
    /// Something changed that is not written yet.
    dirty: bool,
    written: Instant,
}

impl PlacesState {
    pub fn new() -> Self {
        Self {
            store: Places::load(),
            writer: Writer::start(Places::path()),
            baseline: HashMap::new(),
            dirty: false,
            written: Instant::now(),
        }
    }

    /// Without the file of the user.
    #[cfg(test)]
    pub fn unsaved() -> Self {
        Self {
            store: Places::default(),
            writer: Writer::start(None),
            baseline: HashMap::new(),
            dirty: false,
            written: Instant::now(),
        }
    }
}

impl App {
    /// The zoom a document the user opens starts with: the one it was closed with when the store
    /// knows it, otherwise the zoom set for new documents (#176) or the last zoom used. The only
    /// place that decides it.
    pub(in crate::app) fn zoom_for(&self, path: &Path) -> ZoomMode {
        let key = lexical_key(path);
        self.places.store.get(&key).map_or_else(
            || self.new_document_zoom().unwrap_or_else(|| self.last_zoom()),
            Entry::zoom,
        )
    }

    fn last_zoom(&self) -> ZoomMode {
        ZoomMode::from_config(&self.cfg.zoom_mode, self.cfg.zoom_percent)
    }

    /// What is to be remembered of a tab; `None` while its document is not open.
    fn entry_of(tab: &DocTab) -> Option<Entry> {
        // A signed version is not remembered (#173).
        let doc = tab.doc.as_ref().filter(|_| tab.signed.is_none())?;
        if doc.pages.is_empty() {
            return None;
        }
        // The focused view of a split document (`DocView::view`).
        Some(Entry::new(
            tab.lexical.clone(),
            &doc.view.history,
            &doc.view.top,
            tab.zoom(),
            places::now_secs(),
        ))
    }

    fn remember_entry(&mut self, entry: Entry) {
        let state = &mut self.places;
        let known = state
            .store
            .get(&entry.key)
            .or_else(|| state.baseline.get(&entry.key));
        if known.is_some_and(|k| k.same_as(&entry)) {
            return;
        }
        state.baseline.remove(&entry.key);
        state.store.put(entry);
        state.dirty = true;
    }

    /// Brings the store up to date from the open tabs and writes it when it is time. `true` = a
    /// write is still waiting (the frame loop looks again soon). Only the instance that owns the
    /// session writes (like `session.json`); every instance reads at start.
    pub(in crate::app) fn sync_places(&mut self) -> bool {
        if !self.owns_session {
            return false;
        }
        let entries: Vec<Entry> = self.tabs.iter().filter_map(Self::entry_of).collect();
        for entry in entries {
            self.remember_entry(entry);
        }
        if self.places.dirty && self.places.written.elapsed() >= WRITE_INTERVAL {
            self.write_places();
        }
        self.places.dirty
    }

    fn write_places(&mut self) {
        let state = &mut self.places;
        state.writer.write(state.store.clone());
        state.dirty = false;
        state.written = Instant::now();
    }

    /// A tab is closed: what it knows is stored and written at once.
    pub(in crate::app) fn places_closed(&mut self, tab: &DocTab) {
        if !self.owns_session {
            return;
        }
        if let Some(entry) = Self::entry_of(tab) {
            self.remember_entry(entry);
        }
        if self.places.dirty {
            self.write_places();
        }
    }

    /// At exit: everything is written and the writer is waited for.
    pub(in crate::app) fn places_at_exit(&mut self) {
        if !self.owns_session {
            return;
        }
        let entries: Vec<Entry> = self.tabs.iter().filter_map(Self::entry_of).collect();
        for entry in entries {
            self.remember_entry(entry);
        }
        if self.places.dirty {
            self.write_places();
        }
        self.places.writer.flush(EXIT_WAIT);
    }

    /// *Clear list* of the recent files: the file names in the store go too.
    pub(in crate::app) fn clear_places(&mut self) {
        let open: Vec<Entry> = self.tabs.iter().filter_map(Self::entry_of).collect();
        let state = &mut self.places;
        state.store.clear();
        state.baseline = open.into_iter().map(|e| (e.key.clone(), e)).collect();
        state.dirty = false;
        state.written = Instant::now();
        state.writer.write(Places::default());
    }

    /// The history a document that has just been opened starts with: the places stored for it, cut
    /// to the limit of the settings and to the pages it has; none known = an empty one.
    pub(in crate::app) fn opening_history(
        &self,
        tab: &DocTab,
        pages: usize,
    ) -> crate::pdf::links::History {
        let limit = self.cfg.view_history_limit();
        let start = tab.page.min(pages.saturating_sub(1));
        match self.places.store.get(&tab.lexical) {
            Some(entry) => entry.history(pages, limit, tab.from_session, start),
            None => crate::pdf::links::History::new(limit),
        }
    }

    /// The limit of the settings changed: every open document drops its oldest places at once.
    pub(in crate::app) fn apply_history_limit(&mut self) {
        let limit = self.cfg.view_history_limit();
        for tab in &mut self.tabs {
            if let Some(doc) = tab.doc.as_mut() {
                for view in doc.views_mut() {
                    view.history.set_limit(limit);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_write_interval_is_shorter_than_the_exit_wait_is_long() {
        assert!(WRITE_INTERVAL > Duration::from_secs(0));
        assert!(EXIT_WAIT >= Duration::from_secs(1));
    }
}
