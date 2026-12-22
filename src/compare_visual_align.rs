//! Compare Documents, visual mode (#201), part 2: the registration of one page picture onto
//! another. Two scans of one sheet differ in shift, turn, a little scale, brightness and noise; the
//! comparison of the ink (`compare_visual_diff.rs`) needs the newer picture laid over the older one
//! first. Steps: levels (paper = 0, ink = 255), the turn from the lines of text, the shift from a
//! correlation on a pyramid, a refinement from the shifts of blocks of ink (an affine transform
//! fitted by least squares, the changed places dropped as outliers). Pure, on grey pictures.

use crate::enhance::skew_angle;
use crate::scan::ScanImage;

/// The least number of grey levels between paper and ink after the levels were stretched: a page
/// of paper and noise must not be amplified into ink.
const MIN_RANGE: i32 = 100;
/// The pictures are searched for the shift in this part of the page (each way).
const SHIFT_RANGE: f32 = 0.05;
/// The pyramid stops when its longer side is below this many pixels.
const TOP_SIDE: usize = 128;
/// The side of a block (at half the resolution) and the search around its expected place.
const BLOCK: usize = 32;
const SEARCH_FIRST: i64 = 3;
const SEARCH_NEXT: i64 = 2;
/// At most this many blocks are matched; more are thinned out evenly.
const MAX_BLOCKS: usize = 160;
/// A block takes part when this part of it is ink (not blank, not solid).
const BLOCK_INK: (f32, f32) = (0.04, 0.8);
/// A block is matched when its best difference is below this part of its own ink.
const BLOCK_FIT: f32 = 0.6;
/// Rounds of matching and fitting; the places that stay further than this many times the median
/// distance from the fit are changes, not shifts.
const ROUNDS: usize = 3;
const OUTLIER: f64 = 2.5;
/// Blocks needed for a fit.
const MIN_BLOCKS: usize = 6;
/// The turn (degrees) and the scale a registration may have; more is not a scan of the same page.
pub const MAX_TURN: f64 = 5.0;
pub const MAX_SCALE: f64 = 0.03;

/// A picture of 8 bits. A page as rendered is grey with paper white; [`darkness`] turns it into a
/// map with paper 0 and ink 255, which all the other functions work on (outside the picture is paper).
#[derive(Clone, Debug, PartialEq)]
pub struct Grey {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Grey {
    #[cfg(test)]
    pub fn new(w: usize, h: usize, fill: u8) -> Self {
        Self {
            w,
            h,
            px: vec![fill; w * h],
        }
    }

    /// A rendered page (RGBA, rows from the top) as grey; transparent parts are paper.
    pub fn from_rgba(w: usize, h: usize, rgba: &[u8]) -> Self {
        let px = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .take(w * h)
            .map(|p| {
                let luma =
                    (u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000;
                (255 - (255 - luma) * u32::from(p[3]) / 255) as u8
            })
            .collect();
        Self { w, h, px }
    }

    /// The pixel, 0 outside the picture.
    pub fn get(&self, x: i64, y: i64) -> u8 {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
            0
        } else {
            self.px[y as usize * self.w + x as usize]
        }
    }

    pub fn row(&self, y: usize) -> &[u8] {
        &self.px[y * self.w..(y + 1) * self.w]
    }

    /// The pixels `x0..x1` of a row.
    pub fn row_part(&self, y: usize, x0: usize, x1: usize) -> &[u8] {
        &self.px[y * self.w + x0..y * self.w + x1]
    }
}

/// An affine map of the plane: `x' = a x + b y + c`, `y' = d x + e y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Affine {
    pub const IDENTITY: Affine = Affine {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 0.0,
        e: 1.0,
        f: 0.0,
    };

    pub fn translation(x: f64, y: f64) -> Self {
        Self {
            c: x,
            f: y,
            ..Self::IDENTITY
        }
    }

