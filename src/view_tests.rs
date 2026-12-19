//! Tests of `view.rs`.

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
    let fw = effective_percent(
        ZoomMode::FitWidth,
        &pages,
        ViewMode::Continuous,
        0,
        false,
        vp,
    );
    // The page plus its margins fills the width exactly.
    assert!((595.0 * scale(fw) + 2.0 * PAGE_GAP - 1000.0).abs() < 0.5);
    let fp = effective_percent(ZoomMode::FitPage, &pages, ViewMode::Single, 0, false, vp);
    assert!(
        (842.0 * scale(fp) + 2.0 * PAGE_GAP - 700.0).abs() < 0.5,
        "height limits"
    );
    assert_eq!(
        effective_percent(
            ZoomMode::Percent(150.0),
            &pages,
            ViewMode::Single,
            0,
            false,
            vp
        ),
        150.0
    );
    // Tiny viewports stay inside the zoom range.
    let tiny = effective_percent(
        ZoomMode::FitWidth,
        &pages,
        ViewMode::Single,
        0,
        false,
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
    let c = effective_percent(
        ZoomMode::FitWidth,
        &pages,
        ViewMode::Continuous,
        0,
        false,
        vp,
    );
    let s = effective_percent(ZoomMode::FitWidth, &pages, ViewMode::Single, 0, false, vp);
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
    let l = Layout::new(&pages, ViewMode::Continuous, 0, false, 100.0, 1.0, 1200.0);
    assert_eq!((l.first, l.rects.len()), (0, 3));
    assert_eq!(l.content.x, 1200.0, "never narrower than the viewport");
    let r0 = l.rects[0];
    assert_eq!(r0.min.y, PAGE_GAP);
    assert!((r0.center().x - 600.0).abs() < 1.0, "centred");
    assert_eq!(l.rects[1].min.y, r0.max.y + PAGE_GAP);
    assert_eq!(l.content.y, l.rects[2].max.y + PAGE_GAP);
    // A viewport narrower than the page makes the content wider (horizontal scrolling).
    let n = Layout::new(&pages, ViewMode::Continuous, 0, false, 100.0, 1.0, 400.0);
    assert_eq!(n.content.x, 793.0 + 2.0 * PAGE_GAP);
    assert_eq!(n.rects[0].min.x, PAGE_GAP);
}

#[test]
fn single_layout_has_only_the_current_page() {
    let pages = [a4(), a4(), a4()];
    let l = Layout::new(&pages, ViewMode::Single, 2, false, 100.0, 1.0, 1200.0);
    assert_eq!((l.first, l.rects.len()), (2, 1));
    assert!(l.page_rect(1).is_none() && l.page_rect(2).is_some());
    assert_eq!(l.visible(0.0, 5000.0), 2..3);
}

#[test]
fn visible_and_page_at() {
    let pages = [a4(); 10];
    let l = Layout::new(&pages, ViewMode::Continuous, 0, false, 100.0, 1.0, 1000.0);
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
    let l = Layout::new(&pages, ViewMode::Continuous, 0, false, 100.0, 1.0, 400.0);
    let step = l.rects[1].min.y - l.rects[0].min.y;
    let h = l.rects[0].height();
    // Several equal pages fit in the view: the topmost one is the current page.
    let top = l.rects[3].min.y - PAGE_GAP;
    assert_eq!(l.most_visible(top, top + 5.0 * step), 3);
    // Pages of slightly different heights do not change that (a scan is a few pixels taller).
    let mut uneven = pages;
    uneven[1].height = 103.0;
    uneven[2].height = 106.0;
    let l2 = Layout::new(&uneven, ViewMode::Continuous, 0, false, 100.0, 1.0, 400.0);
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
        turn: crate::pageview::Turn::R0,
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
    let found = placeholders(cached.iter(), doc, 3, Dark::Off, (800, 1600), 0, Turn::R0);
    let widths: Vec<u32> = found.iter().map(|k| k.width).collect();
    assert_eq!(widths, vec![400, 1500, 1000]);
    let dark = [spec(doc, 3, 1000, Dark::Invert)];
    assert!(placeholders(dark.iter(), doc, 3, Dark::Off, (800, 1600), 0, Turn::R0).is_empty());
}

