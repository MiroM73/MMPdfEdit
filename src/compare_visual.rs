//! Compare Documents, visual mode for scans and pictures (#201): the pages are compared by what
//! they look like. A fingerprint of every page aligns the two documents (`compare_visual_pages.rs`),
//! a pair of pages is laid over each other (`compare_visual_align.rs`) and the ink that only one of
//! them has is found (`compare_visual_diff.rs`). The result is the same [`Comparison`] as the one of
//! the text, with the places in [`Visual`]. Pure: the pictures come from a function the caller gives
//! (the engine in the program, drawn pages in the tests).

use crate::compare::{Change, CompareError, Comparison, DocWords, Kind, Visual};
use crate::compare_visual_align::{Grey, darkness, levelled_half, register};
use crate::compare_visual_diff::{Found, differences};
use crate::compare_visual_pages::{Fingerprint, Op, align, fingerprint, remove_common};
use crate::pdf::text::TextRect;

/// The resolution of the pictures the pages are compared at (pixels per inch of the paper).
pub const DPI: f32 = 100.0;
/// A picture has at most this many pixels: a large sheet is compared at a lower resolution.
const MAX_PIXELS: f64 = 4_000_000.0;
/// The long side of the small picture a fingerprint is made of (levelled and halved first).
const THUMB_SIDE: f32 = 512.0;
/// Which part of the progress the fingerprints take; the pairs take the rest.
const FINGERPRINT_SHARE: f32 = 0.3;

/// Gives the picture of a page: `(side, page, width, height)` with the size in pixels, grey with
/// white paper, or `None` when it cannot be drawn.
pub type Pictures<'a> = &'a dyn Fn(usize, usize, u32, u32) -> Option<Grey>;

/// The size in pixels a page of `size` points is drawn at, and the resolution that is.
fn picture_size(size: (f32, f32), dpi: f32) -> (u32, u32) {
    let scale = dpi / 72.0;
    (
        ((size.0 * scale).round() as u32).max(8),
        ((size.1 * scale).round() as u32).max(8),
    )
}

/// The resolution for a pair of pages: [`DPI`], lower when a sheet is large.
fn pair_dpi(a: (f32, f32), b: (f32, f32)) -> f32 {
    let area = |s: (f32, f32), dpi: f32| f64::from(s.0 * dpi / 72.0) * f64::from(s.1 * dpi / 72.0);
    let biggest = area(a, DPI).max(area(b, DPI));
    if biggest > MAX_PIXELS {
        DPI * (MAX_PIXELS / biggest).sqrt() as f32
    } else {
        DPI
    }
}

/// Where a box of pixels is on the page in points, kept inside the page.
fn to_points(px: [f32; 4], dpi: f32, size: (f32, f32)) -> TextRect {
    let k = 72.0 / dpi;
    TextRect {
        x0: (px[0] * k).clamp(0.0, size.0),
        y0: (px[1] * k).clamp(0.0, size.1),
        x1: (px[2] * k).clamp(0.0, size.0),
        y1: (px[3] * k).clamp(0.0, size.1),
    }
}

/// The differences of one page of the older document and one of the newer; the sides whose page
/// could not be drawn when that is so.
fn compare_pair(
    sizes: [(f32, f32); 2],
    pages: (usize, usize),
    pictures: Pictures,
) -> Result<Vec<Found>, [bool; 2]> {
    let dpi = pair_dpi(sizes[0], sizes[1]);
    let (wa, ha) = picture_size(sizes[0], dpi);
    let (wb, hb) = picture_size(sizes[1], dpi);
    let (a, b) = (pictures(0, pages.0, wa, ha), pictures(1, pages.1, wb, hb));
    let (Some(a), Some(b)) = (&a, &b) else {
        return Err([a.is_none(), b.is_none()]);
    };
    let (a, b) = (darkness(a), darkness(b));
    if !a.px.iter().chain(&b.px).any(|&v| v >= 110) {
        return Ok(Vec::new());
    }
    let to_b = register(&a, &b);
    Ok(differences(&a, &b, &to_b, dpi))
}