    /// Where a point of the destination picture is in the source when the source is turned by
    /// `degrees` (clockwise on the screen) about (`cx`, `cy`): the map of `enhance::rotate`.
    pub fn turn(degrees: f64, cx: f64, cy: f64) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self {
            a: cos,
            b: sin,
            c: cx - cos * cx - sin * cy,
            d: -sin,
            e: cos,
            f: cy + sin * cx - cos * cy,
        }
    }

    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.b * y + self.c,
            self.d * x + self.e * y + self.f,
        )
    }

    /// The map that does `other` first and `self` after it.
    pub fn after(&self, o: &Affine) -> Affine {
        Affine {
            a: self.a * o.a + self.b * o.d,
            b: self.a * o.b + self.b * o.e,
            c: self.a * o.c + self.b * o.f + self.c,
            d: self.d * o.a + self.e * o.d,
            e: self.d * o.b + self.e * o.e,
            f: self.d * o.c + self.e * o.f + self.f,
        }
    }

    /// The same map for pictures of half the size (`scale` 0.5) or twice the size (2.0).
    fn scaled(&self, scale: f64) -> Affine {
        Affine {
            c: self.c * scale,
            f: self.f * scale,
            ..*self
        }
    }

    /// The turn in degrees and the scale of the map.
    pub fn turn_and_scale(&self) -> (f64, f64) {
        let turn = self.d.atan2(self.a).to_degrees();
        let scale = (self.a * self.e - self.b * self.d).abs().sqrt();
        (turn, scale)
    }

    /// Small enough to be a scan of the same page (and not a mismatch).
    pub fn plausible(&self) -> bool {
        let (turn, scale) = self.turn_and_scale();
        turn.abs() <= MAX_TURN && (scale - 1.0).abs() <= MAX_SCALE
    }
}

/// Paper 0, ink 255 from a grey picture of any brightness: the paper is the strongest bright peak
/// of the histogram, the ink the darkest percent (but at least [`MIN_RANGE`] below the paper).
pub fn darkness(grey: &Grey) -> Grey {
    // The levels are read from the middle of the page: the dark border of a scan would be taken
    // for the ink and make the text look light.
    let (mx, my) = (grey.w * 6 / 100, grey.h * 6 / 100);
    let mut hist = [0u32; 256];
    let mut counted = 0usize;
    for y in my..grey.h.saturating_sub(my) {
        for &v in grey.row_part(y, mx, grey.w.saturating_sub(mx).max(mx)) {
            hist[v as usize] += 1;
            counted += 1;
        }
    }
    if counted < 64 {
        hist = [0; 256];
        counted = grey.px.len();
        for &v in &grey.px {
            hist[v as usize] += 1;
        }
    }
    let smooth = |i: usize| -> u32 { hist[i.saturating_sub(2)..(i + 3).min(256)].iter().sum() };
    let paper = (64..256)
        .max_by_key(|&i| (smooth(i), i))
        .map_or(255, |i| i as i32);
    // The darkest percent.
    let need = (counted / 100) as u32;
    let (mut seen, mut dark) = (0u32, 0i32);
    for (level, &n) in hist.iter().enumerate() {
        seen += n;
        if seen > need {
            dark = level as i32;
            break;
        }
    }
    let ink = dark.min(paper - MIN_RANGE).max(0);
    let range = (paper - ink).max(1);
    let lut: Vec<u8> = (0..256)
        .map(|g| ((paper - g) * 255 / range).clamp(0, 255) as u8)
        .collect();
    Grey {
        w: grey.w,
        h: grey.h,
        px: grey.px.iter().map(|&v| lut[v as usize]).collect(),
    }
}

/// The picture at half the size (the mean of 2 x 2 pixels).
pub fn half(g: &Grey) -> Grey {
    let (w, h) = (g.w.div_ceil(2), g.h.div_ceil(2));
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        let (r0, r1) = (g.row(y * 2), g.row((y * 2 + 1).min(g.h - 1)));
        for x in 0..w {
            let x1 = (x * 2 + 1).min(g.w - 1);
            let sum = r0[x * 2] as u32 + r0[x1] as u32 + r1[x * 2] as u32 + r1[x1] as u32;
            px.push(((sum + 2) / 4) as u8);
        }
    }
    Grey { w, h, px }
}

