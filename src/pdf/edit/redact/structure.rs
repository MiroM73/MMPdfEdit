//! The structure tree of a tagged PDF (#108): an element may repeat the text of its content
//! (`/ActualText`, `/Alt`, `/E`) or name it (`/T`). What lost something loses these, and so does
//! every element above it.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::pdf::edit_parse::{get, resolve};

/// The most values of one set of attributes; a list may contain itself.
const MAX_VALUES: usize = 10_000;

/// What of a page lost something.
#[derive(Default)]
pub struct Lost {
    /// The page became a picture.
    pub all: bool,
    /// The marked content, with the form it is in (`None`: the page).
    pub marks: HashSet<(Option<ObjectId>, i64)>,
    /// Their numbers alone.
    pub numbers: HashSet<i64>,
}

/// All that was lost.
pub struct Losses<'a> {
    pub pages: &'a HashMap<ObjectId, Lost>,
    /// Removed annotations.
    pub annotations: &'a HashSet<ObjectId>,
    /// Pictures and forms that were removed as a whole or replaced.
    pub objects: &'a HashSet<ObjectId>,
    /// The forms that were written again and lost only a part, by page and old form.
    pub rewritten: &'a HashMap<(ObjectId, ObjectId), ObjectId>,
}

fn reference(dict: &Dictionary, key: &[u8]) -> Option<ObjectId> {
    dict.get(key).ok()?.as_reference().ok()
}

impl Losses<'_> {
    /// Whether the marked content `mcid` lost something. An unknown page may be any page.
    fn mark(&self, page: Option<ObjectId>, mcid: i64) -> bool {
        let lost = |lost: &Lost| lost.all || lost.numbers.contains(&mcid);
        match page {
            Some(page) => self.pages.get(&page).is_some_and(lost),
            None => self.pages.values().any(lost),
        }
    }

    /// Whether an item of `/K` that is no element lost something.
    fn item(&self, doc: &Document, dict: &Dictionary, page: Option<ObjectId>) -> bool {
        let page = reference(dict, b"Pg").or(page);
        if let Some(object) = reference(dict, b"Obj") {
            return self.annotations.contains(&object) || self.objects.contains(&object);
        }
        let mcid = get(doc, dict, b"MCID").and_then(|o| o.as_i64().ok());
        let stream = reference(dict, b"Stm").is_some_and(|stream| {
            self.objects.contains(&stream)
                || mcid.is_some_and(|mcid| {
                    let mut pages = self.pages.values();
                    pages.any(|lost| lost.marks.contains(&(Some(stream), mcid)))
                })
        });
        stream || mcid.is_some_and(|mcid| self.mark(page, mcid))
    }

    /// Whether something directly in this element lost something. `kids` gets the elements below.
    fn element(
        &self,
        doc: &Document,
        dict: &Dictionary,
        page: Option<ObjectId>,
        kids: &mut Vec<ObjectId>,
    ) -> bool {
        let page = reference(dict, b"Pg").or(page);
        let mut lost = page.is_some_and(|page| self.pages.get(&page).is_some_and(|l| l.all));
        for item in content(doc, dict) {
            match resolve(doc, item) {
                Some(Object::Integer(mcid)) => lost |= self.mark(page, *mcid),
                Some(Object::Dictionary(inner)) if !inner.has(b"S") => {
                    lost |= self.item(doc, inner, page);
                }
                // Every element is an object of its own (`prepare.rs`).
                Some(Object::Dictionary(_)) => kids.extend(item.as_reference().ok()),
                _ => {}
            }
        }
        lost
    }
}

/// The items of the `/K` of an element, also of lists in the list.
fn content<'a>(doc: &'a Document, dict: &'a Dictionary) -> Vec<&'a Object> {
    let mut list = Vec::new();
    let mut waiting = Vec::from_iter(dict.get(b"K").ok());
    let mut seen = HashSet::new();
    while let Some(item) = waiting.pop() {
        match resolve(doc, item) {
            Some(Object::Array(items)) => {
                if item.as_reference().map_or(true, |id| seen.insert(id)) {
                    waiting.extend(items.iter().rev());
                }
            }
            Some(_) => list.push(item),
            None => {}
        }
    }
    list
}

