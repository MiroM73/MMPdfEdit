//! Pictures under an area (#108): the samples under it are overwritten, in the picture and in its
//! masks. Only what is decoded exactly is changed; everything else needs a picture of the page.
//!
//! A JPEG is encoded as a JPEG again (a scan would grow tenfold otherwise): that changes the rest
//! of it by a shade nobody sees, and what was under the area is overwritten before.

use std::io::Write as _;

use flate2::{Compression, write::ZlibEncoder};
use lopdf::{Dictionary, Document, Object, Stream};

use super::RasterReason;
use super::geom::{Matrix, Point, Rect};
use crate::pdf::edit_parse::{get, number, numbers, resolve};

/// The most samples of a picture that is decoded.
pub const MAX_SAMPLES: usize = 300_000_000;
const JPEG_QUALITY: u8 = 92;
/// What a JPEG may make of a black area (checking a written file).
const JPEG_NOISE: u16 = 60;
const MAX_DEPTH: usize = 16;

type Result<T> = std::result::Result<T, RasterReason>;
const NO: RasterReason = RasterReason::Picture;

/// A colour space as far as its samples matter.
#[derive(Clone, Debug, PartialEq)]
pub enum Space {
    Gray,
    Rgb,
    /// The entry of the palette that is the darkest.
    Indexed(u16),
    /// The components of one whose samples are not changed.
    Other(usize),
}

impl Space {
    pub fn components(&self) -> usize {
        match self {
            Space::Gray | Space::Indexed(_) => 1,
            Space::Rgb => 3,
            Space::Other(n) => *n,
        }
    }

    pub fn read(doc: &Document, object: &Object) -> Option<Space> {
        Self::read_at(doc, object, 0)
    }

    fn read_at(doc: &Document, object: &Object, depth: usize) -> Option<Space> {
        if depth > 4 {
            return None;
        }
        let object = resolve(doc, object)?;
        if let Ok(name) = object.as_name() {
            return Some(match name {
                b"DeviceGray" | b"G" | b"CalGray" => Space::Gray,
                b"DeviceRGB" | b"RGB" | b"CalRGB" => Space::Rgb,
                b"DeviceCMYK" | b"CMYK" => Space::Other(4),
                _ => return None,
            });
        }
        let list = object.as_array().ok()?;
        let item = |i: usize| resolve(doc, list.get(i)?);
        Some(match item(0)?.as_name().ok()? {
            b"CalGray" => Space::Gray,
            b"CalRGB" | b"Lab" => Space::Rgb,
            b"ICCBased" => match number(doc, item(1)?.as_stream().ok()?.dict.get(b"N").ok()?)? {
                1.0 => Space::Gray,
                3.0 => Space::Rgb,
                4.0 => Space::Other(4),
                _ => return None,
            },
            b"Indexed" | b"I" => {
                let base = Self::read_at(doc, list.get(1)?, depth + 1)?;
                let colours = match item(3)? {
                    Object::String(bytes, _) => bytes.clone(),
                    Object::Stream(s) => plain(doc, s).get_plain_content_with_limit(4096).ok()?,
                    _ => return None,
                };
                let size = base.components().max(1);
                let light = |c: &[u8]| c.iter().map(|&v| u32::from(v)).sum::<u32>();
                let darkest = match base {
                    Space::Gray | Space::Rgb => colours
                        .chunks_exact(size)
                        .enumerate()
                        .min_by_key(|(_, c)| light(c))
                        .map_or(0, |(i, _)| i as u16),
                    _ => 0,
                };
                Space::Indexed(darkest)
            }
            b"Separation" => Space::Other(1),
            b"DeviceN" => Space::Other(item(1)?.as_array().ok()?.len()),
            _ => return Self::read_at(doc, list.first().filter(|_| list.len() == 1)?, depth + 1),
        })
    }
}

