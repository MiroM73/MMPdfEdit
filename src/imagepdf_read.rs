//! Reading pictures for Create PDF (#119): JPEG, PNG, BMP and TIFF files (the kind is found from
//! the first bytes, not from the name) become [`Picture`]s, the pixels already in the form a PDF
//! image object takes: a JPEG stays the very stream of the file, everything else is stored lossless
//! and deflated (1 bit stays 1 bit, few colours stay an indexed palette). A picture is read, turned
//! into compressed bytes and dropped before the next one is looked at, so many large scans never
//! sit decoded in memory together. The page layout and the file are made by `imagepdf.rs`.

use std::io::{Cursor, Read, Seek, SeekFrom, Write as _};

use crate::scan::decode_bmp;
use crate::t;

/// Pictures with more pixels than this are refused before anything is allocated (a 600 dpi A3
/// colour scan has ~70 million).
pub const MAX_PIXELS: u64 = 120_000_000;
/// Longest side accepted.
pub const MAX_SIDE: u32 = 60_000;
/// A file (JPEG, PNG, BMP) larger than this is not read into memory.
const MAX_FILE: u64 = 1 << 30;
/// Resolutions outside this range are not believed (the picture's own size then uses 96 dpi).
pub const DPI_RANGE: std::ops::RangeInclusive<f32> = 10.0..=5000.0;
/// The resolution of a picture that says nothing (or something absurd).
pub const DEFAULT_DPI: f32 = 96.0;
/// A TIFF with more pages than this is refused.
pub(crate) const MAX_TIFF_PAGES: usize = 5000;

/// The kinds of pictures that can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Bmp,
    Tiff,
}

impl Kind {
    /// The kind from the first bytes of a file.
    pub fn detect(head: &[u8]) -> Option<Kind> {
        if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Kind::Jpeg)
        } else if head.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
            Some(Kind::Png)
        } else if head.starts_with(b"BM") {
            Some(Kind::Bmp)
        } else if head.starts_with(b"II*\0")
            || head.starts_with(b"MM\0*")
            || head.starts_with(b"II+\0")
            || head.starts_with(b"MM\0+")
        {
            Some(Kind::Tiff)
        } else {
            None
        }
    }
}

/// Why a picture could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadError {
    Empty,
    /// Not a JPEG, PNG, BMP or TIFF.
    Unrecognised,
    Damaged(String),
    /// A kind of picture that cannot be put into a PDF (12 bit JPEG, YCbCr TIFF …).
    Unsupported(String),
    TooBig {
        width: u64,
        height: u64,
    },
    Io(String),
}

impl ReadError {
    /// The translated message.
    pub fn message(&self) -> String {
        match self {
            Self::Empty => t!("imagepdf.err.empty"),
            Self::Unrecognised => t!("imagepdf.err.unrecognised"),
            Self::Damaged(d) => t!("imagepdf.err.damaged", detail = d),
            Self::Unsupported(d) => t!("imagepdf.err.unsupported", detail = d),
            Self::TooBig { width, height } => {
                t!("imagepdf.err.too_big", width = width, height = height)
            }
            Self::Io(e) => t!("imagepdf.err.io", error = e),
        }
    }
}

/// What a PDF reader needs to know to interpret the stored samples.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// `palette`: RGB triples, one per index.
    Indexed {
        palette: Vec<u8>,
    },
}

/// The stored pixels of a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    /// A JPEG (`DCTDecode`): `bytes` is the whole file (or the recompressed file).
    Jpeg {
        bytes: Vec<u8>,
        components: u8,
        /// An Adobe CMYK JPEG stores inverted values: the image object gets `/Decode [1 0 …]`.
        inverted: bool,
    },
    /// Samples of `bits` bits, rows padded to whole bytes, deflated (`FlateDecode`).
    Raw {
        space: Space,
        bits: u8,
        deflated: Vec<u8>,
    },
}

/// One picture (one page of a TIFF) ready to be put on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// The pixels as stored.
    pub width: u32,
    pub height: u32,
    /// The resolution the file states; `None` when it states none or an absurd one.
    pub dpi: Option<(f32, f32)>,
    /// How the stored pixels are turned to be shown (EXIF / TIFF orientation, 1 to 8).
    pub orientation: u8,
    pub data: Data,
}

