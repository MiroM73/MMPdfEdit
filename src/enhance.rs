//! Enhancing scanned pages (#18): crop the dark edges of the scan, straighten a skewed page,
//! levels / brightness / contrast, despeckle and the black and white threshold. Pure functions on
//! RGB pictures ([`ScanImage`]); the window (`app/dialogs/enhance.rs`) renders a page, calls
//! [`enhance`] on a thread of its own and encodes the result with `scan::encode_page`. Plain Rust:
//! the issue named the `image` crate, but the program has no raster crate and these operations
//! are short.

use crate::scan::{ScanImage, luma, otsu_threshold, to_grey};

/// What to do with a page. Every step is optional; the order is the order of the fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Cut off the dark border a scanner lid leaves (the page becomes smaller).
    pub crop_edges: bool,
    /// Rotate the page so that the lines of text run horizontally.
    pub deskew: bool,
    /// Stretch the levels so that the paper becomes white and the ink black.
    pub auto_levels: bool,
    /// -100..=100.
    pub brightness: i32,
    /// -100..=100.
    pub contrast: i32,
    /// Remove specks (a median filter; with `black_white` the small black dots).
    pub despeckle: bool,
    /// Make the page black and white.
    pub black_white: bool,
    /// The level of black and white (1..=254); 0 = found automatically (Otsu).
    pub threshold: u8,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            crop_edges: true,
            deskew: true,
            auto_levels: true,
            brightness: 0,
            contrast: 0,
            despeckle: false,
            black_white: false,
            threshold: 0,
        }
    }
}

/// The largest angle (degrees) the deskew looks for.
pub const MAX_SKEW: f32 = 7.0;

/// Does everything `options` asks for.
pub fn enhance(image: ScanImage, options: &Options) -> ScanImage {
    let mut image = image;
    if options.crop_edges {
        image = crop_dark_edges(image);
    }
    if options.deskew {
        let angle = skew_angle(&image);
        if angle.abs() >= 0.1 {
            image = rotate(&image, angle);
        }
    }
    if let Some(lut) = levels_table(&image, options) {
        for v in &mut image.rgb {
            *v = lut[usize::from(*v)];
        }
    }
    if options.despeckle && !options.black_white {
        median3(&mut image);
    }
    if options.black_white {
        let grey = to_grey(&image);
        let level = if options.threshold == 0 {
            otsu_threshold(&grey)
        } else {
            options.threshold
        };
        let mut white: Vec<bool> = grey.iter().map(|&g| g > level).collect();
        if options.despeckle {
            let area = ((image.dpi_x.max(1.0) / 150.0).powi(2).round() as usize).max(1);
            remove_specks(
                &mut white,
                image.width as usize,
                image.height as usize,
                area,
            );
        }
        for (px, white) in image.rgb.as_chunks_mut::<3>().0.iter_mut().zip(white) {
            *px = [if white { 255 } else { 0 }; 3];
        }
    }
    image
}

/// The lookup table of levels / brightness / contrast (`None` when nothing changes).
fn levels_table(image: &ScanImage, options: &Options) -> Option<[u8; 256]> {
    if !options.auto_levels && options.brightness == 0 && options.contrast == 0 {
        return None;
    }
    let (mut black, mut white) = (0.0f32, 255.0f32);
    if options.auto_levels {
        let mut histogram = [0u64; 256];
        for px in image.rgb.as_chunks::<3>().0 {
            histogram[usize::from(luma(px))] += 1;
        }
        let total: u64 = histogram.iter().sum();
        let at = |fraction: f64| -> f32 {
            let goal = (total as f64 * fraction) as u64;
            let mut sum = 0;
            for (value, &n) in histogram.iter().enumerate() {
                sum += n;
                if sum > goal {
                    return value as f32;
                }
            }
            255.0
        };
        let (lo, hi) = (at(0.005), at(0.98));
        // A page without contrast (empty, a photo) is left alone.
        if hi - lo >= 40.0 {
            (black, white) = (lo, hi);
        }
    }
    let gain = (1.0 + options.contrast as f32 / 100.0).max(0.05);
    let shift = options.brightness as f32 * 2.55;
    let mut lut = [0u8; 256];
    for (v, out) in lut.iter_mut().enumerate() {
        let stretched = (v as f32 - black) / (white - black).max(1.0) * 255.0;
        let value = (stretched - 128.0) * gain + 128.0 + shift;
        *out = value.round().clamp(0.0, 255.0) as u8;
    }
    Some(lut)
}

