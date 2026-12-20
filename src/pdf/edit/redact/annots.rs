//! Annotations under an area (#108): they go as a whole, with everything that repeats what they
//! say – the popup, the replies, and for a form field all its widgets and its value.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::Removed;
use super::geom::{Matrix, Point, Rect, meets_any};
use crate::pdf::edit_parse::{self as parse, get, numbers, resolve};

/// How deep the tree of form fields may be.
const MAX_FIELDS: usize = 64;

/// What goes.
#[derive(Default)]
pub struct Gone {
    /// The annotations, fields and popups that are objects of their own.
    pub ids: HashSet<ObjectId>,
    /// Annotations written into the list of their page, by page and place.
    direct: HashSet<(ObjectId, usize)>,
    pub removed: Removed,
}

struct Item {
    page: ObjectId,
    place: usize,
    id: Option<ObjectId>,
    dict: Dictionary,
}

fn reference(dict: &Dictionary, key: &[u8]) -> Option<ObjectId> {
    dict.get(key).ok()?.as_reference().ok()
}

fn kind<'a>(doc: &'a Document, dict: &'a Dictionary) -> &'a [u8] {
    get(doc, dict, b"Subtype")
        .and_then(|o| o.as_name().ok())
        .unwrap_or_default()
}

/// The annotations of all pages.
fn items(doc: &Document, pages: &[ObjectId]) -> Vec<Item> {
    let mut list = Vec::new();
    for &page in pages {
        let Ok(dict) = doc.get_dictionary(page) else {
            continue;
        };
        let annots = get(doc, dict, b"Annots").and_then(|o| o.as_array().ok());
        for (place, object) in annots.into_iter().flatten().enumerate() {
            if let Some(dict) = resolve(doc, object).and_then(|o| o.as_dict().ok()) {
                list.push(Item {
                    page,
                    place,
                    id: object.as_reference().ok(),
                    dict: dict.clone(),
                });
            }
        }
    }
    list
}

/// Whether an annotation is in an area. One whose place cannot be read counts as such.
fn is_hit(doc: &Document, dict: &Dictionary, rotate: i64, areas: &[Rect]) -> bool {
    let Some(rect) = dict
        .get(b"Rect")
        .ok()
        .and_then(|o| parse::rectangle(doc, o))
    else {
        return true;
    };
    let rect = Rect::from(rect);
    if meets_any(&rect.corners(), areas) {
        return true;
    }
    // One that stays upright on a turned page is drawn turned around its top left corner.
    let flags = get(doc, dict, b"F")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    if flags & parse::NO_ROTATE != 0 && rotate != 0 {
        let (sin, cos) = (rotate as f64).to_radians().sin_cos();
        let turn = Matrix([cos, sin, -sin, cos, 0.0, 0.0]);
        let place = Matrix::translate(-rect.x0, -rect.y1)
            .then(turn)
            .then(Matrix::translate(rect.x0, rect.y1));
        if meets_any(&place.quad(rect), areas) {
            return true;
        }
    }
    // The points of its drawing may be outside of its rectangle.
    let mut groups: Vec<Vec<f32>> = Vec::new();
    for key in [&b"QuadPoints"[..], b"L", b"CL", b"Vertices"] {
        if let Some(values) = dict.get(key).ok().and_then(|o| numbers(doc, o)) {
            let size = if key == b"QuadPoints" { 8 } else { usize::MAX };
            groups.extend(values.chunks(size).map(<[f32]>::to_vec));
        }
    }
    let ink = get(doc, dict, b"InkList").and_then(|o| o.as_array().ok());
    groups.extend(ink.into_iter().flatten().filter_map(|o| numbers(doc, o)));
    groups.iter().any(|values| {
        let (pairs, _) = values.as_chunks::<2>();
        let points: Vec<Point> = pairs.iter().map(|p| (p[0].into(), p[1].into())).collect();
        Rect::of(&points).is_some_and(|r| meets_any(&r.corners(), areas))
    })
}