/// The page of an element: its own, or the one of the nearest element above it.
fn page_of(doc: &Document, dict: &Dictionary) -> Option<ObjectId> {
    let mut at = dict;
    for _ in 0..256 {
        if let Some(page) = reference(at, b"Pg") {
            return Some(page);
        }
        at = doc.get_dictionary(reference(at, b"P")?).ok()?;
    }
    None
}

/// Whether an object is an element of the structure, also one without its type.
fn is_element(dict: &Dictionary) -> bool {
    let typed = dict.get(b"Type").and_then(Object::as_name).ok() == Some(b"StructElem");
    typed || (dict.has(b"S") && (dict.has(b"P") || dict.has(b"K")))
}

/// Takes the texts from the elements that lost something and from those above them, and lets the
/// others name the forms as they are now.
pub fn strip(doc: &mut Document, losses: &Losses) {
    if !doc.catalog().is_ok_and(|c| c.has(b"StructTreeRoot")) {
        return;
    }
    // Every element, also one that only the parent tree or the names know.
    let mut above: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    let mut waiting = Vec::new();
    for (&id, object) in &doc.objects {
        let Ok(dict) = object.as_dict() else {
            continue;
        };
        if !is_element(dict) {
            continue;
        }
        let mut kids = Vec::new();
        if losses.element(doc, dict, page_of(doc, dict), &mut kids) {
            waiting.push(id);
        }
        for kid in kids {
            above.entry(kid).or_default().push(id);
        }
        above.entry(id).or_default().extend(reference(dict, b"P"));
    }
    waiting.extend(by_parent_tree(doc, losses));
    let mut done = HashSet::new();
    while let Some(id) = waiting.pop() {
        if !done.insert(id) {
            continue;
        }
        waiting.extend(above.get(&id).into_iter().flatten());
        let attributes = match doc.get_dictionary(id).map(|d| d.get(b"A")) {
            Ok(Ok(value)) => Some(without_texts(doc, value, 0, &mut { MAX_VALUES })),
            _ => None,
        };
        if let Ok(dict) = doc.get_dictionary_mut(id) {
            strip_element(dict, attributes);
        }
    }
    if !losses.rewritten.is_empty() {
        rename_forms(doc, losses);
    }
}

/// The marked content of a form that was written again is in the new form.
fn rename_forms(doc: &mut Document, losses: &Losses) {
    let mut changes = Vec::new();
    for (&id, object) in &doc.objects {
        let Some(dict) = object.as_dict().ok().filter(|d| is_element(d)) else {
            continue;
        };
        let items = content(doc, dict);
        let named = |item: &Object| {
            let dict = resolve(doc, item)?.as_dict().ok()?;
            let form = reference(dict, b"Stm")?;
            let page = reference(dict, b"Pg").or_else(|| page_of(doc, object.as_dict().ok()?))?;
            let &new = losses.rewritten.get(&(page, form))?;
            let mut dict = dict.clone();
            dict.set("Stm", new);
            Some(Object::Dictionary(dict))
        };
        if items.iter().any(|item| named(item).is_some()) {
            let items = items.into_iter();
            let items: Vec<Object> = items
                .map(|o| named(o).unwrap_or_else(|| o.clone()))
                .collect();
            changes.push((id, items));
        }
    }
    for (id, mut items) in changes {
        if let Ok(dict) = doc.get_dictionary_mut(id) {
            let content = match items.len() {
                1 => items.remove(0),
                _ => items.into(),
            };
            dict.set("K", content);
        }
    }
}