/// A picture without its dark border: rows and columns from the outside whose average brightness
/// is low are dropped. A side that is dark for a third of the page is no border (a dark picture):
/// it is left. The page gets smaller.
pub fn crop_dark_edges(image: ScanImage) -> ScanImage {
    let (w, h) = (image.width as usize, image.height as usize);
    if w < 8 || h < 8 {
        return image;
    }
    let grey = to_grey(&image);
    let mut rows = vec![0u64; h];
    let mut cols = vec![0u64; w];
    for y in 0..h {
        for x in 0..w {
            let g = u64::from(grey[y * w + x]);
            rows[y] += g;
            cols[x] += g;
        }
    }
    const DARK: u64 = 90;
    let dark_row = |i: usize| rows[i] / w as u64 <= DARK;
    let dark_col = |i: usize| cols[i] / h as u64 <= DARK;
    let count = |len: usize, dark: &dyn Fn(usize) -> bool, rev: bool| {
        let limit = len / 3;
        let n = (0..limit)
            .take_while(|&i| dark(if rev { len - 1 - i } else { i }))
            .count();
        if n >= limit { 0 } else { n }
    };
    let (top, bottom) = (count(h, &dark_row, false), count(h, &dark_row, true));
    let (left, right) = (count(w, &dark_col, false), count(w, &dark_col, true));
    if top + bottom + left + right == 0 {
        return image;
    }
    // A little more, to lose the grey rim between the dark border and the paper.
    let rim = (image.dpi_x / 100.0).round().max(1.0) as usize;
    let grow = |n: usize| if n > 0 { n + rim } else { 0 };
    let (top, bottom, left, right) = (grow(top), grow(bottom), grow(left), grow(right));
    let (nw, nh) = (
        w.saturating_sub(left + right),
        h.saturating_sub(top + bottom),
    );
    if nw < 8 || nh < 8 {
        return image;
    }
    let mut rgb = Vec::with_capacity(nw * nh * 3);
    for y in top..top + nh {
        let from = (y * w + left) * 3;
        rgb.extend_from_slice(&image.rgb[from..from + nw * 3]);
    }
    ScanImage {
        width: nw as u32,
        height: nh as u32,
        rgb,
        ..image
    }
}

/// How much the page has to be turned (degrees, in the sense of [`rotate`]) to run its lines
/// horizontally: the angle, within ±[`MAX_SKEW`], at which the dark pixels are packed in the
/// fewest rows (the sum of the squares of the row counts is the largest). 0 for a page with too
/// little ink or too much.
pub fn skew_angle(image: &ScanImage) -> f32 {
    let (w, h) = (image.width as usize, image.height as usize);
    // At most about 1000 pixels on a side: the angle does not need more.
    let step = (w.max(h) / 1000).max(1);
    let grey = to_grey(image);
    let level = otsu_threshold(&grey).saturating_sub(10);
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let mut points = Vec::new();
    let mut sampled = 0usize;
    for y in (0..h).step_by(step) {
        for x in (0..w).step_by(step) {
            sampled += 1;
            if grey[y * w + x] < level {
                points.push((x as f32 - cx, y as f32 - cy));
            }
        }
    }
    // Black pixels all over the page (a dark picture) tell nothing.
    if points.len() < 200 || points.len() * 2 > sampled {
        return 0.0;
    }
    let rows = (h.div_ceil(step) + w.div_ceil(step)) as i64 + 2;
    let score = |degrees: f32| -> f64 {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let mut histogram = vec![0u32; rows as usize * 2 + 1];
        for &(x, y) in &points {
            let row = ((sin * x + cos * y) / step as f32).round() as i64 + rows;
            if let Some(count) = histogram.get_mut(row as usize) {
                *count += 1;
            }
        }
        histogram.iter().map(|&n| f64::from(n) * f64::from(n)).sum()
    };
    let best = |from: f32, to: f32, by: f32| -> f32 {
        let mut best = (f64::MIN, 0.0);
        let mut a = from;
        while a <= to + 1e-4 {
            let s = score(a);
            if s > best.0 {
                best = (s, a);
            }
            a += by;
        }
        best.1
    };
    let coarse = best(-MAX_SKEW, MAX_SKEW, 0.5);
    let fine = best(coarse - 0.5, coarse + 0.5, 0.05);
    // Not better than the page as it is: leave it.
    if score(fine) <= score(0.0) * 1.002 {
        return 0.0;
    }
    fine
}

