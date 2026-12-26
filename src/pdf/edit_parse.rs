//! Reading what a file already holds (#12, #13): inherited page boxes and the comment annotations of
//! other programs (and our own, written earlier). Pure: `lopdf` objects in, plain data out.

use super::attach::{self, Attachment, Icon};
use super::callout::Callout;
use super::redactmark::RedactMark;
use super::stamp::{Stamp, StampLook};
use super::stamp_ap;
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object};

use crate::pdf::annot::{
    Access, Annot, Border, FreeText, Markup, MarkupKind, Other, PADDING, PageGeometry, Rotation,
    StickyNote, UserRect,
};
use crate::pdf::shape::Shape;
use crate::pdf::shape_ap;
use crate::pdf::text::{TextDir, TextLine, TextRect};

/// How far the `/Parent` chain of a page is followed; a damaged file may contain a cycle.
const MAX_TREE_DEPTH: usize = 64;
/// The size of text for which a foreign annotation names none (0 = "automatic" in forms).
const DEFAULT_SIZE: f32 = 12.0;
/// A page without a usable `/MediaBox` is US Letter, as PDFium assumes.
const DEFAULT_MEDIA: UserRect = UserRect {
    x0: 0.0,
    y0: 0.0,
    x1: 612.0,
    y1: 792.0,
};

// Annotation flags (ISO 32000-1, table 165).
pub(crate) const HIDDEN: i64 = 2;
pub(crate) const NO_ROTATE: i64 = 16;
pub(crate) const NO_VIEW: i64 = 32;
pub(crate) const READ_ONLY: i64 = 64;
pub(crate) const LOCKED: i64 = 128;
pub(crate) const LOCKED_CONTENTS: i64 = 512;

/// The object itself, following references. `None` for a dangling one.
pub fn resolve<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Object> {
    doc.dereference(object).ok().map(|(_, o)| o)
}

pub(crate) fn get<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    resolve(doc, dict.get(key).ok()?).filter(|o| !matches!(o, Object::Null))
}

pub(crate) fn number(doc: &Document, object: &Object) -> Option<f32> {
    match resolve(doc, object)? {
        Object::Integer(v) => Some(*v as f32),
        Object::Real(v) => Some(*v as f32),
        _ => None,
    }
}

pub(crate) fn numbers(doc: &Document, object: &Object) -> Option<Vec<f32>> {
    let array = resolve(doc, object)?.as_array().ok()?;
    array.iter().map(|o| number(doc, o)).collect()
}

pub(crate) fn rectangle(doc: &Document, object: &Object) -> Option<UserRect> {
    match numbers(doc, object)?[..] {
        [a, b, c, d] => Some(UserRect::new(a, b, c, d)),
        _ => None,
    }
}

/// A value a page may inherit from the nodes of the page tree above it.
fn inherited<'a>(doc: &'a Document, page: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let mut node = page;
    for _ in 0..MAX_TREE_DEPTH {
        if let Some(value) = get(doc, node, key) {
            return Some(value);
        }
        node = get(doc, node, b"Parent")?.as_dict().ok()?;
    }
    None
}

/// The whole of a page (`/MediaBox`).
pub fn media_box(doc: &Document, page: &Dictionary) -> UserRect {
    inherited(doc, page, b"MediaBox")
        .and_then(|o| rectangle(doc, o))
        .filter(|r| r.width() > 0.0 && r.height() > 0.0)
        .unwrap_or(DEFAULT_MEDIA)
}

/// The visible part and the rotation of a page.
pub fn page_geometry(doc: &Document, page: &Dictionary) -> PageGeometry {
    let media = media_box(doc, page);
    let crop = inherited(doc, page, b"CropBox").and_then(|o| rectangle(doc, o));
    let rotate = inherited(doc, page, b"Rotate")
        .and_then(|o| number(doc, o))
        .map_or(Rotation::None, |d| Rotation::from_degrees(d as i64));
    PageGeometry::new(media, crop, rotate)
}

