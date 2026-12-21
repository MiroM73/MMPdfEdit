//! The parts of a kept picture (issue #182): a scan that is ONE picture with text and a photo on
//! white paper is kept as a whole, because the photo makes it colourful, and its black text would
//! stay black on the dark paper. `ink_mask` finds the parts that are text (few colours, thin
//! strokes) so that they can be inverted like the page, while the photo keeps its colours.
//!
//! Pure functions over the RGBA pixels of the picture as PDFium draws it alone, and the paper
//! mask's core (the flood fill before it is grown: grown by 2 px it would swallow thin letters).
//!
//! 1. The pixels that are not paper fall into connected pieces (8 neighbours): letters, a photo.
//! 2. A big piece with many colours is a photo; it takes no part in the grouping, so a caption
//!    right under it stays a group of its own.
//! 3. The other pieces are grouped when they are near each other (letters -> words -> lines ->
//!    blocks; the distance is a fraction of the typical piece size, found on a coarse grid).
//! 4. A group of at least three pieces with few colours and thin strokes (little of its box is
//!    filled) is ink; so is a group of dark, nearly neutral strokes that is a little denser. In
//!    doubt (a logo, a chart, a few detached details of a photo) the colours are kept.
//! 5. The mask is the ink pieces grown by a few pixels (anti-aliased rims, interpolation at any
//!    zoom), without the pixels of the pieces that are not ink: ink is separated from the photo
//!    by paper.

// The pixel slices come from bitmaps of any length; `chunks_exact(4)` reads best here.
#![allow(clippy::chunks_exact_to_as_chunks)]

use std::collections::HashMap;

use super::picture_kind::PaperMask;

/// The paper of the pieces: the core of the paper mask and the almost white pixels (all channels
/// at least this much) connected to it. JPEG ringing and the soft rim of a photo are paler than
/// the letters but darker than the flood fill of the paper mask takes for white; without this
/// a caption would be joined to the photo above it by a smear.
const NEAR_WHITE: u8 = 240;

/// A piece with fewer pixels than this is a speck (noise): it never starts or joins a group.
const SPECK_AREA: u32 = 3;

/// A piece needs this many pixels before it can be a photo.
const PHOTO_MIN_AREA: u32 = 400;

/// A piece or group with at most this many colours (4 bits per channel, 90 % of the pixels) has
/// few colours; a photo needs hundreds.
const FEW_COLOURS: usize = 64;

/// A photo has at least this share of its pixels farther than `PHOTO_CORE` pixels from the paper.
const PHOTO_MIN_CORE: f32 = 0.5;
const PHOTO_CORE: usize = 3;

/// A group needs this many pieces to be taken for text.
const MIN_GROUP_PIECES: usize = 3;

/// Text fills this share of the box of its group at most (pixels that are not paper), and the
/// median piece of it (a word, a letter) fills this share of its own box at most: a flat shape
/// (a bar of a chart, a logo) is solid.
const MAX_INK_FILL: f32 = 0.5;
const MAX_PIECE_FILL: f32 = 0.75;

/// Dark, nearly neutral strokes may fill this much of the box of the group.
const MAX_DARK_FILL: f32 = 0.65;

/// Dark: the mean luma of the darkest quarter of the non-white pixels of a group is below this
/// (JPEG rims and anti-aliasing make the mean of small text much lighter than its core);
/// neutral: the mean spread between the channels is below the second value.
const DARK_LUMA: f32 = 90.0;
const NEUTRAL_CHROMA: f32 = 40.0;

/// A thin rule (an underline, a table line) is accepted a little lighter: a line of 0.5 pt is a
/// grey smear at the resolution of the picture.
const RULE_LUMA: f32 = 150.0;

/// A lone piece (a page number, a bullet) is letter-like when its short side is within these
/// multiples of the width of the pieces of the text, and its long side at most `LONE_MAX_LONG`.
const LONE_MIN: f32 = 0.3;
const LONE_MAX: f32 = 2.5;
const LONE_MAX_LONG: f32 = 8.0;

/// A rule: thin (at most this many letter sizes, but 3 pixels at least) and at least this long.
const RULE_MAX_THICK: f32 = 0.4;
const RULE_MIN_LONG: f32 = 4.0;

