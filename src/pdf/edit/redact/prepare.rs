//! A document is put into one shape before it is looked at (#108): the pages are those
//! every program counts, no object is only a name for another one, and what redaction removes as a whole – an
//! annotation, a field, a structure element, an entry of the resources – is an object of its own.
//! "Nothing names it any more" can be told then, also for what a file writes into a dictionary.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::EditError;
use crate::pdf::edit::pages::tree_root;
use crate::pdf::edit_parse::get;

/// The kinds of resources whose entries become objects.
const KINDS: [&[u8]; 6] = [
    b"Font",
    b"XObject",
    b"ExtGState",
    b"Pattern",
    b"Shading",
    b"Properties",
];
const MAX_DEPTH: usize = 256;

/// The document in that shape and its pages in order.
pub fn prepare(doc: Document) -> Result<(Document, Vec<ObjectId>), EditError> {
    let mut doc = direct(doc);
    let order = pages(&doc)?;
    lift(&mut doc);
    Ok((doc, order))
}

/// The document without objects that are only a reference to another one.
fn direct(mut doc: Document) -> Document {
    let aliases: HashMap<ObjectId, Object> = doc
        .objects
        .iter()
        .filter(|(_, object)| matches!(object, Object::Reference(_)))
        .map(|(&id, object)| {
            let target = match doc.dereference(object) {
                Ok((Some(target), _)) => Object::Reference(target),
                _ => Object::Null,
            };
            (id, target)
        })
        .collect();
    if !aliases.is_empty() {
        for object in doc.objects.values_mut() {
            replace(object, &aliases);
        }
        doc.objects.retain(|id, _| !aliases.contains_key(id));
        for (_, value) in doc.trailer.iter_mut() {
            replace(value, &aliases);
        }
    }
    doc
}

fn replace(object: &mut Object, aliases: &HashMap<ObjectId, Object>) {
    match object {
        Object::Reference(id) => {
            if let Some(target) = aliases.get(id) {
                *object = target.clone();
            }
        }
        Object::Array(items) => items.iter_mut().for_each(|o| replace(o, aliases)),
        Object::Dictionary(dict) => dict.iter_mut().for_each(|(_, o)| replace(o, aliases)),
        Object::Stream(stream) => {
            let entries = stream.dict.iter_mut();
            entries.for_each(|(_, o)| replace(o, aliases));
        }
        _ => {}
    }
}

/// The pages as PDFium counts them: what has no `/Kids` is one, whatever its `/Type` says. `lopdf`
/// goes by the type, so a wrong one shifts the numbers of all pages after it, and an area would be
/// taken for one of another page. A file that the two read differently is refused.
fn pages(doc: &Document) -> Result<Vec<ObjectId>, EditError> {
    let root = tree_root(doc).ok_or(EditError::Damaged)?;
    let mut order = Vec::new();
    let mut waiting = vec![(root, 0)];
    while let Some((id, depth)) = waiting.pop() {
        // A reference to nothing counts as an empty page.
        let node = doc.get_dictionary(id).ok().filter(|d| d.has(b"Kids"));
        let Some(node) = node else {
            if order.len() > doc.objects.len() {
                return Err(EditError::Damaged);
            }
            order.push(id);
            continue;
        };
        let kids = get(doc, node, b"Kids").and_then(|o| o.as_array().ok());
        let kids = kids.filter(|_| depth < MAX_DEPTH && waiting.len() <= doc.objects.len());
        for kid in kids.ok_or(EditError::Damaged)?.iter().rev() {
            let kid = kid.as_reference().map_err(|_| EditError::Damaged)?;
            waiting.push((kid, depth + 1));
        }
    }
    if order != doc.get_pages().into_values().collect::<Vec<_>>() {
        return Err(EditError::Damaged);
    }
    Ok(order)
}

/// Makes objects of the dictionaries written into others.
struct Lift {
    next: u32,
    new: Vec<(ObjectId, Object)>,
    /// Objects that are such a dictionary or list, for a second round.
    resources: HashSet<ObjectId>,
    kinds: HashSet<ObjectId>,
    lists: HashSet<ObjectId>,
    /// Lists of structure elements, with the element they belong to.
    content: HashMap<ObjectId, ObjectId>,
}

