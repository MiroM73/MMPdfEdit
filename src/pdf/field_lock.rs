//! Which form fields a signature locks (#188): the `/Lock` dictionary of its field and the FieldMDP
//! references of its signature dictionary (ISO 32000-2, 12.7.5.5 and 12.8.2.4). Pure; the signer,
//! the verifier and the edit session all ask here, so they cannot disagree.
//!
//! Fail closed, a wrong "allowed" is the worst answer. What is not read for certain (a missing
//! `/Action`, a name that has no clear text, a field tree that was not read to its end, a
//! FieldMDP reference no signature of the form leads to) locks **every** field. Names are
//! compared only when both sides decode without a doubt.

use std::collections::{BTreeSet, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::edit::label_text;
use super::signature::{FieldNode, FieldTree, dict, field_tree};

/// How far a chain of `/Parent` is followed.
const MAX_DEPTH: usize = 33;
/// How many nested values are looked at in the whole document, and how deep. A bound that is hit
/// counts as found.
const MAX_VALUES: usize = 50_000_000;
const MAX_NESTING: usize = 64;

/// The fields one `/Lock` or one FieldMDP reference locks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldLock {
    All,
    /// These fields and everything below them.
    Include(BTreeSet<String>),
    /// All but exactly these. What lies below a named field is not free: the standard does not
    /// say that it is.
    Exclude(BTreeSet<String>),
    /// Not understood: every field counts as locked.
    Unclear,
}

/// What `key` of `d` holds: `None` when it is missing or null, `Some(Err)` when it cannot be read.
fn entry<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<Result<&'a Object, ()>> {
    match doc.dereference(d.get(key).ok()?) {
        Ok((_, Object::Null)) => None,
        Ok((_, object)) => Some(Ok(object)),
        Err(_) => Some(Err(())),
    }
}

/// A partial or full field name as text, only when there is no doubt about it: not empty, no
/// character that a reader might drop, replace or treat as a control code.
fn certain_text(object: &Object) -> Option<String> {
    let Object::String(bytes, _) = object else {
        return None;
    };
    let text = label_text(bytes);
    let whole = if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        rest.len() % 2 == 0
    } else {
        // PDFDocEncoding: one character for every byte (undefined ones are dropped).
        bytes.starts_with(&[0xEF, 0xBB, 0xBF]) || text.chars().count() == bytes.len()
    };
    let clear = |c: char| !c.is_control() && !matches!(c, '\u{FFFD}' | '\u{FEFF}');
    (whole && !text.is_empty() && text.chars().all(clear)).then_some(text)
}

impl FieldLock {
    /// Reads `/Action` and `/Fields` of a `/Lock` (`kind` = `SigFieldLock`) or of the
    /// `/TransformParams` of a FieldMDP reference (`TransformParams`).
    fn read(doc: &Document, d: &Dictionary, kind: &[u8]) -> Self {
        let name = |key: &[u8]| match entry(doc, d, key) {
            None => Ok(None),
            Some(Ok(Object::Name(n))) => Ok(Some(n.as_slice())),
            Some(_) => Err(()),
        };
        if !matches!(name(b"Type"), Ok(None)) && name(b"Type") != Ok(Some(kind)) {
            return Self::Unclear;
        }
        if kind == b"TransformParams" && !matches!(name(b"V"), Ok(None | Some(b"1.2"))) {
            return Self::Unclear;
        }
        let names = || -> Option<BTreeSet<String>> {
            let Some(Ok(Object::Array(items))) = entry(doc, d, b"Fields") else {
                return None;
            };
            items
                .iter()
                .map(|item| certain_text(doc.dereference(item).ok()?.1))
                .collect()
        };
        match name(b"Action") {
            Ok(Some(b"All")) => Self::All,
            Ok(Some(b"Include")) => names().map_or(Self::Unclear, Self::Include),
            Ok(Some(b"Exclude")) => names().map_or(Self::Unclear, Self::Exclude),
            _ => Self::Unclear,
        }
    }

    /// Whether the field with this full name is locked.
    pub fn covers(&self, name: &str) -> bool {
        match self {
            Self::All | Self::Unclear => true,
            Self::Exclude(free) => !free.contains(name),
            Self::Include(locked) => {
                locked.contains(name)
                    || name
                        .match_indices('.')
                        .any(|(at, _)| locked.contains(&name[..at]))
            }
        }
    }
}

/// Everything one signature restricts apart from DocMDP: its locks add up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restriction {
    pub locks: Vec<FieldLock>,
    /// `/P` of `/Lock` (PDF 2.0): the DocMDP level that holds after this signature.
    pub p: Option<u8>,
}

