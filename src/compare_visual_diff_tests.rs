use super::*;
use crate::compare_visual_align::register;
use crate::compare_visual_synth::{
    Edit, Page, Scan, dark, dump, dump_boxes, page, scan, with_photo,
};

const W: usize = 583;
const H: usize = 826;

/// Lays the newer picture over the older one and finds the differences, as the comparison does.
fn run(older: &Grey, newer: &Grey) -> Vec<Found> {
    let (a, b) = (dark(older), dark(newer));
    let to_b = register(&a, &b);
    differences(&a, &b, &to_b, 100.0)
}

fn covers(found: &[f32; 4], wanted: [usize; 4], slack: f32) -> bool {
    found[0] <= wanted[0] as f32 + slack
        && found[1] <= wanted[1] as f32 + slack
        && found[2] >= wanted[2] as f32 - slack
        && found[3] >= wanted[3] as f32 - slack
}

fn area(r: &[f32; 4]) -> f32 {
    (r[2] - r[0]) * (r[3] - r[1])
}

#[test]
fn a_page_scanned_twice_has_no_differences() {
    for (seed, turn) in [
        (1u64, 0.0),
        (2, 0.3),
        (3, -0.3),
        (4, 1.0),
        (5, -1.0),
        (6, 2.0),
        (7, -2.0),
    ] {
        let first = page(seed, W, H, &[]);
        let second = scan(&first.img, &Scan::typical(turn), seed + 50);
        // The older one is a scan too, with its own look.
        let older = scan(
            &first.img,
            &Scan {
                turn: -turn / 2.0,
                shift: (-4.0, 3.0),
                ..Scan::typical(0.0)
            },
            seed + 90,
        );
        for (name, a) in [("digital", &first.img), ("scan", &older)] {
            let found = run(a, &second);
            if !found.is_empty() {
                dump(a, &format!("a-{seed}"));
                dump(&second, &format!("b-{seed}"));
            }
            assert!(
                found.is_empty(),
                "seed {seed} turn {turn} {name}: {found:?}"
            );
        }
    }
}

#[test]
fn two_scans_each_with_a_look_of_their_own_have_no_differences() {
    for seed in 1..=6u64 {
        let first = page(seed + 200, W, H, &[]);
        let (one, two) = (
            scan(&first.img, &Scan::random(seed * 2), seed),
            scan(&first.img, &Scan::random(seed * 2 + 1), seed + 40),
        );
        let found = run(&one, &two);
        if !found.is_empty() {
            dump(&one, &format!("one-{seed}"));
            dump(&two, &format!("two-{seed}"));
        }
        assert!(
            found.is_empty(),
            "seed {seed}: {:?} {:?} {found:?}",
            Scan::random(seed * 2),
            Scan::random(seed * 2 + 1)
        );
    }
}

#[test]
fn a_changed_paragraph_is_one_box_in_scans_of_their_own_look() {
    for seed in 1..=4u64 {
        let first = page(seed + 300, W, H, &[]);
        let changed = page(seed + 300, W, H, &[Edit::Paragraph(1)]);
        let one = scan(&first.img, &Scan::random(seed * 3), seed);
        let two = scan(&changed.img, &Scan::random(seed * 3 + 1), seed + 9);
        let found = run(&one, &two);
        assert_eq!(found.len(), 1, "seed {seed}: {found:?}");
        // The paragraph as it lies on the first scan.
        let truth = Scan::random(seed * 3).truth(W, H);
        let p = first.paragraphs[1];
        let (x0, y0) = truth.apply(p[0] as f64, p[1] as f64);
        let (x1, y1) = truth.apply(p[2] as f64, p[3] as f64);
        let (px0, py0, px1, py1) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
        let f = &found[0];
        let inside = (f.older[2].min(px1) - f.older[0].max(px0)).max(0.0)
            * (f.older[3].min(py1) - f.older[1].max(py0)).max(0.0);
        assert!(
            inside > 0.6 * (px1 - px0) * (py1 - py0),
            "seed {seed}: {:?} vs {:?}",
            f.older,
            (px0, py0, px1, py1)
        );
        assert!(
            area(&f.older) < 1.4 * (px1 - px0) * (py1 - py0),
            "seed {seed}: {:?}",
            f.older
        );
    }
}

#[test]
fn a_changed_paragraph_is_one_box_that_covers_it() {
    for seed in [11u64, 12, 13] {
        let first = page(seed, W, H, &[]);
        let changed = page(seed, W, H, &[Edit::Paragraph(1)]);
        let spec = Scan::typical(0.8);
        let second = scan(&changed.img, &spec, seed + 7);
        let found = run(&first.img, &second);
        assert_eq!(found.len(), 1, "seed {seed}: {found:?}");
        let paragraph = first.paragraphs[1];
        let f = &found[0];
        assert_eq!(f.kind, Kind::Changed);
        // The box lies on the paragraph and covers most of it (words that are replaced by others
        // of a similar shape leave few differences at this resolution, so not every edge).
        let (px0, py0, px1, py1) = (
            paragraph[0] as f32,
            paragraph[1] as f32,
            paragraph[2] as f32,
            paragraph[3] as f32,
        );
        let inside = (f.older[2].min(px1) - f.older[0].max(px0)).max(0.0)
            * (f.older[3].min(py1) - f.older[1].max(py0)).max(0.0);
        let own = (px1 - px0) * (py1 - py0);
        eprintln!(
            "seed {seed}: the box covers {:.0} % of the paragraph, {:.0} % of the box is outside",
            100.0 * inside / own,
            100.0 * (1.0 - inside / area(&f.older))
        );
        assert!(inside > 0.7 * own, "{:?} vs {paragraph:?}", f.older);
        assert!(area(&f.older) < 1.3 * own, "{:?} vs {paragraph:?}", f.older);
        // On the newer picture it is where the scan moved it.
        let moved = [f.newer[0] - f.older[0], f.newer[1] - f.older[1]];
        assert!(
            (moved[0] - 9.0).abs() < 12.0 && (moved[1] + 6.5).abs() < 12.0,
            "{moved:?}"
        );
    }
}