pub(crate) fn text(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<String> {
    lopdf::decode_text_string(get(doc, dict, key)?).ok()
}

/// A line break of a PDF string may be CR, LF or both.
pub(crate) fn unix_lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A colour array: grey, RGB or CMYK. An empty one means "no colour".
pub(crate) fn colour(values: &[f32]) -> Option<[u8; 3]> {
    match *values {
        [g] => Some([byte(g); 3]),
        [r, g, b] => Some([byte(r), byte(g), byte(b)]),
        [c, m, y, k] => Some([c, m, y].map(|v| byte((1.0 - v) * (1.0 - k)))),
        _ => None,
    }
}

/// What a `/DA` (default appearance) or `/DS` (default style) string says.
#[derive(Debug, Default, PartialEq)]
pub struct Style {
    pub size: Option<f32>,
    pub color: Option<[u8; 3]>,
    /// The stroking colour (`RG`, `G`, `K`), used for borders.
    pub stroke: Option<[u8; 3]>,
    /// Centred or right aligned text: our appearance cannot draw that.
    pub aligned: bool,
    /// The font as installed fonts are labelled, e.g. "Courier New Bold".
    pub font: Option<String>,
}

/// Reads the operators of a `/DA` string such as `/Helv 12 Tf 1 0 0 rg`.
pub fn default_appearance(da: &str) -> Style {
    let mut style = Style::default();
    let mut operands: Vec<f32> = Vec::new();
    for token in da.split_ascii_whitespace() {
        if let Ok(v) = token.parse::<f32>() {
            operands.push(v);
            continue;
        }
        let last = |n: usize| operands.len().checked_sub(n).map(|at| &operands[at..]);
        match token {
            "Tf" => style.size = operands.last().copied().filter(|s| *s > 0.0),
            "g" => style.color = last(1).and_then(colour),
            "rg" => style.color = last(3).and_then(colour),
            "k" => style.color = last(4).and_then(colour),
            "G" => style.stroke = last(1).and_then(colour),
            "RG" => style.stroke = last(3).and_then(colour),
            "K" => style.stroke = last(4).and_then(colour),
            _ => {}
        }
        // A font name is not an operand we need; operators consume theirs.
        if !token.starts_with('/') {
            operands.clear();
        }
    }
    style
}

fn hex_colour(value: &str) -> Option<[u8; 3]> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let part = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    Some([part(0)?, part(2)?, part(4)?])
}

/// Reads a `/DS` string, a list of CSS declarations.
pub fn default_style(ds: &str) -> Style {
    let mut style = Style::default();
    let (mut family, mut bold, mut italic) = (None, false, false);
    for declaration in ds.split(';') {
        let Some((key, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "color" => style.color = hex_colour(value),
            "font-size" => style.size = value.trim_end_matches("pt").trim().parse().ok(),
            "font-family" => family = Some(first_family(value)),
            "font-weight" => bold = value == "bold" || value.parse().is_ok_and(|w: u16| w >= 600),
            "font-style" => italic = matches!(value, "italic" | "oblique"),
            // The shorthand, as Acrobat writes it: "bold Helvetica,sans-serif 12.0pt".
            "font" => {
                let mut name = Vec::new();
                for word in value.split_ascii_whitespace() {
                    match word.strip_suffix("pt").and_then(|n| n.parse().ok()) {
                        Some(size) => style.size = Some(size),
                        None if word == "bold" => bold = true,
                        None if matches!(word, "italic" | "oblique") => italic = true,
                        None if word == "normal" => {}
                        None => name.push(word),
                    }
                }
                family = Some(first_family(&name.join(" ")));
            }
            "text-align" => style.aligned = !matches!(value, "left" | "start" | "justify"),
            _ => {}
        }
    }
    style.size = style.size.filter(|s| *s > 0.0);
    style.font = family.filter(|f| !f.is_empty()).map(|mut name| {
        if bold {
            name.push_str(" Bold");
        }
        if italic {
            name.push_str(" Italic");
        }
        name
    });
    style
}

/// The first name of a CSS font family list, without quotes.
fn first_family(list: &str) -> String {
    let first = list.split(',').next().unwrap_or_default();
    first.trim().trim_matches(['\'', '"']).to_owned()
}

/// Whether the rich text (`/RC`, a small XHTML document) shows its parts in different styles, which
/// writing it again with one style would lose. The attributes of `body` and `p` apply to everything.
pub fn mixed_styles(rich: &str) -> bool {
    // The inline elements around the current position, each with its attributes.
    let mut open: Vec<&str> = Vec::new();
    let mut first: Option<Vec<&str>> = None;
    let mut rest = rich;
    while !rest.is_empty() {
        let (words, tag) = match rest.find('<') {
            Some(at) => (&rest[..at], Some(&rest[at + 1..])),
            None => (rest, None),
        };
        if !words.trim().is_empty() {
            match &first {
                None => first = Some(open.clone()),
                Some(style) if *style != open => return true,
                Some(_) => {}
            }
        }
        let Some(tag) = tag else {
            break;
        };
        let Some(end) = tag.find('>') else {
            break;
        };
        let (inside, after) = (&tag[..end], &tag[end + 1..]);
        rest = after;
        if inside.starts_with('?') || inside.starts_with('!') || inside.ends_with('/') {
            continue;
        }
        let name = inside
            .trim_start_matches('/')
            .split_ascii_whitespace()
            .next()
            .unwrap_or_default();
        if matches!(name, "body" | "p") {
            continue;
        }
        if inside.starts_with('/') {
            open.pop();
        } else {
            open.push(inside);
        }
    }
    false
}

/// An annotation as the program understands it.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub annot: Annot,
    pub access: Access,
}

