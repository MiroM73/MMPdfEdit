//! Annotations under an area (#108): they go as a whole, with everything that repeats what they
//! say – the popup, the replies, and for a form field all its widgets and its value.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::Removed;
use super::geom::{Matrix, Point, Rect, meets_any};
use crate::pdf::edit::info::decode_text;
use crate::pdf::edit_parse::{self as parse, get, numbers, resolve};

/// How deep the tree of form fields may be.
const MAX_FIELDS: usize = 64;

/// What goes.
#[derive(Default)]
pub struct Gone {
    /// The annotations, fields and popups, and the values and files that belong to them alone.
    pub ids: HashSet<ObjectId>,
    pub removed: Removed,
}

struct Item {
    page: ObjectId,
    id: ObjectId,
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
        let ids = annots.into_iter().flatten();
        let ids = ids.filter_map(|o| o.as_reference().ok());
        list.extend(ids.map(|id| Item { page, id }));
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

/// The form fields of a document.
pub struct Fields {
    /// What lists something in its `/Kids`: a widget need not say itself where it belongs.
    above: HashMap<ObjectId, ObjectId>,
}

impl Fields {
    pub fn read(doc: &Document) -> Self {
        let mut above = HashMap::new();
        for (&id, object) in &doc.objects {
            // The page tree has a `/Count`.
            let Some(dict) = object.as_dict().ok().filter(|d| !d.has(b"Count")) else {
                continue;
            };
            let kids = get(doc, dict, b"Kids").and_then(|o| o.as_array().ok());
            for kid in kids.into_iter().flatten() {
                if let Ok(kid) = kid.as_reference() {
                    above.insert(kid, id);
                }
            }
        }
        Fields { above }
    }

    pub fn parent<'a>(
        &self,
        doc: &'a Document,
        id: ObjectId,
    ) -> Option<(ObjectId, &'a Dictionary)> {
        let own = doc.get_dictionary(id).ok();
        let own = own.and_then(|dict| reference(dict, b"Parent"));
        let own = own.and_then(|id| Some((id, doc.get_dictionary(id).ok()?)));
        own.or_else(|| {
            let &id = self.above.get(&id)?;
            Some((id, doc.get_dictionary(id).ok()?))
        })
    }

    /// The object that holds the value of a widget: the field itself, or the highest one above it
    /// that has a value the field inherits.
    fn field_of(&self, doc: &Document, id: ObjectId) -> ObjectId {
        const VALUES: [&[u8]; 5] = [b"V", b"DV", b"RV", b"Opt", b"DS"];
        let (mut found, mut at) = (id, id);
        let mut named = doc.get_dictionary(id).is_ok_and(|d| d.has(b"T"));
        for _ in 0..MAX_FIELDS {
            let Some((parent, above)) = self.parent(doc, at) else {
                break;
            };
            // The widgets of one field have no name of their own.
            if !named || VALUES.iter().any(|key| above.has(key)) {
                found = parent;
            }
            named |= above.has(b"T");
            at = parent;
        }
        found
    }

    /// The whole name of a field; empty: it has none.
    fn name(&self, doc: &Document, id: ObjectId) -> String {
        let mut parts = Vec::new();
        let mut at = Some((id, doc.get_dictionary(id).ok()));
        for _ in 0..MAX_FIELDS {
            let Some((id, Some(dict))) = at else {
                break;
            };
            if let Some(Object::String(name, _)) = get(doc, dict, b"T") {
                parts.push(decode_text(name));
            }
            at = self.parent(doc, id).map(|(id, dict)| (id, Some(dict)));
        }
        parts.reverse();
        parts.join(".")
    }
}

/// A field with everything below it.
fn below(doc: &Document, field: ObjectId) -> HashSet<ObjectId> {
    let mut ids = HashSet::new();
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
        let kids = kids.into_iter().flatten();
        waiting.extend(kids.filter_map(|o| o.as_reference().ok()));
    }
    ids
}

