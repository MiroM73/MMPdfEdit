//! Merge Files (#203): the structure tree (tags) of the new file - the joining half.
//!
//! [`TagMerge`] collects the [`TagPart`] of every run of pages while the file grows and writes the
//! tree at the end: one `/Document`, a `/Part` for every source, the parent tree (a key for every
//! page, form XObject and annotation that has marked content), the role and class maps, the
//! namespaces and the ID tree. Roles, classes and IDs that two sources use differently are
//! renamed in the later one.

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Object, ObjectId, StringFormat};

use super::import::shifted;
use super::merge_tags::{Mcids, TagPart};

/// How many pairs a leaf of the parent tree has.
const LEAF: usize = 500;

/// The structure types of ISO 32000 that need no entry in a role map.
const STANDARD: &[&str] = &[
    "Document",
    "Part",
    "Art",
    "Sect",
    "Div",
    "BlockQuote",
    "Caption",
    "TOC",
    "TOCI",
    "Index",
    "NonStruct",
    "Private",
    "P",
    "H",
    "H1",
    "H2",
    "H3",
    "H4",
    "H5",
    "H6",
    "L",
    "LI",
    "Lbl",
    "LBody",
    "Table",
    "TR",
    "TH",
    "TD",
    "THead",
    "TBody",
    "TFoot",
    "Span",
    "Quote",
    "Note",
    "Reference",
    "Link",
    "Figure",
    "Formula",
    "Form",
    "Annot",
    "BibEntry",
    "Code",
    "Ruby",
    "RB",
    "RT",
    "RP",
    "Warichu",
    "WT",
    "WP",
];

/// The tags of all runs so far.
#[derive(Default)]
pub(super) struct TagMerge {
    parts: Vec<TagPart>,
    /// A run of pages without tags was added.
    untagged: bool,
}

impl TagMerge {
    /// A run whose objects are moved up by `offset`; `None`: it has no tags.
    pub(super) fn add(&mut self, part: Option<TagPart>, offset: u32) {
        let Some(part) = part else {
            self.untagged = true;
            return;
        };
        let moved = |id: ObjectId| (id.0 + offset, id.1);
        let marks = |list: Vec<(ObjectId, Mcids)>| -> Vec<(ObjectId, Mcids)> {
            list.into_iter()
                .map(|(id, marks)| {
                    let marks = marks.into_iter().map(|(m, e)| (m, moved(e))).collect();
                    (moved(id), marks)
                })
                .collect()
        };
        self.parts.push(TagPart {
            tops: part.tops.into_iter().map(moved).collect(),
            elems: part.elems.into_iter().map(moved).collect(),
            pages: marks(part.pages),
            forms: marks(part.forms),
            objects: part
                .objects
                .into_iter()
                .map(|(o, e)| (moved(o), moved(e)))
                .collect(),
            role_map: part.role_map,
            class_map: part
                .class_map
                .into_iter()
                .map(|(n, o)| (n, shifted(o, offset)))
                .collect(),
            namespaces: part
                .namespaces
                .into_iter()
                .map(|o| shifted(o, offset))
                .collect(),
            ids: part.ids.into_iter().map(|(i, e)| (i, moved(e))).collect(),
            lang: part.lang,
            suspects: part.suspects,
        });
    }

