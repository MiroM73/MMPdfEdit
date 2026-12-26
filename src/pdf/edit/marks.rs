//! Marks on pages (#106): what is written into the file, and how it is taken off again.
//!
//! Every mark is a content stream of its own: its dictionary carries `/MMPdfEditMark` (the kind)
//! and its content is wrapped in `/OC … BDC … EMC` of an optional content group that carries the
//! same key. The content of the page stays in its streams, between a `q` and a `Q` stream (also
//! tagged), so that it cannot leave a state behind. Removing drops the tagged streams; where
//! another program joined the streams of a page, the marked content of our groups is cut out.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::pages::inherited_raw;
use super::{EditError, EditSession, PageId, PageState};
use crate::pdf::appearance::{EmbeddedFont, FontUse, compressed};
use crate::pdf::edit_parse::operations;
use crate::pdf::marks::{Mark, MarkKind, Names, content};

/// The key of our streams and groups.
const TAG: &[u8] = b"MMPdfEditMark";
/// The key of a stream that is drawn under the content of the page.
const BEHIND: &[u8] = b"MMPdfEditBehind";
/// The tag of the `q` and `Q` around the content of a page.
const WRAP: &[u8] = b"Wrap";
/// The most a page's content is decoded to look for marks in joined streams.
const MAX_CONTENT: usize = 64 << 20;
/// The most unpacked content of one page that is searched for marks, all its parts together.
const MAX_PAGE_CONTENT: usize = 256 << 20;

/// The objects of the file as it will be: the newer ones (of the update, or of the sets an
/// inserted page came with: a copy of a page has more than one), else those of the file.
#[derive(Clone, Copy)]
struct Objects<'a> {
    newer: &'a [&'a BTreeMap<ObjectId, Object>],
    prev: &'a Document,
}

