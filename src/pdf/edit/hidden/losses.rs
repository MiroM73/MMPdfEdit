//! What repeats something that was removed (#184): a text around a form that lost a part, the value of a
//! field whose appearance did, the small picture of a page.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::Reason;
use super::annots::{Gone, of_page};
use super::walk::{Results, Walker};
use crate::pdf::edit::redact::annots::{Fields, drawn_by};
use crate::pdf::edit_parse::{get, resolve};

/// How deep the tree of form fields may be.
const MAX_FIELDS: usize = 64;

/// The streams, fonts and pages that lost something themselves or by what they draw.
pub fn spread(results: &Results) -> HashSet<ObjectId> {
    let mut drawn_by: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    for &(drawer, drawn) in &results.draws {
        drawn_by.entry(drawn).or_default().push(drawer);
    }
    let mut less = HashSet::new();
    let mut waiting: Vec<ObjectId> = results.less.iter().copied().collect();
    while let Some(id) = waiting.pop() {
        if less.insert(id) {
            waiting.extend(drawn_by.remove(&id).unwrap_or_default());
        }
    }
    less
}

/// The annotations that stay and lost a part of what they look like. One with a text that may say the
/// same is refused: nobody can tell what of the text was seen.
pub fn annotations(
    walker: &mut Walker,
    order: &[ObjectId],
    gone: &Gone,
    lost: impl Fn(ObjectId) -> bool,
) -> HashSet<ObjectId> {
    let doc = walker.doc;
    let mut found = HashSet::new();
    let mut tree = None;
    let mut seen = HashSet::new();
    for &page in order.iter().filter(|page| seen.insert(**page)) {
        for (id, annot) in of_page(doc, page) {
            if id.is_some_and(|id| gone.ids.contains(&id))
                || !drawn_by(doc, annot).into_iter().any(&lost)
            {
                continue;
            }
            found.extend(id);
            let tree = tree.get_or_insert_with(|| Fields::read(doc));
            if has_text(doc, tree, id, annot) {
                walker.refuse(Reason::Unusual, Some(page));
            }
        }
    }
    found
}

/// Whether an annotation or its field has a text that may be in its appearance.
fn has_text(doc: &Document, tree: &Fields, id: Option<ObjectId>, annot: &Dictionary) -> bool {
    let says = |dict: &Dictionary, keys: &[&[u8]]| {
        let mut values = keys.iter().filter_map(|key| get(doc, dict, key));
        values.any(|value| match value {
            Object::String(text, _) => !text.is_empty(),
            Object::Array(list) => !list.is_empty(),
            // A text as a stream, a signature with its reason and place.
            Object::Stream(_) | Object::Dictionary(_) => true,
            _ => false,
        })
    };
    let captions = get(doc, annot, b"MK").and_then(|o| o.as_dict().ok());
    if says(annot, &[b"Contents", b"RC", b"Subj", b"OverlayText"])
        || captions.is_some_and(|dict| says(dict, &[b"CA", b"RC", b"AC"]))
    {
        return true;
    }
    if get(doc, annot, b"Subtype").and_then(|o| o.as_name().ok()) != Some(b"Widget") {
        return false;
    }
    // The XML form (XFA) has the values of all fields.
    let form = doc
        .catalog()
        .ok()
        .and_then(|root| get(doc, root, b"AcroForm"));
    if form.is_some_and(|form| form.as_dict().is_ok_and(|form| form.has(b"XFA"))) {
        return true;
    }
    let (mut dict, mut at) = (annot, id);
    for _ in 0..MAX_FIELDS {
        if says(dict, &[b"V", b"DV", b"RV", b"Opt"]) {
            return true;
        }
        let Some((id, above)) = at.and_then(|id| tree.parent(doc, id)) else {
            return false;
        };
        (dict, at) = (above, Some(id));
    }
    true
}

/// The pages that do not look as they did, for a program that shows what is hidden: their small
/// pictures go.
pub fn thumbnails(doc: &mut Document, order: &[ObjectId], lost: impl Fn(ObjectId) -> bool) {
    for &page in order {
        if doc
            .get_dictionary(page)
            .is_ok_and(|page| page.has(b"Thumb"))
            && let Ok(dict) = doc.get_dictionary_mut(page)
            && lost(page)
        {
            dict.remove(b"Thumb");
        }
    }
}

/// The pictures that are a mask of another one: their own layer does not count.
pub fn masks<'a>(doc: &Document, ids: impl Iterator<Item = &'a ObjectId>) -> HashSet<ObjectId> {
    let mut found = HashSet::new();
    for id in ids {
        if let Ok(Object::Stream(stream)) = doc.get_object(*id) {
            for key in [&b"SMask"[..], b"Mask"] {
                let mask = stream.dict.get(key).and_then(Object::as_reference);
                let picture = |id: &ObjectId| {
                    let object = Object::Reference(*id);
                    resolve(doc, &object).is_some_and(|o| o.as_stream().is_ok())
                };
                found.extend(mask.ok().filter(picture));
            }
        }
    }
    found
}
