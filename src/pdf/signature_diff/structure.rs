//! A comment in a tagged document (#215): programs give it an element in the structure tree, so that
//! a screen reader finds it. That is a part of the comment as long as the tree only grows by it: at the
//! end of an existing element comes a new one, which holds nothing but the new comment, and at the end
//! of the parent tree the way back. The comment has to be a new entry of a page's list, and what the tree
//! grew by counts as a comment too, so it is allowed where comments are. Whatever else changes in the tree (the order, a text for reading
//! aloud, what a kind of element means) changes what is read to somebody, and stays `Other`.
//!
//! All of it or nothing: one change that does not fit makes all changes of the tree `Other`.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Object, ObjectId};

use super::roles::Role;
use super::usage::numbered;
use super::{ChangeKind, Compare, differing_keys, root_of};

/// A changed object of the tree: before and now.
pub(super) type Changed<'a> = (ObjectId, &'a Object, &'a Object);

/// What the changes of the tree add to it.
#[derive(Default)]
struct Added {
    /// New elements with the one they were put into.
    elements: Vec<(ObjectId, ObjectId)>,
    /// New entries of the parent tree.
    entries: Vec<(i64, ObjectId)>,
    /// New upper limits of nodes of the parent tree, and the next free key.
    limits: Vec<i64>,
    next_key: Option<i64>,
}

/// The parent tree of the signed revision.
#[derive(Default)]
struct ParentTree {
    nodes: HashSet<ObjectId>,
    last_key: i64,
}

fn dictionary(object: &Object) -> Option<&Dictionary> {
    match object {
        Object::Dictionary(d) => Some(d),
        _ => None,
    }
}

fn is_name(d: &Dictionary, key: &[u8], name: &[u8]) -> bool {
    matches!(d.get(key), Ok(Object::Name(n)) if n == name)
}

/// The integers of `/Limits`.
fn limits(d: &Dictionary) -> Option<(i64, i64)> {
    match d.get(b"Limits") {
        Ok(Object::Array(items)) => match items[..] {
            [Object::Integer(a), Object::Integer(b)] => Some((a, b)),
            _ => None,
        },
        _ => None,
    }
}