/// `object` without references (the decoder of `lopdf` does not follow them).
fn resolved(doc: &Document, object: &Object, depth: usize) -> Object {
    if depth > MAX_DEPTH {
        return Object::Null;
    }
    match resolve(doc, object) {
        Some(Object::Array(list)) => {
            Object::Array(list.iter().map(|o| resolved(doc, o, depth + 1)).collect())
        }
        Some(Object::Dictionary(dict)) => Object::Dictionary(
            dict.iter()
                .map(|(k, v)| (k.clone(), resolved(doc, v, depth + 1)))
                .collect(),
        ),
        // Only the bytes of other streams are references in parameters (JBIG2).
        Some(Object::Stream(_)) | None => Object::Null,
        Some(other) => other.clone(),
    }
}

/// A stream with its filters and their parameters written out.
pub fn plain(doc: &Document, stream: &Stream) -> Stream {
    let mut dict = Dictionary::new();
    for key in [&b"Filter"[..], b"DecodeParms"] {
        let value = stream.dict.get(key).map(|o| resolved(doc, o, 0));
        if let Ok(value) = value
            && value != Object::Null
        {
            dict.set(key, value);
        }
    }
    Stream::new(dict, stream.content.clone())
}

/// The decoded bytes of a stream that is no picture. `None`: it cannot be decoded, is too large
/// or its data are in another file.
pub fn decoded(doc: &Document, stream: &Stream, limit: usize) -> Option<Vec<u8>> {
    if stream.dict.has(b"F") {
        return None;
    }
    let plain = plain(doc, stream);
    if plain.dict.has(b"Filter") && plain.filters().is_err() {
        return None;
    }
    plain.get_plain_content_with_limit(limit).ok()
}

/// The samples of a picture, as packed as the file has them.
struct Samples {
    width: usize,
    height: usize,
    components: usize,
    bits: usize,
    data: Vec<u8>,
    jpeg: bool,
}

impl Samples {
    fn stride(&self) -> usize {
        (self.width * self.components * self.bits).div_ceil(8)
    }

    fn get(&self, row: usize, sample: usize) -> u16 {
        let bit = sample * self.bits;
        let byte = self.data[row * self.stride() + bit / 8];
        let shift = 8 - self.bits - bit % 8;
        u16::from(byte >> shift) & ((1 << self.bits) - 1)
    }

    fn set(&mut self, row: usize, sample: usize, value: u16) {
        let bit = sample * self.bits;
        let at = row * self.stride() + bit / 8;
        let shift = 8 - self.bits - bit % 8;
        let mask = (((1u16 << self.bits) - 1) << shift) as u8;
        self.data[at] = (self.data[at] & !mask) | (((value << shift) as u8) & mask);
    }
}

pub fn dimension(doc: &Document, dict: &Dictionary, key: &[u8]) -> Result<usize> {
    let value = dict.get(key).ok().and_then(|o| number(doc, o)).ok_or(NO)?;
    if (1.0..=100_000.0).contains(&value) && value.fract() == 0.0 {
        Ok(value as usize)
    } else {
        Err(NO)
    }
}

pub fn is_stencil(doc: &Document, dict: &Dictionary) -> bool {
    matches!(get(doc, dict, b"ImageMask"), Some(Object::Boolean(true)))
}

/// How many samples a picture has, for the budget of a page.
pub fn size(doc: &Document, dict: &Dictionary) -> usize {
    let side = |key| dimension(doc, dict, key).unwrap_or(0);
    side(b"Width") * side(b"Height")
}

