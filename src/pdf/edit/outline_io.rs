//! Reading the outline of a file into the tree of `outline.rs` and writing a changed tree into an
//! update (#94). Destinations become page slots: a page object of the file, or a page number.
//! Named destinations are looked up in the `/Names /Dests` name tree and in the old catalog
//! `/Dests` dictionary.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::PageId;
use super::info::{decode_text, encode_text};
use super::outline::{DestView, OutlineNode, OutlineTarget, count_of, root_count};
use crate::pdf::{MAX_OUTLINE_DEPTH, MAX_OUTLINE_ITEMS};

/// How deep a name tree may be before it counts as damaged.
const MAX_NAME_DEPTH: usize = 32;

/// The entries of an item dictionary that the writer sets itself (`/Title` only when it changed).
const STRUCTURE: [&[u8]; 6] = [b"Parent", b"Prev", b"Next", b"First", b"Last", b"Count"];

fn deref<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Object> {
    let mut object = object;
    // A reference to a reference is legal; a loop is not followed for ever.
    for _ in 0..8 {
        match object {
            Object::Reference(id) => object = doc.get_object(*id).ok()?,
            other => return Some(other),
        }
    }
    None
}

fn dict<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    deref(doc, object)?.as_dict().ok()
}

fn get<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    deref(doc, d.get(key).ok()?)
}

fn number(object: Option<&Object>) -> Option<f32> {
    match object? {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(r) => Some(*r as f32).filter(|r| r.is_finite()),
        _ => None,
    }
}

fn catalog(doc: &Document) -> Option<&Dictionary> {
    doc.catalog().ok()
}

/// The view part of a destination array (after the page).
pub fn parse_view(items: &[Object]) -> DestView {
    let n = |i: usize| number(items.get(i));
    match items.first().and_then(|o| o.as_name().ok()) {
        Some(b"Fit") => DestView::Fit,
        Some(b"FitH") => DestView::FitH(n(1)),
        Some(b"FitV") => DestView::FitV(n(1)),
        Some(b"FitB") => DestView::FitB,
        Some(b"FitBH") => DestView::FitBH(n(1)),
        Some(b"FitBV") => DestView::FitBV(n(1)),
        Some(b"FitR") => match (n(1), n(2), n(3), n(4)) {
            (Some(a), Some(b), Some(c), Some(d)) => DestView::FitR([a, b, c, d]),
            _ => DestView::Fit,
        },
        // /XYZ, and anything unknown taken as "this page, keep the view".
        _ => DestView::Xyz {
            left: n(1),
            top: n(2),
            zoom: n(3),
        },
    }
}

/// A number as the file writes it (whole numbers as integers).
fn real(x: f32) -> Object {
    if x.fract() == 0.0 && x.abs() < 1e9 {
        Object::Integer(x as i64)
    } else {
        Object::Real(f64::from(x))
    }
}

/// The view as the objects that follow the page in a destination array.
pub fn view_objects(view: &DestView) -> Vec<Object> {
    let num = |v: Option<f32>| v.map_or(Object::Null, real);
    let name = |s: &str| Object::Name(s.as_bytes().to_vec());
    match *view {
        DestView::Xyz { left, top, zoom } => vec![name("XYZ"), num(left), num(top), num(zoom)],
        DestView::Fit => vec![name("Fit")],
        DestView::FitH(t) => vec![name("FitH"), num(t)],
        DestView::FitV(l) => vec![name("FitV"), num(l)],
        DestView::FitR(r) => {
            let mut v = vec![name("FitR")];
            v.extend(r.iter().map(|x| real(*x)));
            v
        }
        DestView::FitB => vec![name("FitB")],
        DestView::FitBH(t) => vec![name("FitBH"), num(t)],
        DestView::FitBV(l) => vec![name("FitBV"), num(l)],
    }
}

/// A destination of the file (an array, or the name of one) as a page slot and its view; the
/// links of a page use the reader of the outline (#96).
pub fn resolve_dest(
    doc: &Document,
    dest: &Object,
    slot_of: &HashMap<ObjectId, PageId>,
    pages: usize,
) -> Option<(PageId, DestView)> {
    let mut reader = Reader {
        doc,
        slot_of,
        pages,
        seen: HashSet::new(),
        budget: 1,
        numbered: HashSet::new(),
        numbering: false,
    };
    match reader.dest(dest)? {
        OutlineTarget::Page { slot, view } => Some((slot, view)),
        _ => None,
    }
}