/// Counts for the `keys` how often something names them as its place in the parent tree. `None` when
/// something names its place in another way than with a number.
fn count_places<'a>(
    objects: impl Iterator<Item = &'a Object>,
    keys: &mut HashMap<i64, (ObjectId, usize)>,
) -> Option<()> {
    let mut open: Vec<&Object> = objects.collect();
    while let Some(object) = open.pop() {
        let d = match object {
            Object::Array(items) => {
                open.extend(items);
                continue;
            }
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        for (key, value) in d.iter() {
            if matches!(key.as_slice(), b"StructParent" | b"StructParents") {
                let Object::Integer(n) = value else {
                    return None;
                };
                if let Some((_, count)) = keys.get_mut(n) {
                    *count += 1;
                }
            } else {
                open.push(value);
            }
        }
    }
    Some(())
}

impl<'a> Compare<'a> {
    /// Judges the changed objects that are a part of the structure tree only, all together. After the
    /// lists of the pages: they say what a new comment is.
    pub(super) fn structure_changed(&mut self) {
        let changed = std::mem::take(&mut self.structure);
        if changed.is_empty() {
            return;
        }
        match self.elements_of_comments(&changed) {
            Some(elements) => {
                self.elements.extend(elements);
                for _ in changed {
                    self.out.bump(ChangeKind::Comment, String::new);
                }
            }
            None => {
                for (id, ..) in changed {
                    self.other(|| format!("object {} {} changed", id.0, id.1));
                }
            }
        }
    }

    /// The new elements, when the changes add elements of new comments and nothing else.
    fn elements_of_comments(&self, changed: &[Changed<'a>]) -> Option<Vec<ObjectId>> {
        let catalog = self.p.get_dictionary(root_of(self.p)?).ok()?;
        // (The entry is the same one now, or the catalog is refused.)
        let root = catalog.get(b"StructTreeRoot").ok()?.as_reference().ok()?;
        let tree = self.parent_tree(root)?;
        let mut added = Added::default();
        for (id, old, new) in changed {
            let (old, new) = (dictionary(old)?, dictionary(new)?);
            if *id == root {
                self.root_grew(root, old, new, &mut added)?;
            } else if tree.nodes.contains(id) {
                node_grew(old, new, &mut added)?;
            } else {
                let typed = !old.has(b"Type") || is_name(old, b"Type", b"StructElem");
                if !typed || !old.has(b"S") || differing_keys(old, new) != ["K"] {
                    return None;
                }
                self.children_grew(*id, old, new, &mut added)?;
            }
        }
        self.fits(&added, &tree)?;
        Some(added.elements.into_iter().map(|e| e.0).collect())
    }

    fn parent_tree(&self, root: ObjectId) -> Option<ParentTree> {
        let mut tree = ParentTree {
            last_key: -1,
            ..ParentTree::default()
        };
        // Many nodes that share one list would make it a long read.
        let mut lists = HashSet::new();
        let root = self.p.get_dictionary(root).ok()?;
        let mut open = vec![root.get(b"ParentTree").ok()?];
        while let Some(node) = open.pop() {
            let node = match node {
                Object::Reference(id) => {
                    if !tree.nodes.insert(*id) {
                        return None;
                    }
                    self.p.objects.get(id)?
                }
                node => node,
            };
            let node = dictionary(node)?;
            for (key, step) in [(&b"Kids"[..], 1), (b"Nums", 2)] {
                let items = match node.get(key) {
                    Err(_) => continue,
                    Ok(items) => {
                        let (id, items) = self.p.dereference(items).ok()?;
                        if id.is_some_and(|id| !lists.insert(id)) {
                            return None;
                        }
                        items.as_array().ok()?
                    }
                };
                if step == 1 {
                    open.extend(items);
                    continue;
                }
                for key in items.iter().step_by(step) {
                    tree.last_key = tree.last_key.max(key.as_i64().ok()?);
                }
            }
        }
        Some(tree)
    }

    fn root_grew(
        &self,
        id: ObjectId,
        old: &Dictionary,
        new: &Dictionary,
        added: &mut Added,
    ) -> Option<()> {
        for key in differing_keys(old, new) {
            match key.as_str() {
                "K" => self.children_grew(id, old, new, added)?,
                "ParentTree" => {
                    let node = |d: &'a Dictionary| dictionary(d.get(b"ParentTree").ok()?);
                    let of = |doc: &'a lopdf::Document| doc.get_dictionary(id).ok();
                    node_grew(node(of(self.p)?)?, node(of(self.f)?)?, added)?;
                }
                "ParentTreeNextKey" => {
                    let next = new.get(b"ParentTreeNextKey").ok()?.as_i64().ok()?;
                    let before = old.get(b"ParentTreeNextKey").ok()?.as_i64().ok()?;
                    added.next_key = Some(next).filter(|n| *n > before);
                    added.next_key?;
                }
                _ => return None,
            }
        }
        Some(())
    }

    /// `/K` got further elements at its end.
    fn children_grew(
        &self,
        id: ObjectId,
        old: &Dictionary,
        new: &Dictionary,
        added: &mut Added,
    ) -> Option<()> {
        let list = |entry: Option<&Object>| match entry {
            None => Vec::new(),
            Some(Object::Array(items)) => items.clone(),
            Some(one) => vec![one.clone()],
        };
        let before = list(old.get(b"K").ok());
        let now = list(new.get(b"K").ok());
        // A list that is an object of its own cannot be an item of the new list.
        let nested = |o: &Object| matches!(self.p.dereference(o), Ok((_, Object::Array(_))));
        if before.iter().any(nested) || !now.starts_with(&before) {
            return None;
        }
        for item in &now[before.len()..] {
            added.elements.push((item.as_reference().ok()?, id));
        }
        Some(())
    }

    /// Whether everything that was added belongs together.
    fn fits(&self, added: &Added, tree: &ParentTree) -> Option<()> {
        let mut places: HashMap<i64, (ObjectId, usize)> = HashMap::new();
        for (key, element) in &added.entries {
            if *key <= tree.last_key || places.insert(*key, (*element, 0)).is_some() {
                return None;
            }
        }
        let last = added.entries.iter().map(|e| e.0).max()?;
        if added.next_key.is_some_and(|next| next <= last)
            || added.limits.iter().any(|l| !places.contains_key(l))
            || added.elements.len() != added.entries.len()
        {
            return None;
        }
        let root = self.p.get_dictionary(root_of(self.p)?).ok()?;
        let root = root.get(b"StructTreeRoot").ok()?.as_reference().ok()?;
        let before = self.p.get_dictionary(root).ok()?.get(b"ParentTreeNextKey");
        let free = before.and_then(Object::as_i64).unwrap_or(0);
        let mut comments = HashSet::new();
        for (element, parent) in &added.elements {
            let (comment, key) = self.element_of_comment(*element, *parent)?;
            let entry = places.get(&key).map(|place| place.0);
            if entry != Some(*element) || key < free || !comments.insert(comment) {
                return None;
            }
        }
        // Nothing but the comment has this place: not a page either that waited for an entry.
        count_places(self.f.objects.values(), &mut places)?;
        places.values().all(|place| place.1 == 1).then_some(())
    }

    /// The new comment a new element is about, and its place in the parent tree.
    fn element_of_comment(&self, id: ObjectId, parent: ObjectId) -> Option<(ObjectId, i64)> {
        let is_new = |id: ObjectId| numbered(self.p, id.0).next().is_none();
        let page = |d: &Dictionary| match d.get(b"Pg") {
            Err(_) => true,
            Ok(Object::Reference(page)) => self.fu.roles(*page).only(Role::Page),
            Ok(_) => false,
        };
        let element = dictionary(self.f.objects.get(&id)?)?;
        let known = |d: &Dictionary, keys: &[&[u8]]| d.iter().all(|(k, _)| keys.contains(&&k[..]));
        let plain = is_new(id)
            && self.fu.roles(id).only(Role::Struct)
            && known(element, &[b"Type", b"S", b"P", b"Pg", b"K"])
            && (!element.has(b"Type") || is_name(element, b"Type", b"StructElem"))
            && is_name(element, b"S", b"Annot")
            && element.get(b"P").and_then(Object::as_reference).ok() == Some(parent)
            && page(element);
        let content = match element.get(b"K").ok()? {
            Object::Array(items) => match &items[..] {
                [one] => one,
                _ => return None,
            },
            one => one,
        };
        let content = dictionary(content)?;
        let names_one = known(content, &[b"Type", b"Obj", b"Pg"])
            && is_name(content, b"Type", b"OBJR")
            && page(content);
        let comment = content.get(b"Obj").ok()?.as_reference().ok()?;
        if !plain || !names_one || !self.comments.contains(&comment) || !self.is_comment(comment) {
            return None;
        }
        let key = self.f.get_dictionary(comment).ok()?.get(b"StructParent");
        Some((comment, key.ok()?.as_i64().ok()?))
    }
}

/// A node of the parent tree got further entries at its end.
fn node_grew(old: &Dictionary, new: &Dictionary, added: &mut Added) -> Option<()> {
    for key in differing_keys(old, new) {
        match key.as_str() {
            "Nums" => {
                let before = old.get(b"Nums").ok()?.as_array().ok()?;
                let now = new.get(b"Nums").ok()?.as_array().ok()?;
                if !now.starts_with(before) || now.len() % 2 != 0 || before.len() % 2 != 0 {
                    return None;
                }
                let mut last = i64::MIN;
                for pair in now[before.len()..].chunks(2) {
                    let (key, element) = (pair[0].as_i64().ok()?, pair[1].as_reference().ok()?);
                    if key <= last {
                        return None;
                    }
                    last = key;
                    added.entries.push((key, element));
                }
            }
            "Limits" => {
                let (before, now) = (limits(old)?, limits(new)?);
                if before.0 != now.0 || before.1 >= now.1 {
                    return None;
                }
                added.limits.push(now.1);
            }
            _ => return None,
        }
    }
    Some(())
}
