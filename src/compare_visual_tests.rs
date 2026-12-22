use super::*;
use crate::compare::Side;
use crate::compare_visual_synth::{Edit, Scan, page, scan, thumb};

const W: usize = 583;
const H: usize = 826;
/// The size of such a page in points (100 dpi gives exactly W x H pixels).
const SIZE: (f32, f32) = (W as f32 * 0.72, H as f32 * 0.72);

/// A document of pictures: the pictures a page gives at any size.
struct Doc(Vec<Grey>);

fn run(older: &Doc, newer: &Doc, cancel: &dyn Fn() -> bool) -> Result<Comparison, CompareError> {
    let sizes = [vec![SIZE; older.0.len()], vec![SIZE; newer.0.len()]];
    let pictures = |side: usize, page: usize, w: u32, h: u32| {
        let doc = if side == 0 { older } else { newer };
        let g = doc.0.get(page)?;
        Some(if g.w == w as usize && g.h == h as usize {
            g.clone()
        } else {
            thumb(g, w as usize, h as usize)
        })
    };
    compare_visual([&sizes[0], &sizes[1]], &pictures, cancel, &mut |_| {})
}

fn never() -> bool {
    false
}

fn kinds(c: &Comparison) -> Vec<Kind> {
    c.changes.iter().map(|c| c.kind).collect()
}

/// Pages 1..=n as digital pictures.
fn pages(ids: &[u64]) -> Vec<Grey> {
    ids.iter().map(|&n| page(n, W, H, &[]).img).collect()
}

/// A second scan of every picture.
fn scanned(pages: &[Grey], turn: f64) -> Vec<Grey> {
    pages
        .iter()
        .enumerate()
        .map(|(i, g)| scan(g, &Scan::typical(turn), 500 + i as u64))
        .collect()
}

#[test]
fn two_scans_of_a_document_have_no_differences() {
    let ids = [1, 2, 3, 4, 5];
    let digital = pages(&ids);
    let first = scanned(&digital, -0.8);
    let second = scanned(&digital, 1.3);
    let c = run(&Doc(first), &Doc(second), &never).unwrap();
    assert!(c.changes.is_empty(), "{:?}", c.changes);
    assert!(c.visual.is_some());
}

#[test]
fn scans_with_looks_of_their_own_have_no_differences_and_find_one_change() {
    for seed in 1..=3u64 {
        let ids = [1 + seed, 2 + seed, 3 + seed, 4 + seed];
        let digital = pages(&ids);
        let own = |pages: &[Grey], first: u64| -> Vec<Grey> {
            pages
                .iter()
                .enumerate()
                .map(|(i, g)| scan(g, &Scan::random(first + i as u64), first * 7 + i as u64))
                .collect()
        };
        let (older, newer) = (own(&digital, seed * 10), own(&digital, seed * 10 + 5));
        let c = run(&Doc(older.clone()), &Doc(newer), &never).unwrap();
        assert!(c.changes.is_empty(), "seed {seed}: {:?}", c.changes);
        // One paragraph of page 3 changed and one page inserted at the end.
        let mut edited = digital.clone();
        edited[2] = page(ids[2], W, H, &[Edit::Paragraph(1)]).img;
        edited.push(page(99, W, H, &[]).img);
        let newer = own(&edited, seed * 10 + 5);
        let c = run(&Doc(older), &Doc(newer), &never).unwrap();
        assert_eq!(
            kinds(&c),
            [Kind::Changed, Kind::PagesAdded],
            "seed {seed}: {:?}",
            c.changes
        );
        assert_eq!(c.changes[0].a_pages, 2..3);
    }
}

