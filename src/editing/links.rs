//! The links of a document as the editing side sees them (#96): the ones on a page, the one under
//! the pointer, adding, moving, changing.

use crate::editing::{DocEdit, Phase};
use crate::pdf::annot::{Access, Annot, LinkAnnot};
use crate::pdf::edit::AnnotKey;

impl DocEdit {
    /// The links of a page (view index) as they are now (a change on its way included).
    pub fn links_on(&self, page: usize) -> Vec<(AnnotKey, LinkAnnot, Access)> {
        self.notes
            .iter()
            .filter_map(|(&key, n)| match self.latest(key) {
                Some(Annot::Link(link)) if link.page == page => Some((key, link.clone(), n.access)),
                _ => None,
            })
            .collect()
    }

    /// Every link of the document.
    pub fn all_links(&self) -> Vec<(AnnotKey, LinkAnnot)> {
        self.notes
            .keys()
            .filter_map(|&key| match self.latest(key) {
                Some(Annot::Link(link)) => Some((key, link.clone())),
                _ => None,
            })
            .collect()
    }

    /// The link under a point of a page: the smallest one there.
    pub fn link_at(&self, page: usize, x: f32, y: f32) -> Option<(AnnotKey, LinkAnnot, Access)> {
        self.links_on(page)
            .into_iter()
            .filter(|(_, l, _)| {
                x >= l.rect.x0 && x <= l.rect.x1 && y >= l.rect.y0 && y <= l.rect.y1
            })
            .min_by(|a, b| {
                let area = |l: &LinkAnnot| (l.rect.x1 - l.rect.x0) * (l.rect.y1 - l.rect.y0);
                area(&a.1).total_cmp(&area(&b.1))
            })
    }

    /// Adds links as one step; queued until the session is ready.
    pub fn add_links(&mut self, links: Vec<LinkAnnot>) {
        self.add(links.into_iter().map(Annot::Link).collect());
    }

    /// A link gets a new place or target (one step). Only once the session is ready.
    pub fn change_link(&mut self, key: AnnotKey, link: LinkAnnot) {
        if self.phase == Phase::Ready && self.latest(key) != Some(&Annot::Link(link.clone())) {
            self.change(Some(key), Some(Annot::Link(link)));
        }
    }
}