fn samples(doc: &Document, stream: &Stream, space: &Space) -> Result<Samples> {
    let dict = &stream.dict;
    let (width, height) = (
        dimension(doc, dict, b"Width")?,
        dimension(doc, dict, b"Height")?,
    );
    let components = space.components();
    if width * height * components > MAX_SAMPLES {
        return Err(RasterReason::Limit);
    }
    // The data are in another file.
    if dict.has(b"F") {
        return Err(NO);
    }
    let mut source = plain(doc, stream);
    let mut filters: Vec<Vec<u8>> = match source.dict.get(b"Filter") {
        Err(_) => Vec::new(),
        Ok(_) => source
            .filters()
            .map_err(|_| NO)?
            .into_iter()
            .map(<[u8]>::to_vec)
            .collect(),
    };
    let jpeg = matches!(
        filters.last().map(Vec::as_slice),
        Some(b"DCTDecode" | b"DCT")
    );
    if jpeg {
        if colour_transform(&source, filters.len() - 1) {
            return Err(NO);
        }
        filters.pop();
        source.dict.set(
            "Filter",
            filters.into_iter().map(Object::Name).collect::<Vec<_>>(),
        );
    }
    let limit = MAX_SAMPLES + (1 << 20);
    let bytes = source.get_plain_content_with_limit(limit).map_err(|_| NO)?;
    if jpeg {
        if !matches!(space, Space::Gray | Space::Rgb) {
            return Err(NO);
        }
        return Ok(Samples {
            width,
            height,
            components,
            bits: 8,
            data: jpeg_samples(&bytes, width, height, components).ok_or(NO)?,
            jpeg: true,
        });
    }
    let bits = if is_stencil(doc, dict) {
        1
    } else {
        dimension(doc, dict, b"BitsPerComponent")?
    };
    if !matches!(bits, 1 | 2 | 4 | 8) {
        return Err(NO);
    }
    let mut samples = Samples {
        width,
        height,
        components,
        bits,
        data: bytes,
        jpeg: false,
    };
    let length = samples.stride() * height;
    // Less than the picture needs: nobody knows what a reader makes of it. What is too much
    // is not written again.
    if samples.data.len() < length {
        return Err(NO);
    }
    samples.data.truncate(length);
    Ok(samples)
}

/// Whether the parameters of the JPEG filter change how its colours are read.
fn colour_transform(source: &Stream, index: usize) -> bool {
    let params = match source.dict.get(b"DecodeParms") {
        Ok(Object::Array(list)) => list.get(index).and_then(|o| o.as_dict().ok()),
        Ok(Object::Dictionary(dict)) => Some(dict),
        _ => None,
    };
    params.is_some_and(|p| p.has(b"ColorTransform"))
}

/// The grey or RGB samples of a JPEG of the usual kind; its size has to be the one the picture
/// claims.
fn jpeg_samples(bytes: &[u8], width: usize, height: usize, components: usize) -> Option<Vec<u8>> {
    use zune_jpeg::zune_core::{
        bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions,
    };
    if jpeg_header(bytes)? != (width, height, components) {
        return None;
    }
    let space = if components == 1 {
        ColorSpace::Luma
    } else {
        ColorSpace::RGB
    };
    let options = DecoderOptions::default()
        .set_strict_mode(true)
        .jpeg_set_out_colorspace(space);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let data = decoder.decode().ok()?;
    (data.len() == width * height * components).then_some(data)
}