    /// Writes the tree into `objects` (new objects are numbered after `taken`) and what the
    /// catalog says about it. Nothing when no run had tags.
    pub(super) fn finish(
        mut self,
        objects: &mut BTreeMap<ObjectId, Object>,
        taken: &mut u32,
        catalog: &mut Dictionary,
    ) {
        if self.parts.is_empty() {
            return;
        }
        let mut fresh = || {
            *taken += 1;
            (*taken, 0)
        };
        rename_roles(&mut self.parts, objects);
        rename_classes(&mut self.parts, objects);
        let id_tree = renumber_ids(&mut self.parts, objects);
        let parent_tree = parent_tree(&self.parts, objects, &mut fresh);

        let root = fresh();
        let mut tops: Vec<ObjectId> = Vec::new();
        let many = self.parts.len() > 1;
        if many {
            let document = fresh();
            let mut kids = Vec::new();
            for part in &self.parts {
                kids.push(Object::Reference(part_element(
                    part, document, objects, &mut fresh,
                )));
            }
            let mut dict = element("Document", root);
            dict.set("K", kids);
            objects.insert(document, Object::Dictionary(dict));
            tops.push(document);
        } else {
            tops.extend(&self.parts[0].tops);
            for &top in &tops {
                if let Some(Object::Dictionary(dict)) = objects.get_mut(&top) {
                    dict.set("P", root);
                }
            }
        }
        let mut tree = Dictionary::new();
        tree.set("Type", Object::Name(b"StructTreeRoot".to_vec()));
        let tops: Vec<Object> = tops.into_iter().map(Object::Reference).collect();
        tree.set(
            "K",
            if tops.len() == 1 {
                tops[0].clone()
            } else {
                Object::Array(tops)
            },
        );
        tree.set("ParentTree", parent_tree.0);
        tree.set("ParentTreeNextKey", parent_tree.1);
        let mut roles = Dictionary::new();
        let mut classes = Dictionary::new();
        let mut spaces = Vec::new();
        for part in &self.parts {
            for (from, to) in &part.role_map {
                if !roles.has(from) {
                    roles.set(from.clone(), Object::Name(to.clone()));
                }
            }
            for (name, value) in &part.class_map {
                if !classes.has(name) {
                    classes.set(name.clone(), value.clone());
                }
            }
            spaces.extend(part.namespaces.iter().cloned());
        }
        if !roles.is_empty() {
            tree.set("RoleMap", roles);
        }
        if !classes.is_empty() {
            tree.set("ClassMap", classes);
        }
        if !spaces.is_empty() {
            tree.set("Namespaces", spaces);
        }
        if !id_tree.is_empty() {
            let mut names = Vec::new();
            for (id, element) in id_tree {
                names.push(Object::String(id, StringFormat::Literal));
                names.push(Object::Reference(element));
            }
            let mut leaf = Dictionary::new();
            leaf.set("Names", names);
            tree.set("IDTree", leaf);
        }
        objects.insert(root, Object::Dictionary(tree));
        catalog.set("StructTreeRoot", root);
        let mut mark = Dictionary::new();
        mark.set("Marked", true);
        if self.untagged || self.parts.iter().any(|p| p.suspects) {
            mark.set("Suspects", true);
        }
        catalog.set("MarkInfo", mark);
        // One language for the whole file when all the tagged parts have the same.
        if let Some(lang) = &self.parts[0].lang
            && self.parts.iter().all(|p| p.lang.as_ref() == Some(lang))
        {
            catalog.set("Lang", lang.clone());
        }
    }
}

fn element(role: &str, parent: ObjectId) -> Dictionary {
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"StructElem".to_vec()));
    dict.set("S", Object::Name(role.as_bytes().to_vec()));
    dict.set("P", parent);
    dict
}

/// The `/Part` of a source below `document`: the `/Document` it has, or a new element around its
/// top elements.
fn part_element(
    part: &TagPart,
    document: ObjectId,
    objects: &mut BTreeMap<ObjectId, Object>,
    fresh: &mut impl FnMut() -> ObjectId,
) -> ObjectId {
    if let [top] = part.tops[..]
        && let Some(Object::Dictionary(dict)) = objects.get_mut(&top)
        && dict
            .get(b"S")
            .and_then(|s| s.as_name())
            .is_ok_and(|s| s == b"Document")
    {
        dict.set("S", Object::Name(b"Part".to_vec()));
        dict.set("P", document);
        if !dict.has(b"Lang")
            && let Some(lang) = &part.lang
        {
            dict.set("Lang", lang.clone());
        }
        return top;
    }
    let id = fresh();
    let mut dict = element("Part", document);
    if let Some(lang) = &part.lang {
        dict.set("Lang", lang.clone());
    }
    dict.set(
        "K",
        part.tops
            .iter()
            .map(|&t| Object::Reference(t))
            .collect::<Vec<_>>(),
    );
    for &top in &part.tops {
        if let Some(Object::Dictionary(dict)) = objects.get_mut(&top) {
            dict.set("P", id);
        }
    }
    objects.insert(id, Object::Dictionary(dict));
    id
}

fn name_of(dict: &Dictionary, key: &[u8]) -> Option<Vec<u8>> {
    dict.get(key).ok()?.as_name().ok().map(<[u8]>::to_vec)
}

/// `name_2`, `name_3` … the first that is not in `taken` (which gets it).
fn fresh_name(name: &[u8], taken: &mut HashSet<Vec<u8>>) -> Vec<u8> {
    (2..)
        .map(|n| {
            let mut candidate = name.to_vec();
            candidate.extend(format!("_{n}").bytes());
            candidate
        })
        .find(|c| !taken.contains(c))
        .inspect(|c| {
            taken.insert(c.clone());
        })
        .unwrap_or_default()
}