/// A lone piece solid to the last pixel is a block, not a digit.
const LONE_MAX_FILL: f32 = 0.9;

/// A lone piece nearer to a photo than this many letter heights is left alone (a detail of the
/// photo or its caption).
const PHOTO_CLEARANCE: i64 = 3;

/// Less ink than this many pixels is not worth storing.
const MIN_INK_PIXELS: usize = 80;

/// All channels at least this much: not counted as a colour.
const PALE: u8 = 232;

/// One piece of the picture that is not paper.
#[derive(Clone, Copy)]
struct Piece {
    area: u32,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

fn find(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        parent[i as usize] = parent[parent[i as usize] as usize];
        i = parent[i as usize];
    }
    i
}

/// Labels the connected (8 neighbours) pieces of the pixels that are not in `core`: one label per
/// pixel (0 = paper, otherwise 1 + index into the pieces).
fn label(core: &PaperMask, w: usize, h: usize) -> (Vec<u32>, Vec<Piece>) {
    let mut labels = vec![0u32; w * h];
    let mut parent: Vec<u32> = vec![0];
    for y in 0..h {
        for x in 0..w {
            if core.get(x as i64, y as i64) {
                continue;
            }
            let mut near = [0u32; 4];
            if x > 0 {
                near[0] = labels[y * w + x - 1];
            }
            if y > 0 {
                if x > 0 {
                    near[1] = labels[(y - 1) * w + x - 1];
                }
                near[2] = labels[(y - 1) * w + x];
                if x + 1 < w {
                    near[3] = labels[(y - 1) * w + x + 1];
                }
            }
            let mut best = 0u32;
            for &l in near.iter().filter(|&&l| l != 0) {
                let r = find(&mut parent, l);
                if best == 0 || r < best {
                    best = r;
                }
            }
            if best == 0 {
                best = parent.len() as u32;
                parent.push(best);
            } else {
                for &l in near.iter().filter(|&&l| l != 0) {
                    let r = find(&mut parent, l);
                    if r != best {
                        parent[r as usize] = best;
                    }
                }
            }
            labels[y * w + x] = best;
        }
    }
    // Compact labels and the box of every piece.
    let mut ids = vec![0u32; parent.len()];
    let mut pieces: Vec<Piece> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let l = labels[y * w + x];
            if l == 0 {
                continue;
            }
            let r = find(&mut parent, l) as usize;
            if ids[r] == 0 {
                pieces.push(Piece {
                    area: 0,
                    x0: x as u32,
                    y0: y as u32,
                    x1: x as u32,
                    y1: y as u32,
                });
                ids[r] = pieces.len() as u32;
            }
            labels[y * w + x] = ids[r];
            let p = &mut pieces[ids[r] as usize - 1];
            p.area += 1;
            p.x0 = p.x0.min(x as u32);
            p.x1 = p.x1.max(x as u32);
            p.y1 = y as u32;
        }
    }
    (labels, pieces)
}

fn bin(p: &[u8]) -> usize {
    (usize::from(p[0] >> 4) << 8) | (usize::from(p[1] >> 4) << 4) | usize::from(p[2] >> 4)
}

fn is_pale(p: &[u8]) -> bool {
    p[..3].iter().all(|&c| c >= PALE)
}

/// How many colours cover 90 % of the counted pixels.
fn colours(bins: &[u32]) -> usize {
    let mut sorted: Vec<u32> = bins.iter().copied().filter(|&n| n > 0).collect();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    let total: u64 = sorted.iter().map(|&n| u64::from(n)).sum();
    let (mut covered, mut n) = (0u64, 0usize);
    for c in sorted {
        covered += u64::from(c);
        n += 1;
        if covered * 10 >= total * 9 {
            break;
        }
    }
    n
}

/// What the pixels of a group tell.
struct Stats {
    pieces: usize,
    area: u64,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    /// Colours (4 bits per channel); empty for groups that do not need them.
    bins: Vec<u32>,
    /// Lumas of the counted pixels.
    lumas: Vec<u32>,
    /// The fill of the box of every piece.
    fills: Vec<f32>,
    counted: u64,
    chroma: f64,
}

