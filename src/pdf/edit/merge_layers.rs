//! Merge Files (#203): the optional content (layers) of the pages that are taken.
//!
//! Two halves. [`read`] works while a source is read (`Source::take_linked`): the layers (`/OCG`)
//! that came along with the pages, which of them the source hides, and the parts of its default
//! configuration that name them (`/Order`, `/RBGroups`, `/Locked`, `/AS`). [`LayerMerge`] works in
//! the new file: one `/OCProperties` for all sources whose default configuration has the base state
//! ON and one `/OFF` list, so a source that hides everything but a few layers does not hide the
//! layers of the others.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::import::{Copy, shifted, shifted_dict};
use super::info::encode_text;
use crate::pdf::edit_parse as parse;

/// How deep `/Order` may be nested and how many of its entries are looked at.
const MAX_DEPTH: usize = 32;
const MAX_ENTRIES: usize = 100_000;

/// The layers of a source that came along, numbered as the set.
#[derive(Default)]
pub(super) struct LayerPart {
    /// `(number in the source, number in the set)` of every layer.
    pub layers: Vec<(ObjectId, ObjectId)>,
    /// The layers (as numbered in the set) the source hides by default.
    pub hidden: HashSet<ObjectId>,
    /// `/Order` reduced to the layers that came along; `None` when the source has none.
    pub order: Option<Vec<Object>>,
    pub groups: Vec<Vec<ObjectId>>,
    pub locked: Vec<ObjectId>,
    /// Entries of `/AS` (automatic states).
    pub auto: Vec<Dictionary>,
}

fn is_layer(copy: &Copy, new: ObjectId) -> bool {
    matches!(
        copy.objects.get(&new),
        Some(Object::Dictionary(d))
            if d.get(b"Type").and_then(|t| t.as_name()).is_ok_and(|t| t == b"OCG")
    )
}

/// The ids a list names (references to anything, resolved one level).
fn refs_of(doc: &Document, object: Option<&Object>) -> Vec<ObjectId> {
    let Some(Object::Array(items)) = object.and_then(|o| parse::resolve(doc, o)) else {
        return Vec::new();
    };
    items
        .iter()
        .take(MAX_ENTRIES)
        .filter_map(|o| o.as_reference().ok())
        .collect()
}

