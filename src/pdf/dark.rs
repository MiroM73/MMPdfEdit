//! Dark pages (night reading): a post-process of a rendered tile. The lightness of every pixel is
//! inverted while hue and saturation are kept (white paper turns dark, black text turns light, a
//! red stays red). Optionally the pictures of the page keep their own colours.
//!
//! Done on the worker thread right after PDFium rendered the tile (see `pdfium.rs`), so the UI
//! thread never touches the pixels.

/// How a page is rendered.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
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

/// The sRGB <-> linear light tables of the contrast floor (built once).
struct Tables {
    to_linear: [f32; 256],
    /// Linear light in 0..=1 sampled at 4096 steps -> sRGB byte.
    from_linear: [u8; 4096],
}

fn tables() -> &'static Tables {
    static TABLES: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();
    TABLES.get_or_init(|| {
        let mut to_linear = [0.0f32; 256];
        for (i, v) in to_linear.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            *v = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
        }
        let mut from_linear = [0u8; 4096];
        for (i, v) in from_linear.iter_mut().enumerate() {
            let l = i as f32 / 4095.0;
            let c = if l <= 0.003_130_8 {
                l * 12.92
            } else {
                1.055 * l.powf(1.0 / 2.4) - 0.055
            };
            *v = (c * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
        Tables {
            to_linear,
            from_linear,
        }
    })
}

/// Colours whose channels differ by less than this are left to the plain inversion: their
/// luminance after it is so close to that of the grey they approximate that the contrast floor
/// would move them by a few levels at most (checked by a test).
const FLOOR_MIN_CHROMA: i16 = 16;

/// The contrast a colour had on white, at most this much (relative luminance of the lightest
/// colour that is still asked for: 0.30 is 7 : 1 against black).
const FLOOR_MAX_LUMINANCE: f32 = 0.30;

