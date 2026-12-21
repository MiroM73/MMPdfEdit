//! Tests of `picture_parts` (issue #182): pure, on made pictures.

use super::*;
use crate::pdf::picture_kind::paper_mask_with_core;

const W: usize = 200;
const H: usize = 260;

struct Canvas(Vec<u8>);

impl Canvas {
    fn white() -> Self {
        Self(vec![255; W * H * 4])
    }

    fn set(&mut self, x: usize, y: usize, c: [u8; 3]) {
        if x < W && y < H {
            self.0[(y * W + x) * 4..][..4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }

    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: [u8; 3]) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.set(xx, yy, c);
            }
        }
    }

    /// A line of letters (an H of 4 x 8 pixels with strokes of one pixel), pitch 6, a word
    /// gap every sixth letter, black or `ink`.
    fn text(&mut self, x: usize, y: usize, letters: usize, ink: [u8; 3]) {
        let mut at = x;
        for i in 0..letters {
            if i % 6 == 5 {
                at += 5;
                continue;
            }
            self.rect(at, y, 1, 8, ink);
            self.rect(at + 3, y, 1, 8, ink);
            self.rect(at + 1, y + 4, 2, 1, ink);
            self.set(at + 1, y, [200, 200, 200]);
            at += 6;
        }
    }

    /// Gradient photo: hundreds of colours.
    fn photo(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for yy in 0..h {
            for xx in 0..w {
                let c = [
                    (60 + xx * 3 / 2) as u8,
                    (50 + yy * 3) as u8,
                    (230usize.saturating_sub(xx + yy)) as u8,
                ];
                self.set(x + xx, y + yy, c);
            }
        }
    }

    fn ink(&self) -> Option<PaperMask> {
        let (_, core) = paper_mask_with_core(&self.0, W as u32, H as u32)?;
        ink_mask(&self.0, W as u32, H as u32, &core)
    }

    fn is_ink(&self, mask: &PaperMask, x: usize, y: usize) -> bool {
        mask.get(x as i64, y as i64)
    }
}

fn ink_count(m: &PaperMask, (x0, y0, x1, y1): (usize, usize, usize, usize)) -> usize {
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            n += usize::from(m.get(x as i64, y as i64));
        }
    }
    n
}

#[test]
fn text_blocks_are_ink_and_a_photo_between_them_is_not() {
    let mut c = Canvas::white();
    for k in 0..3 {
        c.text(10, 8 + k * 14, 28, [0, 0, 0]);
    }
    c.photo(10, 60, 150, 90);
    c.text(10, 160, 20, [0, 0, 0]);
    for k in 0..3 {
        c.text(10, 190 + k * 14, 28, [0, 0, 0]);
    }
    let m = c.ink().expect("text found");
    for (x, y) in [(12, 12), (100, 26), (40, 163), (12, 196), (60, 220)] {
        assert!(c.is_ink(&m, x, y), "ink at {x},{y}");
    }
    // The photo and its surroundings (outside of the reach of the caption) are not.
    assert_eq!(ink_count(&m, (10, 60, 160, 150)), 0, "photo");
    assert!(!c.is_ink(&m, 170, 100));
}

#[test]
fn a_caption_right_under_the_photo_does_not_make_the_photo_ink() {
    let mut c = Canvas::white();
    c.photo(10, 20, 150, 90);
    // 3 pixels of paper between the photo and its caption.
    c.text(10, 113, 24, [0, 0, 0]);
    c.text(10, 125, 24, [0, 0, 0]);
    let m = c.ink().expect("caption found");
    assert!(c.is_ink(&m, 12, 116), "caption");
    assert_eq!(ink_count(&m, (10, 20, 160, 110)), 0, "photo");
}

#[test]
fn a_photo_alone_has_no_ink() {
    let mut c = Canvas::white();
    c.photo(20, 20, 150, 200);
    assert!(c.ink().is_none());
    assert!(Canvas::white().ink().is_none(), "empty");
}

#[test]
fn a_letter_with_holes_is_whole_ink() {
    let mut c = Canvas::white();
    // Zeros: a ring of 10 x 14 with a hole of 4 x 8 (white, but not connected to the edge).
    for i in 0..8 {
        let x = 10 + i * 18;
        c.rect(x, 20, 10, 14, [0, 0, 0]);
        c.rect(x + 3, 23, 4, 8, [255, 255, 255]);
    }
    let m = c.ink().unwrap();
    assert!(c.is_ink(&m, 15, 27), "the hole of the first ring");
    assert!(c.is_ink(&m, 11, 21));
}

#[test]
fn specks_of_noise_do_not_break_the_text() {
    let mut c = Canvas::white();
    for k in 0..3 {
        c.text(10, 20 + k * 14, 28, [10, 10, 10]);
    }
    // Single pixels of an almost white tone and a few real specks.
    for i in 0..400usize {
        let (x, y) = ((i * 37) % W, (i * 91) % 120 + 4);
        if i % 4 == 0 {
            c.set(x, y, [240, 240, 240]);
        }
    }
    let m = c.ink().expect("text found in the noise");
    assert!(c.is_ink(&m, 12, 24));
    assert!(c.is_ink(&m, 90, 52));
}

