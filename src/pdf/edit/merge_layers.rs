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
#[derive(Clone, Debug, Default, PartialEq)]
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

impl LayerPart {
    /// Whether no layer came along.
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// The same layers numbered `offset` higher (the set is taken into a session, #207).
    pub fn shifted(&self, offset: u32) -> LayerPart {
        let moved = |id: &ObjectId| (id.0 + offset, id.1);
        LayerPart {
            layers: self
                .layers
                .iter()
                .map(|&(old, new)| (old, moved(&new)))
                .collect(),
            hidden: self.hidden.iter().map(moved).collect(),
            order: self
                .order
                .as_ref()
                .map(|o| o.iter().cloned().map(|o| shifted(o, offset)).collect()),
            groups: self
                .groups
                .iter()
                .map(|g| g.iter().map(moved).collect())
                .collect(),
            locked: self.locked.iter().map(moved).collect(),
            auto: self
                .auto
                .iter()
                .cloned()
                .map(|d| shifted_dict(d, offset))
                .collect(),
        }
    }

    /// Adds what `other` has (its layers are other ones: they are numbered after this one's).
    pub fn append(&mut self, other: LayerPart) {
        self.layers.extend(other.layers);
        self.hidden.extend(other.hidden);
        match (&mut self.order, other.order) {
            (Some(order), Some(more)) => order.extend(more),
            (none @ None, more) => *none = more,
            _ => {}
        }
        self.groups.extend(other.groups);
        self.locked.extend(other.locked);
        self.auto.extend(other.auto);
    }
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
    // The array after a layer holds the layers below it. When that layer did not come along, they
    // must not end up below the one before it.
    let mut headless = false;
    for (i, item) in items.iter().enumerate() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let branch = match item {
            Object::Reference(old) => {
                if let Some(&new) = copy.map.get(old).filter(|n| layers.contains(n)) {
                    out.push(Object::Reference(new));
                    headless = false;
                    continue;
                }
                match doc.get_object(*old) {
                    Ok(Object::Array(branch)) => Some(branch),
                    _ => {
                        headless = true;
                        continue;
                    }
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
            let labelled = matches!(sub.first(), Some(Object::String(..)));
            if headless && !labelled {
                out.extend(sub);
            } else if sub.iter().any(|o| !matches!(o, Object::String(..))) {
                out.push(Object::Array(sub));
            }
        }
        headless = false;
    }
    out
}

/// Every layer named in (a part of) an `/Order`.
fn layers_in(items: &[Object], out: &mut Vec<ObjectId>) {
    for item in items {
        match item {
            Object::Reference(id) => out.push(*id),
            Object::Array(items) => layers_in(items, out),
            _ => {}
        }
    }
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
    /// replaces them in the objects of the run. `listed`: an earlier run of the source has its
    /// place in the list already (starts `false`).
    pub(super) fn add(
        &mut self,
        part: LayerPart,
        offset: u32,
        seen: &mut HashMap<ObjectId, ObjectId>,
        listed: &mut bool,
        name: &str,
    ) -> HashMap<ObjectId, ObjectId> {
        let mut replace = HashMap::new();
        let mut flat = Vec::new();
        // The layers an earlier run of the source did not have.
        let mut fresh = HashSet::new();
        for &(old, new) in &part.layers {
            let moved = (new.0 + offset, new.1);
            if let Some(&earlier) = seen.get(&old) {
                replace.insert(moved, earlier);
                continue;
            }
            seen.insert(old, moved);
            fresh.insert(moved);
            self.layers.push(moved);
            flat.push(Object::Reference(moved));
            if part.hidden.contains(&new) {
                self.off.push(moved);
            }
        }
        if fresh.is_empty() {
            return replace;
        }
        let order: Option<Vec<Object>> = part
            .order
            .map(|o| o.into_iter().map(|o| shifted(o, offset)).collect());
        match self.listings.last_mut().filter(|_| *listed) {
            None => self.listings.push(Listing {
                name: name.to_string(),
                order,
                flat,
            }),
            // A later run of the same source: only what is new, after what is there.
            Some(listing) => {
                if let Some(order) = order {
                    let mut named = Vec::new();
                    layers_in(&order, &mut named);
                    named.retain(|id| fresh.contains(id));
                    let named = named.into_iter().map(Object::Reference);
                    listing.order.get_or_insert_default().extend(named);
                }
                listing.flat.extend(flat);
            }
        }
        *listed = true;
        let here = |id: &ObjectId| {
            let moved = (id.0 + offset, id.1);
            replace.get(&moved).copied().unwrap_or(moved)
        };
        for group in &part.groups {
            let group: Vec<ObjectId> = group.iter().map(here).collect();
            if group.iter().any(|id| fresh.contains(id)) {
                self.groups
                    .push(group.into_iter().map(Object::Reference).collect());
            }
        }
        let locked = part.locked.iter().map(here);
        self.locked.extend(
            locked
                .filter(|id| fresh.contains(id))
                .map(Object::Reference),
        );
        for state in part.auto {
            let mut state = shifted_dict(state, offset);
            if let Ok(Object::Array(layers)) = state.get_mut(b"OCGs") {
                layers.retain(|o| o.as_reference().is_ok_and(|id| fresh.contains(&id)));
                if !layers.is_empty() {
                    self.auto.push(state);
                }
            }
        }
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

/// Lists the layers that came with inserted pages in the `/OCProperties` of the catalog (#207);
/// what the document has stays as it is. Every layer is named in `/D /ON` or `/D /OFF`, so the
/// base state of the document does not decide. `/OCProperties`, `/D` and their lists may be
/// indirect or missing; they are written as direct ones.
pub(super) fn add_to_catalog(prev: &Document, catalog: &mut Dictionary, parts: &[&LayerPart]) {
    let parts: Vec<&LayerPart> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return;
    }
    let dict_of = |value: Option<&Object>| -> Dictionary {
        value
            .and_then(|v| prev.dereference(v).ok())
            .and_then(|(_, v)| v.as_dict().ok())
            .cloned()
            .unwrap_or_default()
    };
    let list_of = |value: Option<&Object>| -> Option<Vec<Object>> {
        value
            .and_then(|v| prev.dereference(v).ok())
            .and_then(|(_, v)| v.as_array().ok())
            .cloned()
    };
    let mut properties = dict_of(catalog.get(b"OCProperties").ok());
    let mut config = dict_of(properties.get(b"D").ok());
    let mut layers = list_of(properties.get(b"OCGs").ok()).unwrap_or_default();
    let had_layers = !layers.is_empty();
    let reference = |id: &ObjectId| Object::Reference(*id);
    let mut on = list_of(config.get(b"ON").ok()).unwrap_or_default();
    let mut off = list_of(config.get(b"OFF").ok()).unwrap_or_default();
    // A document that lists its layers keeps them listed: it gets an order only when it has one
    // (the ones it has would be left out of it). A document without layers gets one when a part
    // brings one.
    let existing = list_of(config.get(b"Order").ok());
    let create = existing.is_some() || (!had_layers && parts.iter().any(|p| p.order.is_some()));
    let mut order = existing.unwrap_or_default();
    let mut groups = list_of(config.get(b"RBGroups").ok()).unwrap_or_default();
    let mut locked = list_of(config.get(b"Locked").ok()).unwrap_or_default();
    let mut auto = list_of(config.get(b"AS").ok()).unwrap_or_default();
    for part in parts {
        for &(_, id) in &part.layers {
            layers.push(Object::Reference(id));
            if part.hidden.contains(&id) {
                off.push(Object::Reference(id));
            } else {
                on.push(Object::Reference(id));
            }
        }
        match &part.order {
            Some(items) => order.extend(items.iter().cloned()),
            None => order.extend(part.layers.iter().map(|(_, id)| reference(id))),
        }
        for group in &part.groups {
            groups.push(Object::Array(group.iter().map(reference).collect()));
        }
        locked.extend(part.locked.iter().map(reference));
        auto.extend(part.auto.iter().cloned().map(Object::Dictionary));
    }
    properties.set("OCGs", layers);
    config.set("ON", on);
    config.set("OFF", off);
    if create {
        config.set("Order", order);
    }
    for (key, list) in [("RBGroups", groups), ("Locked", locked), ("AS", auto)] {
        if !list.is_empty() {
            config.set(key, list);
        }
    }
    properties.set("D", config);
    catalog.set("OCProperties", properties);
}

/// The layers `doc` hides by default (its `/D`: `/OFF`, or everything not in `/ON` when the base
/// state is `/OFF`).
pub(super) fn hidden_in(doc: &Document) -> HashSet<ObjectId> {
    let Some(config) = doc
        .catalog()
        .ok()
        .and_then(|c| parse::get(doc, c, b"OCProperties")?.as_dict().ok())
        .and_then(|p| parse::get(doc, p, b"D")?.as_dict().ok())
    else {
        return HashSet::new();
    };
    let off_by_default = parse::get(doc, config, b"BaseState")
        .and_then(|b| b.as_name().ok())
        .is_some_and(|b| b == b"OFF");
    if off_by_default {
        let on: HashSet<ObjectId> = refs_of(doc, config.get(b"ON").ok()).into_iter().collect();
        let all = doc
            .catalog()
            .ok()
            .and_then(|c| parse::get(doc, c, b"OCProperties")?.as_dict().ok())
            .map(|p| refs_of(doc, p.get(b"OCGs").ok()))
            .unwrap_or_default();
        all.into_iter().filter(|id| !on.contains(id)).collect()
    } else {
        refs_of(doc, config.get(b"OFF").ok()).into_iter().collect()
    }
}