#[test]
fn placeholders_are_of_the_same_turn_of_the_view() {
    // Turned by 180° the page has the same shape, but a tile shows another part of it (#113).
    let upside_down = RenderSpec {
        turn: Turn::R180,
        ..spec(1, 3, 1000, Dark::Off)
    };
    let cached = [upside_down, spec(1, 3, 400, Dark::Off)];
    let upright = placeholders(cached.iter(), 1, 3, Dark::Off, (800, 1600), 0, Turn::R0);
    assert_eq!(upright.iter().map(|k| k.width).collect::<Vec<_>>(), [400]);
    let turned = placeholders(cached.iter(), 1, 3, Dark::Off, (800, 1600), 0, Turn::R180);
    assert_eq!(turned, [upside_down]);
}

#[test]
fn a_changed_page_shows_its_old_tiles_until_the_new_ones() {
    let old = |revision| RenderSpec {
        revision,
        ..spec(1, 0, 800, Dark::Off)
    };
    let cached = [old(2), old(1), spec(1, 0, 400, Dark::Off)];
    let found = placeholders(cached.iter(), 1, 0, Dark::Off, (800, 1600), 3, Turn::R0);
    let drawn: Vec<(u32, u32)> = found.iter().map(|k| (k.width, k.revision)).collect();
    assert_eq!(drawn, [(400, 0), (800, 1), (800, 2)]);
}

// ---- two pages side by side (#112) ----------------------------------------------------------

fn landscape() -> PageSize {
    PageSize {
        width: 842.0,
        height: 595.0,
    }
}

#[test]
fn view_mode_flags_and_names() {
    for m in [
        ViewMode::Single,
        ViewMode::Continuous,
        ViewMode::TwoPages,
        ViewMode::TwoPagesContinuous,
    ] {
        assert_eq!(ViewMode::from_flags(m.scrolls(), m.two_pages()), m);
        assert_eq!(ViewMode::from_config(m.to_config()), Some(m));
    }
    assert_eq!(ViewMode::from_config(""), None);
    assert!(ViewMode::TwoPagesContinuous.scrolls() && !ViewMode::TwoPages.scrolls());
}

#[test]
fn spreads_with_and_without_a_cover_page() {
    let s = |page, count, cover| spread_of(page, count, true, cover);
    // Without a cover: (0, 1), (2, 3), (4).
    assert_eq!([s(0, 5, false), s(1, 5, false)], [0..2, 0..2]);
    assert_eq!([s(3, 5, false), s(4, 5, false)], [2..4, 4..5]);
    assert_eq!(s(3, 4, false), 2..4, "an even count has no page left over");
    // With a cover: (0), (1, 2), (3, 4), and with an even count (0), (1, 2), (3).
    assert_eq!(
        [s(0, 5, true), s(1, 5, true), s(2, 5, true)],
        [0..1, 1..3, 1..3]
    );
    assert_eq!(s(4, 5, true), 3..5);
    assert_eq!(s(3, 4, true), 3..4);
    // Empty and one-page documents, a page past the end.
    assert_eq!([s(0, 0, false), s(0, 0, true)], [0..0, 0..0]);
    assert_eq!([s(0, 1, false), s(0, 1, true)], [0..1, 0..1]);
    assert_eq!(s(99, 5, false), 4..5);
    // One-page modes: the page itself.
    assert_eq!(spread_of(3, 5, false, true), 3..4);
}

#[test]
fn stepping_moves_by_spreads() {
    let step = |page, delta, count, cover| step_spread(page, delta, count, true, cover);
    assert_eq!(
        [
            step(0, 1, 5, false),
            step(2, 1, 5, false),
            step(4, 1, 5, false)
        ],
        [2, 4, 4]
    );
    assert_eq!(step(1, 1, 5, false), 2, "from the right page of a spread");
    assert_eq!([step(4, -1, 5, false), step(3, -1, 5, false)], [2, 0]);
    assert_eq!(step(1, -1, 5, false), 1, "nothing before the first spread");
    assert_eq!(
        [
            step(0, 1, 4, true),
            step(1, 1, 4, true),
            step(3, 1, 4, true)
        ],
        [1, 3, 3]
    );
    assert_eq!([step(3, -1, 4, true), step(2, -1, 4, true)], [1, 0]);
    assert_eq!(step(0, 2, 6, true), 3, "two spreads at once");
    assert_eq!(step(0, 1, 0, false), 0, "an empty document");
    // One-page modes move by a page.
    assert_eq!(step_spread(3, 1, 5, false, false), 4);
    assert_eq!(step_spread(3, -1, 5, false, false), 2);
}

