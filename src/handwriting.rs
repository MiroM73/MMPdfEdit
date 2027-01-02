//! Handwritten signatures (#259), the part without the UI: the ink of a signature is a mask (how
//! much ink each pixel has), made from drawn strokes (`strokes`) or from a picture of paper
//! (`paper`), kept as a file (`store`) and coloured when it is placed on a page.
//!
//! Signatures are personal data: nothing here logs a name or a path, and nothing of them goes into
//! the settings.

pub mod paper;
pub mod store;
pub mod strokes;

use crate::pdf::picture::{EncodedImage, PictureError, shrunk};

/// The longer side of a kept signature, in pixels.
pub const MAX_SIDE: u32 = 1200;

/// The most room a placed signature takes on a page, in points.
const PAGE_WIDTH: f32 = 150.0;
const PAGE_HEIGHT: f32 = 60.0;

/// Less ink than this is none (out of 255).
const FAINT: u8 = 8;

/// The colour of the ink, black or blue.
pub fn colour(blue: bool) -> [u8; 3] {
    if blue { [20, 45, 160] } else { [0, 0, 0] }
}

/// A signature: only its ink. Its border is always empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ink {
    pub width: u32,
    pub height: u32,
    /// `width * height` values, 0 (paper) to 255.
    pub alpha: Vec<u8>,
}

impl Ink {
    /// The ink of a mask, cut to what is on it with a small empty margin and no larger than
    /// [`MAX_SIDE`]; `None` when there is no ink.
    pub fn cropped(width: u32, height: u32, alpha: &[u8]) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || alpha.len() != w * h {
            return None;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (i, _) in alpha.iter().enumerate().filter(|(_, a)| **a >= FAINT) {
            let (x, y) = (i % w, i / w);
            (x0, y0) = (x0.min(x), y0.min(y));
            (x1, y1) = (x1.max(x + 1), y1.max(y + 1));
        }
        if x1 == 0 {
            return None;
        }
        let margin = ((x1 - x0).max(y1 - y0) / 50).max(4);
        let (wide, high) = (x1 - x0 + 2 * margin, y1 - y0 + 2 * margin);
        let mut out = vec![0; wide * high];
        for y in y0..y1 {
            let from = &alpha[y * w + x0..y * w + x1];
            let at = (y - y0 + margin) * wide + margin;
            for (to, &a) in out[at..at + from.len()].iter_mut().zip(from) {
                *to = if a >= FAINT { a } else { 0 };
            }
        }
        let (width, height, alpha) = shrunk(wide as u32, high as u32, 1, out, MAX_SIDE);
        Some(Self {
            width,
            height,
            alpha,
        })
    }

    /// RGBA pixels of one colour with the ink as transparency.
    pub fn rgba(&self, [r, g, b]: [u8; 3]) -> Vec<u8> {
        self.alpha.iter().flat_map(|&a| [r, g, b, a]).collect()
    }

    /// The picture that is put on a page.
    pub fn image(&self, colour: [u8; 3]) -> Result<EncodedImage, PictureError> {
        EncodedImage::from_pixels(self.width, self.height, 4, self.rgba(colour), 0)
    }
}

/// The size on a page of a signature of these pixels, in points: as wide as fits 150 x 60.
pub fn page_size((width, height): (u32, u32)) -> (f32, f32) {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (PAGE_WIDTH / w).min(PAGE_HEIGHT / h);
    (w * scale, h * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corners(ink: &Ink) -> [u8; 4] {
        let (w, h) = (ink.width as usize, ink.height as usize);
        [
            ink.alpha[0],
            ink.alpha[w - 1],
            ink.alpha[(h - 1) * w],
            ink.alpha[h * w - 1],
        ]
    }

    #[test]
    fn a_mask_is_cut_to_its_ink_with_an_empty_margin() {
        // Ink in the very corner of the mask: the result still has a border around it.
        let mut alpha = vec![0; 100 * 50];
        alpha[0] = 255;
        alpha[100 * 10 + 20] = 200;
        alpha[100 * 40 + 90] = 3;
        let ink = Ink::cropped(100, 50, &alpha).unwrap();
        assert_eq!((ink.width, ink.height), (21 + 8, 11 + 8));
        assert_eq!(ink.alpha[4 * 29 + 4], 255);
        assert_eq!(corners(&ink), [0; 4]);
        assert!(Ink::cropped(100, 50, &vec![7; 100 * 50]).is_none());
        assert!(Ink::cropped(0, 0, &[]).is_none());
    }

    #[test]
    fn a_large_mask_is_made_smaller() {
        let ink = Ink::cropped(3000, 100, &vec![255; 300_000]).unwrap();
        assert_eq!(ink.width, MAX_SIDE);
        assert!(ink.height < 90, "{}", ink.height);
        assert_eq!(corners(&ink), [0; 4]);
    }

    #[test]
    fn the_colour_goes_into_every_pixel_and_the_ink_into_the_alpha() {
        let ink = Ink {
            width: 2,
            height: 1,
            alpha: vec![0, 255],
        };
        assert_eq!(ink.rgba(colour(false)), [0, 0, 0, 0, 0, 0, 0, 255]);
        let blue = ink.rgba(colour(true));
        assert_eq!(blue[..4], [20, 45, 160, 0]);
        assert_eq!(blue[4..], [20, 45, 160, 255]);
        assert!(ink.image(colour(true)).unwrap().bytes() > 0);
    }

    #[test]
    fn on_a_page_it_is_150_points_wide_or_60_high() {
        for (pixels, points) in [
            ((1200, 300), (150.0, 37.5)),
            ((100, 100), (60.0, 60.0)),
            ((300, 60), (150.0, 30.0)),
        ] {
            let (w, h) = page_size(pixels);
            assert!(
                (w - points.0).abs() < 0.01 && (h - points.1).abs() < 0.01,
                "{w} {h}"
            );
        }
    }
}