impl Restriction {
    pub fn unclear() -> Self {
        Self {
            locks: vec![FieldLock::Unclear],
            p: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.locks.is_empty() && self.p.is_none()
    }

    pub fn covers(&self, name: &str) -> bool {
        self.locks.iter().any(|l| l.covers(name))
    }

    /// Whether one of the names an Include lists (or a name above it) is `name`.
    pub fn names(&self, name: &str) -> bool {
        self.locks
            .iter()
            .any(|l| matches!(l, FieldLock::Include(_)) && l.covers(name))
    }

    fn add(&mut self, lock: FieldLock) {
        if !self.locks.contains(&lock) {
            self.locks.push(lock);
        }
    }

    /// Adds the `/Lock` of a field.
    fn add_lock(&mut self, doc: &Document, field: &Dictionary) {
        match entry(doc, field, b"Lock") {
            None => {}
            Some(Ok(Object::Dictionary(lock))) => {
                self.add(FieldLock::read(doc, lock, b"SigFieldLock"));
                let p = match entry(doc, lock, b"P") {
                    None => None,
                    Some(Ok(Object::Integer(2))) => Some(2),
                    Some(Ok(Object::Integer(3))) => Some(3),
                    // 1, and everything that is no level at all.
                    Some(_) => Some(1),
                };
                self.p = match (self.p, p) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
            }
            Some(_) => self.add(FieldLock::Unclear),
        }
    }

    /// Adds the references of a signature dictionary; `reached` notes which ones were read.
    fn add_references(
        &mut self,
        doc: &Document,
        signature: &Dictionary,
        reached: &mut HashSet<*const Dictionary>,
    ) {
        let references = match entry(doc, signature, b"Reference") {
            None => return,
            Some(Ok(Object::Array(items))) => items,
            Some(_) => return self.add(FieldLock::Unclear),
        };
        for item in references {
            let Some(reference) = dict(doc, item) else {
                self.add(FieldLock::Unclear);
                continue;
            };
            reached.insert(std::ptr::from_ref(reference));
            match transform(doc, reference) {
                Transform::Other => {}
                Transform::FieldMdp => {
                    self.add(match entry(doc, reference, b"TransformParams") {
                        Some(Ok(Object::Dictionary(params))) => {
                            FieldLock::read(doc, params, b"TransformParams")
                        }
                        _ => FieldLock::Unclear,
                    });
                }
                Transform::Unknown => self.add(FieldLock::Unclear),
            }
        }
    }
}

enum Transform {
    FieldMdp,
    /// Known, and nothing about fields.
    Other,
    Unknown,
}

fn transform(doc: &Document, reference: &Dictionary) -> Transform {
    match entry(doc, reference, b"TransformMethod") {
        Some(Ok(Object::Name(n))) => match n.as_slice() {
            b"FieldMDP" => Transform::FieldMdp,
            b"DocMDP" | b"UR" | b"UR3" | b"Identity" => Transform::Other,
            _ => Transform::Unknown,
        },
        _ => Transform::Unknown,
    }
}

/// Whether `test` holds for a dictionary in `object`, itself or nested in it directly (references
/// are not followed). A bound that is hit is a yes.
pub(super) fn any_dictionary(
    object: &Object,
    depth: usize,
    budget: &mut usize,
    test: &mut dyn FnMut(&Dictionary) -> bool,
) -> bool {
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
                .any(|o| any_dictionary(o, depth + 1, budget, test));
        }
        _ => return false,
    };
    test(dict)
        || dict
            .iter()
            .any(|(_, value)| any_dictionary(value, depth + 1, budget, test))
}

/// [`any_dictionary`] over the trailer and all objects of the document.
pub(super) fn any_in_document(doc: &Document, test: &mut dyn FnMut(&Dictionary) -> bool) -> bool {
    let mut budget = MAX_VALUES;
    let mut look = |o: &Object| any_dictionary(o, 0, &mut budget, test);
    doc.trailer.iter().any(|(_, v)| look(v)) || doc.objects.values().any(look)
}

/// Where a signature value is: an object, or written directly into this field (`None`: into the
/// `/Perms` of the catalog).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Place {
    Object(ObjectId),
    Inside(Option<ObjectId>),
}

fn place(node: &FieldNode) -> Option<Place> {
    let (value, holder) = (node.value.as_ref()?, node.value_holder);
    Some(match value.as_reference() {
        Ok(id) => Place::Object(id),
        Err(_) => Place::Inside(holder),
    })
}

