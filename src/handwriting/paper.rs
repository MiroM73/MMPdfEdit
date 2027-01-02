//! The ink of a signature on a photo or a scan: the paper is estimated around every place (light
//! falls unevenly on a photo), and a pixel is ink as far as it is darker than the paper there.

use super::Ink;
use crate::pdf::picture::{PictureError, decode};

/// A picture is made this small before the paper is taken away.
const WORK_SIDE: u32 = 2000;

/// A file larger than this is not read.
pub const MAX_PHOTO_FILE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoInk {
    /// Nothing darker than the paper.
    Nothing,
    /// Nearly the whole picture would be ink: not a signature on paper.
    Everything,
}

/// A picture ready to have its paper taken away.
pub struct Photo {
    width: u32,
    height: u32,
    /// Three bytes a pixel, on white where the picture is see-through.
    rgb: Vec<u8>,
    /// The transparency of a picture that already has its background removed.
    alpha: Option<Vec<u8>>,
}

impl Photo {
    /// A PNG or JPEG file, upright.
    pub fn load(bytes: Vec<u8>) -> Result<Self, PictureError> {
        let picture = decode(bytes, u64::MAX, WORK_SIDE)?;
        let channels = picture.channels;
        let pixels = picture.width as usize * picture.height as usize;
        let mut rgb = Vec::with_capacity(pixels * 3);
        let mut alpha = matches!(channels, 2 | 4).then(|| Vec::with_capacity(pixels));
        for p in picture.pixels.chunks_exact(channels) {
            let colour = if channels < 3 {
                [p[0]; 3]
            } else {
                [p[0], p[1], p[2]]
            };
            let a = alpha.as_mut().map_or(255, |all| {
                all.push(p[channels - 1]);
                u32::from(p[channels - 1])
            });
            rgb.extend(colour.map(|c| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8));
        }
        // A few see-through pixels (rounded corners of a screenshot) are not a removed background.
        let alpha = alpha.filter(|a| a.iter().filter(|&&a| a < 16).count() * 20 >= a.len());
        Ok(Self {
            width: picture.width,
            height: picture.height,
            rgb,
            alpha,
        })
    }

    /// Whether the picture brought its own transparency (the strength then has no effect).
    pub fn is_transparent(&self) -> bool {
        self.alpha.is_some()
    }

    /// The ink of the picture. `strength` (0 to 1): how faint a line still counts.
    pub fn ink(&self, strength: f32) -> Result<Ink, NoInk> {
        let (w, h) = (self.width as usize, self.height as usize);
        let (alpha, most) = match &self.alpha {
            Some(alpha) => (alpha.clone(), 9),
            None => {
                let mut alpha = self.darkness(strength);
                drop_specks(&mut alpha, w, h);
                (alpha, 5)
            }
        };
        if alpha.iter().filter(|&&a| a >= 128).count() * 10 > w * h * most {
            return Err(NoInk::Everything);
        }
        Ink::cropped(self.width, self.height, &alpha).ok_or(NoInk::Nothing)
    }

    /// How much ink each pixel has: how much darker it is than the paper around it, in the
    /// channel where that shows best (blue ink is weak in brightness and strong in red).
    fn darkness(&self, strength: f32) -> Vec<u8> {
        let (w, h) = (self.width as usize, self.height as usize);
        let paper: Vec<Paper> = (0..3).map(|c| Paper::of(&self.rgb, w, h, c)).collect();
        // A soft ramp from paper to ink.
        let low = 0.35 - 0.3 * strength.clamp(0.0, 1.0);
        let high = low + 0.25;
        let mut alpha = vec![0; w * h];
        for (i, (p, a)) in self
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .zip(&mut alpha)
            .enumerate()
        {
            let (x, y) = (i % w, i / w);
            let darker = (0..3)
                .map(|c| {
                    let around = paper[c].at(x, y);
                    (around - f32::from(p[c])) / around.max(1.0)
                })
                .fold(0.0f32, f32::max);
            let t = ((darker - low) / (high - low)).clamp(0.0, 1.0);
            *a = (t * t * (3.0 - 2.0 * t) * 255.0).round() as u8;
        }
        alpha
    }
}

