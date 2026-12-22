//! The caption of a measurement (#125): the value written beside a distance, a perimeter or an
//! area. One pure function ([`caption`]) says what it says, how large it is and where it sits;
//! the bounds of the shape, its appearance stream and the overlay of the tools all use it, so
//! they cannot disagree.
//!
//! The text is drawn with the standard font Helvetica (not embedded), always horizontal as the
//! page is shown, also on a page whose `/Rotate` turns the user space.

use lopdf::{Dictionary, dictionary};

use crate::pdf::annot::PageGeometry;
use crate::pdf::appearance::{colour, number as num};
use crate::pdf::shape::{Geometry, Point, Shape};
use crate::pdf::text::TextRect;

/// Space between the text and the edge of its box (points).
const PAD: f32 = 2.0;
/// A line or segment shorter than this many caption widths gets its caption beside it.
const BESIDE: f32 = 1.5;
/// Gap between a short line and the caption beside it.
const GAP: f32 = 3.0;
/// The name of the font in the resources of the appearance.
pub const FONT: &str = "MMMeas";

/// The text of a measurement and where it is (view coordinates of the page as shown).
#[derive(Clone, Debug, PartialEq)]
pub struct Caption {
    pub text: String,
    /// The size of the font (points).
    pub size: f32,
    /// The box with its background, the text inside.
    pub rect: TextRect,
    /// Where the text starts: left end of its baseline.
    pub origin: Point,
}

/// The size of the text for a line of this width.
pub fn font_size(width: f32) -> f32 {
    (width * 4.0).max(10.0)
}

/// The value of a measurement as it is computed from its geometry and its scale: "125.0 mm".
/// `None` for a shape that is no measurement.
pub fn readout(shape: &Shape) -> Option<String> {
    let scale = shape.measure?;
    match shape.geometry {
        Geometry::Line { from, to, .. } => Some(scale.length_text(&[from, to])),
        Geometry::PolyLine(ref points) => Some(scale.length_text(points)),
        Geometry::Polygon(ref points) => Some(scale.area_text(points)),
        _ => None,
    }
}

/// Whether `comment` is the read-out `value`: a file of an older version wrote it without the
/// groups of digits, so that form counts as well.
pub fn is_readout(comment: &str, value: &str) -> bool {
    comment == value || comment == crate::pdf::measure::ungrouped(value)
}

/// The width of a character of Helvetica in 1/1000 of the size, for the characters a readout is
/// made of (the other ones are given the width of a digit).
fn width_of(byte: u8) -> f32 {
    let width: u16 = match byte {
        b'.' | b' ' | 0xA0 | b'f' | b't' => 278,
        b'-' | 0xB2 => 333,
        b'm' => 833,
        b'c' => 500,
        b'i' => 222,
        _ => 556,
    };
    f32::from(width)
}

/// The text as WinAnsi bytes: the superscript two is 0xB2, what else is not Latin-1 is a question
/// mark.
pub fn winansi(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| match c {
            '\u{20}'..='\u{7e}' | '\u{a0}'..='\u{ff}' => c as u8,
            _ => b'?',
        })
        .collect()
}

