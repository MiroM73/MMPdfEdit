//! A picture made ready to be put into a PDF as an image object (#99): a JPEG that is not larger
//! than asked for goes in as it is, a larger one (#133) is decoded, made smaller and encoded as a
//! JPEG again; a PNG or the pixels of the clipboard are decoded, made smaller if they are larger
//! than asked for, and compressed. Encoding happens once, off the UI thread.

use std::io::{Cursor, Write as _};

use flate2::{Compression, write::ZlibEncoder};
use lopdf::{Document, Object, ObjectId, Stream, dictionary};

/// Pictures with more pixels than this are refused (they would take gigabytes to decode).
const MAX_PIXELS: u64 = 100_000_000;

/// The quality of a JPEG that was made smaller (1 to 100).
const SHRUNK_JPEG_QUALITY: u8 = 88;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureError {
    /// Neither a PNG nor a JPEG, or damaged.
    Unreadable,
    /// A JPEG of a kind a PDF reader may not show (CMYK, 12 bit, arithmetic or lossless).
    UnsupportedJpeg,
    TooBig,
}

/// An image object of a PDF, not yet in a document.
#[derive(Debug, PartialEq, Eq)]
pub struct EncodedImage {
    /// The pixels as stored.
    pub width: u32,
    pub height: u32,
    /// How the stored pixels are turned to be shown (EXIF, 1 to 8).
    pub orientation: u8,
    grey: bool,
    jpeg: bool,
    data: Vec<u8>,
    /// The transparency, compressed; `None` when every pixel is opaque.
    mask: Option<Vec<u8>>,
}

impl EncodedImage {
    /// Width and height as shown.
    pub fn shown_size(&self) -> (u32, u32) {
        match self.orientation {
            5..=8 => (self.height, self.width),
            _ => (self.width, self.height),
        }
    }

    /// The bytes it holds.
    pub fn bytes(&self) -> usize {
        self.data.len() + self.mask.as_ref().map_or(0, Vec::len)
    }

    /// The matrix that shows the stored picture upright in the unit square.
    pub fn matrix(&self) -> [i8; 6] {
        orientation_matrix(self.orientation)
    }

    /// A PNG or JPEG file. `max_side`: a decoded picture with a longer side is made smaller
    /// (0 = never). A JPEG that is not larger goes in unchanged; a larger one is shrunk and
    /// encoded as a JPEG again (its EXIF orientation is kept), or goes in unchanged when it
    /// cannot be decoded.
    pub fn from_file(bytes: Vec<u8>, max_side: u32) -> Result<Self, PictureError> {
        if bytes.starts_with(&[0xFF, 0xD8]) {
            let image = Self::jpeg(bytes)?;
            if max_side == 0 || image.width.max(image.height) <= max_side {
                return Ok(image);
            }
            return Ok(image.shrunk_jpeg(max_side).unwrap_or(image));
        }
        let png = decode_png(&bytes, MAX_PIXELS)?;
        Self::from_pixels(png.width, png.height, png.channels, png.pixels, max_side)
    }

    /// Pixels of 1 (grey), 2 (grey, alpha), 3 (RGB) or 4 (RGBA, alpha not multiplied in) bytes.
    pub fn from_pixels(
        width: u32,
        height: u32,
        channels: usize,
        pixels: Vec<u8>,
        max_side: u32,
    ) -> Result<Self, PictureError> {
        let size = u64::from(width) * u64::from(height);
        if size == 0 || pixels.len() as u64 != size * channels as u64 {
            return Err(PictureError::Unreadable);
        }
        let (width, height, pixels) = shrunk(width, height, channels, pixels, max_side);
        let grey = channels < 3;
        let colours = if grey { 1 } else { 3 };
        let (mut data, mut mask) = (pixels, None);
        if channels != colours {
            let alpha: Vec<u8> = data.chunks_exact(channels).map(|p| p[colours]).collect();
            data = data
                .chunks_exact(channels)
                .flat_map(|p| p[..colours].iter().copied())
                .collect();
            if alpha.iter().any(|&a| a < 255) {
                mask = Some(deflate(&alpha)?);
            }
        }
        Ok(Self {
            width,
            height,
            orientation: 1,
            grey,
            jpeg: false,
            data: deflate(&data)?,
            mask,
        })
    }