/// The picture laid over a canvas of `w` x `h`: pixel (x, y) of the result is the (bilinear) value
/// of `src` at `to_src(x, y)`; outside of `src` it is paper.
pub fn warp(src: &Grey, to_src: &Affine, w: usize, h: usize) -> Grey {
    let mut px = Vec::with_capacity(w * h);
    let (sw, sh) = (src.w as f64, src.h as f64);
    for y in 0..h {
        let yf = y as f64;
        let (bx, by) = (to_src.b * yf + to_src.c, to_src.e * yf + to_src.f);
        for x in 0..w {
            let xf = x as f64;
            let (sx, sy) = (to_src.a * xf + bx, to_src.d * xf + by);
            if sx < -1.0 || sy < -1.0 || sx >= sw || sy >= sh {
                px.push(0);
                continue;
            }
            let (x0, y0) = (sx.floor(), sy.floor());
            let (fx, fy) = ((sx - x0) as f32, (sy - y0) as f32);
            let (x0, y0) = (x0 as i64, y0 as i64);
            let v = |dx: i64, dy: i64| src.get(x0 + dx, y0 + dy) as f32;
            let top = v(0, 0) * (1.0 - fx) + v(1, 0) * fx;
            let bottom = v(0, 1) * (1.0 - fx) + v(1, 1) * fx;
            px.push((top * (1.0 - fy) + bottom * fy + 0.5) as u8);
        }
    }
    Grey { w, h, px }
}

/// How well `b` shifted by (`dx`, `dy`) lies over `a`: the normalised correlation of the overlap.
fn correlation(a: &Grey, b: &Grey, dx: i64, dy: i64) -> f32 {
    let x0 = 0.max(-dx);
    let x1 = (a.w as i64).min(b.w as i64 - dx);
    if x1 <= x0 {
        return 0.0;
    }
    let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
    for y in 0.max(-dy)..(a.h as i64).min(b.h as i64 - dy) {
        let ra = &a.row(y as usize)[x0 as usize..x1 as usize];
        let from = (x0 + dx) as usize;
        let rb = &b.row((y + dy) as usize)[from..from + ra.len()];
        let (mut sab, mut saa, mut sbb) = (0u32, 0u32, 0u32);
        for (&p, &q) in ra.iter().zip(rb) {
            let (p, q) = (p as u32, q as u32);
            sab += p * q;
            saa += p * p;
            sbb += q * q;
        }
        ab += sab as f64;
        aa += saa as f64;
        bb += sbb as f64;
    }
    if aa <= 0.0 || bb <= 0.0 {
        0.0
    } else {
        (ab / (aa * bb).sqrt()) as f32
    }
}

/// The best shift in a window around `centre`.
fn best_shift(a: &Grey, b: &Grey, centre: (i64, i64), range: i64) -> (i64, i64, f32) {
    let mut best = (centre.0, centre.1, -1.0f32);
    for dy in -range..=range {
        for dx in -range..=range {
            let s = correlation(a, b, centre.0 + dx, centre.1 + dy);
            if s > best.2 {
                best = (centre.0 + dx, centre.1 + dy, s);
            }
        }
    }
    best
}

/// The shift (pixels of the full picture) that lays `b` over `a`, found on a pyramid from a coarse
/// level down to half the size, with its correlation (0..1).
pub fn coarse_shift(a: &Grey, b: &Grey) -> (i64, i64, f32) {
    let (mut pa, mut pb) = (vec![a.clone()], vec![b.clone()]);
    while pa.last().is_some_and(|g| g.w.max(g.h) > TOP_SIDE) && pa.len() < 5 {
        let (ha, hb) = (half(&pa[pa.len() - 1]), half(&pb[pb.len() - 1]));
        pa.push(ha);
        pb.push(hb);
    }
    let top = pa.len() - 1;
    let side = pa[top].w.max(pa[top].h) as f32;
    let range = (SHIFT_RANGE * side).ceil() as i64 + 1;
    let mut best = best_shift(&pa[top], &pb[top], (0, 0), range);
    // Down to half the size (level 1), then the last factor of two is the refinement's job.
    for level in (1..top).rev() {
        best = best_shift(&pa[level], &pb[level], (best.0 * 2, best.1 * 2), 2);
    }
    let factor = if top == 0 { 1 } else { 2 };
    (best.0 * factor, best.1 * factor, best.2)
}

