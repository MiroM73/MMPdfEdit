//! Stamps in the file (#99): `/Stamp` annotations. Ours get an appearance that draws the picture
//! or the framed text; one that is read back, or comes from another program, keeps the appearance
//! it has and only its box is written again.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::annot::{PageGeometry, UserRect};
use super::appearance::{EmbeddedFont, Font, colour, compressed, number as num};
use super::edit_parse as parse;
use super::picture::EncodedImage;
use super::stamp::{FRAME, LABEL_SIZE, LINE_SIZE, Stamp, StampLook, text_layout};
use super::text::TextRect;

/// The image objects written so far: a picture used twice is in the file once.
pub type Images = HashMap<*const EncodedImage, ObjectId>;

/// The value of `/Subj`.
pub fn subject(stamp: &Stamp) -> &'static str {
    match stamp.look {
        StampLook::Image(_) => "Image",
        StampLook::Text { .. } | StampLook::Kept(_) => "Stamp",
    }
}

/// The keys that say where a stamp is and, for a new one, how it looks.
pub fn set_entries(dict: &mut Dictionary, stamp: &Stamp, rect: UserRect) {
    dict.set(
        "Rect",
        [rect.x0, rect.y0, rect.x1, rect.y1]
            .map(Object::from)
            .to_vec(),
    );
    dict.set("Type", "Annot");
    dict.set("Subtype", "Stamp");
    if stamp.opacity < 1.0 {
        dict.set("CA", stamp.opacity);
    }
}

/// The appearance of a new stamp; `None` for one that keeps the appearance of the file.
/// `font` is the embedded font of a text stamp.
pub fn appearance(
    doc: &mut Document,
    stamp: &Stamp,
    geometry: PageGeometry,
    font: Option<(&Font, &EmbeddedFont)>,
    images: &mut Images,
) -> Option<ObjectId> {
    // The box as it is shown: the content is drawn upright in it.
    let r: TextRect = stamp.rect;
    let (width, height) = (r.x1 - r.x0, r.y1 - r.y0);
    let mut resources = Dictionary::new();
    let mut content = String::from("q\n");
    if stamp.opacity < 1.0 {
        content.push_str("/GS0 gs\n");
        resources.set(
            "ExtGState",
            dictionary! { "GS0" => dictionary! {
                "Type" => "ExtGState", "ca" => stamp.opacity, "CA" => stamp.opacity,
            } },
        );
    }
    match &stamp.look {
        StampLook::Kept(_) => return None,
        StampLook::Image(image) => {
            let id = *images
                .entry(Arc::as_ptr(image))
                .or_insert_with(|| image.add_to(doc));
            resources.set("XObject", dictionary! { "Im" => id });
            let [a, b, c, d, e, f] = image.matrix();
            let _ = writeln!(
                content,
                "{} 0 0 {} 0 0 cm {a} {b} {c} {d} {e} {f} cm /Im Do",
                num(width),
                num(height)
            );
        }
        StampLook::Text {
            label, line, color, ..
        } => {
            let (font, embedded) = font?;
            resources.set("Font", dictionary! { "F1" => embedded.id });
            let layout = text_layout(font, label, line);
            let _ = writeln!(
                content,
                "{} 0 0 {} 0 0 cm",
                num(width / layout.width),
                num(height / layout.height)
            );
            let _ = writeln!(content, "{0} RG {0} rg {1} w", colour(*color), num(FRAME));
            rounded(&mut content, layout.width, layout.height);
            content.push_str("BT\n");
            let face = font.face();
            for (text, size, at) in [
                (label, LABEL_SIZE, layout.label),
                (line, LINE_SIZE, layout.line),
            ] {
                let hex = embedded.encode(&face, text);
                if !hex.is_empty() {
                    let _ = writeln!(
                        content,
                        "/F1 {} Tf 1 0 0 1 {} {} Tm <{hex}> Tj",
                        num(size),
                        num(at.0),
                        num(at.1)
                    );
                }
            }
            content.push_str("ET\n");
        }
    }
    content.push_str("Q\n");
    let matrix: Vec<Object> = geometry.rotate.matrix().map(Object::Integer).to_vec();
    Some(doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), width.into(), height.into()],
            "Matrix" => matrix,
            "Resources" => resources,
        },
        content.into_bytes(),
    )))
}

/// Strokes a frame with rounded corners just inside `width` × `height`.
fn rounded(content: &mut String, width: f32, height: f32) {
    let (x0, y0) = (FRAME / 2.0, FRAME / 2.0);
    let (x1, y1) = (width - FRAME / 2.0, height - FRAME / 2.0);
    let r = 6.0f32.min(width / 4.0).min(height / 4.0);
    // The control points of a quarter circle.
    let k = r * 0.45;
    let _ = writeln!(
        content,
        "{} {} m {} {} l",
        num(x0 + r),
        num(y0),
        num(x1 - r),
        num(y0)
    );
    for (a, b, to, next) in [
        ((x1 - k, y0), (x1, y0 + k), (x1, y0 + r), (x1, y1 - r)),
        ((x1, y1 - k), (x1 - k, y1), (x1 - r, y1), (x0 + r, y1)),
        ((x0 + k, y1), (x0, y1 - k), (x0, y1 - r), (x0, y0 + r)),
        ((x0, y0 + k), (x0 + k, y0), (x0 + r, y0), (x0 + r, y0)),
    ] {
        let _ = writeln!(
            content,
            "{} {} {} {} {} {} c {} {} l",
            num(a.0),
            num(a.1),
            num(b.0),
            num(b.1),
            num(to.0),
            num(to.1),
            num(next.0),
            num(next.1)
        );
    }
    content.push_str("h S\n");
}

/// The opacity of a `/Stamp` that has an appearance to keep, and the object of that appearance;
/// `None` for one without.
pub fn read(doc: &Document, dict: &Dictionary) -> Option<(f32, Option<ObjectId>)> {
    let ap = parse::get(doc, dict, b"AP")?.as_dict().ok()?;
    parse::get(doc, ap, b"N")?.as_stream().ok()?;
    let opacity = parse::get(doc, dict, b"CA")
        .and_then(|o| o.as_float().ok())
        .unwrap_or(1.0);
    let object = ap.get(b"N").and_then(Object::as_reference).ok();
    Some((opacity.clamp(0.0, 1.0), object))
}