    fn jpeg(bytes: Vec<u8>) -> Result<Self, PictureError> {
        let mut at = 2;
        let mut orientation = 1;
        loop {
            let marker = match bytes.get(at..at + 2) {
                Some([0xFF, 0xFF]) => {
                    at += 1;
                    continue;
                }
                Some(&[0xFF, marker]) => marker,
                _ => return Err(PictureError::Unreadable),
            };
            let length = bytes
                .get(at + 2..at + 4)
                .map(|l| usize::from(u16::from_be_bytes([l[0], l[1]])))
                .filter(|&l| l >= 2)
                .ok_or(PictureError::Unreadable)?;
            let body = bytes
                .get(at + 4..at + 2 + length)
                .ok_or(PictureError::Unreadable)?;
            match marker {
                // Baseline, extended and progressive Huffman.
                0xC0..=0xC2 => {
                    let &[precision, h0, h1, w0, w1, components, ..] = body else {
                        return Err(PictureError::Unreadable);
                    };
                    if precision != 8 || !matches!(components, 1 | 3) {
                        return Err(PictureError::UnsupportedJpeg);
                    }
                    let width = u32::from(u16::from_be_bytes([w0, w1]));
                    let height = u32::from(u16::from_be_bytes([h0, h1]));
                    if width == 0 || height == 0 {
                        return Err(PictureError::Unreadable);
                    }
                    return Ok(Self {
                        width,
                        height,
                        orientation,
                        grey: components == 1,
                        jpeg: true,
                        data: bytes,
                        mask: None,
                    });
                }
                0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                    return Err(PictureError::UnsupportedJpeg);
                }
                0xE1 => orientation = exif_orientation(body).unwrap_or(orientation),
                0xDA => return Err(PictureError::Unreadable),
                _ => {}
            }
            at += 2 + length;
        }
    }

    /// A JPEG picture decoded, made smaller and encoded again; `None` when that does not work.
    fn shrunk_jpeg(&self, max_side: u32) -> Option<Self> {
        let Decoded {
            width,
            height,
            channels,
            pixels,
        } = self.jpeg_pixels(MAX_PIXELS).ok()?;
        let color = if self.grey {
            jpeg_encoder::ColorType::Luma
        } else {
            jpeg_encoder::ColorType::Rgb
        };
        let (width, height, pixels) = shrunk(width, height, channels, pixels, max_side);
        let mut data = Vec::new();
        jpeg_encoder::Encoder::new(&mut data, SHRUNK_JPEG_QUALITY)
            .encode(
                &pixels,
                u16::try_from(width).ok()?,
                u16::try_from(height).ok()?,
                color,
            )
            .ok()?;
        Some(Self {
            width,
            height,
            // The new file has no EXIF block: the orientation of the old one is kept here.
            orientation: self.orientation,
            grey: self.grey,
            jpeg: true,
            data,
            mask: None,
        })
    }

    /// The pixels of a JPEG picture as stored (not turned by its orientation).
    fn jpeg_pixels(&self, max_pixels: u64) -> Result<Decoded, PictureError> {
        use zune_jpeg::zune_core::{
            bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions,
        };
        if u64::from(self.width) * u64::from(self.height) > max_pixels {
            return Err(PictureError::TooBig);
        }
        let (space, channels) = if self.grey {
            (ColorSpace::Luma, 1)
        } else {
            (ColorSpace::RGB, 3)
        };
        // The size the header says.
        let options = DecoderOptions::default()
            .jpeg_set_out_colorspace(space)
            .set_max_width(self.width as usize)
            .set_max_height(self.height as usize);
        let mut decoder =
            zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(self.data.as_slice()), options);
        let pixels = decoder.decode().map_err(|_| PictureError::Unreadable)?;
        let info = decoder.info().ok_or(PictureError::Unreadable)?;
        let (width, height) = (u32::from(info.width), u32::from(info.height));
        if (width, height) != (self.width, self.height)
            || pixels.len() as u64 != u64::from(width) * u64::from(height) * channels as u64
        {
            return Err(PictureError::Unreadable);
        }
        Ok(Decoded {
            width,
            height,
            channels,
            pixels,
        })
    }

    /// Adds the image object (and its mask) to `doc`.
    pub fn add_to(&self, doc: &mut Document) -> ObjectId {
        let image = |space: &str, filter: &str| {
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => i64::from(self.width),
                "Height" => i64::from(self.height),
                "ColorSpace" => space,
                "BitsPerComponent" => 8,
                "Filter" => filter,
            }
        };
        let stream = |dict, data: &[u8]| {
            let mut stream = Stream::new(dict, data.to_vec());
            // It is compressed already.
            stream.allows_compression = false;
            stream
        };
        let space = if self.grey { "DeviceGray" } else { "DeviceRGB" };
        let filter = if self.jpeg {
            "DCTDecode"
        } else {
            "FlateDecode"
        };
        let mut dict = image(space, filter);
        if let Some(mask) = &self.mask {
            let id = doc.add_object(stream(image("DeviceGray", "FlateDecode"), mask));
            dict.set("SMask", Object::Reference(id));
        }
        doc.add_object(stream(dict, &self.data))
    }
}

