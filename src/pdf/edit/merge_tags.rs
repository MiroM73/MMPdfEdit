//! Merge Files (#203): the structure tree (tags) of the pages that are taken - the reading half.
//!
//! [`read`] walks the tree of a source from `/StructTreeRoot /K` down and writes a new one for the
//! pages (and form XObjects and annotations) that came along: the elements that have something of
//! the pages below them, their items, and for every marked content the element it belongs to (what
//! the parent tree is built from later). The source's own `/ParentTree` is not read. The numbers
//! are those of the set; `merge_tags_join.rs` puts the parts of all sources together.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::import::Copy;
use crate::pdf::edit_parse as parse;

/// How deep the tree may be and how many elements it may have; past them the source comes along
/// without tags.
const MAX_DEPTH: usize = 200;
const MAX_ELEMENTS: usize = 1_000_000;
/// The highest marked-content id that is carried (it makes an array in the parent tree).
pub(super) const MAX_MCID: i64 = 100_000;

/// `(marked content id, element)`
pub(super) type Mcids = Vec<(usize, ObjectId)>;

/// The tags of one run of pages, numbered as the set.
#[derive(Default)]
pub(super) struct TagPart {
    /// The elements that have no parent: they go below a `/Part` or the root.
    pub tops: Vec<ObjectId>,
    /// Every element written.
    pub elems: Vec<ObjectId>,
    /// The new pages with the marked content of their own content stream.
    pub pages: Vec<(ObjectId, Mcids)>,
    /// The form XObjects with marked content.
    pub forms: Vec<(ObjectId, Mcids)>,
    /// Annotations (or other objects) that an element names (`/OBJR`) and that element.
    pub objects: Vec<(ObjectId, ObjectId)>,
    pub role_map: Vec<(Vec<u8>, Vec<u8>)>,
    pub class_map: Vec<(Vec<u8>, Object)>,
    pub namespaces: Vec<Object>,
    pub ids: Vec<(Vec<u8>, ObjectId)>,
    pub lang: Option<Object>,
    pub suspects: bool,
}

enum Source {
    Ref(ObjectId),
    Direct(Dictionary),
}

enum Item {
    Page {
        page: ObjectId,
        mcid: i64,
    },
    Form {
        stm: ObjectId,
        page: Option<ObjectId>,
        mcid: i64,
    },
    Object {
        obj: ObjectId,
        page: Option<ObjectId>,
    },
    Element(usize),
}

struct Node {
    src: Source,
    /// The page the items of the element are on unless they say otherwise.
    page: Option<ObjectId>,
    depth: usize,
    items: Vec<Item>,
}

/// What an item is once the pages taken are known.
enum Kept {
    Page(ObjectId, usize),
    Form(ObjectId, Option<ObjectId>, usize),
    Object(ObjectId, Option<ObjectId>),
    Element(usize),
}

fn dict_of<'a>(doc: &'a Document, node: &'a Node) -> Option<&'a Dictionary> {
    match &node.src {
        Source::Ref(id) => doc.get_dictionary(*id).ok(),
        Source::Direct(dict) => Some(dict),
    }
}

fn reference_key(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<ObjectId> {
    let id = dict.get(key).ok()?.as_reference().ok()?;
    doc.get_object(id).ok().map(|_| id)
}

/// The items of an element's `/K`, flattened.
fn kids<'a>(doc: &'a Document, k: &'a Object, out: &mut Vec<&'a Object>, depth: usize) {
    match k {
        Object::Reference(id) => match doc.get_object(*id) {
            Ok(Object::Array(items)) if depth < 4 => {
                for item in items {
                    kids(doc, item, out, depth + 1);
                }
            }
            Ok(_) => out.push(k),
            Err(_) => {}
        },
        Object::Array(items) if depth < 4 => {
            for item in items {
                kids(doc, item, out, depth + 1);
            }
        }
        Object::Array(_) => {}
        other => out.push(other),
    }
}

