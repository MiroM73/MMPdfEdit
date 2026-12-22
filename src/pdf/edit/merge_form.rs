//! Merge Files (#145): the links and the form fields of the pages that are taken.
//!
//! Two halves. [`Linker`] works while a source is read (`Source::take_linked`): it turns the links of
//! the pages into annotations of their own whose destination the merger sets once it knows where the
//! pages are, and it takes the widgets together with exactly the field nodes above them (a field's
//! `/Kids` lists widgets of pages that are not taken; following it would pull them in). [`FormMerge`]
//! works in the new file: it renames root fields whose name an earlier source already uses, puts the
//! default resources `/DR` of the sources into one and writes the `/AcroForm`.

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};

use super::import::{Copy, ImportSet, shifted_dict};
use super::info::{decode_text, encode_text};
use super::merge_layers::LayerPart;
use super::merge_tags::TagPart;
use super::outline::DestView;
use super::outline_io::resolve_dest;
use crate::pdf::edit_parse as parse;
use crate::pdf::form;

/// How many levels of `/Parent` a field may have before the file counts as damaged.
const MAX_DEPTH: usize = 64;
/// How many nodes of an object may be compared when two resources are told apart.
const COMPARE_BUDGET: usize = 20_000;
/// How deep two resources are compared.
const COMPARE_DEPTH: usize = 12;

/// What of a link refers to other objects of its file or runs something: the destination is set
/// again by the merger, only a plain web address stays as an action.
const LINK_ONLY_HERE: [&[u8]; 9] = [
    b"P",
    b"PA",
    b"AA",
    b"StructParent",
    b"Popup",
    b"A",
    b"Dest",
    b"Parent",
    b"IRT",
];

/// What of a field node ties it to its file (the tree is written again, `/A` is cleaned).
const FIELD_ONLY_HERE: [&[u8]; 9] = [
    b"P",
    b"AA",
    b"StructParent",
    b"Popup",
    b"A",
    b"Kids",
    b"IRT",
    b"StructParents",
    b"Lock",
];

/// A link whose destination the merger sets.
pub(super) struct LinkSlot {
    /// The annotation, numbered as the set.
    pub annot: ObjectId,
    /// The page of the source it leads to (0-based).
    pub page: usize,
    pub view: DestView,
}

/// The fields taken from one source, numbered as the set.
#[derive(Default)]
pub(super) struct FormPart {
    /// The nodes that have no parent: they go into `/Fields`.
    roots: Vec<ObjectId>,
    /// Every node written (a node of the tree or a widget).
    nodes: Vec<ObjectId>,
    /// The default resources of the source: category → name → resource.
    dr: BTreeMap<Vec<u8>, Dictionary>,
    /// `/DA` and `/Q` of the form, which the fields of the source inherit.
    da: Option<Object>,
    q: Option<Object>,
    need_appearances: bool,
}

/// Pages of a source with what [`Linker`] found.
pub(super) struct LinkedSet {
    pub set: ImportSet,
    pub links: Vec<LinkSlot>,
    pub form: FormPart,
    pub layers: LayerPart,
    pub tags: Option<TagPart>,
}

/// A clean action that opens a web address, if `action` is one.
pub(super) fn uri_action(doc: &Document, action: &Dictionary) -> Option<Object> {
    let name = parse::get(doc, action, b"S")?.as_name().ok()?;
    if name != b"URI" {
        return None;
    }
    let bytes = parse::get(doc, action, b"URI")?.as_str().ok()?;
    let mut clean = Dictionary::new();
    clean.set("S", Object::Name(b"URI".to_vec()));
    clean.set("URI", Object::String(bytes.to_vec(), StringFormat::Literal));
    Some(Object::Dictionary(clean))
}

fn is_tree_object(doc: &Document, id: ObjectId) -> bool {
    doc.get_dictionary(id)
        .ok()
        .and_then(|d| d.get(b"Type").ok()?.as_name().ok())
        .is_some_and(|t| matches!(t, b"Page" | b"Pages" | b"Catalog"))
}

/// A signature field that has been signed: the signature cannot be valid in a merged file.
fn signed(doc: &Document, widget: &Dictionary) -> bool {
    let chain = form::chain(doc, widget);
    let signature = form::inherited(doc, &chain, b"FT")
        .and_then(|o| o.as_name().ok())
        .is_some_and(|n| n == b"Sig");
    signature && form::inherited(doc, &chain, b"V").is_some_and(|v| !matches!(v, Object::Null))
}

