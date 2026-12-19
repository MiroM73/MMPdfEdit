//! The pure maths of the document view: zoom, where the pages lie and which tiles are visible.
//! No UI state and no PDFium here, so it is unit tested.
//!
//! Units: **points** (PDF, 1/72 inch) for page sizes, **logical pixels** (egui points) for the
//! layout, **physical pixels** (`logical * pixels_per_point`) for what is rendered. A zoom of 100 %
//! shows a page at 96 dpi (1 pt = 4/3 logical px).

use std::ops::Range;

use eframe::egui::{Rect, Vec2, pos2, vec2};

use crate::pageview::Turn;
use crate::pdf::dark::Dark;
use crate::pdf::{DocId, PageSize, RenderSpec, Tile};

/// Side of a render tile in physical pixels.
pub const TILE_SIZE: u32 = 512;
/// Space around and between the pages in logical pixels.
pub const PAGE_GAP: f32 = 10.0;
pub const ZOOM_MIN: f32 = 10.0;
pub const ZOOM_MAX: f32 = 800.0;
/// The steps of Zoom In / Zoom Out, in percent.
pub const ZOOM_STEPS: [f32; 12] = [
    10.0, 25.0, 50.0, 75.0, 100.0, 125.0, 150.0, 200.0, 300.0, 400.0, 600.0, 800.0,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    /// One page at a time.
    Single,
    /// All pages one below the other.
    #[default]
    Continuous,
    /// Two pages side by side (a spread), one spread at a time (#112).
    TwoPages,
    /// All spreads one below the other.
    TwoPagesContinuous,
}

impl ViewMode {
    /// The view scrolls over the whole document (otherwise it shows one page / spread).
    pub fn scrolls(self) -> bool {
        matches!(self, Self::Continuous | Self::TwoPagesContinuous)
    }

    /// Two pages side by side.
    pub fn two_pages(self) -> bool {
        matches!(self, Self::TwoPages | Self::TwoPagesContinuous)
    }

    pub fn from_flags(scrolls: bool, two_pages: bool) -> Self {
        match (scrolls, two_pages) {
            (false, false) => Self::Single,
            (true, false) => Self::Continuous,
            (false, true) => Self::TwoPages,
            (true, true) => Self::TwoPagesContinuous,
        }
    }

    /// The name stored in the session.
    pub fn to_config(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Continuous => "continuous",
            Self::TwoPages => "two_pages",
            Self::TwoPagesContinuous => "two_pages_continuous",
        }
    }

    /// From a stored name; `None` for an empty or unknown one (then the default applies).
    pub fn from_config(name: &str) -> Option<Self> {
        [
            Self::Single,
            Self::Continuous,
            Self::TwoPages,
            Self::TwoPagesContinuous,
        ]
        .into_iter()
        .find(|m| m.to_config() == name)
    }
}

/// The pages shown together with `page` out of `count`: the page itself in the one-page modes; in
/// the two-page modes the pairs (0, 1), (2, 3) … or, with a cover page, (0), (1, 2), (3, 4) …; a
/// page left over at the end stands alone. Empty for an empty document.
pub fn spread_of(page: usize, count: usize, two_pages: bool, cover: bool) -> Range<usize> {
    if count == 0 {
        return 0..0;
    }
    let page = page.min(count - 1);
    if !two_pages {
        return page..page + 1;
    }
    let start = match (cover, page) {
        (true, 0) => return 0..1,
        (true, p) => p - (p - 1) % 2,
        (false, p) => p - p % 2,
    };
    start..(start + 2).min(count)
}

/// The first page of the spread `delta` spreads away from the one of `page` (`delta` = 1: Next
/// Page). Where there is no spread any more, the page stays where it is.
pub fn step_spread(page: usize, delta: isize, count: usize, two_pages: bool, cover: bool) -> usize {
    let mut at = page;
    for _ in 0..delta.unsigned_abs() {
        let spread = spread_of(at, count, two_pages, cover);
        at = if delta > 0 && spread.end < count {
            spread.end
        } else if delta < 0 && spread.start > 0 {
            spread_of(spread.start - 1, count, two_pages, cover).start
        } else {
            return at;
        };
    }
    at
}

/// The pages a layout of `view` shows for `current`: one page or spread, or all of them.
fn shown_pages(count: usize, view: ViewMode, current: usize, cover: bool) -> Range<usize> {
    if view.scrolls() {
        0..count
    } else {
        spread_of(current, count, view.two_pages(), cover)
    }
}