/// Width, height and components of a JPEG whose colours every reader takes the same way (grey or
/// YCbCr); `None` for other kinds.
fn jpeg_header(bytes: &[u8]) -> Option<(usize, usize, usize)> {
    let mut at = 2;
    let mut rgb = false;
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    loop {
        let (marker, body, end) = jpeg_segment(bytes, at)?;
        match marker {
            // Adobe: 1 is YCbCr.
            0xEE if body.starts_with(b"Adobe") => rgb = *body.get(11)? != 1,
            0xC0..=0xC2 => {
                let &[precision, h0, h1, w0, w1, components, ref rest @ ..] = body else {
                    return None;
                };
                let ids: Vec<u8> = rest.iter().step_by(3).copied().collect();
                let odd = components == 3 && (rgb || ids.starts_with(b"RGB"));
                if precision != 8 || !matches!(components, 1 | 3) || odd {
                    return None;
                }
                let side = |a, b| usize::from(u16::from_be_bytes([a, b]));
                return Some((side(w0, w1), side(h0, h1), usize::from(components)));
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xDA => return None,
            _ => {}
        }
        at = end;
    }
}

/// The marker at `at`, its data and where they end.
pub fn jpeg_segment(bytes: &[u8], mut at: usize) -> Option<(u8, &[u8], usize)> {
    while bytes.get(at..at + 2)? == [0xFF, 0xFF] {
        at += 1;
    }
    let &[0xFF, marker] = bytes.get(at..at + 2)? else {
        return None;
    };
    let &[a, b] = bytes.get(at + 2..at + 4)? else {
        return None;
    };
    let end = at + 2 + usize::from(u16::from_be_bytes([a, b]));
    Some((marker, bytes.get(at + 4..end)?, end))
}

/// The columns of every row of a picture that an area covers. `margin` pixels are added around.
fn covered(
    matrix: Matrix,
    (width, height): (usize, usize),
    area: &Rect,
    margin: f64,
) -> Result<Vec<(usize, std::ops::Range<usize>)>> {
    let inverse = matrix.inverse().ok_or(NO)?;
    let (w, h) = (width as f64, height as f64);
    let corners = area.corners().map(|p| {
        let (x, y) = inverse.apply(p);
        (x * w, (1.0 - y) * h)
    });
    if corners.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return Err(NO);
    }
    let bounds = Rect::of(&corners).ok_or(NO)?;
    // A corner on the border of two pixels does not reach into the next one.
    let low = |v: f64, max: f64| (v - margin + 1e-6).floor().clamp(0.0, max) as usize;
    let high = |v: f64, max: f64| (v + margin - 1e-6).ceil().clamp(0.0, max) as usize;
    Ok((low(bounds.y0, h)..high(bounds.y1, h))
        .filter_map(|row| {
            let band = (row as f64 - margin, row as f64 + 1.0 + margin);
            let (left, right) = within(&corners, band)?;
            let columns = low(left, w)..high(right, w);
            (!columns.is_empty()).then_some((row, columns))
        })
        .collect())
}

/// The left and right end of the part of a convex shape between two heights.
fn within(corners: &[Point; 4], (low, high): (f64, f64)) -> Option<(f64, f64)> {
    let mut xs = (f64::MAX, f64::MIN);
    let mut add = |x: f64| xs = (xs.0.min(x), xs.1.max(x));
    for i in 0..4 {
        let (p, q) = (corners[i], corners[(i + 1) % 4]);
        if (low..=high).contains(&p.1) {
            add(p.0);
        }
        for y in [low, high] {
            if (p.1 - y) * (q.1 - y) < 0.0 {
                add(p.0 + (q.0 - p.0) * (y - p.1) / (q.1 - p.1));
            }
        }
    }
    (xs.0 <= xs.1).then_some(xs)
}

/// The value the samples get: black, or "not painted" in a mask.
fn filling(doc: &Document, dict: &Dictionary, space: &Space, bits: usize) -> u16 {
    let turned = dict
        .get(b"Decode")
        .ok()
        .and_then(|o| numbers(doc, o))
        .is_some_and(|d| d.len() >= 2 && d[0] > d[1]);
    let full = ((1u32 << bits) - 1) as u16;
    match space {
        Space::Indexed(darkest) => (*darkest).min(full),
        _ if is_stencil(doc, dict) != turned => full,
        _ => 0,
    }
}

pub fn deflated(data: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .and_then(|()| encoder.finish())
        .map_err(|_| RasterReason::Limit)
}

