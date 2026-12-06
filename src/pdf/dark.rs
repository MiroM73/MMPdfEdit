//! Dark pages (night reading): a post-process of a rendered tile. The lightness of every pixel is
//! inverted while hue and saturation are kept (white paper turns dark, black text turns light, a
//! red stays red). Optionally the pictures of the page keep their own colours.
//!
//! Done on the worker thread right after PDFium rendered the tile (see `pdfium.rs`), so the UI
//! thread never touches the pixels.

/// How a page is rendered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Dark {
    /// As the document looks on paper.
    #[default]
    Off,
    /// Lightness inverted everywhere.
    Invert,
    /// Lightness inverted, pictures keep their colours.
    KeepImages,
}

impl Dark {
    pub fn is_on(self) -> bool {
        self != Self::Off
    }

    /// Builds the mode from the two remembered choices: dark pages on, pictures kept.
    pub fn new(on: bool, keep_images: bool) -> Self {
        match (on, keep_images) {
            (false, _) => Self::Off,
            (true, false) => Self::Invert,
            (true, true) => Self::KeepImages,
        }
    }

    /// The mode after View -> Dark Pages; switching on returns to the remembered picture choice.
    pub fn toggled(self, keep_images: bool) -> Self {
        Self::new(!self.is_on(), keep_images)
    }

    /// The mode after View -> Keep Pictures (nothing changes while dark pages are off).
    pub fn toggled_images(self) -> Self {
        match self {
            Self::Off => Self::Off,
            Self::Invert => Self::KeepImages,
            Self::KeepImages => Self::Invert,
        }
    }

    /// The value kept in the session file.
    pub fn to_config(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Invert => "invert",
            Self::KeepImages => "keep_images",
        }
    }

    /// Unknown text gives `Off`.
    pub fn from_config(s: &str) -> Self {
        match s {
            "invert" => Self::Invert,
            "keep_images" => Self::KeepImages,
            _ => Self::Off,
        }
    }
}

/// A rectangle of pixels in a bitmap (right / bottom edges exclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

/// Inverts the lightness of one pixel and keeps hue and saturation. In HSL, `L -> 1 - L` leaves
/// the chroma alone and moves the channels by the same amount, which comes down to
/// `c' = 1 + c - max - min` for every channel.
#[inline]
pub fn invert_pixel(r: u8, g: u8, b: u8) -> [u8; 3] {
    let max = i16::from(r.max(g).max(b));
    let min = i16::from(r.min(g).min(b));
    let f = |c: u8| (255 + i16::from(c) - max - min) as u8;
    [f(r), f(g), f(b)]
}

/// Inverts the lightness of a whole RGBA (or BGRA – the channel order does not matter) bitmap of
/// `width` pixels per row in place; alpha stays. The `keep` rectangles (pictures) are left as
/// they were.
pub fn invert_lightness(rgba: &mut [u8], width: u32, keep: &[PixelRect]) {
    let width = width as usize;
    if width == 0 {
        return;
    }
    // The pictures are put back from a copy of their pixels, so the inversion itself stays one
    // plain loop over the whole bitmap.
    let saved: Vec<(PixelRect, Vec<u8>)> = keep
        .iter()
        .filter_map(|r| {
            let (x1, rows) = (r.x1 as usize, rgba.len() / 4 / width);
            if r.x0 >= r.x1 || r.y0 >= r.y1 || x1 > width || r.y1 as usize > rows {
                return None;
            }
            let mut copy = Vec::with_capacity((x1 - r.x0 as usize) * (r.y1 - r.y0) as usize * 4);
            for y in r.y0 as usize..r.y1 as usize {
                copy.extend_from_slice(
                    &rgba[(y * width + r.x0 as usize) * 4..(y * width + x1) * 4],
                );
            }
            Some((*r, copy))
        })
        .collect();
    for px in rgba.as_chunks_mut::<4>().0 {
        let [r, g, b] = invert_pixel(px[0], px[1], px[2]);
        px[0] = r;
        px[1] = g;
        px[2] = b;
    }
    for (r, copy) in saved {
        let row = (r.x1 - r.x0) as usize * 4;
        for (i, y) in (r.y0 as usize..r.y1 as usize).enumerate() {
            let at = (y * width + r.x0 as usize) * 4;
            rgba[at..at + row].copy_from_slice(&copy[i * row..(i + 1) * row]);
        }
    }
}

