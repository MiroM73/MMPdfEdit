//! Scanning into a PDF (#17): what a scanner backend returns and the trait it implements, the
//! decoding of the bitmap it delivers, the conversion to grey / black and white, and the encoding
//! of a page. The backend (WIA in `scan_wia.rs`) only talks to the device; everything else is pure.
//!
//! What the real device taught (Canon MG6150 over WSD, see `docs/issues/16-scanner-acquisition.md`):
//! it accepts only the dpi values it lists, and only colour – so the program always scans in
//! colour and makes grey / black and white itself.

// Where there is no backend (not Windows) the decoding and the resolution lists are only tested.
#![cfg_attr(not(windows), allow(dead_code))]

use std::fmt;

/// A scanner the system knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanDevice {
    pub id: String,
    pub name: String,
}

/// What a scanner can do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanCaps {
    /// The resolutions it accepts, ascending.
    pub dpis: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorMode {
    #[default]
    Colour,
    Grey,
    BlackWhite,
}

impl ColorMode {
    pub fn from_number(n: u8) -> Self {
        match n {
            1 => Self::Grey,
            2 => Self::BlackWhite,
            _ => Self::Colour,
        }
    }

    pub fn number(self) -> u8 {
        match self {
            Self::Colour => 0,
            Self::Grey => 1,
            Self::BlackWhite => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanSettings {
    pub dpi: u32,
    /// The size of the area to scan, from the top left corner of the glass, in 1/1000 inch
    /// (`None`: the whole glass).
    pub area: Option<(u32, u32)>,
}

/// The paper sizes of the Scan window; the number is what `Config::scan_paper` keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Paper {
    #[default]
    Whole,
    A4,
    A5,
    Letter,
    Legal,
    Custom,
}

impl Paper {
    pub const ALL: [Paper; 6] = [
        Self::Whole,
        Self::A4,
        Self::A5,
        Self::Letter,
        Self::Legal,
        Self::Custom,
    ];

    pub fn from_number(n: u8) -> Self {
        Self::ALL.get(usize::from(n)).copied().unwrap_or_default()
    }

    pub fn number(self) -> u8 {
        Self::ALL.iter().position(|p| *p == self).unwrap_or(0) as u8
    }

    /// The size in millimetres (portrait); `custom` is used for `Custom`, `None` for the whole glass.
    pub fn size_mm(self, custom: (f32, f32)) -> Option<(f32, f32)> {
        match self {
            Self::Whole => None,
            Self::A4 => Some((210.0, 297.0)),
            Self::A5 => Some((148.0, 210.0)),
            Self::Letter => Some((215.9, 279.4)),
            Self::Legal => Some((215.9, 355.6)),
            Self::Custom => Some(custom),
        }
    }
}

/// The scan area of a paper size in 1/1000 inch, never above the glass (`glass` in the same unit,
/// `None` when the device does not tell). A size that is zero or negative means the whole glass.
pub fn area_mil(
    paper: Paper,
    custom_mm: (f32, f32),
    glass: Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    let (w, h) = paper.size_mm(custom_mm)?;
    if !(w >= 1.0 && h >= 1.0) {
        return None;
    }
    let mil = |mm: f32| (mm / 25.4 * 1000.0).round() as u32;
    let (mut w, mut h) = (mil(w), mil(h));
    if let Some((gw, gh)) = glass {
        w = w.min(gw);
        h = h.min(gh);
    }
    Some((w, h))
}

/// The size of an area in pixels at `dpi` (at least 1 on a side).
pub fn area_pixels(area: (u32, u32), dpi: u32) -> (u32, u32) {
    let px = |mil: u32| (u64::from(mil) * u64::from(dpi) / 1000).max(1) as u32;
    (px(area.0), px(area.1))
}

/// The top left `width` x `height` pixels of the picture (the picture itself when it is not larger).
/// A device that ignores the area it was given still delivers the right page this way.
pub fn crop_top_left(image: ScanImage, width: u32, height: u32) -> ScanImage {
    let (w, h) = (width.min(image.width), height.min(image.height));
    if (w, h) == (image.width, image.height) {
        return image;
    }
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for y in 0..h as usize {
        let from = y * image.width as usize * 3;
        rgb.extend_from_slice(&image.rgb[from..from + w as usize * 3]);
    }
    ScanImage {
        width: w,
        height: h,
        rgb,
        ..image
    }
}

/// A picture as the device delivered it: RGB, rows from the top, with the resolution it really has.
#[derive(Clone, Debug, PartialEq)]
pub struct ScanImage {
    pub width: u32,
    pub height: u32,
    pub dpi_x: f32,
    pub dpi_y: f32,
    pub rgb: Vec<u8>,
}

/// Why a scan did not give a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanError {
    /// The caller asked to stop.
    Cancelled,
    Failed(String),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::Failed(e) => f.write_str(e),
        }
    }
}