/// The kinds that are listed but never drawn. Links, form fields and popups are no comments.
const OTHER_KINDS: [&[u8]; 3] = [b"Squiggly", b"Caret", b"Sound"];

/// How far two coordinates of a quad may differ and still be on one straight line.
const STRAIGHT: f32 = 0.5;
pub(crate) const YELLOW: [u8; 3] = [255, 255, 0];
const RED: [u8; 3] = [255, 0, 0];

/// The lines of `/QuadPoints` and whether all of them are upright. Programs write the four
/// corners in different orders, so the bounds are taken; the way the text runs is read only from
/// corners in the order we write them ([`quad_dir`]).
fn quads(
    doc: &Document,
    dict: &Dictionary,
    geometry: PageGeometry,
) -> Option<(Vec<TextLine>, bool)> {
    let values = dict.get(b"QuadPoints").ok().and_then(|o| numbers(doc, o))?;
    let (corners, rest) = values.as_chunks::<8>();
    if corners.is_empty() || !rest.is_empty() {
        return None;
    }
    let mut upright = true;
    let list = corners
        .iter()
        .map(|q| {
            let xs = [q[0], q[2], q[4], q[6]];
            let ys = [q[1], q[3], q[5], q[7]];
            let low = |v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min);
            let high = |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max);
            let on_edge = |v: [f32; 4]| {
                let (a, b) = (low(v), high(v));
                v.iter()
                    .all(|n| (n - a).abs() <= STRAIGHT || (n - b).abs() <= STRAIGHT)
            };
            let straight = on_edge(xs) && on_edge(ys);
            upright &= straight;
            let rect = geometry.rect_to_view(UserRect::new(low(xs), low(ys), high(xs), high(ys)));
            let view = [0, 2, 4, 6].map(|i| geometry.to_view(q[i], q[i + 1]));
            let dir = if straight {
                quad_dir(view)
            } else {
                TextDir::Right
            };
            TextLine { rect, dir }
        })
        .collect();
    Some((list, upright))
}

