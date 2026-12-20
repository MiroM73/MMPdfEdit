//! Tests of the strips of one scan in the dark pages (issue #179): pictures that touch along a
//! whole edge are judged as one picture, so a page made of strips is inverted or kept as a whole,
//! exactly as the same scan stored as one picture. Every test needs `pdfium.dll` and is skipped
//! without it.

use super::dark_picture_tests::{is_bright, is_dark, near, open_rig, pdf, px, rgb_image};
use super::*;
use crate::pdf::dark::Dark;

/// Strip size in image pixels and the scale: one image pixel is `SCALE` points.
const SW: usize = 64;
const SH: usize = 16;
const SCALE: usize = 3;

/// A strip with text only: white with a few black pixels.
fn text_strip() -> Vec<[u8; 3]> {
    (0..SW * SH)
        .map(|i| {
            let (x, y) = (i % SW, i / SW);
            if x % 3 == 0 && y % 4 < 2 && (4..SW - 4).contains(&x) {
                [0; 3]
            } else {
                [255; 3]
            }
        })
        .collect()
}

/// A strip with a photo: many colours, no white.
fn photo_strip() -> Vec<[u8; 3]> {
    (0..SW * SH)
        .map(|i| {
            let (x, y) = (i % SW, i / SW);
            [
                (30 + x * 3 + y) as u8,
                (60 + x * 2 + y * 7) as u8,
                (200usize.saturating_sub(x + y * 5)) as u8,
            ]
        })
        .collect()
}

/// A photo with white paper at its left and right.
fn photo_on_paper() -> Vec<[u8; 3]> {
    let mut strip = photo_strip();
    for (i, p) in strip.iter_mut().enumerate() {
        if !(8..SW - 8).contains(&(i % SW)) {
            *p = [255; 3];
        }
    }
    strip
}

/// The page 300 x 400 with strips stacked from y = 340 down (one `Do` per strip, objects 5..).
/// `gap` is left between them in points.
fn strips_page(strips: &[Vec<[u8; 3]>], gap: usize) -> String {
    let mut content = String::new();
    let mut objects = Vec::new();
    let mut resources = String::new();
    let (w, h) = (SW * SCALE, SH * SCALE);
    for (k, px_) in strips.iter().enumerate() {
        let y = 340 - k * (h + gap);
        content += &format!("q {w} 0 0 {h} 50 {y} cm /Im{k} Do Q\n");
        resources += &format!("/Im{k} {} 0 R", 5 + k);
        objects.push(rgb_image(5 + k as u32, SW, SH, px_, None));
    }
    pdf(
        "0 0 300 400",
        "",
        &format!("/XObject<<{resources}>>"),
        &content,
        &objects,
    )
}

/// The same strips as ONE picture over their common box.
fn one_picture_page(strips: &[Vec<[u8; 3]>]) -> String {
    let all: Vec<[u8; 3]> = strips.concat();
    let (w, h) = (SW * SCALE, SH * SCALE * strips.len());
    let y = 340 - (strips.len() - 1) * SH * SCALE;
    pdf(
        "0 0 300 400",
        "",
        "/XObject<</Im0 5 0 R>>",
        &format!("q {w} 0 0 {h} 50 {y} cm /Im0 Do Q"),
        &[rgb_image(5, SW, SH * strips.len(), &all, None)],
    )
}

/// A pixel in the middle of a black mark of the text in strip `k` (image pixel (6, 0)), at zoom
/// 1 and with `gap` between the strips. A strip that is kept shows it black on the dark paper
/// (a white background of its own becomes paper); a strip that is inverted shows it white.
fn mark_of(k: usize, gap: usize) -> (usize, usize) {
    let h = SH * SCALE;
    let top = 400 - (340 + h) + k * (h + gap);
    (50 + 6 * SCALE + 1, top + 1)
}

fn same_picture(a: &Bitmap, b: &Bitmap) -> (usize, usize) {
    let mut differ = 0;
    for y in 0..a.height as usize {
        for x in 0..a.width as usize {
            if !near(px(a, x, y), px(b, x, y), 24) {
                differ += 1;
            }
        }
    }
    (differ, (a.width * a.height) as usize)
}

/// Text, photo, text on white paper: the paper is dark over the whole scan, the photo looks as in
/// the one picture, and the text strips are inverted, so their text can be read (kept, it would
/// be black on the dark paper).
#[test]
fn strips_on_white_paper_have_dark_paper_and_readable_text() {
    let _engine = lock_engine();
    let strips = vec![text_strip(), photo_strip(), text_strip()];
    let Some(mut strip_rig) = open_rig("strips", &strips_page(&strips, 0)) else {
        return;
    };
    let mut one_rig = open_rig("strips_one", &one_picture_page(&strips)).unwrap();
    for zoom in [1usize, 2] {
        let size = (300 * zoom as u32, 400 * zoom as u32);
        let a = strip_rig.whole(size, Dark::KeepImages);
        let b = one_rig.whole(size, Dark::KeepImages);
        for k in [0, 2] {
            let (x, y) = mark_of(k, 0);
            let c = px(&a, x * zoom, y * zoom);
            assert!(is_bright(c), "the text of strip {k} is readable: {c:?}");
            let c = px(&a, (x + SCALE) * zoom, y * zoom);
            assert!(is_dark(c), "the paper of strip {k} is dark: {c:?}");
        }
        // The photo, without the rows at the seams.
        let top = 400 - 340;
        for y in (top + 3) * zoom..(top + SH * SCALE - 3) * zoom {
            for x in 53 * zoom..(47 + SW * SCALE) * zoom {
                let (p, q) = (px(&a, x, y), px(&b, x, y));
                assert!(near(p, q, 24), "photo at {x}, {y}: {p:?} {q:?}");
            }
        }
    }
}

