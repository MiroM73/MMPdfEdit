//! The structure tree of a tagged PDF (#108): an element may repeat the text of its content
//! (`/ActualText`, `/Alt`, `/E`) or name it (`/T`). What lost something loses these, and so does
//! every element above it.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::pdf::edit_parse::{get, resolve};

/// How deep elements written into each other may be.
const MAX_INLINE: usize = 64;

/// What of a page lost something.
#[derive(Default)]
pub struct Lost {
    /// The page became a picture.
    pub all: bool,
    /// The marked content, with the form it is in (`None`: the page).
    pub marks: HashSet<(Option<ObjectId>, i64)>,
}

/// All that was lost.
pub struct Losses<'a> {
    pub pages: &'a HashMap<ObjectId, Lost>,
    /// Removed annotations.
    pub annotations: &'a HashSet<ObjectId>,
    /// Pictures and forms that were removed or replaced.
    pub objects: &'a HashSet<ObjectId>,
}

fn reference(dict: &Dictionary, key: &[u8]) -> Option<ObjectId> {
    dict.get(key).ok()?.as_reference().ok()
}

impl Losses<'_> {
    /// Whether the marked content `mcid` lost something. An unknown page may be any page.
    fn mark(&self, page: Option<ObjectId>, mcid: i64) -> bool {
        let lost = |lost: &Lost| lost.all || lost.marks.iter().any(|(_, m)| *m == mcid);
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
            self.pages
                .values()
                .flat_map(|lost| &lost.marks)
                .any(|(form, m)| *form == Some(stream) && Some(*m) == mcid)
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
        depth: usize,
    ) -> bool {
        let page = reference(dict, b"Pg").or(page);
        let mut lost = page.is_some_and(|page| self.pages.get(&page).is_some_and(|l| l.all));
        let Some(content) = dict.get(b"K").ok() else {
            return lost;
        };
        let single = std::slice::from_ref(content);
        let items = match resolve(doc, content) {
            Some(Object::Array(list)) => list.as_slice(),
            _ => single,
        };
        for item in items {
            match resolve(doc, item) {
                Some(Object::Integer(mcid)) => lost |= self.mark(page, *mcid),
                Some(Object::Dictionary(inner)) if !inner.has(b"S") => {
                    lost |= self.item(doc, inner, page);
                }
                Some(Object::Dictionary(inner)) => match item.as_reference() {
                    Ok(id) => kids.push(id),
                    // An element written into the one above it.
                    Err(_) if depth < MAX_INLINE => {
                        lost |= self.element(doc, inner, page, kids, depth + 1);
                    }
                    Err(_) => lost = true,
                },
                _ => {}
            }
        }
        lost
    }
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

/// Takes the texts from the elements that lost something and from those above them.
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
        let typed = dict.get(b"Type").and_then(Object::as_name).ok() == Some(b"StructElem");
        if !typed && !(dict.has(b"S") && (dict.has(b"P") || dict.has(b"K"))) {
            continue;
        }
        let mut kids = Vec::new();
        if losses.element(doc, dict, page_of(doc, dict), &mut kids, 0) {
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
            Ok(Ok(value)) => Some(without_texts(doc, value, 0)),
            _ => None,
        };
        if let Ok(dict) = doc.get_dictionary_mut(id) {
            strip_element(dict, attributes, 0);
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
        if lost.all {
            let list = entry(page, b"StructParents");
            let list = list.and_then(|o| resolve(doc, o)?.as_array().ok());
            let items = list.into_iter().flatten();
            found.extend(items.filter_map(|o| o.as_reference().ok()));
        }
    }
    for &object in losses.annotations.iter().chain(losses.objects) {
        let element = entry(object, b"StructParent");
        found.extend(element.and_then(|o| o.as_reference().ok()));
    }
    found
}

fn strip_element(dict: &mut Dictionary, attributes: Option<Object>, depth: usize) {
    for key in [&b"ActualText"[..], b"Alt", b"E", b"T", b"Phoneme", b"AF"] {
        dict.remove(key);
    }
    match attributes {
        Some(attributes) => dict.set("A", attributes),
        // Those of an inline element are not looked into.
        None => {
            dict.remove(b"A");
        }
    }
    if depth >= MAX_INLINE {
        return;
    }
    // Elements written into this one may be what lost something.
    match dict.get_mut(b"K") {
        Ok(Object::Array(items)) => {
            for item in items {
                if let Object::Dictionary(inner) = item {
                    strip_element(inner, None, depth + 1);
                }
            }
        }
        Ok(Object::Dictionary(inner)) => strip_element(inner, None, depth + 1),
        _ => {}
    }
}

/// The attributes of an element (`/A`) without strings: the summary of a table, the description
/// of a field.
fn without_texts(doc: &Document, value: &Object, depth: usize) -> Object {
    if depth > 8 {
        return Object::Null;
    }
    match resolve(doc, value) {
        Some(Object::Array(list)) => Object::Array(
            list.iter()
                .filter(|o| !matches!(resolve(doc, o), Some(Object::String(..))))
                .map(|o| without_texts(doc, o, depth + 1))
                .collect(),
        ),
        Some(Object::Dictionary(dict)) => Object::Dictionary(
            dict.iter()
                .filter(|(_, o)| !matches!(resolve(doc, o), Some(Object::String(..))))
                .map(|(key, o)| (key.clone(), without_texts(doc, o, depth + 1)))
                .collect(),
        ),
        // The stream of an attribute (user properties) stays where it was.
        Some(Object::Stream(_)) | None => Object::Null,
        Some(other) => other.clone(),
    }
}
