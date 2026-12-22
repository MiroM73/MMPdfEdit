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
use super::stamp::{
    FRAME, LABEL_SIZE, LINE_SIZE, Stamp, StampLook, boxed_in, normalised, same_angle, text_layout,
    turned_bounds,
};
use super::stamp_form::StampForm;
use super::text::TextRect;

/// The image and form objects written so far: a picture used twice is in the file once.
#[derive(Default)]
pub struct Images {
    pictures: HashMap<*const EncodedImage, ObjectId>,
    forms: HashMap<*const StampForm, ObjectId>,
}

impl Images {
    pub fn new() -> Self {
        Self::default()
    }
}

/// The value of `/Subj`.
pub fn subject(stamp: &Stamp) -> &'static str {
    match stamp.look {
        StampLook::Image(_) => "Image",
        StampLook::Text { .. } | StampLook::Form(_) | StampLook::Kept(_) => "Stamp",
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
    // The turn (#132): `/Rect` is the box of the turned stamp, this says what it was made of.
    if stamp.angle == 0.0 {
        dict.remove(b"MMStamp");
    } else {
        let (w, h) = (stamp.rect.x1 - stamp.rect.x0, stamp.rect.y1 - stamp.rect.y0);
        dict.set(
            "MMStamp",
            dictionary! {
                "Angle" => stamp.angle,
                "Size" => vec![Object::from(w), Object::from(h)],
            },
        );
    }
}

/// The turn of a stamp we wrote (`/MMStamp`) and its unturned box, when they agree with `shown`,
/// the box the file gives it (view coordinates): a program that moved it keeps them, one that
/// resized it makes them void (angle 0, the box as it is).
pub fn read_turn(doc: &Document, dict: &Dictionary, shown: TextRect) -> (f32, TextRect) {
    let none = (0.0, shown);
    let Some(own) = parse::get(doc, dict, b"MMStamp").and_then(|o| o.as_dict().ok()) else {
        return none;
    };
    let angle = parse::get(doc, own, b"Angle").and_then(|o| parse::number(doc, o));
    let size = parse::get(doc, own, b"Size").and_then(|o| parse::numbers(doc, o));
    let (Some(angle), Some([w, h])) = (angle, size.as_deref()) else {
        return none;
    };
    let angle = normalised(angle);
    if angle == 0.0 || !(*w > 0.0 && *h > 0.0) || *w > 1e6 || *h > 1e6 {
        return none;
    }
    let unturned = boxed_in(shown, (*w, *h));
    let b = turned_bounds(unturned, angle);
    let near = |a: f32, b: f32| (a - b).abs() <= 0.5 + 0.005 * a.abs().max(b.abs());
    if near(b.x1 - b.x0, shown.x1 - shown.x0) && near(b.y1 - b.y0, shown.y1 - shown.y0) {
        (angle, unturned)
    } else {
        none
    }
}

/// The matrix that puts a form of the box `bbox` and `/Matrix` `matrix` into `target`, as readers
/// do for an annotation (PDF 1.7, 12.5.5): the transformed box is stretched to the rectangle.
pub fn fit_form(bbox: [f32; 4], matrix: [f32; 6], target: [f32; 4]) -> Option<[f32; 6]> {
    let [x0, y0, x1, y1] = bbox;
    let [a, b, c, d, e, f] = matrix;
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
        .map(|(x, y)| (a * x + c * y + e, b * x + d * y + f));
    let low = |v: fn(&(f32, f32)) -> f32| corners.iter().map(v).fold(f32::MAX, f32::min);
    let high = |v: fn(&(f32, f32)) -> f32| corners.iter().map(v).fold(f32::MIN, f32::max);
    let (left, bottom) = (low(|p| p.0), low(|p| p.1));
    let (width, height) = (high(|p| p.0) - left, high(|p| p.1) - bottom);
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let (sx, sy) = (
        (target[2] - target[0]) / width,
        (target[3] - target[1]) / height,
    );
    Some([
        sx,
        0.0,
        0.0,
        sy,
        target[0] - left * sx,
        target[1] - bottom * sy,
    ])
}