/// The picture turned by `degrees` (positive = clockwise on the screen) about its centre, on a
/// canvas of the same size, the corners filled with white; bilinear.
pub fn rotate(image: &ScanImage, degrees: f32) -> ScanImage {
    let (w, h) = (image.width as usize, image.height as usize);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let mut rgb = vec![255u8; image.rgb.len()];
    for y in 0..h {
        for x in 0..w {
            // Where the pixel comes from: turned back.
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let sx = cos * dx + sin * dy + cx - 0.5;
            let sy = -sin * dx + cos * dy + cy - 0.5;
            if sx < 0.0 || sy < 0.0 || sx > (w - 1) as f32 || sy > (h - 1) as f32 {
                continue;
            }
            let (x0, y0) = (sx as usize, sy as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
            let to = (y * w + x) * 3;
            for c in 0..3 {
                let at = |xx: usize, yy: usize| f32::from(image.rgb[(yy * w + xx) * 3 + c]);
                let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
                let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
                rgb[to + c] = (top * (1.0 - fy) + bottom * fy).round() as u8;
            }
        }
    }
    ScanImage {
        rgb,
        ..image.clone()
    }
}

/// A 3 x 3 median of every channel (single dots vanish, text strokes stay).
fn median3(image: &mut ScanImage) {
    let (w, h) = (image.width as usize, image.height as usize);
    if w < 3 || h < 3 {
        return;
    }
    let source = image.rgb.clone();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            for c in 0..3 {
                let mut v = [0u8; 9];
                let mut n = 0;
                for yy in y - 1..=y + 1 {
                    for xx in x - 1..=x + 1 {
                        v[n] = source[(yy * w + xx) * 3 + c];
                        n += 1;
                    }
                }
                v.sort_unstable();
                image.rgb[(y * w + x) * 3 + c] = v[4];
            }
        }
    }
}