#[test]
fn one_changed_paragraph_and_one_inserted_page_are_two_entries() {
    let ids = [1, 2, 3, 4, 5, 6];
    let older = scanned(&pages(&ids), 0.5);
    let mut newer_pages = pages(&ids);
    newer_pages[2] = page(3, W, H, &[Edit::Paragraph(2)]).img;
    newer_pages.insert(4, page(77, W, H, &[]).img);
    let newer = scanned(&newer_pages, -0.7);
    let c = run(&Doc(older), &Doc(newer), &never).unwrap();
    assert_eq!(
        kinds(&c),
        [Kind::Changed, Kind::PagesAdded],
        "{:?}",
        c.changes
    );
    let visual = c.visual.as_ref().unwrap();
    // The change is on page 3 of both; the box is the same place on both pages.
    assert_eq!(c.changes[0].a_pages, 2..3);
    assert_eq!(c.changes[0].b_pages, 2..3);
    let boxes = visual.boxes[0];
    assert!(boxes[0].is_some() && boxes[1].is_some());
    assert_eq!(c.changes[1].b_pages, 4..5);
    // Marks: a box on page 3 of both, a whole page on page 5 of the newer one only.
    let (older_marks, newer_marks) = (c.marks(Side::Older), c.marks(Side::Newer));
    assert_eq!(older_marks.keys().copied().collect::<Vec<_>>(), [2]);
    assert_eq!(newer_marks.keys().copied().collect::<Vec<_>>(), [2, 4]);
    assert_eq!(newer_marks[&4][0].rect.x1, SIZE.0);
    // The place of the whole pages on the side that has none is only a page.
    assert!(c.place_at(1, Side::Older).is_none());
    assert_eq!(c.place_at(1, Side::Newer).unwrap().0, 4);
    assert_eq!(c.place_at(0, Side::Older).unwrap().0, 2);
}

#[test]
fn a_removed_page_and_swapped_pages() {
    let ids = [1, 2, 3, 4, 5, 6, 7];
    let older = scanned(&pages(&ids), 0.2);
    // 3 removed, 5 and 6 swapped.
    let newer = scanned(&pages(&[1, 2, 4, 6, 5, 7]), -0.3);
    let c = run(&Doc(older), &Doc(newer), &never).unwrap();
    let kinds = kinds(&c);
    assert_eq!(
        kinds.iter().filter(|k| **k == Kind::PagesRemoved).count(),
        2,
        "{:?}",
        c.changes
    );
    assert_eq!(
        kinds.iter().filter(|k| **k == Kind::PagesAdded).count(),
        1,
        "{:?}",
        c.changes
    );
    assert_eq!(c.changes[0].a_pages, 2..3);
    assert_eq!(c.counts().pages_removed, 2);
}

#[test]
fn blank_pages_and_pages_of_another_size() {
    let blank = Grey::new(W, H, 255);
    let older = Doc(vec![
        pages(&[1])[0].clone(),
        blank.clone(),
        pages(&[2])[0].clone(),
    ]);
    let newer = Doc(vec![
        scan(&older.0[0], &Scan::typical(0.2), 1),
        scan(&blank, &Scan::typical(0.2), 2),
        scan(&older.0[2], &Scan::typical(0.2), 3),
    ]);
    let c = run(&older, &newer, &never).unwrap();
    assert!(c.changes.is_empty(), "{:?}", c.changes);
    // The same sheet as a larger page: the newer is laid over the older by the registration.
    let sizes = [vec![SIZE], vec![(SIZE.0 * 1.0, SIZE.1)]];
    let docs = [
        older.0[0].clone(),
        scan(&older.0[0], &Scan::typical(0.2), 1),
    ];
    let pictures = |side: usize, _page: usize, w: u32, h: u32| {
        let g = &docs[side];
        Some(thumb(g, w as usize, h as usize))
    };
    let c = compare_visual([&sizes[0], &sizes[1]], &pictures, &never, &mut |_| {}).unwrap();
    assert!(c.changes.is_empty());
}

#[test]
fn a_page_that_cannot_be_drawn_is_counted() {
    let doc = Doc(pages(&[1, 2]));
    let sizes = [vec![SIZE; 2], vec![SIZE; 2]];
    let pictures = |side: usize, page: usize, w: u32, h: u32| {
        if side == 1 && page == 1 {
            return None;
        }
        Some(thumb(&doc.0[page], w as usize, h as usize))
    };
    let c = compare_visual([&sizes[0], &sizes[1]], &pictures, &never, &mut |_| {}).unwrap();
    assert_eq!(c.visual.as_ref().unwrap().unrendered, [0, 1]);
}