/// The object that holds the value of a widget: the field itself, or the highest one above it that
/// has a value the field inherits.
fn field_of(doc: &Document, start: &Dictionary, id: Option<ObjectId>) -> Option<ObjectId> {
    const VALUES: [&[u8]; 5] = [b"V", b"DV", b"RV", b"Opt", b"DS"];
    let mut found = id;
    let mut named = start.has(b"T");
    let mut dict = start;
    for _ in 0..MAX_FIELDS {
        let Some(parent) = reference(dict, b"Parent") else {
            break;
        };
        let Ok(above) = doc.get_dictionary(parent) else {
            break;
        };
        // The widgets of one field have no name of their own.
        if !named || VALUES.iter().any(|key| above.has(key)) {
            found = Some(parent);
        }
        named |= above.has(b"T");
        dict = above;
    }
    found
}

/// A field with everything below it.
fn below(doc: &Document, field: ObjectId, ids: &mut HashSet<ObjectId>) {
    let mut waiting = vec![field];
    while let Some(id) = waiting.pop() {
        if !ids.insert(id) {
            continue;
        }
        let kids = doc
            .get_dictionary(id)
            .ok()
            .and_then(|d| get(doc, d, b"Kids"))
            .and_then(|o| o.as_array().ok());
        waiting.extend(
            kids.into_iter()
                .flatten()
                .filter_map(|o| o.as_reference().ok()),
        );
    }
}

/// Finds what goes. `areas` are the areas by page, `pages` all pages of the document.
pub fn find(doc: &Document, pages: &[ObjectId], areas: &HashMap<ObjectId, Vec<Rect>>) -> Gone {
    let items = items(doc, pages);
    let mut gone = Gone::default();
    let mut fields = HashSet::new();
    let mut done: HashSet<(ObjectId, usize)> = HashSet::new();
    for item in &items {
        let Some(areas) = areas.get(&item.page) else {
            continue;
        };
        let rotate = doc
            .get_dictionary(item.page)
            .map_or(0, |page| parse::page_geometry(doc, page).rotate.degrees());
        if is_hit(doc, &item.dict, rotate, areas) {
            match item.id {
                Some(id) => gone.ids.insert(id),
                None => gone.direct.insert((item.page, item.place)),
            };
        }
    }
    // What belongs to something that goes; that may have something that belongs to it.
    let replies: Vec<(ObjectId, ObjectId)> = doc
        .objects
        .iter()
        .filter_map(|(id, o)| Some((*id, reference(o.as_dict().ok()?, b"IRT")?)))
        .collect();
    loop {
        let before = (gone.ids.len(), gone.direct.len());
        for (reply, to) in &replies {
            if gone.ids.contains(to) {
                gone.ids.insert(*reply);
            }
        }
        for item in &items {
            let is_gone = |gone: &Gone| match item.id {
                Some(id) => gone.ids.contains(&id),
                None => gone.direct.contains(&(item.page, item.place)),
            };
            let kind = kind(doc, &item.dict);
            let follows = reference(&item.dict, b"IRT").or_else(|| {
                let parent = reference(&item.dict, b"Parent");
                parent.filter(|_| kind == b"Popup")
            });
            if follows.is_some_and(|id| gone.ids.contains(&id)) {
                match item.id {
                    Some(id) => gone.ids.insert(id),
                    None => gone.direct.insert((item.page, item.place)),
                };
            }
            if !is_gone(&gone) || !done.insert((item.page, item.place)) {
                continue;
            }
            match kind {
                b"Widget" => {
                    let field = field_of(doc, &item.dict, item.id);
                    if field.is_none_or(|field| fields.insert(field)) {
                        gone.removed.fields += 1;
                    }
                    if let Some(field) = field {
                        below(doc, field, &mut gone.ids);
                    }
                }
                b"Link" => gone.removed.links += 1,
                b"Popup" => {}
                _ => gone.removed.comments += 1,
            }
            if kind != b"Widget" {
                gone.ids.extend(reference(&item.dict, b"Popup"));
            }
        }
        if before == (gone.ids.len(), gone.direct.len()) {
            break;
        }
    }
    if !fields.is_empty() {
        empty_parents(doc, &fields, &mut gone.ids);
    }
    gone
}

/// The groups of fields that have nothing left below them.
fn empty_parents(doc: &Document, fields: &HashSet<ObjectId>, ids: &mut HashSet<ObjectId>) {
    for &field in fields {
        let mut at = field;
        for _ in 0..MAX_FIELDS {
            let parent = doc
                .get_dictionary(at)
                .ok()
                .and_then(|dict| reference(dict, b"Parent"));
            let Some((parent, dict)) =
                parent.and_then(|id| Some((id, doc.get_dictionary(id).ok()?)))
            else {
                break;
            };
            let kids = get(doc, dict, b"Kids").and_then(|o| o.as_array().ok());
            let left = kids
                .into_iter()
                .flatten()
                .any(|kid| kid.as_reference().map_or(true, |kid| !ids.contains(&kid)));
            if left {
                break;
            }
            ids.insert(parent);
            at = parent;
        }
    }
}