/// The tree as an arena; node 0 is the root. `None` when it is too big or too deep.
fn parse_tree(doc: &Document, root: &Object, root_id: Option<ObjectId>) -> Option<Vec<Node>> {
    let root_dict = parse::resolve(doc, root)?.as_dict().ok()?;
    let mut nodes = vec![Node {
        src: match root_id {
            Some(id) => Source::Ref(id),
            None => Source::Direct(root_dict.clone()),
        },
        page: None,
        depth: 0,
        items: Vec::new(),
    }];
    let mut seen: HashSet<ObjectId> = root_id.into_iter().collect();
    let mut stack = vec![0usize];
    while let Some(at) = stack.pop() {
        let (dict, page, depth) = {
            let node = &nodes[at];
            let Some(dict) = dict_of(doc, node).cloned() else {
                continue;
            };
            (dict, node.page, node.depth)
        };
        let Some(k) = dict.get(b"K").ok() else {
            continue;
        };
        let mut raw = Vec::new();
        kids(doc, k, &mut raw, 0);
        let mut items = Vec::new();
        for object in raw {
            let Some(resolved) = parse::resolve(doc, object) else {
                continue;
            };
            match resolved {
                Object::Integer(mcid) => {
                    if let Some(page) = page {
                        items.push(Item::Page { page, mcid: *mcid });
                    }
                }
                Object::Dictionary(d) => {
                    let kind = parse::get(doc, d, b"Type").and_then(|t| t.as_name().ok());
                    let own = reference_key(doc, d, b"Pg");
                    match kind {
                        Some(b"MCR") => {
                            let Some(mcid) =
                                parse::get(doc, d, b"MCID").and_then(|m| m.as_i64().ok())
                            else {
                                continue;
                            };
                            let at_page = own.or(page);
                            match reference_key(doc, d, b"Stm") {
                                Some(stm) => items.push(Item::Form {
                                    stm,
                                    page: at_page,
                                    mcid,
                                }),
                                None => {
                                    if let Some(page) = at_page {
                                        items.push(Item::Page { page, mcid });
                                    }
                                }
                            }
                        }
                        Some(b"OBJR") => {
                            if let Some(obj) = reference_key(doc, d, b"Obj") {
                                items.push(Item::Object {
                                    obj,
                                    page: own.or(page),
                                });
                            }
                        }
                        _ => {
                            let id = object.as_reference().ok();
                            if let Some(id) = id
                                && !seen.insert(id)
                            {
                                continue;
                            }
                            if nodes.len() >= MAX_ELEMENTS || depth + 1 > MAX_DEPTH {
                                return None;
                            }
                            nodes.push(Node {
                                src: match id {
                                    Some(id) => Source::Ref(id),
                                    None => Source::Direct(d.clone()),
                                },
                                page: own.or(page),
                                depth: depth + 1,
                                items: Vec::new(),
                            });
                            let index = nodes.len() - 1;
                            items.push(Item::Element(index));
                            stack.push(index);
                        }
                    }
                }
                _ => {}
            }
        }
        nodes[at].items = items;
    }
    Some(nodes)
}

