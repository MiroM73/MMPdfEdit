//! Find in all open documents: the documents are searched one after another (the shown one
//! first), each with its own `FindState` (so its hits are highlighted when its tab is shown) and
//! the per-page jobs of `search.rs`. The hits of all documents are listed in the results window
//! (`dialogs/find_results.rs`).

use std::collections::VecDeque;

use crate::app::*;
use crate::pdf::DocId;
use crate::pdf::text::Matcher;

/// The state of a search over all open documents.
#[derive(Default)]
pub(in crate::app) struct FindAll {
    /// Documents still to search, in order.
    queue: VecDeque<DocId>,
    /// What is searched for.
    matcher: Option<Arc<Matcher>>,
    /// The document being searched now.
    current: Option<DocId>,
    /// A search over all documents was started (and not ended by closing the find bar).
    pub started: bool,
    /// Documents in this search and the ones finished (for "document n of m").
    pub total: usize,
    pub done: usize,
    /// The hit limit was reached: the remaining documents were not searched.
    limited: bool,
}

impl FindAll {
    pub fn reset(&mut self) {
        *self = FindAll::default();
    }

    pub fn running(&self) -> bool {
        self.started && self.done < self.total
    }

    /// The 1-based number of the document searched now.
    pub fn number(&self) -> usize {
        (self.done + 1).min(self.total)
    }
}

impl App {
    /// Searches the documents of all tabs that are open, the shown one first. Tabs whose document
    /// is not open (restored session, failed, password) are listed as not searched.
    pub(in crate::app) fn start_find_all(&mut self, matcher: Arc<Matcher>) {
        let active = self.active;
        let mut order: Vec<usize> = (0..self.tabs.len()).filter(|i| *i != active).collect();
        order.insert(0, active);
        let ids: VecDeque<DocId> = order
            .into_iter()
            .filter_map(|i| self.tabs[i].doc.as_ref().map(|d| d.id))
            .collect();
        self.find_all = FindAll {
            started: true,
            total: ids.len(),
            queue: ids,
            matcher: Some(matcher),
            ..FindAll::default()
        };
        self.find_all_next();
    }

    /// Starts the next document of the queue (documents that were closed meanwhile are skipped).
    fn find_all_next(&mut self) {
        self.find_all.current = None;
        let Some(matcher) = self.find_all.matcher.clone() else {
            return;
        };
        while let Some(id) = self.find_all.queue.pop_front() {
            let Some(index) = self
                .tabs
                .iter()
                .position(|t| t.doc.as_ref().is_some_and(|d| d.id == id))
            else {
                self.find_all.total -= 1;
                continue;
            };
            let kept = self.open_hits();
            if self.begin_find(index, matcher.clone(), None, kept) {
                self.find_all.current = Some(id);
                return;
            }
            self.find_all.done += 1; // a document without pages
        }
    }

    /// The hits of all open documents.
    fn open_hits(&self) -> usize {
        self.tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .map(|d| d.find.total())
            .sum()
    }

    /// The search of a document ended: go on with the next one, unless it reached the limit.
    pub(in crate::app) fn find_all_finished(&mut self, doc: DocId) {
        if self.find_all.current != Some(doc) {
            return;
        }
        let limited = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .any(|d| d.id == doc && d.find.limited);
        if limited {
            self.find_all.limited = true;
            self.find_all.queue.clear();
            self.find_all.current = None;
            self.find_all.done = self.find_all.total;
        } else {
            self.find_all.done += 1;
            self.find_all_next();
        }
    }

    /// A tab was closed: when its document was the one searched, the search must not wait for it.
    pub(in crate::app) fn find_all_closed(&mut self, doc: DocId) {
        if self.find_all.current == Some(doc) {
            self.find_all.total -= 1;
            self.find_all_next();
        }
    }

    /// "12 hits in 3 documents" and, while the search runs, "document 2 of 5".
    pub(in crate::app) fn find_all_summary(&self) -> String {
        let docs = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .filter(|d| d.find.total() > 0)
            .count();
        let total = self.open_hits();
        let cut_pages = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .map(|d| d.find.cut_pages)
            .sum();
        let mut text = if total == 0 && !self.find_all.running() {
            t!("find.none")
        } else {
            t!("find.all_count", total = total, docs = docs)
        };
        text += &limit_notes(self.find_all.limited, cut_pages);
        if self.find_all.running() {
            text += &format!(
                " ({})",
                t!(
                    "find.progress",
                    n = self.find_all.number(),
                    m = self.find_all.total
                )
            );
        }
        text
    }

    /// Shows a hit of the results list: its tab, its page, highlighted.
    pub(in crate::app) fn show_result(&mut self, tab: usize, at: (usize, usize)) {
        self.activate_tab(tab);
        if let Some(doc) = self.tabs.get_mut(tab).and_then(|t| t.doc.as_mut()) {
            doc.show_hit(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_counts_documents() {
        let mut f = FindAll {
            started: true,
            total: 3,
            ..FindAll::default()
        };
        assert!(f.running());
        assert_eq!(f.number(), 1);
        f.done = 2;
        assert_eq!(f.number(), 3);
        f.done = 3;
        assert!(!f.running());
        assert_eq!(f.number(), 3);
        f.reset();
        assert!(!f.running());
    }
}
