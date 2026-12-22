//! Compare Documents, visual mode (#201), part 3: the differences of two registered page pictures.
//! Ink of one page with no ink of the other within a small distance (a line that is a bit lighter or
//! a pixel off is no difference), blocks whose mean darkness differs (a photo changed without
//! edges), tiles with other letters (`compare_visual_tiles.rs`), specks dropped, the rest joined into boxes: a changed paragraph is one box. Pure. All
//! distances are in millimetres and turned into pixels with the resolution of the pictures.

use crate::compare::Kind;
use crate::compare_visual_align::{Affine, Grey, warp};
use crate::compare_visual_tiles::{middle, other_shapes, whole};

/// Ink: darker than `INK` is ink, darker than `WEAK` still counts as ink of the other picture
/// (levels of the stretched darkness 0..255, so the brightness of a scan does not matter).
const INK: u8 = 110;
const WEAK: u8 = 60;
/// Ink of one picture is a difference when the other has none within this distance (mm).
const RADIUS_MM: f32 = 0.5;
/// Parts of a difference smaller than this (mm squared) are specks of dust.
const SPECK_MM2: f32 = 1.0;
/// Blocks of this side (mm) are compared by their mean darkness; the difference (of 255) that
/// counts, and the blocks a difference must cover.
const BLOCK_MM: f32 = 2.0;
const BLOCK_DIFF: i32 = 56;
const BLOCK_MIN: usize = 6;
/// This part of the ink of a tile must have ink of the other page at its place to have stayed.
const STAYED: f32 = 0.95;
/// Differences closer than this are one box (mm): across lines and along a line (about two equal
/// words between two changes, as in the text mode).
const JOIN_Y_MM: f32 = 6.0;
const JOIN_X_MM: f32 = 40.0;
/// A box is a little larger than the differences in it (mm).
const PAD_MM: f32 = 0.7;
/// The part of the page (each side) that is not looked at where the scan has a dark border.
const EDGE: f32 = 0.02;
/// A row or column of the page with this mean darkness (of 255) is part of a dark border.
const BORDER: u32 = 100;
/// More than this part of the ink of both pages being a difference makes the whole page one.
const WHOLE_SHARE: f32 = 0.5;
/// The border is looked for in this part of the page from every edge.
const BORDER_DEPTH: f32 = 0.06;
/// More boxes than this, or boxes that cover more of the page than this part, are one box.
const MAX_BOXES: usize = 40;
const MAX_COVER: f32 = 0.6;

/// A difference: its kind and its box on the older page (pixels of the older picture) and on the
/// newer one (pixels of the newer picture).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub kind: Kind,
    pub older: [f32; 4],
    pub newer: [f32; 4],
}

const A_ONLY: u8 = 1;
const B_ONLY: u8 = 2;
const A_BLOCK: u8 = 4;
const B_BLOCK: u8 = 8;

fn px(mm: f32, dpi: f32) -> usize {
    (mm * dpi / 25.4).round().max(1.0) as usize
}

/// The mask with every set pixel grown by `rx` / `ry` pixels (a box).
fn dilate(mask: &[u8], w: usize, h: usize, rx: usize, ry: usize) -> Vec<u8> {
    let spread = |src: &[u8], len: usize, lines: usize, stride: usize, step: usize, r: usize| {
        let mut out = vec![0u8; src.len()];
        for line in 0..lines {
            let at = |i: usize| line * stride + i * step;
            let mut count = 0usize;
            // A window of `2r + 1` slides along the line.
            for i in 0..len.min(r) {
                count += (src[at(i)] != 0) as usize;
            }
            for i in 0..len {
                if i + r < len {
                    count += (src[at(i + r)] != 0) as usize;
                }
                if i > r {
                    count -= (src[at(i - r - 1)] != 0) as usize;
                }
                out[at(i)] = (count > 0) as u8;
            }
        }
        out
    };
    let horizontal = spread(mask, w, h, w, 1, rx);
    spread(&horizontal, h, w, 1, w, ry)
}

