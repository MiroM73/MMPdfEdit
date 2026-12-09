//! The page model of an edit session (#16): which pages the document has, in which order, and how
//! far each is turned. Pure; the session writes it (`EditSession::tail`) and the UI keeps a copy for
//! its history.
//!
//! A page is identified by its **slot**: the index of the page in the file as it was read (later also
//! the pages that were inserted). A slot never changes, a *view index* (the position in the document
//! as shown) changes with every operation.

use std::collections::BTreeMap;

use lopdf::{Dictionary, Document, Object, ObjectId};

/// Identifies a page for the life of a session.
pub type PageId = usize;

/// How deep a page tree may be before it counts as damaged (a cycle).
const MAX_TREE_DEPTH: usize = 64;

/// The page structure of a document: what an operation changes and an undo step restores.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageState {
    /// The slots in the order shown. A slot that is missing was deleted.
    pub order: Vec<PageId>,
    /// How far a slot is turned in addition to the file's `/Rotate`, in degrees clockwise (90, 180
    /// or 270). Only turned pages are listed.
    pub turn: BTreeMap<PageId, u16>,
}

impl PageState {
    /// The pages of a file as they are.
    pub fn identity(pages: usize) -> Self {
        Self {
            order: (0..pages).collect(),
            turn: BTreeMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn turn_of(&self, slot: PageId) -> u16 {
        self.turn.get(&slot).copied().unwrap_or(0)
    }

    /// The pages (view indexes) sorted and without repeats; `None` when one does not exist or none
    /// is named.
    fn valid(&self, pages: &[usize]) -> Option<Vec<usize>> {
        let mut pages = pages.to_vec();
        pages.sort_unstable();
        pages.dedup();
        (!pages.is_empty() && pages.last().is_some_and(|&p| p < self.order.len())).then_some(pages)
    }

    /// The pages turned by `quarters` quarter turns clockwise (negative: anticlockwise).
    pub fn rotated(&self, pages: &[usize], quarters: i32) -> Option<Self> {
        let pages = self.valid(pages)?;
        let mut next = self.clone();
        let degrees = (quarters.rem_euclid(4) * 90) as u16;
        for page in pages {
            let slot = next.order[page];
            let turn = (next.turn_of(slot) + degrees) % 360;
            if turn == 0 {
                next.turn.remove(&slot);
            } else {
                next.turn.insert(slot, turn);
            }
        }
        Some(next)
    }

    /// Without the pages. Never without every page: a document has at least one.
    pub fn deleted(&self, pages: &[usize]) -> Option<Self> {
        let pages = self.valid(pages)?;
        if pages.len() >= self.order.len() {
            return None;
        }
        let mut next = self.clone();
        let mut at = 0;
        next.order.retain(|_| {
            let keep = !pages.contains(&at);
            at += 1;
            keep
        });
        next.turn.retain(|slot, _| next.order.contains(slot));
        Some(next)
    }

    /// Where each page of `self` is in `old` (a view index of it), `None` for a page that is new
    /// there or looks different (turned): the pictures of the others can be kept.
    pub fn same_pictures(&self, old: &Self) -> Vec<Option<usize>> {
        let at: BTreeMap<PageId, usize> =
            old.order.iter().enumerate().map(|(i, &s)| (s, i)).collect();
        self.order
            .iter()
            .map(|slot| {
                let was = *at.get(slot)?;
                (old.turn_of(*slot) == self.turn_of(*slot)).then_some(was)
            })
            .collect()
    }
}

/// An inheritable key of a page as the page tree gives it: the page's own value or the nearest
/// ancestor's, **not resolved** (a reference stays one, so a large `/Resources` is not copied).
pub fn inherited_raw(doc: &Document, page: &Dictionary, key: &[u8]) -> Option<Object> {
    let mut node = page;
    for _ in 0..MAX_TREE_DEPTH {
        if let Ok(value) = node.get(key) {
            return Some(value.clone());
        }
        let parent = node.get(b"Parent").ok()?.as_reference().ok()?;
        node = doc.get_dictionary(parent).ok()?;
    }
    None
}

/// The root of the page tree.
pub fn tree_root(doc: &Document) -> Option<ObjectId> {
    doc.catalog().ok()?.get(b"Pages").ok()?.as_reference().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_adds_up_and_comes_back_to_nothing() {
        let state = PageState::identity(3);
        let once = state.rotated(&[1], 1).unwrap();
        assert_eq!(once.turn_of(1), 90);
        let twice = once.rotated(&[1, 2], 3).unwrap();
        assert_eq!(twice.turn_of(1), 0);
        assert_eq!(twice.turn_of(2), 270);
        // Back to the start compares equal: an undone turn leaves nothing to save.
        assert_eq!(once.rotated(&[1], -1).unwrap(), state);
        assert_eq!(state.rotated(&[1], 4).unwrap(), state);
    }

    #[test]
    fn a_page_that_does_not_exist_is_refused() {
        let state = PageState::identity(3);
        assert!(state.rotated(&[3], 1).is_none());
        assert!(state.rotated(&[], 1).is_none());
        assert!(state.deleted(&[7]).is_none());
    }

    #[test]
    fn deleting_keeps_the_order_and_never_empties_the_document() {
        let state = PageState::identity(5).rotated(&[3], 1).unwrap();
        let next = state.deleted(&[1, 3, 1]).unwrap();
        assert_eq!(next.order, vec![0, 2, 4]);
        // The turn of a deleted page is forgotten.
        assert!(next.turn.is_empty());
        assert!(state.deleted(&[0, 1, 2, 3, 4]).is_none());
    }

    #[test]
    fn pictures_are_kept_for_pages_that_look_the_same() {
        let old = PageState::identity(4);
        let next = old.deleted(&[1]).unwrap().rotated(&[0], 1).unwrap();
        // PageId 0 is turned, slots 2 and 3 moved up one place.
        assert_eq!(next.same_pictures(&old), vec![None, Some(2), Some(3)]);
    }
}