impl Picture {
    /// Width and height in pixels as shown (turned by the orientation).
    pub fn shown_pixels(&self) -> (u32, u32) {
        if (5..=8).contains(&self.orientation) {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }

    /// The resolution as shown (horizontal, vertical), `DEFAULT_DPI` when unknown.
    pub fn shown_dpi(&self) -> (f32, f32) {
        let (x, y) = self.dpi.unwrap_or((DEFAULT_DPI, DEFAULT_DPI));
        if (5..=8).contains(&self.orientation) {
            (y, x)
        } else {
            (x, y)
        }
    }

    /// RGBA pixels of the clipboard (alpha not multiplied in), shown on white.
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Picture, ReadError> {
        check_size(u64::from(width), u64::from(height))?;
        if rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 {
            return Err(ReadError::Damaged("pixels".into()));
        }
        Ok(raw_picture(
            width,
            height,
            None,
            1,
            Space::Rgb,
            8,
            &on_white(rgba, 4),
        ))
    }
}

/// What is known of a file before it is converted (the list of the window).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub kind: Kind,
    pub width: u32,
    pub height: u32,
    /// Pages the file gives (1, but more in a TIFF).
    pub pages: usize,
}

/// How a JPEG is stored in the PDF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadOptions {
    /// A JPEG is embedded as it is (else it is decoded and encoded again at `quality`).
    pub keep_jpeg: bool,
    /// JPEG quality 1 to 100 of a recompressed picture.
    pub quality: u8,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            keep_jpeg: true,
            quality: 85,
        }
    }
}

pub fn check_size(width: u64, height: u64) -> Result<(), ReadError> {
    if width == 0 || height == 0 {
        return Err(ReadError::Damaged("size".into()));
    }
    if width > u64::from(MAX_SIDE) || height > u64::from(MAX_SIDE) || width * height > MAX_PIXELS {
        return Err(ReadError::TooBig { width, height });
    }
    Ok(())
}

pub(crate) fn sane_dpi(x: f32, y: f32) -> Option<(f32, f32)> {
    (DPI_RANGE.contains(&x) && DPI_RANGE.contains(&y)).then_some((x, y))
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing into a Vec does not fail.
    let _ = z.write_all(data);
    z.finish().unwrap_or_default()
}

pub(crate) fn raw_picture(
    width: u32,
    height: u32,
    dpi: Option<(f32, f32)>,
    orientation: u8,
    space: Space,
    bits: u8,
    samples: &[u8],
) -> Picture {
    Picture {
        width,
        height,
        dpi,
        orientation,
        data: Data::Raw {
            space,
            bits,
            deflated: deflate(samples),
        },
    }
}

/// Samples with the alpha channel as the last one, composed on white; the colour channels only.
pub(crate) fn on_white(samples: &[u8], channels: usize) -> Vec<u8> {
    let colours = channels - 1;
    let mut out = Vec::with_capacity(samples.len() / channels * colours);
    for px in samples.chunks_exact(channels) {
        let a = u32::from(px[colours]);
        for &c in &px[..colours] {
            out.push(((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8);
        }
    }
    out
}

/// The first bytes of the file decide, not its name.
pub fn detect_reader<R: Read + Seek>(r: &mut R) -> Result<Kind, ReadError> {
    let mut head = [0u8; 8];
    let mut got = 0;
    while got < head.len() {
        match r.read(&mut head[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) => return Err(ReadError::Io(e.to_string())),
        }
    }
    r.seek(SeekFrom::Start(0))
        .map_err(|e| ReadError::Io(e.to_string()))?;
    if got == 0 {
        return Err(ReadError::Empty);
    }
    Kind::detect(&head[..got]).ok_or(ReadError::Unrecognised)
}

fn read_all<R: Read>(r: &mut R) -> Result<Vec<u8>, ReadError> {
    let mut bytes = Vec::new();
    r.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| ReadError::Io(e.to_string()))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(ReadError::TooBig {
            width: 0,
            height: 0,
        });
    }
    Ok(bytes)
}

