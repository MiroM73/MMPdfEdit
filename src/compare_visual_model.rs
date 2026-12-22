//! Compare Documents, visual mode (#201): what a [`Comparison`] holds when the pages were compared
//! by their looks, and how its places and marks come from that. Pure.

use std::collections::BTreeMap;

use crate::compare::{Change, Comparison, Kind, Mark, Side};
use crate::pdf::text::TextRect;

/// The extra data of a visual comparison. The words of both documents are empty and the word
/// ranges of the changes are `0..0`; the entries are placed by the boxes here.
#[derive(Clone, Debug, Default)]
pub struct Visual {
    /// The box of every change (parallel to `Comparison::changes`) on its page of the older and of
    /// the newer document, in the space of `PageText` (points, top left); `None` for whole pages.
    pub boxes: Vec<[Option<TextRect>; 2]>,
    /// The sizes of the pages (points) of both documents, for the marks over whole pages.
    pub sizes: [Vec<(f32, f32)>; 2],
    /// How many pages of each document could not be pictured (they count as blank).
    pub unrendered: [usize; 2],
}

fn side_index(side: Side) -> usize {
    match side {
        Side::Older => 0,
        Side::Newer => 1,
    }
}

impl Visual {
    /// The whole page `page` of `side` as a rectangle.
    fn page_rect(&self, side: Side, page: usize) -> Option<TextRect> {
        let (w, h) = *self.sizes[side_index(side)].get(page)?;
        Some(TextRect {
            x0: 0.0,
            y0: 0.0,
            x1: w,
            y1: h,
        })
    }
}

/// The side that has the whole pages of an entry (`None` for a change of looks).
fn whole_pages_side(kind: Kind) -> Option<Side> {
    match kind {
        Kind::PagesAdded => Some(Side::Newer),
        Kind::PagesRemoved => Some(Side::Older),
        _ => None,
    }
}

impl Comparison {
    /// The page and box of change `n` on one side; for whole pages the first page of them on the
    /// side that has them. `None` when the side has nothing there (the caller goes to the page).
    pub fn place_at(&self, n: usize, side: Side) -> Option<(usize, TextRect)> {
        let change = self.changes.get(n)?;
        let Some(visual) = &self.visual else {
            return self.place(change, side);
        };
        match whole_pages_side(change.kind) {
            Some(own) if own == side => {
                let page = self.pages_of(change, side).start;
                Some((page, visual.page_rect(side, page)?))
            }
            Some(_) => None,
            None => {
                let rect = visual.boxes.get(n)?[side_index(side)]?;
                Some((self.pages_of(change, side).start, rect))
            }
        }
    }

    /// The marks of a visual comparison on one side by page: a box for a changed place, the whole
    /// page for every page of a run of added / removed pages on the side that has them.
    pub(crate) fn visual_marks(&self, visual: &Visual, side: Side) -> BTreeMap<usize, Vec<Mark>> {
        let mut out: BTreeMap<usize, Vec<Mark>> = BTreeMap::new();
        for (n, change) in self.changes.iter().enumerate() {
            match whole_pages_side(change.kind) {
                Some(own) if own == side => {
                    for page in self.pages_of(change, side).clone() {
                        if let Some(rect) = visual.page_rect(side, page) {
                            out.entry(page).or_default().push(mark(rect, change, n));
                        }
                    }
                }
                Some(_) => {}
                None => {
                    if let Some(Some(rect)) = visual.boxes.get(n).map(|b| b[side_index(side)]) {
                        let page = self.pages_of(change, side).start;
                        out.entry(page).or_default().push(mark(rect, change, n));
                    }
                }
            }
        }
        out
    }
}

fn mark(rect: TextRect, change: &Change, n: usize) -> Mark {
    Mark {
        rect,
        kind: change.kind,
        change: n,
        caret: false,
    }
}
