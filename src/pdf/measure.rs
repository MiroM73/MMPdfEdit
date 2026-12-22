//! Measuring on a page (#125): the scale of a page, the length and area of what was drawn, how a
//! value is written, and the `/Measure` dictionary of the file (rectilinear scales only) with the
//! viewports (`/VP`) of a page. Pure: no PDF library beyond `lopdf` objects.
//!
//! A [`Scale`] says how many real millimetres one point of the page stands for. Every length and
//! area of the program is first counted in points of the page as shown (view coordinates, the
//! turn of a page does not matter) and then converted with it.

use lopdf::{Dictionary, Document, Object, dictionary};
use serde::{Deserialize, Serialize};

use crate::pdf::annot::{PageGeometry, UserRect};
use crate::pdf::edit_parse as parse;
use crate::pdf::shape::Point;
use crate::pdf::text::TextRect;

/// Millimetres of paper in one point of the page (1:1).
pub const MM_PER_POINT: f64 = 25.4 / 72.0;
/// The scales we take are within these limits (millimetres per point): anything else is a damaged
/// or hostile file.
const SANE: std::ops::RangeInclusive<f64> = 1e-6..=1e9;
/// How many viewports of a page are read.
const MAX_VIEWPORTS: usize = 64;

/// The unit a measurement is shown in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Mm,
    Cm,
    M,
    In,
    Ft,
}

impl Unit {
    pub const ALL: [Unit; 5] = [Self::Mm, Self::Cm, Self::M, Self::In, Self::Ft];

    /// The label of a length: "mm".
    pub fn label(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::M => "m",
            Self::In => "in",
            Self::Ft => "ft",
        }
    }

    /// The label of an area: "mm²".
    pub fn area_label(self) -> &'static str {
        match self {
            Self::Mm => "mm²",
            Self::Cm => "cm²",
            Self::M => "m²",
            Self::In => "in²",
            Self::Ft => "ft²",
        }
    }

    /// Millimetres in one of the unit.
    pub fn mm(self) -> f64 {
        match self {
            Self::Mm => 1.0,
            Self::Cm => 10.0,
            Self::M => 1000.0,
            Self::In => 25.4,
            Self::Ft => 304.8,
        }
    }

    /// Decimals a value is shown with: millimetres are small, so one is enough.
    pub fn decimals(self) -> usize {
        if self == Self::Mm { 1 } else { 2 }
    }

    /// What a `/U` of a number format names: the labels programs use, case and spaces ignored.
    /// `None` for a unit we do not know.
    pub fn of_label(label: &str) -> Option<Unit> {
        match label.trim().to_lowercase().as_str() {
            "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => Some(Self::Mm),
            "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => Some(Self::Cm),
            "m" | "meter" | "meters" | "metre" | "metres" => Some(Self::M),
            "in" | "\"" | "inch" | "inches" => Some(Self::In),
            "ft" | "'" | "foot" | "feet" => Some(Self::Ft),
            _ => None,
        }
    }
}

/// How real lengths relate to the page, and the unit they are shown in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    /// Real millimetres in one point of the page.
    pub mm_per_point: f64,
    pub unit: Unit,
}

impl Scale {
    /// 1:1 (what is printed is measured), in `unit`.
    pub fn paper(unit: Unit) -> Scale {
        Scale {
            mm_per_point: MM_PER_POINT,
            unit,
        }
    }

    /// The same scale shown in another unit.
    pub fn with_unit(self, unit: Unit) -> Scale {
        Scale { unit, ..self }
    }

    /// Units in one point of the page.
    fn per_point(self) -> f64 {
        self.mm_per_point / self.unit.mm()
    }

    /// The length of a line through `points` (view points of the page), in the unit.
    pub fn length(self, points: &[Point]) -> f64 {
        let points = points.windows(2).map(|w| {
            let (dx, dy) = (f64::from(w[1].0 - w[0].0), f64::from(w[1].1 - w[0].1));
            dx.hypot(dy)
        });
        points.sum::<f64>() * self.per_point()
    }

    /// The area of the polygon through `points`, in the unit squared. A polygon that crosses
    /// itself counts the surface its signed areas add up to (the shoelace formula).
    pub fn area(self, points: &[Point]) -> f64 {
        let mut twice = 0.0;
        for (i, a) in points.iter().enumerate() {
            let b = points[(i + 1) % points.len()];
            twice += f64::from(a.0) * f64::from(b.1) - f64::from(b.0) * f64::from(a.1);
        }
        (twice / 2.0).abs() * self.per_point().powi(2)
    }

    /// A length as it is shown: "125.0 mm".
    pub fn length_text(self, points: &[Point]) -> String {
        self.text(self.length(points), self.unit.label())
    }

    /// An area as it is shown: "12.50 m²".
    pub fn area_text(self, points: &[Point]) -> String {
        self.text(self.area(points), self.unit.area_label())
    }

    fn text(self, value: f64, label: &str) -> String {
        let value = if value.is_finite() { value } else { 0.0 };
        format!("{value:.*} {label}", self.unit.decimals())
    }

    /// The scale after a line of `points` length was said to be `value` long in `unit`. `None`
    /// for a line without length, a value that is not positive, or a scale that makes no sense.
    pub fn calibrated(points: f64, value: f64, unit: Unit) -> Option<Scale> {
        if !(points.is_finite() && points > 0.0 && value.is_finite() && value > 0.0) {
            return None;
        }
        let mm_per_point = value * unit.mm() / points;
        SANE.contains(&mm_per_point)
            .then_some(Scale { mm_per_point, unit })
    }

