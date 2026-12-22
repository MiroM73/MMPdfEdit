//! Compare Documents, visual mode (#201), part 1: which page of the older document is which page of
//! the newer one. Nothing is exactly equal in two scans, so every page gets a small fingerprint (a
//! 64 x 64 map of its darkness with the large structure taken out, so the block of text and the
//! margins do not make all pages alike), pages are compared by correlation, and the two documents
//! are aligned by dynamic programming (Needleman-Wunsch): a pair below the threshold is never
//! matched, the pages left over are pages removed / added. Pure.

use crate::compare_visual_align::{Grey, darkness};
use crate::compare_visual_diff::{blank_borders, drop_small};

/// The fingerprint is `SIG` x `SIG` numbers.
pub const SIG: usize = 64;
/// The side of the box that is taken out of the map (the large structure).
const WIDE: usize = 15;
/// Ink at this level of the stretched darkness counts for blank / sparse. Low: letters of small text
/// are only grey in a thumbnail, and a page of them is not a sparse one.
const INK: u8 = 60;
/// A thumbnail with fewer ink pixels is blank; with less than this part of ink it is sparse (a page
/// number, a stamp): two sparse pages are alike.
const BLANK_PIXELS: usize = 3;
/// Parts of ink smaller than this many pixels of the thumbnail are dust.
const SPECK: usize = 8;
const SPARSE_PART: f32 = 0.003;
const SPARSE_SIMILARITY: f32 = 0.8;
/// Pages are matched at this similarity or more (correlation, 1 = the same).
pub const THRESHOLD: f32 = 0.55;
/// What leaving a page out costs (so that a match is chosen over two gaps).
const GAP: f32 = 0.02;
/// The common structure is taken out when this many pages have a fingerprint.
const COMMON_FROM: usize = 8;
/// The table is whole up to this many cells (120 x 120 pages); larger documents are aligned in a
/// band around the diagonal of this half width (plus the difference of the page counts): a pair of
/// pages costs 9 correlations of 4096 numbers, so the whole table of 3000 pages would take minutes.
const FULL_CELLS: usize = 14_400;
const BAND: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Content {
    Blank,
    Sparse,
    Full,
}

/// What a page looks like at a glance.
#[derive(Clone, Debug)]
pub struct Fingerprint {
    content: Content,
    v: Vec<f32>,
}

/// The mean of `box_side` x `box_side` cells around every cell (the edge repeated).
fn box_mean(m: &[f32], n: usize, side: usize) -> Vec<f32> {
    let r = (side / 2) as i64;
    let sig = n;
    let at = |x: i64, y: i64| {
        m[y.clamp(0, sig as i64 - 1) as usize * sig + x.clamp(0, sig as i64 - 1) as usize]
    };
    let mut rows = vec![0f32; sig * sig];
    for y in 0..sig as i64 {
        for x in 0..sig as i64 {
            rows[y as usize * sig + x as usize] = (-r..=r).map(|d| at(x + d, y)).sum::<f32>();
        }
    }
    let row = |x: i64, y: i64| rows[y.clamp(0, sig as i64 - 1) as usize * sig + x as usize];
    let n = ((2 * r + 1) * (2 * r + 1)) as f32;
    let mut out = vec![0f32; sig * sig];
    for y in 0..sig as i64 {
        for x in 0..sig as i64 {
            out[y as usize * sig + x as usize] = (-r..=r).map(|d| row(x, y + d)).sum::<f32>() / n;
        }
    }
    out
}

impl Fingerprint {
    /// A page that could not be pictured counts as blank.
    pub fn blank() -> Self {
        Self {
            content: Content::Blank,
            v: Vec::new(),
        }
    }
}

/// The fingerprint of a page picture (grey, paper white; its size does not matter much).
pub fn fingerprint(grey: &Grey) -> Fingerprint {
    fingerprint_with(grey, SIG)
}

