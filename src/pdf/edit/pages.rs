//! The page model of an edit session (#16): which pages the document has, in which order, and how
//! far each is turned. Pure; the session writes it (`EditSession::tail`) and the UI keeps a copy for
//! its history.
//!
//! A page is identified by its **slot**: the index of the page in the file as it was read (later also
//! the pages that were inserted). A slot never changes, a *view index* (the position in the document
//! as shown) changes with every operation.

use std::sync::Arc;

use super::crop::CropRect;
use super::labels::LabelSet;
use crate::pdf::marks::Mark;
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
    /// The crop box a page was given (#104). Only pages whose box differs from the file's are
    /// listed.
    pub crop: BTreeMap<PageId, CropRect>,
    /// The labels the user gave the pages (#107); `None`: those of the file.
    pub labels: Option<Arc<LabelSet>>,
    /// The marks put on pages in this session (#106).
    pub marks: BTreeMap<PageId, Arc<Vec<Mark>>>,
    /// The kinds of mark (bits, `MarkKind::bit`) taken off what the file has of a page.
    pub stripped: BTreeMap<PageId, u8>,
}

impl PageState {
    /// The pages of a file as they are.
    pub fn identity(pages: usize) -> Self {
        Self {
            order: (0..pages).collect(),
            turn: BTreeMap::new(),
            crop: BTreeMap::new(),
            labels: None,
            marks: BTreeMap::new(),
            stripped: BTreeMap::new(),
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
        next.crop.retain(|slot, _| next.order.contains(slot));
        next.marks.retain(|slot, _| next.order.contains(slot));
        next.stripped.retain(|slot, _| next.order.contains(slot));
        Some(next)
    }

    /// The pages moved as a block (in their order) to stand before the page `to` of the document as
    /// it is now (`to` = the number of pages: at the end). `None` when a page does not exist or
    /// nothing would change (a block dropped onto itself).
    pub fn moved(&self, pages: &[usize], to: usize) -> Option<Self> {
        let pages = self.valid(pages)?;
        if to > self.order.len() {
            return None;
        }
        let block: Vec<PageId> = pages.iter().map(|&page| self.order[page]).collect();
        let mut rest: Vec<PageId> = (0..self.order.len())
            .filter(|page| !pages.contains(page))
            .map(|page| self.order[page])
            .collect();
        // The pages before `to` that were taken out moved the place up.
        let at = to - pages.iter().filter(|&&page| page < to).count();
        rest.splice(at..at, block);
        (rest != self.order).then(|| Self {
            order: rest,
            turn: self.turn.clone(),
            crop: self.crop.clone(),
            labels: self.labels.clone(),
            marks: self.marks.clone(),
            stripped: self.stripped.clone(),
        })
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
                (old.turn_of(*slot) == self.turn_of(*slot)
                    && old.crop.get(slot) == self.crop.get(slot)
                    && old.marks.get(slot) == self.marks.get(slot)
                    && old.stripped.get(slot) == self.stripped.get(slot))
                .then_some(was)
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
    fn moving_a_block_has_no_off_by_one() {
        let state = PageState::identity(5);
        let moved = |pages: &[usize], to| state.moved(pages, to).map(|s| s.order);
        // Down, past the end of the block, to the very end and up to the very start.
        assert_eq!(moved(&[1], 4), Some(vec![0, 2, 3, 1, 4]));
        assert_eq!(moved(&[1], 5), Some(vec![0, 2, 3, 4, 1]));
        assert_eq!(moved(&[3], 1), Some(vec![0, 3, 1, 2, 4]));
        assert_eq!(moved(&[4], 0), Some(vec![4, 0, 1, 2, 3]));
        // A pick that is not in one piece keeps its order.
        assert_eq!(moved(&[0, 2], 4), Some(vec![1, 3, 0, 2, 4]));
        assert_eq!(moved(&[3, 1], 0), Some(vec![1, 3, 0, 2, 4]));
        // Dropped onto its own place, in front of or after itself: nothing changes.
        assert_eq!(moved(&[2], 2), None);
        assert_eq!(moved(&[2], 3), None);
        assert_eq!(moved(&[1, 2], 1), None);
        assert_eq!(moved(&[1, 2], 2), None);
        assert_eq!(moved(&[1, 2], 3), None);
        // Nothing to move, or nowhere to go.
        assert_eq!(moved(&[], 1), None);
        assert_eq!(moved(&[5], 1), None);
        assert_eq!(moved(&[1], 6), None);
    }

    #[test]
    fn a_moved_page_keeps_its_turn_and_its_picture() {
        let old = PageState::identity(3).rotated(&[0], 1).unwrap();
        let next = old.moved(&[0], 3).unwrap();
        assert_eq!(next.order, vec![1, 2, 0]);
        assert_eq!(next.turn_of(0), 90);
        assert_eq!(next.same_pictures(&old), vec![Some(1), Some(2), Some(0)]);
    }

    #[test]
    fn pictures_are_kept_for_pages_that_look_the_same() {
        let old = PageState::identity(4);
        let next = old.deleted(&[1]).unwrap().rotated(&[0], 1).unwrap();
        // PageId 0 is turned, slots 2 and 3 moved up one place.
        assert_eq!(next.same_pictures(&old), vec![None, Some(2), Some(3)]);
    }
}
