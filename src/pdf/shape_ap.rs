//! What a shape (#97) looks like in the file: its `/Square`, `/Circle` or `/Line` dictionary
//! entries and appearance stream, and reading them back. Pure: `lopdf` objects in and out.
//!
//! Like marked text (`markup.rs`) a shape is drawn in the user space of the page, without a
//! `/Matrix`: rectangles and ovals stay upright under quarter turns, and the ends of a line are
//! converted one by one.

use std::fmt::Write as _;

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use crate::pdf::annot::{PageGeometry, Rotation, UserRect};
use crate::pdf::appearance::{colour, compressed, number as num};
use crate::pdf::edit_parse::{self as parse, NO_ROTATE};
use crate::pdf::measure::{self, Scale};
use crate::pdf::shape::{Geometry, Shape, ShapeStyle, arrow_head};
use crate::pdf::shape_measure;
use crate::pdf::text::TextRect;

/// Half the angle between the two strokes of an arrow head.
const ARROW_ANGLE: f32 = std::f32::consts::PI / 6.0;
/// Distance of the control points of a Bézier quarter circle, relative to the radius.
const KAPPA: f32 = 0.552_284_8;
/// A polyline or polygon with more vertices than this is no drawing but a damaged file.
const MAX_VERTICES: usize = 100_000;

/// `/Rect` of a shape.
pub fn rect(geometry: PageGeometry, shape: &Shape) -> UserRect {
    geometry.rect_to_user(shape.bounds())
}

/// The dash pattern of a dashed line: length of a dash and of a gap.
fn dashes(width: f32) -> [f32; 2] {
    [(width * 3.0).max(3.0), (width * 2.0).max(2.0)]
}

/// Sets the entries of the dictionary that describe `shape` (`rect` is [`rect`]); the comment,
/// flags and appearance are the caller's.
pub fn set_entries(dict: &mut Dictionary, page: PageGeometry, shape: &Shape, rect: UserRect) {
    // What would describe another look.
    for key in [
        "AS",
        "BE",
        "RD",
        "IC",
        "IT",
        "LE",
        "L",
        "LL",
        "LLE",
        "LLO",
        "Cap",
        "CA",
        "Border",
        "InkList",
        "Measure",
        "MMMeasure",
        "Vertices",
        "CP",
    ] {
        dict.remove(key.as_bytes());
    }
    let subtype = match shape.geometry {
        Geometry::Rectangle(_) => "Square",
        Geometry::Oval(_) => "Circle",
        Geometry::Line { .. } => "Line",
        Geometry::Ink(_) => "Ink",
        Geometry::PolyLine(_) => "PolyLine",
        Geometry::Polygon(_) => "Polygon",
    };
    dict.set("Type", "Annot");
    dict.set("Subtype", subtype);
    let parts =
        |c: [u8; 3]| -> Vec<Object> { c.map(|v| Object::Real(f64::from(v) / 255.0)).to_vec() };
    dict.set(
        "Rect",
        [rect.x0, rect.y0, rect.x1, rect.y1]
            .map(Object::from)
            .to_vec(),
    );
    let style = &shape.style;
    dict.set("C", parts(style.color));
    let mut border = dictionary! { "W" => style.width, "S" => "S" };
    if style.dashed {
        border.set("S", "D");
        border.set("D", dashes(style.width).map(Object::from).to_vec());
    }
    dict.set("BS", border);
    if style.opacity < 1.0 {
        dict.set("CA", style.opacity);
    }
    match shape.geometry {
        Geometry::Ink(ref strokes) => {
            let list: Vec<Object> = strokes
                .iter()
                .map(|stroke| {
                    let numbers: Vec<Object> = stroke
                        .iter()
                        .map(|&(x, y)| page.to_user(x, y))
                        .flat_map(|(x, y)| [Object::from(x), Object::from(y)])
                        .collect();
                    Object::Array(numbers)
                })
                .collect();
            dict.set("InkList", list);
        }
        Geometry::Rectangle(_) | Geometry::Oval(_) => {
            if let Some(fill) = style.fill {
                dict.set("IC", parts(fill));
            }
        }
        Geometry::Line { from, to, arrow } => {
            let (a, b) = (page.to_user(from.0, from.1), page.to_user(to.0, to.1));
            dict.set("L", [a.0, a.1, b.0, b.1].map(Object::from).to_vec());
            if shape.measure.is_some() {
                // A distance: arrow heads at both ends and its value as the caption.
                let open = || Object::Name("OpenArrow".into());
                dict.set("LE", vec![open(), open()]);
                dict.set("IT", "LineDimension");
                dict.set("Cap", true);
                dict.set("CP", "Inline");
            } else {
                let end = if arrow { "OpenArrow" } else { "None" };
                dict.set(
                    "LE",
                    vec![Object::Name("None".into()), Object::Name(end.into())],
                );
            }
        }
        Geometry::PolyLine(ref points) | Geometry::Polygon(ref points) => {
            let closed = matches!(shape.geometry, Geometry::Polygon(_));
            let vertices: Vec<Object> = points
                .iter()
                .map(|&(x, y)| page.to_user(x, y))
                .flat_map(|(x, y)| [Object::from(x), Object::from(y)])
                .collect();
            dict.set("Vertices", vertices);
            dict.set(
                "IT",
                if closed {
                    "PolygonDimension"
                } else {
                    "PolyLineDimension"
                },
            );
            if closed && let Some(fill) = style.fill {
                dict.set("IC", parts(fill));
            }
        }
    }
    if let Some(scale) = shape.measure {
        dict.set("Measure", scale.measure_dict());
        dict.set("MMMeasure", 1_i64);
    }
}

