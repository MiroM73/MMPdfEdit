//! Tests of the text of a scan that is ONE picture with a photo (issue #182): the picture is kept,
//! its paper is dark, and its text has to be readable (inverted like the page) while the photo
//! keeps its colours. Every test needs `pdfium.dll` and is skipped without it.

use super::dark_picture_tests::{is_bright, near, open_rig, pdf, px, rgb_image};
use super::*;
use crate::pageview::Turn;
use crate::pdf::Tile;
use crate::pdf::dark::Dark;

/// The made scan: 120 x 160 pixels, white paper; three lines of text, a photo, a caption right
/// under it, three more lines.
const IW: usize = 120;
const IH: usize = 160;

/// Rectangles of the image (x0, y0, x1, y1) with text, and the photo.
const TEXT_BANDS: [(usize, usize, usize, usize); 3] =
    [(6, 6, 114, 32), (6, 102, 114, 111), (6, 116, 114, 144)];
const PHOTO: (usize, usize, usize, usize) = (10, 40, 110, 100);

fn text_line(px: &mut [[u8; 3]], w: usize, x: usize, y: usize, letters: usize) {
    let mut at = x;
    for i in 0..letters {
        if i % 6 == 5 {
            at += 4;
            continue;
        }
        // An H of 3 x 5 pixels.
        for yy in y..y + 5 {
            px[yy * w + at] = [0; 3];
            px[yy * w + at + 2] = [0; 3];
        }
        px[(y + 2) * w + at + 1] = [0; 3];
        at += 5;
    }
}

/// `w` x `h` scan: text lines `rows` (y, letters) and a photo.
fn scan(
    w: usize,
    h: usize,
    rows: &[(usize, usize)],
    photo: (usize, usize, usize, usize),
) -> Vec<[u8; 3]> {
    let mut px = vec![[255u8; 3]; w * h];
    for &(y, letters) in rows {
        text_line(&mut px, w, 10, y, letters);
    }
    for y in photo.1..photo.3 {
        for x in photo.0..photo.2 {
            px[y * w + x] = [
                (70 + (x - photo.0) * 3 / 2) as u8,
                (70 + (y - photo.1) * 5 / 2) as u8,
                (220usize.saturating_sub((x - photo.0) + (y - photo.1))) as u8,
            ];
        }
    }
    px
}

fn made_scan() -> Vec<[u8; 3]> {
    let rows = [
        (8, 18),
        (17, 18),
        (26, 18),
        (104, 10),
        (118, 18),
        (127, 18),
        (136, 18),
    ];
    scan(IW, IH, &rows, PHOTO)
}

fn page(rotate: bool) -> String {
    let objects = vec![rgb_image(5, IW, IH, &made_scan(), None)];
    pdf(
        "0 0 300 400",
        if rotate { "/Rotate 90" } else { "" },
        "/XObject<</Im0 5 0 R>>",
        "q 240 0 0 320 30 40 cm /Im0 Do Q",
        &objects,
    )
}