/// The way the text of a quad runs, from its corners in view coordinates when they are in the
/// order top left, top right, bottom left, bottom right as the text reads (#66): the top edge
/// gives the direction, the left edge must run a quarter turn clockwise from it. Any other order
/// counts as text running to the right (as before).
fn quad_dir(corners: [(f32, f32); 4]) -> TextDir {
    let [tl, tr, bl, br] = corners;
    let along = |a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        if dx.abs() > STRAIGHT && dy.abs() <= STRAIGHT {
            Some(if dx > 0.0 {
                TextDir::Right
            } else {
                TextDir::Left
            })
        } else if dy.abs() > STRAIGHT && dx.abs() <= STRAIGHT {
            Some(if dy > 0.0 { TextDir::Down } else { TextDir::Up })
        } else {
            None
        }
    };
    // A quarter turn clockwise on the screen (y down).
    let turned = |d: TextDir| match d {
        TextDir::Right => TextDir::Down,
        TextDir::Down => TextDir::Left,
        TextDir::Left => TextDir::Up,
        TextDir::Up => TextDir::Right,
    };
    match (along(tl, tr), along(bl, br), along(tl, bl)) {
        (Some(top), Some(bottom), Some(side)) if top == bottom && side == turned(top) => top,
        _ => TextDir::Right,
    }
}

/// Where an annotation is drawn, in view coordinates. With NoRotate it does not turn with the
/// page: it hangs upright from the top left corner of `/Rect` (what PDFium does, for every kind).
pub(crate) fn shown_at(geometry: PageGeometry, rect: UserRect, flags: i64) -> TextRect {
    if flags & NO_ROTATE == 0 {
        return geometry.rect_to_view(rect);
    }
    let (x, y) = geometry.to_view(rect.x0, rect.y1);
    TextRect {
        x0: x,
        y0: y,
        x1: x + rect.width(),
        y1: y + rect.height(),
    }
}