/// `/Subj`: what other programs call it.
pub fn subject(shape: &Shape) -> &'static str {
    match shape.geometry {
        Geometry::Rectangle(_) => "Rectangle",
        Geometry::Oval(_) => "Oval",
        Geometry::Line { .. } if shape.measure.is_some() => "Distance",
        Geometry::Line { arrow: false, .. } => "Line",
        Geometry::Line { arrow: true, .. } => "Arrow",
        Geometry::Ink(_) => "Pencil",
        Geometry::PolyLine(_) => "Perimeter",
        Geometry::Polygon(_) => "Area",
    }
}

/// The two strokes of an arrow head at `tip`, of a line that comes from `from` (user space).
fn head_strokes(from: (f32, f32), tip: (f32, f32), width: f32) -> Option<String> {
    let length = (tip.0 - from.0).hypot(tip.1 - from.1);
    if length <= 0.0 {
        return None;
    }
    let head = arrow_head(width).min(length);
    // Back along the line, turned to both sides.
    let back = (from.1 - tip.1).atan2(from.0 - tip.0);
    let end = |turn: f32| {
        let (sin, cos) = (back + turn).sin_cos();
        (tip.0 + head * cos, tip.1 + head * sin)
    };
    let (l, r) = (end(ARROW_ANGLE), end(-ARROW_ANGLE));
    Some(format!(
        "[] 0 d {} {} m {} {} l {} {} l S\n",
        num(l.0),
        num(l.1),
        num(tip.0),
        num(tip.1),
        num(r.0),
        num(r.1)
    ))
}

