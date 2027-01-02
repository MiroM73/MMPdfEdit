//! Small previews of whole pages, drawn scaled where the tiles of a page are not there yet.
//!
//! A preview of a page in view would only arrive after its tiles, so they are prepared **ahead**:
//! for the pages around the view, one at a time and only while no tile is waiting. Scrolling then
//! meets pages that already have something to show, and a tile is never held back by more than one
//! preview.

use std::collections::HashSet;
use std::ops::Range;

use crate::pdf::dark::Dark;
use crate::pdf::service::CancelToken;
use crate::pdf::{Bitmap, DocId, PageSize, PdfError, RenderSpec, Tile};
use crate::tilecache::TileCache;

/// A preview fits into this box (pixels).
const MAX_WIDTH: f32 = 128.0;
const MAX_HEIGHT: f32 = 192.0;
/// How many pages on each side of the view are prepared.
const REACH: usize = 10;
/// The most pages prepared at once (zoomed far out, very many pages are in view). Together they
/// must be well below `BUDGET`, or previews would drop each other and be rendered for ever.
pub const MAX_WANTED: usize = 48;
/// The memory for the previews of one document.
const BUDGET: usize = 8 * 1024 * 1024;

/// The request for the preview of a page of `size`.
pub fn spec(doc: DocId, page: usize, size: PageSize, dark: Dark, revision: u32) -> RenderSpec {
    spec_in([MAX_WIDTH, MAX_HEIGHT], doc, page, size, dark, revision)
}

/// The request for a picture of a whole page that fits into a box (pixels).
pub fn spec_in(
    [max_width, max_height]: [f32; 2],
    doc: DocId,
    page: usize,
    size: PageSize,
    dark: Dark,
    revision: u32,
) -> RenderSpec {
    let (w, h) = (size.width.max(1.0), size.height.max(1.0));
    let scale = (max_width / w).min(max_height / h);
    let width = (w * scale).round().max(1.0) as u32;
    let height = (h * scale).round().max(1.0) as u32;
    RenderSpec {
        doc,
        page,
        width,
        height,
        tile: Tile {
            x: 0,
            y: 0,
            w: width,
            h: height,
        },
        dark,
        revision,
        turn: crate::pageview::Turn::R0,
    }
}

/// The pages to prepare for the pages `view` of a document of `count` pages, most wanted first:
/// the neighbours outwards (the one below before the one above), then the pages in view (their
/// tiles are there, the preview is for coming back to them).
pub fn order(view: Range<usize>, count: usize) -> Vec<usize> {
    let end = view.end.min(count);
    let start = view.start.min(end);
    let mut pages = Vec::new();
    for step in 0..REACH {
        if end + step < count {
            pages.push(end + step);
        }
        if let Some(p) = start.checked_sub(step + 1) {
            pages.push(p);
        }
    }
    pages.extend(start..end);
    pages.truncate(MAX_WANTED);
    pages
}

/// `order` for the views of a split document (#114): their orders taken in turns, without
/// repeats, within the same limit (so the previews of two views do not drop each other).
pub fn order_of_views(views: &[Range<usize>], count: usize) -> Vec<usize> {
    let orders: Vec<Vec<usize>> = views.iter().map(|v| order(v.clone(), count)).collect();
    let longest = orders.iter().map(Vec::len).max().unwrap_or(0);
    let mut pages = Vec::new();
    for i in 0..longest {
        for o in &orders {
            if let Some(&p) = o.get(i)
                && !pages.contains(&p)
            {
                pages.push(p);
            }
        }
    }
    pages.truncate(MAX_WANTED);
    pages
}

/// The previews of one document. `T` is the texture.
pub struct Previews<T> {
    cache: TileCache<RenderSpec, T>,
    /// The one preview asked for and not delivered yet.
    pending: Option<(RenderSpec, CancelToken)>,
    /// Pages whose preview could not be rendered: no new tries.
    failed: HashSet<usize>,
}