#[test]
fn two_page_rows_without_a_cover() {
    let pages = [a4(); 3];
    let l = Layout::new(
        &pages,
        ViewMode::TwoPagesContinuous,
        0,
        false,
        100.0,
        1.0,
        400.0,
    );
    let pages_of: Vec<_> = l.rows.iter().map(|r| r.pages.clone()).collect();
    assert_eq!(pages_of, [0..2, 2..3]);
    assert_eq!(l.rects.len(), 3);
    let (r0, r1, r2) = (l.rects[0], l.rects[1], l.rects[2]);
    assert_eq!(l.content.x, 2.0 * 793.0 + 3.0 * PAGE_GAP);
    assert_eq!(
        (r0.min.x, r1.min.x),
        (PAGE_GAP, PAGE_GAP + 793.0 + PAGE_GAP)
    );
    assert_eq!(r0.min.y, r1.min.y);
    // The page left over at the end stays on the left.
    assert_eq!(r2.min.x, r0.min.x);
    assert_eq!(l.rows[1].top, l.rows[0].bottom + PAGE_GAP);
    assert_eq!(r2.min.y, l.rows[1].top);
    assert_eq!(l.content.y, l.rows[1].bottom + PAGE_GAP);
    assert_eq!(l.row_top(1), Some(l.rows[0].top));
    // A wide viewport centres the pair as one unit.
    let w = Layout::new(
        &pages,
        ViewMode::TwoPagesContinuous,
        0,
        false,
        100.0,
        1.0,
        3000.0,
    );
    let pair = w.rects[1].max.x - w.rects[0].min.x;
    assert!((w.rects[0].min.x - (3000.0 - pair) / 2.0).abs() < 1.0);
}

#[test]
fn two_page_rows_with_a_cover() {
    let pages = [a4(); 4];
    let l = Layout::new(
        &pages,
        ViewMode::TwoPagesContinuous,
        0,
        true,
        100.0,
        1.0,
        400.0,
    );
    let pages_of: Vec<_> = l.rows.iter().map(|r| r.pages.clone()).collect();
    assert_eq!(pages_of, [0..1, 1..3, 3..4]);
    // The cover page is on the right, the last page alone on the left.
    assert_eq!(l.rects[0].min.x, l.rects[2].min.x);
    assert_eq!(l.rects[3].min.x, l.rects[1].min.x);
    assert!(l.rects[1].min.x < l.rects[2].min.x);
}

#[test]
fn a_row_of_pages_of_different_sizes() {
    // A landscape and a portrait page in one row: the row is as high as the portrait page, the
    // landscape page is centred in it.
    let pages = [landscape(), a4()];
    let l = Layout::new(&pages, ViewMode::TwoPages, 0, false, 100.0, 1.0, 400.0);
    let (left, right) = (l.rects[0], l.rects[1]);
    assert_eq!(l.rows[0].bottom - l.rows[0].top, right.height());
    assert_eq!(right.min.y, l.rows[0].top);
    assert!((left.center().y - right.center().y).abs() <= 0.5);
    assert_eq!(right.min.x, left.max.x + PAGE_GAP);
    assert_eq!(l.content.x, left.width() + right.width() + 3.0 * PAGE_GAP);
}

#[test]
fn two_pages_lays_out_only_the_spread_of_the_current_page() {
    let pages = [a4(); 5];
    let l = Layout::new(&pages, ViewMode::TwoPages, 3, false, 100.0, 1.0, 1200.0);
    assert_eq!((l.first, l.rects.len()), (2, 2));
    assert_eq!(l.visible(0.0, 5000.0), 2..4);
    assert_eq!(l.page_at(1e9), 2, "the first page of the row");
    let last = Layout::new(&pages, ViewMode::TwoPages, 4, false, 100.0, 1.0, 1200.0);
    assert_eq!((last.first, last.rects.len()), (4, 1));
    let cover = Layout::new(&pages, ViewMode::TwoPages, 2, true, 100.0, 1.0, 1200.0);
    assert_eq!((cover.first, cover.rects.len()), (1, 2));
}

