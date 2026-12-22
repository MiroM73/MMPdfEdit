//! The pictures of the text flow (#193): which pictures of a page are worth exporting, how they
//! are encoded, where they go between the paragraphs and which ones are running logos. Pure
//! functions; the pictures are drawn by the PDF worker (`pdf/pdfium_pictures.rs`), the writers are
//! in `textflow_write.rs`.
//!
//! All coordinates are those of [`PageText`]: points, y down.

use std::collections::HashMap;
use std::sync::Arc;

use crate::pdf::PagePicture;
use crate::pdf::text::{PageText, TextRect};
use crate::textflow::{Line, Region};
use crate::textflow_order::reading_order;

/// A picture with a side under this is a rule or a bullet.
const MIN_SIDE: f32 = 4.0;
/// A picture with both sides under this is a bullet.
const MIN_BOTH: f32 = 14.0;
/// A picture that covers this much of the page is a scan or a background.
const PAGE_SHARE: f32 = 0.8;
/// A picture is a scan in parts or a box behind text when the letters cover this much of it ...
const TEXT_SHARE: f32 = 0.1;
/// ... or when this many letters have their centre in it.
const TEXT_LETTERS: usize = 40;
/// The outer share of the height of a page where a logo is a running one.
const ZONE: f32 = 0.12;
/// A running logo shows on at least this many pages.
const MIN_PAGES: usize = 3;
/// Two logos are at the same place when they differ by less than this (points).
const SAME_PLACE: f32 = 2.0;
/// All the pictures of a document together are at most this many bytes.
pub const MAX_TOTAL_BYTES: usize = 50 * 1024 * 1024;
/// JPEG quality of an opaque picture.
const JPEG_QUALITY: u8 = 85;
/// EMU (English Metric Units) in a point.
pub const EMU_PER_POINT: f32 = 12_700.0;

fn width(r: &TextRect) -> f32 {
    r.x1 - r.x0
}

fn height(r: &TextRect) -> f32 {
    r.y1 - r.y0
}

/// The pictures that pass the rules that need no text: not a rule or a bullet, not outside the
/// page, not (nearly) the whole page. Indices into `boxes`.
pub fn size_filter(boxes: &[TextRect], page: (f32, f32)) -> Vec<usize> {
    let area = (page.0 * page.1).max(1.0);
    let sheet = TextRect {
        x0: 0.0,
        y0: 0.0,
        x1: page.0,
        y1: page.1,
    };
    boxes
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            let (w, h) = (width(b), height(b));
            let inside = overlap(b, &sheet);
            w >= MIN_SIDE
                && h >= MIN_SIDE
                && (w >= MIN_BOTH || h >= MIN_BOTH)
                && inside > 0.0
                && inside < PAGE_SHARE * area
        })
        .map(|(i, _)| i)
        .collect()
}

/// The area of the overlap of two rectangles.
fn overlap(a: &TextRect, b: &TextRect) -> f32 {
    let w = a.x1.min(b.x1) - a.x0.max(b.x0);
    let h = a.y1.min(b.y1) - a.y0.max(b.y0);
    w.max(0.0) * h.max(0.0)
}

/// Which of the pictures `boxes` are worth exporting: those that pass [`size_filter`] and that
/// have no text over them (a scan in parts, a coloured box behind text: its words are exported
/// as text anyway). Indices into `boxes`.
pub fn wanted(boxes: &[TextRect], text: &PageText, page: (f32, f32)) -> Vec<usize> {
    size_filter(boxes, page)
        .into_iter()
        .filter(|&i| {
            let b = &boxes[i];
            let mut covered = 0.0;
            let mut letters = 0usize;
            for c in text.chars.iter().filter(|c| !c.ch.is_whitespace()) {
                if c.rect.is_empty() {
                    continue;
                }
                covered += overlap(&c.rect, b);
                let (cx, cy) = ((c.rect.x0 + c.rect.x1) / 2.0, (c.rect.y0 + c.rect.y1) / 2.0);
                if cx >= b.x0 && cx <= b.x1 && cy >= b.y0 && cy <= b.y1 {
                    letters += 1;
                }
            }
            covered < TEXT_SHARE * width(b) * height(b) && letters < TEXT_LETTERS
        })
        .collect()
}

/// How a picture is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureFormat {
    Png,
    Jpeg,
}