/// A PDF string literal of bytes: `(125.0 mm)`; a byte above 127 is an octal escape.
pub fn literal(bytes: &[u8]) -> String {
    let mut out = String::from("(");
    for &b in bytes {
        match b {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(b as char);
            }
            0x20..=0x7e => out.push(b as char),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out.push(')');
    out
}

/// The caption of a measurement; `None` for a shape that has no scale or is no measurement.
pub fn caption(shape: &Shape) -> Option<Caption> {
    let text = readout(shape)?;
    let size = font_size(shape.style.width);
    let bytes = winansi(&text);
    let text_width: f32 = bytes.iter().map(|&b| width_of(b)).sum::<f32>() * size / 1000.0;
    let (width, height) = (text_width + 2.0 * PAD, size * 0.95 + 2.0 * PAD);
    let (mut cx, mut cy) = match shape.geometry {
        Geometry::Line { from, to, .. } => {
            let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
            beside(from, to, width, height, shape.style.width, mid)
        }
        Geometry::PolyLine(ref points) => {
            // The middle of the longest segment.
            let longest = points.windows(2).max_by(|a, b| seg(a).total_cmp(&seg(b)))?;
            let (a, b) = (longest[0], longest[1]);
            let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            beside(a, b, width, height, shape.style.width, mid)
        }
        Geometry::Polygon(ref points) => centre_of(points)?,
        _ => return None,
    };
    if !cx.is_finite() || !cy.is_finite() {
        (cx, cy) = (0.0, 0.0);
    }
    let rect = TextRect {
        x0: cx - width / 2.0,
        y0: cy - height / 2.0,
        x1: cx + width / 2.0,
        y1: cy + height / 2.0,
    };
    Some(Caption {
        text,
        size,
        origin: (rect.x0 + PAD, rect.y1 - PAD - 0.2 * size),
        rect,
    })
}

fn seg(w: &[Point]) -> f32 {
    (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)
}

/// The centre of the caption for the segment `a`-`b` whose middle is `mid`: there, or beside the
/// segment when it is too short for it.
fn beside(a: Point, b: Point, width: f32, height: f32, line: f32, mid: Point) -> Point {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx.hypot(dy);
    if length >= BESIDE * width {
        return mid;
    }
    // The normal that points up on the screen (y grows downwards); for a level segment, up.
    let (mut nx, mut ny) = if length > 0.0 {
        (dy / length, -dx / length)
    } else {
        (0.0, -1.0)
    };
    if ny > 0.0 || (ny == 0.0 && nx < 0.0) {
        (nx, ny) = (-nx, -ny);
    }
    // Far enough that the box clears the line: half its extent along the normal.
    let reach = (width / 2.0) * nx.abs() + (height / 2.0) * ny.abs() + line / 2.0 + GAP;
    (mid.0 + nx * reach, mid.1 + ny * reach)
}

/// The centroid of a polygon; the middle of its box when it has no area.
fn centre_of(points: &[Point]) -> Option<Point> {
    let first = points.first()?;
    let (mut twice, mut cx, mut cy) = (0.0f64, 0.0f64, 0.0f64);
    for (i, a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        let cross = f64::from(a.0) * f64::from(b.1) - f64::from(b.0) * f64::from(a.1);
        twice += cross;
        cx += (f64::from(a.0) + f64::from(b.0)) * cross;
        cy += (f64::from(a.1) + f64::from(b.1)) * cross;
    }
    if twice.abs() > 1e-6 {
        return Some(((cx / (3.0 * twice)) as f32, (cy / (3.0 * twice)) as f32));
    }
    let low = points
        .iter()
        .fold(*first, |m, p| (m.0.min(p.0), m.1.min(p.1)));
    let high = points
        .iter()
        .fold(*first, |m, p| (m.0.max(p.0), m.1.max(p.1)));
    Some(((low.0 + high.0) / 2.0, (low.1 + high.1) / 2.0))
}

/// The resources a caption needs: its font.
pub fn resources(into: &mut Dictionary) {
    into.set(
        "Font",
        dictionary! { FONT => dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        } },
    );
}

/// The operators that draw a caption on a page of this geometry: the white box and the text in
/// the colour of the line, upright as the page is shown.
pub fn content(caption: &Caption, page: PageGeometry, colour_of_text: [u8; 3]) -> String {
    let user = |(x, y): Point| page.to_user(x, y);
    let r = page.rect_to_user(caption.rect);
    let (ox, oy) = caption.origin;
    let origin = user((ox, oy));
    // Where "right" and "up" on the screen point in user space.
    let right = user((ox + 1.0, oy));
    let up = user((ox, oy - 1.0));
    let matrix = [
        right.0 - origin.0,
        right.1 - origin.1,
        up.0 - origin.0,
        up.1 - origin.1,
        origin.0,
        origin.1,
    ];
    let matrix: Vec<String> = matrix.iter().map(|&v| num(v)).collect();
    format!(
        "q 1 1 1 rg {} {} {} {} re f Q\nBT /{FONT} {} Tf {} rg {} Tm {} Tj ET\n",
        num(r.x0),
        num(r.y0),
        num(r.width()),
        num(r.height()),
        num(caption.size),
        colour(colour_of_text),
        matrix.join(" "),
        literal(&winansi(&caption.text)),
    )
}

#[cfg(test)]
#[path = "shape_measure_tests.rs"]
mod tests;