impl Stats {
    fn new(pieces: usize, colours: bool) -> Self {
        Self {
            pieces,
            area: 0,
            x0: u32::MAX,
            y0: u32::MAX,
            x1: 0,
            y1: 0,
            bins: if colours { vec![0; 4096] } else { Vec::new() },
            lumas: vec![0; 256],
            fills: Vec::new(),
            counted: 0,
            chroma: 0.0,
        }
    }

    fn add_piece(&mut self, p: &Piece) {
        self.area += u64::from(p.area);
        self.x0 = self.x0.min(p.x0);
        self.y0 = self.y0.min(p.y0);
        self.x1 = self.x1.max(p.x1);
        self.y1 = self.y1.max(p.y1);
        let boxed = (p.x1 - p.x0 + 1) * (p.y1 - p.y0 + 1);
        self.fills.push(p.area as f32 / boxed as f32);
    }

    fn add_pixel(&mut self, p: &[u8]) {
        if !self.bins.is_empty() {
            self.bins[bin(p)] += 1;
        }
        let luma = 0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2]);
        self.lumas[luma.round().min(255.0) as usize] += 1;
        self.counted += 1;
        let (hi, lo) = (p[..3].iter().max(), p[..3].iter().min());
        self.chroma += f64::from(hi.copied().unwrap_or(0)) - f64::from(lo.copied().unwrap_or(0));
    }

    fn fill(&self) -> f32 {
        let boxed = u64::from(self.x1 - self.x0 + 1) * u64::from(self.y1 - self.y0 + 1);
        self.area as f32 / boxed as f32
    }

    /// The mean luma of the darkest quarter of the pixels.
    fn darkest(&self) -> f32 {
        let quarter = self.counted.div_ceil(4).max(1);
        let (mut taken, mut sum) = (0u64, 0u64);
        for (luma, &n) in self.lumas.iter().enumerate() {
            let n = u64::from(n).min(quarter - taken);
            taken += n;
            sum += n * luma as u64;
            if taken >= quarter {
                break;
            }
        }
        sum as f32 / taken.max(1) as f32
    }

    fn neutral(&self) -> bool {
        self.counted > 0 && ((self.chroma / self.counted as f64) as f32) < NEUTRAL_CHROMA
    }

    fn median_piece_fill(&self) -> f32 {
        let mut f = self.fills.clone();
        f.sort_unstable_by(f32::total_cmp);
        f.get(f.len() / 2).copied().unwrap_or(1.0)
    }

    /// A group of enough pieces with few colours and thin strokes.
    fn is_ink(&self) -> bool {
        if self.pieces < MIN_GROUP_PIECES || self.counted == 0 || colours(&self.bins) > FEW_COLOURS
        {
            return false;
        }
        let fill = self.fill();
        let dark = self.darkest() < DARK_LUMA && self.neutral();
        (fill <= MAX_INK_FILL && self.median_piece_fill() <= MAX_PIECE_FILL)
            || (dark && fill <= MAX_DARK_FILL)
    }
}