/// Takes links and widgets of the pages of one source.
pub(super) struct Linker<'a> {
    doc: &'a Document,
    slot_of: HashMap<ObjectId, usize>,
    count: usize,
    /// Every page of the source that is taken (in any run).
    all: &'a HashSet<usize>,
    /// Numbers for the links, which the page names before the copy knows their new number.
    synthetic: u32,
    links: Vec<LinkSlot>,
    /// The field nodes needed, in the order they were found.
    order: Vec<ObjectId>,
    known: HashSet<ObjectId>,
    roots: Vec<ObjectId>,
    /// Nodes whose `/Parent` is not followed (a cycle or too deep).
    cut: HashSet<ObjectId>,
    /// The widgets of the page being read; `page_of` says which page they are on.
    on_page: Vec<ObjectId>,
    page_of: HashMap<ObjectId, ObjectId>,
    form: FormPart,
}

impl<'a> Linker<'a> {
    pub(super) fn new(doc: &'a Document, all: &'a HashSet<usize>) -> Self {
        let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
        Self {
            doc,
            count: ids.len(),
            slot_of: ids.into_iter().enumerate().map(|(i, id)| (id, i)).collect(),
            all,
            synthetic: u32::MAX,
            links: Vec::new(),
            order: Vec::new(),
            known: HashSet::new(),
            roots: Vec::new(),
            cut: HashSet::new(),
            on_page: Vec::new(),
            page_of: HashMap::new(),
            form: FormPart::default(),
        }
    }

    pub(super) fn into_parts(self) -> (Vec<LinkSlot>, FormPart) {
        (self.links, self.form)
    }

    /// The target of a destination, when its page is taken.
    fn target(&self, dest: &Object) -> Option<(usize, DestView)> {
        let (page, view) = resolve_dest(self.doc, dest, &self.slot_of, self.count)?;
        self.all.contains(&page).then_some((page, view))
    }

    /// A link: an annotation of its own that goes along when it leads to a page that is taken
    /// (the destination is set later) or to a web address; anything else is dropped.
    pub(super) fn link(&mut self, copy: &mut Copy, dict: &Dictionary) -> Option<Object> {
        let doc = self.doc;
        let mut web = None;
        let mut goes = None;
        match parse::get(doc, dict, b"A").and_then(|o| o.as_dict().ok()) {
            Some(action) => {
                match parse::get(doc, action, b"S").and_then(|s| s.as_name().ok()) {
                    Some(b"URI") => web = Some(uri_action(doc, action)?),
                    Some(b"GoTo") => goes = Some(self.target(action.get(b"D").ok()?)?),
                    _ => return None,
                };
            }
            None => goes = Some(self.target(dict.get(b"Dest").ok()?)?),
        }
        let mut clean = dict.clone();
        for key in LINK_ONLY_HERE {
            clean.remove(key);
        }
        let mut clean = copy.rewrite_dict(doc, clean);
        if let Some(action) = web {
            clean.set("A", action);
        }
        let new = copy.fresh();
        copy.objects.insert(new, Object::Dictionary(clean));
        self.synthetic -= 1;
        let named = (self.synthetic, 0);
        copy.map.insert(named, new);
        if let Some((page, view)) = goes {
            self.links.push(LinkSlot {
                annot: new,
                page,
                view,
            });
        }
        Some(Object::Reference(named))
    }

    /// A widget: it goes along with the nodes above it. Its object is written when the source is
    /// finished, so that `/Kids` lists only the nodes that are needed.
    pub(super) fn widget(
        &mut self,
        copy: &mut Copy,
        object: &Object,
        dict: &Dictionary,
    ) -> Option<Object> {
        // A widget written into `/Annots` cannot be part of the field tree.
        let old = object.as_reference().ok()?;
        if signed(self.doc, dict) {
            return None;
        }
        if !self.known.contains(&old) {
            // Something else numbered it already: it would be copied as the file has it.
            if copy.map.contains_key(&old) {
                return None;
            }
            self.walk(copy, old);
        }
        self.on_page.push(old);
        Some(Object::Reference(old))
    }