impl PictureFormat {
    pub fn extension(self) -> &'static str {
        match self {
            PictureFormat::Png => "png",
            PictureFormat::Jpeg => "jpeg",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            PictureFormat::Png => "image/png",
            PictureFormat::Jpeg => "image/jpeg",
        }
    }
}

/// A picture of the flow as the writers take it: the encoded bytes and the size it has on the
/// page (whole EMU, so the flow stays comparable).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowPicture {
    pub data: Arc<[u8]>,
    pub format: PictureFormat,
    pub width_px: u32,
    pub height_px: u32,
    pub width_emu: i64,
    pub height_emu: i64,
}

/// A picture of a page, encoded, with its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedPicture {
    /// Where it is on the page, in tenths of a point (the flow stays `Eq`).
    pub rect: [i32; 4],
    pub data: Vec<u8>,
    pub format: PictureFormat,
    pub width_px: u32,
    pub height_px: u32,
}

impl EncodedPicture {
    pub fn rect(&self) -> TextRect {
        let [x0, y0, x1, y1] = self.rect.map(|v| v as f32 / 10.0);
        TextRect { x0, y0, x1, y1 }
    }
}

/// PNG, and for an opaque picture also JPEG when that is under two thirds of the PNG.
pub fn encode(picture: &PagePicture) -> Option<(Vec<u8>, PictureFormat)> {
    let (w, h) = (picture.width, picture.height);
    if w == 0 || h == 0 || picture.rgba.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, w, h);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let rgb: Vec<u8>;
        let data = if picture.opaque {
            encoder.set_color(png::ColorType::Rgb);
            rgb = rgb_of(&picture.rgba);
            &rgb
        } else {
            encoder.set_color(png::ColorType::Rgba);
            &picture.rgba
        };
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(data).ok()?;
        writer.finish().ok()?;
    }
    if picture.opaque
        && let (Ok(jw), Ok(jh)) = (u16::try_from(w), u16::try_from(h))
    {
        let mut jpeg = Vec::new();
        let encoder = jpeg_encoder::Encoder::new(&mut jpeg, JPEG_QUALITY);
        let done = encoder
            .encode(&rgb_of(&picture.rgba), jw, jh, jpeg_encoder::ColorType::Rgb)
            .is_ok();
        if done && 3 * jpeg.len() < 2 * png_bytes.len() {
            return Some((jpeg, PictureFormat::Jpeg));
        }
    }
    Some((png_bytes, PictureFormat::Png))
}

fn rgb_of(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect()
}

/// Encodes the pictures of a page; `room` is how many bytes the document may still take.
/// Gives the encoded pictures and how many did not fit (they are left out and counted).
pub fn encode_page(pictures: &[PagePicture], room: usize) -> (Vec<EncodedPicture>, usize) {
    let mut out = Vec::new();
    let (mut used, mut left_out) = (0usize, 0usize);
    for picture in pictures {
        let Some((data, format)) = encode(picture) else {
            continue;
        };
        if used + data.len() > room {
            left_out += 1;
            continue;
        }
        used += data.len();
        let r = picture.rect;
        out.push(EncodedPicture {
            rect: [r.x0, r.y0, r.x1, r.y1].map(|v| (v * 10.0).round() as i32),
            data,
            format,
            width_px: picture.width,
            height_px: picture.height,
        });
    }
    (out, left_out)
}

/// A picture of a page waiting in the builder: its box and the index of its bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    pub rect: TextRect,
    /// Index into the builder's list of distinct encoded pictures.
    pub media: usize,
}

/// The pictures that are the same logo or letterhead on a page after page: the same picture, at
/// the same place (2 pt), in the outer 12 % of the height, on three pages or more. One list of
/// flags per page.
pub(crate) fn running_pictures(
    pages: &[Vec<Placed>],
    sizes: &[Option<(f32, f32)>],
) -> Vec<Vec<bool>> {
    let in_zone = |p: &Placed, size: Option<(f32, f32)>| {
        size.is_some_and(|(_, h)| p.rect.y1 <= ZONE * h || p.rect.y0 >= (1.0 - ZONE) * h)
    };
    let mut flags: Vec<Vec<bool>> = pages.iter().map(|p| vec![false; p.len()]).collect();
    for (pi, page) in pages.iter().enumerate() {
        for (i, p) in page.iter().enumerate() {
            if !in_zone(p, sizes.get(pi).copied().flatten()) {
                continue;
            }
            let same = |q: &Placed| {
                q.media == p.media
                    && (q.rect.x0 - p.rect.x0).abs() < SAME_PLACE
                    && (q.rect.y0 - p.rect.y0).abs() < SAME_PLACE
                    && (q.rect.x1 - p.rect.x1).abs() < SAME_PLACE
                    && (q.rect.y1 - p.rect.y1).abs() < SAME_PLACE
            };
            let pages_with = pages.iter().filter(|other| other.iter().any(same)).count();
            flags[pi][i] = pages_with >= MIN_PAGES;
        }
    }
    flags
}