    /// The scale as a ratio of the paper: "1 mm = 100 mm" (a millimetre of the paper stands for
    /// that much in the unit).
    pub fn ratio_text(self) -> String {
        let per_paper_mm = self.mm_per_point / MM_PER_POINT / self.unit.mm();
        format!("1 mm = {} {}", significant(per_paper_mm), self.unit.label())
    }

    /// The `/Measure` dictionary of the file for this scale.
    pub fn measure_dict(self) -> Dictionary {
        let precision = if self.unit == Unit::Mm { 10 } else { 100 };
        let format = |label: Object, factor: f64| {
            dictionary! {
                "Type" => "NumberFormat",
                "U" => label,
                "C" => Object::Real(factor),
                "D" => precision,
                "F" => "D",
            }
        };
        // Plain letters as they are, the superscript two as a UTF-16 text string.
        let text = |s: &str| {
            if s.is_ascii() {
                Object::string_literal(s)
            } else {
                crate::pdf::edit::utf16_string(s)
            }
        };
        dictionary! {
            "Type" => "Measure",
            "Subtype" => "RL",
            "R" => Object::string_literal(self.ratio_text()),
            "X" => vec![Object::Dictionary(format(text(self.unit.label()), self.per_point()))],
            "D" => vec![Object::Dictionary(format(text(self.unit.label()), 1.0))],
            "A" => vec![Object::Dictionary(format(text(self.unit.area_label()), 1.0))],
        }
    }
}

/// A number with four significant digits, without trailing zeros: 100, 0.3528, 1234.
fn significant(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 {
        return "0".into();
    }
    let magnitude = value.log10().floor() as i32;
    let decimals = (3 - magnitude).clamp(0, 12) as usize;
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// A number of a file as `f64` (the scale must not lose digits on the way).
fn real(doc: &Document, object: &Object) -> Option<f64> {
    match parse::resolve(doc, object)? {
        Object::Integer(v) => Some(*v as f64),
        Object::Real(v) => Some(*v),
        _ => None,
    }
}

/// What the first number format of an array has: the factor and the unit label.
struct Format {
    factor: f64,
    unit: Option<String>,
}

/// The first number format of `/X`, `/Y` or `/D`. `Err`: the key is there but not readable.
fn first_format(doc: &Document, dict: &Dictionary, key: &[u8]) -> Result<Option<Format>, ()> {
    let Some(value) = parse::get(doc, dict, key) else {
        return Ok(None);
    };
    let first = value.as_array().ok().and_then(|a| a.first()).ok_or(())?;
    let format = parse::resolve(doc, first)
        .and_then(|o| o.as_dict().ok())
        .ok_or(())?;
    let factor = parse::get(doc, format, b"C")
        .and_then(|o| real(doc, o))
        .filter(|c| c.is_finite() && *c > 0.0)
        .ok_or(())?;
    let unit = parse::text(doc, format, b"U");
    Ok(Some(Format { factor, unit }))
}

/// The scale of a `/Measure` dictionary. Only a rectilinear one (`/RL`) with a distance format
/// whose unit we know is understood, and a `/Y` that differs from `/X` (the scale is not the same
/// in both directions) is not. `None` for anything else, including hostile numbers.
pub fn read(doc: &Document, object: &Object) -> Option<Scale> {
    let dict = parse::resolve(doc, object)?.as_dict().ok()?;
    // A missing subtype is `/RL`, as the specification says.
    if let Some(subtype) = parse::get(doc, dict, b"Subtype")
        && subtype.as_name().ok()? != b"RL"
    {
        return None;
    }
    let x = first_format(doc, dict, b"X").ok()??;
    let d = first_format(doc, dict, b"D").ok()?;
    if let Some(y) = first_format(doc, dict, b"Y").ok()?
        && (y.factor - x.factor).abs() > x.factor * 1e-6
    {
        return None;
    }
    let label = d
        .as_ref()
        .and_then(|d| d.unit.clone())
        .or_else(|| x.unit.clone())?;
    let unit = Unit::of_label(&label)?;
    let factor = x.factor * d.as_ref().map_or(1.0, |d| d.factor);
    let mm_per_point = factor * unit.mm();
    (mm_per_point.is_finite() && SANE.contains(&mm_per_point))
        .then_some(Scale { mm_per_point, unit })
}

/// A viewport of a page: an area (view points, as the file shows the page) with a scale of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Viewport {
    pub bbox: TextRect,
    pub scale: Scale,
}

/// The viewports of a page that have a readable scale.
pub fn viewports(doc: &Document, page: &Dictionary, geometry: PageGeometry) -> Vec<Viewport> {
    let Some(list) = parse::get(doc, page, b"VP").and_then(|o| o.as_array().ok()) else {
        return Vec::new();
    };
    list.iter()
        .take(MAX_VIEWPORTS)
        .filter_map(|item| {
            let dict = parse::resolve(doc, item)?.as_dict().ok()?;
            let b = parse::numbers(doc, parse::get(doc, dict, b"BBox")?)?;
            let [x0, y0, x1, y1] = b.try_into().ok()?;
            let scale = read(doc, dict.get(b"Measure").ok()?)?;
            let bbox = geometry.rect_to_view(UserRect::new(x0, y0, x1, y1));
            Some(Viewport { bbox, scale })
        })
        .collect()
}

/// The scale of the viewport that holds the point: the last one listed wins, as it is drawn last.
pub fn viewport_scale(list: &[Viewport], x: f32, y: f32) -> Option<Scale> {
    list.iter()
        .rev()
        .find(|v| x >= v.bbox.x0 && x <= v.bbox.x1 && y >= v.bbox.y0 && y <= v.bbox.y1)
        .map(|v| v.scale)
}

#[cfg(test)]
#[path = "measure_tests.rs"]
mod tests;