/// The picture with its samples under the areas overwritten. Only what a picture needs is kept in
/// the dictionary: `/Alternates`, `/OPI`, `/Metadata` and the like may show or name what was there.
fn overwritten(
    doc: &Document,
    stream: &Stream,
    space: &Space,
    matrix: Matrix,
    areas: &[Rect],
) -> Result<Stream> {
    let mut samples = samples(doc, stream, space)?;
    let value = filling(doc, &stream.dict, space, samples.bits);
    let n = samples.components;
    for area in areas {
        for (row, columns) in covered(matrix, (samples.width, samples.height), area, 1.0)? {
            for sample in columns.start * n..columns.end * n {
                samples.set(row, sample, value);
            }
        }
    }
    let mut dict = Dictionary::new();
    for key in [
        &b"Type"[..],
        b"Subtype",
        b"Width",
        b"Height",
        b"ColorSpace",
        b"BitsPerComponent",
        b"Decode",
        b"ImageMask",
        b"Interpolate",
        b"Intent",
        b"Matte",
        b"OC",
    ] {
        if let Ok(value) = stream.dict.get(key) {
            dict.set(key, value.clone());
        }
    }
    let data = if samples.jpeg {
        let side = |v: usize| u16::try_from(v).map_err(|_| NO);
        let color = if n == 1 {
            jpeg_encoder::ColorType::Luma
        } else {
            jpeg_encoder::ColorType::Rgb
        };
        let mut out = Vec::new();
        jpeg_encoder::Encoder::new(&mut out, JPEG_QUALITY)
            .encode(
                &samples.data,
                side(samples.width)?,
                side(samples.height)?,
                color,
            )
            .map_err(|_| NO)?;
        dict.set("Filter", "DCTDecode");
        out
    } else {
        dict.set("Filter", "FlateDecode");
        deflated(&samples.data)?
    };
    let mut stream = Stream::new(dict, data);
    stream.allows_compression = false;
    Ok(stream)
}

/// Whether the samples under the areas are all the same (what [`overwritten`] leaves).
fn is_blank(
    doc: &Document,
    stream: &Stream,
    space: &Space,
    matrix: Matrix,
    areas: &[Rect],
) -> Result<bool> {
    let samples = samples(doc, stream, space)?;
    let n = samples.components;
    let mut ranges = vec![(u16::MAX, 0u16); n];
    for area in areas {
        for (row, columns) in covered(matrix, (samples.width, samples.height), area, 0.0)? {
            for sample in columns.start * n..columns.end * n {
                let value = samples.get(row, sample);
                let range = &mut ranges[sample % n];
                *range = (range.0.min(value), range.1.max(value));
            }
        }
    }
    let noise = if samples.jpeg { JPEG_NOISE } else { 0 };
    Ok(ranges
        .iter()
        .all(|(low, high)| high.saturating_sub(*low) <= noise))
}

/// The masks of a picture that are pictures themselves.
fn masks<'a>(doc: &'a Document, dict: &'a Dictionary) -> Result<Vec<(&'static str, &'a Stream)>> {
    let mut list = Vec::new();
    for key in ["SMask", "Mask"] {
        match get(doc, dict, key.as_bytes()) {
            Some(Object::Stream(mask)) => list.push((key, mask)),
            // None, or a range of colours.
            None | Some(Object::Array(_)) => {}
            Some(_) => return Err(NO),
        }
    }
    Ok(list)
}

fn mask_space(doc: &Document, mask: &Stream) -> Result<Space> {
    if is_stencil(doc, &mask.dict) {
        return Ok(Space::Gray);
    }
    let space = mask.dict.get(b"ColorSpace").map_err(|_| NO)?;
    Space::read(doc, space)
        .filter(|s| *s == Space::Gray)
        .ok_or(NO)
}