/// Clears the set pixels of `mask` whose connected part has fewer than `min` pixels.
pub(crate) fn drop_small(mask: &mut [u8], w: usize, h: usize, min: usize, eight: bool) {
    let mut label = vec![0u32; mask.len()];
    let mut parent: Vec<u32> = vec![0];
    fn root(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            parent[x as usize] = parent[parent[x as usize] as usize];
            x = parent[x as usize];
        }
        x
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if mask[i] == 0 {
                continue;
            }
            let mut near = [0u32; 4];
            if x > 0 {
                near[0] = label[i - 1];
            }
            if y > 0 {
                near[1] = label[i - w];
                if eight && x > 0 {
                    near[2] = label[i - w - 1];
                }
                if eight && x + 1 < w {
                    near[3] = label[i - w + 1];
                }
            }
            let first = near.iter().copied().find(|&l| l != 0);
            let own = match first {
                None => {
                    let l = parent.len() as u32;
                    parent.push(l);
                    l
                }
                Some(f) => {
                    let r = root(&mut parent, f);
                    for &l in near.iter().filter(|&&l| l != 0) {
                        let o = root(&mut parent, l);
                        if o != r {
                            parent[o as usize] = r;
                        }
                    }
                    r
                }
            };
            label[i] = own;
        }
    }
    let mut size = vec![0usize; parent.len()];
    for &l in label.iter().filter(|&&l| l != 0) {
        size[root(&mut parent, l) as usize] += 1;
    }
    for (m, &l) in mask.iter_mut().zip(&label) {
        if l != 0 && size[root(&mut parent, l) as usize] < min {
            *m = 0;
        }
    }
}

/// The mean darkness of the strip `x0..x1` x `y0..y1`.
fn strip_mean(g: &Grey, x0: usize, x1: usize, y0: usize, y1: usize) -> u32 {
    let mut sum = 0u64;
    for y in y0..y1 {
        sum += g.row_part(y, x0, x1).iter().map(|&v| v as u64).sum::<u64>();
    }
    (sum / ((x1 - x0) * (y1 - y0)).max(1) as u64) as u32
}

/// The differences between `a` (the older picture) and `b` (the newer) when `to_b` maps the pixels
/// of `a` to those of `b`; `dpi` is the resolution of the pictures. Boxes in reading order.
pub fn differences(a: &Grey, b: &Grey, to_b: &Affine, dpi: f32) -> Vec<Found> {
    let (w, h) = (a.w, a.h);
    if w < 16 || h < 16 {
        return Vec::new();
    }
    let bw = warp(b, to_b, w, h);
    let r = px(RADIUS_MM, dpi);
    let near_a = dilate(&threshold(a, WEAK), w, h, r, r);
    let near_b = dilate(&threshold(&bw, WEAK), w, h, r, r);
    let mut diff = vec![0u8; w * h];
    let mut only_a = vec![0u8; w * h];
    let mut only_b = vec![0u8; w * h];
    for i in 0..w * h {
        only_a[i] = (a.px[i] >= INK && near_b[i] == 0) as u8;
        only_b[i] = (bw.px[i] >= INK && near_a[i] == 0) as u8;
    }
    let speck = ((SPECK_MM2 * (dpi / 25.4).powi(2)).round() as usize).max(2);
    drop_small(&mut only_a, w, h, speck, true);
    drop_small(&mut only_b, w, h, speck, true);
    for i in 0..w * h {
        diff[i] = (only_a[i] * A_ONLY) | (only_b[i] * B_ONLY);
    }
    block_differences(a, &bw, dpi, &mut diff);
    shape_differences(a, &bw, dpi, &mut diff);
    clear_borders(a, &bw, &mut diff);
    let ink = a.px.iter().chain(&bw.px).filter(|&&v| v >= INK).count();
    let turned = runs_vertically(a);
    boxes(&diff, (w, h), dpi, (to_b, b), ink, turned)
}

/// The lines of text run up or down the page (a page turned by 90 degrees): between the lines
/// there are rows (or columns) with no ink, so more of the columns than of the rows are empty.
fn runs_vertically(a: &Grey) -> bool {
    let (mut rows, mut cols) = (vec![0u32; a.h], vec![0u32; a.w]);
    for (y, count) in rows.iter_mut().enumerate() {
        for (x, &v) in a.row(y).iter().enumerate() {
            if v >= INK {
                *count += 1;
                cols[x] += 1;
            }
        }
    }
    // The part of the span of the ink where (almost) nothing is.
    let empty = |sums: &[u32]| -> f32 {
        let max = sums.iter().copied().max().unwrap_or(0);
        let Some(first) = sums.iter().position(|&n| n > 0) else {
            return 0.0;
        };
        let last = sums.iter().rposition(|&n| n > 0).unwrap_or(first);
        let span = &sums[first..=last];
        span.iter().filter(|&&n| n * 25 <= max).count() as f32 / span.len() as f32
    };
    empty(&cols) > empty(&rows) + 0.1
}