/// The fingerprint with a map of `sig` x `sig` cells.
pub fn fingerprint_with(grey: &Grey, sig: usize) -> Fingerprint {
    let mut dark = darkness(grey);
    blank_borders(&mut dark);
    // Ink without the specks of dust (a few pixels in a part).
    let mut mask: Vec<u8> = dark.px.iter().map(|&v| (v >= INK) as u8).collect();
    drop_small(&mut mask, dark.w, dark.h, SPECK, true);
    let ink = mask.iter().filter(|&&v| v != 0).count();
    let content = if ink < BLANK_PIXELS {
        Content::Blank
    } else if (ink as f32) < SPARSE_PART * dark.px.len() as f32 {
        Content::Sparse
    } else {
        Content::Full
    };
    if content != Content::Full || dark.w < sig || dark.h < sig {
        return Fingerprint {
            content: if content == Content::Full {
                Content::Sparse
            } else {
                content
            },
            v: Vec::new(),
        };
    }
    // The page is moved so that the centre of its ink is in the middle: two scans of a sheet are
    // never put on the glass in the same place.
    let (mut sum, mut sx, mut sy) = (0u64, 0u64, 0u64);
    for y in 0..dark.h {
        for x in 0..dark.w {
            if mask[y * dark.w + x] != 0 {
                sum += 1;
                sx += x as u64;
                sy += y as u64;
            }
        }
    }
    let (ox, oy) = (
        (sx / sum.max(1)) as i64 - dark.w as i64 / 2,
        (sy / sum.max(1)) as i64 - dark.h as i64 / 2,
    );
    let mut moved = Grey {
        w: dark.w,
        h: dark.h,
        px: vec![0; dark.px.len()],
    };
    for y in 0..dark.h {
        for x in 0..dark.w {
            moved.px[y * dark.w + x] = dark.get(x as i64 + ox, y as i64 + oy);
        }
    }
    let dark = moved;
    // The mean darkness of every cell.
    let mut cells = vec![0f32; sig * sig];
    for cy in 0..sig {
        let (y0, y1) = (
            cy * dark.h / sig,
            ((cy + 1) * dark.h / sig).max(cy * dark.h / sig + 1),
        );
        for cx in 0..sig {
            let (x0, x1) = (
                cx * dark.w / sig,
                ((cx + 1) * dark.w / sig).max(cx * dark.w / sig + 1),
            );
            let mut sum = 0u64;
            for y in y0..y1 {
                sum += dark
                    .row_part(y, x0, x1)
                    .iter()
                    .map(|&v| v as u64)
                    .sum::<u64>();
            }
            cells[cy * sig + cx] = sum as f32 / ((x1 - x0) * (y1 - y0)) as f32 / 255.0;
        }
    }
    let near = box_mean(&cells, sig, 3);
    let wide = box_mean(&cells, sig, WIDE);
    let mut v: Vec<f32> = near.iter().zip(&wide).map(|(n, w)| n - w).collect();
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm < 1e-6 {
        return Fingerprint {
            content: Content::Sparse,
            v: Vec::new(),
        };
    }
    v.iter_mut().for_each(|x| *x /= norm);
    Fingerprint {
        content: Content::Full,
        v,
    }
}

/// With enough pages the structure they all share (margins, a heading, a rule, the footer) is
/// taken out of every fingerprint: it makes different pages alike. Not for a few pages, where the
/// mean would be the pages themselves.
pub fn remove_common(a: &mut [Fingerprint], b: &mut [Fingerprint]) {
    let full = |p: &&mut Fingerprint| p.content == Content::Full;
    let count = a.iter_mut().filter(full).count() + b.iter_mut().filter(full).count();
    if count < COMMON_FROM {
        return;
    }
    let len = a
        .iter()
        .chain(b.iter())
        .find(|p| p.content == Content::Full)
        .map_or(0, |p| p.v.len());
    let mut mean = vec![0f32; len];
    for p in a
        .iter()
        .chain(b.iter())
        .filter(|p| p.content == Content::Full && p.v.len() == len)
    {
        mean.iter_mut()
            .zip(&p.v)
            .for_each(|(m, x)| *m += x / count as f32);
    }
    for p in a
        .iter_mut()
        .chain(b.iter_mut())
        .filter(|p| p.content == Content::Full && p.v.len() == len)
    {
        p.v.iter_mut().zip(&mean).for_each(|(x, m)| *x -= m);
        let norm = p.v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm < 1e-6 {
            p.content = Content::Sparse;
            p.v.clear();
        } else {
            p.v.iter_mut().for_each(|x| *x /= norm);
        }
    }
}

/// The correlation of two maps with `b` shifted by (`dx`, `dy`) cells.
fn shifted_dot(a: &[f32], b: &[f32], sig: usize, dx: i64, dy: i64) -> f32 {
    let n = sig as i64;
    let (x0, x1) = (0.max(-dx) as usize, n.min(n - dx) as usize);
    let mut sum = 0f32;
    for y in 0..n {
        let by = y + dy;
        if by < 0 || by >= n {
            continue;
        }
        let ra = &a[y as usize * sig + x0..y as usize * sig + x1];
        let from = by as usize * sig + (x0 as i64 + dx) as usize;
        let rb = &b[from..from + ra.len()];
        sum += ra.iter().zip(rb).map(|(p, q)| p * q).sum::<f32>();
    }
    sum
}