/// Reads an annotation of the page `page`. `None` when it is not a comment the user can see.
pub fn annotation(
    doc: &Document,
    dict: &Dictionary,
    page: usize,
    geometry: PageGeometry,
) -> Option<Parsed> {
    let subtype = get(doc, dict, b"Subtype")?.as_name().ok()?;
    let flags = get(doc, dict, b"F")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    if flags & (HIDDEN | NO_VIEW) != 0 {
        return None;
    }
    let rect = rectangle(doc, dict.get(b"Rect").ok()?)?;
    let comment = || unix_lines(&text(doc, dict, b"Contents").unwrap_or_default());
    let color = |default| {
        dict.get(b"C")
            .ok()
            .and_then(|o| numbers(doc, o))
            .and_then(|v| colour(&v))
            .unwrap_or(default)
    };
    let markup = |kind, default| {
        let view = geometry.rect_to_view(rect);
        let (quads, upright) = quads(doc, dict, geometry).unwrap_or((vec![view.into()], true));
        let access = if upright {
            Access::Full
        } else {
            Access::Comment
        };
        let markup = Markup {
            page,
            kind,
            quads,
            color: color(default),
            comment: comment(),
        };
        (Annot::Markup(markup), access)
    };
    let (annot, access) = match subtype {
        b"FreeText" => {
            let (note, drawable) = free_text(doc, dict, page, geometry, rect, flags);
            let access = if drawable {
                Access::Full
            } else {
                Access::Delete
            };
            (Annot::Text(note), access)
        }
        b"Highlight" => markup(MarkupKind::Highlight, YELLOW),
        b"Underline" => markup(MarkupKind::Underline, RED),
        b"StrikeOut" => markup(MarkupKind::StrikeOut, RED),
        b"Text" => {
            let note = StickyNote {
                page,
                rect: shown_at(geometry, rect, flags),
                color: color(YELLOW),
                comment: comment(),
                state: text(doc, dict, b"State").unwrap_or_default(),
                parent: None,
            };
            (Annot::Note(note), Access::Full)
        }
        b"Square" | b"Circle" | b"Line" | b"Ink" | b"PolyLine" | b"Polygon" => {
            let shown = shown_at(geometry, rect, flags);
            let read = shape_ap::read(doc, dict, geometry, shown, flags);
            match read {
                Some(read) => {
                    let shape = Shape {
                        page,
                        geometry: read.geometry,
                        style: read.style,
                        comment: comment(),
                        measure: read.measure,
                    };
                    let access = if read.drawable {
                        Access::Full
                    } else {
                        Access::Comment
                    };
                    (Annot::Shape(shape), access)
                }
                // A line without its ends, a drawing without strokes: listed, never drawn.
                None => {
                    let other = Other {
                        page,
                        rect: shown,
                        subtype: String::from_utf8_lossy(subtype).into_owned(),
                        comment: comment(),
                    };
                    (Annot::Other(other), Access::Comment)
                }
            }
        }
        b"FileAttachment" => match attach::read(doc, dict) {
            Some(file) => {
                let icon = get(doc, dict, b"Name")
                    .and_then(|o| o.as_name().ok())
                    .map(Icon::from_name)
                    .unwrap_or_default();
                let attachment = Attachment {
                    page,
                    rect: shown_at(geometry, rect, flags),
                    icon,
                    color: color(YELLOW),
                    comment: comment(),
                    file,
                };
                (Annot::Attachment(attachment), Access::Full)
            }
            None => {
                let other = Other {
                    page,
                    rect: shown_at(geometry, rect, flags),
                    subtype: "FileAttachment".into(),
                    comment: comment(),
                };
                (Annot::Other(other), Access::Comment)
            }
        },
        b"Stamp" => {
            // Its own appearance is kept. Without one there is nothing to move, and one that
            // ignores the turn of a turned page would not stay in the box we write.
            let unturned = flags & NO_ROTATE == 0 || geometry.rotate == Rotation::default();
            match stamp_ap::read(doc, dict).filter(|_| unturned) {
                Some((opacity, appearance)) => {
                    let (angle, rect) =
                        stamp_ap::read_turn(doc, dict, shown_at(geometry, rect, flags));
                    let stamp = Stamp {
                        page,
                        rect,
                        opacity,
                        comment: comment(),
                        look: StampLook::Kept(appearance),
                        angle,
                    };
                    (Annot::Stamp(stamp), Access::Full)
                }
                None => {
                    let other = Other {
                        page,
                        rect: shown_at(geometry, rect, flags),
                        subtype: "Stamp".into(),
                        comment: comment(),
                    };
                    (Annot::Other(other), Access::Comment)
                }
            }
        }
        b"Redact" => {
            // The areas, also when NoRotate would draw the mark elsewhere: they are what goes.
            let view = geometry.rect_to_view(rect);
            let (quads, upright) = quads(doc, dict, geometry).unwrap_or((vec![view.into()], true));
            let drawn = get(doc, dict, b"AP")
                .and_then(|o| o.as_dict().ok())
                .is_some_and(|ap| get(doc, ap, b"N").is_some());
            let mark = RedactMark {
                page,
                quads,
                comment: comment(),
                drawn,
            };
            let access = if upright {
                Access::Full
            } else {
                Access::Comment
            };
            (Annot::Redact(mark), access)
        }
        kind if OTHER_KINDS.contains(&kind) => {
            let other = Other {
                page,
                rect: shown_at(geometry, rect, flags),
                subtype: String::from_utf8_lossy(kind).into_owned(),
                comment: comment(),
            };
            (Annot::Other(other), Access::Comment)
        }
        _ => return None,
    };
    let access = if flags & (READ_ONLY | LOCKED) != 0 {
        Access::View
    } else if flags & LOCKED_CONTENTS != 0 {
        Access::Delete
    } else {
        access
    };
    Some(Parsed { annot, access })
}

/// Who made an annotation and when (`/T`, `/M`), both empty when the file does not say.
pub fn author_and_date(doc: &Document, dict: &Dictionary) -> (String, String) {
    let read = |key| text(doc, dict, key).unwrap_or_default();
    (read(b"T"), read(b"M"))
}

/// Width of the border and whether it is a plain solid line. Without `/BS` and `/Border` there is
/// none (the standard says 1, but programs that want a border write it).
fn border(doc: &Document, dict: &Dictionary) -> (f32, bool) {
    if let Some(bs) = get(doc, dict, b"BS").and_then(|o| o.as_dict().ok()) {
        let width = get(doc, bs, b"W").and_then(|o| number(doc, o));
        let solid = get(doc, bs, b"S")
            .and_then(|o| o.as_name().ok())
            .is_none_or(|s| s == b"S");
        return (width.unwrap_or(1.0), solid);
    }
    match dict.get(b"Border").ok().and_then(|o| numbers(doc, o)) {
        Some(values) => (
            values.get(2).copied().unwrap_or(0.0),
            // A fourth entry is a dash pattern.
            dict.get(b"Border")
                .ok()
                .and_then(|o| resolve(doc, o))
                .and_then(|o| o.as_array().ok())
                .is_none_or(|a| a.len() < 4),
        ),
        None => (0.0, true),
    }
}