impl<T> Default for Previews<T> {
    fn default() -> Self {
        Self {
            cache: TileCache::new(BUDGET),
            pending: None,
            failed: HashSet::new(),
        }
    }
}

impl<T> Previews<T> {
    pub fn get(&mut self, spec: &RenderSpec) -> Option<&T> {
        self.cache.get(spec)
    }

    /// The pages were renumbered (#16): `page` gives the new number of a page, `None` drops its
    /// picture. The request on its way names the old numbers: it is cancelled.
    pub fn rekey(&mut self, page: impl Fn(usize) -> Option<usize>) {
        if let Some((_, token)) = self.pending.take() {
            token.cancel();
        }
        self.failed.clear();
        self.cache.rekey(|spec| {
            let page = page(spec.page)?;
            Some(RenderSpec { page, ..*spec })
        });
    }

    /// Cancels the waiting request when its page is not wanted any more (the view moved on, or
    /// the night reading changed). `others`: the night reading of other windows (#130), whose
    /// requests are not judged here.
    pub fn cancel_unwanted(&mut self, wanted: &[usize], dark: Dark, others: &[Dark]) {
        if let Some((spec, token)) = &self.pending
            && !others.contains(&spec.dark)
            && (spec.dark != dark || !wanted.contains(&spec.page))
        {
            token.cancel();
            self.pending = None;
        }
    }

    /// What to ask for now: the first of `wanted` that has no preview, `None` while one is on the
    /// way. `elsewhere` = the page already has a picture to stand in (a thumbnail of the pane).
    pub fn next(
        &mut self,
        wanted: &[usize],
        spec_of: impl Fn(usize) -> RenderSpec,
        elsewhere: impl Fn(usize) -> bool,
    ) -> Option<RenderSpec> {
        if self.pending.is_some() {
            return None;
        }
        wanted
            .iter()
            .filter(|p| !self.failed.contains(p) && !elsewhere(**p))
            .map(|p| spec_of(*p))
            // `get`, not `contains`: what is still wanted counts as used.
            .find(|s| self.cache.get(s).is_none())
    }

    /// The request for `spec` was sent.
    pub fn asked(&mut self, spec: RenderSpec, token: CancelToken) {
        self.pending = Some((spec, token));
    }

    /// The request on its way.
    #[cfg(test)]
    pub fn waiting(&self) -> Option<&(RenderSpec, CancelToken)> {
        self.pending.as_ref()
    }

    /// Whether the answer for `spec` belongs to the previews.
    pub fn is_waiting_for(&self, spec: &RenderSpec) -> bool {
        self.pending.as_ref().is_some_and(|(s, _)| s == spec)
    }

    /// Takes the answer of the request waited for; the bitmap is returned to make a texture of.
    /// A failure only marks the page, it never fails the document.
    pub fn accept(
        &mut self,
        spec: &RenderSpec,
        result: Result<Bitmap, PdfError>,
    ) -> Option<Bitmap> {
        if !self.is_waiting_for(spec) {
            return None;
        }
        self.pending = None;
        match result {
            Ok(bitmap) => Some(bitmap),
            Err(_) => {
                self.failed.insert(spec.page);
                None
            }
        }
    }

    pub fn insert(&mut self, spec: RenderSpec, texture: T, bytes: usize) {
        self.cache.insert(spec, texture, bytes);
    }