#[test]
fn visible_and_current_in_two_page_rows() {
    let pages = [a4(); 6];
    let l = Layout::new(
        &pages,
        ViewMode::TwoPagesContinuous,
        0,
        false,
        100.0,
        1.0,
        1000.0,
    );
    let row = |i: usize| l.rows[i].clone();
    assert_eq!(l.visible(0.0, 100.0), 0..2);
    assert_eq!(l.visible(row(1).top + 5.0, row(1).bottom - 5.0), 2..4);
    assert_eq!(l.visible(row(0).bottom - 5.0, row(1).top + 5.0), 0..4);
    assert_eq!(l.visible(1e9, 1e9 + 1.0).len(), 0);
    assert_eq!(l.page_at(0.0), 0);
    assert_eq!(l.page_at((row(1).top + row(1).bottom) / 2.0), 2);
    assert_eq!(l.page_at(1e9), 4);
    let top = row(1).top - PAGE_GAP;
    assert_eq!(l.most_visible(top, top + 300.0), 2);
    assert_eq!(l.most_visible(1e9, 1e9 + 10.0), 4);
}

#[test]
fn fit_modes_count_both_pages() {
    let vp = vec2(1000.0, 700.0);
    let pages = [a4(), a4(), a4()];
    let fw = effective_percent(ZoomMode::FitWidth, &pages, ViewMode::TwoPages, 0, false, vp);
    assert!((2.0 * 595.0 * scale(fw) + 3.0 * PAGE_GAP - 1000.0).abs() < 0.5);
    // The spread with the cover page alone counts as wide as a pair (its empty slot).
    let alone = effective_percent(ZoomMode::FitWidth, &pages, ViewMode::TwoPages, 0, true, vp);
    assert!((alone - fw).abs() < 0.01);
    let fp = effective_percent(ZoomMode::FitPage, &pages, ViewMode::TwoPages, 0, false, vp);
    assert!(fp <= fw && (842.0 * scale(fp) + 2.0 * PAGE_GAP - 700.0).abs() < 0.5);
    // Two Pages fits the spread shown, the continuous mode the widest row of the document.
    let small = PageSize {
        width: 300.0,
        height: 400.0,
    };
    let mixed = [small, small, landscape(), a4()];
    let spread = effective_percent(ZoomMode::FitWidth, &mixed, ViewMode::TwoPages, 0, false, vp);
    let all = effective_percent(
        ZoomMode::FitWidth,
        &mixed,
        ViewMode::TwoPagesContinuous,
        0,
        false,
        vp,
    );
    assert!((2.0 * 300.0 * scale(spread) + 3.0 * PAGE_GAP - 1000.0).abs() < 0.5);
    assert!((1437.0 * scale(all) + 3.0 * PAGE_GAP - 1000.0).abs() < 0.5);
}

fn directed(pages: &[PageSize], view: ViewMode, current: usize, cover: bool, rtl: bool) -> Layout {
    Layout::directed(pages, view, current, cover, rtl, 100.0, 1.0, 1000.0)
}

#[test]
fn right_to_left_swaps_the_two_pages_of_a_row() {
    let pages = [a4(); 4];
    let ltr = directed(&pages, ViewMode::TwoPagesContinuous, 0, false, false);
    let rtl = directed(&pages, ViewMode::TwoPagesContinuous, 0, false, true);
    for row in 0..2 {
        let (a, b) = (row * 2, row * 2 + 1);
        assert_eq!(ltr.rects[a].min.x, rtl.rects[b].min.x);
        assert_eq!(ltr.rects[b].min.x, rtl.rects[a].min.x);
        assert!(
            rtl.rects[a].min.x > rtl.rects[b].min.x,
            "page 1 on the right"
        );
        assert_eq!(ltr.rects[a].min.y, rtl.rects[a].min.y);
    }
    assert_eq!(ltr.content, rtl.content);
    assert_eq!(ltr.rows, rtl.rows, "the order of the pages does not change");
}

#[test]
fn right_to_left_with_pages_of_different_sizes() {
    let pages = [landscape(), a4()];
    let l = directed(&pages, ViewMode::TwoPages, 0, false, true);
    let (first, second) = (l.rects[0], l.rects[1]);
    assert_eq!(first.min.x, second.max.x + PAGE_GAP);
    assert_eq!(l.content.x, first.width() + second.width() + 3.0 * PAGE_GAP);
    assert_eq!(
        second.min.x,
        PAGE_GAP.max((1000.0 - l.content.x) / 2.0 + PAGE_GAP)
    );
}