/// One signature and what it restricts.
#[derive(Clone, Debug)]
struct Signature {
    /// Full name of its field; empty for a certification only the catalog names.
    field: String,
    restriction: Restriction,
}

/// Why something may not be done; `by` is the field of the signature that forbids it (empty: a
/// certification without a field).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// The signature `by` locks the field.
    Field { field: String, by: String },
    /// The signature `by` locks all fields but some, so also a new one.
    NewField { by: String },
    /// The signature `by` allows no change of the document any more (`/P 1`).
    NoChanges { by: String },
    /// What the signatures lock cannot be worked out.
    Unclear,
}

/// The locks of a whole document.
pub struct DocumentLocks {
    tree: FieldTree,
    /// Where each node is in the tree.
    index: HashMap<ObjectId, usize>,
    signatures: Vec<Signature>,
    places: HashMap<Place, usize>,
    /// Something is there that was not understood: every field is locked.
    unclear: bool,
    /// The nodes of the field tree that are locked, and by which signature.
    covered: HashMap<ObjectId, usize>,
}

/// The dictionaries above `d` by `/Parent` with their objects; `None` for a chain that does not
/// end or does not lead to dictionaries.
fn above<'a>(doc: &'a Document, d: &'a Dictionary) -> Option<Vec<(ObjectId, &'a Dictionary)>> {
    let mut found = Vec::new();
    let mut at = d;
    for _ in 0..=MAX_DEPTH {
        let Ok(parent) = at.get(b"Parent") else {
            return Some(found);
        };
        if parent.is_null() {
            return Some(found);
        }
        let id = parent.as_reference().ok()?;
        at = doc.get_dictionary(id).ok()?;
        found.push((id, at));
    }
    None
}

/// The full name of a field node, only when there is no doubt about it: every part decodes, has no
/// dot of its own, and the way up by `/Parent` says the same as the way down by `/Kids`.
fn certain_name(doc: &Document, node: &FieldNode) -> Option<String> {
    let own = doc.get_dictionary(node.id).ok()?;
    let mut parts = Vec::new();
    for d in std::iter::once(own).chain(above(doc, own)?.into_iter().map(|(_, d)| d)) {
        match entry(doc, d, b"T") {
            None => {}
            Some(Ok(t)) => parts.push(certain_text(t).filter(|t| !t.contains('.'))?),
            Some(Err(())) => return None,
        }
    }
    parts.reverse();
    let name = parts.join(".");
    (!name.is_empty() && name == node.name).then_some(name)
}

/// The nodes of `tree` that `restriction` locks: by their name, because the name is not certain, or
/// because a field below them is locked (`/V` is inherited, so a change here changes it).
pub(super) fn covered_nodes(
    doc: &Document,
    tree: &FieldTree,
    restriction: &Restriction,
) -> HashSet<ObjectId> {
    let mut covered = HashSet::new();
    if restriction.locks.is_empty() {
        return covered;
    }
    let parents: HashMap<ObjectId, Option<ObjectId>> =
        tree.nodes.iter().map(|n| (n.id, n.parent)).collect();
    for node in &tree.nodes {
        let locked = !tree.complete
            || tree.doubled
            || certain_name(doc, node).is_none_or(|name| restriction.covers(&name));
        if !locked {
            continue;
        }
        covered.insert(node.id);
        // Upwards both ways: the readers inherit by `/Parent`.
        let mut at = node.parent;
        while let Some(id) = at {
            covered.insert(id);
            at = parents.get(&id).copied().flatten();
        }
        if let Some(chain) = doc.get_dictionary(node.id).ok().and_then(|d| above(doc, d)) {
            covered.extend(chain.into_iter().map(|(id, _)| id));
        }
    }
    covered
}