    /// Numbers the widget and the nodes above it that are not numbered yet.
    fn walk(&mut self, copy: &mut Copy, widget: ObjectId) {
        let mut at = widget;
        let mut here = HashSet::new();
        let mut last = widget;
        for _ in 0..MAX_DEPTH {
            if self.known.contains(&at) {
                // A node of this very walk: the parents lead round in a circle.
                if here.contains(&at) {
                    self.cut.insert(last);
                    self.roots.push(last);
                }
                return;
            }
            let new = copy.fresh();
            copy.map.insert(at, new);
            self.known.insert(at);
            here.insert(at);
            self.order.push(at);
            last = at;
            let parent = self
                .doc
                .get_dictionary(at)
                .ok()
                .and_then(|d| d.get(b"Parent").ok()?.as_reference().ok())
                .filter(|&p| !is_tree_object(self.doc, p) && self.doc.get_dictionary(p).is_ok());
            match parent {
                Some(parent) => at = parent,
                None => {
                    self.roots.push(at);
                    return;
                }
            }
        }
        self.cut.insert(last);
        self.roots.push(last);
    }

    /// The page the widgets read since the last page are on has its new object.
    pub(super) fn page_done(&mut self, page: ObjectId) {
        for widget in self.on_page.drain(..) {
            self.page_of.entry(widget).or_insert(page);
        }
    }

    /// Writes the field nodes and takes the resources of the form. Runs before the copy finishes.
    pub(super) fn finish(&mut self, copy: &mut Copy) {
        let doc = self.doc;
        if self.order.is_empty() {
            return;
        }
        // The children of every node, as the nodes themselves say.
        let mut children: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
        for &node in &self.order {
            if let Some(parent) = self.parent_of(node) {
                children.entry(parent).or_default().push(node);
            }
        }
        for &old in &self.order {
            let new = copy.map[&old];
            let Ok(source) = doc.get_dictionary(old) else {
                continue;
            };
            let mut dict = source.clone();
            for key in FIELD_ONLY_HERE {
                dict.remove(key);
            }
            if self.parent_of(old).is_none() {
                dict.remove(b"Parent");
            }
            if let Some(kids) = children.get(&old) {
                let listed: Vec<ObjectId> = parse::get(doc, source, b"Kids")
                    .and_then(|o| o.as_array().ok())
                    .map(|a| a.iter().filter_map(|o| o.as_reference().ok()).collect())
                    .unwrap_or_default();
                let mut kids = kids.clone();
                kids.sort_by_key(|k| listed.iter().position(|l| l == k).unwrap_or(usize::MAX));
                dict.set(
                    "Kids",
                    kids.into_iter().map(Object::Reference).collect::<Vec<_>>(),
                );
            }
            let mut dict = copy.rewrite_dict(doc, dict);
            if let Some(action) = parse::get(doc, source, b"A")
                .and_then(|o| o.as_dict().ok())
                .and_then(|a| uri_action(doc, a))
            {
                dict.set("A", action);
            }
            if let Some(&page) = self.page_of.get(&old) {
                dict.set("P", Object::Reference(page));
            }
            copy.objects.insert(new, Object::Dictionary(dict));
            self.form.nodes.push(new);
        }
        self.form.roots = self.roots.iter().map(|r| copy.map[r]).collect();
        self.take_resources(copy);
    }

    /// The node above `node` when it is part of the walk and the link to it is followed.
    fn parent_of(&self, node: ObjectId) -> Option<ObjectId> {
        if self.cut.contains(&node) {
            return None;
        }
        let parent = self
            .doc
            .get_dictionary(node)
            .ok()?
            .get(b"Parent")
            .ok()?
            .as_reference()
            .ok()?;
        self.known.contains(&parent).then_some(parent)
    }

    fn take_resources(&mut self, copy: &mut Copy) {
        let doc = self.doc;
        let Some(acro) = form::acro_form(doc) else {
            return;
        };
        self.form.need_appearances = matches!(
            parse::get(doc, acro, b"NeedAppearances"),
            Some(Object::Boolean(true))
        );
        self.form.da = parse::get(doc, acro, b"DA")
            .filter(|o| matches!(o, Object::String(..)))
            .cloned();
        self.form.q = parse::get(doc, acro, b"Q")
            .filter(|o| matches!(o, Object::Integer(_)))
            .cloned();
        let Some(resources) = parse::get(doc, acro, b"DR").and_then(|o| o.as_dict().ok()) else {
            return;
        };
        for (category, value) in resources {
            let Some(entries) = parse::resolve(doc, value).and_then(|o| o.as_dict().ok()) else {
                continue;
            };
            let mut taken = Dictionary::new();
            for (name, entry) in entries {
                taken.set(name.clone(), copy.rewrite(doc, entry.clone()));
            }
            self.form.dr.insert(category.clone(), taken);
        }
    }
}

