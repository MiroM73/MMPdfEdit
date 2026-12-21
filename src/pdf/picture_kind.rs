//! What kind of picture is it (issue #177): pure functions over the RGBA pixels of one picture as
//! PDFium draws it alone (straight alpha), used by the dark pages that keep pictures.
//!
//! - `classify` decides whether the picture is kept as it is (photos, colourful pictures, soft
//!   shadows) or inverted like the page (line art, diagrams, screenshots of text, pale decorative
//!   backgrounds).
//! - `paper_mask` finds the white background of an opaque picture: the near-white area that is
//!   connected to its edge.

// The pixel slices come from bitmaps of any length; `chunks_exact(4)` reads best here.
#![allow(clippy::chunks_exact_to_as_chunks)]

/// The long side of the small version a picture is classified on.
pub const SMALL_SIDE: u32 = 160;

/// A pixel with less alpha than this is not part of the picture (it is the paper under it).
const VISIBLE_ALPHA: u8 = 24;

/// A pixel with at least this much alpha is solid.
const SOLID_ALPHA: u8 = 250;

/// All channels at least this much: "white" for the share of the picture that is paper-like.
const PALE: u8 = 232;

/// A picture is pale / flat only when at least this share of it is paper-like (white or
/// transparent): a photo that fills its frame is never pale.
const PALE_MIN_SHARE: f32 = 0.5;

/// A pale picture is flat (line art, a screenshot) when this few colours cover 90 % of what is
/// not white. Colours are quantised to 4 bits per channel, so a ramp from one ink to white is 16
/// colours; the anti-aliasing of two or three inks stays under the limit, a photo needs hundreds.
const FLAT_MAX_COLOURS: usize = 64;

/// A dark picture (mean brightness of what is visible below this, 0..255) whose solid pixels
/// are fewer than `SHADOW_MAX_SOLID_SHARE` of the visible ones is a shadow: soft, drawn with a
/// mask, meant to darken what is under it.
const SHADOW_MAX_LUMA: f32 = 64.0;
const SHADOW_MAX_SOLID_SHARE: f32 = 0.05;

/// Channels at least this much count as the white background of a picture (`paper_mask`).
const BACKGROUND_WHITE: u8 = 250;

/// At least this share of the border of a picture must be white for it to have a white background
/// of its own.
const BORDER_MIN_WHITE: f32 = 0.6;

/// A picture with more than this share of non-solid pixels has a transparency of its own (a
/// soft mask, a cut-out shape); the few anti-aliased pixels at the edge of a plain picture do
/// not count.
const OPAQUE_MAX_TRANSPARENT: f32 = 0.02;

/// How far the white area is grown into the picture (pixels of the mask); the actual whiteness of
/// the pixel decides in the end, so only the anti-aliased rim is reached.
const GROW: usize = 2;

/// What is done with a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Shown in its own colours.
    Keep,
    /// Inverted like the page.
    Flat,
}

/// A reduced copy of an RGBA bitmap, long side at most `max_side`: box average, colours weighted
/// by alpha (straight alpha in and out). Returns the pixels and the new size; a bitmap that is
/// small enough is copied.
pub fn reduce(rgba: &[u8], w: u32, h: u32, max_side: u32) -> (Vec<u8>, u32, u32) {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return (Vec::new(), 0, 0);
    }
    let long = w.max(h);
    let max_side = max_side.max(1) as usize;
    if long <= max_side {
        return (rgba[..w * h * 4].to_vec(), w as u32, h as u32);
    }
    let nw = (w * max_side / long).max(1);
    let nh = (h * max_side / long).max(1);
    let mut out = Vec::with_capacity(nw * nh * 4);
    for ny in 0..nh {
        let (y0, y1) = (ny * h / nh, ((ny + 1) * h / nh).max(ny * h / nh + 1));
        for nx in 0..nw {
            let (x0, x1) = (nx * w / nw, ((nx + 1) * w / nw).max(nx * w / nw + 1));
            let (mut sum, mut alpha, mut count) = ([0u64; 3], 0u64, 0u64);
            for y in y0..y1.min(h) {
                for px in rgba[(y * w + x0) * 4..(y * w + x1.min(w)) * 4].chunks_exact(4) {
                    let a = u64::from(px[3]);
                    for c in 0..3 {
                        sum[c] += u64::from(px[c]) * a;
                    }
                    alpha += a;
                    count += 1;
                }
            }
            if alpha == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let c = |i: usize| ((sum[i] + alpha / 2) / alpha) as u8;
                out.extend_from_slice(&[c(0), c(1), c(2), ((alpha + count / 2) / count) as u8]);
            }
        }
    }
    (out, nw as u32, nh as u32)
}