impl DocumentLocks {
    /// Reads what every signature of the document locks: signed fields (with a value of their own
    /// or an inherited one, good or bad, time stamps too) and the certification of the catalog.
    pub fn read(doc: &Document) -> Self {
        let tree = field_tree(doc);
        let mut signatures: Vec<Signature> = Vec::new();
        let mut places: HashMap<Place, usize> = HashMap::new();
        let mut reached = HashSet::new();
        let is_signed = |node: &FieldNode| {
            node.value
                .as_ref()
                .is_some_and(|v| node.signature_field || dict(doc, v).is_some())
        };
        let signed: HashSet<ObjectId> = tree
            .nodes
            .iter()
            .filter(|n| is_signed(n))
            .map(|n| n.id)
            .collect();
        let parents: HashMap<ObjectId, Option<ObjectId>> =
            tree.nodes.iter().map(|n| (n.id, n.parent)).collect();
        let has_lock = |id: ObjectId| {
            doc.get_dictionary(id)
                .is_ok_and(|d| entry(doc, d, b"Lock").is_some())
        };
        for node in tree.nodes.iter().filter(|n| signed.contains(&n.id)) {
            let (Some(place), Ok(field)) = (place(node), doc.get_dictionary(node.id)) else {
                continue;
            };
            let index = *places.entry(place).or_insert_with(|| {
                let mut restriction = Restriction::default();
                // Read where the document holds it, so that its references are known as reached.
                let value = node
                    .value_holder
                    .and_then(|id| doc.get_dictionary(id).ok())
                    .and_then(|d| dict(doc, d.get(b"V").ok()?));
                match value {
                    Some(value) => restriction.add_references(doc, value, &mut reached),
                    None => restriction.add(FieldLock::Unclear),
                }
                signatures.push(Signature {
                    field: node.name.clone(),
                    restriction,
                });
                signatures.len() - 1
            });
            let restriction = &mut signatures[index].restriction;
            restriction.add_lock(doc, field);
            // A `/Lock` above the signed field is not its own: what it means is not known.
            let mut ids: Vec<ObjectId> = Vec::new();
            match above(doc, field) {
                Some(chain) => ids.extend(chain.into_iter().map(|(id, _)| id)),
                None => restriction.add(FieldLock::Unclear),
            }
            let mut at = node.parent;
            while let Some(id) = at {
                ids.push(id);
                at = parents.get(&id).copied().flatten();
            }
            if ids.iter().any(|id| !signed.contains(id) && has_lock(*id)) {
                restriction.add(FieldLock::Unclear);
            }
        }
        // The certification.
        let mut unclear = false;
        let perms = doc.catalog().ok().and_then(|c| entry(doc, c, b"Perms"));
        match perms {
            None => {}
            Some(Ok(Object::Dictionary(perms))) => {
                if let Ok(object) = perms.get(b"DocMDP")
                    && !object.is_null()
                {
                    let place = object
                        .as_reference()
                        .map_or(Place::Inside(None), Place::Object);
                    places.entry(place).or_insert_with(|| {
                        let mut restriction = Restriction::default();
                        match dict(doc, object) {
                            Some(value) => restriction.add_references(doc, value, &mut reached),
                            None => restriction.add(FieldLock::Unclear),
                        }
                        signatures.push(Signature {
                            field: String::new(),
                            restriction,
                        });
                        signatures.len() - 1
                    });
                }
            }
            Some(_) => unclear = true,
        }
        // A part of the tree that was not read may hold another signature or another name.
        if !tree.complete && (!signatures.is_empty() || super::edit::has_signature(doc)) {
            unclear = true;
        }
        // A node with two places may belong to a signature it was not read with. That matters only
        // when there is a lock at all.
        if tree.doubled
            && !signatures.is_empty()
            && (signatures.iter().any(|s| !s.restriction.is_empty())
                || tree.nodes.iter().any(|n| has_lock(n.id)))
        {
            unclear = true;
        }
        // A FieldMDP reference (or one of an unknown kind) that no signature above led to.
        unclear = unclear
            || any_in_document(doc, &mut |d| {
                d.has(b"TransformMethod")
                    && !matches!(transform(doc, d), Transform::Other)
                    && !reached.contains(&std::ptr::from_ref(d))
            });
        let mut covered = HashMap::new();
        for (index, signature) in signatures.iter().enumerate() {
            for id in covered_nodes(doc, &tree, &signature.restriction) {
                covered.entry(id).or_insert(index);
            }
        }
        let index = tree.nodes.iter().enumerate();
        Self {
            index: index.map(|(i, n)| (n.id, i)).collect(),
            tree,
            signatures,
            places,
            unclear,
            covered,
        }
    }

    /// The field tree the locks were read with.
    pub(super) fn nodes(&self) -> &[FieldNode] {
        &self.tree.nodes
    }

    /// What the signature in the object `id` restricts. When something of the document is not
    /// understood that something may belong to this signature. `None`: there is no such
    /// signature.
    pub fn of_signature(&self, id: ObjectId) -> Option<Restriction> {
        self.of_place(Place::Object(id))
    }

    fn of_place(&self, place: Place) -> Option<Restriction> {
        let mut restriction = self.signatures[*self.places.get(&place)?]
            .restriction
            .clone();
        if self.unclear {
            restriction.add(FieldLock::Unclear);
        }
        Some(restriction)
    }