#[test]
fn a_stamp_is_added_and_a_removed_one_is_removed() {
    let stamp = Edit::Stamp(380, 120, 480, 180);
    let plain = page(21, W, H, &[]);
    let stamped = page(21, W, H, &[stamp]);
    let spec = Scan::typical(-0.6);
    let found = run(&plain.img, &scan(&stamped.img, &spec, 5));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, Kind::Added);
    assert!(
        covers(&found[0].older, [380, 120, 480, 180], 12.0),
        "{:?}",
        found[0].older
    );
    let found = run(&stamped.img, &scan(&plain.img, &spec, 6));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, Kind::Removed);
}

#[test]
fn changes_in_two_paragraphs_stay_two_boxes() {
    let first = page(31, W, H, &[]);
    assert!(first.paragraphs.len() >= 4);
    let changed = page(31, W, H, &[Edit::Paragraph(0), Edit::Paragraph(3)]);
    let found = run(&first.img, &scan(&changed.img, &Scan::typical(0.5), 8));
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].older[1] < found[1].older[1], "top to bottom");
}

#[test]
fn a_photo_changed_without_edges_is_seen() {
    let base = page(41, W, H, &[]);
    let dark_photo = with_photo(base, [150, 400, 400, 560], 60);
    let base = page(41, W, H, &[]);
    let light_photo = with_photo(base, [150, 400, 400, 560], 190);
    let found = run(
        &dark_photo.img,
        &scan(&light_photo.img, &Scan::typical(0.4), 3),
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        covers(&found[0].older, [160, 410, 390, 550], 20.0),
        "{:?}",
        found[0].older
    );
}

#[test]
fn a_dark_border_of_a_scan_is_not_a_difference() {
    let digital = page(51, W, H, &[]);
    let bordered = Scan {
        border: true,
        ..Scan::typical(0.7)
    };
    assert!(run(&digital.img, &scan(&digital.img, &bordered, 4)).is_empty());
}

#[test]
fn only_another_brightness_is_no_difference() {
    let digital = page(52, W, H, &[]);
    let dim = Scan {
        gain: 0.6,
        offset: -10.0,
        noise: 2.0,
        ..Scan::EXACT
    };
    assert!(run(&digital.img, &scan(&digital.img, &dim, 4)).is_empty());
    let bright = Scan {
        gain: 1.0,
        offset: 12.0,
        ..Scan::EXACT
    };
    assert!(run(&digital.img, &scan(&digital.img, &bright, 4)).is_empty());
}

#[test]
fn blank_pages_have_no_differences() {
    let blank = Grey::new(W, H, 255);
    assert!(run(&blank, &scan(&blank, &Scan::typical(0.0), 1)).is_empty());
}

#[test]
fn two_different_pages_are_one_box_over_the_page() {
    let a: Page = page(61, W, H, &[]);
    let b: Page = page(62, W, H, &[]);
    let found = run(&a.img, &b.img);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].older, [0.0, 0.0, W as f32, H as f32]);
}

#[test]
fn a_bowed_page_is_no_difference() {
    // The rows of the scan move sideways by up to 2 pixels: no affine map lays them over.
    for seed in [71u64, 72, 73] {
        let first = page(seed, W, H, &[]);
        let bowed = Scan {
            bend: 2.0,
            ..Scan::typical(0.5)
        };
        let found = run(&first.img, &scan(&first.img, &bowed, seed));
        assert!(found.is_empty(), "seed {seed}: {found:?}");
    }
}

/// Writes the pictures of one comparison to `target/visual/` (run it by name to look at them).
#[test]
#[ignore]
fn dump_pictures() {
    let first = page(11, W, H, &[]);
    let changed = page(
        11,
        W,
        H,
        &[Edit::Paragraph(1), Edit::Stamp(380, 120, 480, 180)],
    );
    let second = scan(
        &changed.img,
        &Scan {
            bend: 2.0,
            border: true,
            ..Scan::typical(1.5)
        },
        5,
    );
    dump(&first.img, "older");
    dump(&second, "newer");
    let found = run(&first.img, &second);
    let older: Vec<[f32; 4]> = found.iter().map(|f| f.older).collect();
    let newer: Vec<[f32; 4]> = found.iter().map(|f| f.newer).collect();
    dump_boxes(&first.img, &older, "older-boxes");
    dump_boxes(&second, &newer, "newer-boxes");
}