/// A page picture as the straightening of a scan sees it.
fn skew_of(dark: &Grey) -> f32 {
    let rgb = dark.px.iter().flat_map(|&d| [255 - d; 3]).collect();
    skew_angle(&ScanImage {
        width: dark.w as u32,
        height: dark.h as u32,
        dpi_x: 100.0,
        dpi_y: 100.0,
        rgb,
    })
}

/// The smallest turn (degrees) worth taking out of a page before its fingerprint is made.
const LEAST_TURN: f32 = 0.2;

/// The page with its lines of text level, at half the size (grey, paper white): two scans of a
/// sheet are never put on the glass at the same angle, and a turned page has another fingerprint.
pub fn levelled_half(grey: &Grey) -> Grey {
    let dark = darkness(grey);
    let angle = skew_of(&dark);
    if angle.abs() < LEAST_TURN {
        return half(grey);
    }
    let (cx, cy) = (dark.w as f64 / 2.0, dark.h as f64 / 2.0);
    let mut level = warp(
        &dark,
        &Affine::turn(f64::from(angle), cx, cy),
        dark.w,
        dark.h,
    );
    level.px.iter_mut().for_each(|v| *v = 255 - *v);
    half(&level)
}

/// The least-squares affine map taking the points `(x, y)` to `(u, v)`.
/// A point and where it goes: `(x, y, u, v)`.
type Pair = (f64, f64, f64, f64);

fn fit(points: &[Pair]) -> Option<Affine> {
    let n = points.len() as f64;
    if points.len() < 3 {
        return None;
    }
    let mean = |f: &dyn Fn(&Pair) -> f64| points.iter().map(f).sum::<f64>() / n;
    let (mx, my) = (mean(&|p| p.0), mean(&|p| p.1));
    let (mu, mv) = (mean(&|p| p.2), mean(&|p| p.3));
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    let (mut sxu, mut syu, mut sxv, mut syv) = (0.0, 0.0, 0.0, 0.0);
    for &(x, y, u, v) in points {
        let (x, y, u, v) = (x - mx, y - my, u - mu, v - mv);
        sxx += x * x;
        sxy += x * y;
        syy += y * y;
        sxu += x * u;
        syu += y * u;
        sxv += x * v;
        syv += y * v;
    }
    let det = sxx * syy - sxy * sxy;
    // Blocks on one line cannot tell the turn.
    if det.abs() < 1e-6 * (sxx * syy).max(1.0) {
        return None;
    }
    let solve = |sx: f64, sy: f64| ((sx * syy - sy * sxy) / det, (sy * sxx - sx * sxy) / det);
    let (a, b) = solve(sxu, syu);
    let (d, e) = solve(sxv, syv);
    Some(Affine {
        a,
        b,
        c: mu - a * mx - b * my,
        d,
        e,
        f: mv - d * mx - e * my,
    })
}

/// The blocks (their top left corners at half the resolution) that hold enough ink to be found.
fn blocks_of(a2: &Grey) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for by in 0..a2.h / BLOCK {
        for bx in 0..a2.w / BLOCK {
            let mut ink = 0;
            for y in 0..BLOCK {
                let row = &a2.row(by * BLOCK + y)[bx * BLOCK..(bx + 1) * BLOCK];
                ink += row.iter().filter(|&&v| v >= 100).count();
            }
            let part = ink as f32 / (BLOCK * BLOCK) as f32;
            if part >= BLOCK_INK.0 && part <= BLOCK_INK.1 {
                out.push((bx * BLOCK, by * BLOCK));
            }
        }
    }
    if out.len() > MAX_BLOCKS {
        let step = out.len() as f32 / MAX_BLOCKS as f32;
        out = (0..MAX_BLOCKS)
            .map(|i| out[(i as f32 * step) as usize])
            .collect();
    }
    out
}