/// Writes the tags of the pages `pages` (old page → new page) of `doc`. `None` when the source
/// has no tags, they are too big, or nothing of them stays.
pub(super) fn read(
    doc: &Document,
    copy: &mut Copy,
    pages: &HashMap<ObjectId, ObjectId>,
) -> Option<TagPart> {
    let catalog = doc.catalog().ok()?;
    let root_ref = catalog.get(b"StructTreeRoot").ok()?.as_reference().ok();
    let root = parse::get(doc, catalog, b"StructTreeRoot")?
        .as_dict()
        .ok()?;
    let nodes = parse_tree(doc, catalog.get(b"StructTreeRoot").ok()?, root_ref)?;

    // Nothing of the old tree may be numbered by the copy.
    copy.blocked.extend(root_ref);
    for node in &nodes {
        if let Source::Ref(id) = node.src {
            copy.blocked.insert(id);
        }
    }

    // Which items stay. A marked content is used by one element only.
    let mut used: HashSet<(ObjectId, i64)> = HashSet::new();
    let mut used_objects: HashSet<ObjectId> = HashSet::new();
    let mut kept: Vec<Vec<Option<Kept>>> = Vec::with_capacity(nodes.len());
    for node in &nodes {
        let mut row = Vec::with_capacity(node.items.len());
        for item in &node.items {
            let ok_mcid = |mcid: i64| (0..MAX_MCID).contains(&mcid);
            row.push(match *item {
                Item::Element(i) => Some(Kept::Element(i)),
                Item::Page { page, mcid } => pages
                    .get(&page)
                    .filter(|_| ok_mcid(mcid))
                    .filter(|&&new| used.insert((new, mcid)))
                    .map(|&new| Kept::Page(new, mcid as usize)),
                Item::Form { stm, page, mcid } => {
                    let new = copy
                        .map
                        .get(&stm)
                        .copied()
                        .filter(|n| matches!(copy.objects.get(n), Some(Object::Stream(_))));
                    let page_new = page.map(|p| pages.get(&p).copied());
                    match (new, page_new) {
                        (Some(new), None | Some(Some(_)))
                            if ok_mcid(mcid) && used.insert((new, mcid)) =>
                        {
                            Some(Kept::Form(new, page_new.flatten(), mcid as usize))
                        }
                        _ => None,
                    }
                }
                Item::Object { obj, page } => {
                    let new = copy
                        .annots
                        .get(&obj)
                        .or_else(|| copy.map.get(&obj))
                        .copied();
                    let page_new = page.and_then(|p| pages.get(&p).copied());
                    match new {
                        Some(new)
                            if copy.objects.contains_key(&new)
                                && (page.is_none() || page_new.is_some())
                                && used_objects.insert(new) =>
                        {
                            Some(Kept::Object(new, page_new))
                        }
                        _ => None,
                    }
                }
            });
        }
        kept.push(row);
    }

    // An element stays when something below it does; it lost something when an item or an element
    // below it did not stay. Children have higher numbers than their parents.
    let mut keep = vec![false; nodes.len()];
    let mut lost = vec![false; nodes.len()];
    for at in (0..nodes.len()).rev() {
        for slot in &kept[at] {
            match slot {
                None => lost[at] = true,
                Some(Kept::Element(child)) => {
                    if keep[*child] {
                        keep[at] = true;
                        lost[at] |= lost[*child];
                    } else {
                        lost[at] = true;
                    }
                }
                Some(_) => keep[at] = true,
            }
        }
    }
    if !keep[0] {
        return None;
    }

    // The new numbers, in the order of the tree.
    let mut new_of: Vec<Option<ObjectId>> = vec![None; nodes.len()];
    let mut by_old: HashMap<ObjectId, ObjectId> = HashMap::new();
    for at in 1..nodes.len() {
        if keep[at] {
            let new = copy.fresh();
            new_of[at] = Some(new);
            if let Source::Ref(old) = nodes[at].src {
                by_old.insert(old, new);
            }
        }
    }

    let mut part = TagPart::default();
    let mut parent_of: Vec<Option<ObjectId>> = vec![None; nodes.len()];
    for at in 0..nodes.len() {
        for slot in kept[at].iter().flatten() {
            if let Kept::Element(child) = slot
                && keep[*child]
            {
                parent_of[*child] = new_of[at];
            }
        }
    }
    let mut page_marks: Vec<(ObjectId, Mcids)> = Vec::new();
    let mut form_marks: Vec<(ObjectId, Mcids)> = Vec::new();
    let mut page_index: HashMap<ObjectId, usize> = HashMap::new();
    let mut form_index: HashMap<ObjectId, usize> = HashMap::new();
    for at in 1..nodes.len() {
        let Some(new) = new_of[at] else {
            continue;
        };
        let node = &nodes[at];
        let Some(source) = dict_of(doc, node) else {
            continue;
        };
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(b"StructElem".to_vec()));
        let role = parse::get(doc, source, b"S").filter(|s| s.as_name().is_ok());
        dict.set(
            "S",
            role.cloned()
                .unwrap_or_else(|| Object::Name(b"NonStruct".to_vec())),
        );
        if let Some(parent) = parent_of[at] {
            dict.set("P", parent);
        } else {
            part.tops.push(new);
        }
        // The items.
        let mut k: Vec<Object> = Vec::new();
        let mut own_page: Option<ObjectId> = None;
        for slot in kept[at].iter().flatten() {
            match slot {
                Kept::Element(child) => {
                    if let Some(id) = new_of[*child] {
                        k.push(Object::Reference(id));
                    }
                }
                Kept::Page(page, mcid) => {
                    let first = *own_page.get_or_insert(*page);
                    if first == *page {
                        k.push(Object::Integer(*mcid as i64));
                    } else {
                        let mut mcr = Dictionary::new();
                        mcr.set("Type", Object::Name(b"MCR".to_vec()));
                        mcr.set("Pg", *page);
                        mcr.set("MCID", *mcid as i64);
                        k.push(Object::Dictionary(mcr));
                    }
                    let slot = *page_index.entry(*page).or_insert_with(|| {
                        page_marks.push((*page, Vec::new()));
                        page_marks.len() - 1
                    });
                    page_marks[slot].1.push((*mcid, new));
                }
                Kept::Form(stm, page, mcid) => {
                    let mut mcr = Dictionary::new();
                    mcr.set("Type", Object::Name(b"MCR".to_vec()));
                    if let Some(page) = page {
                        mcr.set("Pg", *page);
                    }
                    mcr.set("Stm", *stm);
                    mcr.set("MCID", *mcid as i64);
                    k.push(Object::Dictionary(mcr));
                    let slot = *form_index.entry(*stm).or_insert_with(|| {
                        form_marks.push((*stm, Vec::new()));
                        form_marks.len() - 1
                    });
                    form_marks[slot].1.push((*mcid, new));
                }
                Kept::Object(obj, page) => {
                    let mut objr = Dictionary::new();
                    objr.set("Type", Object::Name(b"OBJR".to_vec()));
                    if let Some(page) = page {
                        objr.set("Pg", *page);
                    }
                    objr.set("Obj", *obj);
                    k.push(Object::Dictionary(objr));
                    part.objects.push((*obj, new));
                }
            }
        }
        if let Some(page) = own_page {
            dict.set("Pg", page);
        }
        dict.set("K", k);

        // What the element says about itself.
        if let Some(id @ Object::String(bytes, _)) = parse::get(doc, source, b"ID") {
            dict.set("ID", id.clone());
            part.ids.push((bytes.clone(), new));
        }
        for key in ["T", "Lang"] {
            if let Some(text @ Object::String(..)) = parse::get(doc, source, key.as_bytes()) {
                dict.set(key, text.clone());
            }
        }
        if !lost[at] {
            for key in ["Alt", "E", "ActualText"] {
                if let Some(text @ Object::String(..)) = parse::get(doc, source, key.as_bytes()) {
                    dict.set(key, text.clone());
                }
            }
        }
        if let Some(r @ Object::Integer(_)) = parse::get(doc, source, b"R") {
            dict.set("R", r.clone());
        }
        for key in ["A", "C", "NS"] {
            if let Ok(value) = source.get(key.as_bytes()) {
                let value = copy.rewrite(doc, value.clone());
                if !matches!(value, Object::Null) {
                    dict.set(key, value);
                }
            }
        }
        if let Some(Object::Array(refs)) = parse::get(doc, source, b"Ref") {
            let list: Vec<Object> = refs
                .iter()
                .take(1000)
                .filter_map(|o| o.as_reference().ok())
                .filter_map(|old| by_old.get(&old).copied())
                .map(Object::Reference)
                .collect();
            if !list.is_empty() {
                dict.set("Ref", list);
            }
        }
        copy.objects.insert(new, Object::Dictionary(dict));
        part.elems.push(new);
    }
    part.pages = page_marks;
    part.forms = form_marks;

    // The tables of the tree.
    if let Some(map) = parse::get(doc, root, b"RoleMap").and_then(|m| m.as_dict().ok()) {
        for (from, to) in map.iter().take(10_000) {
            if let Some(to) = parse::resolve(doc, to).and_then(|t| t.as_name().ok()) {
                part.role_map.push((from.clone(), to.to_vec()));
            }
        }
    }
    if let Some(map) = parse::get(doc, root, b"ClassMap").and_then(|m| m.as_dict().ok()) {
        for (name, value) in map.iter().take(10_000) {
            part.class_map
                .push((name.clone(), copy.rewrite(doc, value.clone())));
        }
    }
    if let Some(Object::Array(spaces)) = parse::get(doc, root, b"Namespaces") {
        for space in spaces.iter().take(1000) {
            let space = copy.rewrite(doc, space.clone());
            if matches!(space, Object::Reference(_)) {
                part.namespaces.push(space);
            }
        }
    }
    part.lang = parse::get(doc, catalog, b"Lang")
        .filter(|l| matches!(l, Object::String(..)))
        .cloned();
    part.suspects = parse::get(doc, catalog, b"MarkInfo")
        .and_then(|m| m.as_dict().ok())
        .and_then(|m| parse::get(doc, m, b"Suspects"))
        .is_some_and(|s| matches!(s, Object::Boolean(true)));
    Some(part)
}
