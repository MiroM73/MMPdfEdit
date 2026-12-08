//! Undo / redo bookkeeping.
//!
//! **Strategy.** The documents live on the PDF worker thread and PDFium changes them in place, so
//! the UI cannot hold closures that "undo" something. The stack holds **plain data** that describes
//! how to go back, and every undo / redo is a job the worker executes:
//! - a small edit (move / resize / edit / delete one annotation, rotate a page) stores the *inverse
//!   operation* (a few bytes);
//! - an edit that cannot be inverted cheaply (deleting or inserting pages, page order) stores a
//!   *snapshot* of the document (its saved bytes, kept in memory) taken before the change.
//!
//! A snapshot of a large file is large (one page delete of a 126 MB scan = about 126 MB), so the
//! stack has a **byte budget** (`Config::undo_budget_mb`): when it is exceeded the oldest entries
//! are dropped first (the newest entry is always kept, so the last step can always be undone).
//!
//! The entry type is defined by the features (the enum of operations); this module only needs to
//! know how much memory an entry holds ([`Cost`]).

use std::collections::VecDeque;

/// How many bytes an entry keeps in memory.
pub trait Cost {
    fn bytes(&self) -> usize;
}

pub struct UndoStack<T: Cost> {
    undo: VecDeque<T>,
    redo: Vec<T>,
    /// Bytes held by `undo` and `redo` together.
    bytes: usize,
    budget: usize,
}

impl<T: Cost> UndoStack<T> {
    /// A stack that keeps at most about `budget` bytes of entries (see the module comment).
    pub fn new(budget: usize) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            bytes: 0,
            budget,
        }
    }

    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        self.trim();
    }

    /// Records a new edit; the redo history is gone (a new branch of history starts).
    pub fn push(&mut self, entry: T) {
        for e in self.redo.drain(..) {
            self.bytes -= e.bytes();
        }
        self.push_undo(entry);
    }

    /// Records the entry that undoes the redo that was just executed (keeps the rest of the redo
    /// history).
    pub fn push_undo(&mut self, entry: T) {
        self.bytes += entry.bytes();
        self.undo.push_back(entry);
        self.trim();
    }

    /// Records the entry that redoes the undo that was just executed.
    pub fn push_redo(&mut self, entry: T) {
        self.bytes += entry.bytes();
        self.redo.push(entry);
    }

    /// Takes the newest undo entry; the caller executes it and pushes the result with
    /// [`push_redo`](Self::push_redo).
    pub fn pop_undo(&mut self) -> Option<T> {
        let e = self.undo.pop_back()?;
        self.bytes -= e.bytes();
        Some(e)
    }

    /// Takes the newest redo entry; the caller executes it and pushes the result with
    /// [`push_undo`](Self::push_undo).
    pub fn pop_redo(&mut self) -> Option<T> {
        let e = self.redo.pop()?;
        self.bytes -= e.bytes();
        Some(e)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Bytes held by the entries.
    #[allow(dead_code)] // for Save and closing (#14)
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Forgets the entries `keep` rejects (e.g. those of a document that was closed).
    #[allow(dead_code)] // for Save and closing (#14)
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        let mut bytes = 0;
        self.undo.retain(|e| {
            let k = keep(e);
            if k {
                bytes += e.bytes();
            }
            k
        });
        self.redo.retain(|e| {
            let k = keep(e);
            if k {
                bytes += e.bytes();
            }
            k
        });
        self.bytes = bytes;
    }

    #[allow(dead_code)] // for Save and closing (#14)
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.bytes = 0;
    }

    /// Drops the oldest undo entries while the budget is exceeded; the newest one stays.
    fn trim(&mut self) {
        while self.bytes > self.budget && self.undo.len() > 1 {
            if let Some(e) = self.undo.pop_front() {
                self.bytes -= e.bytes();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct E(&'static str, usize);
    impl Cost for E {
        fn bytes(&self) -> usize {
            self.1
        }
    }

    #[test]
    fn undo_redo_order() {
        let mut s = UndoStack::new(1000);
        s.push(E("a", 1));
        s.push(E("b", 1));
        assert_eq!(s.pop_undo(), Some(E("b", 1)));
        s.push_redo(E("b'", 1));
        assert!(s.can_redo() && s.can_undo());
        assert_eq!(s.pop_redo(), Some(E("b'", 1)));
        s.push_undo(E("b", 1));
        assert_eq!(s.pop_undo(), Some(E("b", 1)));
        assert_eq!(s.pop_undo(), Some(E("a", 1)));
        assert_eq!(s.pop_undo(), None);
        assert_eq!(s.bytes(), 0);
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut s = UndoStack::new(1000);
        s.push(E("a", 10));
        assert_eq!(s.pop_undo(), Some(E("a", 10)));
        s.push_redo(E("a'", 10));
        s.push(E("c", 5));
        assert!(!s.can_redo());
        assert_eq!(s.bytes(), 5);
    }

    #[test]
    fn budget_drops_the_oldest_but_keeps_the_newest() {
        let mut s = UndoStack::new(100);
        s.push(E("a", 60));
        s.push(E("b", 60));
        assert_eq!(s.bytes(), 60, "a was dropped");
        s.push(E("huge", 500));
        assert_eq!(s.bytes(), 500, "the newest entry stays even over budget");
        assert_eq!(s.pop_undo(), Some(E("huge", 500)));
        assert!(!s.can_undo());
    }

    #[test]
    fn retain_recounts_bytes() {
        let mut s = UndoStack::new(1000);
        s.push(E("a", 10));
        s.push(E("b", 20));
        s.push_redo(E("r", 5));
        s.retain(|e| e.0 != "a");
        assert_eq!(s.bytes(), 25);
        s.clear();
        assert_eq!(s.bytes(), 0);
    }
}