/// What a running scan shares with the window: the percent done (written by the backend) and the
/// wish to stop (written by the window).
#[derive(Debug, Default)]
pub struct ScanControl {
    pub percent: std::sync::atomic::AtomicU32,
    pub cancel: std::sync::atomic::AtomicBool,
}

/// A scanner backend. Every call blocks (a scan takes seconds): run them on a thread of their
/// own, never on the UI thread. The first version scans the flatbed only.
pub trait Scanner {
    fn devices(&self) -> Result<Vec<ScanDevice>, String>;
    fn caps(&self, device: &str) -> Result<ScanCaps, String>;
    /// Scans one page (always in colour: the device may not offer anything else) and reports
    /// through `control`; a scan that was cancelled is `Err(ScanError::Cancelled)`.
    fn scan(
        &self,
        device: &str,
        settings: ScanSettings,
        control: &std::sync::Arc<ScanControl>,
    ) -> Result<ScanImage, ScanError>;
}

/// The backend of this system: WIA on Windows, none elsewhere.
pub fn system_scanner() -> Option<Box<dyn Scanner + Send>> {
    #[cfg(windows)]
    {
        Some(Box::new(crate::scan_wia::WiaScanner))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The resolutions offered when a scanner reports a range instead of a list.
const USUAL_DPIS: [u32; 6] = [75, 100, 150, 200, 300, 600];

/// The resolutions of a range `min..=max` that move in steps of `step`: the usual ones inside it
/// (the range itself when none of them fits).
pub fn dpis_of_range(min: u32, max: u32, step: u32) -> Vec<u32> {
    let step = step.max(1);
    let mut out: Vec<u32> = USUAL_DPIS
        .into_iter()
        .filter(|&d| d >= min && d <= max && (d - min).is_multiple_of(step))
        .collect();
    if out.is_empty() && min > 0 && min <= max {
        out.push(min);
        if max != min {
            out.push(max);
        }
    }
    out
}

/// The resolution to preselect: `wanted` when offered, else the offered one nearest to 300
/// (the usual one for documents), else `wanted`.
pub fn pick_dpi(dpis: &[u32], wanted: u32) -> u32 {
    if dpis.contains(&wanted) {
        return wanted;
    }
    dpis.iter()
        .copied()
        .min_by_key(|d| d.abs_diff(300))
        .unwrap_or(wanted)
}

/// The sizes a decoded bitmap may have: no side beyond this (a 600 dpi A3 page is ~7000 x 9900).
const MAX_SIDE: u32 = 20_000;
/// Largest picture accepted, in pixels (a 600 dpi A3 colour scan is ~70 Mpx).
const MAX_PIXELS: u64 = 150_000_000;

fn le16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn le32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn dpi_of_ppm(ppm: i32) -> f32 {
    if ppm > 0 { ppm as f32 * 0.0254 } else { 0.0 }
}

/// Decodes a Windows bitmap (what WIA delivers): with or without the 14-byte file header; 1, 4, 8,
/// 24 and 32 bits; bottom-up or top-down; rows padded to four bytes; uncompressed. `fallback_dpi`
/// is used when the header does not say.
pub fn decode_bmp(data: &[u8], fallback_dpi: f32) -> Result<ScanImage, String> {
    let bad = |what: &str| format!("the bitmap is not valid ({what})");
    let file_header = data.starts_with(b"BM");
    let info = if file_header { 14 } else { 0 };
    let header_size = le32(data, info).ok_or_else(|| bad("too short"))? as usize;
    if header_size < 40 {
        return Err(bad("old header"));
    }
    let width = le32(data, info + 4).ok_or_else(|| bad("too short"))? as i32;
    let height = le32(data, info + 8).ok_or_else(|| bad("too short"))? as i32;
    let bits = le16(data, info + 14).ok_or_else(|| bad("too short"))?;
    let compression = le32(data, info + 16).ok_or_else(|| bad("too short"))?;
    let xppm = le32(data, info + 24).unwrap_or(0) as i32;
    let yppm = le32(data, info + 28).unwrap_or(0) as i32;
    let used = le32(data, info + 32).unwrap_or(0) as usize;
    if compression != 0 && !(compression == 3 && bits == 32) {
        return Err(bad("compressed"));
    }
    let top_down = height < 0;
    let (w, h) = (width.unsigned_abs(), height.unsigned_abs());
    if width <= 0
        || h == 0
        || w > MAX_SIDE
        || h > MAX_SIDE
        || u64::from(w) * u64::from(h) > MAX_PIXELS
    {
        return Err(bad("size"));
    }
    if !matches!(bits, 1 | 4 | 8 | 24 | 32) {
        return Err(bad("bit depth"));
    }
    let palette_at = info + header_size;
    let palette_len = if bits <= 8 {
        if used > 0 { used } else { 1usize << bits }
    } else {
        0
    };
    let mut palette = Vec::with_capacity(palette_len);
    for i in 0..palette_len {
        let at = palette_at + i * 4;
        let entry = data.get(at..at + 3).ok_or_else(|| bad("palette"))?;
        palette.push([entry[2], entry[1], entry[0]]);
    }
    let pixels_at = if file_header {
        let off = le32(data, 10).ok_or_else(|| bad("too short"))? as usize;
        // A file header that points inside the headers is wrong: read after the palette.
        if off < palette_at + palette_len * 4 {
            palette_at + palette_len * 4
        } else {
            off
        }
    } else {
        palette_at + palette_len * 4
    };
    let stride = (w as usize * bits as usize).div_ceil(32) * 4;
    let body = data.get(pixels_at..).ok_or_else(|| bad("no pixels"))?;
    if body.len() < stride * h as usize {
        return Err(bad("pixels cut short"));
    }
    let mut rgb = vec![0u8; w as usize * h as usize * 3];
    for y in 0..h as usize {
        let src_row = if top_down { y } else { h as usize - 1 - y };
        let row = &body[src_row * stride..src_row * stride + stride];
        let out = &mut rgb[y * w as usize * 3..(y + 1) * w as usize * 3];
        for x in 0..w as usize {
            let px: [u8; 3] = match bits {
                24 => [row[x * 3 + 2], row[x * 3 + 1], row[x * 3]],
                32 => [row[x * 4 + 2], row[x * 4 + 1], row[x * 4]],
                8 => *palette.get(row[x] as usize).unwrap_or(&[0, 0, 0]),
                4 => {
                    let byte = row[x / 2];
                    let i = if x % 2 == 0 { byte >> 4 } else { byte & 15 };
                    *palette.get(i as usize).unwrap_or(&[0, 0, 0])
                }
                _ => {
                    let i = (row[x / 8] >> (7 - x % 8)) & 1;
                    *palette.get(i as usize).unwrap_or(&[0, 0, 0])
                }
            };
            out[x * 3..x * 3 + 3].copy_from_slice(&px);
        }
    }
    let (dx, dy) = (dpi_of_ppm(xppm), dpi_of_ppm(yppm));
    let dx = if dx >= 1.0 { dx } else { fallback_dpi };
    let dy = if dy >= 1.0 { dy } else { dx };
    Ok(ScanImage {
        width: w,
        height: h,
        dpi_x: dx,
        dpi_y: dy,
        rgb,
    })
}

/// The grey level (0..=255) of an RGB pixel (Rec. 601, in integers).
pub(crate) fn luma(p: &[u8; 3]) -> u8 {
    ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000) as u8
}

/// One grey byte per pixel.
pub fn to_grey(image: &ScanImage) -> Vec<u8> {
    image.rgb.as_chunks::<3>().0.iter().map(luma).collect()
}

/// The threshold of Otsu's method: the level that best separates dark from light.
pub fn otsu_threshold(grey: &[u8]) -> u8 {
    let mut hist = [0u64; 256];
    for &g in grey {
        hist[g as usize] += 1;
    }
    let total = grey.len() as f64;
    let sum_all: f64 = hist
        .iter()
        .enumerate()
        .map(|(i, &c)| i as f64 * c as f64)
        .sum();
    let (mut sum_b, mut weight_b, mut best, mut level) = (0.0, 0.0, -1.0, 127u8);
    for (t, &count) in hist.iter().enumerate() {
        weight_b += count as f64;
        if weight_b == 0.0 {
            continue;
        }
        let weight_f = total - weight_b;
        if weight_f == 0.0 {
            break;
        }
        sum_b += t as f64 * count as f64;
        let (mean_b, mean_f) = (sum_b / weight_b, (sum_all - sum_b) / weight_f);
        let between = weight_b * weight_f * (mean_b - mean_f) * (mean_b - mean_f);
        if between > best {
            best = between;
            level = t as u8;
        }
    }
    level
}

/// The picture as 1 bit per pixel, rows padded to whole bytes, 1 = white (`DeviceGray`).
pub fn to_black_white(image: &ScanImage) -> Vec<u8> {
    let grey = to_grey(image);
    let level = otsu_threshold(&grey);
    let w = image.width as usize;
    let stride = w.div_ceil(8);
    let mut out = vec![0u8; stride * image.height as usize];
    for (y, row) in grey.chunks_exact(w).enumerate() {
        for (x, &g) in row.iter().enumerate() {
            if g > level {
                out[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    out
}

/// How the pixels of a page are stored in the PDF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageData {
    /// A JPEG (`DCTDecode`) of 3 (RGB) or 1 (grey) components.
    Jpeg { components: u8 },
    /// 1 bit per pixel, deflated (`FlateDecode`), `DeviceGray`.
    Bilevel,
}

/// A scanned page ready to go into a PDF: encoded, with its size on paper.
#[derive(Clone, Debug, PartialEq)]
pub struct ScannedPage {
    pub width: u32,
    pub height: u32,
    pub dpi: f32,
    pub data: PageData,
    pub bytes: Vec<u8>,
    /// The page is shown turned clockwise by this many degrees (0, 90, 180, 270): `/Rotate`.
    pub turn: u16,
    /// A small RGB picture for the list (`THUMB_SIDE` at most on a side).
    pub thumb: (u32, u32, Vec<u8>),
}

pub const THUMB_SIDE: u32 = 160;

/// Encodes the picture in `mode`. `quality` is the JPEG quality (1..=100).
pub fn encode_page(image: &ScanImage, mode: ColorMode, quality: u8) -> Result<ScannedPage, String> {
    let (w16, h16) = (
        u16::try_from(image.width).map_err(|_| "the picture is too wide".to_owned())?,
        u16::try_from(image.height).map_err(|_| "the picture is too tall".to_owned())?,
    );
    let quality = quality.clamp(1, 100);
    let (data, bytes) = match mode {
        ColorMode::Colour => {
            let mut out = Vec::new();
            jpeg_encoder::Encoder::new(&mut out, quality)
                .encode(&image.rgb, w16, h16, jpeg_encoder::ColorType::Rgb)
                .map_err(|e| e.to_string())?;
            (PageData::Jpeg { components: 3 }, out)
        }
        ColorMode::Grey => {
            let mut out = Vec::new();
            jpeg_encoder::Encoder::new(&mut out, quality)
                .encode(&to_grey(image), w16, h16, jpeg_encoder::ColorType::Luma)
                .map_err(|e| e.to_string())?;
            (PageData::Jpeg { components: 1 }, out)
        }
        ColorMode::BlackWhite => {
            use std::io::Write;
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(&to_black_white(image))
                .map_err(|e| e.to_string())?;
            (PageData::Bilevel, z.finish().map_err(|e| e.to_string())?)
        }
    };
    let dpi = if image.dpi_x >= 1.0 {
        image.dpi_x
    } else {
        150.0
    };
    Ok(ScannedPage {
        width: image.width,
        height: image.height,
        dpi,
        data,
        bytes,
        turn: 0,
        thumb: thumbnail_in(image, mode),
    })
}

/// The preview as the page will look: grey, or black and white.
fn thumbnail_in(image: &ScanImage, mode: ColorMode) -> (u32, u32, Vec<u8>) {
    let (w, h, mut rgb) = thumbnail(image);
    if mode != ColorMode::Colour {
        let grey: Vec<u8> = rgb.as_chunks::<3>().0.iter().map(luma).collect();
        let level = otsu_threshold(&grey);
        for (px, &g) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(&grey) {
            let v = match mode {
                ColorMode::BlackWhite => {
                    if g > level {
                        255
                    } else {
                        0
                    }
                }
                _ => g,
            };
            *px = [v; 3];
        }
    }
    (w, h, rgb)
}

/// A box-filtered reduction of the picture, at most `THUMB_SIDE` on a side.
pub fn thumbnail(image: &ScanImage) -> (u32, u32, Vec<u8>) {
    thumbnail_to(image, THUMB_SIDE)
}

/// A box-filtered reduction of the picture, at most `side` on a side.
pub fn thumbnail_to(image: &ScanImage, side: u32) -> (u32, u32, Vec<u8>) {
    let longest = image.width.max(image.height).max(1);
    let step = longest.div_ceil(side.max(1)).max(1);
    let (tw, th) = (image.width.div_ceil(step), image.height.div_ceil(step));
    let mut out = Vec::with_capacity((tw * th * 3) as usize);
    for ty in 0..th {
        for tx in 0..tw {
            let (mut sum, mut n) = ([0u32; 3], 0u32);
            for y in ty * step..((ty + 1) * step).min(image.height) {
                for x in tx * step..((tx + 1) * step).min(image.width) {
                    let at = ((y * image.width + x) * 3) as usize;
                    for (c, total) in sum.iter_mut().enumerate() {
                        *total += u32::from(image.rgb[at + c]);
                    }
                    n += 1;
                }
            }
            out.extend(sum.map(|s| (s / n.max(1)) as u8));
        }
    }
    (tw, th, out)
}

/// An RGB picture turned clockwise by `degrees` (a multiple of 90).
pub fn rotate_rgb(w: u32, h: u32, rgb: &[u8], degrees: u16) -> (u32, u32, Vec<u8>) {
    let (w, h) = (w as usize, h as usize);
    let (nw, nh) = if degrees % 180 == 90 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; rgb.len()];
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = match degrees % 360 {
                90 => (h - 1 - y, x),
                180 => (w - 1 - x, h - 1 - y),
                270 => (y, w - 1 - x),
                _ => (x, y),
            };
            let (from, to) = ((y * w + x) * 3, (ny * nw + nx) * 3);
            out[to..to + 3].copy_from_slice(&rgb[from..from + 3]);
        }
    }
    (nw as u32, nh as u32, out)
}

/// The size of a page on paper, in points.
pub fn page_points(width: u32, height: u32, dpi: f32) -> (f32, f32) {
    let dpi = if dpi >= 1.0 { dpi } else { 150.0 };
    (width as f32 * 72.0 / dpi, height as f32 * 72.0 / dpi)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bitmap file of the given depth with `rows` listed from the **bottom** (as the file stores
    /// them when `top_down` is false).
    fn bmp(
        width: i32,
        height: i32,
        bits: u16,
        palette: &[[u8; 3]],
        rows: &[Vec<u8>],
        file: bool,
    ) -> Vec<u8> {
        let stride = (width as usize * bits as usize).div_ceil(32) * 4;
        let mut body = Vec::new();
        for r in rows {
            let mut row = r.clone();
            row.resize(stride, 0);
            body.extend(row);
        }
        let mut info = Vec::new();
        info.extend(40u32.to_le_bytes());
        info.extend(width.to_le_bytes());
        info.extend(height.to_le_bytes());
        info.extend(1u16.to_le_bytes());
        info.extend(bits.to_le_bytes());
        info.extend(0u32.to_le_bytes());
        info.extend(0u32.to_le_bytes());
        info.extend(5906i32.to_le_bytes());
        info.extend(5906i32.to_le_bytes());
        info.extend((palette.len() as u32).to_le_bytes());
        info.extend(0u32.to_le_bytes());
        let mut pal = Vec::new();
        for p in palette {
            pal.extend([p[2], p[1], p[0], 0]);
        }
        let mut out = Vec::new();
        if file {
            let off = 14 + info.len() + pal.len();
            out.extend(b"BM");
            out.extend(((off + body.len()) as u32).to_le_bytes());
            out.extend([0u8; 4]);
            out.extend((off as u32).to_le_bytes());
        }
        out.extend(info);
        out.extend(pal);
        out.extend(body);
        out
    }

    #[test]
    fn a_bottom_up_24_bit_bitmap_comes_out_top_first_with_its_resolution() {
        // 2 x 2, stored bottom row first: bottom = blue, green; top = red, white (BGR bytes).
        let rows = vec![vec![255, 0, 0, 0, 255, 0], vec![0, 0, 255, 255, 255, 255]];
        let image = decode_bmp(&bmp(2, 2, 24, &[], &rows, true), 100.0).unwrap();
        assert_eq!((image.width, image.height), (2, 2));
        assert_eq!(image.rgb, [255, 0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0]);
        assert!((image.dpi_x - 150.0).abs() < 0.1);
    }

    #[test]
    fn a_top_down_bitmap_keeps_its_order() {
        let rows = vec![vec![0, 0, 255, 255, 255, 255], vec![255, 0, 0, 0, 255, 0]];
        let image = decode_bmp(&bmp(2, -2, 24, &[], &rows, true), 100.0).unwrap();
        assert_eq!(&image.rgb[..3], &[255, 0, 0]);
        assert_eq!(&image.rgb[9..], &[0, 255, 0]);
    }

    #[test]
    fn a_bitmap_without_the_file_header_decodes_too() {
        let rows = vec![vec![1, 2, 3, 4, 5, 6]];
        let image = decode_bmp(&bmp(2, 1, 24, &[], &rows, false), 100.0).unwrap();
        assert_eq!(image.rgb, [3, 2, 1, 6, 5, 4]);
    }

    #[test]
    fn the_rows_are_padded_to_four_bytes() {
        // 1 pixel of 24 bits = 3 bytes + 1 of padding; two rows, bottom first.
        let rows = vec![vec![1, 2, 3], vec![4, 5, 6]];
        let image = decode_bmp(&bmp(1, 2, 24, &[], &rows, true), 100.0).unwrap();
        assert_eq!(image.rgb, [6, 5, 4, 3, 2, 1]);
    }

    #[test]
    fn an_8_bit_bitmap_goes_through_its_palette() {
        let palette = [[0, 0, 0], [200, 100, 50]];
        let rows = vec![vec![1, 0]];
        let image = decode_bmp(&bmp(2, 1, 8, &palette, &rows, true), 100.0).unwrap();
        assert_eq!(image.rgb, [200, 100, 50, 0, 0, 0]);
    }

    #[test]
    fn a_1_bit_bitmap_goes_through_its_palette() {
        let palette = [[0, 0, 0], [255, 255, 255]];
        let rows = vec![vec![0b1010_0000]];
        let image = decode_bmp(&bmp(4, 1, 1, &palette, &rows, true), 100.0).unwrap();
        let grey: Vec<u8> = image.rgb.chunks(3).map(|p| p[0]).collect();
        assert_eq!(grey, [255, 0, 255, 0]);
    }

    #[test]
    fn a_header_without_a_resolution_uses_the_fallback() {
        let mut data = bmp(1, 1, 24, &[], &[vec![1, 2, 3]], true);
        data[14 + 24..14 + 32].fill(0);
        let image = decode_bmp(&data, 123.0).unwrap();
        assert_eq!((image.dpi_x, image.dpi_y), (123.0, 123.0));
    }

    #[test]
    fn nonsense_is_refused() {
        assert!(decode_bmp(b"", 100.0).is_err());
        assert!(decode_bmp(b"BM", 100.0).is_err());
        let mut data = bmp(2, 2, 24, &[], &[vec![0; 6], vec![0; 6]], true);
        assert!(decode_bmp(&data[..data.len() - 4], 100.0).is_err());
        data[14 + 16] = 1; // RLE
        assert!(decode_bmp(&data, 100.0).is_err());
        let huge = bmp(30_000, 1, 24, &[], &[vec![]], true);
        assert!(decode_bmp(&huge, 100.0).is_err());
    }

    #[test]
    fn a_range_becomes_the_usual_resolutions_inside_it() {
        assert_eq!(dpis_of_range(75, 600, 1), [75, 100, 150, 200, 300, 600]);
        assert_eq!(dpis_of_range(100, 300, 50), [100, 150, 200, 300]);
        assert_eq!(dpis_of_range(100, 300, 100), [100, 200, 300]);
        assert_eq!(dpis_of_range(110, 130, 1), [110, 130]);
        assert!(dpis_of_range(0, 0, 1).is_empty());
    }

    #[test]
    fn the_resolution_is_the_wanted_one_or_the_nearest_to_300() {
        assert_eq!(pick_dpi(&[150, 300, 600], 150), 150);
        assert_eq!(pick_dpi(&[150, 300, 600], 200), 300);
        assert_eq!(pick_dpi(&[100, 150], 300), 150);
        assert_eq!(pick_dpi(&[], 200), 200);
    }

    fn picture(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> ScanImage {
        let mut rgb = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgb.extend(f(x, y));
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

    #[test]
    fn black_and_white_splits_dark_from_light_whatever_the_paper_tone() {
        // Grey-ish paper (200) with dark text (40): the threshold lies between.
        let image = picture(
            16,
            2,
            |x, _| if x < 8 { [40, 40, 40] } else { [200, 200, 200] },
        );
        let level = otsu_threshold(&to_grey(&image));
        assert!((40..200).contains(&level), "level {level}");
        let bits = to_black_white(&image);
        assert_eq!(bits, [0x00, 0xFF, 0x00, 0xFF]);
    }

    #[test]
    fn black_and_white_rows_are_padded_to_whole_bytes() {
        let image = picture(10, 1, |_, _| [255, 255, 255]);
        // Otsu on a flat picture: everything is above or at the level; no panic, 2 bytes per row.
        assert_eq!(to_black_white(&image).len(), 2);
    }

    #[test]
    fn a_page_is_encoded_per_mode_and_sized_on_paper() {
        let image = picture(30, 20, |x, y| [(x * 8) as u8, (y * 12) as u8, 90]);
        let colour = encode_page(&image, ColorMode::Colour, 80).unwrap();
        assert_eq!(colour.data, PageData::Jpeg { components: 3 });
        assert_eq!(&colour.bytes[..2], &[0xFF, 0xD8]);
        let grey = encode_page(&image, ColorMode::Grey, 80).unwrap();
        assert_eq!(grey.data, PageData::Jpeg { components: 1 });
        let bw = encode_page(&image, ColorMode::BlackWhite, 80).unwrap();
        assert_eq!(bw.data, PageData::Bilevel);
        assert_eq!(bw.bytes[0], 0x78); // zlib header
        assert_eq!(page_points(1275, 1752, 150.0), (612.0, 840.96));
        assert_eq!(colour.dpi, 150.0);
    }

    #[test]
    fn a_picture_turns_clockwise() {
        // 2 x 1: A B  ->  90 degrees: A over B (1 x 2).
        let rgb = [1, 1, 1, 2, 2, 2];
        assert_eq!(rotate_rgb(2, 1, &rgb, 90), (1, 2, vec![1, 1, 1, 2, 2, 2]));
        assert_eq!(rotate_rgb(2, 1, &rgb, 180), (2, 1, vec![2, 2, 2, 1, 1, 1]));
        assert_eq!(rotate_rgb(2, 1, &rgb, 270), (1, 2, vec![2, 2, 2, 1, 1, 1]));
        assert_eq!(rotate_rgb(2, 1, &rgb, 0), (2, 1, rgb.to_vec()));
    }

    #[test]
    fn the_thumbnail_keeps_the_proportions_and_the_colours() {
        let image = picture(400, 200, |_, _| [10, 20, 30]);
        let (w, h, rgb) = thumbnail(&image);
        assert!(w <= THUMB_SIDE && h <= THUMB_SIDE);
        assert_eq!(w, 2 * h);
        assert_eq!(rgb.len(), (w * h * 3) as usize);
        assert_eq!(&rgb[..3], &[10, 20, 30]);
    }

    #[test]
    fn a_paper_size_gives_the_area_on_the_glass() {
        assert_eq!(area_mil(Paper::Whole, (0.0, 0.0), None), None);
        // A4 = 8268 x 11693 thousandths of an inch.
        assert_eq!(area_mil(Paper::A4, (0.0, 0.0), None), Some((8268, 11693)));
        // The glass is the limit.
        assert_eq!(
            area_mil(Paper::Legal, (0.0, 0.0), Some((8500, 11700))),
            Some((8500, 11700))
        );
        assert_eq!(
            area_mil(Paper::Custom, (100.0, 150.0), None),
            Some((3937, 5906))
        );
        assert_eq!(area_mil(Paper::Custom, (0.0, 150.0), None), None);
        assert_eq!(area_pixels((8268, 11693), 300), (2480, 3507));
        assert_eq!(Paper::from_number(Paper::A5.number()), Paper::A5);
        assert_eq!(Paper::from_number(99), Paper::Whole);
    }

    #[test]
    fn the_top_left_of_a_picture_is_cut_out() {
        let image = picture(4, 3, |x, y| [x as u8, y as u8, 0]);
        let cut = crop_top_left(image.clone(), 2, 2);
        assert_eq!((cut.width, cut.height), (2, 2));
        assert_eq!(cut.rgb, vec![0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 1, 0]);
        assert_eq!(crop_top_left(image.clone(), 10, 10), image);
    }
}