/// How alike two pages look: the best correlation over shifts of one cell, 0..1.
pub fn similarity(a: &Fingerprint, b: &Fingerprint) -> f32 {
    match (a.content, b.content) {
        (Content::Blank, Content::Blank) => 1.0,
        (Content::Blank, _) | (_, Content::Blank) => 0.0,
        (Content::Sparse, Content::Sparse) => SPARSE_SIMILARITY,
        (Content::Sparse, _) | (_, Content::Sparse) => 0.0,
        (Content::Full, Content::Full) => {
            if a.v.len() != b.v.len() {
                return 0.0;
            }
            let sig = (a.v.len() as f32).sqrt().round() as usize;
            let mut best = shifted_dot(&a.v, &b.v, sig, 0, 0);
            // A page the other is not yet like is tried shifted by a cell: the scans were not put on
            // the glass in the same place.
            if best < 0.85 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if dx != 0 || dy != 0 {
                            best = best.max(shifted_dot(&a.v, &b.v, sig, dx, dy));
                        }
                    }
                }
            }
            best.clamp(0.0, 1.0)
        }
    }
}

/// One step of the alignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// Page of the older document and page of the newer one are the same page.
    Match(usize, usize),
    /// A page only the older document has.
    Older(usize),
    /// A page only the newer document has.
    Newer(usize),
}

const DIAGONAL: u8 = 0;
const UP: u8 = 1;
const LEFT: u8 = 2;

/// The alignment of the pages of two documents; `None` when `cancelled`. `progress` is told the
/// part done (0..1) now and then.
pub fn align(
    a: &[Fingerprint],
    b: &[Fingerprint],
    cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(f32),
) -> Option<Vec<Op>> {
    let (n, m) = (a.len(), b.len());
    let full = (n + 1) * (m + 1) <= FULL_CELLS;
    let band = BAND + n.abs_diff(m);
    // The window of the row `i`: columns `lo..=hi`.
    let window = |i: usize| -> (usize, usize) {
        if full {
            return (0, m);
        }
        let centre = (i * m).checked_div(n).unwrap_or(0);
        (centre.saturating_sub(band), (centre + band).min(m))
    };
    let mut score: Vec<Vec<f32>> = Vec::with_capacity(n + 1);
    let mut trace: Vec<Vec<u8>> = Vec::with_capacity(n + 1);
    for i in 0..=n {
        if cancelled() {
            return None;
        }
        if i % 8 == 0 {
            progress(i as f32 / (n + 1) as f32);
        }
        let (lo, hi) = window(i);
        let mut row = vec![f32::NEG_INFINITY; hi - lo + 1];
        let mut how = vec![LEFT; hi - lo + 1];
        let (plo, phi) = if i > 0 { window(i - 1) } else { (0, 0) };
        for j in lo..=hi {
            let k = j - lo;
            if i == 0 {
                row[k] = -(j as f32) * GAP;
                continue;
            }
            let mut best = (f32::NEG_INFINITY, LEFT);
            let previous = |jj: usize| -> f32 {
                if jj >= plo && jj <= phi {
                    score[i - 1][jj - plo]
                } else {
                    f32::NEG_INFINITY
                }
            };
            if j > 0 {
                let diagonal = previous(j - 1);
                if diagonal > f32::NEG_INFINITY {
                    let s = similarity(&a[i - 1], &b[j - 1]);
                    if s >= THRESHOLD {
                        best = (diagonal + s - THRESHOLD, DIAGONAL);
                    }
                }
                if k > 0 && row[k - 1] - GAP > best.0 {
                    best = (row[k - 1] - GAP, LEFT);
                }
            }
            let up = previous(j) - GAP;
            if up > best.0 {
                best = (up, UP);
            }
            row[k] = best.0;
            how[k] = best.1;
        }
        score.push(row);
        trace.push(how);
    }
    progress(1.0);
    let mut ops = Vec::new();
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        let (lo, _) = window(i);
        let step = if i == 0 {
            LEFT
        } else if j == 0 {
            UP
        } else {
            trace[i][j - lo]
        };
        match step {
            DIAGONAL => {
                ops.push(Op::Match(i - 1, j - 1));
                i -= 1;
                j -= 1;
            }
            UP => {
                ops.push(Op::Older(i - 1));
                i -= 1;
            }
            _ => {
                ops.push(Op::Newer(j - 1));
                j -= 1;
            }
        }
    }
    ops.reverse();
    Some(ops)
}

#[cfg(test)]
#[path = "compare_visual_pages_tests.rs"]
mod tests;