/// Where the block of `a2` at (`x0`, `y0`) lies in `b2` near the integer shift (`tx`, `ty`): the
/// offset from it (sub-pixel), or `None` when nothing fits well.
fn match_block(
    a2: &Grey,
    b2: &Grey,
    (x0, y0): (usize, usize),
    (tx, ty): (i64, i64),
    range: i64,
) -> Option<(f64, f64)> {
    let side = (2 * range + 1) as usize;
    let mut cost = vec![u32::MAX; side * side];
    let own: u32 = (0..BLOCK)
        .map(|y| {
            a2.row(y0 + y)[x0..x0 + BLOCK]
                .iter()
                .map(|&v| v as u32)
                .sum::<u32>()
        })
        .sum();
    for dy in -range..=range {
        for dx in -range..=range {
            let (ox, oy) = (x0 as i64 + tx + dx, y0 as i64 + ty + dy);
            let inside = ox >= 0
                && oy >= 0
                && ox + BLOCK as i64 <= b2.w as i64
                && oy + BLOCK as i64 <= b2.h as i64;
            let mut sum = 0u32;
            for y in 0..BLOCK {
                let ra = &a2.row(y0 + y)[x0..x0 + BLOCK];
                if inside {
                    let from = (ox as usize, (oy as usize) + y);
                    let rb = &b2.row(from.1)[from.0..from.0 + BLOCK];
                    sum += ra
                        .iter()
                        .zip(rb)
                        .map(|(&p, &q)| (p as i32 - q as i32).unsigned_abs())
                        .sum::<u32>();
                } else {
                    sum += ra
                        .iter()
                        .enumerate()
                        .map(|(i, &p)| {
                            (p as i32 - b2.get(ox + i as i64, oy + y as i64) as i32).unsigned_abs()
                        })
                        .sum::<u32>();
                }
            }
            cost[((dy + range) as usize) * side + (dx + range) as usize] = sum;
        }
    }
    let (at, &best) = cost.iter().enumerate().min_by_key(|(_, c)| **c)?;
    if best as f32 > BLOCK_FIT * own as f32 {
        return None;
    }
    let (ix, iy) = ((at % side) as i64, (at / side) as i64);
    let c = |x: i64, y: i64| cost[y as usize * side + x as usize] as f64;
    let sub = |lo: f64, mid: f64, hi: f64| {
        let denom = lo - 2.0 * mid + hi;
        if denom > 1e-9 {
            ((lo - hi) / (2.0 * denom)).clamp(-0.5, 0.5)
        } else {
            0.0
        }
    };
    let fx = if ix > 0 && ix < side as i64 - 1 {
        sub(c(ix - 1, iy), c(ix, iy), c(ix + 1, iy))
    } else {
        0.0
    };
    let fy = if iy > 0 && iy < side as i64 - 1 {
        sub(c(ix, iy - 1), c(ix, iy), c(ix, iy + 1))
    } else {
        0.0
    };
    Some(((ix - range) as f64 + fx, (iy - range) as f64 + fy))
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.total_cmp(b));
    values[values.len() / 2]
}