/// Adds the appearance stream of a shape to `doc`. `rect` is [`rect`].
pub fn appearance(
    doc: &mut Document,
    shape: &Shape,
    page: PageGeometry,
    rect: UserRect,
) -> ObjectId {
    let style = &shape.style;
    let point = |x: f32, y: f32| format!("{} {}", num(x), num(y));
    let mut content = String::from("q\n");
    let mut resources = Dictionary::new();
    if style.opacity < 1.0 {
        content.push_str("/GS0 gs\n");
        resources.set(
            "ExtGState",
            dictionary! { "GS0" => dictionary! {
                "ca" => style.opacity,
                "CA" => style.opacity,
            } },
        );
    }
    let _ = writeln!(content, "{} RG {} w", colour(style.color), num(style.width));
    if style.dashed {
        let [on, off] = dashes(style.width);
        let _ = writeln!(content, "[{} {}] 0 d", num(on), num(off));
    }
    match shape.geometry {
        Geometry::Ink(ref strokes) => {
            content.push_str("1 J 1 j\n");
            for stroke in strokes {
                let user: Vec<(f32, f32)> =
                    stroke.iter().map(|&(x, y)| page.to_user(x, y)).collect();
                let Some(first) = user.first() else {
                    continue;
                };
                let _ = writeln!(content, "{} m", point(first.0, first.1));
                for [c1, c2, to] in curves(&user) {
                    let _ = writeln!(
                        content,
                        "{} {} {} c",
                        point(c1.0, c1.1),
                        point(c2.0, c2.1),
                        point(to.0, to.1)
                    );
                }
                content.push_str("S\n");
            }
        }
        Geometry::Rectangle(r) | Geometry::Oval(r) => {
            let fill = style.fill;
            if let Some(fill) = fill {
                let _ = writeln!(content, "{} rg", colour(fill));
            }
            // The line runs inside the rectangle.
            let outer = page.rect_to_user(r);
            let inset = (style.width / 2.0)
                .min(outer.width() / 2.0)
                .min(outer.height() / 2.0);
            let (x0, y0) = (outer.x0 + inset, outer.y0 + inset);
            let (x1, y1) = (outer.x1 - inset, outer.y1 - inset);
            if matches!(shape.geometry, Geometry::Rectangle(_)) {
                let _ = writeln!(
                    content,
                    "{} {} {} re",
                    point(x0, y0),
                    num(x1 - x0),
                    num(y1 - y0)
                );
            } else {
                let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                let (kx, ky) = ((x1 - x0) / 2.0 * KAPPA, (y1 - y0) / 2.0 * KAPPA);
                let _ = writeln!(content, "{} m", point(x1, cy));
                for [a, b, c] in [
                    [(x1, cy + ky), (cx + kx, y1), (cx, y1)],
                    [(cx - kx, y1), (x0, cy + ky), (x0, cy)],
                    [(x0, cy - ky), (cx - kx, y0), (cx, y0)],
                    [(cx + kx, y0), (x1, cy - ky), (x1, cy)],
                ] {
                    let _ = writeln!(
                        content,
                        "{} {} {} c",
                        point(a.0, a.1),
                        point(b.0, b.1),
                        point(c.0, c.1)
                    );
                }
                content.push_str("h\n");
            }
            content.push_str(if fill.is_some() { "B\n" } else { "S\n" });
        }
        Geometry::Line { from, to, arrow } => {
            let (a, b) = (page.to_user(from.0, from.1), page.to_user(to.0, to.1));
            let _ = writeln!(content, "{} m {} l S", point(a.0, a.1), point(b.0, b.1));
            let length = (b.0 - a.0).hypot(b.1 - a.1);
            if arrow && length > 0.0 {
                let head = arrow_head(style.width).min(length);
                // Back along the line, turned to both sides.
                let back = (a.1 - b.1).atan2(a.0 - b.0);
                let end = |turn: f32| {
                    let (sin, cos) = (back + turn).sin_cos();
                    (b.0 + head * cos, b.1 + head * sin)
                };
                let (l, r) = (end(ARROW_ANGLE), end(-ARROW_ANGLE));
                // The head is never dashed.
                let _ = writeln!(
                    content,
                    "[] 0 d {} m {} l {} l S",
                    point(l.0, l.1),
                    point(b.0, b.1),
                    point(r.0, r.1)
                );
            }
            if shape.measure.is_some() {
                for (from, tip) in [(a, b), (b, a)] {
                    content.extend(head_strokes(from, tip, style.width));
                }
            }
        }
        Geometry::PolyLine(ref points) | Geometry::Polygon(ref points) => {
            let closed = matches!(shape.geometry, Geometry::Polygon(_));
            let user: Vec<(f32, f32)> = points.iter().map(|&(x, y)| page.to_user(x, y)).collect();
            if let Some(first) = user.first() {
                content.push_str("1 j\n");
                let fill = style.fill.filter(|_| closed);
                if let Some(fill) = fill {
                    let _ = writeln!(content, "{} rg", colour(fill));
                }
                let _ = writeln!(content, "{} m", point(first.0, first.1));
                for p in &user[1..] {
                    let _ = writeln!(content, "{} l", point(p.0, p.1));
                }
                if closed {
                    content.push_str("h\n");
                }
                content.push_str(if fill.is_some() { "B\n" } else { "S\n" });
            }
        }
    }
    if let Some(caption) = shape_measure::caption(shape) {
        content.push_str(&shape_measure::content(&caption, page, style.color));
        shape_measure::resources(&mut resources);
    }
    content.push_str("Q\n");
    let bbox: Vec<Object> = [rect.x0, rect.y0, rect.x1, rect.y1]
        .map(Object::from)
        .to_vec();
    doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => bbox,
            "Resources" => resources,
        },
        content.into_bytes(),
    ))
}