/// The share of pixels that are not solid.
pub fn transparent_share(rgba: &[u8]) -> f32 {
    let n = rgba.len() / 4;
    if n == 0 {
        return 0.0;
    }
    let t = rgba.chunks_exact(4).filter(|p| p[3] < SOLID_ALPHA).count();
    t as f32 / n as f32
}

/// A picture without a transparency of its own (see `OPAQUE_MAX_TRANSPARENT`).
pub fn is_opaque(rgba: &[u8]) -> bool {
    transparent_share(rgba) <= OPAQUE_MAX_TRANSPARENT
}

/// Decides what to do with a picture. `full` is the picture as drawn (any size, straight alpha),
/// `small` the reduced copy of it (`reduce`) the colours are counted on.
pub fn classify(full: &[u8], small: &[u8]) -> Kind {
    let total = small.len() / 4;
    let mut visible = 0usize;
    let mut paper = 0usize;
    let mut ink = 0usize;
    let mut luma = 0.0f64;
    let mut bins = vec![0u32; 4096];
    for px in small.chunks_exact(4) {
        if px[3] < VISIBLE_ALPHA {
            paper += 1;
            continue;
        }
        visible += 1;
        if px[..3].iter().all(|&c| c >= PALE) {
            paper += 1;
            continue;
        }
        ink += 1;
        luma += 0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2]);
        let q = |c: u8| usize::from(c >> 4);
        bins[(q(px[0]) << 8) | (q(px[1]) << 4) | q(px[2])] += 1;
    }
    if visible == 0 || ink == 0 {
        // Nothing to see, or only white: there is nothing to keep.
        return Kind::Flat;
    }
    // A shadow: dark and soft (almost nothing of it is solid).
    let solid = full.chunks_exact(4).filter(|p| p[3] >= SOLID_ALPHA).count();
    let seen = full
        .chunks_exact(4)
        .filter(|p| p[3] >= VISIBLE_ALPHA)
        .count();
    if (luma / ink as f64) < f64::from(SHADOW_MAX_LUMA)
        && (solid as f32) < SHADOW_MAX_SOLID_SHARE * seen as f32
    {
        return Kind::Keep;
    }
    if (paper as f32) < PALE_MIN_SHARE * total as f32 {
        return Kind::Keep;
    }
    // Pale: few colours (line art) or many (a photo on white)?
    bins.sort_unstable_by(|a, b| b.cmp(a));
    let (mut covered, mut colours) = (0usize, 0usize);
    for &n in bins.iter().take_while(|&&n| n > 0) {
        covered += n as usize;
        colours += 1;
        if covered * 10 >= ink * 9 {
            break;
        }
    }
    if colours <= FLAT_MAX_COLOURS {
        Kind::Flat
    } else {
        Kind::Keep
    }
}

/// The white background of a picture: one bit per pixel of the picture, set for the paper-like
/// area that is connected to its edge (grown by a pixel or two).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaperMask {
    pub width: u32,
    pub height: u32,
    bits: Vec<u64>,
}