/// The pixels of a picture: 1 (grey), 2 (grey, alpha), 3 (RGB) or 4 (RGBA) bytes each.
pub(crate) struct Decoded {
    pub width: u32,
    pub height: u32,
    pub channels: usize,
    pub pixels: Vec<u8>,
}

/// The pixels of a PNG or JPEG file, upright (the EXIF orientation applied) and with no side
/// longer than `max_side`. A picture of more than `max_pixels` is refused before it is decoded.
pub(crate) fn decode(
    bytes: Vec<u8>,
    max_pixels: u64,
    max_side: u32,
) -> Result<Decoded, PictureError> {
    let max_pixels = max_pixels.min(MAX_PIXELS);
    let (raw, orientation) = if bytes.starts_with(&[0xFF, 0xD8]) {
        let jpeg = EncodedImage::jpeg(bytes)?;
        (jpeg.jpeg_pixels(max_pixels)?, jpeg.orientation)
    } else {
        (decode_png(&bytes, max_pixels)?, 1)
    };
    let (width, height, pixels) = shrunk(raw.width, raw.height, raw.channels, raw.pixels, max_side);
    Ok(upright(
        Decoded {
            width,
            height,
            channels: raw.channels,
            pixels,
        },
        orientation,
    ))
}

/// A PNG file as stored, 8 bits a channel and no palette.
fn decode_png(bytes: &[u8], max_pixels: u64) -> Result<Decoded, PictureError> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|_| PictureError::Unreadable)?;
    let (width, height) = (reader.info().width, reader.info().height);
    if u64::from(width) * u64::from(height) > max_pixels {
        return Err(PictureError::TooBig);
    }
    let size = reader.output_buffer_size().ok_or(PictureError::TooBig)?;
    let mut pixels = vec![0; size];
    let frame = reader
        .next_frame(&mut pixels)
        .map_err(|_| PictureError::Unreadable)?;
    pixels.truncate(frame.buffer_size());
    let channels = match frame.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err(PictureError::Unreadable),
    };
    if pixels.len() as u64 != u64::from(width) * u64::from(height) * channels as u64 {
        return Err(PictureError::Unreadable);
    }
    Ok(Decoded {
        width,
        height,
        channels,
        pixels,
    })
}

