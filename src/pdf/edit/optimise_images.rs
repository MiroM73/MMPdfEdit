//! The pictures of Optimise (#120). Only pictures that a page draws (directly or through forms)
//! are changed: their size on the page is what tells how many dpi they have. A picture that an
//! annotation, a pattern, a Type 3 font or a soft mask uses is left alone, and so is everything
//! that is not decoded exactly. A new picture is taken only when it is clearly smaller.

use crate::pdf::stream_filters::{self, Plain};
use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::sync::atomic::Ordering;

use fax::{
    Color, VecWriter,
    decoder::{decode_g4, pels},
    encoder::Encoder as FaxEncoder,
};
use flate2::{Compression, write::ZlibEncoder};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::optimise::{Options, Progress};
use super::pages::inherited_raw;
use super::redact::decode::{run, steps};
use super::redact::images::{Space, dimension, is_stencil, jpeg_samples};
use crate::pdf::edit_parse::{get, number, numbers, operations, resolve};

/// The most samples of a picture that is decoded.
const MAX_SAMPLES: usize = 300_000_000;
/// How deep forms are followed.
const MAX_DEPTH: usize = 16;
/// How many forms one page may draw (forms that draw each other many times multiply).
const MAX_FORMS: usize = 10_000;
/// How much unpacked content of a page is held at a time: its own and that of the forms it is
/// inside of.
const MAX_CONTENT: usize = 64 << 20;
/// How much content is unpacked for one page altogether, its forms included.
const MAX_PAGE_WORK: usize = 512 << 20;
/// How many graphics states may be saved inside each other (PDF readers stop far below).
const MAX_SAVED: usize = 100_000;
/// A picture is made smaller only when it has this much more than the dpi asked for.
const SLACK: f64 = 1.2;

/// The largest size (in points) a picture is drawn at, width and height.
type Sizes = HashMap<ObjectId, (f64, f64)>;

/// `[a b c d]` of a matrix (the move does not matter for a size).
type Matrix = [f64; 4];

fn concat(m: Matrix, ctm: Matrix) -> Matrix {
    [
        m[0] * ctm[0] + m[1] * ctm[2],
        m[0] * ctm[1] + m[1] * ctm[3],
        m[2] * ctm[0] + m[3] * ctm[2],
        m[2] * ctm[1] + m[3] * ctm[3],
    ]
}

struct Walk<'a> {
    doc: &'a Document,
    sizes: Sizes,
    unit: f64,
    forms: usize,
    /// How much more content the page may unpack.
    work: usize,
}

