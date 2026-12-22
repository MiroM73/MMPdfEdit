//! Test helpers of the visual comparison (#201): pages of text-like blocks drawn in memory, and the
//! "second scan" of a page with its own shift, turn, scale, brightness, blur, noise and specks.
//! Pseudo-random but fixed (the seeds), so a failing test repeats.

use crate::compare_visual_align::{Affine, Grey, darkness, warp};

/// A small fixed pseudo-random generator (xorshift).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        // splitmix64: near seeds give unrelated generators.
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Self((z ^ (z >> 31)) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// 0..n
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() >> 11) as usize % n.max(1)
    }

    /// 0..1
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// About normal, mean 0, deviation 1.
    pub fn normal(&mut self) -> f32 {
        (0..4).map(|_| self.unit()).sum::<f32>() * 1.7320508 - 3.4641016
    }
}

fn fill(g: &mut Grey, x0: usize, y0: usize, x1: usize, y1: usize, v: u8) {
    for y in y0.min(g.h)..y1.min(g.h) {
        for x in x0.min(g.w)..x1.min(g.w) {
            g.px[y * g.w + x] = v;
        }
    }
}

const INK: u8 = 30;
const LINE: usize = 19;

/// A change made to a page.
#[derive(Clone, Copy, Debug)]
pub enum Edit {
    /// Other words in paragraph `k` (the same lines).
    Paragraph(usize),
    /// A stamp of this size at this place.
    Stamp(usize, usize, usize, usize),
}

/// A page and where its paragraphs are (pixels).
pub struct Page {
    pub img: Grey,
    pub paragraphs: Vec<[usize; 4]>,
}

/// One word of glyph-like strokes, `chars` letters, at (`x`, `y`) with the height `h`.
fn word(g: &mut Grey, rng: &mut Rng, x: usize, y: usize, chars: usize, h: usize) -> usize {
    let mut x = x;
    for _ in 0..chars {
        let width = 4 + rng.below(3);
        let top = if rng.below(4) == 0 { 3 } else { 0 };
        let bars = 1 + rng.below(2);
        for k in 0..bars {
            let bx = x + k * 3 + rng.below(2);
            fill(g, bx, y - top, bx + 1 + rng.below(2), y + h, INK);
        }
        if rng.below(3) == 0 {
            fill(g, x, y + h / 2, x + width, y + h / 2 + 1, INK);
        }
        x += width + 1;
    }
    x
}

/// A page of `w` x `h` pixels (100 dpi): a heading, paragraphs of lines, a table rule and a seal
/// box; `seed` decides the layout and the words, `edits` change it afterwards.
pub fn page(seed: u64, w: usize, h: usize, edits: &[Edit]) -> Page {
    let mut g = Grey::new(w, h, 255);
    let mut layout = Rng::new(seed);
    let (left, right) = (60 + layout.below(20), w - 60 - layout.below(20));
    let mut y = 70;
    // The heading.
    let mut rng = Rng::new(seed ^ 0xAA);
    let mut x = left;
    for _ in 0..3 {
        let chars = 4 + rng.below(5);
        x = word(&mut g, &mut rng, x, y, chars, 14) + 12;
    }
    fill(&mut g, left, y + 20, right, y + 22, INK);
    y += 50;
    let mut paragraphs = Vec::new();
    let mut k = 0;
    while y + 6 * LINE < h - 60 {
        let lines = 3 + layout.below(6);
        let indent = if layout.below(3) == 0 { 0 } else { 20 };
        let last = 0.15 + 0.7 * layout.unit();
        let gap = LINE * (1 + layout.below(2));
        let top = y;
        let changed = edits
            .iter()
            .any(|e| matches!(e, Edit::Paragraph(i) if *i == k));
        let mut words = Rng::new(
            seed.wrapping_mul(31)
                .wrapping_add(k as u64 * 7 + if changed { 9001 } else { 0 }),
        );
        for line in 0..lines {
            let mut x = left + if line == 0 { indent } else { 0 };
            let ragged = layout.below(30);
            let end = if line + 1 == lines {
                left + ((right - left) as f32 * last) as usize
            } else {
                right - ragged
            };
            while x + 40 < end {
                let chars = 2 + words.below(8);
                x = word(&mut g, &mut words, x, y, chars, 9) + 6;
            }
            y += LINE;
        }
        paragraphs.push([left, top - 4, right, y - 6]);
        y += gap;
        k += 1;
    }
    // A table rule and a box near the bottom.
    fill(&mut g, left, h - 90, right, h - 89, INK);
    fill(&mut g, left, h - 90, left + 1, h - 60, INK);
    fill(&mut g, right - 1, h - 90, right, h - 60, INK);
    for edit in edits {
        match *edit {
            Edit::Stamp(x0, y0, x1, y1) => {
                // A frame and a bar; the text under it stays (a stamp is ink on top).
                fill(&mut g, x0, y0, x1, y0 + 4, INK);
                fill(&mut g, x0, y1 - 4, x1, y1, INK);
                fill(&mut g, x0, y0, x0 + 4, y1, INK);
                fill(&mut g, x1 - 4, y0, x1, y1, INK);
                fill(&mut g, x0 + 10, y0 + 10, x1 - 10, y0 + 14, INK);
            }
            Edit::Paragraph(_) => {}
        }
    }
    Page { img: g, paragraphs }
}