fn threshold(g: &Grey, level: u8) -> Vec<u8> {
    g.px.iter().map(|&v| (v >= level) as u8).collect()
}

/// Other letters in the same place: marks the ink of both pages there, or of one when it is only
/// drawn over what stayed (a stamp on a text).
fn shape_differences(a: &Grey, b: &Grey, dpi: f32, diff: &mut [u8]) {
    let (w, h) = (a.w, a.h);
    let r = px(RADIUS_MM / 2.0, dpi);
    let near_a = dilate(&threshold(a, WEAK), w, h, r, r);
    let near_b = dilate(&threshold(b, WEAK), w, h, r, r);
    // Nearly all ink of `g` in the tile has ink of the other page at its place.
    let stayed = |g: &Grey, near: &[u8], [x0, y0, x1, y1]: [usize; 4]| {
        let (mut ink, mut found) = (0u32, 0u32);
        for y in y0..y1 {
            for i in y * w + x0..y * w + x1 {
                if g.px[i] >= INK {
                    ink += 1;
                    found += u32::from(near[i]);
                }
            }
        }
        found as f32 >= STAYED * ink as f32
    };
    for tile in other_shapes(a, b) {
        let area = whole(tile);
        let (old, new) = (stayed(a, &near_b, area), stayed(b, &near_a, area));
        let [x0, y0, x1, y1] = middle(tile);
        for y in y0..y1 {
            for i in y * w + x0..y * w + x1 {
                if a.px[i] >= INK && (!old || new) {
                    diff[i] |= A_BLOCK;
                }
                if b.px[i] >= INK && (!new || old) {
                    diff[i] |= B_BLOCK;
                }
            }
        }
    }
}

/// Blocks whose mean darkness differs much (a picture changed without edges): marks their pixels.
fn block_differences(a: &Grey, b: &Grey, dpi: f32, diff: &mut [u8]) {
    let side = px(BLOCK_MM, dpi).max(2);
    let (bx, by) = (a.w / side, a.h / side);
    let mut flags = vec![0u8; bx * by];
    for y in 0..by {
        for x in 0..bx {
            let (ma, mb) = (
                strip_mean(a, x * side, (x + 1) * side, y * side, (y + 1) * side) as i32,
                strip_mean(b, x * side, (x + 1) * side, y * side, (y + 1) * side) as i32,
            );
            if (ma - mb).abs() >= BLOCK_DIFF {
                flags[y * bx + x] = if ma > mb { A_BLOCK } else { B_BLOCK };
            }
        }
    }
    let mut present: Vec<u8> = flags.iter().map(|&f| (f != 0) as u8).collect();
    drop_small(&mut present, bx, by, BLOCK_MIN, false);
    for y in 0..by {
        for x in 0..bx {
            if present[y * bx + x] == 0 {
                continue;
            }
            for yy in y * side..(y + 1) * side {
                for v in &mut diff[yy * a.w + x * side..yy * a.w + (x + 1) * side] {
                    *v |= flags[y * bx + x];
                }
            }
        }
    }
}

/// How far from an edge the dark border a scanner lid leaves reaches (rows or columns that are dark
/// all over, the first ones perhaps paper); 0 when there is none.
fn border_width(g: &Grey, edge: Edge) -> usize {
    let (along, depth) = match edge {
        Edge::Left | Edge::Right => (g.h, (g.w as f32 * BORDER_DEPTH) as usize),
        Edge::Top | Edge::Bottom => (g.w, (g.h as f32 * BORDER_DEPTH) as usize),
    };
    let mean = |i: usize| -> u32 {
        let sum: u64 = match edge {
            Edge::Left => (0..g.h).map(|y| g.px[y * g.w + i] as u64).sum(),
            Edge::Right => (0..g.h).map(|y| g.px[y * g.w + g.w - 1 - i] as u64).sum(),
            Edge::Top => g.row(i).iter().map(|&v| v as u64).sum(),
            Edge::Bottom => g.row(g.h - 1 - i).iter().map(|&v| v as u64).sum(),
        };
        (sum / along as u64) as u32
    };
    // The picture may start with a little paper before the border (it was moved to lie over the other).
    let Some(first) = (0..depth).find(|&i| mean(i) >= BORDER) else {
        return 0;
    };
    first + (first..depth).take_while(|&i| mean(i) >= BORDER).count()
}