/// A smooth curve through the points (Catmull-Rom as Bézier curves): for each point after the
/// first its two control points and itself.
pub fn curves(points: &[(f32, f32)]) -> impl Iterator<Item = [(f32, f32); 3]> + '_ {
    let at = |i: usize| points[i.min(points.len() - 1)];
    (1..points.len()).map(move |i| {
        let (before, from, to, after) = (at(i.saturating_sub(2)), at(i - 1), at(i), at(i + 1));
        let c1 = (
            from.0 + (to.0 - before.0) / 6.0,
            from.1 + (to.1 - before.1) / 6.0,
        );
        let c2 = (
            to.0 - (after.0 - from.0) / 6.0,
            to.1 - (after.1 - from.1) / 6.0,
        );
        [c1, c2, to]
    })
}

fn colour_of(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<[u8; 3]> {
    parse::get(doc, dict, key)
        .and_then(|o| parse::numbers(doc, o))
        .and_then(|v| parse::colour(&v))
}

fn name_of<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    parse::get(doc, dict, key).and_then(|o| o.as_name().ok())
}

/// Width of the line, whether it is dashed, and whether it has a border style we cannot draw.
fn border(doc: &Document, dict: &Dictionary) -> (f32, bool, bool) {
    if let Some(bs) = parse::get(doc, dict, b"BS").and_then(|o| o.as_dict().ok()) {
        let width = parse::get(doc, bs, b"W").and_then(|o| parse::number(doc, o));
        let style = name_of(doc, bs, b"S").unwrap_or(b"S");
        return (
            width.unwrap_or(1.0),
            style == b"D",
            !matches!(style, b"S" | b"D"),
        );
    }
    let array = parse::get(doc, dict, b"Border").and_then(|o| o.as_array().ok());
    match array {
        Some(array) => {
            let width = array.get(2).and_then(|o| parse::number(doc, o));
            (width.unwrap_or(1.0), array.len() > 3, false)
        }
        // The default of the specification.
        None => (1.0, false, false),
    }
}

/// What [`read`] found.
pub struct Read {
    pub geometry: Geometry,
    pub style: ShapeStyle,
    /// Our appearance can draw all it has: when not, only its comment may change.
    pub drawable: bool,
    /// The scale of a measurement (#125).
    pub measure: Option<Scale>,
}

