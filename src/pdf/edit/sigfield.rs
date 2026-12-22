//! Taking out an empty signature field (#187).
//!
//! A signature field that was added by mistake and never signed has no entry in the session as a
//! form field (`form::widget` knows no `/FT /Sig`). It gets one of its own, `Annot::EmptySignature`
//! with `Access::Delete`, numbered after every other annotation of the file; deleting it goes
//! through the ordinary machinery (undo, saved state, `/Annots` of the page). What is added here is
//! the second half of the removal: the field has to go out of the form (`/AcroForm /Fields`, the
//! `/Kids` of its parent), or readers would find a field without a page.
//!
//! Fail closed: a field is offered only when nothing about it is unusual, and **nothing** is
//! offered in a document that has a signature or a certification (a field taken out after
//! signing is a change no signature allows), an XFA form, or a field tree that is too deep, too
//! large or not made of objects. Signed fields are never touched.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::sign::{catalog, empty_fields_in, field_type};
use super::{EditError, EditSession, Page};
use crate::pdf::annot::Annot;
use crate::pdf::signature::{Content, scan_document};
use crate::pdf::text::TextRect;

/// How far the field tree (and a nested value) is followed.
const MAX_DEPTH: usize = 32;
/// How many references of the field tree are counted.
const MAX_REFERENCES: usize = 200_000;
/// How many nested values are looked at for a signature in the whole document.
const MAX_NODES: usize = 50_000_000;
/// How far a nested value goes.
const MAX_NESTING: usize = 64;

/// An empty signature field that may be taken out.
pub(super) struct Found {
    pub slot: usize,
    /// Place in the `/Annots` of the page.
    pub index: usize,
    pub id: ObjectId,
    pub name: String,
    pub dict: Dictionary,
    pub rect: TextRect,
}

/// Whether a value (or anything nested in it directly) is a signature: a `/ByteRange`, or a
/// `/Type` that is `/Sig` or `/DocTimeStamp` (the type may be an indirect name). A bound that is
/// hit counts as a signature.
fn mentions_signature(doc: &Document, object: &Object, depth: usize, budget: &mut usize) -> bool {
    if *budget == 0 || depth > MAX_NESTING {
        return true;
    }
    *budget -= 1;
    let dict = match object {
        Object::Dictionary(d) => d,
        Object::Stream(s) => &s.dict,
        Object::Array(items) => {
            return items
                .iter()
                .any(|o| mentions_signature(doc, o, depth + 1, budget));
        }
        _ => return false,
    };
    if dict.has(b"ByteRange") {
        return true;
    }
    if let Ok(kind) = dict.get(b"Type")
        && let Ok((_, Object::Name(name))) = doc.dereference(kind)
        && matches!(name.as_slice(), b"Sig" | b"DocTimeStamp")
    {
        return true;
    }
    dict.iter()
        .any(|(_, value)| mentions_signature(doc, value, depth + 1, budget))
}

/// Whether the document has a signature, a time stamp or a certification, or might have. The
/// objects are searched, and so is what the signature reader of `signature.rs` sees in the same
/// file, so the two cannot disagree. When in doubt: `true`.
pub(super) fn signed(doc: &Document, bytes: &[u8]) -> bool {
    if catalog(doc).is_none_or(|c| c.has(b"Perms")) {
        return true;
    }
    let mut budget = MAX_NODES;
    let in_trailer = doc
        .trailer
        .iter()
        .any(|(_, v)| mentions_signature(doc, v, 0, &mut budget));
    if in_trailer {
        return true;
    }
    let found = doc.objects.values().any(|object| {
        if mentions_signature(doc, object, 0, &mut budget) {
            return true;
        }
        let dict = match object {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => return false,
        };
        // A value of a signature field, own or inherited.
        let is_widget = dict.get(b"Subtype").ok().and_then(|s| s.as_name().ok()) == Some(b"Widget");
        (is_widget || dict.has(b"FT"))
            && field_type(doc, dict).as_deref() == Some(b"Sig")
            && has_value(doc, dict)
    });
    if found {
        return true;
    }
    let scan = scan_document(doc, bytes, false);
    scan.doc_mdp.is_some() || scan.entries.iter().any(|e| e.content != Content::Unsigned)
}