/// With `MM_INK_PNG` set the bitmap is written to `target/ink_png/<name>.png` for a look.
fn dump(name: &str, b: &Bitmap) {
    if std::env::var_os("MM_INK_PNG").is_none() {
        return;
    }
    std::fs::create_dir_all("target/ink_png").unwrap();
    let file = std::fs::File::create(format!("target/ink_png/{name}.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), b.width, b.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(&b.rgba)
        .unwrap();
}

/// The pixel rectangle of an image rectangle at `zoom` (the page is not rotated).
fn area(zoom: usize, r: (usize, usize, usize, usize)) -> (usize, usize, usize, usize) {
    (
        (30 + 2 * r.0) * zoom,
        (40 + 2 * r.1) * zoom,
        (30 + 2 * r.2) * zoom,
        (40 + 2 * r.3) * zoom,
    )
}

/// The text is light on dark, the photo keeps its colours, nothing white stays around the
/// letters: inside the text areas the page looks like the inverted page, and the photo like the
/// page on paper, at two zooms.
#[test]
fn the_text_of_a_scan_with_a_photo_is_readable_and_the_photo_keeps_its_colours() {
    let _engine = lock_engine();
    let Some(mut rig) = open_rig("ink_scan", &page(false)) else {
        return;
    };
    for zoom in [1usize, 2] {
        let size = (300 * zoom as u32, 400 * zoom as u32);
        let keep = rig.whole(size, Dark::KeepImages);
        let invert = rig.whole(size, Dark::Invert);
        let off = rig.whole(size, Dark::Off);
        dump(&format!("scan_keep_{zoom}"), &keep);
        dump(&format!("scan_invert_{zoom}"), &invert);
        for band in TEXT_BANDS {
            let (x0, y0, x1, y1) = area(zoom, band);
            let mut wrong = 0;
            for y in y0..y1 {
                for x in x0..x1 {
                    let bad = !near(px(&keep, x, y), px(&invert, x, y), 16);
                    wrong += usize::from(bad);
                }
            }
            assert!(
                wrong * 200 < (x1 - x0) * (y1 - y0),
                "zoom {zoom}, band {band:?}: {wrong} pixels differ from the inverted page"
            );
        }
        // The letters themselves.
        let (mut text, mut readable) = (0, 0);
        for y in 0..size.1 as usize {
            for x in 0..size.0 as usize {
                if px(&off, x, y).iter().all(|&v| v < 40) {
                    text += 1;
                    readable += usize::from(is_bright(px(&keep, x, y)));
                }
            }
        }
        assert!(text > 150 * zoom * zoom, "{text} text pixels");
        assert!(
            readable * 100 >= text * 95,
            "zoom {zoom}: {readable} of {text} letter pixels are light"
        );
        // The photo, without its rim.
        let (x0, y0, x1, y1) = area(zoom, PHOTO);
        for y in y0 + 2 * zoom..y1 - 2 * zoom {
            for x in x0 + 2 * zoom..x1 - 2 * zoom {
                let (p, q) = (px(&keep, x, y), px(&off, x, y));
                assert!(near(p, q, 8), "zoom {zoom}: photo at {x},{y}: {p:?} {q:?}");
            }
        }
        // The paper beside the photo is dark.
        assert!(
            px(&keep, (30 + 2 * 3) * zoom, (40 + 2 * 70) * zoom)
                .iter()
                .all(|&v| v < 50)
        );
    }
}

/// Tiles agree with the whole page: the ink mask belongs to the picture, not to the tile.
#[test]
fn tiles_of_a_scan_with_text_agree_with_the_page() {
    let _engine = lock_engine();
    let Some(mut rig) = open_rig("ink_tiles", &page(false)) else {
        return;
    };
    let (w, h) = (600u32, 800u32);
    let whole = rig.whole((w, h), Dark::KeepImages);
    // Tile borders cross the text and the photo.
    for (tx, ty, tw, th) in [
        (0, 0, 300, 410),
        (300, 0, 300, 410),
        (0, 410, 333, 390),
        (333, 410, 267, 390),
    ] {
        let t = rig.render(
            0,
            (w, h),
            Tile {
                x: tx,
                y: ty,
                w: tw,
                h: th,
            },
            Dark::KeepImages,
            Turn::R0,
        );
        let mut wrong = 0;
        for y in 0..th as usize {
            for x in 0..tw as usize {
                wrong += usize::from(!near(
                    px(&whole, tx as usize + x, ty as usize + y),
                    px(&t, x, y),
                    3,
                ));
            }
        }
        assert_eq!(wrong, 0, "tile at {tx},{ty}");
    }
}

/// A turned page (/Rotate 90 and the turn of Rotate View) finds its ink as well.
#[test]
fn a_rotated_page_keeps_the_ink_and_the_photo() {
    let _engine = lock_engine();
    let Some(mut rig) = open_rig("ink_rotate", &page(true)) else {
        return;
    };
    let (w, h) = (400u32, 300u32);
    let tile = Tile { x: 0, y: 0, w, h };
    let keep = rig.render(0, (w, h), tile, Dark::KeepImages, Turn::R0);
    let off = rig.render(0, (w, h), tile, Dark::Off, Turn::R0);
    dump("rot_keep", &keep);
    let (mut text, mut readable, mut photo) = (0, 0, 0);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let c = px(&keep, x, y);
            if px(&off, x, y).iter().all(|&v| v < 40) {
                text += 1;
                readable += usize::from(is_bright(c));
            }
            photo += usize::from(c.iter().any(|&v| v > 50) && !is_bright(c));
        }
    }
    assert!(text > 150, "{text}");
    assert!(readable * 100 >= text * 95, "{readable} of {text}");
    assert!(photo > 20_000, "the photo keeps its colours: {photo}");
    // The turn of Rotate View on the upright page.
    let Some(mut rig) = open_rig("ink_turn", &page(false)) else {
        return;
    };
    for turn in [Turn::R90, Turn::R180, Turn::R270] {
        let (w, h) = if turn == Turn::R180 {
            (300, 400)
        } else {
            (400, 300)
        };
        let tile = Tile { x: 0, y: 0, w, h };
        let keep = rig.render(0, (w, h), tile, Dark::KeepImages, turn);
        let off = rig.render(0, (w, h), tile, Dark::Off, turn);
        let (mut text, mut readable) = (0, 0);
        for y in 0..h as usize {
            for x in 0..w as usize {
                if px(&off, x, y).iter().all(|&v| v < 40) {
                    text += 1;
                    readable += usize::from(is_bright(px(&keep, x, y)));
                }
            }
        }
        assert!(text > 100, "{turn:?}: {text}");
        assert!(
            readable * 100 >= text * 95,
            "{turn:?}: {readable} of {text}"
        );
    }
}