/// The box and matrix of a form object.
pub(crate) fn form_geometry(doc: &Document, form: ObjectId) -> Option<([f32; 4], [f32; 6])> {
    let dict = &doc.get_object(form).ok()?.as_stream().ok()?.dict;
    let bbox = parse::get(doc, dict, b"BBox")
        .and_then(|o| parse::numbers(doc, o))?
        .try_into()
        .ok()?;
    let matrix = parse::get(doc, dict, b"Matrix")
        .and_then(|o| parse::numbers(doc, o))
        .and_then(|m| m.try_into().ok())
        .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    Some((bbox, matrix))
}

/// The appearance a turned stamp of ours was made of, and the angle it is turned by; an
/// appearance of another program is its own inner one and turned by nothing.
pub fn inner_of(doc: &Document, form: ObjectId) -> (ObjectId, f32) {
    let own = doc
        .get_object(form)
        .ok()
        .and_then(|o| o.as_stream().ok())
        .and_then(|s| parse::get(doc, &s.dict, b"MMWrap")?.as_dict().ok());
    let inner = own.and_then(|d| {
        let id = d.get(b"Inner").and_then(Object::as_reference).ok()?;
        doc.get_object(id).ok()?.as_stream().ok()?;
        let angle = parse::get(doc, d, b"Angle").and_then(|o| parse::number(doc, o))?;
        Some((id, normalised(angle)))
    });
    inner.unwrap_or((form, 0.0))
}

/// A form that draws `inner` turned clockwise by `angle` about the middle of a box of `width` ×
/// `height` (user space); `inner` is in `doc` (new) or in `prev` (the file).
fn wrap(
    doc: &mut Document,
    prev: &Document,
    inner: ObjectId,
    (width, height): (f32, f32),
    angle: f32,
) -> Option<ObjectId> {
    let (bbox, matrix) = form_geometry(doc, inner).or_else(|| form_geometry(prev, inner))?;
    let fit = fit_form(bbox, matrix, [0.0, 0.0, width, height])?;
    let content = format!("q\n{} cm\n/Orig Do\nQ\n", fit.map(num).join(" "));
    let (s, c) = angle.to_radians().sin_cos();
    // Clockwise on the page is against the turn of the axes.
    let matrix: Vec<Object> = [c, -s, s, c, 0.0, 0.0].map(Object::from).to_vec();
    Some(doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), width.into(), height.into()],
            "Matrix" => matrix,
            "Resources" => dictionary! { "XObject" => dictionary! { "Orig" => inner } },
            "MMWrap" => dictionary! { "Inner" => inner, "Angle" => angle },
        },
        content.into_bytes(),
    )))
}

/// The appearance of a new stamp, or of one of the file that was turned; `None` for one that keeps
/// the appearance it has. `prev` is the file, `original` the stamp as it was read from it (a
/// stamp is only drawn again when its angle differs from that of the appearance it has) and
/// `font` the embedded font of a text stamp.
pub fn appearance(
    doc: &mut Document,
    prev: &Document,
    stamp: &Stamp,
    original: Option<&Stamp>,
    geometry: PageGeometry,
    font: Option<(&Font, &EmbeddedFont)>,
    images: &mut Images,
) -> Option<ObjectId> {
    // The box in user space, as the page turns it.
    let user = geometry.rect_to_user(stamp.rect);
    let user_size = (user.width(), user.height());
    let upright = draw_upright(doc, stamp, geometry, font, images);
    match (&stamp.look, upright) {
        (StampLook::Kept(Some(id)), _) => {
            let (inner, there) = inner_of(prev, *id);
            let before = original
                .filter(|o| o.look == stamp.look)
                .map_or(there, |o| o.angle);
            if same_angle(before, stamp.angle) {
                return None;
            }
            if stamp.angle == 0.0 {
                return Some(inner);
            }
            wrap(doc, prev, inner, user_size, stamp.angle)
        }
        (StampLook::Kept(None), _) => None,
        (_, Some(form)) if stamp.angle == 0.0 => Some(form),
        (_, Some(form)) => wrap(doc, prev, form, user_size, stamp.angle),
        (_, None) => None,
    }
}

/// The appearance that draws a new stamp upright; `None` for one of the file.
fn draw_upright(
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
        // A form of another document is the whole appearance: it has its own box and matrix, and
        // readers fit it to the rectangle.
        StampLook::Form(form) => {
            let id = *images
                .forms
                .entry(Arc::as_ptr(form))
                .or_insert_with(|| form.add_to(doc));
            return Some(id);
        }
        StampLook::Image(image) => {
            let id = *images
                .pictures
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