/// Strips that overlap by a fraction of a point: the white paper of the text strip drawn last
/// leaves no line on the photo above it.
#[test]
fn overlapping_strips_leave_no_white_line() {
    let _engine = lock_engine();
    let (w, h) = (SW * SCALE, SH * SCALE);
    let mut white_top = text_strip();
    white_top[..SW * 4].fill([255; 3]);
    let objects = vec![
        rgb_image(5, SW, SH, &photo_on_paper(), None),
        rgb_image(6, SW, SH, &white_top, None),
    ];
    let doc = pdf(
        "0 0 300 400",
        "",
        "/XObject<</Im0 5 0 R/Im1 6 0 R>>",
        &format!("q {w} 0 0 {h} 50 300 cm /Im0 Do Q q {w} 0 0 {h}.3 50 252 cm /Im1 Do Q"),
        &objects,
    );
    let Some(mut rig) = open_rig("strips_overlap", &doc) else {
        return;
    };
    for zoom in [1usize, 2, 3] {
        let b = rig.whole((300 * zoom as u32, 400 * zoom as u32), Dark::KeepImages);
        for y in 97 * zoom..103 * zoom {
            let c = px(&b, 150 * zoom, y);
            assert!(
                c[..3].iter().any(|&v| v < 200),
                "white at {y} ({zoom}): {c:?}"
            );
        }
    }
}

/// The same on grey paper, which cannot be told from the picture: the scan is kept as a whole, with
/// its paper, as the one picture is. Judged one by one the text strips would be dark bands.
#[test]
fn strips_on_grey_paper_are_kept_as_one_picture() {
    let _engine = lock_engine();
    let grey = |strip: Vec<[u8; 3]>| -> Vec<[u8; 3]> {
        strip.into_iter().map(|p| p.map(|c| c.min(240))).collect()
    };
    let strips = vec![grey(text_strip()), photo_strip(), grey(text_strip())];
    let Some(mut strip_rig) = open_rig("strips_grey", &strips_page(&strips, 0)) else {
        return;
    };
    let mut one_rig = open_rig("strips_grey_one", &one_picture_page(&strips)).unwrap();
    for (w, h) in [(300, 400), (450, 600), (377, 503)] {
        let a = strip_rig.whole((w, h), Dark::KeepImages);
        let b = one_rig.whole((w, h), Dark::KeepImages);
        if w == 300 {
            for k in [0, 2] {
                let (x, y) = mark_of(k, 0);
                assert!(is_dark(px(&a, x, y)), "text strip {k} is kept");
                assert!(is_bright(px(&a, x + SCALE, y)), "with its paper {k}");
            }
        }
        let (differ, total) = same_picture(&a, &b);
        assert!(differ * 100 < total, "{w}: {differ} of {total} differ");
    }
}

/// Strips with text only are all inverted, like the one picture.
#[test]
fn strips_with_text_only_are_all_inverted() {
    let _engine = lock_engine();
    let strips = vec![text_strip(), text_strip(), text_strip()];
    let Some(mut strip_rig) = open_rig("strips_text", &strips_page(&strips, 0)) else {
        return;
    };
    let mut one_rig = open_rig("strips_text_one", &one_picture_page(&strips)).unwrap();
    let a = strip_rig.whole((300, 400), Dark::KeepImages);
    let b = one_rig.whole((300, 400), Dark::KeepImages);
    for k in 0..3 {
        let (x, y) = mark_of(k, 0);
        assert!(is_bright(px(&a, x, y)), "strip {k} is inverted");
    }
    let (differ, total) = same_picture(&a, &b);
    assert!(differ * 100 < total, "{differ} of {total}");
}

/// Strips with a gap larger than the slack are separate pictures again: the text strips are
/// judged one by one and inverted, the photo is kept.
#[test]
fn strips_apart_are_judged_one_by_one() {
    let _engine = lock_engine();
    let strips = vec![text_strip(), photo_strip(), text_strip()];
    let Some(mut rig) = open_rig("strips_apart", &strips_page(&strips, 12)) else {
        return;
    };
    let b = rig.whole((300, 400), Dark::KeepImages);
    for k in [0, 2] {
        let (x, y) = mark_of(k, 12);
        assert!(is_bright(px(&b, x, y)), "text strip {k} is inverted");
    }
    let (x, y) = mark_of(1, 12);
    let c = px(&b, x, y + SH * SCALE / 2);
    assert!(!is_dark(c), "the photo strip is kept: {c:?}");
}

/// A photo and a line-art picture that do not touch are judged separately.
#[test]
fn pictures_that_do_not_touch_are_judged_separately() {
    let _engine = lock_engine();
    let objects = vec![
        rgb_image(5, SW, SH, &photo_strip(), None),
        rgb_image(6, SW, SH, &text_strip(), None),
    ];
    // Same width, side by side vertically but 20 points apart.
    let content = "q 192 0 0 48 50 300 cm /Im0 Do Q q 192 0 0 48 50 232 cm /Im1 Do Q";
    let doc = pdf(
        "0 0 300 400",
        "",
        "/XObject<</Im0 5 0 R/Im1 6 0 R>>",
        content,
        &objects,
    );
    let Some(mut rig) = open_rig("strips_two", &doc) else {
        return;
    };
    let b = rig.whole((300, 400), Dark::KeepImages);
    assert!(!is_dark(px(&b, 100, 400 - 324)), "the photo is kept");
    assert!(is_bright(px(&b, 69, 121)), "the line art is inverted");
}