/// What the file has for one item: its target and title as read, and whether its page is given
/// by number (a number goes stale when the pages are reordered, a page object does not).
#[derive(Clone, Debug, PartialEq)]
pub struct BaseItem {
    pub target: OutlineTarget,
    pub title: String,
    pub numbered: bool,
}

/// Reads the outline of a file. `slot_of` maps a page object of the file to its slot; a page
/// number in a destination is the slot itself when below `pages`.
#[cfg(test)]
pub fn read(doc: &Document, slot_of: &HashMap<ObjectId, PageId>, pages: usize) -> Vec<OutlineNode> {
    read_with_base(doc, slot_of, pages).0
}

/// [`read`] that also gives what the file has for each item (see [`BaseItem`]).
pub fn read_with_base(
    doc: &Document,
    slot_of: &HashMap<ObjectId, PageId>,
    pages: usize,
) -> (Vec<OutlineNode>, HashMap<ObjectId, BaseItem>) {
    let Some(root) = catalog(doc)
        .and_then(|c| get(doc, c, b"Outlines"))
        .and_then(|o| o.as_dict().ok())
    else {
        return (Vec::new(), HashMap::new());
    };
    let mut reader = Reader {
        doc,
        slot_of,
        pages,
        seen: HashSet::new(),
        budget: MAX_OUTLINE_ITEMS,
        numbered: HashSet::new(),
        numbering: false,
    };
    let tree = reader.level(root.get(b"First").ok(), 0);
    let mut base = HashMap::new();
    collect_base(&tree, &reader.numbered, &mut base);
    (tree, base)
}

fn collect_base(
    tree: &[OutlineNode],
    numbered: &HashSet<ObjectId>,
    out: &mut HashMap<ObjectId, BaseItem>,
) {
    for node in tree {
        if let Some(id) = node.origin {
            out.insert(
                id,
                BaseItem {
                    target: node.target.clone(),
                    title: node.title.clone(),
                    numbered: numbered.contains(&id),
                },
            );
        }
        collect_base(&node.children, numbered, out);
    }
}

struct Reader<'a> {
    doc: &'a Document,
    slot_of: &'a HashMap<ObjectId, PageId>,
    pages: usize,
    /// Items already read: a cycle in a damaged file ends there.
    seen: HashSet<ObjectId>,
    budget: usize,
    /// The items whose destination names its page by number.
    numbered: HashSet<ObjectId>,
    /// Set by `dest` when the destination it read gives a page number.
    numbering: bool,
}