/// What the file is and how large (cheap: JPEG, PNG and BMP only read their header).
pub fn probe<R: Read + Seek>(r: &mut R) -> Result<Info, ReadError> {
    let kind = detect_reader(r)?;
    if kind == Kind::Tiff {
        return crate::imagepdf_tiff::probe(r);
    }
    let mut head = Vec::new();
    r.take(1 << 20)
        .read_to_end(&mut head)
        .map_err(|e| ReadError::Io(e.to_string()))?;
    let (width, height) = match kind {
        Kind::Jpeg => {
            let j = jpeg_info(&head, true)?;
            (j.width, j.height)
        }
        Kind::Png => {
            let (w, h) = (be32(&head, 16), be32(&head, 20));
            match (w, h) {
                (Some(w), Some(h)) if head.get(12..16) == Some(b"IHDR") => (w, h),
                _ => return Err(ReadError::Damaged("header".into())),
            }
        }
        _ => {
            let w = le32(&head, 18).map(|v| v as i32);
            let h = le32(&head, 22).map(|v| v as i32);
            match (w, h) {
                (Some(w), Some(h)) if w > 0 && h != 0 => (w as u32, h.unsigned_abs()),
                _ => return Err(ReadError::Damaged("header".into())),
            }
        }
    };
    check_size(u64::from(width), u64::from(height))?;
    Ok(Info {
        kind,
        width,
        height,
        pages: 1,
    })
}

/// Every picture of the file (a TIFF can hold many). All or nothing: a damaged page is an error of
/// the file.
pub fn read_pictures<R: Read + Seek>(
    r: &mut R,
    options: ReadOptions,
) -> Result<Vec<Picture>, ReadError> {
    match detect_reader(r)? {
        Kind::Tiff => crate::imagepdf_tiff::read(r),
        Kind::Jpeg => read_jpeg(read_all(r)?, options).map(|p| vec![p]),
        Kind::Png => read_png(&read_all(r)?).map(|p| vec![p]),
        Kind::Bmp => read_bmp(&read_all(r)?).map(|p| vec![p]),
    }
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn le32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

// ---------------------------------------------------------------------------------------- JPEG

/// What the headers of a JPEG file say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JpegInfo {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    /// An Adobe `APP14` block was found (CMYK files of it are stored inverted).
    pub adobe: bool,
    pub orientation: u8,
    pub dpi: Option<(f32, f32)>,
}

/// Reads the markers up to the first scan. `header_only`: the bytes may end before the file does.
pub fn jpeg_info(bytes: &[u8], header_only: bool) -> Result<JpegInfo, ReadError> {
    let bad = || ReadError::Damaged("JPEG".into());
    let mut info = JpegInfo {
        orientation: 1,
        ..JpegInfo::default()
    };
    let (mut jfif, mut exif) = (None, None);
    let mut at = 2;
    let mut seen_frame = false;
    loop {
        let marker = match bytes.get(at..at + 2) {
            Some([0xFF, 0xFF]) => {
                at += 1;
                continue;
            }
            Some(&[0xFF, marker]) => marker,
            _ => return Err(bad()),
        };
        // Markers without a body.
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            at += 2;
            continue;
        }
        if marker == 0xD9 {
            return Err(bad());
        }
        let length = usize::from(be16(bytes, at + 2).ok_or_else(bad)?);
        if length < 2 {
            return Err(bad());
        }
        let Some(body) = bytes.get(at + 4..at + 2 + length) else {
            // A header read from the start of a file may end inside a long block.
            return if header_only && seen_frame {
                Ok(info)
            } else {
                Err(bad())
            };
        };
        match marker {
            0xC0..=0xC2 => {
                let &[precision, h0, h1, w0, w1, components, ..] = body else {
                    return Err(bad());
                };
                if precision != 8 {
                    return Err(ReadError::Unsupported(format!("JPEG, {precision} bit")));
                }
                if !matches!(components, 1 | 3 | 4) {
                    return Err(ReadError::Unsupported(format!(
                        "JPEG, {components} components"
                    )));
                }
                info.width = u32::from(u16::from_be_bytes([w0, w1]));
                info.height = u32::from(u16::from_be_bytes([h0, h1]));
                info.components = components;
                if info.width == 0 || info.height == 0 {
                    return Err(bad());
                }
                seen_frame = true;
            }
            // Lossless, differential and arithmetic coding: no PDF reader shows them.
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(ReadError::Unsupported("JPEG, this coding".into()));
            }
            0xE0 if body.starts_with(b"JFIF\0") && body.len() >= 12 => {
                let (units, x, y) = (
                    body[7],
                    f32::from(be16(body, 8).unwrap_or(0)),
                    f32::from(be16(body, 10).unwrap_or(0)),
                );
                jfif = match units {
                    1 => sane_dpi(x, y),
                    2 => sane_dpi(x * 2.54, y * 2.54),
                    _ => None,
                };
            }
            0xE1 => {
                if let Some(e) = exif_block(body) {
                    exif = Some(e);
                }
            }
            0xEE if body.starts_with(b"Adobe") => info.adobe = true,
            0xDA => {
                if !seen_frame {
                    return Err(bad());
                }
                break;
            }
            _ => {}
        }
        at += 2 + length;
    }
    if let Some((orientation, dpi)) = exif {
        info.orientation = orientation.unwrap_or(1);
        info.dpi = dpi;
    }
    // JFIF is what a camera or an editor wrote for the file as it is; EXIF is the second choice.
    info.dpi = jfif.or(info.dpi);
    if !header_only {
        // A file cut short has no end of image marker near its end.
        let tail = &bytes[bytes.len().saturating_sub(4096)..];
        if !tail.windows(2).any(|w| w == [0xFF, 0xD9]) {
            return Err(ReadError::Damaged("JPEG, cut short".into()));
        }
    }
    Ok(info)
}

