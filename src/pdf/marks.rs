//! Marks added to pages (#106): header and footer, watermark and Bates numbering. What a mark is
//! and how its content is drawn; pure. The edit session (`edit/marks.rs`) puts them on the pages.
//!
//! The texts of a mark are resolved for its page when it is made, so a page that is moved later
//! keeps its number. Where the text goes is computed when the file is written, from the page as
//! it is shown then.

use std::fmt::Write as _;
use std::sync::Arc;

use super::appearance::{EmbeddedFont, Font, colour, number as num};
use super::picture::EncodedImage;

/// The kinds of mark, each removable on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MarkKind {
    HeaderFooter,
    Watermark,
    Bates,
}

impl MarkKind {
    pub const ALL: [Self; 3] = [Self::HeaderFooter, Self::Watermark, Self::Bates];

    /// Its bit in a set of kinds.
    pub fn bit(self) -> u8 {
        1 << self as u8
    }

    /// The name written into the file.
    pub fn tag(self) -> &'static str {
        match self {
            Self::HeaderFooter => "HeaderFooter",
            Self::Watermark => "Watermark",
            Self::Bates => "Bates",
        }
    }

    pub fn from_tag(tag: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.tag().as_bytes() == tag)
    }

    /// The name of its layer (optional content group), shown by other programs.
    pub fn layer(self) -> &'static str {
        match self {
            Self::HeaderFooter => "Header and footer",
            Self::Watermark => "Watermark",
            Self::Bates => "Bates numbering",
        }
    }
}

/// Where a text of a mark goes on the page as shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    TopLeft,
    TopCentre,
    TopRight,
    BottomLeft,
    #[default]
    BottomCentre,
    BottomRight,
    /// The middle of the page, turned by the angle of the mark (watermark).
    Middle,
}

/// What all pages of one run share. Lengths are tenths of a point (states compare exactly).
#[derive(Clone, Debug)]
pub struct MarkLook {
    pub kind: MarkKind,
    pub font: Font,
    pub size: u32,
    pub color: [u8; 3],
    /// 1 to 100.
    pub opacity: u8,
    /// Distance from the left or right and from the top or bottom edge.
    pub margin: [u32; 2],
    /// Degrees anticlockwise, of a mark in the middle.
    pub angle: i16,
    /// Under the content of the page.
    pub behind: bool,
    /// A picture in the middle instead of a text, and its width in percent of the page.
    pub image: Option<(Arc<EncodedImage>, u8)>,
}

impl PartialEq for MarkLook {
    fn eq(&self, other: &Self) -> bool {
        let image = |l: &Self| l.image.as_ref().map(|(i, w)| (Arc::as_ptr(i), *w));
        self.kind == other.kind
            && self.font.name() == other.font.name()
            && self.size == other.size
            && self.color == other.color
            && self.opacity == other.opacity
            && self.margin == other.margin
            && self.angle == other.angle
            && self.behind == other.behind
            && image(self) == image(other)
    }
}

impl Eq for MarkLook {}

/// A mark of one page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub look: Arc<MarkLook>,
    /// The texts of this page, macros resolved. Empty for a picture.
    pub texts: Vec<(Place, String)>,
}

/// What the macros of a text stand for on one page.
#[derive(Clone, Debug, Default)]
pub struct Values<'a> {
    pub page: usize,
    pub pages: usize,
    pub date: &'a str,
    pub name: &'a str,
    pub bates: String,
}