/// A non-null `/V` on the field or on a parent of it.
fn has_value(doc: &Document, dict: &Dictionary) -> bool {
    let mut at = Some(dict);
    for _ in 0..16 {
        let Some(d) = at else { return false };
        if d.get(b"V").is_ok_and(|v| !v.is_null()) {
            return true;
        }
        at = d
            .get(b"Parent")
            .ok()
            .and_then(|p| p.as_reference().ok())
            .and_then(|p| doc.get_dictionary(p).ok());
    }
    // A chain this long is not understood.
    true
}

/// What holds a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Holder {
    /// `/AcroForm /Fields`.
    Form,
    /// `/Kids` of this field node.
    Kids(ObjectId),
}

/// The items of an array value, direct or indirect.
fn items(doc: &Document, value: Option<&Object>) -> Vec<Object> {
    match value.and_then(|v| doc.dereference(v).ok()) {
        Some((_, Object::Array(a))) => a.clone(),
        _ => Vec::new(),
    }
}

/// The dictionary of `/AcroForm`.
pub(super) fn acro_form(doc: &Document) -> Option<&Dictionary> {
    let value = catalog(doc)?.get(b"AcroForm").ok()?;
    match doc.dereference(value).ok()? {
        (_, Object::Dictionary(d)) => Some(d),
        _ => None,
    }
}

/// For every object that the field tree lists: how many times and by whom. A node that two parents
/// list is counted twice. `None` when the tree is not understood: too deep or large, or a node
/// that is no reference.
pub(super) fn holders(doc: &Document) -> Option<HashMap<ObjectId, (usize, Holder)>> {
    let mut found: HashMap<ObjectId, (usize, Holder)> = HashMap::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<(Object, Holder, usize)> = acro_form(doc)
        .map(|a| items(doc, a.get(b"Fields").ok()))
        .into_iter()
        .flatten()
        .map(|o| (o, Holder::Form, 0))
        .collect();
    let mut total = 0;
    while let Some((object, holder, depth)) = stack.pop() {
        total += 1;
        if total > MAX_REFERENCES || depth >= MAX_DEPTH {
            return None;
        }
        let id = object.as_reference().ok()?;
        let entry = found.entry(id).or_insert((0, holder));
        entry.0 += 1;
        entry.1 = holder;
        if !seen.insert(id) {
            continue;
        }
        let Ok(node) = doc.get_dictionary(id) else {
            continue;
        };
        let kids = items(doc, node.get(b"Kids").ok());
        if total + stack.len() + kids.len() > MAX_REFERENCES {
            return None;
        }
        for kid in kids {
            stack.push((kid, Holder::Kids(id), depth + 1));
        }
    }
    Some(found)
}

/// The empty signature fields of the document that may be taken out. Each one is a widget that
/// `check_field` of signing accepts (an indirect object, `/FT /Sig`, no value, no `/Kids`, no
/// `/SV` or `/Lock`, not read-only), that is listed once by exactly one page (an array that two
/// pages share lists it twice) and once by the field tree, in the place its `/Parent` says.
/// Anything else is left alone.
pub(super) fn find(doc: &Document, pages: &[Page], bytes: &[u8]) -> Vec<Found> {
    let candidates = empty_fields_in(doc);
    if candidates.is_empty() || acro_form(doc).is_some_and(|a| a.has(b"XFA")) {
        return Vec::new();
    }
    let Some(held) = holders(doc) else {
        return Vec::new();
    };
    if signed(doc, bytes) {
        return Vec::new();
    }
    // Where every object is listed by a page.
    let mut listed: HashMap<ObjectId, Vec<(usize, usize)>> = HashMap::new();
    for (slot, page) in pages.iter().enumerate() {
        for (index, object) in page.annots.iter().enumerate() {
            if let Ok(id) = object.as_reference() {
                listed.entry(id).or_default().push((slot, index));
            }
        }
    }
    candidates
        .into_iter()
        .filter_map(|field| {
            let id = field.id;
            let [(slot, index)] = listed.get(&id)?[..] else {
                return None;
            };
            let dict = doc.get_dictionary(id).ok()?;
            let expected = match dict.get(b"Parent").ok() {
                Some(p) => Holder::Kids(p.as_reference().ok()?),
                None => Holder::Form,
            };
            if held.get(&id) != Some(&(1, expected)) {
                return None;
            }
            let rect = super::parse::rectangle(doc, dict.get(b"Rect").ok()?)?;
            Some(Found {
                slot,
                index,
                id,
                name: field.name,
                dict: dict.clone(),
                rect: pages[slot].geometry.rect_to_view(rect),
            })
        })
        .collect()
}