/// The orientation and the resolution an EXIF block states.
type ExifInfo = (Option<u8>, Option<(f32, f32)>);

/// Reads an EXIF block (the body of an APP1 segment).
fn exif_block(body: &[u8]) -> Option<ExifInfo> {
    let tiff = body.strip_prefix(b"Exif\0\0")?;
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let short = |at: usize| {
        let b: [u8; 2] = tiff.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let long = |at: usize| {
        let b: [u8; 4] = tiff.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    let rational = |at: usize| {
        let (n, d) = (long(at)?, long(at + 4)?);
        (d != 0).then_some(n as f32 / d as f32)
    };
    let directory = long(4)? as usize;
    let entries = usize::from(short(directory)?);
    let (mut orientation, mut x, mut y, mut unit) = (None, None, None, 2u16);
    for i in 0..entries {
        let at = directory.saturating_add(2 + 12 * i);
        match short(at) {
            Some(0x0112) => {
                orientation = short(at + 8)
                    .and_then(|v| u8::try_from(v).ok())
                    .filter(|v| (1..=8).contains(v));
            }
            Some(0x011A) => x = long(at + 8).and_then(|o| rational(o as usize)),
            Some(0x011B) => y = long(at + 8).and_then(|o| rational(o as usize)),
            Some(0x0128) => unit = short(at + 8).unwrap_or(2),
            _ => {}
        }
    }
    let scale = match unit {
        2 => 1.0,
        3 => 2.54,
        _ => 0.0,
    };
    let dpi = x.zip(y).and_then(|(x, y)| sane_dpi(x * scale, y * scale));
    Some((orientation, dpi))
}

fn read_jpeg(bytes: Vec<u8>, options: ReadOptions) -> Result<Picture, ReadError> {
    let info = jpeg_info(&bytes, false)?;
    check_size(u64::from(info.width), u64::from(info.height))?;
    let inverted = info.components == 4 && info.adobe;
    let kept = |bytes: Vec<u8>| Picture {
        width: info.width,
        height: info.height,
        dpi: info.dpi,
        orientation: info.orientation,
        data: Data::Jpeg {
            bytes,
            components: info.components,
            inverted,
        },
    };
    if !options.keep_jpeg
        && info.components != 4
        && let Some(again) = recompress(&bytes, &info, options.quality)
    {
        return Ok(kept(again));
    }
    // Also when it could not be decoded again: the stream as it is still shows.
    Ok(kept(bytes))
}

/// The JPEG decoded and encoded at `quality`; `None` when that does not work.
fn recompress(bytes: &[u8], info: &JpegInfo, quality: u8) -> Option<Vec<u8>> {
    use zune_jpeg::zune_core::{
        bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions,
    };
    let (space, channels, color) = if info.components == 1 {
        (ColorSpace::Luma, 1u64, jpeg_encoder::ColorType::Luma)
    } else {
        (ColorSpace::RGB, 3, jpeg_encoder::ColorType::Rgb)
    };
    let options = DecoderOptions::default().jpeg_set_out_colorspace(space);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let pixels = decoder.decode().ok()?;
    let d = decoder.info()?;
    if (u32::from(d.width), u32::from(d.height)) != (info.width, info.height)
        || pixels.len() as u64 != u64::from(d.width) * u64::from(d.height) * channels
    {
        return None;
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100))
        .encode(&pixels, d.width, d.height, color)
        .ok()?;
    Some(out)
}

// ------------------------------------------------------------------------------------------ PNG

fn png_error(e: png::DecodingError) -> ReadError {
    ReadError::Damaged(format!("PNG, {e}"))
}

fn read_png(bytes: &[u8]) -> Result<Picture, ReadError> {
    use png::{BitDepth, ColorType, Transformations};
    let mut first = png::Decoder::new(Cursor::new(bytes));
    first.set_transformations(Transformations::IDENTITY);
    let reader = first.read_info().map_err(png_error)?;
    let info = reader.info();
    check_size(u64::from(info.width), u64::from(info.height))?;
    let (width, height) = (info.width, info.height);
    let (color, depth, has_trns) = (info.color_type, info.bit_depth, info.trns.is_some());
    let palette = info.palette.as_ref().map(|p| p.to_vec());
    let dpi = info.pixel_dims.and_then(|d| match d.unit {
        png::Unit::Meter => sane_dpi(d.xppu as f32 * 0.0254, d.yppu as f32 * 0.0254),
        png::Unit::Unspecified => None,
    });
    let packed_gray = color == ColorType::Grayscale && depth != BitDepth::Sixteen && !has_trns;
    let packed_index = color == ColorType::Indexed && !has_trns;
    let transform = if packed_gray || packed_index {
        Transformations::IDENTITY
    } else {
        Transformations::EXPAND | Transformations::STRIP_16
    };
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(transform);
    let mut reader = decoder.read_info().map_err(png_error)?;
    let size = reader.output_buffer_size().ok_or(ReadError::TooBig {
        width: u64::from(width),
        height: u64::from(height),
    })?;
    if size as u64 > MAX_PIXELS * 4 {
        return Err(ReadError::TooBig {
            width: u64::from(width),
            height: u64::from(height),
        });
    }
    let mut pixels = vec![0u8; size];
    let frame = reader.next_frame(&mut pixels).map_err(png_error)?;
    pixels.truncate(frame.buffer_size());
    let (out_color, out_depth) = reader.output_color_type();
    let bits = match out_depth {
        BitDepth::One => 1,
        BitDepth::Two => 2,
        BitDepth::Four => 4,
        _ => 8,
    };
    let (space, bits, samples) = match out_color {
        ColorType::Indexed => {
            let table = palette.ok_or_else(|| ReadError::Damaged("PNG, no palette".into()))?;
            (Space::Indexed { palette: table }, bits, pixels)
        }
        ColorType::Grayscale => (Space::Gray, bits, pixels),
        ColorType::GrayscaleAlpha => (Space::Gray, 8, on_white(&pixels, 2)),
        ColorType::Rgb => (Space::Rgb, 8, pixels),
        ColorType::Rgba => (Space::Rgb, 8, on_white(&pixels, 4)),
    };
    Ok(raw_picture(width, height, dpi, 1, space, bits, &samples))
}

// ------------------------------------------------------------------------------------------ BMP

fn read_bmp(bytes: &[u8]) -> Result<Picture, ReadError> {
    let image = decode_bmp(bytes, 0.0).map_err(ReadError::Damaged)?;
    check_size(u64::from(image.width), u64::from(image.height))?;
    let dpi = sane_dpi(image.dpi_x, image.dpi_y);
    let (space, bits, samples) = simplified(image.width, image.height, &image.rgb);
    Ok(raw_picture(
        image.width,
        image.height,
        dpi,
        1,
        space,
        bits,
        &samples,
    ))
}

/// RGB pixels as grey (when every pixel is grey) or as 1 bit (when also all are black or white).
fn simplified(width: u32, height: u32, rgb: &[u8]) -> (Space, u8, Vec<u8>) {
    let px = rgb.as_chunks::<3>().0;
    if !px.iter().all(|p| p[0] == p[1] && p[1] == p[2]) {
        return (Space::Rgb, 8, rgb.to_vec());
    }
    let grey: Vec<u8> = px.iter().map(|p| p[0]).collect();
    if !grey.iter().all(|&g| g == 0 || g == 255) {
        return (Space::Gray, 8, grey);
    }
    let w = width as usize;
    let stride = w.div_ceil(8);
    let mut out = vec![0u8; stride * height as usize];
    for (y, row) in grey.chunks_exact(w).enumerate() {
        for (x, &g) in row.iter().enumerate() {
            if g == 255 {
                out[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    (Space::Gray, 1, out)
}