#[test]
fn right_to_left_pages_alone_keep_the_mirrored_side() {
    let pages = [a4(); 4];
    // Without a cover the last page of an odd book is alone: on the right, like the left page of
    // the pair seen from the other side.
    let odd = [a4(); 3];
    let ltr = directed(&odd, ViewMode::TwoPages, 2, false, false);
    let rtl = directed(&odd, ViewMode::TwoPages, 2, false, true);
    assert_eq!(
        ltr.rects[0].min.x,
        PAGE_GAP.max((1000.0 - ltr.content.x) / 2.0 + PAGE_GAP)
    );
    assert!(
        rtl.rects[0].min.x > ltr.rects[0].min.x,
        "alone on the right"
    );
    // With a cover the first page is alone: on the right in LTR, on the left in RTL.
    let ltr = directed(&pages, ViewMode::TwoPages, 0, true, false);
    let rtl = directed(&pages, ViewMode::TwoPages, 0, true, true);
    assert!(ltr.rects[0].min.x > rtl.rects[0].min.x);
    // The last page of an even book with a cover is alone: on the right in RTL.
    let ltr = directed(&pages, ViewMode::TwoPages, 3, true, false);
    let rtl = directed(&pages, ViewMode::TwoPages, 3, true, true);
    assert!(rtl.rects[0].min.x > ltr.rects[0].min.x);
}

#[test]
fn right_to_left_does_not_change_page_lookup_or_one_page_modes() {
    let pages = [a4(); 5];
    let ltr = directed(&pages, ViewMode::TwoPagesContinuous, 0, true, false);
    let rtl = directed(&pages, ViewMode::TwoPagesContinuous, 0, true, true);
    assert_eq!(ltr.visible(0.0, 1e9), rtl.visible(0.0, 1e9));
    for y in [0.0, 500.0, 1500.0, 1e9] {
        assert_eq!(ltr.page_at(y), rtl.page_at(y));
        assert_eq!(
            ltr.most_visible(y, y + 300.0),
            rtl.most_visible(y, y + 300.0)
        );
    }
    for view in [ViewMode::Single, ViewMode::Continuous] {
        assert_eq!(
            directed(&pages, view, 1, false, false),
            directed(&pages, view, 1, false, true)
        );
    }
}

/// Back / Forward (#167): a place whose top edge shows only a strip or the gap of page 3 while
/// page 4 fills the view makes page 4 current; a link keeps its target page.
#[test]
fn page_after_jump_restored_place() {
    let page = PageSize {
        width: 200.0,
        height: 400.0,
    };
    let pages = [page; 10];
    let l = Layout::new(&pages, ViewMode::Continuous, 0, false, 100.0, 1.0, 400.0);
    let h = l.rects[0].height();
    // Only a 10 px strip of page 3 at the top, the rest of the view is page 4.
    let y0 = l.rects[3].max.y - 10.0;
    let y1 = y0 + h * 0.9;
    assert_eq!(l.page_at(y0), 3);
    assert_eq!(super::page_after_jump(&l, 3, true, y0, y1), 4);
    // The gap above page 4 at the top.
    let y0 = l.rects[4].min.y - PAGE_GAP / 2.0;
    assert_eq!(super::page_after_jump(&l, 3, true, y0, y0 + h * 0.9), 4);
    // A link or a bookmark keeps the page it went to.
    assert_eq!(super::page_after_jump(&l, 3, false, y0, y0 + h * 0.9), 3);
    // A restored place whose top page fills the view stays.
    let y0 = l.rects[2].min.y;
    assert_eq!(super::page_after_jump(&l, 2, true, y0, y0 + h * 0.9), 2);
}

/// A book of `n` pages that differ in size (#180): a mix of A4, wide and small pages.
fn book(n: usize) -> Vec<PageSize> {
    (0..n)
        .map(|i| match i % 7 {
            0 => PageSize {
                width: 842.0,
                height: 595.0,
            },
            3 => PageSize {
                width: 300.0,
                height: 400.0,
            },
            _ => a4(),
        })
        .collect()
}