/// A changed picture: the masks have to be added first and set in `stream`.
pub struct NewPicture {
    pub stream: Stream,
    pub masks: Vec<(&'static str, Stream)>,
}

/// Overwrites a picture drawn with `matrix`. `space` is `None` when its colour space is not known.
pub fn redact(
    doc: &Document,
    stream: &Stream,
    space: Option<&Space>,
    matrix: Matrix,
    areas: &[Rect],
) -> Result<NewPicture> {
    let space = own_space(doc, stream, space)?;
    let mut new = overwritten(doc, stream, &space, matrix, areas)?;
    let mut list = Vec::new();
    for (key, mask) in masks(doc, &stream.dict)? {
        let space = mask_space(doc, mask)?;
        list.push((key, overwritten(doc, mask, &space, matrix, areas)?));
    }
    if let Some(mask) = get(doc, &stream.dict, b"Mask").filter(|m| m.as_array().is_ok()) {
        new.dict.set("Mask", mask.clone());
    }
    Ok(NewPicture {
        stream: new,
        masks: list,
    })
}

/// Whether nothing but one colour is under the areas, in the picture and its masks.
pub fn blank(
    doc: &Document,
    stream: &Stream,
    space: Option<&Space>,
    matrix: Matrix,
    areas: &[Rect],
) -> Result<bool> {
    let space = own_space(doc, stream, space)?;
    let mut all = is_blank(doc, stream, &space, matrix, areas)?;
    for (_, mask) in masks(doc, &stream.dict)? {
        all &= is_blank(doc, mask, &mask_space(doc, mask)?, matrix, areas)?;
    }
    Ok(all)
}

fn own_space(doc: &Document, stream: &Stream, space: Option<&Space>) -> Result<Space> {
    if is_stencil(doc, &stream.dict) {
        return Ok(Space::Gray);
    }
    match space {
        Some(Space::Other(_)) | None => Err(NO),
        Some(space) => Ok(space.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    fn picture(dict: Dictionary, data: Vec<u8>) -> Stream {
        Stream::new(dict, data)
    }

    #[test]
    fn samples_under_the_area_and_one_around_are_overwritten() {
        let doc = Document::new();
        // 10 x 10 pixels of 10 pt each; the area covers columns 3 and 4 of rows 2 and 3.
        let matrix = Matrix([100.0, 0.0, 0.0, 100.0, 0.0, 0.0]);
        let area = [Rect::new(30.5, 60.5, 49.5, 79.5)];
        for bits in [1usize, 2, 4, 8] {
            let stride = (10 * bits).div_ceil(8);
            let stream = picture(
                dictionary! { "Width" => 10, "Height" => 10, "BitsPerComponent" => bits as i64 },
                vec![0xFF; stride * 10],
            );
            let new = redact(&doc, &stream, Some(&Space::Gray), matrix, &area).unwrap();
            let after = samples(&doc, &new.stream, &Space::Gray).unwrap();
            let full = ((1u32 << bits) - 1) as u16;
            for row in 0..10 {
                for column in 0..10 {
                    let black = (1..=4).contains(&row) && (2..=5).contains(&column);
                    let expected = if black { 0 } else { full };
                    assert_eq!(after.get(row, column), expected, "{bits}: {row} {column}");
                }
            }
            assert!(blank(&doc, &new.stream, Some(&Space::Gray), matrix, &area).unwrap());
        }
    }

    #[test]
    fn a_turned_picture_is_hit_where_it_is_shown() {
        // Turned by 45 degrees: the middle of the picture is at (0, 50).
        let s = 50f64.sqrt() * 10.0;
        let matrix = Matrix([s, s, -s, s, 0.0, 50.0 - s]);
        let rows = covered(matrix, (100, 100), &Rect::new(-2.0, 48.0, 2.0, 52.0), 0.0).unwrap();
        assert!(
            rows.iter()
                .all(|(row, c)| { (45..55).contains(row) && c.start >= 45 && c.end <= 55 })
        );
        assert!(rows.iter().any(|(row, c)| *row == 50 && c.contains(&50)));
        assert!(covered(Matrix([0.0; 6]), (9, 9), &Rect::UNIT, 0.0).is_err());
    }
}