/// A FreeText annotation and whether our appearance can draw all it has.
fn free_text(
    doc: &Document,
    dict: &Dictionary,
    page: usize,
    geometry: PageGeometry,
    rect: UserRect,
    flags: i64,
) -> (FreeText, bool) {
    let da = text(doc, dict, b"DA").map(|s| default_appearance(&s));
    let ds = text(doc, dict, b"DS").map(|s| default_style(&s));
    let (da, ds) = (da.unwrap_or_default(), ds.unwrap_or_default());
    let size = ds.size.or(da.size).unwrap_or(DEFAULT_SIZE);
    // Acrobat keeps the colour of the text in `/DS`; `/DA` may hold that of the border.
    let color = ds.color.or(da.color).unwrap_or_default();
    let fill = dict
        .get(b"C")
        .ok()
        .and_then(|o| numbers(doc, o))
        .and_then(|v| colour(&v));
    let (width, solid) = border(doc, dict);
    let outline = (width > 0.0).then_some(Border {
        width,
        color: da.stroke.or(da.color).unwrap_or(color),
    });
    let own_font = get(doc, dict, b"MMFont")
        .and_then(|o| o.as_name().ok())
        .map(|n| String::from_utf8_lossy(n).into_owned());

    let callout = dict.has(b"CL")
        || get(doc, dict, b"IT")
            .and_then(|o| o.as_name().ok())
            .is_some_and(|n| n == b"FreeTextCallout");
    let cloudy = get(doc, dict, b"BE")
        .and_then(|o| o.as_dict().ok())
        .and_then(|be| get(doc, be, b"S"))
        .and_then(|o| o.as_name().ok())
        .is_some_and(|s| s != b"S");
    let aligned = ds.aligned
        || get(doc, dict, b"Q")
            .and_then(|o| o.as_i64().ok())
            .is_some_and(|q| q != 0);
    let faded = get(doc, dict, b"CA")
        .and_then(|o| number(doc, o))
        .is_some_and(|a| a < 1.0);
    // A text turned against the page.
    let turned = get(doc, dict, b"Rotate")
        .and_then(|o| number(doc, o))
        .is_some_and(|d| Rotation::from_degrees(d as i64) != geometry.rotate);
    let rich = text(doc, dict, b"RC").is_some_and(|rc| mixed_styles(&rc));
    // A box that stays upright on a turned page (#65): our appearance would turn with the page.
    let upright = flags & NO_ROTATE != 0 && geometry.rotate != Rotation::None;
    let contents = unix_lines(&text(doc, dict, b"Contents").unwrap_or_default());

    // Our own callout reads back; one of another program may look any way.
    let line = if callout && own_font.is_some() {
        callout_line(doc, dict, geometry)
    } else {
        None
    };
    let special = callout && line.is_none()
        || cloudy
        || aligned
        || faded
        || turned
        || rich
        || upright
        || (outline.is_some() && !solid);
    let inner = line.map_or(rect, |(_, [left, top, right, bottom])| UserRect {
        x0: rect.x0 + left,
        y0: rect.y0 + bottom,
        x1: rect.x1 - right,
        y1: rect.y1 - top,
    });
    let mut rect = shown_at(geometry, inner, flags);
    // Typewriter boxes of other programs (PDF-XChange Editor) have no padding: ours is added around
    // them, so that their text stays where it is and wraps as before.
    let typewriter = get(doc, dict, b"IT")
        .and_then(|o| o.as_name().ok())
        .is_some_and(|n| n.eq_ignore_ascii_case(b"FreeTextTypeWriter"));
    if typewriter && own_font.is_none() && fill.is_none() && outline.is_none() {
        rect = TextRect {
            x0: rect.x0 - PADDING,
            y0: rect.y0 - PADDING,
            // A little more, or rounding wraps a line that just fits.
            x1: rect.x1 + PADDING + 0.5,
            y1: rect.y1 + PADDING,
        };
    }
    let note = FreeText {
        page,
        rect,
        text: contents,
        font: own_font.or(ds.font).unwrap_or_default(),
        size,
        color,
        fill,
        border: outline,
        callout: line.map(|(callout, _)| callout),
    };
    (note, !special)
}