#[derive(Clone, Copy)]
enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

/// Takes the dark border a scan has (the lid of the scanner) out of a darkness map: it is paper.
pub(crate) fn blank_borders(g: &mut Grey) {
    let (w, h) = (g.w, g.h);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        let width = border_width(g, edge);
        if width == 0 {
            continue;
        }
        // The border is not straight when the scan is turned: a little more than it is.
        match edge {
            Edge::Left | Edge::Right => {
                let n = (width + ((w as f32 * EDGE) as usize).max(1)).min(w);
                for row in g.px.chunks_exact_mut(w) {
                    match edge {
                        Edge::Left => row[..n].fill(0),
                        _ => row[w - n..].fill(0),
                    }
                }
            }
            Edge::Top => {
                let n = (width + ((h as f32 * EDGE) as usize).max(1)).min(h);
                g.px[..n * w].fill(0);
            }
            Edge::Bottom => {
                let n = (width + ((h as f32 * EDGE) as usize).max(1)).min(h);
                g.px[(h - n) * w..].fill(0);
            }
        }
    }
}

/// Where a scan has a dark border along an edge (the lid of the scanner) nothing is looked at in
/// the border and the outer part of the page next to it: the border is never in the same place twice.
fn clear_borders(a: &Grey, b: &Grey, diff: &mut [u8]) {
    let (w, h) = (a.w, a.h);
    let margin = |len: usize| ((len as f32 * EDGE) as usize).max(1);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        let width = border_width(a, edge).max(border_width(b, edge));
        if width == 0 {
            continue;
        }
        match edge {
            Edge::Left | Edge::Right => {
                let n = (width + margin(w)).min(w);
                for y in 0..h {
                    let row = &mut diff[y * w..(y + 1) * w];
                    match edge {
                        Edge::Left => row[..n].fill(0),
                        _ => row[w - n..].fill(0),
                    }
                }
            }
            Edge::Top => diff[..(width + margin(h)).min(h) * w].fill(0),
            Edge::Bottom => diff[h.saturating_sub(width + margin(h)) * w..].fill(0),
        }
    }
}

/// What a joined group of differences adds up to.
#[derive(Clone, Copy, Default)]
struct Group {
    bounds: Option<[usize; 4]>,
    a: usize,
    b: usize,
}