    /// What the signature in the field `node` restricts.
    pub(super) fn of_node(&self, node: &FieldNode) -> Option<Restriction> {
        self.of_place(place(node)?)
    }

    /// What the certification written directly into the catalog restricts.
    pub(super) fn of_catalog(&self) -> Option<Restriction> {
        self.of_place(Place::Inside(None))
    }

    /// Nothing is restricted at all (the usual document).
    fn is_free(&self) -> bool {
        !self.unclear && self.signatures.iter().all(|s| s.restriction.is_empty())
    }

    /// What forbids every change of a field, whichever it is.
    fn everything(&self) -> Option<Blocked> {
        if self.unclear {
            return Some(Blocked::Unclear);
        }
        let closed = self
            .signatures
            .iter()
            .find(|s| s.restriction.p == Some(1))?;
        Some(Blocked::NoChanges {
            by: closed.field.clone(),
        })
    }

    /// Why the field with the widget `id` (its dictionary is `widget`) may not get a value;
    /// `None`: it may. A widget without a name writes the value into its parent, so that one must be
    /// free too. A field the form does not list is not known, so any lock holds for it.
    pub(super) fn field(&self, id: Option<ObjectId>, widget: &Dictionary) -> Option<Blocked> {
        if self.is_free() {
            return None;
        }
        if let Some(blocked) = self.everything() {
            return Some(blocked);
        }
        if self
            .signatures
            .iter()
            .all(|s| s.restriction.locks.is_empty())
        {
            return None;
        }
        let Some(node) = id.and_then(|id| self.nodes().get(*self.index.get(&id)?)) else {
            return Some(Blocked::Unclear);
        };
        let by = self.covered.get(&node.id).or_else(|| {
            let parent = super::form::parent_node(widget)?;
            self.covered.get(&parent)
        })?;
        Some(Blocked::Field {
            field: node.name.clone(),
            by: self.signatures[*by].field.clone(),
        })
    }

    /// Why no new field may be made; `None`: one may, with a name [`Self::allows_name`] accepts.
    pub(super) fn new_field(&self) -> Option<Blocked> {
        self.everything().or_else(|| {
            let closed = |l: &FieldLock| !matches!(l, FieldLock::Include(_));
            let by = self
                .signatures
                .iter()
                .find(|s| s.restriction.locks.iter().any(closed))?;
            Some(Blocked::NewField {
                by: by.field.clone(),
            })
        })
    }

    /// Whether no lock covers a new field of this name.
    pub(super) fn allows_name(&self, name: &str) -> bool {
        self.signatures.iter().all(|s| !s.restriction.covers(name))
    }
}

/// What the `/Lock` of an empty signature field will lock when it is signed.
pub(super) fn own_lock(doc: &Document, field: &Dictionary) -> Restriction {
    let mut restriction = Restriction::default();
    restriction.add_lock(doc, field);
    restriction
}

/// The FieldMDP reference a signature in `field` has to carry: the same rule as its `/Lock`, the
/// names byte for byte. `Ok(None)` without a `/Lock`, an error when it is not understood.
pub(super) fn reference(
    doc: &Document,
    field: &Dictionary,
    catalog: ObjectId,
) -> Result<Option<Dictionary>, ()> {
    let lock = match entry(doc, field, b"Lock") {
        None => return Ok(None),
        Some(Ok(Object::Dictionary(lock))) => lock,
        Some(_) => return Err(()),
    };
    let action = match FieldLock::read(doc, lock, b"SigFieldLock") {
        FieldLock::All => "All",
        FieldLock::Include(_) => "Include",
        FieldLock::Exclude(_) => "Exclude",
        FieldLock::Unclear => return Err(()),
    };
    let mut params = dictionary! { "Type" => "TransformParams", "Action" => action };
    if action != "All" {
        let Some(Ok(Object::Array(items))) = entry(doc, lock, b"Fields") else {
            return Err(());
        };
        let names: Result<Vec<Object>, ()> = items
            .iter()
            .map(|o| Ok(doc.dereference(o).map_err(|_| ())?.1.clone()))
            .collect();
        params.set("Fields", names?);
    }
    params.set("V", Object::Name(b"1.2".to_vec()));
    Ok(Some(dictionary! {
        "Type" => "SigRef",
        "TransformMethod" => "FieldMDP",
        "TransformParams" => params,
        // Required for FieldMDP: what the rule is about.
        "Data" => catalog,
        "DigestMethod" => "SHA256",
    }))
}

#[cfg(test)]
#[path = "field_lock_tests.rs"]
mod tests;