impl PaperMask {
    pub(super) fn new(width: usize, height: usize) -> Self {
        Self {
            width: width as u32,
            height: height as u32,
            bits: vec![0; (width * height).div_ceil(64)],
        }
    }

    pub(super) fn set(&mut self, x: usize, y: usize) {
        let i = y * self.width as usize + x;
        self.bits[i / 64] |= 1 << (i % 64);
    }

    /// Whether the pixel is paper; outside of the picture it is not.
    pub fn get(&self, x: i64, y: i64) -> bool {
        if x < 0 || y < 0 || x >= i64::from(self.width) || y >= i64::from(self.height) {
            return false;
        }
        let i = y as usize * self.width as usize + x as usize;
        self.bits[i / 64] >> (i % 64) & 1 != 0
    }

    /// The memory the mask takes, in bytes.
    pub fn bytes(&self) -> usize {
        self.bits.len() * 8
    }
}

/// Finds the white background of an opaque picture (`full`, `w` x `h`, straight alpha): `None`
/// when less than `BORDER_MIN_WHITE` of its border is white, i.e. it has no background of its
/// own (a photo that fills its frame), or nothing is white. White areas inside the object that
/// do not reach the edge are not part of the mask.
#[allow(dead_code)] // the pipeline needs the core as well; kept for the tests
pub fn paper_mask(full: &[u8], w: u32, h: u32) -> Option<PaperMask> {
    paper_mask_with_core(full, w, h).map(|(mask, _)| mask)
}

/// `paper_mask` and the white area it was grown from (the flood fill itself): thin letters can be
/// covered completely by the grown mask, so the parts of a picture (`picture_parts`) are found
/// from the core.
pub fn paper_mask_with_core(full: &[u8], w: u32, h: u32) -> Option<(PaperMask, PaperMask)> {
    let (w, h) = (w as usize, h as usize);
    if w < 2 || h < 2 || full.len() < w * h * 4 {
        return None;
    }
    let white = |x: usize, y: usize| {
        let p = &full[(y * w + x) * 4..][..4];
        p[3] < VISIBLE_ALPHA || p[..3].iter().all(|&c| c >= BACKGROUND_WHITE)
    };
    let border: Vec<(usize, usize)> = (0..w)
        .flat_map(|x| [(x, 0), (x, h - 1)])
        .chain((1..h - 1).flat_map(|y| [(0, y), (w - 1, y)]))
        .collect();
    let white_border = border.iter().filter(|&&(x, y)| white(x, y)).count();
    if (white_border as f32) < BORDER_MIN_WHITE * border.len() as f32 {
        return None;
    }
    let mut mask = PaperMask::new(w, h);
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for &(x, y) in &border {
        if white(x, y) && !mask.get(x as i64, y as i64) {
            mask.set(x, y);
            stack.push((x, y));
        }
    }
    while let Some((x, y)) = stack.pop() {
        let around = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in around {
            if nx < w && ny < h && !mask.get(nx as i64, ny as i64) && white(nx, ny) {
                mask.set(nx, ny);
                stack.push((nx, ny));
            }
        }
    }
    let core = mask.clone();
    // Grow it, so the anti-aliased rim of the object is reached as well.
    for _ in 0..GROW {
        let mut grown = mask.clone();
        for y in 0..h {
            for x in 0..w {
                if mask.get(x as i64, y as i64) {
                    continue;
                }
                let (xi, yi) = (x as i64, y as i64);
                if mask.get(xi - 1, yi)
                    || mask.get(xi + 1, yi)
                    || mask.get(xi, yi - 1)
                    || mask.get(xi, yi + 1)
                {
                    grown.set(x, y);
                }
            }
        }
        mask = grown;
    }
    Some((mask, core))
}