/// The leader line of a callout (`/CL`) and how far its box is inside `/Rect` (`/RD`).
fn callout_line(
    doc: &Document,
    dict: &Dictionary,
    geometry: PageGeometry,
) -> Option<(Callout, [f32; 4])> {
    let points = get(doc, dict, b"CL").and_then(|o| numbers(doc, o))?;
    let &[ex, ey, kx, ky, ..] = &points[..] else {
        return None;
    };
    let inset = get(doc, dict, b"RD").and_then(|o| numbers(doc, o))?;
    let callout = Callout {
        end: geometry.to_view(ex, ey),
        knee: geometry.to_view(kx, ky),
    };
    Some((callout, inset.try_into().ok()?))
}

/// Whether the document is certified in a way that does not allow new annotations (`/DocMDP` with
/// a permission below 3).
pub fn certified_against_annotations(doc: &Document) -> bool {
    let permission = || -> Option<i64> {
        let catalog = get(doc, &doc.trailer, b"Root")?.as_dict().ok()?;
        let perms = get(doc, catalog, b"Perms")?.as_dict().ok()?;
        let signature = get(doc, perms, b"DocMDP")?.as_dict().ok()?;
        let references = get(doc, signature, b"Reference")?.as_array().ok()?;
        references.iter().find_map(|r| {
            let reference = resolve(doc, r)?.as_dict().ok()?;
            let method = get(doc, reference, b"TransformMethod")?.as_name().ok()?;
            (method == b"DocMDP").then(|| {
                get(doc, reference, b"TransformParams")
                    .and_then(|o| o.as_dict().ok())
                    .and_then(|p| get(doc, p, b"P"))
                    .and_then(|o| o.as_i64().ok())
                    .unwrap_or(2)
            })
        })
    };
    permission().is_some_and(|p| p < 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #66: the corners PDF-XChange Editor writes for an underline of text that runs down the
    /// screen (`/Rotate 90`, content unturned) read as text running down; reversed, up; the order
    /// of the specification (counter-clockwise) stays text running to the right.
    #[test]
    fn the_order_of_the_corners_gives_the_way_the_text_runs() {
        let page = UserRect::new(0.0, 0.0, 595.0, 842.0);
        let view = |rotate: i64, q: [f32; 8]| {
            let g = PageGeometry::new(page, None, Rotation::from_degrees(rotate));
            quad_dir([0, 2, 4, 6].map(|i| g.to_view(q[i], q[i + 1])))
        };
        let pdf_xchange = [60.0, 717.2, 332.1, 717.2, 60.0, 695.0, 332.1, 695.0];
        assert_eq!(view(90, pdf_xchange), TextDir::Down);
        assert_eq!(view(270, pdf_xchange), TextDir::Up);
        assert_eq!(view(180, pdf_xchange), TextDir::Left);
        assert_eq!(view(0, pdf_xchange), TextDir::Right);
        let specification = [60.0, 695.0, 332.1, 695.0, 332.1, 717.2, 60.0, 717.2];
        assert_eq!(view(90, specification), TextDir::Right);
    }
}

/// The most values (numbers, names, items of lists) the operands of one operator may make. Real contents
/// stay far below.
pub(super) const MAX_OPERATION_VALUES: usize = 500_000;

/// The operators of a content one after the other, so they are not all held at once. An error where
/// `Content::decode` of lopdf fails, and at an operator with too many operands.
pub(super) fn operations(data: &[u8]) -> impl Iterator<Item = lopdf::Result<Operation>> + '_ {
    Content::decode_iter_limited(data, MAX_OPERATION_VALUES)
}

#[cfg(test)]
#[path = "edit_parse_tests.rs"]
mod operations_tests;