/// Where the objects of the update are read from while it is built: what is written already (so
/// that what others wrote is merged, never overwritten), else the base.
pub(super) struct Work<'a> {
    pub prev: &'a Document,
    pub update: &'a mut Document,
}

/// A dictionary that holds an array.
#[derive(Clone, Copy)]
pub(super) enum Owner {
    /// An object.
    Object(ObjectId),
    /// The `/AcroForm` written directly into the catalog.
    InCatalog(ObjectId),
}

pub(super) fn failed(what: &str) -> EditError {
    EditError::Write(format!("the form cannot be changed: {what}"))
}

impl Work<'_> {
    pub(super) fn peek(&self, id: ObjectId) -> Option<&Object> {
        self.update
            .objects
            .get(&id)
            .or_else(|| self.prev.objects.get(&id))
    }

    /// The object a reference leads to at the end of a chain of objects that are only references
    /// (as the readers follow it); `None` for a cycle or a chain that is too long.
    pub(super) fn target(&self, id: ObjectId) -> Option<ObjectId> {
        let mut at = id;
        for _ in 0..16 {
            match self.peek(at)? {
                Object::Reference(next) => at = *next,
                _ => return Some(at),
            }
        }
        None
    }

    /// The object to be changed: it is part of the update from now on.
    pub(super) fn load(&mut self, id: ObjectId) -> Option<&mut Object> {
        let id = self.target(id)?;
        if !self.update.objects.contains_key(&id) {
            let object = self.prev.objects.get(&id)?.clone();
            self.update.objects.insert(id, object);
        }
        self.update.objects.get_mut(&id)
    }

    pub(super) fn dict(&self, owner: Owner) -> Option<&Dictionary> {
        match owner {
            Owner::Object(id) => self.peek(self.target(id)?)?.as_dict().ok(),
            Owner::InCatalog(root) => self
                .peek(root)?
                .as_dict()
                .ok()?
                .get(b"AcroForm")
                .ok()?
                .as_dict()
                .ok(),
        }
    }

    pub(super) fn dict_mut(&mut self, owner: Owner) -> Option<&mut Dictionary> {
        match owner {
            Owner::Object(id) => self.load(id)?.as_dict_mut().ok(),
            Owner::InCatalog(root) => self
                .load(root)?
                .as_dict_mut()
                .ok()?
                .get_mut(b"AcroForm")
                .ok()?
                .as_dict_mut()
                .ok(),
        }
    }

    /// Takes `gone` out of the array that `key` of `owner` holds (direct or an object, also
    /// behind a chain of references). Returns what was taken out and how many items are left;
    /// `None` when there is no such array.
    fn drop_from(
        &mut self,
        owner: Owner,
        key: &[u8],
        gone: &HashSet<ObjectId>,
    ) -> Option<(Vec<ObjectId>, usize)> {
        let split = |list: &[Object]| -> (Vec<Object>, Vec<ObjectId>) {
            let mut taken = Vec::new();
            let left = list
                .iter()
                .filter(|o| match o.as_reference() {
                    Ok(id) if gone.contains(&id) => {
                        taken.push(id);
                        false
                    }
                    _ => true,
                })
                .cloned()
                .collect();
            (left, taken)
        };
        match self.dict(owner)?.get(key).ok()?.clone() {
            Object::Array(list) => {
                let (left, taken) = split(&list);
                let count = left.len();
                if !taken.is_empty() {
                    self.dict_mut(owner)?.set(key.to_vec(), Object::Array(left));
                }
                Some((taken, count))
            }
            Object::Reference(array) => {
                let array = self.target(array)?;
                let list = self.peek(array)?.as_array().ok()?.clone();
                let (left, taken) = split(&list);
                let count = left.len();
                if !taken.is_empty() {
                    *self.load(array)? = Object::Array(left);
                }
                Some((taken, count))
            }
            _ => None,
        }
    }
}

/// A node that holds fields and is no widget itself.
fn is_container(doc: &Document, id: ObjectId) -> bool {
    doc.get_dictionary(id).is_ok_and(|d| {
        d.get(b"Subtype").ok().and_then(|s| s.as_name().ok()) != Some(b"Widget")
            && !d.has(b"Rect")
            && !d.has(b"AP")
    })
}