/// What the view does when its size changes with a fit zoom: the layout of the last frame, the
/// scroll that keeps the middle (`keep_middle`) and the page that is current at the new scroll.
fn resize(
    pages: &[PageSize],
    view: ViewMode,
    mode: ZoomMode,
    page: usize,
    from: Vec2,
    to: Vec2,
) -> usize {
    let layout_for = |current: usize, size: Vec2| {
        let percent = effective_percent(mode, pages, view, current, false, size);
        Layout::new(pages, view, current, false, percent, 1.0, size.x)
    };
    let old = layout_for(page, from);
    let top = old.row_top(page).map_or(0.0, |t| t - PAGE_GAP);
    let scroll = vec2(0.0, top);
    let middle = old.anchor_at(scroll.y + from.y / 2.0);
    let new = layout_for(page, to);
    let jump = keep_middle(middle, (scroll, old.content, from), &new, to);
    new.most_visible(jump.y, jump.y + to.y)
}

#[test]
fn maximising_the_window_keeps_the_page_with_fit_page() {
    let pages = book(314);
    for (view, mode) in [
        (ViewMode::Continuous, ZoomMode::FitPage),
        (ViewMode::Continuous, ZoomMode::FitWidth),
        (ViewMode::TwoPagesContinuous, ZoomMode::FitPage),
        (ViewMode::Single, ZoomMode::FitPage),
    ] {
        for page in [0, 1, 50, 112, 200, 313] {
            for (from, to) in [
                (vec2(700.0, 450.0), vec2(1900.0, 1000.0)),
                (vec2(1900.0, 1000.0), vec2(700.0, 450.0)),
                (vec2(1200.0, 800.0), vec2(1150.0, 800.0)),
            ] {
                let page = if view.two_pages() { page & !1 } else { page };
                assert_eq!(
                    resize(&pages, view, mode, page, from, to),
                    page,
                    "{view:?} {mode:?} page {page} {from:?} -> {to:?}"
                );
            }
        }
    }
}

#[test]
fn the_old_size_of_the_view_decides_where_the_middle_was() {
    // The middle of the old view is found with the old size: a window that grew by 1000 points
    // does not move the middle by 500 points of the old zoom.
    let pages = book(50);
    let (from, to) = (vec2(800.0, 400.0), vec2(800.0, 1400.0));
    let old = Layout::new(&pages, ViewMode::Continuous, 20, false, 50.0, 1.0, from.x);
    let scroll = vec2(0.0, old.row_top(20).unwrap());
    let middle = old.anchor_at(scroll.y + from.y / 2.0);
    // Same zoom, so the layout does not change: the middle stays where it was.
    let jump = keep_middle(middle, (scroll, old.content, from), &old, to);
    assert!((jump.y + to.y / 2.0 - (scroll.y + from.y / 2.0)).abs() < 0.01);
}

#[test]
fn an_anchor_survives_a_zoom_and_the_gaps() {
    let pages = book(30);
    let layout = |percent| Layout::new(&pages, ViewMode::Continuous, 0, false, percent, 1.0, 600.0);
    let (small, big) = (layout(40.0), layout(300.0));
    for page in [0, 3, 10, 29] {
        let row = &small.rows[page];
        for frac in [0.0f32, 0.25, 1.0] {
            let y = row.top + frac * (row.bottom - row.top);
            let anchor = small.anchor_at(y).unwrap();
            assert_eq!(anchor.page, page);
            let back = big.y_of(&anchor).unwrap();
            let again = big.anchor_at(back).unwrap();
            assert_eq!(again.page, page);
            assert!((again.frac - frac).abs() < 0.001, "{again:?} {frac}");
        }
    }
    // In the gap above a page and beyond the last one: the same distance in pixels.
    let gap = small.rows[5].top - 4.0;
    let anchor = small.anchor_at(gap).unwrap();
    assert_eq!((anchor.page, anchor.frac, anchor.px), (5, 0.0, -4.0));
    assert_eq!(big.y_of(&anchor), Some(big.rows[5].top - 4.0));
    let end = small.content.y + 3.0;
    assert_eq!(small.anchor_at(end).unwrap().page, 29);
    assert!(
        Layout::new(&[], ViewMode::Continuous, 0, false, 50.0, 1.0, 600.0)
            .anchor_at(10.0)
            .is_none()
    );
}
