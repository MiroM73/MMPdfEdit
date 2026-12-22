//! Other letters in the same place (#201), in pictures small enough to tell by hand. Whole pages of
//! real letters are in `compare_visual_pdf_tests.rs`.

use super::*;

/// A row of letters: upright strokes, and cross strokes at the heights `bars`.
fn letters(bars: &[usize]) -> Grey {
    let mut g = Grey::new(160, 40, 0);
    for (n, &bar) in bars.iter().enumerate() {
        let x0 = 10 + n * 9;
        for y in 12..22 {
            g.px[y * g.w + x0] = 255;
            g.px[y * g.w + x0 + 5] = 255;
        }
        for x in x0..x0 + 5 {
            g.px[(12 + bar) * g.w + x] = 255;
        }
    }
    g
}

#[test]
fn the_same_letters_a_little_off_are_alike_and_others_are_not() {
    let a = letters(&[0, 5, 9, 0, 9, 5, 0, 5, 9, 9, 0, 5]);
    let mut moved = Grey::new(a.w, a.h, 0);
    for y in 0..a.h {
        for x in 0..a.w {
            moved.px[y * a.w + x] = a.get(x as i64 - 2, y as i64 + 1);
        }
    }
    assert!(other_shapes(&a, &moved).is_empty());
    let b = letters(&[0, 5, 9, 0, 0, 9, 9, 0, 9, 9, 0, 5]);
    let found = other_shapes(&a, &b);
    assert!(found.len() >= LEAST_TILES, "{found:?}");
    // Only where letters 4 to 7 are other ones.
    for tile in found {
        let [x0, _, x1, _] = middle(tile);
        assert!(x1 > 40 && x0 < 90, "{tile:?}");
    }
}

#[test]
fn a_blank_page_and_a_tiny_picture_have_no_tiles() {
    let blank = Grey::new(100, 100, 0);
    assert!(other_shapes(&blank, &letters(&[1, 2])).is_empty());
    let tiny = Grey::new(9, 200, 255);
    assert!(other_shapes(&tiny, &tiny).is_empty());
}