/// The spreads (rows of the layout) of the pages `range`.
fn spreads(
    range: Range<usize>,
    count: usize,
    two_pages: bool,
    cover: bool,
) -> impl Iterator<Item = Range<usize>> {
    let spread = move |at| spread_of(at, count, two_pages, cover);
    std::iter::successors(Some(range.start), move |&at| Some(spread(at).end))
        .take_while(move |&at| at < range.end)
        .map(spread)
}

/// The widths of the left and the right slot of a spread and its height, in the units of `size`.
/// One-page modes have no right slot (and no gap). A page alone in a two-page row keeps its side:
/// the cover page the right one, a page left over at the end the left one; the empty slot is as
/// wide as the page, so the page stays where it would be beside a partner.
fn slots(spread: &Range<usize>, two_pages: bool, size: impl Fn(usize) -> Vec2) -> (f32, f32, f32) {
    let first = size(spread.start);
    match (two_pages, spread.len() >= 2) {
        (false, _) => (first.x, 0.0, first.y),
        (true, true) => {
            let second = size(spread.start + 1);
            (first.x, second.x, first.y.max(second.y))
        }
        (true, false) => (first.x, first.x, first.y),
    }
}

/// Whether a page alone in a two-page row is shown on the right (the cover page).
fn alone_on_right(spread: &Range<usize>, cover: bool) -> bool {
    cover && spread.start == 0 && spread.len() == 1
}

/// The width of a row from its slots: with two slots the gap between them counts.
fn row_width((left, right, _): (f32, f32, f32), two_pages: bool) -> f32 {
    if two_pages {
        left + PAGE_GAP + right
    } else {
        left
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoomMode {
    FitPage,
    FitWidth,
    Percent(f32),
}

impl ZoomMode {
    /// From the two settings of the config ("fit_page" / "fit_width" / anything else = percent).
    pub fn from_config(mode: &str, percent: f32) -> Self {
        match mode {
            "fit_page" => Self::FitPage,
            "fit_width" => Self::FitWidth,
            _ => Self::Percent(percent.clamp(ZOOM_MIN, ZOOM_MAX)),
        }
    }

    /// The two settings of the config.
    pub fn to_config(self) -> (&'static str, f32) {
        match self {
            Self::FitPage => ("fit_page", 100.0),
            Self::FitWidth => ("fit_width", 100.0),
            Self::Percent(p) => ("percent", p),
        }
    }
}

/// Logical pixels per point at a zoom of `percent`.
pub fn scale(percent: f32) -> f32 {
    percent / 100.0 * 96.0 / 72.0
}

/// The zoom in percent a zoom mode gives for the current page (or spread) and viewport (logical
/// pixels). In the continuous modes the fit modes use the largest page (or the widest and the
/// highest row of two pages), so the zoom does not jump while scrolling over pages of different
/// sizes.
pub fn effective_percent(
    mode: ZoomMode,
    pages: &[PageSize],
    view: ViewMode,
    current: usize,
    cover: bool,
    viewport: Vec2,
) -> f32 {
    let two = view.two_pages();
    let size = |p: usize| vec2(pages[p].width, pages[p].height);
    let (w, h) = spreads(
        shown_pages(pages.len(), view, current, cover),
        pages.len(),
        two,
        cover,
    )
    .map(|spread| slots(&spread, two, size))
    .fold((1.0f32, 1.0f32), |(w, h), (left, right, height)| {
        (w.max(left + right), h.max(height))
    });
    // The gap between the two pages of a row is in logical pixels, not in points.
    let inner = if two { PAGE_GAP } else { 0.0 };
    let fit = |avail: f32, size: f32, gap: f32| {
        (avail - 2.0 * PAGE_GAP - gap).max(1.0) / size / scale(1.0)
    };
    let percent = match mode {
        ZoomMode::Percent(p) => p,
        ZoomMode::FitWidth => fit(viewport.x, w, inner),
        ZoomMode::FitPage => fit(viewport.x, w, inner).min(fit(viewport.y, h, 0.0)),
    };
    percent.clamp(ZOOM_MIN, ZOOM_MAX)
}

/// The next zoom step above (`up`) or below the given percent.
pub fn step_zoom(percent: f32, up: bool) -> f32 {
    let next = if up {
        ZOOM_STEPS.iter().copied().find(|s| *s > percent + 0.5)
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|s| *s < percent - 0.5)
    };
    next.unwrap_or(percent).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// The size of a page in physical pixels at a zoom, never zero.
pub fn page_pixels(size: PageSize, percent: f32, pixels_per_point: f32) -> (u32, u32) {
    let f = scale(percent) * pixels_per_point;
    (
        (size.width * f).round().max(1.0) as u32,
        (size.height * f).round().max(1.0) as u32,
    )
}

/// Where the pages lie in the scrollable content (logical pixels, origin top left).
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Number of the first page that has a rectangle.
    pub first: usize,
    /// Rectangles of the pages `first..first + rects.len()`.
    pub rects: Vec<Rect>,
    /// The rows from top to bottom: one page each, or a spread of two pages side by side.
    pub rows: Vec<Row>,
    /// Size of the whole content (at least the viewport width).
    pub content: Vec2,
}

/// A row of the layout: its pages and its vertical extent (as high as its highest page).
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub pages: Range<usize>,
    pub top: f32,
    pub bottom: f32,
}

