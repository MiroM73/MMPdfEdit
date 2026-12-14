//! *Save a Flattened Copy* (#102): the comments are drawn into the content of their pages and are
//! no annotations any more. Links and form fields (signatures among them) stay as they are.

use std::fmt::Write as _;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::EditError;
use super::pages::inherited_raw;
use crate::pdf::appearance::number;
use crate::pdf::edit_parse as parse;

const HIDDEN: i64 = 2;
const NO_ROTATE: i64 = 16;
const NO_VIEW: i64 = 32;

/// What is a comment: not a link, not a field, and nothing that plays.
const COMMENTS: [&[u8]; 16] = [
    b"Text",
    b"FreeText",
    b"Highlight",
    b"Underline",
    b"StrikeOut",
    b"Squiggly",
    b"Square",
    b"Circle",
    b"Line",
    b"Polygon",
    b"PolyLine",
    b"Ink",
    b"Stamp",
    b"FileAttachment",
    b"Caret",
    b"Popup",
];

/// The appearance stream an annotation shows now (`/AP /N`, picked by `/AS`).
fn appearance(doc: &Document, annot: &Dictionary) -> Option<ObjectId> {
    let ap = parse::get(doc, annot, b"AP")?.as_dict().ok()?;
    let normal = ap.get(b"N").ok()?;
    let shown = parse::resolve(doc, normal)?;
    if shown.as_stream().is_ok() {
        return normal.as_reference().ok();
    }
    let state = annot.get(b"AS").and_then(Object::as_name).ok()?;
    let id = shown.as_dict().ok()?.get(state).ok()?.as_reference().ok()?;
    doc.get_object(id).ok()?.as_stream().ok()?;
    Some(id)
}

/// The matrix that puts the form `form` into `rect` (PDF 1.7, 12.5.5): its box as its `/Matrix`
/// shows it is stretched to the rectangle of the annotation.
fn placement(doc: &Document, form: ObjectId, rect: [f32; 4]) -> Option<[f32; 6]> {
    let dict = &doc.get_object(form).ok()?.as_stream().ok()?.dict;
    let [x0, y0, x1, y1]: [f32; 4] = parse::get(doc, dict, b"BBox")
        .and_then(|o| parse::numbers(doc, o))?
        .try_into()
        .ok()?;
    let [a, b, c, d, e, f]: [f32; 6] = parse::get(doc, dict, b"Matrix")
        .and_then(|o| parse::numbers(doc, o))
        .and_then(|m| m.try_into().ok())
        .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
        .map(|(x, y)| (a * x + c * y + e, b * x + d * y + f));
    let low = |v: fn(&(f32, f32)) -> f32| corners.iter().map(v).fold(f32::MAX, f32::min);
    let high = |v: fn(&(f32, f32)) -> f32| corners.iter().map(v).fold(f32::MIN, f32::max);
    let (left, bottom) = (low(|p| p.0), low(|p| p.1));
    let (width, height) = (high(|p| p.0) - left, high(|p| p.1) - bottom);
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let (sx, sy) = ((rect[2] - rect[0]) / width, (rect[3] - rect[1]) / height);
    Some([sx, 0.0, 0.0, sy, rect[0] - left * sx, rect[1] - bottom * sy])
}

/// The turn of an annotation that stays upright on a page turned by `rotate` degrees: around its
/// top left corner, against the turn of the page.
fn upright(rotate: i64, rect: [f32; 4]) -> Option<[f32; 6]> {
    let (x, y) = (rect[0], rect[3]);
    let [a, b, c, d] = match rotate.rem_euclid(360) {
        90 => [0.0, 1.0, -1.0, 0.0],
        180 => [-1.0, 0.0, 0.0, -1.0],
        270 => [0.0, -1.0, 1.0, 0.0],
        _ => return None,
    };
    Some([a, b, c, d, x - a * x - c * y, y - b * x - d * y])
}