/// One distinct encoded picture of the document.
#[derive(Clone, Debug)]
pub(crate) struct Media {
    pub data: Arc<[u8]>,
    pub format: PictureFormat,
    pub width_px: u32,
    pub height_px: u32,
}

/// The pictures of the pages the builder has seen: the distinct bytes once, and for every page the
/// places where they are.
#[derive(Default)]
pub(crate) struct Store {
    media: Vec<Media>,
    index: HashMap<Arc<[u8]>, usize>,
    pages: Vec<Vec<Placed>>,
}

impl Store {
    /// A page without pictures (yet); the next [`Store::add`] belongs to the page started last.
    pub fn start_page(&mut self) {
        self.pages.push(Vec::new());
    }

    pub fn add(&mut self, picture: EncodedPicture) {
        let rect = picture.rect();
        let EncodedPicture {
            data,
            format,
            width_px,
            height_px,
            ..
        } = picture;
        let data: Arc<[u8]> = data.into();
        let media = match self.index.get(&data) {
            Some(&i) => i,
            None => {
                self.media.push(Media {
                    data: data.clone(),
                    format,
                    width_px,
                    height_px,
                });
                self.index.insert(data, self.media.len() - 1);
                self.media.len() - 1
            }
        };
        if let Some(page) = self.pages.last_mut() {
            page.push(Placed { rect, media });
        }
    }

    /// Drops the running logos (see [`running_pictures`]).
    pub fn drop_running(&mut self, sizes: &[Option<(f32, f32)>]) {
        let flags = running_pictures(&self.pages, sizes);
        for (page, flags) in self.pages.iter_mut().zip(flags) {
            let mut flags = flags.into_iter();
            page.retain(|_| !flags.next().unwrap_or(false));
        }
    }

    pub fn into_parts(self) -> (Vec<Media>, Vec<Vec<Placed>>) {
        (self.media, self.pages)
    }
}

/// The index of the picture `placed` in `pictures`, which it is added to when it is not there:
/// the same bytes at the same size are one picture.
pub(crate) fn flow_picture(
    media: &[Media],
    placed: &Placed,
    pictures: &mut Vec<FlowPicture>,
) -> usize {
    let m = &media[placed.media];
    let emu = |v: f32| (v.max(1.0) * EMU_PER_POINT).round() as i64;
    let (width_emu, height_emu) = (emu(width(&placed.rect)), emu(height(&placed.rect)));
    let same = |p: &FlowPicture| {
        Arc::ptr_eq(&p.data, &m.data) && p.width_emu == width_emu && p.height_emu == height_emu
    };
    if let Some(at) = pictures.iter().position(same) {
        return at;
    }
    pictures.push(FlowPicture {
        data: m.data.clone(),
        format: m.format,
        width_px: m.width_px,
        height_px: m.height_px,
        width_emu,
        height_emu,
    });
    pictures.len() - 1
}

/// One piece of a page in reading order: a region of text, or a picture (an index into the
/// boxes given to [`arrange`]).
pub(crate) enum Piece {
    Region(Region),
    Picture(usize),
}

/// The text of a page in reading order with its pictures between the paragraphs. Without
/// pictures this is exactly `reading_order`.
pub(crate) fn arrange(lines: Vec<Line>, boxes: &[TextRect]) -> Vec<Piece> {
    arrange_ids(lines, boxes, (0..boxes.len()).collect())
}

fn by_position(boxes: &[TextRect], ids: &mut [usize]) {
    ids.sort_by(|a, b| {
        boxes[*a]
            .y0
            .total_cmp(&boxes[*b].y0)
            .then(boxes[*a].x0.total_cmp(&boxes[*b].x0))
    });
}