/// A page with a grey photo (a flat area without edges inside) of the given brightness.
pub fn with_photo(mut page: Page, rect: [usize; 4], grey: u8) -> Page {
    fill(&mut page.img, rect[0], rect[1], rect[2], rect[3], grey);
    page
}

/// How a scan differs from the page it scanned.
#[derive(Clone, Copy, Debug)]
pub struct Scan {
    /// Degrees, clockwise.
    pub turn: f64,
    /// Pixels.
    pub shift: (f64, f64),
    pub scale: f64,
    /// Standard deviation of the noise in grey levels.
    pub noise: f32,
    /// 0 = sharp, 1 = the page mixed with its 3 x 3 blur.
    pub blur: f32,
    pub gain: f32,
    pub offset: f32,
    pub specks: usize,
    /// The dark border of the lid of the scanner.
    pub border: bool,
    /// The page bows: rows move sideways by up to this many pixels (no affine map fits that).
    pub bend: f32,
}

impl Scan {
    pub const EXACT: Scan = Scan {
        turn: 0.0,
        shift: (0.0, 0.0),
        scale: 1.0,
        noise: 0.0,
        blur: 0.0,
        gain: 1.0,
        offset: 0.0,
        specks: 0,
        border: false,
        bend: 0.0,
    };

    /// A scan of its own: turn up to 2 degrees, a shift of up to 15 pixels, a scale of 0.99 to 1.01,
    /// another brightness, noise, blur and dust; `seed` decides them all.
    pub fn random(seed: u64) -> Scan {
        let mut r = Rng::new(seed ^ 0x5CA9_F00D);
        let mut span = |from: f32, to: f32| from + (to - from) * r.unit();
        Scan {
            turn: f64::from(span(-2.0, 2.0)),
            shift: (f64::from(span(-15.0, 15.0)), f64::from(span(-15.0, 15.0))),
            scale: f64::from(span(0.99, 1.01)),
            noise: span(2.0, 9.0),
            blur: span(0.2, 0.7),
            gain: span(0.75, 1.05),
            offset: span(-15.0, 10.0),
            specks: span(5.0, 45.0) as usize,
            border: false,
            bend: 0.0,
        }
    }

    /// A typical second scan: its own turn, shift, scale, brightness and dirt.
    pub fn typical(turn: f64) -> Scan {
        Scan {
            turn,
            shift: (9.0, -6.5),
            scale: 1.006,
            noise: 6.0,
            blur: 0.5,
            gain: 0.92,
            offset: -8.0,
            specks: 30,
            border: false,
            bend: 0.0,
        }
    }
}

impl Scan {
    /// Where a pixel of the page lands on the scan.
    pub fn truth(&self, w: usize, h: usize) -> Affine {
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let forward = Affine::turn(-self.turn, cx, cy);
        let scaled = Affine {
            a: self.scale,
            e: self.scale,
            c: cx * (1.0 - self.scale),
            f: cy * (1.0 - self.scale),
            ..Affine::IDENTITY
        };
        let moved = Affine::translation(self.shift.0, self.shift.1);
        moved.after(&scaled.after(&forward))
    }
}

/// The picture a scanner would deliver of `page`.
pub fn scan(page: &Grey, spec: &Scan, seed: u64) -> Grey {
    let (w, h) = (page.w, page.h);
    let mut rng = Rng::new(seed);
    // A page drawn with ink 1 and paper 0, turned about its centre.
    let dark = Grey {
        w,
        h,
        px: page.px.iter().map(|&v| 255 - v).collect(),
    };
    let to_src = invert(&spec.truth(w, h));
    let mut d = warp(&dark, &to_src, w, h);
    if spec.bend != 0.0 {
        let src = d.clone();
        for y in 0..h {
            let shift = spec.bend * (std::f32::consts::PI * y as f32 / h as f32).sin();
            for x in 0..w {
                let at = x as f32 - shift;
                let (x0, f) = (at.floor(), at - at.floor());
                let p = src.get(x0 as i64, y as i64) as f32;
                let q = src.get(x0 as i64 + 1, y as i64) as f32;
                d.px[y * w + x] = (p * (1.0 - f) + q * f) as u8;
            }
        }
    }
    if spec.blur > 0.0 {
        let b = blur3(&d);
        for (p, q) in d.px.iter_mut().zip(&b.px) {
            *p = (*p as f32 * (1.0 - spec.blur) + *q as f32 * spec.blur) as u8;
        }
    }
    if spec.border {
        for y in 0..h {
            for x in 0..w {
                if x < 9 || y < 7 || x >= w - 11 || y >= h - 8 {
                    d.px[y * w + x] = 255;
                }
            }
        }
    }
    let mut out = Grey::new(w, h, 255);
    for (o, &v) in out.px.iter_mut().zip(&d.px) {
        let grey = 238.0 - v as f32 / 255.0 * 215.0;
        let value = grey * spec.gain + spec.offset + rng.normal() * spec.noise;
        *o = value.clamp(0.0, 255.0) as u8;
    }
    for _ in 0..spec.specks {
        let (x, y, r) = (rng.below(w - 4), rng.below(h - 4), 1 + rng.below(2));
        fill(&mut out, x, y, x + r, y + r, 40);
    }
    out
}