/// The current page after a jump to `target` in a scrolling mode. A restored place (Back /
/// Forward) is recorded relative to the page at the top edge, which can be only a strip or the gap
/// of the previous page: the page that fills the band `y0..y1` is current, as after scrolling.
/// Any other jump (a link, a bookmark, a thumbnail) keeps the target, e.g. a short last page.
pub fn page_after_jump(layout: &Layout, target: usize, restored: bool, y0: f32, y1: f32) -> usize {
    if restored {
        layout.most_visible(y0, y1)
    } else {
        target
    }
}

impl Layout {
    /// Single mode lays out only the `current` page, Two Pages only its spread, the continuous
    /// modes all of them (centred, with a gap). In a row of two pages the pair is centred as one
    /// unit and each page is centred vertically in the row. Page sizes are rounded to whole
    /// physical pixels so tiles meet exactly. The page sizes are taken as they are shown (a page
    /// may be wider than high).
    #[cfg(test)]
    pub fn new(
        pages: &[PageSize],
        view: ViewMode,
        current: usize,
        cover: bool,
        percent: f32,
        pixels_per_point: f32,
        viewport_width: f32,
    ) -> Self {
        Self::directed(
            pages,
            view,
            current,
            cover,
            false,
            percent,
            pixels_per_point,
            viewport_width,
        )
    }

    /// `new` with the reading direction of the two-page modes (#158): with `rtl` the earlier page
    /// of a spread is on the right and the later one on its left; a page alone keeps the mirrored
    /// side (the cover page on the left, a page left over at the end on the right). The order of
    /// the pages, the spreads and everything that works with page numbers stay the same, and the
    /// one-page modes ignore it.
    #[allow(clippy::too_many_arguments)]
    pub fn directed(
        pages: &[PageSize],
        view: ViewMode,
        current: usize,
        cover: bool,
        rtl: bool,
        percent: f32,
        pixels_per_point: f32,
        viewport_width: f32,
    ) -> Self {
        let count = pages.len();
        let two = view.two_pages();
        let rtl = rtl && two;
        let range = shown_pages(count, view, current, cover);
        let size = |p: usize| {
            let (w, h) = page_pixels(pages[p], percent, pixels_per_point);
            vec2(w as f32, h as f32) / pixels_per_point
        };
        let snap = |v: f32| (v * pixels_per_point).round() / pixels_per_point;
        let spreads: Vec<Range<usize>> = spreads(range.clone(), count, two, cover).collect();
        let widest = spreads
            .iter()
            .map(|s| row_width(slots(s, two, size), two))
            .fold(0.0f32, f32::max);
        let content_w = (widest + 2.0 * PAGE_GAP).max(viewport_width);
        let mut y = PAGE_GAP;
        let mut rects = Vec::with_capacity(range.len());
        let mut rows = Vec::with_capacity(spreads.len());
        for spread in spreads {
            let slots = slots(&spread, two, size);
            let (first_w, second_w, height) = slots;
            // The width of the left slot: the later page of a spread comes there when reading
            // right to left.
            let left = if rtl && spread.len() >= 2 {
                second_w
            } else {
                first_w
            };
            let x = snap((content_w - row_width(slots, two)) / 2.0);
            let mut place = |page: usize, x: f32| {
                let s = size(page);
                rects.push(Rect::from_min_size(
                    pos2(x, y + snap((height - s.y) / 2.0)),
                    s,
                ));
            };
            let right_slot = x + left + PAGE_GAP;
            if rtl {
                if spread.len() >= 2 {
                    place(spread.start, right_slot);
                    place(spread.start + 1, x);
                } else if alone_on_right(&spread, cover) {
                    // The cover page of a right-to-left book: alone on the left.
                    place(spread.start, x);
                } else {
                    place(spread.start, right_slot);
                }
            } else if alone_on_right(&spread, cover) && two {
                place(spread.start, right_slot);
            } else {
                place(spread.start, x);
                if spread.len() >= 2 {
                    place(spread.start + 1, right_slot);
                }
            }
            rows.push(Row {
                pages: spread,
                top: y,
                bottom: y + height,
            });
            y += height + PAGE_GAP;
        }
        Self {
            first: range.start,
            rects,
            rows,
            content: vec2(content_w, y),
        }
    }