fn lift(doc: &mut Document) {
    let mut lift = Lift {
        next: doc.max_id + 1,
        new: Vec::new(),
        resources: HashSet::new(),
        kinds: HashSet::new(),
        lists: HashSet::new(),
        content: HashMap::new(),
    };
    for (&id, object) in &mut doc.objects {
        lift.object(object, id);
    }
    for id in std::mem::take(&mut lift.resources) {
        if let Some(Object::Dictionary(dict)) = doc.objects.get_mut(&id) {
            lift.resource_kinds(dict);
        }
    }
    for id in std::mem::take(&mut lift.kinds) {
        if let Some(Object::Dictionary(dict)) = doc.objects.get_mut(&id) {
            lift.entries(dict);
        }
    }
    for id in std::mem::take(&mut lift.lists) {
        if let Some(Object::Array(list)) = doc.objects.get_mut(&id) {
            list.iter_mut().for_each(|item| lift.out(item));
        }
    }
    for (id, owner) in std::mem::take(&mut lift.content) {
        if let Some(list @ Object::Array(_)) = doc.objects.get_mut(&id) {
            lift.elements(list, owner);
        }
    }
    doc.max_id = lift.next;
    doc.objects.extend(lift.new);
}

impl Lift {
    fn object(&mut self, object: &mut Object, id: ObjectId) {
        match object {
            Object::Array(items) => items.iter_mut().for_each(|o| self.object(o, id)),
            Object::Dictionary(dict) => self.dictionary(dict, id),
            Object::Stream(stream) => self.dictionary(&mut stream.dict, id),
            _ => {}
        }
    }

    /// `id`: the object that the dictionary is, or is written into.
    fn dictionary(&mut self, dict: &mut Dictionary, id: ObjectId) {
        for (key, value) in dict.iter_mut() {
            match (&key[..], &mut *value) {
                (b"Resources" | b"DR", Object::Dictionary(own)) => self.resource_kinds(own),
                (b"Resources" | b"DR", Object::Reference(to)) => {
                    self.resources.insert(*to);
                }
                (b"Annots" | b"Fields" | b"Kids", Object::Array(list)) => {
                    for item in list {
                        self.object(item, id);
                        self.out(item);
                    }
                    continue;
                }
                (b"Annots" | b"Fields" | b"Kids", Object::Reference(to)) => {
                    self.lists.insert(*to);
                }
                (b"K", Object::Reference(to)) => {
                    self.content.insert(*to, id);
                }
                (b"K", value) => {
                    self.elements(value, id);
                    continue;
                }
                _ => {}
            }
            self.object(value, id);
        }
    }

    fn resource_kinds(&mut self, resources: &mut Dictionary) {
        for (key, value) in resources.iter_mut() {
            if KINDS.contains(&&key[..]) {
                match value {
                    Object::Dictionary(dict) => self.entries(dict),
                    Object::Reference(id) => {
                        self.kinds.insert(*id);
                    }
                    _ => {}
                }
            }
        }
    }

    fn entries(&mut self, dict: &mut Dictionary) {
        dict.iter_mut().for_each(|(_, value)| self.out(value));
    }

    /// A dictionary becomes an object with a reference in its place.
    fn out(&mut self, value: &mut Object) {
        if value.as_dict().is_ok() {
            let id = (self.next, 0);
            self.next += 1;
            let object = std::mem::replace(value, Object::Reference(id));
            self.new.push((id, object));
        }
    }

    /// The structure elements in the `/K` of `owner`.
    fn elements(&mut self, value: &mut Object, owner: ObjectId) {
        match value {
            Object::Array(items) => items.iter_mut().for_each(|o| self.elements(o, owner)),
            Object::Dictionary(dict) if dict.has(b"S") => {
                let id = (self.next, 0);
                self.next += 1;
                // Both are often left out, and say where the element belongs.
                dict.set("Type", "StructElem");
                if !dict.has(b"P") {
                    dict.set("P", owner);
                }
                self.dictionary(dict, id);
                let object = std::mem::replace(value, Object::Reference(id));
                self.new.push((id, object));
            }
            other => self.object(other, owner),
        }
    }
}