/// Draws the comments of every page of `pages` into it; how many there were.
pub(super) fn flatten(doc: &mut Document, pages: &[ObjectId]) -> Result<usize, EditError> {
    let damaged = || EditError::Unreadable("a page cannot be read".into());
    let mut count = 0;
    for &id in pages {
        let page = doc.get_dictionary(id).map_err(|_| damaged())?.clone();
        let Some(list) = parse::get(doc, &page, b"Annots").and_then(|o| o.as_array().ok()) else {
            continue;
        };
        let rotate = inherited_raw(doc, &page, b"Rotate")
            .as_ref()
            .and_then(|o| parse::number(doc, o))
            .map_or(0, |v| v as i64);
        let mut kept = Vec::new();
        // The drawing of each: its matrices, its form and its opacity.
        let mut drawn: Vec<(Vec<[f32; 6]>, ObjectId, f32)> = Vec::new();
        for item in list.clone() {
            let annot = parse::resolve(doc, &item).and_then(|o| o.as_dict().ok());
            let subtype = annot.and_then(|a| a.get(b"Subtype").and_then(Object::as_name).ok());
            let Some(annot) = annot.filter(|_| subtype.is_some_and(|s| COMMENTS.contains(&s)))
            else {
                kept.push(item);
                continue;
            };
            if subtype != Some(b"Popup") {
                count += 1;
            }
            let flags = annot.get(b"F").and_then(Object::as_i64).unwrap_or(0);
            if flags & (HIDDEN | NO_VIEW) != 0 || subtype == Some(b"Popup") {
                continue;
            }
            let rect = annot
                .get(b"Rect")
                .ok()
                .and_then(|r| parse::rectangle(doc, r));
            let (Some(rect), Some(form)) = (rect, appearance(doc, annot)) else {
                continue;
            };
            let rect = [rect.x0, rect.y0, rect.x1, rect.y1];
            let Some(place) = placement(doc, form, rect) else {
                continue;
            };
            let opacity = parse::get(doc, annot, b"CA")
                .and_then(|o| parse::number(doc, o))
                .map_or(1.0, |a| a.clamp(0.0, 1.0));
            let turn = (flags & NO_ROTATE != 0)
                .then(|| upright(rotate, rect))
                .flatten();
            drawn.push((turn.into_iter().chain([place]).collect(), form, opacity));
        }
        if kept.len() == list.len() {
            continue;
        }

        let mut page = page;
        if !drawn.is_empty() {
            draw(doc, &mut page, &drawn)?;
        }
        if kept.is_empty() {
            page.remove(b"Annots");
        } else {
            page.set("Annots", kept);
        }
        doc.objects.insert(id, Object::Dictionary(page));
    }
    Ok(count)
}

/// Appends the forms to the content of a page. The old streams are not touched, and the resources
/// become the page's own (they are often shared or inherited).
fn draw(
    doc: &mut Document,
    page: &mut Dictionary,
    drawn: &[(Vec<[f32; 6]>, ObjectId, f32)],
) -> Result<(), EditError> {
    let own = |doc: &Document, dict: &Dictionary, key: &[u8]| {
        parse::get(doc, dict, key)
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default()
    };
    let inherited = inherited_raw(doc, page, b"Resources");
    let mut resources = inherited
        .as_ref()
        .and_then(|o| parse::resolve(doc, o))
        .and_then(|o| o.as_dict().ok())
        .cloned()
        .unwrap_or_default();
    let mut forms = own(doc, &resources, b"XObject");
    let mut states = own(doc, &resources, b"ExtGState");
    let mut content = String::from("\nQ\n");
    let mut next = 0;
    for (matrices, form, opacity) in drawn {
        let name = loop {
            next += 1;
            let name = format!("MMFlat{next}");
            if !forms.has(name.as_bytes()) && !states.has(name.as_bytes()) {
                break name;
            }
        };
        content.push_str("q\n");
        if *opacity < 1.0 {
            let state = dictionary! { "Type" => "ExtGState", "ca" => *opacity, "CA" => *opacity };
            states.set(name.as_bytes(), state);
            let _ = writeln!(content, "/{name} gs");
        }
        for m in matrices {
            let m = m.map(number).join(" ");
            let _ = writeln!(content, "{m} cm");
        }
        let _ = writeln!(content, "/{name} Do\nQ");
        forms.set(name.as_bytes(), *form);
        // A form drawn by name has to say what it is.
        let object = doc
            .get_object_mut(*form)
            .and_then(Object::as_stream_mut)
            .map_err(|e| EditError::Write(e.to_string()))?;
        object.dict.set("Type", "XObject");
        object.dict.set("Subtype", "Form");
    }
    resources.set("XObject", forms);
    if !states.is_empty() {
        resources.set("ExtGState", states);
    }
    page.set("Resources", resources);

    let before = doc.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let after = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
    let mut contents = vec![Object::Reference(before)];
    match page.get(b"Contents") {
        Ok(Object::Array(parts)) => contents.extend(parts.clone()),
        Ok(Object::Reference(part)) => match doc.get_object(*part) {
            Ok(Object::Array(parts)) => contents.extend(parts.clone()),
            _ => contents.push(Object::Reference(*part)),
        },
        _ => {}
    }
    contents.push(Object::Reference(after));
    page.set("Contents", contents);
    Ok(())
}