/// The ink of a picture: one bit per pixel, set for the text parts (and the paper around them,
/// which looks the same inverted); `None` when there is none worth keeping. `full` is the picture
/// (`w` x `h`, straight alpha), `core` its paper (`picture_kind::paper_mask_with_core`).
pub fn ink_mask(full: &[u8], w: u32, h: u32, core: &PaperMask) -> Option<PaperMask> {
    let (w, h) = (w as usize, h as usize);
    if w < 2 || h < 2 || full.len() < w * h * 4 || core.width as usize != w {
        return None;
    }
    let core = &extend_paper(full, core, w, h);
    let (labels, pieces) = label(core, w, h);
    if pieces.is_empty() {
        return None;
    }
    let px = |i: usize| &full[i * 4..i * 4 + 4];

    // Big pieces: photo or not.
    let big: Vec<usize> = (0..pieces.len())
        .filter(|&i| pieces[i].area >= PHOTO_MIN_AREA)
        .collect();
    let mut slot_of_big = vec![usize::MAX; pieces.len()];
    for (s, &i) in big.iter().enumerate() {
        slot_of_big[i] = s;
    }
    let mut big_bins = vec![vec![0u32; 4096]; big.len()];
    if !big.is_empty() {
        for (i, &l) in labels.iter().enumerate() {
            if l != 0 && slot_of_big[l as usize - 1] != usize::MAX && !is_pale(px(i)) {
                big_bins[slot_of_big[l as usize - 1]][bin(px(i))] += 1;
            }
        }
    }
    let mut photo = vec![false; pieces.len()];
    let many: Vec<usize> = (0..big.len())
        .filter(|&s| colours(&big_bins[s]) > FEW_COLOURS)
        .collect();
    if !many.is_empty() {
        // Colourful text (JPEG chroma noise around a blue heading) has many colours too, but no
        // solid core: a photo has pixels far from any paper.
        let mut paper = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                paper[y * w + x] = u8::from(core.get(x as i64, y as i64));
            }
        }
        let near_paper = dilate(&paper, w, h, PHOTO_CORE);
        let mut deep = vec![0u32; big.len()];
        for (i, &l) in labels.iter().enumerate() {
            if l != 0 && near_paper[i] == 0 && slot_of_big[l as usize - 1] != usize::MAX {
                deep[slot_of_big[l as usize - 1]] += 1;
            }
        }
        for s in many {
            let piece = &pieces[big[s]];
            photo[big[s]] = deep[s] as f32 >= PHOTO_MIN_CORE * piece.area as f32;
        }
    }
    drop(big_bins);

    // The size of a letter decides how near is "together".
    let candidates: Vec<usize> = (0..pieces.len())
        .filter(|&i| pieces[i].area >= SPECK_AREA && !photo[i])
        .collect();
    let mut heights: Vec<u32> = candidates
        .iter()
        .map(|&i| pieces[i].y1 - pieces[i].y0 + 1)
        .collect();
    if heights.len() < MIN_GROUP_PIECES {
        return None;
    }
    heights.sort_unstable();
    let size = i64::from(heights[heights.len() / 2]);
    let reach = size.clamp(2, 40);

    // Group the candidates whose boxes, each grown by `reach`, overlap (coarse grid).
    let mut parent: Vec<u32> = (0..pieces.len() as u32).collect();
    let cell = (4 * reach).max(16);
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let grown = |p: &Piece| {
        (
            i64::from(p.x0) - reach,
            i64::from(p.y0) - reach,
            i64::from(p.x1) + reach,
            i64::from(p.y1) + reach,
        )
    };
    for &i in &candidates {
        let (ax0, ay0, ax1, ay1) = grown(&pieces[i]);
        for cy in ay0.div_euclid(cell)..=ay1.div_euclid(cell) {
            for cx in ax0.div_euclid(cell)..=ax1.div_euclid(cell) {
                let list = grid.entry((cx, cy)).or_default();
                for &j in list.iter() {
                    let (bx0, by0, bx1, by1) = grown(&pieces[j]);
                    if ax0 <= bx1 && bx0 <= ax1 && ay0 <= by1 && by0 <= ay1 {
                        let (ri, rj) = (find(&mut parent, i as u32), find(&mut parent, j as u32));
                        parent[ri.max(rj) as usize] = ri.min(rj);
                    }
                }
                list.push(i);
            }
        }
    }
    drop(grid);

    // Count the pieces of every group; only groups of enough pieces get colour statistics.
    let mut count: HashMap<u32, usize> = HashMap::new();
    for &i in &candidates {
        *count.entry(find(&mut parent, i as u32)).or_default() += 1;
    }
    let mut group_of_piece = vec![usize::MAX; pieces.len()];
    let mut stats: Vec<Stats> = Vec::new();
    let mut slot_of_root: HashMap<u32, usize> = HashMap::new();
    for &i in &candidates {
        let root = find(&mut parent, i as u32);
        if count[&root] < MIN_GROUP_PIECES {
            continue;
        }
        let s = *slot_of_root.entry(root).or_insert_with(|| {
            stats.push(Stats::new(count[&root], true));
            stats.len() - 1
        });
        group_of_piece[i] = s;
        stats[s].add_piece(&pieces[i]);
    }
    if stats.is_empty() {
        return None;
    }
    for (i, &l) in labels.iter().enumerate() {
        if l == 0 {
            continue;
        }
        let s = group_of_piece[l as usize - 1];
        if s != usize::MAX && !is_pale(px(i)) {
            stats[s].add_pixel(px(i));
        }
    }

    // A group inside the box of a photo is a detail of the photo (an irregular outline), not text.
    let photos: Vec<&Piece> = (0..pieces.len())
        .filter(|&i| photo[i])
        .map(|i| &pieces[i])
        .collect();
    let is_ink: Vec<bool> = stats
        .iter()
        .map(|st| {
            st.is_ink()
                && !photos
                    .iter()
                    .any(|p| p.x0 <= st.x0 && p.y0 <= st.y0 && p.x1 >= st.x1 && p.y1 >= st.y1)
        })
        .collect();
    let mut ink_of_piece: Vec<bool> = group_of_piece
        .iter()
        .map(|&g| g != usize::MAX && is_ink[g])
        .collect();

    // Lone pieces (a page number, a bullet, a rule) are ink as well, when they look like the
    // text of this picture and are not near a photo.
    let widths: Vec<u32> = (0..pieces.len())
        .filter(|&i| ink_of_piece[i])
        .map(|i| (pieces[i].x1 - pieces[i].x0 + 1).min(pieces[i].y1 - pieces[i].y0 + 1))
        .collect();
    if !widths.is_empty() {
        let mut widths = widths;
        widths.sort_unstable();
        let unit = widths[widths.len() / 2] as f32;
        mark_lone(
            &Lone {
                labels: &labels,
                pieces: &pieces,
                candidates: &candidates,
                photos: &photos,
                unit,
                clearance: PHOTO_CLEARANCE * reach,
            },
            &mut parent,
            &count,
            full,
            &mut ink_of_piece,
        );
    }
    let ink_piece = |i: usize| ink_of_piece[i];

    // The ink pieces, grown; the pixels of every other piece stay as they are.
    let mut source = vec![0u8; w * h];
    let mut ink_pixels = 0usize;
    for (i, &l) in labels.iter().enumerate() {
        if l != 0 && ink_piece(l as usize - 1) {
            source[i] = 1;
            ink_pixels += 1;
        }
    }
    if ink_pixels < MIN_INK_PIXELS {
        return None;
    }
    let grown_source = dilate(&source, w, h, reach.clamp(3, 10) as usize);
    let mut mask = PaperMask::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if grown_source[i] == 0 {
                continue;
            }
            let l = labels[i];
            let other =
                l != 0 && pieces[l as usize - 1].area >= SPECK_AREA && !ink_piece(l as usize - 1);
            if !other {
                mask.set(x, y);
            }
        }
    }
    Some(mask)
}