/// Stored pixels turned as their EXIF orientation says they are shown.
fn upright(stored: Decoded, orientation: u8) -> Decoded {
    if !(2..=8).contains(&orientation) {
        return stored;
    }
    let (w, h) = (stored.width as usize, stored.height as usize);
    let (width, height) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut pixels = Vec::with_capacity(stored.pixels.len());
    for y in 0..height {
        for x in 0..width {
            // The stored pixel that is shown at (x, y).
            let (column, row) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let at = (row * w + column) * stored.channels;
            pixels.extend_from_slice(&stored.pixels[at..at + stored.channels]);
        }
    }
    Decoded {
        width: width as u32,
        height: height as u32,
        channels: stored.channels,
        pixels,
    }
}

/// The matrix that shows a picture stored with an EXIF orientation (1 to 8) upright in the unit
/// square.
pub fn orientation_matrix(orientation: u8) -> [i8; 6] {
    match orientation {
        2 => [-1, 0, 0, 1, 1, 0],
        3 => [-1, 0, 0, -1, 1, 1],
        4 => [1, 0, 0, -1, 0, 1],
        5 => [0, -1, -1, 0, 1, 1],
        6 => [0, -1, 1, 0, 0, 1],
        7 => [0, 1, 1, 0, 0, 0],
        8 => [0, 1, -1, 0, 1, 0],
        _ => [1, 0, 0, 1, 0, 0],
    }
}

fn deflate(data: &[u8]) -> Result<Vec<u8>, PictureError> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .and_then(|()| encoder.finish())
        .map_err(|_| PictureError::TooBig)
}

/// The orientation tag of an EXIF block (the body of an APP1 segment).
fn exif_orientation(body: &[u8]) -> Option<u8> {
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
    let directory = long(4)? as usize;
    let entries = usize::from(short(directory)?);
    (0..entries)
        .map(|i| directory.saturating_add(2 + 12 * i))
        .find(|&at| short(at) == Some(0x0112))
        .and_then(|at| short(at + 8))
        .and_then(|value| u8::try_from(value).ok())
        .filter(|value| (1..=8).contains(value))
}