#[test]
fn dark_details_apart_from_a_photo_are_not_split_off() {
    let mut c = Canvas::white();
    c.photo(10, 20, 100, 100);
    // Two detached dark blobs near the photo (not a text group), and a dark shadow-like bar.
    c.rect(120, 30, 6, 6, [20, 20, 20]);
    c.rect(130, 60, 5, 7, [30, 30, 30]);
    // Some real text further down, so there is ink to be found at all.
    for k in 0..3 {
        c.text(10, 150 + k * 14, 28, [0, 0, 0]);
    }
    let m = c.ink().unwrap();
    assert_eq!(ink_count(&m, (0, 0, W, 130)), 0, "photo and its details");
    assert!(c.is_ink(&m, 12, 154));
}

#[test]
fn a_coloured_heading_is_ink() {
    let mut c = Canvas::white();
    c.text(10, 10, 20, [30, 60, 200]);
    c.text(10, 24, 20, [30, 60, 200]);
    c.photo(10, 60, 120, 80);
    let m = c.ink().unwrap();
    assert!(c.is_ink(&m, 12, 14));
    assert_eq!(ink_count(&m, (10, 60, 130, 140)), 0);
}

#[test]
fn a_big_flat_shape_is_left_alone() {
    let mut c = Canvas::white();
    // A flat coloured bar chart: few colours, but solid.
    for i in 0..5 {
        c.rect(20 + i * 30, 100 - i * 12, 20, 12 + i * 12, [200, 40, 40]);
    }
    assert!(c.ink().is_none());
}

#[test]
fn the_ink_mask_is_cut_out_around_the_photo() {
    let mut c = Canvas::white();
    c.photo(10, 20, 100, 60);
    // Text 2 pixels from the photo: the grown ink must not cover the photo.
    c.text(10, 82, 16, [0, 0, 0]);
    c.text(10, 94, 16, [0, 0, 0]);
    c.text(10, 106, 16, [0, 0, 0]);
    let m = c.ink().unwrap();
    for x in 10..110 {
        for y in 20..80 {
            assert!(!m.get(x, y), "photo pixel {x},{y}");
        }
    }
}

/// Text, a photo and a page number below; `digits` letters, so one or two pieces.
fn page_with_number(digits: usize) -> Canvas {
    let mut c = Canvas::white();
    for k in 0..3 {
        c.text(10, 8 + k * 14, 28, [0, 0, 0]);
    }
    c.photo(10, 60, 100, 60);
    for k in 0..digits {
        c.text(90 + k * 6, 240, 1, [0, 0, 0]);
    }
    c
}

#[test]
fn a_page_number_is_ink() {
    for digits in [1, 2] {
        let c = page_with_number(digits);
        let m = c.ink().unwrap();
        assert!(c.is_ink(&m, 91, 244), "{digits} digit(s)");
        assert_eq!(ink_count(&m, (10, 60, 110, 120)), 0, "photo");
    }
}

#[test]
fn a_thin_rule_is_ink() {
    let mut c = page_with_number(0);
    c.rect(10, 200, 150, 1, [0, 0, 0]);
    let m = c.ink().unwrap();
    assert!(c.is_ink(&m, 80, 200));
}

#[test]
fn lone_pieces_need_text_elsewhere_and_keep_clear_of_photos() {
    // No text group at all: nothing is ink.
    let mut c = Canvas::white();
    c.photo(10, 60, 100, 60);
    c.text(90, 240, 1, [0, 0, 0]);
    assert!(c.ink().is_none());
    // A letter-sized dark piece right at the photo, and a solid dark block, stay.
    let mut c = page_with_number(0);
    c.text(116, 80, 1, [0, 0, 0]);
    c.rect(150, 150, 6, 6, [10, 10, 10]);
    let m = c.ink().unwrap();
    assert!(!c.is_ink(&m, 117, 84), "next to the photo");
    assert!(!c.is_ink(&m, 152, 152), "solid block");
    // A coloured lone piece stays as well.
    let mut c = page_with_number(0);
    c.text(90, 240, 1, [200, 40, 40]);
    let m = c.ink().unwrap();
    assert!(!c.is_ink(&m, 91, 244), "coloured");
}

/// Timing of the parts of a 1024 x 1024 scan (`cargo test --release ink_mask_speed --
/// --ignored --nocapture`).
#[test]
#[ignore]
fn ink_mask_speed() {
    let (w, h) = (1024usize, 1024usize);
    let mut full = vec![255u8; w * h * 4];
    let mut set = |x: usize, y: usize, v: [u8; 3]| {
        full[(y * w + x) * 4..][..4].copy_from_slice(&[v[0], v[1], v[2], 255]);
    };
    for line in 0..60 {
        for letter in 0..120 {
            for dy in 0..9 {
                set(40 + letter * 8, 30 + line * 12 + dy, [0; 3]);
                set(43 + letter * 8, 30 + line * 12 + dy, [0; 3]);
            }
        }
    }
    for y in 300..600 {
        for x in 100..900 {
            set(
                x,
                y,
                [(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8],
            );
        }
    }
    let (_, core) = paper_mask_with_core(&full, w as u32, h as u32).unwrap();
    let t = std::time::Instant::now();
    let mask = ink_mask(&full, w as u32, h as u32, &core);
    eprintln!("ink_mask: {:?}, found: {}", t.elapsed(), mask.is_some());
    let t = std::time::Instant::now();
    let _ = paper_mask_with_core(&full, w as u32, h as u32);
    eprintln!("paper_mask (for comparison): {:?}", t.elapsed());
}