/// The elements the parent tree names for what was lost: a damaged tree may know them only there.
fn by_parent_tree(doc: &Document, losses: &Losses) -> Vec<ObjectId> {
    let root = doc
        .catalog()
        .ok()
        .and_then(|c| get(doc, c, b"StructTreeRoot"));
    let tree = root.and_then(|o| o.as_dict().ok()?.get(b"ParentTree").ok());
    let mut entries: HashMap<i64, &Object> = HashMap::new();
    let (mut waiting, mut seen) = (Vec::from_iter(tree), HashSet::new());
    while let Some(object) = waiting.pop() {
        if object.as_reference().is_ok_and(|id| !seen.insert(id)) {
            continue;
        }
        let Some(node) = resolve(doc, object).and_then(|o| o.as_dict().ok()) else {
            continue;
        };
        let list = |key: &[u8]| get(doc, node, key).and_then(|o| o.as_array().ok());
        waiting.extend(list(b"Kids").into_iter().flatten());
        let (pairs, _) = list(b"Nums")
            .map_or(&[][..], Vec::as_slice)
            .as_chunks::<2>();
        for [key, value] in pairs {
            if let Some(key) = resolve(doc, key).and_then(|o| o.as_i64().ok()) {
                entries.insert(key, value);
            }
        }
    }
    let entry = |object: ObjectId, key: &[u8]| {
        let dict = match doc.get_object(object).ok()? {
            Object::Stream(stream) => &stream.dict,
            other => other.as_dict().ok()?,
        };
        entries.get(&get(doc, dict, key)?.as_i64().ok()?).copied()
    };
    let mut found = Vec::new();
    for (&page, lost) in losses.pages {
        for &(form, mcid) in &lost.marks {
            let list = entry(form.unwrap_or(page), b"StructParents");
            let list = list.and_then(|o| resolve(doc, o)?.as_array().ok());
            let item = list.and_then(|list| list.get(usize::try_from(mcid).ok()?));
            found.extend(item.and_then(|o| o.as_reference().ok()));
        }
    }
    // Everything in a page that became a picture, or in a form that is gone.
    let pages = losses.pages.iter().filter(|(_, lost)| lost.all);
    for &object in pages.map(|(page, _)| page).chain(losses.objects) {
        let list = entry(object, b"StructParents");
        let list = list.and_then(|o| resolve(doc, o)?.as_array().ok());
        let items = list.into_iter().flatten();
        found.extend(items.filter_map(|o| o.as_reference().ok()));
    }
    for &object in losses.annotations.iter().chain(losses.objects) {
        let element = entry(object, b"StructParent");
        found.extend(element.and_then(|o| o.as_reference().ok()));
    }
    found
}

fn strip_element(dict: &mut Dictionary, attributes: Option<Object>) {
    for key in [&b"ActualText"[..], b"Alt", b"E", b"T", b"Phoneme", b"AF"] {
        dict.remove(key);
    }
    if let Some(attributes) = attributes {
        dict.set("A", attributes);
    }
}

/// The attributes of an element (`/A`) without strings: the summary of a table, the description
/// of a field.
fn without_texts(doc: &Document, value: &Object, depth: usize, left: &mut usize) -> Object {
    if depth > 8 || *left == 0 {
        return Object::Null;
    }
    *left -= 1;
    match resolve(doc, value) {
        Some(Object::Array(list)) => Object::Array(
            list.iter()
                .filter(|o| !matches!(resolve(doc, o), Some(Object::String(..))))
                .map(|o| without_texts(doc, o, depth + 1, left))
                .collect(),
        ),
        Some(Object::Dictionary(dict)) => Object::Dictionary(
            dict.iter()
                .filter(|(_, o)| !matches!(resolve(doc, o), Some(Object::String(..))))
                .map(|(key, o)| (key.clone(), without_texts(doc, o, depth + 1, left)))
                .collect(),
        ),
        // The stream of an attribute (user properties) stays where it was.
        Some(Object::Stream(_)) | None => Object::Null,
        Some(other) => other.clone(),
    }
}