/// WCAG relative luminance of three linear channels.
#[inline]
fn luminance(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Inverts the lightness of one pixel and keeps hue and saturation. In HSL, `L -> 1 - L` leaves
/// the chroma alone and moves the channels by the same amount, which comes down to
/// `c' = 1 + c - max - min` for every channel.
///
/// Then the contrast floor (issue #177): a saturated dark colour such as pure blue keeps its
/// lightness and would sit on the black paper with a contrast of 1.4 : 1. The result is made at
/// least as visible on black as the original colour was on white (at most 7 : 1) by mixing it
/// towards white in linear light; it is only ever lightened. Greys, white, black, pure red and
/// pure green come out as before. For saturated colours the function is therefore no longer an
/// involution.
#[inline]
pub fn invert_pixel(r: u8, g: u8, b: u8) -> [u8; 3] {
    let max = i16::from(r.max(g).max(b));
    let min = i16::from(r.min(g).min(b));
    let f = |c: u8| (255 + i16::from(c) - max - min) as u8;
    let inverted = [f(r), f(g), f(b)];
    if max - min < FLOOR_MIN_CHROMA {
        return inverted;
    }
    let t = tables();
    let lin = |c: u8| t.to_linear[usize::from(c)];
    let before = luminance(lin(r), lin(g), lin(b));
    let (ir, ig, ib) = (lin(inverted[0]), lin(inverted[1]), lin(inverted[2]));
    let after = luminance(ir, ig, ib);
    let target = (0.0525 / (before + 0.05) - 0.05).min(FLOOR_MAX_LUMINANCE);
    if after >= target {
        return inverted;
    }
    // Mixing c -> c + k (1 - c) with the same k for every channel raises the luminance by
    // k (1 - L), so k is what is missing.
    let k = (target - after) / (1.0 - after);
    let out = |l: f32| {
        let l = l + k * (1.0 - l);
        t.from_linear[(l * 4095.0 + 0.5).clamp(0.0, 4095.0) as usize]
    };
    [out(ir), out(ig), out(ib)]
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
    // Neighbouring pixels are mostly equal (paper, flat areas): the last result is remembered.
    let mut last = ([0u8; 3], invert_pixel(0, 0, 0));
    for px in rgba.as_chunks_mut::<4>().0 {
        let key = [px[0], px[1], px[2]];
        if key != last.0 {
            last = (key, invert_pixel(key[0], key[1], key[2]));
        }
        [px[0], px[1], px[2]] = last.1;
    }
    for (r, copy) in saved {
        let row = (r.x1 - r.x0) as usize * 4;
        for (i, y) in (r.y0 as usize..r.y1 as usize).enumerate() {
            let at = (y * width + r.x0 as usize) * 4;
            rgba[at..at + row].copy_from_slice(&copy[i * row..(i + 1) * row]);
        }
    }
}

/// How far (per channel) the render of the page may differ from "the picture over bare white
/// paper" for the pixel to count as bare.
const BARE_TOLERANCE: u16 = 6;

/// Whether the pixel `page` shows just the picture pixel `image` (RGBA) over white paper.
#[inline]
pub fn is_bare(page: &[u8], image: &[u8]) -> bool {
    let own = u16::from(image[3]);
    (0..3).all(|c| {
        let expected = (own * u16::from(image[c]) + (255 - own) * 255 + 127) / 255;
        u16::from(page[c]).abs_diff(expected) <= BARE_TOLERANCE
    })
}

/// Night reading with the pictures kept (issue #177). `rgba` is the page as it looks on paper,
/// `image` the pictures drawn alone on a transparent background (same size, straight alpha),
/// `alpha` optionally the alpha of the pictures with the white background taken away (never more
/// than the alpha of `image`). Per pixel, with `a` the alpha of the picture, `I` its colour and
/// `inv` the inversion of the page:
/// - no picture: `inv(page)`;
/// - nothing but bare paper under the picture (the page equals `a I + (1 - a) white`): `a I`,
///   the picture over the black paper, so a soft shadow or an edge leaves no light halo;
/// - something drawn over the picture (text, a drawing): `a page + (1 - a) inv(page)`, so text
///   over an opaque picture keeps its own colours and stays readable on it.
#[allow(clippy::chunks_exact_to_as_chunks)]
pub fn compose_kept(rgba: &mut [u8], image: &[u8], alpha: Option<&[u8]>) {
    let mut last = ([0u8; 3], invert_pixel(0, 0, 0));
    for (i, (px, im)) in rgba
        .chunks_exact_mut(4)
        .zip(image.chunks_exact(4))
        .enumerate()
    {
        let key = [px[0], px[1], px[2]];
        if key != last.0 {
            last = (key, invert_pixel(key[0], key[1], key[2]));
        }
        let inv = last.1;
        let own = u16::from(im[3]);
        if own == 0 {
            [px[0], px[1], px[2]] = inv;
            continue;
        }
        let a = alpha.map_or(own, |al| u16::from(al[i]));
        let bare = is_bare(&key, im);
        for c in 0..3 {
            px[c] = if bare {
                ((a * u16::from(im[c]) + 127) / 255) as u8
            } else {
                ((a * u16::from(key[c]) + (255 - a) * u16::from(inv[c]) + 127) / 255) as u8
            };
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
        // Pure green keeps its lightness too and is bright enough on black.
        assert_eq!(invert_pixel(0, 255, 0), [0, 255, 0]);
        // Colours that already have enough contrast are not an involution any more only where
        // the floor lifts them (see below); one with a small chroma still is.
        for c in [(10, 20, 24), (200, 190, 205), (1, 2, 3)] {
            let once = invert_pixel(c.0, c.1, c.2);
            assert_eq!(invert_pixel(once[0], once[1], once[2]), [c.0, c.1, c.2]);
        }
    }

    /// WCAG relative luminance of an sRGB pixel.
    fn lum(c: [u8; 3]) -> f32 {
        let t = tables();
        luminance(
            t.to_linear[usize::from(c[0])],
            t.to_linear[usize::from(c[1])],
            t.to_linear[usize::from(c[2])],
        )
    }

    /// Contrast of an sRGB colour against `other_lum`.
    fn contrast(c: [u8; 3], other_lum: f32) -> f32 {
        let l = lum(c);
        (l.max(other_lum) + 0.05) / (l.min(other_lum) + 0.05)
    }

    #[test]
    fn dark_blue_is_readable_on_black() {
        // Issue #177 case 1: the blue of the Python shell stayed at 1.4 : 1.
        for blue in [(0, 0, 255), (0, 0, 200), (30, 30, 180)] {
            let out = invert_pixel(blue.0, blue.1, blue.2);
            assert!(
                contrast(out, 0.0) >= 4.5,
                "{blue:?} -> {out:?}: {}",
                contrast(out, 0.0)
            );
            assert!(out[2] > out[0], "hue kept: {out:?}");
        }
        // Red and green already have enough contrast and are left alone.
        assert_eq!(invert_pixel(255, 0, 0), [255, 0, 0]);
        assert_eq!(invert_pixel(0, 255, 0), [0, 255, 0]);
        // Greys are exactly as before.
        for v in 0..=255u8 {
            assert_eq!(invert_pixel(v, v, v), [255 - v; 3]);
        }
    }

    #[test]
    fn the_floor_only_lightens_and_the_skipped_chroma_is_harmless() {
        // Sampled over the whole cube: never darker than the plain inversion (by luminance), the
        // contrast on black reaches what the colour had on white (at most 7 : 1, with a little
        // slack for the 8-bit rounding), and colours below the chroma limit move by a few levels at
        // most when the floor is forced on them.
        let mut worst_unmet = 0.0f32;
        for r in (0..=255u16).step_by(5) {
            for g in (0..=255u16).step_by(5) {
                for b in (0..=255u16).step_by(5) {
                    let (r, g, b) = (r as u8, g as u8, b as u8);
                    let max = i16::from(r.max(g).max(b));
                    let min = i16::from(r.min(g).min(b));
                    let plain = [r, g, b].map(|c| (255 + i16::from(c) - max - min) as u8);
                    let out = invert_pixel(r, g, b);
                    assert!(lum(out) + 0.002 >= lum(plain), "{r},{g},{b}");
                    let wanted = (contrast([r, g, b], 1.0)).min(7.0);
                    let got = contrast(out, 0.0);
                    worst_unmet = worst_unmet.max(wanted - got);
                    if max - min < FLOOR_MIN_CHROMA {
                        // What the floor would have done to it.
                        let want_l = (0.0525 / (lum([r, g, b]) + 0.05) - 0.05).min(0.3);
                        let lift = (want_l - lum(plain)).max(0.0);
                        assert!(lift < 0.015, "{r},{g},{b}: skipped but lift {lift}");
                    }
                }
            }
        }
        assert!(worst_unmet < 0.35, "worst shortfall {worst_unmet}");
    }

    /// Timing of the whole-tile inversion (`cargo test --release -- --ignored dark_speed --nocapture`).
    #[test]
    #[ignore]
    fn dark_speed() {
        let mut state = 12345u32;
        let mut noise = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        };
        let n = 1024 * 1024;
        let mut page = vec![255u8; n * 4];
        // Text-like page: a few coloured rows on white.
        for y in (0..1024).step_by(16) {
            for x in 0..1024 {
                let i = (y * 1024 + x) * 4;
                page[i..i + 3].copy_from_slice(&[0, 0, 160]);
            }
        }
        let mut photo: Vec<u8> = (0..n * 4).map(|_| noise()).collect();
        for (name, buf) in [("page", &mut page), ("noise", &mut photo)] {
            let t = std::time::Instant::now();
            for _ in 0..10 {
                invert_lightness(buf, 1024, &[]);
            }
            eprintln!("{name}: {:?} per 1024x1024 tile", t.elapsed() / 10);
            // The plain HSL inversion without the contrast floor, as it was before #177.
            let t = std::time::Instant::now();
            for _ in 0..10 {
                for px in buf.as_chunks_mut::<4>().0 {
                    let max = i16::from(px[0].max(px[1]).max(px[2]));
                    let min = i16::from(px[0].min(px[1]).min(px[2]));
                    for c in &mut px[..3] {
                        *c = (255 + i16::from(*c) - max - min) as u8;
                    }
                }
            }
            eprintln!("{name}: {:?} per tile, plain inversion", t.elapsed() / 10);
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
