//! Which of the objects that were removed or replaced have to stay (#108), because another page, a
//! form that was not touched or an annotation still draws them. All others leave the file, also
//! where something still names them: resource dictionaries are shared by pages that use only a part
//! of them, and a name that nobody draws keeps the whole object in the file.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::drawn::{Found, Scan, resources_of};
use crate::pdf::edit_parse::get;

/// The keys that lead up or sideways in the document, not to what an object is made of.
const ASIDE: [&[u8]; 8] = [
    b"Parent",
    b"P",
    b"Dest",
    b"IRT",
    b"Prev",
    b"Next",
    b"Pg",
    b"StructTreeRoot",
];

/// Whether an object is a part of the document and nothing that is drawn. The keys above are also
/// good names for a picture or a font in a dictionary of resources.
fn is_structure(doc: &Document, id: ObjectId) -> bool {
    let Ok(dict) = doc.get_dictionary(id) else {
        return false;
    };
    let kind = dict.get(b"Type").and_then(Object::as_name).ok();
    let typed = matches!(
        kind,
        Some(
            b"Page"
                | b"Pages"
                | b"Catalog"
                | b"StructElem"
                | b"StructTreeRoot"
                | b"Annot"
                | b"Outlines"
                | b"Bead"
                | b"Action"
        )
    );
    let has = |keys: &[&[u8]]| keys.iter().all(|key| dict.has(key));
    typed
        || [b"Rect", &b"Kids"[..], b"MediaBox", b"Contents"]
            .iter()
            .any(|key| dict.has(key))
        || has(&[b"Title", b"Parent"])
        || has(&[b"S", b"P"])
}

fn references(doc: &Document, object: &Object, add: &mut impl FnMut(ObjectId)) {
    match object {
        Object::Reference(id) => add(*id),
        Object::Array(list) => list.iter().for_each(|o| references(doc, o, add)),
        Object::Dictionary(dict) => in_dictionary(doc, dict, add),
        Object::Stream(stream) => in_dictionary(doc, &stream.dict, add),
        _ => {}
    }
}

fn in_dictionary(doc: &Document, dict: &Dictionary, add: &mut impl FnMut(ObjectId)) {
    for (key, value) in dict {
        let aside = ASIDE.contains(&&key[..])
            && value
                .as_reference()
                .map_or(true, |id| is_structure(doc, id));
        if !aside {
            references(doc, value, add);
        }
    }
}

/// The objects of `targets` that are still drawn.
pub fn live(doc: &Document, pages: &[ObjectId], targets: &HashSet<ObjectId>) -> HashSet<ObjectId> {
    let mut live = HashSet::new();
    if targets.is_empty() {
        return live;
    }
    // The fonts of the form: the values of its fields are written with them. Nothing else of its
    // resources counts, which may be those of the pages, and no glyphs that are drawings.
    let form = doc.catalog().ok().and_then(|c| get(doc, c, b"AcroForm"));
    let shared = form.and_then(|f| get(doc, f.as_dict().ok()?, b"DR")?.as_dict().ok());
    let fonts = shared.and_then(|r| get(doc, r, b"Font")?.as_dict().ok());
    for (_, font) in fonts.into_iter().flatten() {
        let Ok(id) = font.as_reference() else {
            continue;
        };
        let drawn = doc.get_dictionary(id).is_ok_and(|d| d.has(b"CharProcs"));
        if targets.contains(&id) && !drawn {
            live.insert(id);
        }
    }

    // The objects that lead to a target, directly or not: nothing else has to be read.
    let mut back: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    for (&id, object) in &doc.objects {
        references(doc, object, &mut |to| back.entry(to).or_default().push(id));
    }
    let mut leading = HashSet::new();
    let mut waiting: Vec<ObjectId> = targets.iter().copied().collect();
    while let Some(id) = waiting.pop() {
        if leading.insert(id) {
            waiting.extend(back.get(&id).into_iter().flatten());
        }
    }
    let mut known: HashMap<ObjectId, bool> = HashMap::new();
    let mut scan = Scan {
        doc,
        matters: |holder| {
            *known.entry(holder).or_insert_with(|| {
                let mut found = false;
                if let Some(resources) = resources_of(doc, holder) {
                    in_dictionary(doc, resources, &mut |id| found |= leading.contains(&id));
                }
                found
            })
        },
        seen: HashSet::new(),
    };
    for &page in pages {
        if live.len() == targets.len() {
            break;
        }
        scan.page(page, &mut |found| {
            if let Found::Object(id) = found
                && targets.contains(&id)
            {
                live.insert(id);
            }
        });
    }
    live
}
