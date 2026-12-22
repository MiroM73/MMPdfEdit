//! *Save a Flattened Copy* (#102, #123): the comments, the form, or both are drawn into the content
//! of their pages and are no annotations any more. Links stay as they are; form fields (signatures
//! among them) stay unless the form is flattened. A widget is drawn as its appearance shows it (picked
//! by `/AS`); the caller removes the `/AcroForm`.

use std::fmt::Write as _;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::EditError;
use super::clean::Flatten;
use super::pages::inherited_raw;
use crate::pdf::appearance::number;
use crate::pdf::edit_parse as parse;
use crate::pdf::form;
use crate::pdf::stamp_ap;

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
pub(super) fn appearance(doc: &Document, annot: &Dictionary) -> Option<ObjectId> {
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
    let (bbox, matrix) = stamp_ap::form_geometry(doc, form)?;
    stamp_ap::fit_form(bbox, matrix, rect)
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

/// How many filled fields of the widgets on `pages` have no appearance to draw: they would lose
/// their value silently.
fn without_look(doc: &Document, pages: &[ObjectId]) -> usize {
    let mut count = 0;
    for &id in pages {
        let list = doc
            .get_dictionary(id)
            .ok()
            .and_then(|page| parse::get(doc, page, b"Annots"))
            .and_then(|o| o.as_array().ok());
        for item in list.into_iter().flatten() {
            let Some(annot) = parse::resolve(doc, item).and_then(|o| o.as_dict().ok()) else {
                continue;
            };
            let widget = annot.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget");
            let flags = annot.get(b"F").and_then(Object::as_i64).unwrap_or(0);
            if !widget || flags & (HIDDEN | NO_VIEW) != 0 || appearance(doc, annot).is_some() {
                continue;
            }
            let chain = form::chain(doc, annot);
            let has_value = match form::inherited(doc, &chain, b"FT").and_then(|o| o.as_name().ok())
            {
                Some(b"Tx" | b"Ch") => match form::inherited(doc, &chain, b"V") {
                    Some(Object::Array(items)) => !items.is_empty(),
                    Some(value @ Object::String(..)) => lopdf::decode_text_string(value)
                        .map(|t| !t.is_empty())
                        .unwrap_or(true),
                    _ => false,
                },
                // A check box that is on and has no picture of it.
                Some(b"Btn") => annot
                    .get(b"AS")
                    .and_then(Object::as_name)
                    .is_ok_and(|state| state != form::OFF.as_bytes()),
                _ => false,
            };
            count += usize::from(has_value);
        }
    }
    count
}

/// Draws the annotations `what` names of every page of `pages` into it; how many there were.
pub(super) fn flatten(
    doc: &mut Document,
    pages: &[ObjectId],
    what: Flatten,
) -> Result<usize, EditError> {
    let damaged = || EditError::Unreadable("a page cannot be read".into());
    let mut count = 0;
    if what.form {
        let lost = without_look(doc, pages);
        if lost > 0 {
            return Err(EditError::NoLook(lost));
        }
    }
    // What a widget's appearance may name without having it: the fonts of the form.
    let resources = form::acro_form(doc)
        .and_then(|acro| parse::get(doc, acro, b"DR"))
        .and_then(|o| o.as_dict().ok())
        .cloned();
    let mut needs_resources: Vec<ObjectId> = Vec::new();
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
            let comment = subtype.is_some_and(|s| COMMENTS.contains(&s));
            let widget = subtype == Some(b"Widget");
            let Some(annot) = annot.filter(|_| (what.comments && comment) || (what.form && widget))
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
            if widget {
                needs_resources.push(form);
            }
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

        // An appearance without resources of its own takes the ones of the form (`/DR`).
        if let Some(dr) = &resources {
            for form in needs_resources.drain(..) {
                if let Ok(stream) = doc.get_object_mut(form).and_then(Object::as_stream_mut)
                    && !stream.dict.has(b"Resources")
                {
                    stream.dict.set("Resources", dr.clone());
                }
            }
        }
        needs_resources.clear();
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
