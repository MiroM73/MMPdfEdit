//! A page that becomes a picture of itself (#108), with the areas painted over in the pixels.

use lopdf::{Dictionary, Document, Stream, dictionary};

use super::geom::Rect;
use super::lexer::number;
use crate::pdf::annot::{PageGeometry, UserRect};
use crate::pdf::edit::EditError;
use crate::pdf::edit_parse::page_geometry;

const JPEG_QUALITY: u8 = 90;

/// A picture of a page **as it is shown** (its crop box, turned by its `/Rotate`), without its
/// annotations: they stay annotations. Three bytes (red, green, blue) for a pixel, the top row
/// first. The areas need not be painted over, [`super::apply`] does it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

fn geometry(doc: &Document, page: &Dictionary) -> PageGeometry {
    page_geometry(doc, page)
}

/// The matrix (as text) that puts the picture where the page is shown.
pub fn placement(doc: &Document, page: &Dictionary) -> String {
    let geometry = geometry(doc, page);
    let (w, h) = geometry.view_size();
    let (o, x, y) = (
        geometry.to_user(0.0, h),
        geometry.to_user(w, h),
        geometry.to_user(0.0, 0.0),
    );
    [x.0 - o.0, x.1 - o.1, y.0 - o.0, y.1 - o.1, o.0, o.1]
        .map(|v| number(v.into()))
        .join(" ")
}

/// The picture object of a page with the areas black.
pub fn picture(
    doc: &Document,
    page: &Dictionary,
    raster: &Raster,
    areas: &[Rect],
) -> Result<Stream, EditError> {
    let (width, height) = (raster.width as usize, raster.height as usize);
    let size = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(3))
        .filter(|&n| n > 0);
    if size != Some(raster.rgb.len()) {
        return Err(EditError::Engine("the picture of a page is damaged".into()));
    }
    let geometry = geometry(doc, page);
    let (w, h) = geometry.view_size();
    let (sx, sy) = (width as f64 / f64::from(w), height as f64 / f64::from(h));
    let mut rgb = raster.rgb.clone();
    for area in areas {
        let rect = geometry.rect_to_view(UserRect {
            x0: area.x0 as f32,
            y0: area.y0 as f32,
            x1: area.x1 as f32,
            y1: area.y1 as f32,
        });
        // One pixel more on every side: it is the mean of what is around its middle.
        let range = |a: f32, b: f32, scale: f64, max: usize| {
            let at = |v: f64| v.clamp(0.0, max as f64) as usize;
            let low = (f64::from(a) * scale).floor() - 1.0;
            let high = (f64::from(b) * scale).ceil() + 1.0;
            at(low)..at(high)
        };
        let columns = range(rect.x0, rect.x1, sx, width);
        for row in range(rect.y0, rect.y1, sy, height) {
            let start = row * width * 3;
            rgb[start + columns.start * 3..start + columns.end * 3].fill(0);
        }
    }
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Image",
        "Width" => width as i64,
        "Height" => height as i64,
        "ColorSpace" => "DeviceRGB",
        "BitsPerComponent" => 8,
    };
    let write = |e: String| EditError::Write(e);
    let exact =
        super::images::deflated(&rgb).map_err(|_| write("the picture is too big".into()))?;
    // Text is small and sharp without losses; a photograph would be many times larger.
    let photo = match (u16::try_from(width), u16::try_from(height)) {
        (Ok(width), Ok(height)) => {
            let mut out = Vec::new();
            jpeg_encoder::Encoder::new(&mut out, JPEG_QUALITY)
                .encode(&rgb, width, height, jpeg_encoder::ColorType::Rgb)
                .map_err(|e| write(e.to_string()))?;
            Some(out).filter(|out| out.len() < exact.len() / 2)
        }
        _ => None,
    };
    let (filter, data) = match photo {
        Some(data) => ("DCTDecode", data),
        None => ("FlateDecode", exact),
    };
    dict.set("Filter", filter);
    let mut stream = Stream::new(dict, data);
    stream.allows_compression = false;
    Ok(stream)
}