impl Walk<'_> {
    /// `false`: the content cannot be read. `left`: how much more content may be unpacked.
    fn content(
        &mut self,
        data: &[u8],
        resources: &Dictionary,
        ctm: Matrix,
        depth: usize,
        left: usize,
    ) -> bool {
        let doc = self.doc;
        let xobjects = get(doc, resources, b"XObject").and_then(|o| o.as_dict().ok());
        let (mut ctm, mut saved) = (ctm, Vec::new());
        for op in operations(data) {
            // (What was noted before does not matter: nothing of an unread page is made smaller.)
            let Ok(op) = op else {
                return false;
            };
            match op.operator.as_str() {
                "q" => {
                    if saved.len() >= MAX_SAVED {
                        return false;
                    }
                    saved.push(ctm);
                }
                "Q" => ctm = saved.pop().unwrap_or(ctm),
                "cm" => {
                    let v: Vec<f64> = op
                        .operands
                        .iter()
                        .filter_map(|o| number(doc, o))
                        .map(f64::from)
                        .collect();
                    if let [a, b, c, d, _, _] = v[..] {
                        ctm = concat([a, b, c, d], ctm);
                    }
                }
                "Do" => {
                    let Some(id) = op
                        .operands
                        .first()
                        .and_then(|o| o.as_name().ok())
                        .and_then(|name| xobjects?.get(name).ok()?.as_reference().ok())
                    else {
                        continue;
                    };
                    let Ok(Object::Stream(stream)) = doc.get_object(id) else {
                        continue;
                    };
                    match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                        Ok(b"Image") => {
                            let size = self.sizes.entry(id).or_default();
                            size.0 = size.0.max(ctm[0].hypot(ctm[1]) * self.unit);
                            size.1 = size.1.max(ctm[2].hypot(ctm[3]) * self.unit);
                        }
                        Ok(b"Form") => {
                            self.forms += 1;
                            if depth >= MAX_DEPTH || self.forms > MAX_FORMS {
                                return false;
                            }
                            let matrix = get(doc, &stream.dict, b"Matrix")
                                .and_then(|o| numbers(doc, o))
                                .filter(|m| m.len() == 6)
                                .map_or([1.0, 0.0, 0.0, 1.0], |m| {
                                    [m[0].into(), m[1].into(), m[2].into(), m[3].into()]
                                });
                            let own = get(doc, &stream.dict, b"Resources")
                                .and_then(|o| o.as_dict().ok())
                                .unwrap_or(resources);
                            let lookup = |id| doc.objects.get(&id);
                            match stream_filters::plain(stream, &lookup, left) {
                                Plain::Read(data) => {
                                    let left = left.saturating_sub(data.len());
                                    let ctm = concat(matrix, ctm);
                                    let Some(work) = self.work.checked_sub(data.len()) else {
                                        return false;
                                    };
                                    self.work = work;
                                    if !self.content(&data, own, ctm, depth + 1, left) {
                                        return false;
                                    }
                                }
                                Plain::TooLarge | Plain::Unreadable => return false,
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        true
    }
}

/// Every object that `from` reaches, not upwards in the tree.
fn reach(doc: &Document, from: &Object, seen: &mut HashSet<ObjectId>) {
    let mut queue = vec![from];
    while let Some(object) = queue.pop() {
        match object {
            Object::Reference(id) => {
                if seen.insert(*id)
                    && let Ok(object) = doc.get_object(*id)
                {
                    queue.push(object);
                }
            }
            Object::Array(list) => queue.extend(list),
            Object::Dictionary(dict) => queue.extend(upward_free(dict)),
            Object::Stream(stream) => queue.extend(upward_free(&stream.dict)),
            _ => {}
        }
    }
}

fn upward_free(dict: &Dictionary) -> impl Iterator<Item = &Object> {
    dict.iter()
        .filter(|(key, _)| !matches!(key.as_slice(), b"Parent" | b"P"))
        .map(|(_, value)| value)
}

/// Pictures used where their size is not the size on a page.
fn pinned(doc: &Document) -> HashSet<ObjectId> {
    let mut seen = HashSet::new();
    for object in doc.objects.values() {
        let dict = match object {
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        if let Ok(appearance) = dict.get(b"AP") {
            reach(doc, appearance, &mut seen);
        }
        let type3 = matches!(dict.get(b"Subtype").and_then(Object::as_name), Ok(b"Type3"));
        if dict.has(b"PatternType") || type3 {
            reach(doc, object, &mut seen);
        }
        // The group of a soft mask of a graphics state.
        if let Some(mask) = get(doc, dict, b"SMask").and_then(|o| o.as_dict().ok())
            && let Ok(group) = mask.get(b"G")
        {
            reach(doc, group, &mut seen);
        }
    }
    seen
}

/// The content of a page, unpacked; `None` when a part of it cannot be, or it is over `limit`.
/// (lopdf's own would hand out a stream it cannot unpack as it is packed.)
fn page_content(doc: &Document, page: ObjectId, limit: usize) -> Option<Vec<u8>> {
    let lookup = |id| doc.objects.get(&id);
    let mut content = Vec::new();
    for id in doc.get_page_contents(page) {
        let Ok(Object::Stream(stream)) = doc.get_object(id) else {
            continue;
        };
        let left = limit.checked_sub(content.len())?;
        let Plain::Read(data) = stream_filters::plain(stream, &lookup, left) else {
            return None;
        };
        content.extend_from_slice(&data);
        content.push(b'\n');
    }
    Some(content)
}

/// The pictures pages draw and how large.
fn placed(doc: &Document) -> Sizes {
    let mut walk = Walk {
        doc,
        sizes: Sizes::new(),
        unit: 1.0,
        forms: 0,
        work: 0,
    };
    let mut unread = HashSet::new();
    for page in doc.get_pages().into_values() {
        let Ok(dict) = doc.get_dictionary(page) else {
            continue;
        };
        let empty = Dictionary::new();
        let resources = inherited_raw(doc, dict, b"Resources");
        let resources_dict = resources
            .as_ref()
            .and_then(|o| resolve(doc, o)?.as_dict().ok())
            .unwrap_or(&empty);
        walk.unit = get(doc, dict, b"UserUnit")
            .and_then(|o| number(doc, o))
            .map_or(1.0, |u| f64::from(u).max(1.0));
        walk.forms = 0;
        let read = page_content(doc, page, MAX_CONTENT).is_some_and(|data| {
            walk.work = MAX_PAGE_WORK.saturating_sub(data.len());
            let left = MAX_CONTENT.saturating_sub(data.len());
            walk.content(&data, resources_dict, [1.0, 0.0, 0.0, 1.0], 0, left)
        });
        // What the rest of the page draws is not known: nothing of it is made smaller.
        if !read && let Some(resources) = &resources {
            reach(doc, resources, &mut unread);
        }
    }
    let mut sizes = walk.sizes;
    let pinned = pinned(doc);
    sizes.retain(|id, _| !pinned.contains(id) && !unread.contains(id));
    sizes
}

/// Makes the pictures smaller. `false`: cancelled.
pub(super) fn recompress(doc: &mut Document, options: &Options, progress: &Progress) -> bool {
    let sizes = placed(doc);
    let mut ids: Vec<ObjectId> = sizes.keys().copied().collect();
    ids.sort_unstable();
    progress.total.store(ids.len(), Ordering::Relaxed);
    for id in ids {
        if progress.cancelled() {
            return false;
        }
        let new = match doc.get_object(id) {
            Ok(Object::Stream(stream)) => smaller(doc, stream, sizes[&id], options),
            _ => None,
        };
        if let Some(new) = new {
            doc.objects.insert(id, Object::Stream(new));
        }
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    true
}

struct Picture {
    width: usize,
    height: usize,
    components: usize,
    bits: usize,
    data: Vec<u8>,
    jpeg: bool,
}

/// The samples of a picture that can be changed; `None` leaves it as it is.
fn read(doc: &Document, stream: &Stream) -> Option<Picture> {
    let dict = &stream.dict;
    // Data in another file, a colour key (averaged samples fall out of its range), a mask inside
    // the JPEG 2000 data.
    if dict.has(b"F")
        || matches!(get(doc, dict, b"Mask"), Some(Object::Array(_)))
        || dict.has(b"SMaskInData")
    {
        return None;
    }
    // A mask with a matte colour must have the size of its picture.
    if let Some(Object::Stream(mask)) = get(doc, dict, b"SMask")
        && mask.dict.has(b"Matte")
    {
        return None;
    }
    let stencil = is_stencil(doc, dict);
    let space = if stencil {
        Space::Gray
    } else {
        let object = dict.get(b"ColorSpace").ok()?;
        let lab = resolve(doc, object)
            .and_then(|o| o.as_array().ok())
            .and_then(|a| a.first()?.as_name().ok())
            .is_some_and(|n| n == b"Lab");
        match Space::read(doc, object)? {
            space @ (Space::Gray | Space::Rgb) if !lab => space,
            _ => return None,
        }
    };
    let width = dimension(doc, dict, b"Width").ok()?;
    let height = dimension(doc, dict, b"Height").ok()?;
    let components = space.components();
    if width.checked_mul(height)?.checked_mul(components)? > MAX_SAMPLES {
        return None;
    }
    let mut filters = steps(doc, dict)?;
    let last = filters.pop_if(|step| step.is_jpeg());
    let jpeg = last.is_some();
    if last.is_some_and(|step| step.has_effect()) {
        return None;
    }
    let bytes = run(&filters, &stream.content, MAX_SAMPLES + (1 << 20))?;
    let bits = if stencil {
        1
    } else if jpeg {
        8
    } else {
        dimension(doc, dict, b"BitsPerComponent").ok()?
    };
    let mut data = if jpeg {
        jpeg_samples(&bytes, width, height, components)?
    } else {
        bytes
    };
    if !(bits == 8 || bits == 1 && components == 1 && !jpeg) {
        return None;
    }
    let length = (width * components * bits).div_ceil(8) * height;
    if data.len() < length {
        return None;
    }
    data.truncate(length);
    Some(Picture {
        width,
        height,
        components,
        bits,
        data,
        jpeg,
    })
}

/// The new size in pixels for a picture drawn at `points` that may have `dpi` at most; `None`:
/// it keeps its size.
fn target(picture: &Picture, points: (f64, f64), dpi: u32) -> Option<(usize, usize)> {
    if dpi == 0 || points.0 <= 0.0 || points.1 <= 0.0 {
        return None;
    }
    // The direction with the fewer pixels per inch decides: neither falls below what was asked.
    let has = (picture.width as f64 / points.0).min(picture.height as f64 / points.1) * 72.0;
    let asked = f64::from(dpi);
    if has <= asked * SLACK {
        return None;
    }
    let side = |n: usize| ((n as f64 * asked / has).round() as usize).clamp(1, n);
    Some((side(picture.width), side(picture.height)))
}

/// The samples of every box of the source that becomes one pixel: from `i * from / to` to the
/// next, at least one.
fn boxes(from: usize, to: usize) -> impl Fn(usize) -> std::ops::Range<usize> {
    move |i| {
        let start = i * from / to;
        start..((i + 1) * from / to).max(start + 1)
    }
}

/// Makes a picture smaller by averaging. A 1 bit picture stays 1 bit, and thin strokes must
/// not vanish: a box becomes ink when its ink samples are as many as its longer side (a line one
/// sample wide across it), `ink` being the value that is dark.
fn resample(picture: Picture, (width, height): (usize, usize), ink: u8) -> Picture {
    let n = picture.components;
    let columns = boxes(picture.width, width);
    let rows = boxes(picture.height, height);
    let stride = (picture.width * n * picture.bits).div_ceil(8);
    let new_stride = (width * n * picture.bits).div_ceil(8);
    let mut data = vec![0u8; new_stride * height];
    let one_bit = picture.bits == 1;
    for y in 0..height {
        for x in 0..width {
            for part in 0..n {
                let (mut sum, mut count) = (0u64, 0u64);
                let side = rows(y).len().max(columns(x).len()) as u64;
                for row in rows(y) {
                    for column in columns(x) {
                        let at = row * stride;
                        sum += u64::from(if one_bit {
                            (picture.data[at + column / 8] >> (7 - column % 8)) & 1
                        } else {
                            picture.data[at + column * n + part]
                        });
                        count += 1;
                    }
                }
                if !one_bit {
                    data[y * new_stride + x * n + part] = ((sum + count / 2) / count) as u8;
                } else {
                    let dark = if ink == 1 { sum } else { count - sum };
                    if (dark * side >= count) == (ink == 1) {
                        data[y * new_stride + x / 8] |= 0x80 >> (x % 8);
                    }
                }
            }
        }
    }
    Picture {
        width,
        height,
        data,
        ..picture
    }
}

fn flate(data: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(data).ok()?;
    encoder.finish().ok()
}

fn jpeg(picture: &Picture, quality: u8) -> Option<Vec<u8>> {
    let side = |v: usize| u16::try_from(v).ok();
    let color = if picture.components == 1 {
        jpeg_encoder::ColorType::Luma
    } else {
        jpeg_encoder::ColorType::Rgb
    };
    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
    encoder.set_optimized_huffman_tables(true);
    encoder
        .encode(
            &picture.data,
            side(picture.width)?,
            side(picture.height)?,
            color,
        )
        .ok()?;
    Some(out)
}

/// CCITT Group 4. A set bit is white for the coder (`/BlackIs1` false), so what the filter gives
/// back are the samples as they were.
fn ccitt(picture: &Picture) -> Option<Vec<u8>> {
    let width = u16::try_from(picture.width).ok()?;
    let stride = picture.width.div_ceil(8);
    let mut encoder = FaxEncoder::new(VecWriter::new());
    for row in picture.data.chunks_exact(stride) {
        let pels = (0..picture.width).map(|x| {
            if row[x / 8] & (0x80 >> (x % 8)) != 0 {
                Color::White
            } else {
                Color::Black
            }
        });
        encoder.encode_line(pels, width).ok()?;
    }
    let coded = encoder.finish().ok()?.finish();
    // Read back before it replaces anything: a wrong page would not be noticed until the
    // original is gone.
    same_after_decoding(&coded, picture, width).then_some(coded)
}

/// Whether the decoder gives the rows of `picture` back, bit for bit (the padding aside).
fn same_after_decoding(coded: &[u8], picture: &Picture, width: u16) -> bool {
    let Ok(height) = u16::try_from(picture.height) else {
        return false;
    };
    let stride = picture.width.div_ceil(8);
    let mut rows = picture.data.chunks_exact(stride);
    let mut same = true;
    let done = decode_g4(coded.iter().copied(), width, Some(height), |line| {
        let Some(row) = rows.next() else {
            same = false;
            return;
        };
        same &= pels(line, width).enumerate().all(|(x, color)| {
            let set = row[x / 8] & (0x80 >> (x % 8)) != 0;
            set == (color == Color::White)
        });
    });
    done.is_some() && same && rows.next().is_none()
}

/// The picture of `stream` made smaller, or `None` when it stays as it is.
fn smaller(
    doc: &Document,
    stream: &Stream,
    points: (f64, f64),
    options: &Options,
) -> Option<Stream> {
    let picture = read(doc, stream)?;
    let stencil = is_stencil(doc, &stream.dict);
    let dpi = match (picture.bits, picture.components) {
        // A stencil is painted with the current colour: its edges are not averaged.
        (1, _) if stencil => 0,
        (1, _) => options.mono_dpi,
        (_, 1) => options.grey_dpi,
        _ => options.colour_dpi,
    };
    let size = target(&picture, points, dpi);
    let resampled = size.is_some();
    let was_jpeg = picture.jpeg;
    // The dark sample of a 1 bit picture: 0, unless `/Decode` turns it round.
    let ink = get(doc, &stream.dict, b"Decode")
        .and_then(|o| numbers(doc, o))
        .is_some_and(|d| d.len() == 2 && d[0] > d[1]);
    let picture = match size {
        Some(size) => resample(picture, size, u8::from(ink)),
        None => picture,
    };
    let lossy = options.jpeg_quality > 0;
    let mut parms = None;
    let (filter, data) = if picture.bits == 1 {
        let packed = flate(&picture.data)?;
        match options.ccitt.then(|| ccitt(&picture)).flatten() {
            Some(coded) if coded.len() < packed.len() => {
                parms = Some(dictionary! {
                    "K" => -1,
                    "Columns" => picture.width as i64,
                    "Rows" => picture.height as i64,
                });
                ("CCITTFaxDecode", coded)
            }
            _ => ("FlateDecode", packed),
        }
    } else if was_jpeg {
        // Encoding a JPEG again loses a little: without a new size only a clear gain counts.
        if !lossy {
            return None;
        }
        ("DCTDecode", jpeg(&picture, options.jpeg_quality)?)
    } else {
        let exact = flate(&picture.data)?;
        let coded = lossy
            .then(|| jpeg(&picture, options.jpeg_quality))
            .flatten();
        match coded {
            // Drawings and screenshots compress well as they are and suffer from JPEG.
            Some(coded) if coded.len() * 3 < exact.len() * 2 => ("DCTDecode", coded),
            _ => ("FlateDecode", exact),
        }
    };
    let limit = match (was_jpeg, resampled) {
        (true, false) => stream.content.len() * 4 / 5,
        _ => stream.content.len() * 19 / 20,
    };
    if data.len() >= limit {
        return None;
    }
    let mut dict = stream.dict.clone();
    for key in [&b"Filter"[..], b"DecodeParms", b"DL", b"Alternates"] {
        dict.remove(key);
    }
    dict.set("Width", picture.width as i64);
    dict.set("Height", picture.height as i64);
    if !stencil {
        dict.set("BitsPerComponent", picture.bits as i64);
    }
    dict.set("Filter", filter);
    if let Some(parms) = parms {
        dict.set("DecodeParms", parms);
    }
    let mut new = Stream::new(dict, data);
    new.allows_compression = false;
    Some(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mono(width: usize, height: usize, pixel: impl Fn(usize, usize) -> bool) -> Picture {
        let stride = width.div_ceil(8);
        let mut data = vec![0; stride * height];
        for y in 0..height {
            for x in 0..width {
                if pixel(x, y) {
                    data[y * stride + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        Picture {
            width,
            height,
            components: 1,
            bits: 1,
            data,
            jpeg: false,
        }
    }

    #[test]
    fn group_4_gives_back_every_kind_of_row() {
        type Pixel = fn(usize, usize, usize) -> bool;
        let kinds: [(&str, Pixel); 7] = [
            ("white", |_, _, _| true),
            ("black", |_, _, _| false),
            ("alternating", |x, y, _| (x + y) % 2 == 0),
            ("first column", |x, _, _| x != 0),
            ("last column", |x, _, w| x + 1 != w),
            ("stripes", |_, y, _| y % 2 == 0),
            ("blocks", |x, y, _| (x * 7 + y * 13) % 29 > 3),
        ];
        for width in [1, 7, 8, 9, 64, 65, 1728, 2600, 6000] {
            for height in [1, 2, 17] {
                for (name, pixel) in kinds {
                    let picture = mono(width, height, |x, y| pixel(x, y, width));
                    assert!(ccitt(&picture).is_some(), "{name} {width} x {height}");
                }
            }
        }
    }

    #[test]
    fn a_line_one_sample_wide_survives_being_made_smaller() {
        // White paper (1) with a black line at an odd and an even column, and the same inverted.
        for column in [6, 7] {
            for ink in [0u8, 1] {
                let picture = mono(20, 4, |x, _| (x == column) == (ink == 1));
                let small = resample(picture, (10, 2), ink);
                let row = small.data[0];
                let found = (0..8).filter(|x| (row >> (7 - x)) & 1 == ink).count();
                assert_eq!(found, 1, "column {column}, ink {ink}: {row:08b}");
            }
        }
    }
}