/// The streams that draw the annotations that go.
pub fn appearances(doc: &Document, gone: &Gone) -> HashSet<ObjectId> {
    let mut ids = HashSet::new();
    for id in &gone.ids {
        if let Ok(dict) = doc.get_dictionary(*id) {
            for stream in drawn_by(doc, dict) {
                super::gather(doc, stream, &mut ids);
            }
        }
    }
    ids
}

/// The streams of the appearance of an annotation and the icons of a button.
pub fn drawn_by(doc: &Document, dict: &Dictionary) -> Vec<ObjectId> {
    let mut list = Vec::new();
    let parts = |key: &[u8]| get(doc, dict, key).and_then(|o| o.as_dict().ok());
    for (_, value) in [parts(b"AP"), parts(b"MK")].into_iter().flatten().flatten() {
        match resolve(doc, value) {
            Some(Object::Stream(_)) => list.extend(value.as_reference().ok()),
            // One appearance for every state.
            Some(Object::Dictionary(states)) => {
                list.extend(states.iter().filter_map(|(_, o)| o.as_reference().ok()));
            }
            _ => {}
        }
    }
    list
}

/// Takes them out of the pages and out of the form. The XFA form always goes.
pub fn remove(doc: &mut Document, pages: &[ObjectId], gone: &Gone) {
    let stays = |object: &Object| match object {
        Object::Reference(id) => !gone.ids.contains(id),
        _ => true,
    };
    for &page in pages {
        let Ok(dict) = doc.get_dictionary(page) else {
            continue;
        };
        let Some(list) = get(doc, dict, b"Annots").and_then(|o| o.as_array().ok()) else {
            continue;
        };
        let kept: Vec<Object> = list
            .iter()
            .enumerate()
            .filter(|(place, item)| !gone.direct.contains(&(page, *place)) && stays(item))
            .map(|(_, item)| item.clone())
            .collect();
        if kept.len() != list.len()
            && let Ok(dict) = doc.get_dictionary_mut(page)
        {
            dict.set("Annots", kept);
        }
    }
    // The lists of fields, which may be objects of their own.
    let any = gone.removed.fields > 0;
    let holders: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter(|_| any)
        .filter(|(_, o)| {
            o.as_dict()
                .is_ok_and(|d| d.has(b"Kids") && !d.has(b"Count"))
        })
        .map(|(id, _)| *id)
        .collect();
    for id in holders {
        if let Ok(dict) = doc.get_dictionary(id) {
            let mut dict = dict.clone();
            if filter(doc, &mut dict, b"Kids", &stays) {
                doc.objects.insert(id, Object::Dictionary(dict));
            }
        }
    }
    let Ok(catalog) = doc.catalog() else {
        return;
    };
    let place = reference(catalog, b"AcroForm");
    let Some(form) = get(doc, catalog, b"AcroForm").and_then(|o| o.as_dict().ok()) else {
        return;
    };
    let mut form = form.clone();
    filter(doc, &mut form, b"Fields", &stays);
    filter(doc, &mut form, b"CO", &stays);
    // The same form in another language: it repeats the values, and the text of the pages too, so
    // it goes whatever was removed.
    form.remove(b"XFA");
    match place {
        Some(id) => {
            doc.objects.insert(id, Object::Dictionary(form));
        }
        None => {
            if let Ok(catalog) = doc.catalog_mut() {
                catalog.set("AcroForm", form);
            }
        }
    }
}

/// Takes what does not stay out of a list of `dict`; `true` when there was something.
fn filter(
    doc: &Document,
    dict: &mut Dictionary,
    key: &[u8],
    stays: &impl Fn(&Object) -> bool,
) -> bool {
    let Some(list) = get(doc, dict, key).and_then(|o| o.as_array().ok()) else {
        return false;
    };
    let kept: Vec<Object> = list.iter().filter(|o| stays(o)).cloned().collect();
    let changed = kept.len() != list.len();
    if changed {
        dict.set(key, kept);
    }
    changed
}
