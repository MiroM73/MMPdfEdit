//! The arithmetic of Crop Pages (#104): margins and the box they leave, the units they are typed
//! in, and finding the white margins of a rendered page. Pure.

use crate::pdf::Bitmap;
use crate::pdf::text::TextRect;

/// A unit a margin is typed in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    #[default]
    Millimetres,
    Percent,
    Points,
}

const POINTS_PER_MM: f32 = 72.0 / 25.4;

impl Unit {
    pub const ALL: [Self; 3] = [Self::Millimetres, Self::Percent, Self::Points];

    /// A value in this unit as points; `side` is the width (left, right) or height (top, bottom)
    /// of the page, which a percentage is taken of.
    pub fn points(self, value: f32, side: f32) -> f32 {
        match self {
            Self::Millimetres => value * POINTS_PER_MM,
            Self::Percent => value / 100.0 * side,
            Self::Points => value,
        }
    }

    pub fn value_of(self, points: f32, side: f32) -> f32 {
        match self {
            Self::Millimetres => points / POINTS_PER_MM,
            Self::Percent if side > 0.0 => points / side * 100.0,
            Self::Percent => 0.0,
            Self::Points => points,
        }
    }
}

/// What is cut off each side of a page as shown, in one [`Unit`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Margins {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Margins {
    /// The part of a `width` x `height` page that stays.
    pub fn keep(self, unit: Unit, width: f32, height: f32) -> TextRect {
        TextRect {
            x0: unit.points(self.left, width),
            y0: unit.points(self.top, height),
            x1: width - unit.points(self.right, width),
            y1: height - unit.points(self.bottom, height),
        }
    }

    /// The margins that leave `keep` of a page, rounded to a tenth of the unit.
    pub fn around(keep: TextRect, unit: Unit, width: f32, height: f32) -> Self {
        let value =
            |points: f32, side: f32| (unit.value_of(points.max(0.0), side) * 10.0).round() / 10.0;
        Self {
            left: value(keep.x0, width),
            top: value(keep.y0, height),
            right: value(width - keep.x1, width),
            bottom: value(height - keep.y1, height),
        }
    }

    pub fn is_zero(self) -> bool {
        self == Self::default()
    }
}

/// How much darker than the paper a pixel is to be ink.
const BELOW_PAPER: u8 = 30;
/// Paper is taken to be at least this light: a darker page is all content.
const DARKEST_PAPER: u8 = 200;
/// Marks of fewer connected pixels are dust of a scan.
const SMALLEST_MARK: usize = 6;
/// A line at the edge of a picture this dark on average is the edge of a scanner.
const DARK_EDGE: u64 = 90;