/// The brightness of the paper in one channel: a value per cell of a grid (much wider than a
/// line), taken among the brighter pixels, smoothed and interpolated between the cells.
struct Paper {
    cell: usize,
    columns: usize,
    rows: usize,
    values: Vec<f32>,
}

impl Paper {
    fn of(rgb: &[u8], w: usize, h: usize, channel: usize) -> Self {
        let cell = (w.max(h) / 32).max(24);
        let (columns, rows) = (w.div_ceil(cell), h.div_ceil(cell));
        let mut raw = vec![0u8; columns * rows];
        for (i, value) in raw.iter_mut().enumerate() {
            let (left, top) = (i % columns * cell, i / columns * cell);
            let mut histogram = [0u32; 256];
            let mut count = 0;
            for y in top..(top + cell).min(h) {
                for x in left..(left + cell).min(w) {
                    histogram[usize::from(rgb[(y * w + x) * 3 + channel])] += 1;
                    count += 1;
                }
            }
            // The brightness that 15 % of the pixels reach.
            let mut above = 0;
            *value = (0..=255u8)
                .rev()
                .find(|&v| {
                    above += histogram[usize::from(v)];
                    above * 100 >= count * 15
                })
                .unwrap_or(0);
        }
        // The median of each cell and its neighbours: one cell full of ink does not count.
        let values = (0..columns * rows)
            .map(|i| {
                let (x, y) = (i % columns, i / columns);
                let mut near = [0u8; 9];
                for (k, v) in near.iter_mut().enumerate() {
                    let column = (x + k % 3).saturating_sub(1).min(columns - 1);
                    let row = (y + k / 3).saturating_sub(1).min(rows - 1);
                    *v = raw[row * columns + column];
                }
                near.sort_unstable();
                f32::from(near[4])
            })
            .collect();
        Self {
            cell,
            columns,
            rows,
            values,
        }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        let place = |v: usize, count: usize| {
            let t = (v as f32 / self.cell as f32 - 0.5).clamp(0.0, (count - 1) as f32);
            let first = t as usize;
            (first, (first + 1).min(count - 1), t - first as f32)
        };
        let (x0, x1, fx) = place(x, self.columns);
        let (y0, y1, fy) = place(y, self.rows);
        let value = |x: usize, y: usize| self.values[y * self.columns + x];
        let top = value(x0, y0) * (1.0 - fx) + value(x1, y0) * fx;
        let bottom = value(x0, y1) * (1.0 - fx) + value(x1, y1) * fx;
        top * (1.0 - fy) + bottom * fy
    }
}

/// Keeps the ink that stands out: patches of dark pixels that are not too small, with their soft
/// edges. Dust, the grain of the paper and faint shading go.
fn drop_specks(alpha: &mut [u8], w: usize, h: usize) {
    /// A pixel this dark belongs to a line.
    const DARK: u8 = 96;
    /// How far the soft edge of a line reaches from its dark pixels.
    const EDGE: usize = 2;
    let smallest = (w.max(h) / 500).pow(2).max(6);
    let mut seen = vec![false; alpha.len()];
    let mut keep = vec![false; alpha.len()];
    let (mut patch, mut next) = (Vec::new(), Vec::new());
    for start in 0..alpha.len() {
        if seen[start] || alpha[start] < DARK {
            continue;
        }
        seen[start] = true;
        next.push(start);
        patch.clear();
        while let Some(i) = next.pop() {
            patch.push(i);
            for n in around(i, w, h, 1) {
                if !seen[n] && alpha[n] >= DARK {
                    seen[n] = true;
                    next.push(n);
                }
            }
        }
        if patch.len() >= smallest {
            for n in patch.iter().flat_map(|&i| around(i, w, h, EDGE)) {
                keep[n] = true;
            }
        }
    }
    for (a, keep) in alpha.iter_mut().zip(keep) {
        if !keep {
            *a = 0;
        }
    }
}

/// The pixels at most `far` from pixel `i`, itself included.
fn around(i: usize, w: usize, h: usize, far: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % w, i / w);
    (y.saturating_sub(far)..(y + far + 1).min(h)).flat_map(move |row| {
        (x.saturating_sub(far)..(x + far + 1).min(w)).map(move |column| row * w + column)
    })
}

#[cfg(test)]
#[path = "paper_tests.rs"]
mod tests;