#[test]
fn the_comparison_can_be_cancelled_and_reports_progress() {
    let doc = Doc(pages(&[1, 2, 3]));
    assert_eq!(
        run(&doc, &doc, &|| true).err(),
        Some(CompareError::Cancelled)
    );
    let sizes = [vec![SIZE; 3], vec![SIZE; 3]];
    let pictures = |side: usize, page: usize, w: u32, h: u32| {
        let _ = side;
        Some(thumb(&doc.0[page], w as usize, h as usize))
    };
    let mut seen = Vec::new();
    compare_visual([&sizes[0], &sizes[1]], &pictures, &never, &mut |p| {
        seen.push(p)
    })
    .unwrap();
    assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");
    assert_eq!(seen.last(), Some(&1.0));
}

/// A picture laid on a larger canvas of paper at (`x`, `y`).
fn on_canvas(g: &Grey, w: usize, h: usize, x: usize, y: usize) -> Grey {
    let mut out = Grey::new(w, h, 240);
    for row in 0..g.h {
        out.px[(row + y) * w + x..(row + y) * w + x + g.w].copy_from_slice(g.row(row));
    }
    out
}

#[test]
fn pages_of_another_size_are_laid_over_each_other_by_the_registration() {
    let original = page(8, W, H, &[]).img;
    let (nw, nh) = (W + 24, H + 36);
    let bigger = on_canvas(&original, nw, nh, 17, 9);
    let bigger = scan(&bigger, &Scan::typical(0.4), 3);
    let sizes = [vec![SIZE], vec![(nw as f32 * 0.72, nh as f32 * 0.72)]];
    let docs = [original, bigger];
    let pictures =
        |side: usize, _p: usize, w: u32, h: u32| Some(thumb(&docs[side], w as usize, h as usize));
    let c = compare_visual([&sizes[0], &sizes[1]], &pictures, &never, &mut |_| {}).unwrap();
    assert!(
        c.changes.is_empty(),
        "{:?}",
        c.visual.as_ref().map(|v| &v.boxes)
    );
}

#[test]
fn a_pair_of_a4_pages_takes_about_a_second() {
    const A4: (usize, usize) = (827, 1169);
    let older = page(5, A4.0, A4.1, &[]).img;
    let changed = page(5, A4.0, A4.1, &[Edit::Paragraph(2)]).img;
    let newer = scan(&changed, &Scan::typical(1.2), 6);
    let sizes = [vec![(595.0, 842.0)], vec![(595.0, 842.0)]];
    let docs = [older, newer];
    let pictures =
        |side: usize, _p: usize, w: u32, h: u32| Some(thumb(&docs[side], w as usize, h as usize));
    let started = std::time::Instant::now();
    let c = compare_visual([&sizes[0], &sizes[1]], &pictures, &never, &mut |_| {}).unwrap();
    let took = started.elapsed();
    eprintln!("a pair of A4 pages compared in {took:?}");
    assert_eq!(kinds(&c), [Kind::Changed]);
    let limit = if cfg!(debug_assertions) { 60.0 } else { 3.0 };
    assert!(took.as_secs_f32() < limit, "{took:?}");
}

#[test]
fn a_page_that_cannot_be_drawn_is_counted_once_on_the_side_that_failed() {
    // The newer page 1 fails but is matched to a blank older page; the older page 2 fails too.
    let blank = Grey::new(W, H, 255);
    let older = [blank.clone(), page(1, W, H, &[]).img];
    let newer = [blank.clone(), page(1, W, H, &[]).img];
    let sizes = [vec![SIZE; 2], vec![SIZE; 2]];
    let pictures = |side: usize, p: usize, w: u32, h: u32| {
        if (side == 1 && p == 0) || (side == 0 && p == 1) {
            return None;
        }
        let g = if side == 0 { &older[p] } else { &newer[p] };
        Some(thumb(g, w as usize, h as usize))
    };
    let c = compare_visual([&sizes[0], &sizes[1]], &pictures, &never, &mut |_| {}).unwrap();
    assert_eq!(c.visual.as_ref().unwrap().unrendered, [1, 1]);
}