    pub fn page_rect(&self, page: usize) -> Option<Rect> {
        page.checked_sub(self.first)
            .and_then(|i| self.rects.get(i))
            .copied()
    }

    /// The top of the row of `page` (where the view scrolls to show it).
    pub fn row_top(&self, page: usize) -> Option<f32> {
        self.rows
            .iter()
            .find(|r| r.pages.contains(&page))
            .map(|r| r.top)
    }

    /// The first page of row `i` (one past the last page for `i` past the end).
    fn row_page(&self, i: usize) -> usize {
        self.rows
            .get(i)
            .map_or(self.first + self.rects.len(), |r| r.pages.start)
    }

    /// The pages of the rows that overlap the vertical band `y0..y1` (page numbers).
    pub fn visible(&self, y0: f32, y1: f32) -> Range<usize> {
        let start = self.rows.partition_point(|r| r.bottom < y0);
        let end = self.rows.partition_point(|r| r.top <= y1);
        self.row_page(start)..self.row_page(end.max(start))
    }

    /// The current page for the band `y0..y1` (the first page of a row): the topmost row of which
    /// at least half of `min(its height, the band height)` is inside the band. (The row with the
    /// largest visible part would be decided by a few pixels when several similar pages are
    /// visible.) If there is no such row, the one with the largest visible part, and with none
    /// visible the nearest one to the middle of the band.
    pub fn most_visible(&self, y0: f32, y1: f32) -> usize {
        let band = y1 - y0;
        let mut largest = (self.first, 0.0f32);
        for r in &self.rows {
            let seen = (r.bottom.min(y1) - r.top.max(y0)).max(0.0);
            if seen > 0.0 && seen >= 0.5 * (r.bottom - r.top).min(band) {
                return r.pages.start;
            }
            if seen > largest.1 {
                largest = (r.pages.start, seen);
            }
        }
        if largest.1 <= 0.0 {
            return self.page_at((y0 + y1) / 2.0);
        }
        largest.0
    }

    /// The page at height `y` (or the nearest one); the first page of its row.
    pub fn page_at(&self, y: f32) -> usize {
        let i = self.rows.partition_point(|r| r.bottom + PAGE_GAP / 2.0 < y);
        self.row_page(i.min(self.rows.len().saturating_sub(1)))
            .min(self.first + self.rects.len().saturating_sub(1))
            .max(self.first)
    }
}

/// A point of the content that survives a change of the layout (a zoom, the size of the window):
/// a row (named by its first page), the part of the row's height above the point and a distance
/// in logical pixels beyond that (negative in the gap above the row, positive below the last
/// one; the gaps do not scale with the zoom, the pages do).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub page: usize,
    pub frac: f32,
    pub px: f32,
}

impl Layout {
    /// The anchor of height `y`.
    pub fn anchor_at(&self, y: f32) -> Option<Anchor> {
        let last = self.rows.len().checked_sub(1)?;
        let i = self.rows.partition_point(|r| r.bottom < y).min(last);
        let row = &self.rows[i];
        let height = row.bottom - row.top;
        let (frac, px) = if y < row.top {
            (0.0, y - row.top)
        } else if y > row.bottom {
            (1.0, y - row.bottom)
        } else {
            ((y - row.top) / height.max(f32::EPSILON), 0.0)
        };
        Some(Anchor {
            page: row.pages.start,
            frac,
            px,
        })
    }

    /// The height of an anchor in this layout (`None` when its page is not laid out).
    pub fn y_of(&self, anchor: &Anchor) -> Option<f32> {
        let row = self.rows.iter().find(|r| r.pages.contains(&anchor.page))?;
        Some(row.top + anchor.frac * (row.bottom - row.top) + anchor.px)
    }
}