/// The objects that hold what a field or an attached file says: something else may name them too
/// (a signature is in the permissions of the document, a file in the list of attachments).
fn own_data(doc: &Document, dict: &Dictionary, ids: &mut HashSet<ObjectId>) {
    for key in [&b"V"[..], b"DV", b"RV"] {
        let Some(id) = reference(dict, key) else {
            continue;
        };
        let holds = match doc.get_object(id) {
            Ok(Object::String(..) | Object::Stream(_) | Object::Array(_)) => true,
            Ok(Object::Dictionary(value)) => value.has(b"Contents") && value.has(b"Filter"),
            _ => false,
        };
        if holds {
            ids.insert(id);
        }
    }
    if kind(doc, dict) == b"FileAttachment"
        && let Some(file) = get(doc, dict, b"FS").and_then(|o| o.as_dict().ok())
    {
        ids.extend(reference(dict, b"FS"));
        let data = get(doc, file, b"EF").and_then(|o| o.as_dict().ok());
        let streams = data.into_iter().flatten();
        ids.extend(streams.filter_map(|(_, o)| o.as_reference().ok()));
    }
}

/// Finds what goes. `areas` are the areas by page, `pages` all pages of the document.
pub fn find(doc: &Document, pages: &[ObjectId], areas: &HashMap<ObjectId, Vec<Rect>>) -> Gone {
    let items = items(doc, pages);
    let mut gone = Gone::default();
    let mut waiting = Vec::new();
    for item in &items {
        let Some(areas) = areas.get(&item.page) else {
            continue;
        };
        let Ok(dict) = doc.get_dictionary(item.id) else {
            continue;
        };
        let rotate = doc
            .get_dictionary(item.page)
            .map_or(0, |page| parse::page_geometry(doc, page).rotate.degrees());
        if is_hit(doc, dict, rotate, areas) {
            waiting.push(item.id);
        }
    }
    if waiting.is_empty() {
        return gone;
    }
    let shown: HashSet<ObjectId> = items.iter().map(|item| item.id).collect();
    // What belongs to something that goes: replies, and popups that name their comment.
    let mut belongs: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    for (&id, object) in &doc.objects {
        let Ok(dict) = object.as_dict() else {
            continue;
        };
        let parent = || reference(dict, b"Parent").filter(|_| kind(doc, dict) == b"Popup");
        if let Some(to) = reference(dict, b"IRT").or_else(parent) {
            belongs.entry(to).or_default().push(id);
        }
    }
    let is_widget =
        |id: ObjectId| (doc.get_dictionary(id)).is_ok_and(|d| kind(doc, d) == b"Widget");
    let tree = Fields::read(doc);
    let mut names: HashMap<String, Vec<ObjectId>> = HashMap::new();
    if waiting.iter().any(|&id| is_widget(id)) {
        for &id in shown.iter().filter(|&&id| is_widget(id)) {
            names.entry(tree.name(doc, id)).or_default().push(id);
        }
        names.remove("");
    }
    let mut fields = HashSet::new();
    let mut counted: HashSet<String> = HashSet::new();
    let mut data = HashSet::new();
    while let Some(id) = waiting.pop() {
        if !gone.ids.insert(id) {
            continue;
        }
        waiting.extend(belongs.get(&id).into_iter().flatten());
        let Ok(dict) = doc.get_dictionary(id) else {
            continue;
        };
        own_data(doc, dict, &mut data);
        match kind(doc, dict) {
            b"Widget" => {
                let field = tree.field_of(doc, id);
                let name = tree.name(doc, id);
                if fields.insert(field) {
                    waiting.extend(below(doc, field));
                    // Two fields of one name are one field, written twice.
                    if name.is_empty() || counted.insert(name.clone()) {
                        gone.removed.fields += 1;
                    }
                }
                waiting.extend(names.remove(&name).unwrap_or_default());
            }
            // The upper part of a field.
            b"" => {}
            kind => {
                waiting.extend(reference(dict, b"Popup"));
                match kind {
                    _ if !shown.contains(&id) => {}
                    b"Link" => gone.removed.links += 1,
                    b"Popup" => {}
                    _ => gone.removed.comments += 1,
                }
            }
        }
    }
    if !fields.is_empty() {
        empty_parents(doc, &tree, &fields, &mut gone.ids);
    }
    gone.ids.extend(data);
    gone
}

/// The groups of fields that have nothing left below them.
pub fn empty_parents(
    doc: &Document,
    tree: &Fields,
    fields: &HashSet<ObjectId>,
    ids: &mut HashSet<ObjectId>,
) {
    for &field in fields {
        let mut at = field;
        for _ in 0..MAX_FIELDS {
            let Some((parent, dict)) = tree.parent(doc, at) else {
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
                super::drawn::gather(doc, stream, &mut ids);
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
        let kept: Vec<Object> = list.iter().filter(|item| stays(item)).cloned().collect();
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