/// Refines `start` (a map from the pixels of `a` to those of `b`, both darkness maps of the full
/// size) from the shifts of blocks of ink: an affine fit with the outliers left out. `None` when
/// too few blocks could be found.
pub fn refine(a: &Grey, b: &Grey, start: &Affine) -> Option<Affine> {
    let (a2, b2) = (half(a), half(b));
    let blocks = blocks_of(&a2);
    let mut t = start.scaled(0.5);
    let mut found = false;
    for round in 0..ROUNDS {
        let range = if round == 0 {
            SEARCH_FIRST
        } else {
            SEARCH_NEXT
        };
        let mut points = Vec::new();
        for &(x0, y0) in &blocks {
            let (cx, cy) = ((x0 + BLOCK / 2) as f64, (y0 + BLOCK / 2) as f64);
            let (px, py) = t.apply(cx, cy);
            let shift = ((px - cx).round() as i64, (py - cy).round() as i64);
            if let Some((ox, oy)) = match_block(&a2, &b2, (x0, y0), shift, range) {
                points.push((cx, cy, cx + shift.0 as f64 + ox, cy + shift.1 as f64 + oy));
            }
        }
        let mut fitted = None;
        for _ in 0..3 {
            let Some(f) = fit(&points) else { break };
            let distances: Vec<f64> = points
                .iter()
                .map(|p| {
                    let (u, v) = f.apply(p.0, p.1);
                    (u - p.2).hypot(v - p.3)
                })
                .collect();
            let limit = (OUTLIER * median(&mut distances.clone())).max(0.75);
            let kept: Vec<_> = points
                .iter()
                .zip(&distances)
                .filter(|(_, d)| **d <= limit)
                .map(|(p, _)| *p)
                .collect();
            fitted = Some((f, kept.len()));
            if kept.len() == points.len() || kept.len() < MIN_BLOCKS {
                break;
            }
            points = kept;
        }
        match fitted {
            Some((f, n)) if n >= MIN_BLOCKS => {
                t = f;
                found = true;
            }
            _ => break,
        }
    }
    found.then(|| t.scaled(2.0))
}

/// The sum of differences between `a` and `b` laid over it by `to_b`, at half the size.
fn mismatch(a2: &Grey, b2: &Grey, to_b: &Affine) -> u64 {
    let w = warp(b2, &to_b.scaled(0.5), a2.w, a2.h);
    a2.px
        .iter()
        .zip(&w.px)
        .map(|(&p, &q)| (p as i32 - q as i32).unsigned_abs() as u64)
        .sum()
}

/// The map from the pixels of `a` to those of `b` (both darkness maps): the turn from the lines of
/// text, the shift, the refinement; the identity when the result is not plausible.
pub fn register(a: &Grey, b: &Grey) -> Affine {
    let angle = f64::from(skew_of(b) - skew_of(a));
    let (cx, cy) = (b.w as f64 / 2.0, b.h as f64 / 2.0);
    let mut candidates = vec![0.0];
    if angle.abs() >= 0.05 && angle.abs() <= MAX_TURN {
        candidates.push(angle);
    }
    let mut best: Option<(f32, f64, Grey, (i64, i64))> = None;
    for &degrees in &candidates {
        let to_b = Affine::turn(degrees, cx, cy);
        let turned = if degrees == 0.0 {
            b.clone()
        } else {
            warp(b, &to_b, b.w, b.h)
        };
        let (dx, dy, score) = coarse_shift(a, &turned);
        if best.as_ref().is_none_or(|(s, ..)| score > *s + 0.005) {
            best = Some((score, degrees, turned, (dx, dy)));
        }
    }
    let Some((_, degrees, turned, (dx, dy))) = best else {
        return Affine::IDENTITY;
    };
    let turn = Affine::turn(degrees, cx, cy);
    let coarse = Affine::translation(dx as f64, dy as f64);
    let refined = refine(a, &turned, &coarse);
    let (a2, b2) = (half(a), half(b));
    let total = |t: &Affine| turn.after(t);
    let mut pick = total(&coarse);
    if let Some(r) = refined {
        let candidate = total(&r);
        if candidate.plausible() && mismatch(&a2, &b2, &candidate) <= mismatch(&a2, &b2, &pick) {
            pick = candidate;
        }
    }
    if pick.plausible() {
        pick
    } else {
        Affine::IDENTITY
    }
}

#[cfg(test)]
#[path = "compare_visual_align_tests.rs"]
mod tests;