/// What `mark_lone` looks at.
struct Lone<'a> {
    labels: &'a [u32],
    pieces: &'a [Piece],
    candidates: &'a [usize],
    photos: &'a [&'a Piece],
    /// The typical width of a piece of the text.
    unit: f32,
    /// Pixels of paper a lone piece must have to a photo.
    clearance: i64,
}

/// Marks the groups of fewer than `MIN_GROUP_PIECES` pieces that are letter-like (a digit, a
/// bullet), or a thin rule, dark and nearly neutral, and not near a photo, as ink.
fn mark_lone(
    lone: &Lone,
    parent: &mut [u32],
    count: &HashMap<u32, usize>,
    full: &[u8],
    ink_of_piece: &mut [bool],
) {
    let Lone {
        labels,
        pieces,
        candidates,
        photos,
        unit,
        clearance,
    } = *lone;
    let px = |i: usize| &full[i * 4..i * 4 + 4];
    // The small groups and their boxes.
    let mut slot_of_root: HashMap<u32, usize> = HashMap::new();
    let mut boxes: Vec<Stats> = Vec::new();
    let mut slot_of_piece = vec![usize::MAX; pieces.len()];
    for &i in candidates {
        let root = find(parent, i as u32);
        if count[&root] >= MIN_GROUP_PIECES {
            continue;
        }
        let s = *slot_of_root.entry(root).or_insert_with(|| {
            boxes.push(Stats::new(count[&root], false));
            boxes.len() - 1
        });
        boxes[s].add_piece(&pieces[i]);
        slot_of_piece[i] = s;
    }
    // Keep the ones of the right shape, away from every photo.
    let near_photo = |st: &Stats| {
        photos.iter().any(|p| {
            i64::from(st.x0) <= i64::from(p.x1) + clearance
                && i64::from(p.x0) <= i64::from(st.x1) + clearance
                && i64::from(st.y0) <= i64::from(p.y1) + clearance
                && i64::from(p.y0) <= i64::from(st.y1) + clearance
        })
    };
    let mut wanted = vec![0u8; boxes.len()]; // 1 = letter-like, 2 = rule
    for (s, st) in boxes.iter().enumerate() {
        let (bw, bh) = ((st.x1 - st.x0 + 1) as f32, (st.y1 - st.y0 + 1) as f32);
        let (short, long) = (bw.min(bh), bw.max(bh));
        let letter = short >= LONE_MIN * unit
            && short <= LONE_MAX * unit
            && long <= LONE_MAX_LONG * unit
            && st.fill() <= LONE_MAX_FILL;
        let rule = st.pieces == 1
            && short <= (RULE_MAX_THICK * unit).max(3.0)
            && long >= RULE_MIN_LONG * unit;
        if (letter || rule) && !near_photo(st) {
            wanted[s] = if letter { 1 } else { 2 };
        }
    }
    if wanted.iter().all(|&k| k == 0) {
        return;
    }
    // Their pixels.
    let mut seen: Vec<Stats> = (0..boxes.len()).map(|_| Stats::new(0, false)).collect();
    for (i, &l) in labels.iter().enumerate() {
        if l == 0 {
            continue;
        }
        let s = slot_of_piece[l as usize - 1];
        if s != usize::MAX && wanted[s] != 0 && !is_pale(px(i)) {
            seen[s].add_pixel(px(i));
        }
    }
    for &i in candidates {
        let s = slot_of_piece[i];
        if s == usize::MAX || wanted[s] == 0 {
            continue;
        }
        let limit = if wanted[s] == 2 { RULE_LUMA } else { DARK_LUMA };
        ink_of_piece[i] = seen[s].counted > 0 && seen[s].neutral() && seen[s].darkest() < limit;
    }
}