/// The box around everything on a picture of a page that is not paper, in pixels
/// `(x0, y0, x1, y1)`, the right and bottom edge outside. The paper may be grey (a scan): its
/// level is that of the lighter quarter of the picture. Marks of a few pixels and dark edges do
/// not count. `None` for an empty page.
pub fn content_box(picture: &Bitmap) -> Option<(u32, u32, u32, u32)> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    if width == 0 || height == 0 || picture.rgba.len() < width * height * 4 {
        return None;
    }
    // The darkest channel: coloured ink counts too.
    let dark: Vec<u8> = picture.rgba[..width * height * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0].min(p[1]).min(p[2]))
        .collect();
    let mut levels = [0usize; 256];
    for &v in &dark {
        levels[usize::from(v)] += 1;
    }
    let mut lighter = 0;
    let paper = (0..=255u8)
        .rev()
        .find(|&v| {
            lighter += levels[usize::from(v)];
            lighter * 4 >= dark.len()
        })
        .unwrap_or(255)
        .max(DARKEST_PAPER);
    let ink_below = paper - BELOW_PAPER;

    // The dark frame a scanner leaves around the paper is not looked at.
    let row_dark = |y: usize| {
        let sum: u64 = (0..width).map(|x| u64::from(dark[y * width + x])).sum();
        sum / width as u64 <= DARK_EDGE
    };
    let column_dark = |x: usize| {
        let sum: u64 = (0..height).map(|y| u64::from(dark[y * width + x])).sum();
        sum / height as u64 <= DARK_EDGE
    };
    let top = (0..height / 3).take_while(|&y| row_dark(y)).count();
    let bottom = height
        - (0..height / 3)
            .take_while(|&y| row_dark(height - 1 - y))
            .count();
    let left = (0..width / 3).take_while(|&x| column_dark(x)).count();
    let right = width
        - (0..width / 3)
            .take_while(|&x| column_dark(width - 1 - x))
            .count();

    let ink = |x: usize, y: usize| dark[y * width + x] < ink_below;
    let mut seen = vec![false; width * height];
    let mut stack = Vec::new();
    let mut found: Option<(usize, usize, usize, usize)> = None;
    for y in top..bottom {
        for x in left..right {
            if seen[y * width + x] || !ink(x, y) {
                continue;
            }
            // One mark: the inked pixels connected to this one.
            let (mut size, mut b) = (0, (x, y, x + 1, y + 1));
            seen[y * width + x] = true;
            stack.push((x, y));
            while let Some((x, y)) = stack.pop() {
                size += 1;
                b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
                for ny in y.saturating_sub(1).max(top)..(y + 2).min(bottom) {
                    for nx in x.saturating_sub(1).max(left)..(x + 2).min(right) {
                        if !seen[ny * width + nx] && ink(nx, ny) {
                            seen[ny * width + nx] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            if size >= SMALLEST_MARK {
                let all = found.get_or_insert(b);
                *all = (
                    all.0.min(b.0),
                    all.1.min(b.1),
                    all.2.max(b.2),
                    all.3.max(b.3),
                );
            }
        }
    }
    found.map(|b| (b.0 as u32, b.1 as u32, b.2 as u32, b.3 as u32))
}

/// The part of a `width` x `height` point page that keeps what its picture shows, with `padding`
/// points around it. `None` for a white page.
pub fn content_rect(picture: &Bitmap, width: f32, height: f32, padding: f32) -> Option<TextRect> {
    let (x0, y0, x1, y1) = content_box(picture)?;
    let (sx, sy) = (width / picture.width as f32, height / picture.height as f32);
    Some(TextRect {
        x0: (x0 as f32 * sx - padding).max(0.0),
        y0: (y0 as f32 * sy - padding).max(0.0),
        x1: (x1 as f32 * sx + padding).min(width),
        y1: (y1 as f32 * sy + padding).min(height),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white picture with these pixels black.
    fn picture(width: u32, height: u32, black: &[(u32, u32)]) -> Bitmap {
        let mut rgba = vec![255; (width * height * 4) as usize];
        for &(x, y) in black {
            let at = ((y * width + x) * 4) as usize;
            rgba[at..at + 3].fill(0);
        }
        Bitmap {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn margins_and_the_box_they_leave_agree_in_every_unit() {
        let margins = Margins {
            left: 10.0,
            top: 5.0,
            right: 2.0,
            bottom: 0.0,
        };
        for unit in Unit::ALL {
            let keep = margins.keep(unit, 600.0, 800.0);
            assert_eq!(Margins::around(keep, unit, 600.0, 800.0), margins);
        }
        let keep = margins.keep(Unit::Percent, 600.0, 800.0);
        assert_eq!(
            (keep.x0, keep.y0, keep.x1, keep.y1),
            (60.0, 40.0, 588.0, 800.0)
        );
        assert!((Unit::Millimetres.points(25.4, 0.0) - 72.0).abs() < 1e-4);
    }

    #[test]
    fn a_white_page_and_specks_have_no_content() {
        assert_eq!(content_box(&picture(20, 10, &[])), None);
        // A dot and a speck of 2 x 2.
        let specks = [(3, 3), (15, 7), (16, 7), (15, 8), (16, 8)];
        assert_eq!(content_box(&picture(20, 10, &specks)), None);
    }

    #[test]
    fn thin_lines_count_and_dust_beside_them_does_not() {
        // A horizontal and a vertical hairline, and a speck in the corner.
        let mut black: Vec<(u32, u32)> = (5..12).map(|x| (x, 4)).collect();
        black.extend((2..8).map(|y| (16, y)));
        black.push((0, 9));
        assert_eq!(content_box(&picture(20, 10, &black)), Some((5, 2, 17, 8)));
    }

    #[test]
    fn a_grey_scan_with_a_dark_edge_is_cut_to_its_text() {
        let mut scan = picture(60, 60, &[]);
        let mut set = |x: u32, y: u32, v: u8| {
            let at = ((y * 60 + x) * 4) as usize;
            scan.rgba[at..at + 3].fill(v);
        };
        for y in 0..60 {
            for x in 0..60 {
                // Grey paper with some grain, the dark edge of the scanner on the left.
                set(x, y, if x < 3 { 20 } else { 228 + ((x + y) % 7) as u8 });
            }
        }
        for y in 20..30 {
            for x in 15..40 {
                set(x, y, 40);
            }
        }
        set(50, 50, 60);
        set(51, 50, 60);
        assert_eq!(content_box(&scan), Some((15, 20, 40, 30)));
    }

    #[test]
    fn the_box_is_scaled_to_the_page_and_padded_inside_it() {
        // Two marks of six pixels, at (10, 20) and in the bottom right corner.
        let marks: Vec<(u32, u32)> = (0..6).flat_map(|i| [(10 + i, 20), (94 + i, 199)]).collect();
        let picture = picture(100, 200, &marks);
        let r = content_rect(&picture, 200.0, 400.0, 4.0).unwrap();
        assert_eq!((r.x0, r.y0, r.x1, r.y1), (16.0, 36.0, 200.0, 400.0));
    }
}