/// Compares the pages of two documents by their looks. `sizes` are the page sizes in points (as the
/// text boxes are given, after the rotation of the page), `progress` is told the part done (0..1,
/// never going back).
pub fn compare_visual(
    sizes: [&[(f32, f32)]; 2],
    pictures: Pictures,
    cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(f32),
) -> Result<Comparison, CompareError> {
    // The pages that could not be drawn (counted once, however often they are asked for).
    let mut failed: [Vec<bool>; 2] = [vec![false; sizes[0].len()], vec![false; sizes[1].len()]];
    // The fingerprints.
    let total = (sizes[0].len() + sizes[1].len()).max(1);
    let mut done = 0;
    let mut prints: [Vec<Fingerprint>; 2] = [Vec::new(), Vec::new()];
    for side in 0..2 {
        for (page, size) in sizes[side].iter().enumerate() {
            if cancelled() {
                return Err(CompareError::Cancelled);
            }
            let long = size.0.max(size.1).max(1.0);
            let (w, h) = picture_size(*size, THUMB_SIDE / long * 72.0);
            match pictures(side, page, w, h) {
                Some(grey) => prints[side].push(fingerprint(&levelled_half(&grey))),
                None => {
                    failed[side][page] = true;
                    prints[side].push(Fingerprint::blank());
                }
            }
            done += 1;
            progress(FINGERPRINT_SHARE * done as f32 / total as f32);
        }
    }
    let [older_prints, newer_prints] = &mut prints;
    remove_common(older_prints, newer_prints);
    let ops =
        align(&prints[0], &prints[1], cancelled, &mut |_| {}).ok_or(CompareError::Cancelled)?;
    let pairs = ops
        .iter()
        .filter(|op| matches!(op, Op::Match(..)))
        .count()
        .max(1);
    let mut build = Builder::default();
    let mut pair = 0;
    let mut anchor = (0, 0);
    for op in ops {
        match op {
            Op::Older(a) => build.removed.push(a),
            Op::Newer(b) => build.added.push(b),
            Op::Match(a, b) => {
                build.flush(anchor);
                if cancelled() {
                    return Err(CompareError::Cancelled);
                }
                let found = match compare_pair([sizes[0][a], sizes[1][b]], (a, b), pictures) {
                    Ok(found) => found,
                    Err(sides) => {
                        for (side, page) in [(0, a), (1, b)] {
                            failed[side][page] |= sides[side];
                        }
                        Vec::new()
                    }
                };
                build.pair(sizes, (a, b), &found);
                anchor = (a, b);
                pair += 1;
                progress(
                    FINGERPRINT_SHARE + (1.0 - FINGERPRINT_SHARE) * pair as f32 / pairs as f32,
                );
            }
        }
    }
    build.flush(anchor);
    progress(1.0);
    let blank = |n: usize| DocWords {
        words: Vec::new(),
        page_start: vec![0; n + 1],
        empty_pages: 0,
    };
    Ok(Comparison {
        older: blank(sizes[0].len()),
        newer: blank(sizes[1].len()),
        changes: build.changes,
        left_out_edges: false,
        visual: Some(Visual {
            boxes: build.boxes,
            sizes: [sizes[0].to_vec(), sizes[1].to_vec()],
            unrendered: failed.map(|f| f.iter().filter(|&&x| x).count()),
        }),
    })
}

/// The entries on their way, in the order of the pages.
#[derive(Default)]
struct Builder {
    changes: Vec<Change>,
    boxes: Vec<[Option<TextRect>; 2]>,
    /// The pages of a gap between two matched pages.
    removed: Vec<usize>,
    added: Vec<usize>,
}

impl Builder {
    /// Ends a gap: the pages only one document has are one entry each side. `anchor` is the pair
    /// of pages matched before the gap (where the pages would be on the other side).
    fn flush(&mut self, anchor: (usize, usize)) {
        let run = |pages: &[usize]| pages[0]..pages[pages.len() - 1] + 1;
        if !self.removed.is_empty() {
            let a = run(&self.removed);
            self.changes.push(Change {
                kind: Kind::PagesRemoved,
                a: 0..0,
                b: 0..0,
                a_pages: a,
                b_pages: anchor.1..anchor.1 + 1,
            });
            self.boxes.push([None, None]);
        }
        if !self.added.is_empty() {
            let b = run(&self.added);
            self.changes.push(Change {
                kind: Kind::PagesAdded,
                a: 0..0,
                b: 0..0,
                a_pages: anchor.0..anchor.0 + 1,
                b_pages: b,
            });
            self.boxes.push([None, None]);
        }
        self.removed.clear();
        self.added.clear();
    }

    /// The differences of a matched pair of pages.
    fn pair(&mut self, sizes: [&[(f32, f32)]; 2], (a, b): (usize, usize), found: &[Found]) {
        let dpi = pair_dpi(sizes[0][a], sizes[1][b]);
        for f in found {
            self.changes.push(Change {
                kind: f.kind,
                a: 0..0,
                b: 0..0,
                a_pages: a..a + 1,
                b_pages: b..b + 1,
            });
            self.boxes.push([
                Some(to_points(f.older, dpi, sizes[0][a])),
                Some(to_points(f.newer, dpi, sizes[1][b])),
            ]);
        }
    }
}

#[cfg(test)]
#[path = "compare_visual_output_tests.rs"]
mod output_tests;
#[cfg(test)]
#[path = "compare_visual_pdf_tests.rs"]
mod pdf_tests;
#[cfg(test)]
#[path = "compare_visual_tests.rs"]
mod tests;