/// The boxes of the differences: pixels closer than the join distances share a box.
fn boxes(
    diff: &[u8],
    (w, h): (usize, usize),
    dpi: f32,
    (to_b, b): (&Affine, &Grey),
    ink: usize,
    turned: bool,
) -> Vec<Found> {
    let cell = px(1.0, dpi);
    let (cw, ch) = (w.div_ceil(cell), h.div_ceil(cell));
    let mut cells = vec![0u8; cw * ch];
    for y in 0..h {
        for x in 0..w {
            if diff[y * w + x] != 0 {
                cells[(y / cell) * cw + x / cell] = 1;
            }
        }
    }
    if !cells.contains(&1) {
        return Vec::new();
    }
    // Along the lines of text the changes are joined over a wider gap than across them.
    let (gap_x, gap_y) = if turned {
        (JOIN_Y_MM, JOIN_X_MM)
    } else {
        (JOIN_X_MM, JOIN_Y_MM)
    };
    let cells_of = |mm: f32| (mm / 2.0 * dpi / 25.4 / cell as f32).ceil() as usize;
    let joined = dilate(&cells, cw, ch, cells_of(gap_x), cells_of(gap_y));
    // The parts of the joined mask, numbered.
    let mut part = vec![0usize; cw * ch];
    let mut parts = 0;
    for start in 0..cw * ch {
        if joined[start] == 0 || part[start] != 0 {
            continue;
        }
        parts += 1;
        part[start] = parts;
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            let (x, y) = (i % cw, i / cw);
            let mut push = |j: usize| {
                if joined[j] != 0 && part[j] == 0 {
                    part[j] = parts;
                    stack.push(j);
                }
            };
            if x > 0 {
                push(i - 1);
            }
            if x + 1 < cw {
                push(i + 1);
            }
            if y > 0 {
                push(i - cw);
            }
            if y + 1 < ch {
                push(i + cw);
            }
        }
    }
    let mut groups = vec![Group::default(); parts + 1];
    for y in 0..h {
        for x in 0..w {
            let d = diff[y * w + x];
            if d == 0 {
                continue;
            }
            let g = &mut groups[part[(y / cell) * cw + x / cell]];
            g.bounds = Some(match g.bounds {
                None => [x, y, x + 1, y + 1],
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)],
            });
            g.a += (d & (A_ONLY | A_BLOCK) != 0) as usize;
            g.b += (d & (B_ONLY | B_BLOCK) != 0) as usize;
        }
    }
    let pad = PAD_MM * dpi / 25.4;
    let page = [0.0, 0.0, w as f32, h as f32];
    let mut items: Vec<([f32; 4], usize, usize)> = groups
        .iter()
        .filter_map(|g| {
            let [x0, y0, x1, y1] = g.bounds?;
            let rect = clamp_box(
                [
                    x0 as f32 - pad,
                    y0 as f32 - pad,
                    x1 as f32 + pad,
                    y1 as f32 + pad,
                ],
                page,
            );
            Some((rect, g.a, g.b))
        })
        .collect();
    let differing: usize = items.iter().map(|i| i.1 + i.2).sum();
    // Boxes that overlap are one box.
    let mut at = 0;
    while at < items.len() && items.len() < 400 {
        let other = (0..items.len()).find(|&o| o != at && overlap(&items[at].0, &items[o].0));
        match other {
            Some(o) => {
                let (r, a, b) = items.swap_remove(o.max(at));
                let keep = o.min(at);
                items[keep] = (
                    union(&items[keep].0, &r),
                    items[keep].1 + a,
                    items[keep].2 + b,
                );
                at = 0;
            }
            None => at += 1,
        }
    }
    let mut found: Vec<Found> = items
        .iter()
        .map(|&(rect, ga, gb)| Found {
            kind: kind_of(ga, gb),
            older: rect,
            newer: mapped(&rect, to_b, b),
        })
        .collect();
    let area: f32 = found
        .iter()
        .map(|f| (f.older[2] - f.older[0]) * (f.older[3] - f.older[1]))
        .sum();
    if found.len() > MAX_BOXES
        || area > MAX_COVER * (w * h) as f32
        || differing as f32 > WHOLE_SHARE * ink as f32
    {
        return vec![Found {
            kind: Kind::Changed,
            older: page,
            newer: [0.0, 0.0, b.w as f32, b.h as f32],
        }];
    }
    found.sort_by(|p, q| {
        p.older[1]
            .total_cmp(&q.older[1])
            .then(p.older[0].total_cmp(&q.older[0]))
    });
    found
}

fn overlap(p: &[f32; 4], q: &[f32; 4]) -> bool {
    p[0] < q[2] && q[0] < p[2] && p[1] < q[3] && q[1] < p[3]
}

fn union(p: &[f32; 4], q: &[f32; 4]) -> [f32; 4] {
    [
        p[0].min(q[0]),
        p[1].min(q[1]),
        p[2].max(q[2]),
        p[3].max(q[3]),
    ]
}

/// Ink only in the older page is removed, ink only in the newer one added, both a change.
fn kind_of(older: usize, newer: usize) -> Kind {
    if newer * 10 < older {
        Kind::Removed
    } else if older * 10 < newer {
        Kind::Added
    } else {
        Kind::Changed
    }
}

fn clamp_box(r: [f32; 4], within: [f32; 4]) -> [f32; 4] {
    [
        r[0].clamp(within[0], within[2]),
        r[1].clamp(within[1], within[3]),
        r[2].clamp(within[0], within[2]),
        r[3].clamp(within[1], within[3]),
    ]
}

/// The box of the older picture as it lies on the newer one: the box of its four corners.
fn mapped(r: &[f32; 4], to_b: &Affine, b: &Grey) -> [f32; 4] {
    let corners = [(r[0], r[1]), (r[2], r[1]), (r[0], r[3]), (r[2], r[3])]
        .map(|(x, y)| to_b.apply(f64::from(x), f64::from(y)));
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (x, y) in corners {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    clamp_box(
        [x0 as f32, y0 as f32, x1 as f32, y1 as f32],
        [0.0, 0.0, b.w as f32, b.h as f32],
    )
}

#[cfg(test)]
#[path = "compare_visual_diff_tests.rs"]
mod tests;
