//! The pure maths of the document view: zoom, where the pages lie and which tiles are visible.
//! No UI state and no PDFium here, so it is unit tested.
//!
//! Units: **points** (PDF, 1/72 inch) for page sizes, **logical pixels** (egui points) for the
//! layout, **physical pixels** (`logical * pixels_per_point`) for what is rendered. A zoom of 100 %
//! shows a page at 96 dpi (1 pt = 4/3 logical px).

use std::ops::Range;

use eframe::egui::{Rect, Vec2, pos2, vec2};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// One page at a time.
    Single,
    /// All pages one below the other.
    Continuous,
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

/// The zoom in percent a zoom mode gives for the current page and viewport (logical pixels).
/// In continuous mode the fit modes use the largest page, so the zoom does not jump while
/// scrolling over pages of different sizes.
pub fn effective_percent(
    mode: ZoomMode,
    pages: &[PageSize],
    view: ViewMode,
    current: usize,
    viewport: Vec2,
) -> f32 {
    let (w, h) = match (view, pages.get(current)) {
        (ViewMode::Single, Some(p)) => (p.width, p.height),
        _ => pages.iter().fold((1.0f32, 1.0f32), |(w, h), p| {
            (w.max(p.width), h.max(p.height))
        }),
    };
    let fit = |avail: f32, size: f32| (avail - 2.0 * PAGE_GAP).max(1.0) / size / scale(1.0);
    let percent = match mode {
        ZoomMode::Percent(p) => p,
        ZoomMode::FitWidth => fit(viewport.x, w),
        ZoomMode::FitPage => fit(viewport.x, w).min(fit(viewport.y, h)),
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
    /// Size of the whole content (at least the viewport width).
    pub content: Vec2,
}

impl Layout {
    /// Single mode lays out only the `current` page, continuous mode all of them (centred, with
    /// a gap). Page sizes are rounded to whole physical pixels so tiles meet exactly.
    pub fn new(
        pages: &[PageSize],
        view: ViewMode,
        current: usize,
        percent: f32,
        pixels_per_point: f32,
        viewport_width: f32,
    ) -> Self {
        let range = match view {
            ViewMode::Single => {
                current.min(pages.len().saturating_sub(1))..(current + 1).min(pages.len())
            }
            ViewMode::Continuous => 0..pages.len(),
        };
        let sizes: Vec<Vec2> = pages[range.clone()]
            .iter()
            .map(|p| {
                let (w, h) = page_pixels(*p, percent, pixels_per_point);
                vec2(w as f32, h as f32) / pixels_per_point
            })
            .collect();
        let widest = sizes.iter().fold(0.0f32, |m, s| m.max(s.x));
        let content_w = (widest + 2.0 * PAGE_GAP).max(viewport_width);
        let mut y = PAGE_GAP;
        let rects = sizes
            .iter()
            .map(|s| {
                let x = ((content_w - s.x) / 2.0 * pixels_per_point).round() / pixels_per_point;
                let r = Rect::from_min_size(pos2(x, y), *s);
                y += s.y + PAGE_GAP;
                r
            })
            .collect();
        Self {
            first: range.start,
            rects,
            content: vec2(content_w, y),
        }
    }

    pub fn page_rect(&self, page: usize) -> Option<Rect> {
        page.checked_sub(self.first)
            .and_then(|i| self.rects.get(i))
            .copied()
    }

    /// The pages that overlap the vertical band `y0..y1` (page numbers).
    pub fn visible(&self, y0: f32, y1: f32) -> Range<usize> {
        let start = self.rects.partition_point(|r| r.max.y < y0);
        let end = self.rects.partition_point(|r| r.min.y <= y1);
        (self.first + start)..(self.first + end.max(start))
    }

    /// The current page for the band `y0..y1`: the topmost page of which at least half of
    /// `min(its height, the band height)` is inside the band. (The page with the largest visible
    /// part would be decided by a few pixels when several similar pages are visible.) If there is no
    /// such page, the one with the largest visible part, and with none visible the nearest page to
    /// the middle of the band.
    pub fn most_visible(&self, y0: f32, y1: f32) -> usize {
        let band = y1 - y0;
        let mut largest = (self.first, 0.0f32);
        for (i, r) in self.rects.iter().enumerate() {
            let seen = (r.max.y.min(y1) - r.min.y.max(y0)).max(0.0);
            if seen > 0.0 && seen >= 0.5 * r.height().min(band) {
                return self.first + i;
            }
            if seen > largest.1 {
                largest = (self.first + i, seen);
            }
        }
        if largest.1 <= 0.0 {
            return self.page_at((y0 + y1) / 2.0);
        }
        largest.0
    }

    /// The page at height `y` (or the nearest one).
    pub fn page_at(&self, y: f32) -> usize {
        let i = self.rects.partition_point(|r| r.max.y + PAGE_GAP / 2.0 < y);
        self.first + i.min(self.rects.len().saturating_sub(1))
    }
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
/// of the same zoom the newest revision on top.
pub fn placeholders<'a>(
    cached: impl Iterator<Item = &'a RenderSpec>,
    doc: DocId,
    page: usize,
    dark: Dark,
    now: (u32, u32),
    revision: u32,
) -> Vec<RenderSpec> {
    let mut found: Vec<RenderSpec> = cached
        .filter(|k| {
            k.doc == doc
                && k.page == page
                && k.dark == dark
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
mod tests {
    use super::*;

    fn a4() -> PageSize {
        PageSize {
            width: 595.0,
            height: 842.0,
        }
    }

    #[test]
    fn hundred_percent_is_96_dpi() {
        assert!((scale(100.0) - 4.0 / 3.0).abs() < 1e-6);
        assert_eq!(page_pixels(a4(), 100.0, 1.0), (793, 1123));
        assert_eq!(page_pixels(a4(), 100.0, 2.0), (1587, 2245));
        assert_eq!(
            page_pixels(
                PageSize {
                    width: 0.1,
                    height: 0.1
                },
                10.0,
                1.0
            ),
            (1, 1)
        );
    }

    #[test]
    fn fit_modes() {
        let pages = [a4(), a4()];
        let vp = vec2(1000.0, 700.0);
        let fw = effective_percent(ZoomMode::FitWidth, &pages, ViewMode::Continuous, 0, vp);
        // The page plus its margins fills the width exactly.
        assert!((595.0 * scale(fw) + 2.0 * PAGE_GAP - 1000.0).abs() < 0.5);
        let fp = effective_percent(ZoomMode::FitPage, &pages, ViewMode::Single, 0, vp);
        assert!(
            (842.0 * scale(fp) + 2.0 * PAGE_GAP - 700.0).abs() < 0.5,
            "height limits"
        );
        assert_eq!(
            effective_percent(ZoomMode::Percent(150.0), &pages, ViewMode::Single, 0, vp),
            150.0
        );
        // Tiny viewports stay inside the zoom range.
        let tiny = effective_percent(
            ZoomMode::FitWidth,
            &pages,
            ViewMode::Single,
            0,
            vec2(5.0, 5.0),
        );
        assert_eq!(tiny, ZOOM_MIN);
    }

    #[test]
    fn fit_uses_the_largest_page_in_continuous_mode() {
        let small = PageSize {
            width: 300.0,
            height: 400.0,
        };
        let pages = [small, a4()];
        let vp = vec2(1000.0, 700.0);
        let c = effective_percent(ZoomMode::FitWidth, &pages, ViewMode::Continuous, 0, vp);
        let s = effective_percent(ZoomMode::FitWidth, &pages, ViewMode::Single, 0, vp);
        assert!(
            c < s,
            "continuous fits the A4 page, single fits the small one"
        );
    }

    #[test]
    fn zoom_steps() {
        assert_eq!(step_zoom(100.0, true), 125.0);
        assert_eq!(step_zoom(100.0, false), 75.0);
        assert_eq!(step_zoom(87.3, true), 100.0);
        assert_eq!(step_zoom(87.3, false), 75.0);
        assert_eq!(step_zoom(800.0, true), 800.0);
        assert_eq!(step_zoom(10.0, false), 10.0);
    }

    #[test]
    fn zoom_config_roundtrip() {
        for z in [
            ZoomMode::FitPage,
            ZoomMode::FitWidth,
            ZoomMode::Percent(125.0),
        ] {
            let (m, p) = z.to_config();
            assert_eq!(ZoomMode::from_config(m, p), z);
        }
        assert_eq!(
            ZoomMode::from_config("percent", 99999.0),
            ZoomMode::Percent(ZOOM_MAX)
        );
    }

    #[test]
    fn continuous_layout_stacks_and_centres() {
        let pages = [a4(), a4(), a4()];
        let l = Layout::new(&pages, ViewMode::Continuous, 0, 100.0, 1.0, 1200.0);
        assert_eq!((l.first, l.rects.len()), (0, 3));
        assert_eq!(l.content.x, 1200.0, "never narrower than the viewport");
        let r0 = l.rects[0];
        assert_eq!(r0.min.y, PAGE_GAP);
        assert!((r0.center().x - 600.0).abs() < 1.0, "centred");
        assert_eq!(l.rects[1].min.y, r0.max.y + PAGE_GAP);
        assert_eq!(l.content.y, l.rects[2].max.y + PAGE_GAP);
        // A viewport narrower than the page makes the content wider (horizontal scrolling).
        let n = Layout::new(&pages, ViewMode::Continuous, 0, 100.0, 1.0, 400.0);
        assert_eq!(n.content.x, 793.0 + 2.0 * PAGE_GAP);
        assert_eq!(n.rects[0].min.x, PAGE_GAP);
    }

    #[test]
    fn single_layout_has_only_the_current_page() {
        let pages = [a4(), a4(), a4()];
        let l = Layout::new(&pages, ViewMode::Single, 2, 100.0, 1.0, 1200.0);
        assert_eq!((l.first, l.rects.len()), (2, 1));
        assert!(l.page_rect(1).is_none() && l.page_rect(2).is_some());
        assert_eq!(l.visible(0.0, 5000.0), 2..3);
    }

    #[test]
    fn visible_and_page_at() {
        let pages = [a4(); 10];
        let l = Layout::new(&pages, ViewMode::Continuous, 0, 100.0, 1.0, 1000.0);
        let h = l.rects[0].height();
        let step = h + PAGE_GAP;
        assert_eq!(l.visible(0.0, 100.0), 0..1);
        assert_eq!(
            l.visible(step - 5.0, step + 15.0),
            0..2,
            "end of 0 and start of 1"
        );
        assert_eq!(
            l.visible(step - 5.0, step + 5.0),
            0..1,
            "only the gap below page 0 is shown"
        );
        assert_eq!(l.visible(step * 3.0 + 20.0, step * 4.0 + 20.0), 3..5);
        assert_eq!(l.visible(1e9, 1e9 + 1.0).len(), 0);
        assert_eq!(l.page_at(0.0), 0);
        assert_eq!(l.page_at(step * 2.0 + h / 2.0), 2);
        assert_eq!(l.page_at(1e9), 9);
    }

    /// Short pages (zoomed out): the page that fills most of the view is the current one, and a
    /// page scrolled to the top of the view is current even when the next ones are also visible.
    #[test]
    fn most_visible_page() {
        let small = PageSize {
            width: 200.0,
            height: 100.0,
        };
        let pages = [small; 10];
        let l = Layout::new(&pages, ViewMode::Continuous, 0, 100.0, 1.0, 400.0);
        let step = l.rects[1].min.y - l.rects[0].min.y;
        let h = l.rects[0].height();
        // Several equal pages fit in the view: the topmost one is the current page.
        let top = l.rects[3].min.y - PAGE_GAP;
        assert_eq!(l.most_visible(top, top + 5.0 * step), 3);
        // Pages of slightly different heights do not change that (a scan is a few pixels taller).
        let mut uneven = pages;
        uneven[1].height = 103.0;
        uneven[2].height = 106.0;
        let l2 = Layout::new(&uneven, ViewMode::Continuous, 0, 100.0, 1.0, 400.0);
        assert_eq!(l2.most_visible(0.0, 4.0 * step), 0);
        // Scrolled so that page 4 fills most of the view.
        let y0 = l.rects[4].min.y - 5.0;
        assert_eq!(l.most_visible(y0, y0 + h * 0.8), 4);
        // Only the gap shows: the nearest page.
        let gap = l.rects[2].max.y + PAGE_GAP / 2.0;
        assert!([2, 3].contains(&l.most_visible(gap - 1.0, gap + 1.0)));
        // Past the end.
        assert_eq!(l.most_visible(1e9, 1e9 + 10.0), 9);
    }

    #[test]
    fn tiles_cover_the_area_exactly() {
        // Page 1100 x 700 px: 3 x 2 tiles of 512 (the last ones are smaller).
        let all = tiles_in(1100, 700, -50.0, -50.0, 5000.0, 5000.0);
        assert_eq!(all.len(), 6);
        assert_eq!(
            all[2],
            Tile {
                x: 1024,
                y: 0,
                w: 76,
                h: 512
            }
        );
        assert_eq!(
            all[5],
            Tile {
                x: 1024,
                y: 512,
                w: 76,
                h: 188
            }
        );
        // Only the tiles that touch the area.
        let part = tiles_in(1100, 700, 600.0, 100.0, 700.0, 200.0);
        assert_eq!(
            part,
            vec![Tile {
                x: 512,
                y: 0,
                w: 512,
                h: 512
            }]
        );
        // The border of a tile belongs to the next one only when the area really enters it.
        assert_eq!(tiles_in(1100, 700, 0.0, 0.0, 512.0, 512.0).len(), 1);
        assert_eq!(tiles_in(1100, 700, 0.0, 0.0, 512.5, 512.0).len(), 2);
        // An area outside the page has no tiles.
        assert!(tiles_in(1100, 700, 2000.0, 0.0, 3000.0, 100.0).is_empty());
        assert!(tiles_in(1100, 700, 0.0, -100.0, 100.0, -1.0).is_empty());
        // The tiles never leave the page.
        for t in all {
            assert!(t.x + t.w <= 1100 && t.y + t.h <= 700 && t.w > 0 && t.h > 0);
        }
    }

    fn spec(doc: DocId, page: usize, width: u32, dark: Dark) -> RenderSpec {
        RenderSpec {
            doc,
            page,
            width,
            height: width * 2,
            tile: Tile {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            },
            dark,
            revision: 0,
        }
    }

    #[test]
    fn a_tile_lies_at_the_same_fractions_whatever_the_zoom() {
        let tile = Tile {
            x: 512,
            y: 512,
            w: 100,
            h: 200,
        };
        let r = tile_fractions(tile, 1024, 2048);
        assert_eq!(
            (r.min, r.max),
            (pos2(0.5, 0.25), pos2(612.0 / 1024.0, 712.0 / 2048.0))
        );
        assert_eq!(
            tile_fractions(tile, 0, 0).min,
            pos2(512.0, 512.0),
            "no division by zero"
        );
    }

    #[test]
    fn the_shape_check_tolerates_rounding_but_not_another_page() {
        assert!(same_shape(793, 1123, (397, 562)));
        assert!(same_shape(79, 112, (80, 113)));
        assert!(!same_shape(1123, 793, (793, 1123)), "a turned page");
    }

    #[test]
    fn placeholders_are_the_other_zooms_of_that_page_furthest_first() {
        let (doc, other) = (1, 2);
        let cached = [
            spec(doc, 3, 1000, Dark::Off),
            spec(doc, 3, 400, Dark::Off),
            spec(doc, 3, 800, Dark::Off), // the current zoom: no stand-in for itself
            spec(doc, 3, 1500, Dark::Off),
            spec(doc, 4, 1000, Dark::Off),   // another page
            spec(other, 3, 1000, Dark::Off), // another document
        ];
        let found = placeholders(cached.iter(), doc, 3, Dark::Off, (800, 1600), 0);
        let widths: Vec<u32> = found.iter().map(|k| k.width).collect();
        assert_eq!(widths, vec![400, 1500, 1000]);
        let dark = [spec(doc, 3, 1000, Dark::Invert)];
        assert!(placeholders(dark.iter(), doc, 3, Dark::Off, (800, 1600), 0).is_empty());
    }

    #[test]
    fn a_changed_page_shows_its_old_tiles_until_the_new_ones() {
        let old = |revision| RenderSpec {
            revision,
            ..spec(1, 0, 800, Dark::Off)
        };
        let cached = [old(2), old(1), spec(1, 0, 400, Dark::Off)];
        let found = placeholders(cached.iter(), 1, 0, Dark::Off, (800, 1600), 3);
        let drawn: Vec<(u32, u32)> = found.iter().map(|k| (k.width, k.revision)).collect();
        assert_eq!(drawn, [(400, 0), (800, 1), (800, 2)]);
    }
}