impl<'a> Objects<'a> {
    fn get(self, id: ObjectId) -> Option<&'a Object> {
        let new = self.newer.iter().find_map(|objects| objects.get(&id));
        new.or_else(|| self.prev.get_object(id).ok())
    }

    fn resolve(self, object: &'a Object) -> Option<&'a Object> {
        match object {
            Object::Reference(id) => self.get(*id),
            other => Some(other),
        }
    }

    fn dictionary(self, object: &'a Object) -> Option<&'a Dictionary> {
        self.resolve(object)?.as_dict().ok()
    }

    /// The content streams of a page, as `/Contents` names them.
    fn contents(self, page: &Dictionary) -> Vec<Object> {
        match page.get(b"Contents") {
            Ok(Object::Array(parts)) => parts.clone(),
            Ok(Object::Reference(r)) => match self.get(*r) {
                Some(Object::Array(parts)) => parts.clone(),
                Some(_) => vec![Object::Reference(*r)],
                None => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// The tag of a content stream of ours: (tag, drawn under the page).
    fn tag(self, part: &Object) -> Option<(Vec<u8>, bool)> {
        let Some(Object::Stream(stream)) = self.resolve(part) else {
            return None;
        };
        let tag = stream.dict.get(TAG).ok()?.as_name().ok()?;
        Some((tag.to_vec(), stream.dict.has(BEHIND)))
    }
}

/// The names of `/Resources /Properties` that are layers of ours.
fn layers_of(objects: Objects, resources: &Dictionary) -> Vec<(Vec<u8>, MarkKind)> {
    let Some(properties) = resources
        .get(b"Properties")
        .ok()
        .and_then(|p| objects.dictionary(p))
    else {
        return Vec::new();
    };
    properties
        .iter()
        .filter_map(|(name, group)| {
            let tag = objects.dictionary(group)?.get(TAG).ok()?.as_name().ok()?;
            Some((name.clone(), MarkKind::from_tag(tag)?))
        })
        .collect()
}

/// The resources of a page as a dictionary of its own, its sub-dictionaries too.
fn own_resources(objects: Objects, page: &Dictionary) -> Dictionary {
    let raw = match page.get(b"Resources") {
        Ok(value) => Some(value.clone()),
        Err(_) => inherited_raw(objects.prev, page, b"Resources"),
    };
    let mut resources = raw
        .as_ref()
        .and_then(|r| objects.dictionary(r))
        .cloned()
        .unwrap_or_default();
    for key in ["Font", "XObject", "ExtGState", "Properties"] {
        let inner = resources
            .get(key.as_bytes())
            .ok()
            .and_then(|value| objects.dictionary(value))
            .cloned();
        if let Some(inner) = inner {
            resources.set(key, inner);
        }
    }
    resources
}

/// Puts `id` into the `kind` dictionary of the resources under a free name that starts with
/// `stem` (the name it has there already, if it does).
fn add_resource(resources: &mut Dictionary, kind: &str, stem: &str, id: ObjectId) -> String {
    let mut inner = resources
        .get(kind.as_bytes())
        .ok()
        .and_then(|o| o.as_dict().ok())
        .cloned()
        .unwrap_or_default();
    let same = inner
        .iter()
        .find(|(_, v)| v.as_reference().ok() == Some(id))
        .map(|(name, _)| String::from_utf8_lossy(name).into_owned());
    if let Some(name) = same {
        return name;
    }
    let mut name = stem.to_owned();
    let mut n = 0;
    while inner.has(name.as_bytes()) {
        n += 1;
        name = format!("{stem}_{n}");
    }
    inner.set(name.as_str(), Object::Reference(id));
    resources.set(kind, inner);
    name
}

/// The content without the marked content of the layers `names`; `None` when it has none or
/// cannot be read.
pub(super) fn cut(bytes: &[u8], names: &[Vec<u8>]) -> Option<Vec<u8>> {
    let mut kept = Vec::new();
    // How deep inside a mark that goes the walk is.
    let (mut depth, mut cut) = (0usize, false);
    for op in operations(bytes) {
        let op = op.ok()?;
        if depth > 0 {
            match op.operator.as_str() {
                "BDC" | "BMC" => depth += 1,
                "EMC" => depth -= 1,
                _ => {}
            }
            continue;
        }
        let ours = op.operator == "BDC"
            && matches!(op.operands.as_slice(), [Object::Name(tag), Object::Name(name)]
                if tag == b"OC" && names.contains(name));
        if ours {
            (depth, cut) = (1, true);
            continue;
        }
        // As `Content::encode` writes a whole list.
        if !kept.is_empty() {
            kept.push(b'\n');
        }
        let one = Content { operations: [op] };
        kept.extend(one.encode().ok()?);
    }
    // A mark that does not end: better leave the page alone.
    (depth == 0 && cut).then_some(kept)
}

/// The layers of the file by kind.
fn layers(prev: &Document) -> HashMap<MarkKind, ObjectId> {
    let properties = prev
        .catalog()
        .ok()
        .and_then(|c| prev.dereference(c.get(b"OCProperties").ok()?).ok())
        .and_then(|(_, p)| p.as_dict().ok());
    let groups = properties
        .and_then(|p| prev.dereference(p.get(b"OCGs").ok()?).ok())
        .and_then(|(_, a)| a.as_array().ok());
    // One that the file hides would hide the marks too (#207: an inserted page can bring one).
    let hidden = super::merge_layers::hidden_in(prev);
    groups
        .into_iter()
        .flatten()
        .filter_map(|group| {
            let id = group.as_reference().ok()?;
            if hidden.contains(&id) {
                return None;
            }
            let tag = prev.get_dictionary(id).ok()?.get(TAG).ok()?;
            Some((MarkKind::from_tag(tag.as_name().ok()?)?, id))
        })
        .collect()
}

/// Lists new layers in the catalog, keeping what it has of others.
pub(super) fn add_layers(prev: &Document, catalog: &mut Dictionary, new: &[ObjectId]) {
    if new.is_empty() {
        return;
    }
    let dict_of = |value: Option<&Object>| -> Dictionary {
        value
            .and_then(|v| prev.dereference(v).ok())
            .and_then(|(_, v)| v.as_dict().ok())
            .cloned()
            .unwrap_or_default()
    };
    let with_new = |value: Option<&Object>| -> Vec<Object> {
        let mut list = value
            .and_then(|v| prev.dereference(v).ok())
            .and_then(|(_, v)| v.as_array().ok())
            .cloned()
            .unwrap_or_default();
        list.extend(new.iter().map(|&id| Object::Reference(id)));
        list
    };
    let mut properties: Dictionary = dict_of(catalog.get(b"OCProperties").ok());
    let mut shown: Dictionary = dict_of(properties.get(b"D").ok());
    let groups = with_new(properties.get(b"OCGs").ok());
    properties.set("OCGs", groups);
    let order = with_new(shown.get(b"Order").ok());
    shown.set("Order", order);
    // Listed as on: a base state of "off" must not hide them.
    let on = with_new(shown.get(b"ON").ok());
    shown.set("ON", on);
    properties.set("D", shown);
    catalog.set("OCProperties", properties);
}

/// Whether a value has our key in it, at any depth.
pub(super) fn has_tag(object: &Object) -> bool {
    match object {
        Object::Dictionary(d) => d.has(TAG) || d.iter().any(|(_, value)| has_tag(value)),
        Object::Array(items) => items.iter().any(has_tag),
        _ => false,
    }
}

impl EditSession {
    /// The kinds of mark (bits) a page has in the file, as it was read or inserted.
    fn file_marks(&self, slot: PageId) -> u8 {
        let prev = &self.doc;
        // An inserted page has its objects in the set it came with (not copied: a set of scans
        // is large).
        let (page, newer) = if slot >= self.base_pages {
            // Every set of the page: a copy of a page lives on the objects of its original too.
            let pools = self.pools.iter().filter(|p| p.slots.contains(&slot));
            (
                self.inserted.get(&slot),
                pools.map(|p| &p.objects).collect::<Vec<_>>(),
            )
        } else {
            (prev.get_dictionary(self.pages[slot].id).ok(), Vec::new())
        };
        let Some(page) = page else {
            return 0;
        };
        let objects = Objects {
            newer: &newer,
            prev,
        };
        let parts = objects.contents(page);
        let mut found = parts
            .iter()
            .filter_map(|part| MarkKind::from_tag(&objects.tag(part)?.0))
            .fold(0, |bits, kind| bits | kind.bit());
        if found != 0 {
            return found;
        }
        // Joined by another program: the layers of the page tell, and their marked content.
        let resources = own_resources(objects, page);
        let layers = layers_of(objects, &resources);
        if layers.is_empty() {
            return 0;
        }
        let mut left = MAX_PAGE_CONTENT;
        for part in &parts {
            let Some(Object::Stream(stream)) = objects.resolve(part) else {
                continue;
            };
            let Ok(bytes) = stream.get_plain_content_with_limit(MAX_CONTENT.min(left)) else {
                continue;
            };
            left -= bytes.len();
            for (name, kind) in &layers {
                if cut(&bytes, std::slice::from_ref(name)).is_some() {
                    found |= kind.bit();
                }
            }
        }
        found
    }

    /// The state of a [`super::PageOp::Mark`].
    pub(super) fn marked_state(
        &self,
        marks: &[(PageId, Mark)],
        replace: bool,
    ) -> Option<PageState> {
        let mut new: BTreeMap<PageId, Vec<Mark>> = BTreeMap::new();
        for (slot, mark) in marks {
            if self.view_of(*slot).is_some() {
                new.entry(*slot).or_default().push(mark.clone());
            }
        }
        let mut next = self.state.clone();
        for (slot, added) in new {
            let mut list = next.marks.get(&slot).map_or_else(Vec::new, |m| m.to_vec());
            if replace {
                let kinds = added.iter().fold(0, |bits, m| bits | m.look.kind.bit());
                list.retain(|m| m.look.kind.bit() & kinds == 0);
                let had = self.file_marks(slot) & kinds;
                if had != 0 {
                    *next.stripped.entry(slot).or_default() |= had;
                }
            }
            list.extend(added);
            next.marks.insert(slot, list.into());
        }
        (next != self.state).then_some(next)
    }

    /// The state of a [`super::PageOp::Unmark`]; `None` when no page has such a mark.
    pub(super) fn unmarked_state(&self, pages: &[PageId], kinds: u8) -> Option<PageState> {
        let mut next = self.state.clone();
        for &slot in pages {
            if self.view_of(slot).is_none() {
                continue;
            }
            if let Some(marks) = next.marks.get(&slot) {
                let mut list = marks.to_vec();
                list.retain(|m| m.look.kind.bit() & kinds == 0);
                if list.is_empty() {
                    next.marks.remove(&slot);
                } else if list.len() != marks.len() {
                    next.marks.insert(slot, list.into());
                }
            }
            let done = next.stripped.get(&slot).copied().unwrap_or(0);
            let had = self.file_marks(slot) & kinds & !done;
            if had != 0 {
                next.stripped.insert(slot, done | had);
            }
        }
        (next != self.state).then_some(next)
    }

    /// Writes the marks of the pages into the update; the new layers come back.
    pub(super) fn write_marks(
        &self,
        update: &mut Document,
        dicts: &mut BTreeMap<PageId, Dictionary>,
    ) -> Result<Vec<ObjectId>, EditError> {
        let mut slots: Vec<PageId> = self.state.marks.keys().copied().collect();
        slots.extend(self.state.stripped.keys());
        slots.sort_unstable();
        slots.dedup();
        slots.retain(|&slot| self.view_of(slot).is_some());
        if slots.is_empty() {
            return Ok(Vec::new());
        }
        let prev = &self.doc;
        let marks_of =
            |slot: PageId| -> &[Mark] { self.state.marks.get(&slot).map_or(&[], |m| m.as_slice()) };

        // One subset of each font for all pages.
        let mut uses: BTreeMap<&str, FontUse> = BTreeMap::new();
        for mark in slots.iter().flat_map(|&slot| marks_of(slot)) {
            if mark.look.image.is_some() {
                continue;
            }
            let used = uses
                .entry(mark.look.font.name())
                .or_insert_with(|| FontUse::new(&mark.look.font));
            for (_, text) in &mark.texts {
                used.add(text);
            }
        }
        let mut fonts: HashMap<&str, EmbeddedFont> = HashMap::new();
        for (name, used) in uses {
            fonts.insert(name, used.embed(update).map_err(EditError::Font)?);
        }

        let mut groups = layers(prev);
        let mut new_layers = Vec::new();
        let mut states: HashMap<u8, ObjectId> = HashMap::new();
        let mut images: HashMap<usize, ObjectId> = HashMap::new();
        let mut wrap = |operator: &[u8]| {
            let dict = dictionary! { "MMPdfEditMark" => Object::Name(WRAP.to_vec()) };
            update.add_object(Stream::new(dict, operator.to_vec()))
        };
        let q = wrap(b"q\n");
        let big_q = wrap(b"Q\n");

        for slot in slots {
            let stripped = self.state.stripped.get(&slot).copied().unwrap_or(0);
            for mark in marks_of(slot) {
                let kind = mark.look.kind;
                groups.entry(kind).or_insert_with(|| {
                    let id = update.add_object(dictionary! {
                        "Type" => "OCG",
                        "Name" => Object::string_literal(kind.layer()),
                        "MMPdfEditMark" => kind.tag(),
                    });
                    new_layers.push(id);
                    id
                });
            }
            // What the page has now: the file's content, and ours that stays apart from it.
            let page = self.page_dict(dicts, slot)?.clone();
            let (mut under, mut body, mut over) = (Vec::new(), Vec::new(), Vec::new());
            // Content with a mark cut out of it: new objects, the old ones may serve other pages.
            let mut cuts: Vec<(usize, Vec<u8>)> = Vec::new();
            let mut resources = {
                let newer = [&update.objects];
                let objects = Objects {
                    newer: &newer,
                    prev,
                };
                let resources = own_resources(objects, &page);
                let gone: Vec<Vec<u8>> = layers_of(objects, &resources)
                    .into_iter()
                    .filter_map(|(name, kind)| (kind.bit() & stripped != 0).then_some(name))
                    .collect();
                let mut left = MAX_PAGE_CONTENT;
                for part in objects.contents(&page) {
                    match objects.tag(&part) {
                        Some((tag, _)) if tag == WRAP => {}
                        Some((tag, behind)) => {
                            let kind = MarkKind::from_tag(&tag);
                            if kind.is_some_and(|k| k.bit() & stripped != 0) {
                                continue;
                            }
                            if behind { &mut under } else { &mut over }.push(part);
                        }
                        None => {
                            if !gone.is_empty()
                                && let Some(Object::Stream(s)) = objects.resolve(&part)
                                && let Ok(bytes) =
                                    s.get_plain_content_with_limit(MAX_CONTENT.min(left))
                            {
                                left -= bytes.len();
                                if let Some(rest) = cut(&bytes, &gone) {
                                    cuts.push((body.len(), rest));
                                }
                            }
                            body.push(part);
                        }
                    }
                }
                resources
            };
            for (at, rest) in cuts {
                let stream = compressed(Dictionary::new(), rest);
                body[at] = Object::Reference(update.add_object(stream));
            }

            let shown = self.shown_geometry(slot);
            let (width, height) = shown.view_size();
            // The view with its origin at the bottom left, in the coordinates of the page.
            let origin = shown.to_user(0.0, height);
            let right = shown.to_user(1.0, height);
            let up = shown.to_user(0.0, height - 1.0);
            let matrix = [
                right.0 - origin.0,
                right.1 - origin.1,
                up.0 - origin.0,
                up.1 - origin.1,
                origin.0,
                origin.1,
            ];
            let (mut new_under, mut new_over) = (Vec::new(), Vec::new());
            for mark in marks_of(slot) {
                let look = &mark.look;
                let group = groups[&look.kind];
                let layer = add_resource(&mut resources, "Properties", "MMLayer", group);
                let state = (look.opacity < 100).then(|| {
                    let id = *states.entry(look.opacity).or_insert_with(|| {
                        let alpha = f32::from(look.opacity) / 100.0;
                        update.add_object(dictionary! {
                            "Type" => "ExtGState", "ca" => alpha, "CA" => alpha,
                        })
                    });
                    add_resource(&mut resources, "ExtGState", "MMState", id)
                });
                let image = look.image.as_ref().map(|(image, _)| {
                    let key = Arc::as_ptr(image) as usize;
                    let id = *images.entry(key).or_insert_with(|| image.add_to(update));
                    add_resource(&mut resources, "XObject", "MMImage", id)
                });
                let font = fonts.get(look.font.name());
                let font_name = font
                    .filter(|_| look.image.is_none())
                    .map(|f| add_resource(&mut resources, "Font", "MMFont", f.id));
                let names = Names {
                    layer: &layer,
                    state: state.as_deref(),
                    font: font_name.as_deref(),
                    image: image.as_deref(),
                };
                let text = content(mark, (width, height), matrix, &names, font);
                let mut dict = dictionary! { "MMPdfEditMark" => look.kind.tag() };
                if look.behind {
                    dict.set("MMPdfEditBehind", true);
                }
                let id = update.add_object(compressed(dict, text.into_bytes()));
                let list = if look.behind {
                    &mut new_under
                } else {
                    &mut new_over
                };
                list.push(Object::Reference(id));
            }

            let plain =
                under.is_empty() && over.is_empty() && new_under.is_empty() && new_over.is_empty();
            let mut parts = under;
            parts.append(&mut new_under);
            if !plain {
                parts.push(Object::Reference(q));
            }
            parts.append(&mut body);
            if !plain {
                parts.push(Object::Reference(big_q));
            }
            parts.append(&mut over);
            parts.append(&mut new_over);
            let page = self.page_dict(dicts, slot)?;
            page.set("Contents", parts);
            page.set("Resources", resources);
        }
        Ok(new_layers)
    }
}