/// Reads a `/Square`, `/Circle`, `/Line`, `/Ink`, `/PolyLine` or `/Polygon` annotation. The flag tells whether
/// our appearance can draw all it has: when not, only its comment may change. `None` when what
/// it needs is missing.
pub fn read(
    doc: &Document,
    dict: &Dictionary,
    geometry: PageGeometry,
    rect: TextRect,
    flags: i64,
) -> Option<Read> {
    let subtype = name_of(doc, dict, b"Subtype")?;
    let (width, dashed, odd_border) = border(doc, dict);
    let color = colour_of(doc, dict, b"C");
    let opacity = parse::get(doc, dict, b"CA")
        .and_then(|o| parse::number(doc, o))
        .map_or(1.0, |a| a.clamp(0.0, 1.0));
    let cloudy = parse::get(doc, dict, b"BE")
        .and_then(|o| o.as_dict().ok())
        .and_then(|be| name_of(doc, be, b"S"))
        .is_some_and(|s| s != b"S");
    let shrunk = parse::get(doc, dict, b"RD")
        .and_then(|o| parse::numbers(doc, o))
        .is_some_and(|v| v.iter().any(|d| d.abs() > 0.01));
    let intent = name_of(doc, dict, b"IT");
    let measure = parse::get(doc, dict, b"Measure").and_then(|o| measure::read(doc, o));
    // Written by this program: its look is known, so it may be drawn again.
    let ours = parse::get(doc, dict, b"MMMeasure").is_some();
    let mut drawable = !(odd_border || cloudy || shrunk || width <= 0.0 || color.is_none())
        && (flags & NO_ROTATE == 0 || geometry.rotate == Rotation::None);
    let mut fill = None;
    let shape = match subtype {
        b"Square" | b"Circle" => {
            drawable &= intent.is_none();
            fill = colour_of(doc, dict, b"IC");
            if subtype == b"Square" {
                Geometry::Rectangle(rect)
            } else {
                Geometry::Oval(rect)
            }
        }
        b"Line" if measure.is_some() => {
            let [x0, y0, x1, y1] = parse::numbers(doc, dict.get(b"L").ok()?)?.try_into().ok()?;
            let (from, to) = (geometry.to_view(x0, y0), geometry.to_view(x1, y1));
            let ends = parse::get(doc, dict, b"LE").and_then(|o| o.as_array().ok());
            let open = ends.is_some_and(|e| {
                e.len() == 2
                    && e.iter()
                        .all(|o| o.as_name().ok() == Some(&b"OpenArrow"[..]))
            });
            let long = |key: &[u8]| {
                parse::get(doc, dict, key)
                    .and_then(|o| {
                        parse::numbers(doc, o).or_else(|| parse::number(doc, o).map(|v| vec![v]))
                    })
                    .is_some_and(|v| v.iter().any(|&v| v != 0.0))
            };
            let caption = parse::get(doc, dict, b"Cap").and_then(|o| o.as_bool().ok());
            let placed = name_of(doc, dict, b"CP").is_none_or(|p| p == b"Inline");
            // Only what we write ourselves is drawn again: another program's dimension line has
            // its own look (offsets, extension lines, a caption on top), kept as it is.
            drawable &= ours
                && open
                && intent == Some(&b"LineDimension"[..])
                && caption == Some(true)
                && placed
                && !(long(b"LL") || long(b"LLE") || long(b"LLO") || long(b"CO"));
            Geometry::Line {
                from,
                to,
                arrow: false,
            }
        }
        b"Line" => {
            let [x0, y0, x1, y1] = parse::numbers(doc, dict.get(b"L").ok()?)?.try_into().ok()?;
            let (mut from, mut to) = (geometry.to_view(x0, y0), geometry.to_view(x1, y1));
            let ends = parse::get(doc, dict, b"LE").and_then(|o| o.as_array().ok());
            let end = |i: usize| {
                ends.and_then(|e| e.get(i))
                    .and_then(|o| o.as_name().ok())
                    .unwrap_or(b"None")
            };
            let arrow = match (end(0), end(1)) {
                (b"None", b"None") => false,
                (b"None", b"OpenArrow") => true,
                (b"OpenArrow", b"None") => {
                    std::mem::swap(&mut from, &mut to);
                    true
                }
                _ => {
                    drawable = false;
                    true
                }
            };
            let long = |key: &[u8]| {
                parse::get(doc, dict, key)
                    .and_then(|o| parse::number(doc, o))
                    .is_some_and(|v| v != 0.0)
            };
            let caption = parse::get(doc, dict, b"Cap").and_then(|o| o.as_bool().ok());
            drawable &= intent.is_none_or(|i| i == b"LineArrow")
                && !long(b"LL")
                && !long(b"LLE")
                && !long(b"LLO")
                && caption != Some(true);
            Geometry::Line { from, to, arrow }
        }
        b"PolyLine" | b"Polygon" => {
            // Without a scale it is a plain polygon: listed, never drawn (the caller's fallback).
            measure?;
            let closed = subtype == b"Polygon";
            let numbers = parse::numbers(doc, parse::get(doc, dict, b"Vertices")?)?;
            let (pairs, rest) = numbers.as_chunks::<2>();
            let least = if closed { 3 } else { 2 };
            if !rest.is_empty() || pairs.len() < least || pairs.len() > MAX_VERTICES {
                return None;
            }
            let points = pairs
                .iter()
                .map(|&[x, y]| geometry.to_view(x, y))
                .collect::<Vec<_>>();
            let wanted: &[u8] = if closed {
                b"PolygonDimension"
            } else {
                b"PolyLineDimension"
            };
            let ends = parse::get(doc, dict, b"LE").and_then(|o| o.as_array().ok());
            let plain_ends = ends.is_none_or(|e| {
                e.iter()
                    .all(|o| o.as_name().ok().is_none_or(|n| n == b"None"))
            });
            drawable &= ours && intent == Some(wanted) && plain_ends;
            if closed {
                fill = colour_of(doc, dict, b"IC");
                Geometry::Polygon(points)
            } else {
                Geometry::PolyLine(points)
            }
        }
        b"Ink" => {
            drawable &= intent.is_none();
            let list = parse::get(doc, dict, b"InkList")?.as_array().ok()?;
            let strokes = list
                .iter()
                .map(|stroke| {
                    let numbers = parse::numbers(doc, stroke)?;
                    Some(
                        numbers
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|&[x, y]| geometry.to_view(x, y))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Option<Vec<_>>>()?;
            Geometry::Ink(strokes)
        }
        _ => return None,
    };
    let style = ShapeStyle {
        color: color.unwrap_or_default(),
        fill,
        width,
        dashed,
        opacity,
    };
    Some(Read {
        geometry: shape,
        style,
        drawable,
        measure,
    })
}