impl<'a> Reader<'a> {
    fn level(&mut self, first: Option<&Object>, depth: usize) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let mut next = first.and_then(|o| o.as_reference().ok());
        while let Some(id) = next {
            if self.budget == 0 || !self.seen.insert(id) {
                break;
            }
            self.budget -= 1;
            let Ok(item) = self.doc.get_dictionary(id) else {
                break;
            };
            let children = if depth + 1 < MAX_OUTLINE_DEPTH {
                self.level(item.get(b"First").ok(), depth + 1)
            } else {
                Vec::new()
            };
            let title = match get(self.doc, item, b"Title") {
                Some(Object::String(bytes, _)) => decode_text(bytes),
                _ => String::new(),
            };
            let open = number(get(self.doc, item, b"Count")).is_some_and(|c| c > 0.0);
            self.numbering = false;
            let target = self.target(item);
            if self.numbering {
                self.numbered.insert(id);
            }
            out.push(OutlineNode {
                title,
                open,
                target,
                origin: Some(id),
                children,
            });
            next = item.get(b"Next").ok().and_then(|o| o.as_reference().ok());
        }
        out
    }

    fn target(&mut self, item: &'a Dictionary) -> OutlineTarget {
        if let Ok(dest) = item.get(b"Dest") {
            return self.dest(dest).unwrap_or(OutlineTarget::None);
        }
        let Some(action) = item.get(b"A").ok().and_then(|a| dict(self.doc, a)) else {
            return OutlineTarget::None;
        };
        match get(self.doc, action, b"S").and_then(|s| s.as_name().ok()) {
            Some(b"GoTo") => action
                .get(b"D")
                .ok()
                .and_then(|d| self.dest(d))
                .unwrap_or(OutlineTarget::None),
            _ => OutlineTarget::Kept,
        }
    }

    /// A destination: an array, or the name of one.
    fn dest(&mut self, dest: &'a Object) -> Option<OutlineTarget> {
        let dest = deref(self.doc, dest)?;
        let array = match dest {
            Object::Array(a) => a,
            Object::String(name, _) | Object::Name(name) => {
                let found = self.named(name)?;
                match deref(self.doc, found)? {
                    Object::Array(a) => a,
                    Object::Dictionary(d) => deref(self.doc, d.get(b"D").ok()?)?.as_array().ok()?,
                    _ => return None,
                }
            }
            _ => return None,
        };
        let (page, view) = array.split_first()?;
        let slot = match page {
            Object::Reference(id) => *self.slot_of.get(id)?,
            Object::Integer(i) => {
                self.numbering = true;
                usize::try_from(*i).ok().filter(|&i| i < self.pages)?
            }
            _ => return None,
        };
        Some(OutlineTarget::Page {
            slot,
            view: parse_view(view),
        })
    }

    /// The value of a named destination.
    fn named(&self, name: &[u8]) -> Option<&'a Object> {
        let cat = catalog(self.doc)?;
        let tree = get(self.doc, cat, b"Names")
            .and_then(|n| n.as_dict().ok())
            .and_then(|n| get(self.doc, n, b"Dests"))
            .and_then(|d| d.as_dict().ok());
        if let Some(found) = tree.and_then(|t| self.in_name_tree(t, name, 0, &mut HashSet::new())) {
            return Some(found);
        }
        // PDF 1.1: a dictionary of names in the catalog.
        get(self.doc, cat, b"Dests")
            .and_then(|d| d.as_dict().ok())
            .and_then(|d| d.get(name).ok())
    }

    fn in_name_tree(
        &self,
        node: &'a Dictionary,
        name: &[u8],
        depth: usize,
        seen: &mut HashSet<*const Dictionary>,
    ) -> Option<&'a Object> {
        if depth > MAX_NAME_DEPTH || !seen.insert(node as *const Dictionary) {
            return None;
        }
        if let Some(Object::Array(pairs)) = get(self.doc, node, b"Names") {
            for pair in pairs.chunks(2) {
                if let [key, value] = pair
                    && let Some(Object::String(k, _)) = deref(self.doc, key)
                    && k == name
                {
                    return Some(value);
                }
            }
        }
        if let Some(Object::Array(kids)) = get(self.doc, node, b"Kids") {
            for kid in kids {
                let Some(kid) = dict(self.doc, kid) else {
                    continue;
                };
                if let Some(found) = self.in_name_tree(kid, name, depth + 1, seen) {
                    return Some(found);
                }
            }
        }
        None
    }
}

/// How the writer finds pages: `page_ref` gives the page object a slot stands for now (`None`:
/// the page is gone), `unchanged` whether that is still the page object the file had there,
/// `same_place` whether the page is still at the position it had in the file (for a destination
/// that names it by number).
pub struct Pages<'a> {
    pub page_ref: &'a dyn Fn(PageId) -> Option<ObjectId>,
    pub unchanged: &'a dyn Fn(PageId) -> bool,
    pub same_place: &'a dyn Fn(PageId) -> bool,
}

/// Writes `tree` as the outline of the update: every item is an object (an item read from the
/// file keeps its number and its other entries), the catalog points at the root. An empty tree
/// removes the outline.
pub fn write(
    update: &mut Document,
    prev: &Document,
    tree: &[OutlineNode],
    base: &HashMap<ObjectId, BaseItem>,
    pages: &Pages<'_>,
    catalog: &mut Dictionary,
) {
    if tree.is_empty() {
        catalog.remove(b"Outlines");
        return;
    }
    let old_root = catalog
        .get(b"Outlines")
        .ok()
        .and_then(|o| o.as_reference().ok());
    let root = old_root.unwrap_or_else(|| update.new_object_id());
    let mut used = HashSet::new();
    let mut writer = Writer {
        update,
        prev,
        base,
        pages,
        used: &mut used,
    };
    let (first, last) = writer.level(tree, root);
    let mut root_dict = old_root
        .and_then(|id| prev.get_dictionary(id).ok().cloned())
        .unwrap_or_default();
    root_dict.set("Type", Object::Name(b"Outlines".to_vec()));
    root_dict.set("First", Object::Reference(first));
    root_dict.set("Last", Object::Reference(last));
    root_dict.set("Count", root_count(tree));
    update.set_object(root, root_dict);
    catalog.set("Outlines", Object::Reference(root));
}