/// How much of a pixel is paper judging by its own colour (0 = ink, 255 = white): the lightest
/// channel from 200 (nothing) to 250 (all of it). Combined with the mask of the picture it gives
/// a soft edge without a white fringe.
#[inline]
pub fn whiteness(r: u8, g: u8, b: u8) -> u8 {
    let m = i32::from(r.min(g).min(b));
    ((m - 200) * 255 / 50).clamp(0, 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic noise source.
    struct Noise(u32);
    impl Noise {
        fn next(&mut self) -> u8 {
            self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
            (self.0 >> 24) as u8
        }
    }

    fn classify_full(rgba: &[u8], w: u32, h: u32) -> Kind {
        let (small, _, _) = reduce(rgba, w, h, SMALL_SIDE);
        classify(rgba, &small)
    }

    /// 200 x 200 picture filled by `f(x, y) -> [r, g, b, a]`.
    fn picture(mut f: impl FnMut(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut v = Vec::with_capacity(200 * 200 * 4);
        for y in 0..200 {
            for x in 0..200 {
                v.extend_from_slice(&f(x, y));
            }
        }
        v
    }

    /// A smooth photo-like picture: gradients and a little noise, no white.
    fn photo() -> Vec<u8> {
        let mut n = Noise(7);
        picture(|x, y| {
            let j = n.next() % 12;
            [
                (40 + x + u32::from(j)).min(255) as u8,
                (30 + y + u32::from(j)).min(255) as u8,
                (90 + (x + y) / 2).min(255) as u8,
                255,
            ]
        })
    }

    #[test]
    fn a_photo_is_kept() {
        assert_eq!(classify_full(&photo(), 200, 200), Kind::Keep);
    }

    #[test]
    fn a_photo_on_white_is_kept() {
        // A disc of photo-like colours on a white background: 60 % of it is white.
        let mut n = Noise(3);
        let p = picture(|x, y| {
            let (dx, dy) = (x as f32 - 100.0, y as f32 - 100.0);
            if dx * dx + dy * dy < 62.0 * 62.0 {
                let j = n.next() % 20;
                [
                    (60 + x + u32::from(j)).min(255) as u8,
                    (50 + y).min(255) as u8,
                    (80 + u32::from(j) * 3).min(255) as u8,
                    255,
                ]
            } else {
                [255, 255, 255, 255]
            }
        });
        assert_eq!(classify_full(&p, 200, 200), Kind::Keep);
    }

    #[test]
    fn a_pale_spiral_with_two_greys_is_flat() {
        // Light grey rings on white, two shades, anti-aliased by a ramp.
        let p = picture(|x, y| {
            let (dx, dy) = (x as f32 - 100.0, y as f32 - 100.0);
            let r = (dx * dx + dy * dy).sqrt();
            let ring = (r / 6.0).fract();
            let v = if ring < 0.2 {
                215
            } else if ring < 0.3 {
                235
            } else {
                255
            };
            [v, v, v, 255]
        });
        assert_eq!(classify_full(&p, 200, 200), Kind::Flat);
    }

    #[test]
    fn a_text_screenshot_with_blue_text_is_flat() {
        // White window, blue and black text rows with anti-aliased edges.
        let p = picture(|x, y| {
            if y % 14 < 5 && x > 10 && x < 190 {
                let edge = if y % 14 == 0 || y % 14 == 4 { 120 } else { 0 };
                if (y / 14) % 2 == 0 {
                    [edge, edge, 200, 255]
                } else {
                    [edge, edge, edge, 255]
                }
            } else {
                [255, 255, 255, 255]
            }
        });
        assert_eq!(classify_full(&p, 200, 200), Kind::Flat);
    }

    #[test]
    fn a_dark_soft_shadow_is_kept_and_black_line_art_is_not() {
        // A shadow: black, alpha is a soft blob, nothing is solid.
        let shadow = picture(|x, y| {
            let (dx, dy) = (x as f32 - 100.0, y as f32 - 100.0);
            let a = (150.0 - (dx * dx + dy * dy).sqrt() * 1.5).clamp(0.0, 140.0);
            [0, 0, 0, a as u8]
        });
        assert_eq!(classify_full(&shadow, 200, 200), Kind::Keep);
        // Black strokes on a transparent background: inverted like the text.
        let strokes = picture(|_x, y| {
            if y % 20 < 4 {
                [0, 0, 0, 255]
            } else {
                [0, 0, 0, 0]
            }
        });
        assert_eq!(classify_full(&strokes, 200, 200), Kind::Flat);
    }

    #[test]
    fn an_empty_or_white_picture_is_nothing_to_keep() {
        assert_eq!(classify_full(&vec![255; 40 * 40 * 4], 40, 40), Kind::Flat);
        assert_eq!(classify_full(&vec![0; 40 * 40 * 4], 40, 40), Kind::Flat);
    }

    #[test]
    fn reducing_keeps_the_average_and_the_alpha() {
        // 4 x 2: left half opaque red, right half transparent; reduced to 2 x 1.
        let mut px = Vec::new();
        for _y in 0..2 {
            for x in 0..4 {
                px.extend_from_slice(if x < 2 {
                    &[255, 0, 0, 255]
                } else {
                    &[9, 9, 9, 0]
                });
            }
        }
        let (small, w, h) = reduce(&px, 4, 2, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(small, [255, 0, 0, 255, 0, 0, 0, 0]);
    }

    /// 100 x 80 picture: a white background around a red object with a white hole inside.
    fn object_on_white() -> Vec<u8> {
        let (w, h) = (100usize, 80usize);
        let mut px = vec![255u8; w * h * 4];
        for y in 20..60 {
            for x in 30..70 {
                let hole = (45..55).contains(&x) && (35..45).contains(&y);
                let c: [u8; 4] = if hole { [255; 4] } else { [200, 30, 30, 255] };
                px[(y * w + x) * 4..][..4].copy_from_slice(&c);
            }
        }
        px
    }

    #[test]
    fn the_background_connected_to_the_edge_is_paper_but_a_hole_is_not() {
        let p = object_on_white();
        let mask = paper_mask(&p, 100, 80).expect("white border");
        assert!(mask.get(2, 2) && mask.get(97, 77), "corners");
        assert!(mask.get(29, 40), "grown into the rim by a pixel");
        assert!(!mask.get(50, 40), "the hole inside the object stays");
        assert!(!mask.get(50, 25), "the object");
        assert!(mask.bytes() <= 100 * 80 / 8 + 8);
    }

    #[test]
    fn a_picture_that_fills_its_frame_has_no_paper() {
        assert!(paper_mask(&photo(), 200, 200).is_none());
        // A white border that is only a small part of the edge is not a background.
        let mut p = object_on_white();
        for y in 0..80 {
            for x in 0..100 {
                if !(20..60).contains(&y) || !(30..70).contains(&x) {
                    p[(y * 100 + x) * 4..][..4].copy_from_slice(&[10, 10, 10, 255]);
                }
            }
        }
        assert!(paper_mask(&p, 100, 80).is_none());
    }

    #[test]
    fn whiteness_is_a_soft_ramp() {
        assert_eq!(whiteness(255, 255, 255), 255);
        assert_eq!(whiteness(250, 255, 252), 255);
        assert_eq!(whiteness(190, 255, 255), 0);
        let mid = whiteness(225, 250, 250);
        assert!(mid > 100 && mid < 160, "{mid}");
    }

    #[test]
    fn opacity_ignores_the_antialiased_edge() {
        let mut p = vec![255u8; 100 * 100 * 4];
        assert!(is_opaque(&p));
        for px in p.chunks_exact_mut(4).take(100) {
            px[3] = 100;
        }
        assert!(is_opaque(&p), "one row of a hundred");
        for px in p.chunks_exact_mut(4).take(3000) {
            px[3] = 0;
        }
        assert!(!is_opaque(&p));
    }
}