/// The form of the new file: grows with every source.
#[derive(Default)]
pub(super) struct FormMerge {
    fields: Vec<ObjectId>,
    /// The names of the root fields so far.
    names: HashSet<String>,
    dr: BTreeMap<Vec<u8>, Dictionary>,
    need_appearances: bool,
}

impl FormMerge {
    /// Puts the form part of a source, whose objects are in `objects` moved up by `offset`, into
    /// the form.
    pub(super) fn add(
        &mut self,
        objects: &mut BTreeMap<ObjectId, Object>,
        part: FormPart,
        offset: u32,
    ) {
        if part.roots.is_empty() {
            return;
        }
        let moved = |id: ObjectId| (id.0 + offset, id.1);
        self.need_appearances |= part.need_appearances;
        let fonts = self.take_resources(objects, part.dr, offset);
        if !fonts.is_empty() {
            for &node in &part.nodes {
                if let Some(Object::Dictionary(dict)) = objects.get_mut(&moved(node)) {
                    rename_in_da(dict, &fonts);
                }
            }
        }
        let da = part.da.map(|da| match da {
            Object::String(bytes, format) => Object::String(rename_fonts(&bytes, &fonts), format),
            other => other,
        });
        let own: Vec<(ObjectId, Option<String>)> = part
            .roots
            .iter()
            .map(|&root| (moved(root), name_of(objects, moved(root))))
            .collect();
        let here: HashSet<String> = own.iter().filter_map(|(_, n)| n.clone()).collect();
        let mut renamed: HashMap<String, String> = HashMap::new();
        for (id, name) in own {
            let Some(Object::Dictionary(dict)) = objects.get_mut(&id) else {
                continue;
            };
            if let Some(name) = name {
                let now = renamed.entry(name.clone()).or_insert_with(|| {
                    if self.names.contains(&name) {
                        free_name(&name, &[&self.names, &here])
                    } else {
                        name.clone()
                    }
                });
                if *now != name {
                    dict.set("T", encode_text(now));
                }
            }
            if !dict.has(b"DA")
                && let Some(da) = &da
            {
                dict.set("DA", da.clone());
            }
            if !dict.has(b"Q")
                && let Some(q) = &part.q
            {
                dict.set("Q", q.clone());
            }
            self.fields.push(id);
        }
        self.names.extend(renamed.into_values());
    }

    /// The resources of a source go into the common ones; gives the new names of its fonts.
    fn take_resources(
        &mut self,
        objects: &BTreeMap<ObjectId, Object>,
        resources: BTreeMap<Vec<u8>, Dictionary>,
        offset: u32,
    ) -> HashMap<Vec<u8>, Vec<u8>> {
        let mut fonts = HashMap::new();
        for (category, entries) in resources {
            let entries = shifted_dict(entries, offset);
            let target = self.dr.entry(category.clone()).or_default();
            for (name, entry) in entries {
                if !target.has(&name) {
                    target.set(name, entry);
                    continue;
                }
                let Ok(have) = target.get(&name) else {
                    continue;
                };
                let mut budget = COMPARE_BUDGET;
                if same(have, &entry, objects, &mut budget, 0) {
                    continue;
                }
                // The same resource may have been put under a new name by an earlier source.
                let mut at = 2;
                let free = loop {
                    let mut candidate = name.clone();
                    candidate.extend(format!("_{at}").bytes());
                    match target.get(&candidate) {
                        Err(_) => break Some(candidate),
                        Ok(taken) => {
                            let mut budget = COMPARE_BUDGET;
                            if same(taken, &entry, objects, &mut budget, 0) {
                                if category == b"Font" {
                                    fonts.insert(name.clone(), candidate);
                                }
                                break None;
                            }
                        }
                    }
                    at += 1;
                };
                if let Some(free) = free {
                    if category == b"Font" {
                        fonts.insert(name, free.clone());
                    }
                    target.set(free, entry);
                }
            }
        }
        fonts
    }