/// Reads the layers of `doc` that `copy` numbered. Runs after the copy of the pages is finished.
pub(super) fn read(doc: &Document, copy: &Copy) -> LayerPart {
    let mut part = LayerPart::default();
    let props = doc
        .catalog()
        .ok()
        .and_then(|c| parse::get(doc, c, b"OCProperties")?.as_dict().ok());
    // Every layer that has a number: those the properties list first, then the rest.
    let mut seen = HashSet::new();
    let mut candidates: Vec<ObjectId> = props
        .map(|p| refs_of(doc, p.get(b"OCGs").ok()))
        .unwrap_or_default();
    let mut rest: Vec<ObjectId> = copy.map.keys().copied().collect();
    rest.sort();
    candidates.extend(rest);
    let mut by_new: HashMap<ObjectId, ObjectId> = HashMap::new();
    for old in candidates {
        let Some(&new) = copy.map.get(&old) else {
            continue;
        };
        if is_layer(copy, new) && seen.insert(old) {
            part.layers.push((old, new));
            by_new.insert(new, old);
        }
    }
    if part.layers.is_empty() {
        return part;
    }
    let layer_of = |old: &ObjectId| {
        copy.map
            .get(old)
            .copied()
            .filter(|n| by_new.contains_key(n))
    };
    let Some(config) = props.and_then(|p| parse::get(doc, p, b"D")?.as_dict().ok()) else {
        return part;
    };
    let off_by_default = parse::get(doc, config, b"BaseState")
        .and_then(|b| b.as_name().ok())
        .is_some_and(|b| b == b"OFF");
    let on: HashSet<ObjectId> = refs_of(doc, config.get(b"ON").ok()).into_iter().collect();
    let off: HashSet<ObjectId> = refs_of(doc, config.get(b"OFF").ok()).into_iter().collect();
    for &(old, new) in &part.layers {
        let hidden = if off_by_default {
            !on.contains(&old)
        } else {
            off.contains(&old)
        };
        if hidden {
            part.hidden.insert(new);
        }
    }
    let layers: HashSet<ObjectId> = by_new.keys().copied().collect();
    if let Some(Object::Array(items)) = config
        .get(b"Order")
        .ok()
        .and_then(|o| parse::resolve(doc, o))
    {
        let mut budget = MAX_ENTRIES;
        let order = order_items(doc, items, copy, &layers, 0, &mut budget);
        if !order.is_empty() {
            part.order = Some(order);
        }
    }
    if let Some(Object::Array(groups)) = parse::get(doc, config, b"RBGroups") {
        for group in groups.iter().take(MAX_ENTRIES) {
            let members: Vec<ObjectId> = refs_of(doc, Some(group))
                .iter()
                .filter_map(&layer_of)
                .collect();
            if members.len() >= 2 {
                part.groups.push(members);
            }
        }
    }
    part.locked = refs_of(doc, config.get(b"Locked").ok())
        .iter()
        .filter_map(&layer_of)
        .collect();
    if let Some(Object::Array(states)) = parse::get(doc, config, b"AS") {
        for state in states.iter().take(MAX_ENTRIES) {
            let Some(state) = parse::resolve(doc, state).and_then(|s| s.as_dict().ok()) else {
                continue;
            };
            let members: Vec<Object> = refs_of(doc, state.get(b"OCGs").ok())
                .iter()
                .filter_map(&layer_of)
                .map(Object::Reference)
                .collect();
            let event = parse::get(doc, state, b"Event").filter(|e| e.as_name().is_ok());
            let category = parse::get(doc, state, b"Category")
                .and_then(|c| c.as_array().ok())
                .map(|names| {
                    names
                        .iter()
                        .filter_map(|n| parse::resolve(doc, n).filter(|n| n.as_name().is_ok()))
                        .cloned()
                        .collect::<Vec<_>>()
                });
            if let (Some(event), Some(category), false) = (event, category, members.is_empty()) {
                let mut clean = Dictionary::new();
                clean.set("Event", event.clone());
                clean.set("Category", category);
                clean.set("OCGs", members);
                part.auto.push(clean);
            }
        }
    }
    part
}

/// `/Order` reduced to the layers in `layers`: a text label stays as the first item of a branch,
/// a branch without a layer goes.
fn order_items(
    doc: &Document,
    items: &[Object],
    copy: &Copy,
    layers: &HashSet<ObjectId>,
    depth: usize,
    budget: &mut usize,
) -> Vec<Object> {
    let mut out = Vec::new();
    if depth > MAX_DEPTH {
        return out;
    }
    for (i, item) in items.iter().enumerate() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let branch = match item {
            Object::Reference(old) => {
                if let Some(&new) = copy.map.get(old).filter(|n| layers.contains(n)) {
                    out.push(Object::Reference(new));
                    continue;
                }
                match doc.get_object(*old) {
                    Ok(Object::Array(branch)) => Some(branch),
                    _ => None,
                }
            }
            Object::Array(branch) => Some(branch),
            Object::String(..) if i == 0 => {
                out.push(item.clone());
                None
            }
            _ => None,
        };
        if let Some(branch) = branch {
            let sub = order_items(doc, branch, copy, layers, depth + 1, budget);
            if sub.iter().any(|o| !matches!(o, Object::String(..))) {
                out.push(Object::Array(sub));
            }
        }
    }
    out
}

/// What one source gave to `/Order`.
struct Listing {
    name: String,
    order: Option<Vec<Object>>,
    /// All its layers, for a source that has no `/Order` while another has one.
    flat: Vec<Object>,
}

/// The layers of the new file: grows with every source.
#[derive(Default)]
pub(super) struct LayerMerge {
    layers: Vec<ObjectId>,
    off: Vec<ObjectId>,
    listings: Vec<Listing>,
    groups: Vec<Vec<Object>>,
    locked: Vec<Object>,
    auto: Vec<Dictionary>,
}