/// `text` with `{page}`, `{pages}`, `{date}`, `{name}` and `{bates}` replaced.
pub fn resolve(text: &str, values: &Values) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let macros = [
            ("{page}", values.page.to_string()),
            ("{pages}", values.pages.to_string()),
            ("{date}", values.date.to_owned()),
            ("{name}", values.name.to_owned()),
            ("{bates}", values.bates.clone()),
        ];
        match macros.iter().find(|(m, _)| rest.starts_with(m)) {
            Some((m, value)) => {
                out.push_str(value);
                rest = &rest[m.len()..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A Bates number: the prefix, the number with at least `digits` digits, the suffix.
pub fn bates(prefix: &str, number: u64, digits: usize, suffix: &str) -> String {
    format!("{prefix}{number:0digits$}{suffix}")
}

/// The names the resources of the page have for what the content of a mark uses.
pub struct Names<'a> {
    pub layer: &'a str,
    pub state: Option<&'a str>,
    pub font: Option<&'a str>,
    pub image: Option<&'a str>,
}

/// The content stream of one mark, drawn in the coordinates of the page as shown: `size` wide and
/// high with the origin at its bottom left, which `matrix` takes to the page.
pub fn content(
    mark: &Mark,
    size: (f32, f32),
    matrix: [f32; 6],
    names: &Names,
    font: Option<&EmbeddedFont>,
) -> String {
    let look = &mark.look;
    let (width, height) = size;
    let matrix = matrix.map(num).join(" ");
    let mut out = format!("/OC /{} BDC\nq\n{matrix} cm\n", names.layer);
    if let Some(state) = names.state {
        let _ = writeln!(out, "/{state} gs");
    }
    let (sin, cos) = f32::from(look.angle).to_radians().sin_cos();
    // The middle of the page, turned.
    let middle = format!(
        "{} {} {} {} {} {} cm",
        num(cos),
        num(sin),
        num(-sin),
        num(cos),
        num(width / 2.0),
        num(height / 2.0)
    );
    if let (Some((image, percent)), Some(name)) = (&look.image, names.image) {
        let (w, h) = image.shown_size();
        let wide = width * f32::from(*percent) / 100.0;
        let high = wide * h as f32 / w.max(1) as f32;
        let [a, b, c, d, e, f] = image.matrix();
        let _ = writeln!(
            out,
            "{middle}\n{} 0 0 {} {} {} cm\n{a} {b} {c} {d} {e} {f} cm\n/{name} Do",
            num(wide),
            num(high),
            num(-wide / 2.0),
            num(-high / 2.0)
        );
    } else if let (Some(embedded), Some(name)) = (font, names.font) {
        let face = look.font.face();
        let points = look.size as f32 / 10.0;
        let [mx, my] = look.margin.map(|m| m as f32 / 10.0);
        let _ = writeln!(out, "{} rg", colour(look.color));
        for (place, text) in &mark.texts {
            let long = look.font.widest_line(text, points, f32::MAX);
            let top = height - my - points * 0.8;
            let centre = (width - long) / 2.0;
            let right = width - mx - long;
            let (x, y) = match place {
                Place::TopLeft => (mx, top),
                Place::TopCentre => (centre, top),
                Place::TopRight => (right, top),
                Place::BottomLeft => (mx, my),
                Place::BottomCentre => (centre, my),
                Place::BottomRight => (right, my),
                Place::Middle => (-long / 2.0, -points * 0.35),
            };
            let turned = if *place == Place::Middle {
                format!("q\n{middle}\n")
            } else {
                "q\n".to_owned()
            };
            let _ = writeln!(
                out,
                "{turned}BT\n/{name} {} Tf\n{} {} Td\n<{}> Tj\nET\nQ",
                num(points),
                num(x),
                num(y),
                embedded.encode(&face, text)
            );
        }
    }
    out.push_str("Q\nEMC\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macros_are_replaced_and_other_braces_stay() {
        let values = Values {
            page: 3,
            pages: 12,
            date: "2026-12-16",
            name: "a {page} b.pdf",
            bates: bates("AB-", 7, 6, "-x"),
        };
        assert_eq!(
            resolve("{page}/{pages} {date} {bates} {other} {", &values),
            "3/12 2026-12-16 AB-000007-x {other} {"
        );
        // A value is not looked into again.
        assert_eq!(resolve("{name}", &values), "a {page} b.pdf");
    }
}