    /// The `/AcroForm` of the new file; `None` without fields.
    pub(super) fn acro_form(&self) -> Option<Dictionary> {
        if self.fields.is_empty() {
            return None;
        }
        let mut acro = Dictionary::new();
        acro.set(
            "Fields",
            self.fields
                .iter()
                .map(|&id| Object::Reference(id))
                .collect::<Vec<_>>(),
        );
        let mut resources = Dictionary::new();
        for (category, entries) in &self.dr {
            if !entries.is_empty() {
                resources.set(category.clone(), Object::Dictionary(entries.clone()));
            }
        }
        if !resources.is_empty() {
            acro.set("DR", resources);
        }
        if self.need_appearances {
            acro.set("NeedAppearances", true);
        }
        Some(acro)
    }
}

/// The name of a field node as text.
fn name_of(objects: &BTreeMap<ObjectId, Object>, id: ObjectId) -> Option<String> {
    let Object::Dictionary(dict) = objects.get(&id)? else {
        return None;
    };
    match dict.get(b"T").ok()? {
        Object::String(bytes, _) => Some(decode_text(bytes)),
        Object::Reference(r) => match objects.get(r)? {
            Object::String(bytes, _) => Some(decode_text(bytes)),
            _ => None,
        },
        _ => None,
    }
}

/// `name_2`, `name_3` … the first that none of `used` has.
fn free_name(name: &str, used: &[&HashSet<String>]) -> String {
    (2..)
        .map(|n| format!("{name}_{n}"))
        .find(|candidate| used.iter().all(|set| !set.contains(candidate)))
        .unwrap_or_default()
}

fn rename_in_da(dict: &mut Dictionary, fonts: &HashMap<Vec<u8>, Vec<u8>>) {
    if let Ok(Object::String(bytes, _)) = dict.get_mut(b"DA") {
        *bytes = rename_fonts(bytes, fonts);
    }
}

fn is_delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace() || b"()<>[]{}/%".contains(&byte)
}

/// A default-appearance string with the font names in `fonts` replaced. Only names are replaced
/// (`/Helv` is the start of `/Helvetica`, but not the same name), strings are left alone.
pub(super) fn rename_fonts(da: &[u8], fonts: &HashMap<Vec<u8>, Vec<u8>>) -> Vec<u8> {
    if fonts.is_empty() {
        return da.to_vec();
    }
    let mut out = Vec::with_capacity(da.len() + 8);
    let mut i = 0;
    while i < da.len() {
        match da[i] {
            b'(' => {
                let start = i;
                let mut depth = 0;
                while i < da.len() {
                    match da[i] {
                        b'\\' => i += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                out.extend_from_slice(&da[start..i.min(da.len())]);
            }
            b'/' => {
                let start = i + 1;
                let mut end = start;
                while end < da.len() && !is_delimiter(da[end]) {
                    end += 1;
                }
                let name = &da[start..end];
                out.push(b'/');
                out.extend_from_slice(fonts.get(name).map_or(name, Vec::as_slice));
                i = end;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    out
}

/// Whether two resources are the same, following references (down to a depth and a number of
/// steps, past which they count as different).
fn same(
    a: &Object,
    b: &Object,
    objects: &BTreeMap<ObjectId, Object>,
    budget: &mut usize,
    depth: usize,
) -> bool {
    if depth > COMPARE_DEPTH || *budget == 0 {
        return false;
    }
    *budget -= 1;
    match (a, b) {
        (Object::Reference(x), Object::Reference(y)) if x == y => true,
        (Object::Reference(x), _) => objects
            .get(x)
            .is_some_and(|a| same(a, b, objects, budget, depth + 1)),
        (_, Object::Reference(y)) => objects
            .get(y)
            .is_some_and(|b| same(a, b, objects, budget, depth + 1)),
        (Object::Dictionary(x), Object::Dictionary(y)) => same_dict(x, y, objects, budget, depth),
        (Object::Stream(x), Object::Stream(y)) => {
            x.content == y.content && same_dict(&x.dict, &y.dict, objects, budget, depth)
        }
        (Object::Array(x), Object::Array(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|(x, y)| same(x, y, objects, budget, depth + 1))
        }
        (a, b) => a == b,
    }
}

fn same_dict(
    x: &Dictionary,
    y: &Dictionary,
    objects: &BTreeMap<ObjectId, Object>,
    budget: &mut usize,
    depth: usize,
) -> bool {
    x.len() == y.len()
        && x.iter().all(|(key, value)| {
            y.get(key)
                .is_ok_and(|other| same(value, other, objects, budget, depth + 1))
        })
}