impl LayerMerge {
    /// Puts the layers of a run, whose objects are moved up by `offset`, into the file. `seen`
    /// holds the layers of the earlier runs of the same source (number in the source → number in
    /// the file): a page taken twice must not double its layers. Gives the layers of this run
    /// that are the same as an earlier one (new number → the earlier number); the caller
    /// replaces them in the objects of the run.
    pub(super) fn add(
        &mut self,
        part: LayerPart,
        offset: u32,
        seen: &mut HashMap<ObjectId, ObjectId>,
        first: bool,
        name: &str,
    ) -> HashMap<ObjectId, ObjectId> {
        let mut replace = HashMap::new();
        let mut flat = Vec::new();
        for &(old, new) in &part.layers {
            let moved = (new.0 + offset, new.1);
            if let Some(&earlier) = seen.get(&old) {
                replace.insert(moved, earlier);
                continue;
            }
            seen.insert(old, moved);
            self.layers.push(moved);
            flat.push(Object::Reference(moved));
            if part.hidden.contains(&new) {
                self.off.push(moved);
            }
        }
        if !first || part.layers.is_empty() {
            return replace;
        }
        let moved_ref = |id: &ObjectId| Object::Reference((id.0 + offset, id.1));
        self.listings.push(Listing {
            name: name.to_string(),
            order: part
                .order
                .map(|o| o.into_iter().map(|o| shifted(o, offset)).collect()),
            flat,
        });
        for group in &part.groups {
            self.groups.push(group.iter().map(moved_ref).collect());
        }
        self.locked.extend(part.locked.iter().map(moved_ref));
        self.auto
            .extend(part.auto.into_iter().map(|d| shifted_dict(d, offset)));
        replace
    }

    /// The `/OCProperties` of the new file; `None` without layers.
    pub(super) fn properties(&self) -> Option<Dictionary> {
        if self.layers.is_empty() {
            return None;
        }
        let list = |ids: &[ObjectId]| {
            ids.iter()
                .map(|&i| Object::Reference(i))
                .collect::<Vec<_>>()
        };
        let mut config = Dictionary::new();
        config.set("BaseState", Object::Name(b"ON".to_vec()));
        if !self.off.is_empty() {
            config.set("OFF", list(&self.off));
        }
        let ordered = self.listings.iter().any(|l| l.order.is_some());
        if ordered {
            let mut order: Vec<Object> = Vec::new();
            let several = self.listings.len() > 1;
            for listing in &self.listings {
                let items = listing
                    .order
                    .clone()
                    .unwrap_or_else(|| listing.flat.clone());
                if items.is_empty() {
                    continue;
                }
                if several {
                    let mut branch = vec![encode_text(&listing.name)];
                    branch.extend(items);
                    order.push(Object::Array(branch));
                } else {
                    order.extend(items);
                }
            }
            if !order.is_empty() {
                config.set("Order", order);
            }
        }
        if !self.groups.is_empty() {
            let groups: Vec<Object> = self.groups.iter().cloned().map(Object::Array).collect();
            config.set("RBGroups", groups);
        }
        if !self.locked.is_empty() {
            config.set("Locked", self.locked.clone());
        }
        if !self.auto.is_empty() {
            let states: Vec<Object> = self.auto.iter().cloned().map(Object::Dictionary).collect();
            config.set("AS", states);
        }
        let mut props = Dictionary::new();
        props.set("OCGs", list(&self.layers));
        props.set("D", config);
        Some(props)
    }
}

/// `object` with every reference in `replace` replaced.
pub(super) fn replaced(object: &mut Object, replace: &HashMap<ObjectId, ObjectId>) {
    match object {
        Object::Reference(id) => {
            if let Some(&to) = replace.get(id) {
                *id = to;
            }
        }
        Object::Array(items) => items.iter_mut().for_each(|o| replaced(o, replace)),
        Object::Dictionary(dict) => replaced_dict(dict, replace),
        Object::Stream(stream) => replaced_dict(&mut stream.dict, replace),
        _ => {}
    }
}

pub(super) fn replaced_dict(dict: &mut Dictionary, replace: &HashMap<ObjectId, ObjectId>) {
    for (_, value) in dict.iter_mut() {
        replaced(value, replace);
    }
}