/// Turns the black groups (8-connected) of at most `max_area` pixels white; `white[i]` is true
/// for a white pixel.
fn remove_specks(white: &mut [bool], w: usize, h: usize, max_area: usize) {
    let mut seen = vec![false; white.len()];
    let mut stack = Vec::new();
    let mut group = Vec::new();
    for start in 0..white.len() {
        if white[start] || seen[start] {
            continue;
        }
        group.clear();
        stack.push(start);
        seen[start] = true;
        while let Some(i) = stack.pop() {
            group.push(i);
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            for dy in -1..=1isize {
                for dx in -1..=1isize {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if !white[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        if group.len() <= max_area {
            for &i in &group {
                white[i] = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> ScanImage {
        let mut rgb = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgb.extend([f(x, y); 3]);
            }
        }
        ScanImage {
            width: w,
            height: h,
            dpi_x: 150.0,
            dpi_y: 150.0,
            rgb,
        }
    }

    /// White paper with black "lines of text": bars of 4 px every 20 px.
    fn lines(w: u32, h: u32) -> ScanImage {
        picture(w, h, |x, y| {
            if (40..w - 40).contains(&x) && (40..h - 40).contains(&y) && y % 20 < 4 {
                0
            } else {
                255
            }
        })
    }

    fn plain() -> Options {
        Options {
            crop_edges: false,
            deskew: false,
            auto_levels: false,
            ..Options::default()
        }
    }

    #[test]
    fn a_skewed_page_is_found_and_straightened() {
        let straight = lines(600, 800);
        assert!(skew_angle(&straight).abs() < 0.1);
        for turn in [-4.0f32, -1.5, 2.0, 5.0] {
            let skewed = rotate(&straight, turn);
            let found = skew_angle(&skewed);
            assert!(
                (found + turn).abs() < 0.3,
                "turned by {turn}, found {found}"
            );
            let fixed = rotate(&skewed, found);
            assert!(skew_angle(&fixed).abs() < 0.3);
        }
    }

    #[test]
    fn a_page_without_ink_is_not_turned() {
        assert_eq!(skew_angle(&picture(300, 300, |_, _| 255)), 0.0);
        assert_eq!(skew_angle(&picture(300, 300, |_, _| 0)), 0.0);
    }

    #[test]
    fn the_dark_edge_is_cropped() {
        // 10 dark columns left, 6 dark rows at the bottom.
        let image = picture(100, 80, |x, y| if x < 10 || y >= 74 { 20 } else { 230 });
        let cut = crop_dark_edges(image);
        assert!((85..=90).contains(&cut.width), "{}", cut.width);
        assert!((70..=74).contains(&cut.height), "{}", cut.height);
        assert!(cut.rgb.iter().all(|&v| v == 230));
        // Nothing dark: the same picture. A picture that is dark all over is no border.
        let white = picture(50, 50, |_, _| 240);
        assert_eq!(crop_dark_edges(white.clone()), white);
        let dark = picture(60, 60, |_, _| 10);
        assert_eq!(crop_dark_edges(dark.clone()), dark);
    }

    #[test]
    fn grey_paper_becomes_white_and_ink_black() {
        let image = picture(100, 100, |x, _| if x < 4 { 40 } else { 200 });
        let out = enhance(
            image,
            &Options {
                auto_levels: true,
                ..plain()
            },
        );
        assert_eq!(out.rgb[50 * 300], 0);
        assert_eq!(out.rgb[50 * 300 + 50 * 3], 255);
    }

    #[test]
    fn brightness_and_contrast_move_the_levels() {
        let image = picture(10, 10, |_, _| 100);
        let brighter = enhance(
            image.clone(),
            &Options {
                brightness: 20,
                ..plain()
            },
        );
        assert_eq!(brighter.rgb[0], 151);
        let harder = enhance(
            image.clone(),
            &Options {
                contrast: 100,
                ..plain()
            },
        );
        assert_eq!(harder.rgb[0], 72);
        assert_eq!(enhance(image.clone(), &plain()), image);
    }

    #[test]
    fn black_and_white_with_a_level_and_without_specks() {
        // Paper 220, ink 60 (a 6 x 6 block), a 1-pixel speck.
        let image = picture(60, 60, |x, y| {
            if ((10..16).contains(&x) && (10..16).contains(&y)) || (x, y) == (40, 40) {
                60
            } else {
                220
            }
        });
        let options = Options {
            black_white: true,
            despeckle: true,
            ..plain()
        };
        let out = enhance(image.clone(), &options);
        assert!(out.rgb.iter().all(|&v| v == 0 || v == 255));
        let at = |x: usize, y: usize| out.rgb[(y * 60 + x) * 3];
        assert_eq!(at(12, 12), 0);
        assert_eq!(at(40, 40), 255, "the speck goes");
        let kept = enhance(
            image.clone(),
            &Options {
                despeckle: false,
                ..options
            },
        );
        assert_eq!(kept.rgb[(40 * 60 + 40) * 3], 0);
        // A level below the ink: all white.
        let level = Options {
            threshold: 30,
            ..options
        };
        assert!(enhance(image, &level).rgb.iter().all(|&v| v == 255));
    }

    #[test]
    fn the_median_removes_a_single_dot() {
        let mut image = picture(9, 9, |x, y| if (x, y) == (4, 4) { 0 } else { 255 });
        median3(&mut image);
        assert!(image.rgb.iter().all(|&v| v == 255));
    }
}