struct Writer<'a> {
    update: &'a mut Document,
    prev: &'a Document,
    base: &'a HashMap<ObjectId, BaseItem>,
    pages: &'a Pages<'a>,
    used: &'a mut HashSet<ObjectId>,
}

impl Writer<'_> {
    /// Writes a list of siblings under `parent`; returns the first and the last object.
    fn level(&mut self, nodes: &[OutlineNode], parent: ObjectId) -> (ObjectId, ObjectId) {
        // The numbers first: every item names its neighbours.
        let ids: Vec<ObjectId> = nodes
            .iter()
            .map(|n| match n.origin {
                Some(id) if self.used.insert(id) => id,
                _ => {
                    let id = self.update.new_object_id();
                    self.used.insert(id);
                    id
                }
            })
            .collect();
        for (i, node) in nodes.iter().enumerate() {
            let id = ids[i];
            let from_file = node.origin == Some(id);
            let mut d = if from_file {
                self.prev.get_dictionary(id).cloned().unwrap_or_default()
            } else {
                Dictionary::new()
            };
            for key in STRUCTURE {
                d.remove(key);
            }
            // A title nobody changed keeps the bytes of the file.
            let base = node.origin.and_then(|id| self.base.get(&id));
            if !from_file || base.is_none_or(|b| b.title != node.title) {
                d.set("Title", encode_text(&node.title));
            }
            d.set("Parent", Object::Reference(parent));
            if i > 0 {
                d.set("Prev", Object::Reference(ids[i - 1]));
            }
            if let Some(next) = ids.get(i + 1) {
                d.set("Next", Object::Reference(*next));
            }
            if !node.children.is_empty() {
                let (first, last) = self.level(&node.children, id);
                d.set("First", Object::Reference(first));
                d.set("Last", Object::Reference(last));
            }
            if let Some(count) = count_of(node) {
                d.set("Count", count);
            }
            self.target(&mut d, node, from_file);
            self.update.set_object(id, d);
        }
        (ids[0], ids[ids.len() - 1])
    }

    fn target(&self, d: &mut Dictionary, node: &OutlineNode, from_file: bool) {
        let base = node.origin.and_then(|id| self.base.get(&id));
        let as_in_file = from_file && base.is_some_and(|b| b.target == node.target);
        let numbered = base.is_some_and(|b| b.numbered);
        // The page the file's destination names is still that page.
        let still = |slot: PageId| {
            if numbered {
                (self.pages.same_place)(slot)
            } else {
                (self.pages.unchanged)(slot)
            }
        };
        match &node.target {
            // The file's own action or destination stays as it is.
            OutlineTarget::Kept if from_file => {}
            OutlineTarget::None if as_in_file => {}
            OutlineTarget::Page { slot, .. } if as_in_file && still(*slot) => {}
            OutlineTarget::Page { slot, view } => {
                d.remove(b"A");
                match (self.pages.page_ref)(*slot) {
                    Some(page) => {
                        let mut dest = vec![Object::Reference(page)];
                        dest.extend(view_objects(view));
                        d.set("Dest", dest);
                    }
                    // The page was deleted: the bookmark stays, without a target.
                    None => {
                        d.remove(b"Dest");
                    }
                }
            }
            _ => {
                d.remove(b"A");
                d.remove(b"Dest");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_go_both_ways() {
        let views = [
            DestView::Xyz {
                left: None,
                top: Some(700.0),
                zoom: None,
            },
            DestView::Xyz {
                left: Some(10.0),
                top: Some(20.0),
                zoom: Some(1.5),
            },
            DestView::Fit,
            DestView::FitH(Some(100.0)),
            DestView::FitV(None),
            DestView::FitR([1.0, 2.0, 3.0, 4.0]),
            DestView::FitB,
            DestView::FitBH(None),
            DestView::FitBV(Some(5.0)),
        ];
        for view in views {
            assert_eq!(parse_view(&view_objects(&view)), view);
        }
        // Integers and an unknown name.
        assert_eq!(
            parse_view(&[
                Object::Name(b"XYZ".to_vec()),
                0.into(),
                842.into(),
                Object::Null
            ]),
            DestView::Xyz {
                left: Some(0.0),
                top: Some(842.0),
                zoom: None
            }
        );
        assert_eq!(
            parse_view(&[]),
            DestView::Xyz {
                left: None,
                top: None,
                zoom: None
            }
        );
    }
}