fn invert(m: &Affine) -> Affine {
    let det = m.a * m.e - m.b * m.d;
    let (a, b, d, e) = (m.e / det, -m.b / det, -m.d / det, m.a / det);
    Affine {
        a,
        b,
        c: -(a * m.c + b * m.f),
        d,
        e,
        f: -(d * m.c + e * m.f),
    }
}

fn blur3(g: &Grey) -> Grey {
    let mut out = g.clone();
    for y in 1..g.h as i64 - 1 {
        for x in 1..g.w as i64 - 1 {
            let mut sum = 0u32;
            for (dy, wy) in [(-1, 1), (0, 2), (1, 1)] {
                for (dx, wx) in [(-1, 1), (0, 2), (1, 1)] {
                    sum += g.get(x + dx, y + dy) as u32 * wx * wy;
                }
            }
            out.px[y as usize * g.w + x as usize] = (sum / 16) as u8;
        }
    }
    out
}

/// The darkness map of a picture, the way the comparison reads it.
pub fn dark(g: &Grey) -> Grey {
    darkness(g)
}

/// Writes a picture as a PNG into `target/visual/` for looking at it (tests only).
#[allow(dead_code)]
pub fn dump(g: &Grey, name: &str) {
    let _ = std::fs::create_dir_all("target/visual");
    let Ok(file) = std::fs::File::create(format!("target/visual/{name}.png")) else {
        return;
    };
    let mut encoder = png::Encoder::new(file, g.w as u32, g.h as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    if let Ok(mut writer) = encoder.write_header() {
        let _ = writer.write_image_data(&g.px);
    }
}

/// The picture with the boxes drawn over it (a frame of 2 pixels), as an RGB PNG.
#[allow(dead_code)]
pub fn dump_boxes(g: &Grey, boxes: &[[f32; 4]], name: &str) {
    let _ = std::fs::create_dir_all("target/visual");
    let Ok(file) = std::fs::File::create(format!("target/visual/{name}.png")) else {
        return;
    };
    let mut rgb: Vec<u8> = g.px.iter().flat_map(|&v| [v, v, v]).collect();
    for b in boxes {
        let (x0, y0, x1, y1) = (
            b[0] as usize,
            b[1] as usize,
            (b[2] as usize).min(g.w - 1),
            (b[3] as usize).min(g.h - 1),
        );
        for t in 0..2 {
            for x in x0..=x1 {
                for y in [y0 + t, y1.saturating_sub(t)] {
                    rgb[(y * g.w + x) * 3..(y * g.w + x) * 3 + 3].copy_from_slice(&[230, 30, 30]);
                }
            }
            for y in y0..=y1 {
                for x in [x0 + t, x1.saturating_sub(t)] {
                    rgb[(y * g.w + x) * 3..(y * g.w + x) * 3 + 3].copy_from_slice(&[230, 30, 30]);
                }
            }
        }
    }
    let mut encoder = png::Encoder::new(file, g.w as u32, g.h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    if let Ok(mut writer) = encoder.write_header() {
        let _ = writer.write_image_data(&rgb);
    }
}

/// The picture reduced to `w` x `h` by the mean of the pixels.
pub fn thumb(g: &Grey, w: usize, h: usize) -> Grey {
    let mut out = Grey::new(w, h, 255);
    for y in 0..h {
        for x in 0..w {
            let (x0, x1) = (x * g.w / w, ((x + 1) * g.w / w).max(x * g.w / w + 1));
            let (y0, y1) = (y * g.h / h, ((y + 1) * g.h / h).max(y * g.h / h + 1));
            let mut sum = 0u32;
            for yy in y0..y1 {
                sum += g
                    .row_part(yy, x0, x1)
                    .iter()
                    .map(|&v| v as u32)
                    .sum::<u32>();
            }
            out.px[y * w + x] = (sum / ((x1 - x0) * (y1 - y0)) as u32) as u8;
        }
    }
    out
}