/// A scan stored as strips where one strip holds a photo and text: the text of that strip is
/// readable as well, and the paper is dark all over.
#[test]
fn a_strip_with_a_photo_and_text_gets_readable_text() {
    let _engine = lock_engine();
    // Strips of 100 x 40 image pixels, 2 points per pixel, stacked; the middle one has the photo.
    let (w, h) = (100usize, 40usize);
    let text_only = scan(w, h, &[(4, 14), (14, 14), (24, 14)], (0, 0, 0, 0));
    let mixed = scan(w, h, &[(2, 14), (8, 14)], (10, 14, 90, 40));
    let objects = vec![
        rgb_image(5, w, h, &text_only, None),
        rgb_image(6, w, h, &mixed, None),
        rgb_image(7, w, h, &scan(w, h, &[], (10, 0, 90, 40)), None),
    ];
    let content = "q 200 0 0 80 30 300 cm /Im0 Do Q q 200 0 0 80 30 220 cm /Im1 Do Q q 200 0 0 80 30 140 cm /Im2 Do Q";
    let doc = pdf(
        "0 0 300 400",
        "",
        "/XObject<</Im0 5 0 R/Im1 6 0 R/Im2 7 0 R>>",
        content,
        &objects,
    );
    let Some(mut rig) = open_rig("ink_strips", &doc) else {
        return;
    };
    for zoom in [1u32, 2] {
        let keep = rig.whole((300 * zoom, 400 * zoom), Dark::KeepImages);
        let off = rig.whole((300 * zoom, 400 * zoom), Dark::Off);
        // The text of the mixed strip (its first 12 rows = 24 points) is light; the strip
        // starts 100 points from the top of the page.
        let top = 100usize;
        let (mut text, mut readable) = (0, 0);
        for y in top * zoom as usize..(top + 24) * zoom as usize {
            for x in 30 * zoom as usize..230 * zoom as usize {
                if px(&off, x, y).iter().all(|&v| v < 40) {
                    text += 1;
                    readable += usize::from(is_bright(px(&keep, x, y)));
                }
            }
        }
        assert!(text > 40, "zoom {zoom}: {text}");
        assert!(
            readable * 100 >= text * 95,
            "zoom {zoom}: {readable} of {text}"
        );
        // Its photo keeps its colours (the middle of the photo strip).
        let c = px(&keep, 130 * zoom as usize, (top + 54) * zoom as usize);
        let o = px(&off, 130 * zoom as usize, (top + 54) * zoom as usize);
        assert!(near(c, o, 8), "{c:?} {o:?}");
    }
}

/// Timing of the tiles of a page that is one scan with text and a photo (`cargo test --release
/// dark_ink_speed -- --ignored --nocapture`).
#[test]
#[ignore]
fn dark_ink_speed() {
    let _engine = lock_engine();
    let (w, h) = (800usize, 1000usize);
    let mut rows = Vec::new();
    for k in 0..30 {
        rows.push((20 + k * 9, 70));
    }
    for k in 0..30 {
        rows.push((560 + k * 9, 70));
    }
    let objects = vec![rgb_image(
        5,
        w,
        h,
        &scan(w, h, &rows, (40, 320, 700, 540)),
        None,
    )];
    let doc = pdf(
        "0 0 612 792",
        "",
        "/XObject<</Im0 5 0 R>>",
        "q 612 0 0 792 0 0 cm /Im0 Do Q",
        &objects,
    );
    let Some(mut rig) = open_rig("ink_speed", &doc) else {
        return;
    };
    let (zw, zh) = (1224, 1584);
    let tile = Tile {
        x: 0,
        y: 400,
        w: 1024,
        h: 1024,
    };
    let mut time = |what: &str, dark: Dark, n: u32| {
        let t = std::time::Instant::now();
        for _ in 0..n {
            rig.render(0, (zw, zh), tile, dark, Turn::R0);
        }
        eprintln!("{what}: {:?} per tile", t.elapsed() / n);
    };
    time("invert", Dark::Invert, 10);
    time(
        "keep, first (walk + classification + parts)",
        Dark::KeepImages,
        1,
    );
    time("keep, cached", Dark::KeepImages, 10);
}