/// A source that maps a role otherwise than an earlier one gets a new name for it, in its map
/// and in its elements.
fn rename_roles(parts: &mut [TagPart], objects: &mut BTreeMap<ObjectId, Object>) {
    let used: Vec<HashSet<Vec<u8>>> = parts
        .iter()
        .map(|p| {
            p.elems
                .iter()
                .filter_map(|e| match objects.get(e) {
                    Some(Object::Dictionary(d)) => name_of(d, b"S"),
                    _ => None,
                })
                .collect()
        })
        .collect();
    let mut taken: HashSet<Vec<u8>> = HashSet::new();
    for (part, used) in parts.iter().zip(&used) {
        taken.extend(used.iter().cloned());
        for (from, to) in &part.role_map {
            taken.insert(from.clone());
            taken.insert(to.clone());
        }
    }
    let mut joined: HashMap<Vec<u8>, Vec<u8>> = HashMap::new();
    for (part, used) in parts.iter_mut().zip(&used) {
        let own: HashMap<&Vec<u8>, &Vec<u8>> = part.role_map.iter().map(|(f, t)| (f, t)).collect();
        let mut rename: HashMap<Vec<u8>, Vec<u8>> = HashMap::new();
        for (&from, &to) in &own {
            if joined.get(from).is_some_and(|have| have != to) {
                rename.insert(from.clone(), fresh_name(from, &mut taken));
            }
        }
        let mut loose: Vec<&Vec<u8>> = used.iter().collect();
        loose.sort();
        for role in loose {
            let standard = STANDARD.iter().any(|s| s.as_bytes() == role.as_slice());
            if !own.contains_key(role) && joined.contains_key(role) && !standard {
                rename.insert(role.clone(), fresh_name(role, &mut taken));
            }
        }
        let map = std::mem::take(&mut part.role_map);
        for (from, to) in map {
            let from = rename.get(&from).cloned().unwrap_or(from);
            let to = rename.get(&to).cloned().unwrap_or(to);
            joined.entry(from.clone()).or_insert_with(|| to.clone());
            part.role_map.push((from, to));
        }
        if !rename.is_empty() {
            for elem in &part.elems {
                if let Some(Object::Dictionary(dict)) = objects.get_mut(elem)
                    && let Some(new) = name_of(dict, b"S").and_then(|s| rename.get(&s))
                {
                    dict.set("S", Object::Name(new.clone()));
                }
            }
        }
    }
}