/// `core` and the almost white pixels (`NEAR_WHITE`) connected to it.
fn extend_paper(full: &[u8], core: &PaperMask, w: usize, h: usize) -> PaperMask {
    let mut out = core.clone();
    let light = |x: usize, y: usize| {
        let p = &full[(y * w + x) * 4..][..4];
        p[3] >= 24 && p[..3].iter().all(|&c| c >= NEAR_WHITE)
    };
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if out.get(x as i64, y as i64) {
                continue;
            }
            let (xi, yi) = (x as i64, y as i64);
            if light(x, y)
                && (out.get(xi - 1, yi)
                    || out.get(xi + 1, yi)
                    || out.get(xi, yi - 1)
                    || out.get(xi, yi + 1))
            {
                out.set(x, y);
                stack.push((x, y));
            }
        }
    }
    while let Some((x, y)) = stack.pop() {
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx < w && ny < h && !out.get(nx as i64, ny as i64) && light(nx, ny) {
                out.set(nx, ny);
                stack.push((nx, ny));
            }
        }
    }
    out
}

/// Grows the set pixels of `src` (`w` x `h`) by `d` pixels in every direction (a square).
fn dilate(src: &[u8], w: usize, h: usize, d: usize) -> Vec<u8> {
    let mut rows = vec![0u8; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let out = &mut rows[y * w..(y + 1) * w];
        let mut last: Option<usize> = None;
        for x in 0..w {
            if row[x] != 0 {
                last = Some(x);
            }
            if last.is_some_and(|l| x - l <= d) {
                out[x] = 1;
            }
        }
        last = None;
        for x in (0..w).rev() {
            if row[x] != 0 {
                last = Some(x);
            }
            if last.is_some_and(|l| l - x <= d) {
                out[x] = 1;
            }
        }
    }
    let mut out = vec![0u8; w * h];
    let mut last: Vec<Option<usize>> = vec![None; w];
    for y in 0..h {
        for x in 0..w {
            if rows[y * w + x] != 0 {
                last[x] = Some(y);
            }
            if last[x].is_some_and(|l| y - l <= d) {
                out[y * w + x] = 1;
            }
        }
    }
    last.fill(None);
    for y in (0..h).rev() {
        for x in 0..w {
            if rows[y * w + x] != 0 {
                last[x] = Some(y);
            }
            if last[x].is_some_and(|l| l - y <= d) {
                out[y * w + x] = 1;
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "picture_parts_tests.rs"]
mod tests;
