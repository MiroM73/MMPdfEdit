//! Compare Documents, visual mode (#201), part 4: other letters in the same place. In lines of text
//! the ink of one word nearly always has ink of the other within the distance `compare_visual_diff`
//! looks at, so a paragraph with other words would hardly be seen. Here the shapes are compared: a
//! small tile of one page is looked for in the other near its place (the registration is a pixel or
//! two off), and the best correlation is high for the same letters and low for others. Pure.

use crate::compare_visual_align::Grey;
use crate::compare_visual_diff::drop_small;

/// A tile: about two letters wide and one line high (pixels at 100 dpi), and the step between tiles.
const TILE: (usize, usize) = (18, 14);
const STEP: usize = 6;
/// Where the same letters are looked for: up to this many pixels from their place.
const SEARCH: i64 = 3;
const SHIFTS: [(i64, i64); 49] = shifts();
/// Shapes with this correlation are the same. Two scans of 12 pt text gave 0.9 and more in every
/// tile, other words 0.2 to 0.9 with most below 0.8.
const ALIKE: f32 = 0.8;
/// Fewer tiles than this next to each other are noise (a changed letter touches about nine).
const LEAST_TILES: usize = 4;
/// A tile takes part when the darkness in it adds up to this part of a full tile, on both pages.
const LEAST: f32 = 0.06;

/// All shifts of the search, the nearest first.
const fn shifts() -> [(i64, i64); 49] {
    let mut out = [(0, 0); 49];
    let (mut n, mut ring) = (0, 0);
    while ring <= SEARCH {
        let mut dy = -ring;
        while dy <= ring {
            let mut dx = -ring;
            while dx <= ring {
                if dx == -ring || dx == ring || dy == -ring || dy == ring {
                    out[n] = (dx, dy);
                    n += 1;
                }
                dx += 1;
            }
            dy += 1;
        }
        ring += 1;
    }
    out
}

/// The mean of 3 x 3 pixels: noise and a different sharpness count less.
fn smooth(g: &Grey) -> Grey {
    let mut out = g.clone();
    for y in 1..g.h.saturating_sub(1) {
        let rows = [g.row(y - 1), g.row(y), g.row(y + 1)];
        for x in 1..g.w - 1 {
            let sum: u32 = rows
                .iter()
                .flat_map(|r| &r[x - 1..x + 2])
                .map(|&v| u32::from(v))
                .sum();
            out.px[y * g.w + x] = (sum / 9) as u8;
        }
    }
    out
}

/// The correlation (-1..1) of the tile of `a` at (`x`, `y`) with the one of `b` moved by (`dx`, `dy`).
fn correlation(a: &Grey, b: &Grey, (x, y): (usize, usize), (dx, dy): (i64, i64)) -> f32 {
    let (bx, by) = (x as i64 + dx, y as i64 + dy);
    if bx < 0 || by < 0 || bx as usize + TILE.0 > b.w || by as usize + TILE.1 > b.h {
        return -1.0;
    }
    let (bx, by) = (bx as usize, by as usize);
    let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0u32, 0u32, 0u32, 0u32, 0u32);
    for row in 0..TILE.1 {
        let ra = a.row_part(y + row, x, x + TILE.0);
        let rb = b.row_part(by + row, bx, bx + TILE.0);
        for (&p, &q) in ra.iter().zip(rb) {
            let (p, q) = (u32::from(p), u32::from(q));
            sa += p;
            sb += q;
            saa += p * p;
            sbb += q * q;
            sab += p * q;
        }
    }
    let n = (TILE.0 * TILE.1) as f32;
    let (ma, mb) = (sa as f32 / n, sb as f32 / n);
    let (va, vb) = (saa as f32 / n - ma * ma, sbb as f32 / n - mb * mb);
    if va < 1.0 || vb < 1.0 {
        return 0.0;
    }
    (sab as f32 / n - ma * mb) / (va * vb).sqrt()
}

/// The tiles (their top left corners) in which `a` and `b`, laid over it, have other shapes; `a`
/// and `b` are darkness maps of the same size.
pub(crate) fn other_shapes(a: &Grey, b: &Grey) -> Vec<(usize, usize)> {
    if a.w <= TILE.0 || a.h <= TILE.1 {
        return Vec::new();
    }
    let (a, b) = (smooth(a), smooth(b));
    let least = (LEAST * 255.0 * (TILE.0 * TILE.1) as f32) as u32;
    let ink = |g: &Grey, x: usize, y: usize| -> u32 {
        (y..y + TILE.1)
            .flat_map(|row| g.row_part(row, x, x + TILE.0))
            .map(|&v| u32::from(v))
            .sum()
    };
    let (columns, rows) = ((a.w - TILE.0) / STEP + 1, (a.h - TILE.1) / STEP + 1);
    let mut other = vec![0u8; columns * rows];
    for (i, flag) in other.iter_mut().enumerate() {
        let (x, y) = (i % columns * STEP, i / columns * STEP);
        if ink(&a, x, y) < least || ink(&b, x, y) < least {
            continue;
        }
        // Nearest first: the same letters are found at once.
        let alike = SHIFTS
            .iter()
            .any(|&shift| correlation(&a, &b, (x, y), shift) >= ALIKE);
        *flag = u8::from(!alike);
    }
    drop_small(&mut other, columns, rows, LEAST_TILES, true);
    (0..other.len())
        .filter(|&i| other[i] != 0)
        .map(|i| (i % columns * STEP, i / columns * STEP))
        .collect()
}

/// The tile at (`x`, `y`) as `x0, y0, x1, y1`.
pub(crate) fn whole((x, y): (usize, usize)) -> [usize; 4] {
    [x, y, x + TILE.0, y + TILE.1]
}

/// The middle of the tile at (`x`, `y`) as `x0, y0, x1, y1`: the middles of neighbouring tiles
/// touch, and one does not reach into the next line of text.
pub(crate) fn middle((x, y): (usize, usize)) -> [usize; 4] {
    let (x, y) = (x + (TILE.0 - STEP) / 2, y + (TILE.1 - STEP) / 2);
    [x, y, x + STEP, y + STEP]
}

#[cfg(test)]
#[path = "compare_visual_tiles_tests.rs"]
mod tests;