/// The scroll offset that keeps the middle of the view in the middle after the layout changed
/// (a zoom, or the window or the pane changed its size, which changes a fit zoom). `middle` is the
/// anchor of the middle of the view of the last frame, `old` its scroll offset, content and size;
/// `layout` and `size` are the new ones. The middle is found again by page and part of the page,
/// not by the ratio of the whole content (pages differ in size and the gaps do not scale), and the
/// old and the new size of the view are told apart (taking the new one for both put the middle
/// about half of the growth of the window too far, one page and more in a long document).
pub fn keep_middle(
    middle: Option<Anchor>,
    old: (Vec2, Vec2, Vec2),
    layout: &Layout,
    size: Vec2,
) -> Vec2 {
    let (scroll, content, old_size) = old;
    let x_ratio = (scroll.x + old_size.x / 2.0) / content.x.max(1.0);
    let y = middle
        .and_then(|a| layout.y_of(&a))
        .unwrap_or_else(|| (scroll.y + old_size.y / 2.0) / content.y.max(1.0) * layout.content.y);
    vec2(
        (x_ratio * layout.content.x - size.x / 2.0).max(0.0),
        (y - size.y / 2.0).max(0.0),
    )
}

/// The tiles of a page of `width` x `height` physical pixels that touch the area
/// `x0..x1` x `y0..y1` (physical pixels of the page, may stick out of the page).
pub fn tiles_in(width: u32, height: u32, x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Tile> {
    let span = |lo: f32, hi: f32, len: u32| -> Range<u32> {
        let size = TILE_SIZE as f32;
        let first = (lo.max(0.0) / size).floor() as u32;
        let last = ((hi.min(len as f32) / size).ceil() as u32).min(len.div_ceil(TILE_SIZE));
        first..last.max(first)
    };
    let mut out = Vec::new();
    for ty in span(y0, y1, height) {
        for tx in span(x0, x1, width) {
            let (x, y) = (tx * TILE_SIZE, ty * TILE_SIZE);
            out.push(Tile {
                x,
                y,
                w: TILE_SIZE.min(width - x),
                h: TILE_SIZE.min(height - y),
            });
        }
    }
    out
}

/// Where a tile of a page that was rendered at `width` x `height` pixels lies on the page, as
/// fractions (0..1) of its size. A tile of another zoom is drawn into the same fractions of the
/// page as it is shown now, scaled, until the tiles of the right zoom arrive.
pub fn tile_fractions(tile: Tile, width: u32, height: u32) -> Rect {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    Rect::from_min_max(
        pos2(tile.x as f32 / w, tile.y as f32 / h),
        pos2((tile.x + tile.w) as f32 / w, (tile.y + tile.h) as f32 / h),
    )
}

/// Whether a page rendered at `width` x `height` has the shape of one that is `now` pixels big
/// (rounding to whole pixels moves the ratio a little; a page of another size does not match).
pub fn same_shape(width: u32, height: u32, now: (u32, u32)) -> bool {
    let ratio =
        (width.max(1) as f32 / height.max(1) as f32) / (now.0.max(1) as f32 / now.1.max(1) as f32);
    (ratio - 1.0).abs() < 0.03
}

/// The cached tiles of the page (`doc`, `page`, `dark`) at other zooms, or of the page before its
/// last change (another `revision`), that can stand in for the tiles of `now` while those render:
/// the ones furthest from the current zoom first so that the closest are drawn last (on top), and
/// of the same zoom the newest revision on top. Only tiles of the same turn of the view (#113): a
/// tile of another turn shows another part of the page.
pub fn placeholders<'a>(
    cached: impl Iterator<Item = &'a RenderSpec>,
    doc: DocId,
    page: usize,
    dark: Dark,
    now: (u32, u32),
    revision: u32,
    turn: Turn,
) -> Vec<RenderSpec> {
    let mut found: Vec<RenderSpec> = cached
        .filter(|k| {
            k.doc == doc
                && k.page == page
                && k.dark == dark
                && k.turn == turn
                && ((k.width, k.height) != now || k.revision != revision)
                && same_shape(k.width, k.height, now)
        })
        .copied()
        .collect();
    let distance = |k: &RenderSpec| (k.width as f32 / now.0.max(1) as f32).ln().abs();
    found.sort_by(|a, b| {
        distance(b)
            .total_cmp(&distance(a))
            .then(a.revision.cmp(&b.revision))
    });
    found
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