/// The same for the classes of the attributes.
fn rename_classes(parts: &mut [TagPart], objects: &mut BTreeMap<ObjectId, Object>) {
    let mut taken: HashSet<Vec<u8>> = parts
        .iter()
        .flat_map(|p| p.class_map.iter().map(|(n, _)| n.clone()))
        .collect();
    let mut joined: HashMap<Vec<u8>, Object> = HashMap::new();
    for part in parts.iter_mut() {
        let mut rename: HashMap<Vec<u8>, Vec<u8>> = HashMap::new();
        for (name, value) in &part.class_map {
            if joined.get(name).is_some_and(|have| have != value) {
                rename.insert(name.clone(), fresh_name(name, &mut taken));
            }
        }
        for (name, value) in &mut part.class_map {
            if let Some(new) = rename.get(name) {
                *name = new.clone();
            }
            joined.entry(name.clone()).or_insert_with(|| value.clone());
        }
        if rename.is_empty() {
            continue;
        }
        for elem in &part.elems {
            let Some(Object::Dictionary(dict)) = objects.get_mut(elem) else {
                continue;
            };
            match dict.get_mut(b"C") {
                Ok(Object::Name(name)) => {
                    if let Some(new) = rename.get(name.as_slice()) {
                        *name = new.clone();
                    }
                }
                Ok(Object::Array(items)) => {
                    for item in items {
                        if let Object::Name(name) = item
                            && let Some(new) = rename.get(name.as_slice())
                        {
                            *name = new.clone();
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// Gives a part that has an ID another part has a prefix on all of its IDs. Gives the ID tree
/// entries, sorted.
fn renumber_ids(
    parts: &mut [TagPart],
    objects: &mut BTreeMap<ObjectId, Object>,
) -> Vec<(Vec<u8>, ObjectId)> {
    let mut used: HashSet<Vec<u8>> = HashSet::new();
    let mut tree: Vec<(Vec<u8>, ObjectId)> = Vec::new();
    for part in parts.iter_mut() {
        let clash = part.ids.iter().any(|(id, _)| used.contains(id));
        if clash {
            let own: HashSet<Vec<u8>> = part.ids.iter().map(|(i, _)| i.clone()).collect();
            let prefix = (2..)
                .map(|n| format!("m{n}-").into_bytes())
                .find(|p| {
                    part.ids.iter().all(|(id, _)| {
                        let mut full = p.clone();
                        full.extend(id);
                        !used.contains(&full) && !own.contains(&full)
                    })
                })
                .unwrap_or_default();
            for (id, element) in &mut part.ids {
                let mut full = prefix.clone();
                full.extend(id.iter());
                *id = full.clone();
                if let Some(Object::Dictionary(dict)) = objects.get_mut(element) {
                    dict.set("ID", Object::String(full, StringFormat::Literal));
                }
            }
            let mut visited = HashSet::new();
            for elem in &part.elems {
                let mut pending = Vec::new();
                if let Some(Object::Dictionary(dict)) = objects.get_mut(elem)
                    && let Ok(attributes) = dict.get_mut(b"A")
                {
                    prefix_headers(attributes, &prefix, &mut pending, 0);
                }
                while let Some(id) = pending.pop() {
                    if !visited.insert(id) {
                        continue;
                    }
                    if let Some(mut object) = objects.remove(&id) {
                        prefix_headers(&mut object, &prefix, &mut pending, 0);
                        objects.insert(id, object);
                    }
                }
            }
        }
        let mut here = HashSet::new();
        for (id, element) in &part.ids {
            if here.insert(id.clone()) {
                tree.push((id.clone(), *element));
            }
        }
        used.extend(here);
    }
    tree.sort();
    tree
}

/// The `/Headers` (byte strings naming table header cells) in an attribute object get `prefix`;
/// the objects it leads to are put in `pending`.
fn prefix_headers(object: &mut Object, prefix: &[u8], pending: &mut Vec<ObjectId>, depth: usize) {
    if depth > 8 {
        return;
    }
    match object {
        Object::Reference(id) => pending.push(*id),
        Object::Array(items) => {
            for item in items {
                prefix_headers(item, prefix, pending, depth + 1);
            }
        }
        Object::Dictionary(dict) => {
            if let Ok(Object::Array(headers)) = dict.get_mut(b"Headers") {
                for header in headers {
                    if let Object::String(bytes, _) = header {
                        let mut full = prefix.to_vec();
                        full.extend(bytes.iter());
                        *bytes = full;
                    }
                }
            }
        }
        _ => {}
    }
}

fn set_key(objects: &mut BTreeMap<ObjectId, Object>, id: ObjectId, name: &str, key: i64) {
    match objects.get_mut(&id) {
        Some(Object::Dictionary(dict)) => dict.set(name, key),
        Some(Object::Stream(stream)) => stream.dict.set(name, key),
        _ => {}
    }
}

/// Gives every page, form XObject and annotation with marked content its key, writes the parent
/// tree. Gives its root and the next free key.
fn parent_tree(
    parts: &[TagPart],
    objects: &mut BTreeMap<ObjectId, Object>,
    fresh: &mut impl FnMut() -> ObjectId,
) -> (ObjectId, i64) {
    let mut next = 0i64;
    let mut pairs: Vec<(i64, Object)> = Vec::new();
    let by_mcid = |marks: &Mcids| {
        let len = marks.iter().map(|(m, _)| m + 1).max().unwrap_or(0);
        let mut array = vec![Object::Null; len];
        for &(mcid, element) in marks {
            if array[mcid] == Object::Null {
                array[mcid] = Object::Reference(element);
            }
        }
        Object::Array(array)
    };
    for part in parts {
        for (page, marks) in &part.pages {
            set_key(objects, *page, "StructParents", next);
            pairs.push((next, by_mcid(marks)));
            next += 1;
        }
        for (form, marks) in &part.forms {
            set_key(objects, *form, "StructParents", next);
            pairs.push((next, by_mcid(marks)));
            next += 1;
        }
        for &(object, element) in &part.objects {
            set_key(objects, object, "StructParent", next);
            pairs.push((next, Object::Reference(element)));
            next += 1;
        }
    }
    let nums = |chunk: &[(i64, Object)]| {
        let mut list = Vec::new();
        for (key, value) in chunk {
            list.push(Object::Integer(*key));
            list.push(value.clone());
        }
        list
    };
    let root = fresh();
    let mut dict = Dictionary::new();
    if pairs.len() <= LEAF {
        dict.set("Nums", nums(&pairs));
    } else {
        let mut kids = Vec::new();
        for chunk in pairs.chunks(LEAF) {
            let id = fresh();
            let mut leaf = Dictionary::new();
            let (first, last) = (chunk[0].0, chunk[chunk.len() - 1].0);
            leaf.set(
                "Limits",
                vec![Object::Integer(first), Object::Integer(last)],
            );
            leaf.set("Nums", nums(chunk));
            objects.insert(id, Object::Dictionary(leaf));
            kids.push(Object::Reference(id));
        }
        dict.set("Kids", kids);
    }
    objects.insert(root, Object::Dictionary(dict));
    (root, next)
}