fn arrange_ids(lines: Vec<Line>, boxes: &[TextRect], mut ids: Vec<usize>) -> Vec<Piece> {
    by_position(boxes, &mut ids);
    if lines.is_empty() {
        return ids.into_iter().map(Piece::Picture).collect();
    }
    if ids.is_empty() {
        return reading_order(lines)
            .into_iter()
            .map(Piece::Region)
            .collect();
    }
    let regions = reading_order(lines.clone());
    // A picture between columns that have text above or below it: the page is divided at its
    // centre and both halves are ordered on their own.
    for (k, &id) in ids.iter().enumerate() {
        if columns_around(&regions, &boxes[id]) {
            let cut = (boxes[id].y0 + boxes[id].y1) / 2.0;
            let (above, below): (Vec<Line>, Vec<Line>) =
                lines.into_iter().partition(|l| l.centre_y() < cut);
            let (ids_above, ids_below): (Vec<usize>, Vec<usize>) = ids
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != k)
                .map(|(_, &i)| i)
                .partition(|&i| (boxes[i].y0 + boxes[i].y1) / 2.0 < cut);
            let mut out = arrange_ids(above, boxes, ids_above);
            out.push(Piece::Picture(id));
            out.extend(arrange_ids(below, boxes, ids_below));
            return out;
        }
    }
    let mut pieces: Vec<Piece> = regions.into_iter().map(Piece::Region).collect();
    for id in ids {
        place(&mut pieces, boxes, id);
    }
    pieces
}

/// The horizontal extent of a region.
fn extent(region: &Region) -> (f32, f32) {
    let x0 = region.iter().map(|l| l.rect.x0).fold(f32::MAX, f32::min);
    let x1 = region.iter().map(|l| l.rect.x1).fold(f32::MIN, f32::max);
    (x0, x1)
}

/// How far a region and a picture overlap horizontally.
fn across(region: &Region, b: &TextRect) -> f32 {
    let (x0, x1) = extent(region);
    (x1.min(b.x1) - x0.max(b.x0)).max(0.0)
}

/// The picture lies over two or more columns that stand side by side, and no text is beside it.
fn columns_around(regions: &[Region], b: &TextRect) -> bool {
    let beside = regions
        .iter()
        .flatten()
        .any(|l| l.centre_y() >= b.y0 && l.centre_y() <= b.y1);
    if beside {
        return false;
    }
    let over: Vec<(f32, f32)> = regions
        .iter()
        .filter(|r| !r.is_empty() && across(r, b) > 0.0)
        .map(extent)
        .collect();
    over.iter()
        .any(|a| over.iter().any(|c| a.1 <= c.0 + 0.5 && a.0 < c.0))
}

/// Puts a picture into the list: into the region it overlaps most (cut at the centre of the
/// picture), or after the last piece that starts above it.
fn place(pieces: &mut Vec<Piece>, boxes: &[TextRect], id: usize) {
    let b = &boxes[id];
    let cy = (b.y0 + b.y1) / 2.0;
    let best = pieces
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match p {
            Piece::Region(r) if !r.is_empty() => {
                let over = across(r, b);
                let near = r
                    .iter()
                    .map(|l| (l.centre_y() - cy).abs())
                    .fold(f32::MAX, f32::min);
                (over > 0.0).then_some((i, over, near))
            }
            _ => None,
        })
        .max_by(|a, c| a.1.total_cmp(&c.1).then(c.2.total_cmp(&a.2)))
        .map(|(i, ..)| i);
    match best {
        Some(i) => {
            let Piece::Region(region) = pieces.remove(i) else {
                return;
            };
            let (top, bottom): (Vec<Line>, Vec<Line>) =
                region.into_iter().partition(|l| l.centre_y() < cy);
            let mut at = i;
            if !top.is_empty() {
                pieces.insert(at, Piece::Region(top));
                at += 1;
            }
            // Nothing of the region is below it: the pictures above it that were put after the
            // region come first.
            if bottom.is_empty() {
                while matches!(pieces.get(at), Some(Piece::Picture(j)) if boxes[*j].y0 <= b.y0) {
                    at += 1;
                }
            }
            pieces.insert(at, Piece::Picture(id));
            if !bottom.is_empty() {
                pieces.insert(at + 1, Piece::Region(bottom));
            }
        }
        None => {
            let start = |p: &Piece| match p {
                Piece::Region(r) => r.first().map_or(f32::MAX, |l| l.rect.y0),
                Piece::Picture(j) => boxes[*j].y0,
            };
            let at = pieces
                .iter()
                .rposition(|p| start(p) <= b.y0)
                .map_or(0, |i| i + 1);
            pieces.insert(at, Piece::Picture(id));
        }
    }
}

#[cfg(test)]
#[path = "textflow_pictures_tests.rs"]
mod tests;