/// Whether the object is a signature field (or a node of one).
fn is_signature_node(doc: &Document, id: ObjectId) -> bool {
    let Ok(dict) = doc.get_dictionary(id) else {
        return false;
    };
    let is_widget = dict.get(b"Subtype").ok().and_then(|s| s.as_name().ok()) == Some(b"Widget");
    (is_widget || dict.has(b"FT")) && field_type(doc, dict).as_deref() == Some(b"Sig")
}

impl EditSession {
    /// The widgets of the empty signature fields (#187) and of the form fields (#122) that were
    /// taken out (the entry is deleted).
    pub(super) fn removed_fields(&self) -> Vec<ObjectId> {
        self.entries
            .values()
            .filter(|e| e.current.is_none())
            .filter_map(|e| match e.original {
                Some(Annot::EmptySignature(ref field)) => Some(field.id),
                Some(Annot::Field(_)) => e.slot.as_ref()?.id,
                _ => None,
            })
            .collect()
    }

    /// Writes what taking out the fields `removed` changes in the form: the references go out of
    /// `/AcroForm /Fields`, `/CO` and the `/Kids` of the parent; a parent that is left with
    /// nothing (and is no widget) goes out as well, upwards. `/SigFlags` is 0 when no signature
    /// field is left in the form. Everything is read from what `update` has written already, else
    /// from the base, so the catalog, a parent that a filled sibling changed and the arrays others
    /// wrote stay as they are. The field object itself is not written: it stays unreferenced.
    ///
    /// A field that cannot be taken out of the form is an error: the edit is not done half.
    pub(super) fn cut_fields(
        &self,
        update: &mut Document,
        removed: &[ObjectId],
    ) -> Result<(), EditError> {
        let prev = self.inc.get_prev_documents();
        let mut work = Work { prev, update };
        let mut all: HashSet<ObjectId> = removed.iter().copied().collect();
        let mut taken: HashSet<ObjectId> = HashSet::new();
        // Level by level: the fields that go, grouped by their parent; a parent that is left
        // empty goes in the next round.
        let mut level: Vec<ObjectId> = removed.to_vec();
        for _ in 0..=MAX_DEPTH {
            if level.is_empty() {
                break;
            }
            let mut by_parent: HashMap<ObjectId, HashSet<ObjectId>> = HashMap::new();
            for id in level.drain(..) {
                let parent = prev
                    .get_dictionary(id)
                    .ok()
                    .and_then(|d| d.get(b"Parent").ok())
                    .and_then(|p| p.as_reference().ok());
                if let Some(parent) = parent {
                    by_parent.entry(parent).or_default().insert(id);
                }
            }
            for (parent, group) in by_parent {
                let (done, left) = work
                    .drop_from(Owner::Object(parent), b"Kids", &group)
                    .ok_or_else(|| failed("/Kids"))?;
                taken.extend(done);
                if left == 0 && is_container(prev, parent) && all.insert(parent) {
                    level.push(parent);
                }
            }
        }
        if !level.is_empty() {
            return Err(failed("the field tree is too deep"));
        }
        let root = prev
            .trailer
            .get(b"Root")
            .ok()
            .and_then(|r| r.as_reference().ok())
            .ok_or_else(|| failed("no catalog"))?;
        let owner = match catalog(prev).and_then(|c| c.get(b"AcroForm").ok()) {
            Some(Object::Reference(id)) => Owner::Object(*id),
            Some(Object::Dictionary(_)) => Owner::InCatalog(root),
            _ => return Err(failed("no /AcroForm")),
        };
        if let Some((done, _)) = work.drop_from(owner, b"Fields", &all) {
            taken.extend(done);
        }
        work.drop_from(owner, b"CO", &all);
        if let Some(missing) = all.iter().find(|id| !taken.contains(id)) {
            return Err(failed(&format!("{missing:?} is not in the form")));
        }
        // No signature field left in the form: the flags say there are signatures (or that the
        // file may only be appended to) no more.
        let left = holders(prev).is_none_or(|held| {
            held.keys()
                .any(|id| !all.contains(id) && is_signature_node(prev, *id))
        });
        if !left
            && work
                .dict(owner)
                .and_then(|a| a.get(b"SigFlags").ok())
                .is_some_and(|f| f.as_i64().unwrap_or(1) != 0)
            && let Some(form) = work.dict_mut(owner)
        {
            form.set("SigFlags", 0);
        }
        Ok(())
    }
}