/// The picture with no side longer than `max_side`: each new pixel is the mean of those it
/// stands for (transparent ones do not count for the colour).
pub(crate) fn shrunk(
    width: u32,
    height: u32,
    channels: usize,
    pixels: Vec<u8>,
    max_side: u32,
) -> (u32, u32, Vec<u8>) {
    let longer = width.max(height);
    if max_side == 0 || longer <= max_side {
        return (width, height, pixels);
    }
    let scaled =
        |side: u32| (u64::from(side) * u64::from(max_side) / u64::from(longer)).max(1) as usize;
    let (w, h) = (scaled(width), scaled(height));
    let (width, height) = (width as usize, height as usize);
    let alpha = matches!(channels, 2 | 4).then(|| channels - 1);
    let mut out = Vec::with_capacity(w * h * channels);
    for y in 0..h {
        let rows = y * height / h..((y + 1) * height / h).max(y * height / h + 1);
        for x in 0..w {
            let columns = x * width / w..((x + 1) * width / w).max(x * width / w + 1);
            let mut sums = [0u64; 4];
            let (mut weights, mut count) = (0u64, 0u64);
            for row in rows.clone() {
                for column in columns.clone() {
                    let p = &pixels[(row * width + column) * channels..][..channels];
                    let weight = alpha.map_or(255, |a| u64::from(p[a]));
                    for (c, &v) in p.iter().enumerate() {
                        sums[c] += u64::from(v) * if Some(c) == alpha { 1 } else { weight };
                    }
                    weights += weight;
                    count += 1;
                }
            }
            for (c, &sum) in sums.iter().take(channels).enumerate() {
                let by = if Some(c) == alpha { count } else { weights };
                out.push(sum.checked_div(by).unwrap_or(0) as u8);
            }
        }
    }
    (w as u32, h as u32, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(pixels).unwrap();
        drop(writer);
        out
    }

    /// The head of a JPEG: what is read of it.
    fn jpeg(sof: u8, precision: u8, components: u8, orientation: Option<u8>) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        if let Some(value) = orientation {
            let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
            exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, value, 0, 0]);
            out.extend([0xFF, 0xE1]);
            out.extend((exif.len() as u16 + 2).to_be_bytes());
            out.extend(exif);
        }
        out.extend([0xFF, sof, 0, 8, precision, 0, 20, 0, 30, components]);
        out
    }

    #[test]
    fn a_jpeg_goes_in_as_it_is_and_its_orientation_is_read() {
        let bytes = jpeg(0xC0, 8, 3, Some(6));
        // The picture cannot be decoded, so even a smaller size asked for leaves it unchanged.
        let image = EncodedImage::from_file(bytes.clone(), 5).unwrap();
        assert_eq!((image.width, image.height, image.orientation), (30, 20, 6));
        assert_eq!(image.shown_size(), (20, 30));
        assert_eq!(image.data, bytes, "not larger than asked for: unchanged");
        assert!(image.jpeg && !image.grey);
        for refused in [
            jpeg(0xC9, 8, 3, None),
            jpeg(0xC0, 12, 3, None),
            jpeg(0xC2, 8, 4, None),
        ] {
            assert_eq!(
                EncodedImage::from_file(refused, 0),
                Err(PictureError::UnsupportedJpeg)
            );
        }
        assert_eq!(
            EncodedImage::from_file(vec![0xFF, 0xD8, 0xFF], 0),
            Err(PictureError::Unreadable)
        );
        assert_eq!(
            EncodedImage::from_file(b"text".to_vec(), 0),
            Err(PictureError::Unreadable)
        );
    }

    /// A real JPEG of a gradient with noise (so it does not compress to nothing).
    fn real_jpeg(width: u16, height: u16, grey: bool, orientation: Option<u8>) -> Vec<u8> {
        let channels = if grey { 1 } else { 3 };
        let mut seed = 12345u32;
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                for c in 0..channels {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let noise = (seed >> 24) as u8 / 8;
                    pixels.push(((x as u32 + y as u32 * 2 + c * 40) % 224) as u8 + noise);
                }
            }
        }
        let mut out = Vec::new();
        let color = if grey {
            jpeg_encoder::ColorType::Luma
        } else {
            jpeg_encoder::ColorType::Rgb
        };
        jpeg_encoder::Encoder::new(&mut out, 95)
            .encode(&pixels, width, height, color)
            .unwrap();
        if let Some(value) = orientation {
            let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
            exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, value, 0, 0]);
            let mut app1 = vec![0xFF, 0xE1];
            app1.extend((exif.len() as u16 + 2).to_be_bytes());
            app1.extend(exif);
            out.splice(2..2, app1);
        }
        out
    }

    #[test]
    fn a_large_jpeg_is_made_smaller_and_keeps_its_orientation() {
        let bytes = real_jpeg(400, 200, false, Some(6));
        let image = EncodedImage::from_file(bytes.clone(), 100).unwrap();
        assert_eq!((image.width, image.height, image.orientation), (100, 50, 6));
        assert_eq!(image.shown_size(), (50, 100));
        assert!(image.jpeg && !image.grey && image.mask.is_none());
        assert!(
            image.data.len() < bytes.len() / 4,
            "{} bytes",
            image.data.len()
        );
        assert_eq!(image.matrix(), [0, -1, 1, 0, 0, 1]);
        // What it holds is a JPEG of the new size that can be read again.
        let again = EncodedImage::jpeg(image.data.clone()).unwrap();
        assert_eq!((again.width, again.height), (100, 50));
        let grey = EncodedImage::from_file(real_jpeg(60, 120, true, None), 30).unwrap();
        assert_eq!((grey.width, grey.height, grey.orientation), (15, 30, 1));
        assert!(grey.jpeg && grey.grey);
    }

    #[test]
    fn a_small_jpeg_and_one_with_no_limit_stay_byte_identical() {
        let bytes = real_jpeg(80, 40, false, Some(3));
        for max_side in [0, 80, 2000] {
            let image = EncodedImage::from_file(bytes.clone(), max_side).unwrap();
            assert_eq!(image.data, bytes);
            assert_eq!((image.width, image.height, image.orientation), (80, 40, 3));
        }
        // A kind a reader may not show is still refused before anything is decoded.
        assert_eq!(
            EncodedImage::from_file(jpeg(0xC9, 8, 3, None), 10),
            Err(PictureError::UnsupportedJpeg)
        );
    }

    #[test]
    fn a_png_keeps_its_transparency_only_when_it_has_some() {
        let opaque = png(1, 1, png::ColorType::Rgba, &[1, 2, 3, 255]);
        let image = EncodedImage::from_file(opaque, 0).unwrap();
        assert!(image.mask.is_none() && !image.grey && !image.jpeg);
        let see_through = png(2, 1, png::ColorType::GrayscaleAlpha, &[9, 0, 9, 255]);
        let image = EncodedImage::from_file(see_through, 0).unwrap();
        assert!(image.mask.is_some() && image.grey);
        let mut doc = Document::new();
        let id = image.add_to(&mut doc);
        let dict = &doc.get_object(id).unwrap().as_stream().unwrap().dict;
        assert!(dict.has(b"SMask"));
    }

    #[test]
    fn decoded_pixels_are_turned_as_the_orientation_says() {
        // A 2 x 1 picture "ab" with every EXIF orientation.
        let turned = |orientation| {
            let stored = Decoded {
                width: 2,
                height: 1,
                channels: 1,
                pixels: vec![1, 2],
            };
            let shown = upright(stored, orientation);
            (shown.width, shown.height, shown.pixels)
        };
        assert_eq!(turned(1), (2, 1, vec![1, 2]));
        assert_eq!(turned(2), (2, 1, vec![2, 1]));
        assert_eq!(turned(3), (2, 1, vec![2, 1]));
        assert_eq!(turned(4), (2, 1, vec![1, 2]));
        assert_eq!(turned(5), (1, 2, vec![1, 2]));
        assert_eq!(turned(6), (1, 2, vec![1, 2]));
        assert_eq!(turned(7), (1, 2, vec![2, 1]));
        assert_eq!(turned(8), (1, 2, vec![2, 1]));
    }

    #[test]
    fn a_decoded_jpeg_is_upright_and_a_picture_over_the_limit_is_refused() {
        let decoded = decode(real_jpeg(60, 30, false, Some(6)), MAX_PIXELS, 20).unwrap();
        assert_eq!(
            (decoded.width, decoded.height, decoded.channels),
            (10, 20, 3)
        );
        let small = png(3, 3, png::ColorType::Grayscale, &[0; 9]);
        assert!(matches!(decode(small, 8, 0), Err(PictureError::TooBig)));
        assert!(matches!(
            decode(real_jpeg(60, 30, false, None), 100, 0),
            Err(PictureError::TooBig)
        ));
    }

    #[test]
    fn a_big_picture_is_made_smaller() {
        // Two red pixels and two transparent green ones become one half transparent red one.
        let pixels = [255, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 0, 0, 255, 0, 0];
        let (w, h, out) = shrunk(2, 2, 4, pixels.to_vec(), 1);
        assert_eq!((w, h, out), (1, 1, vec![255, 0, 0, 127]));
        let (w, h, out) = shrunk(4, 2, 1, vec![0, 10, 20, 30, 0, 10, 20, 30], 2);
        assert_eq!((w, h, out), (2, 1, vec![5, 25]));
        let same = shrunk(4, 2, 1, vec![0; 8], 0);
        assert_eq!((same.0, same.1), (4, 2));
    }
}