    /// Cancels and frees everything (a tab that is left, closed or dark mode switched).
    pub fn release(&mut self) {
        if let Some((_, token)) = self.pending.take() {
            token.cancel();
        }
        self.cache.retain(|_| false);
        self.failed.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a4(page: usize) -> RenderSpec {
        let size = PageSize {
            width: 595.0,
            height: 842.0,
        };
        spec(1, page, size, Dark::Off, 0)
    }

    fn bitmap() -> Result<Bitmap, PdfError> {
        Ok(Bitmap {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        })
    }

    #[test]
    fn a_preview_fits_the_box_and_keeps_the_shape() {
        let size = |width, height| PageSize { width, height };
        let s = spec(1, 0, size(595.0, 842.0), Dark::Off, 0);
        assert_eq!((s.width, s.height), (128, 181));
        assert_eq!((s.tile.w, s.tile.h), (128, 181));
        // A very tall page is limited by the height, a degenerate one still has a pixel.
        let tall = spec(1, 0, size(100.0, 5000.0), Dark::Off, 0);
        assert_eq!((tall.width, tall.height), (4, 192));
        let none = spec(1, 0, size(0.0, 0.0), Dark::Off, 0);
        assert!(none.width >= 1 && none.height >= 1);
    }

    #[test]
    fn neighbours_come_first_the_next_page_before_the_previous() {
        let o = order(5..7, 100);
        assert_eq!(&o[..4], &[7, 4, 8, 3]);
        assert_eq!(&o[o.len() - 2..], &[5, 6]);
        // The ends of the document.
        assert_eq!(order(0..1, 3), vec![1, 2, 0]);
        assert_eq!(order(2..3, 3), vec![1, 0, 2]);
        assert!(order(0..0, 0).is_empty());
    }

    #[test]
    fn two_views_take_turns_without_repeats() {
        // One view alone: the same as `order`.
        assert_eq!(
            order_of_views(std::slice::from_ref(&(5..7)), 100),
            order(5..7, 100)
        );
        let o = order_of_views(&[5..7, 50..51], 100);
        assert_eq!(&o[..4], &[7, 51, 4, 49]);
        // Overlapping views: every page once.
        let o = order_of_views(&[5..7, 6..8], 100);
        let mut unique = o.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), o.len());
        // Two far views at a low zoom stay within the budget.
        assert_eq!(order_of_views(&[0..300, 600..900], 1000).len(), MAX_WANTED);
    }

    #[test]
    fn what_is_wanted_always_fits_the_budget() {
        let o = order(100..400, 1000);
        assert_eq!(o.len(), MAX_WANTED);
        let largest = (MAX_WIDTH * MAX_HEIGHT) as usize * 4;
        assert!(MAX_WANTED * largest <= BUDGET * 3 / 4);
    }

    #[test]
    fn one_preview_at_a_time_and_each_page_once() {
        let mut p: Previews<u8> = Previews::default();
        let wanted = [1, 2, 3];
        let first = p.next(&wanted, a4, |page| page == 1).unwrap();
        assert_eq!(first.page, 2, "page 1 has a thumbnail already");
        p.asked(first, CancelToken::default());
        assert!(
            p.next(&wanted, a4, |_| false).is_none(),
            "one is on the way"
        );
        assert!(p.accept(&first, bitmap()).is_some());
        p.insert(first, 7, 4);
        assert_eq!(p.get(&first), Some(&7));
        let second = p.next(&wanted, a4, |page| page == 1).unwrap();
        assert_eq!(second.page, 3);
        // A page that fails is not tried again.
        p.asked(second, CancelToken::default());
        assert!(
            p.accept(&second, Err(PdfError::NoSuchTarget)).is_none()
                && p.next(&wanted, a4, |page| page == 1).is_none()
        );
    }

    #[test]
    fn an_answer_nobody_waits_for_is_dropped() {
        let mut p: Previews<u8> = Previews::default();
        let token = CancelToken::default();
        p.asked(a4(4), token.clone());
        p.release();
        assert!(token.is_cancelled());
        assert!(p.accept(&a4(4), bitmap()).is_none());
    }

    #[test]
    fn the_request_of_a_page_that_left_is_cancelled() {
        let mut p: Previews<u8> = Previews::default();
        let token = CancelToken::default();
        p.asked(a4(4), token.clone());
        p.cancel_unwanted(&[3, 4], Dark::Off, &[]);
        assert!(!token.is_cancelled());
        p.cancel_unwanted(&[30], Dark::Off, &[]);
        assert!(token.is_cancelled() && !p.is_waiting_for(&a4(4)));
    }
}