/// Clips a rectangle of page pixels (may be partly or fully outside) to the tile at (`tx`, `ty`)
/// of `tw` x `th` pixels and moves it into tile coordinates; `None` when nothing is left.
pub fn clip_to_tile(
    rect: (f32, f32, f32, f32),
    tx: u32,
    ty: u32,
    tw: u32,
    th: u32,
) -> Option<PixelRect> {
    let (x0, y0, x1, y1) = rect;
    let clip = |v: f32, origin: u32, size: u32, up: bool| {
        let v = if up { v.ceil() } else { v.floor() } - origin as f32;
        v.clamp(0.0, size as f32) as u32
    };
    let r = PixelRect {
        x0: clip(x0, tx, tw, false),
        y0: clip(y0, ty, th, false),
        x1: clip(x1, tx, tw, true),
        y1: clip(y1, ty, th, true),
    };
    (r.x0 < r.x1 && r.y0 < r.y1).then_some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lightness_is_inverted_and_hue_kept() {
        assert_eq!(invert_pixel(255, 255, 255), [0, 0, 0]);
        assert_eq!(invert_pixel(0, 0, 0), [255, 255, 255]);
        assert_eq!(invert_pixel(128, 128, 128), [127, 127, 127]);
        // A pure colour keeps its hue and its brightness (L = 0.5 stays 0.5).
        assert_eq!(invert_pixel(255, 0, 0), [255, 0, 0]);
        // A light red becomes a dark red, the order of the channels stays.
        let [r, g, b] = invert_pixel(255, 200, 200);
        assert!(r > g && g == b && r < 100, "{r} {g} {b}");
        // Applying it twice gives the original back (up to nothing: it is an involution).
        for c in [(10, 120, 240), (200, 30, 90), (1, 2, 3)] {
            let once = invert_pixel(c.0, c.1, c.2);
            assert_eq!(invert_pixel(once[0], once[1], once[2]), [c.0, c.1, c.2]);
        }
    }

    #[test]
    fn alpha_stays_and_pictures_are_kept() {
        // 4 x 2 white bitmap with a half transparent pixel; a picture covers x 1..3, y 0..1.
        let mut px = vec![255u8; 4 * 2 * 4];
        px[3] = 100;
        let keep = [PixelRect {
            x0: 1,
            y0: 0,
            x1: 3,
            y1: 1,
        }];
        invert_lightness(&mut px, 4, &keep);
        assert_eq!(&px[0..4], [0, 0, 0, 100], "alpha untouched");
        assert_eq!(&px[4..12], [255; 8], "picture kept (x 1 and 2)");
        assert_eq!(&px[12..16], [0, 0, 0, 255], "x 3 inverted");
        assert_eq!(&px[16..20], [0, 0, 0, 255], "second row inverted");
        // A rectangle outside the bitmap is ignored, not a panic.
        invert_lightness(
            &mut px,
            4,
            &[PixelRect {
                x0: 0,
                y0: 0,
                x1: 9,
                y1: 9,
            }],
        );
    }

    #[test]
    fn rectangles_are_clipped_to_the_tile() {
        // Tile at (100, 100), 50 x 50.
        assert_eq!(
            clip_to_tile((90.4, 110.0, 120.2, 200.0), 100, 100, 50, 50),
            Some(PixelRect {
                x0: 0,
                y0: 10,
                x1: 21,
                y1: 50
            })
        );
        assert_eq!(
            clip_to_tile((0.0, 0.0, 99.0, 300.0), 100, 100, 50, 50),
            None
        );
        assert_eq!(clip_to_tile((10.0, 10.0, 10.0, 20.0), 0, 0, 50, 50), None);
    }

    #[test]
    fn toggling_remembers_off_and_the_picture_choice() {
        // On with the remembered picture choice, off again, and Keep Pictures does nothing while off.
        assert_eq!(Dark::Off.toggled(false), Dark::Invert);
        assert_eq!(Dark::Off.toggled(true), Dark::KeepImages);
        assert_eq!(Dark::KeepImages.toggled(true), Dark::Off);
        assert_eq!(Dark::Off.toggled_images(), Dark::Off);
        assert_eq!(Dark::Invert.toggled_images(), Dark::KeepImages);
        // A new document starts as the last one was left: off stays off.
        assert_eq!(Dark::new(false, true), Dark::Off);
        assert!(Dark::new(true, true).is_on());
    }

    #[test]
    fn config_names_roundtrip() {
        for d in [Dark::Off, Dark::Invert, Dark::KeepImages] {
            assert_eq!(Dark::from_config(d.to_config()), d);
        }
        assert_eq!(Dark::from_config("garbage"), Dark::Off);
    }
}
