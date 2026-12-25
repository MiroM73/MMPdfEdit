//! Which form fields a signature locks (#188): the `/Lock` dictionary of its field and the FieldMDP
//! references of its signature dictionary (ISO 32000-2, 12.7.5.5 and 12.8.2.4). Pure; the signer,
//! the verifier and the edit session all ask here, so they cannot disagree.
//!
//! Fail closed, a wrong "allowed" is the worst answer. What is not read for certain (a missing
//! `/Action`, a name that has no clear text, a field tree that was not read to its end, a
//! FieldMDP reference no signature of the form leads to) locks **every** field. Names are
//! compared only when both sides decode without a doubt. A file made to be slow meets bounds
//! ([`Budget`], [`MAX_LOCKS`], the work of `document.rs`); a bound that is hit is not understood.

mod document;

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat, dictionary};

pub use document::{Blocked, DocumentLocks};
pub(super) use document::{
    covered_nodes, covering_work, lock_read_from, names_are_certain, names_read_from,
};

use super::edit::label_text;
use super::signature::{dict, docmdp_level};
use super::signature_diff::{Names, Source};

/// How many nested values are looked at in the whole document, and how deep. A bound that is hit
/// counts as found.
const MAX_VALUES: usize = 50_000_000;
const MAX_NESTING: usize = 64;
/// How many different rules one signature may have.
const MAX_LOCKS: usize = 100;

/// How much is read of the rules of one document: references and names (a long name counts more).
/// Many signatures may share one long list.
struct Budget(usize);

impl Budget {
    const DOCUMENT: usize = 2_000_000;

    fn take(&mut self, cost: usize) -> bool {
        let enough = self.0 >= cost;
        self.0 = self.0.saturating_sub(cost);
        enough
    }
}

/// The fields one `/Lock` or one FieldMDP reference locks.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FieldLock {
    All,
    /// These fields and everything below them.
    Include(Arc<BTreeSet<String>>),
    /// All but these fields and everything below them (other programs read the names of both
    /// actions alike).
    Exclude(Arc<BTreeSet<String>>),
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
/// character that a reader might drop, replace or treat as a control code. A CR written as it is in
/// `(...)` is there an LF for lopdf and a CR for others (#215), so a name with that byte is another one
/// for them (`\001\012` and `\001\015` are two letters in UTF-16).
pub(super) fn certain_text(object: &Object) -> Option<String> {
    let Object::String(bytes, format) = object else {
        return None;
    };
    if *format == StringFormat::Literal && bytes.contains(&b'\n') {
        return None;
    }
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

/// Whether `names` has the name or one above it.
fn within(names: &BTreeSet<String>, name: &str) -> bool {
    names.contains(name)
        || name
            .match_indices('.')
            .any(|(at, _)| names.contains(&name[..at]))
}

impl FieldLock {
    /// Reads `/Action` and `/Fields` of a `/Lock` (`kind` = `SigFieldLock`) or of the
    /// `/TransformParams` of a FieldMDP reference (`TransformParams`).
    fn read(doc: &Document, d: &Dictionary, kind: &[u8], budget: &mut Budget) -> Self {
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
        let mut names = || -> Option<Arc<BTreeSet<String>>> {
            let Some(Ok(Object::Array(items))) = entry(doc, d, b"Fields") else {
                return None;
            };
            items
                .iter()
                .map(|item| {
                    let item = doc.dereference(item).ok()?.1;
                    let length = item.as_str().map_or(0, <[u8]>::len);
                    budget.take(1 + length / 64).then(|| certain_text(item))?
                })
                .collect::<Option<_>>()
                .map(Arc::new)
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
            Self::Exclude(free) => !within(free, name),
            Self::Include(locked) => within(locked, name),
        }
    }
}

/// Everything one signature restricts apart from DocMDP: its locks add up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restriction {
    pub locks: Vec<FieldLock>,
    /// `/P` of `/Lock` (PDF 2.0) and of the parameters of a FieldMDP reference (Acrobat): the
    /// DocMDP level that holds after this signature, the tightest one. The level of a DocMDP
    /// reference is not in here.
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

    /// Whether a rule goes by the names of fields.
    fn has_names(&self) -> bool {
        let named = |l: &FieldLock| matches!(l, FieldLock::Include(_) | FieldLock::Exclude(_));
        self.locks.iter().any(named)
    }

    /// Whether one of the names an Include lists (or a name above it) is `name`.
    pub fn names(&self, name: &str) -> bool {
        self.locks
            .iter()
            .any(|l| matches!(l, FieldLock::Include(_)) && l.covers(name))
    }

    fn add(&mut self, lock: FieldLock) {
        if self.locks.contains(&lock) {
            return;
        }
        if self.locks.len() < MAX_LOCKS {
            self.locks.push(lock);
        } else if self.locks != [FieldLock::Unclear] {
            self.locks = vec![FieldLock::Unclear];
        }
    }

    /// Adds the `/P` of a rule: 2 and 3 are what they say, anything else is 1.
    fn add_level(&mut self, doc: &Document, rule: &Dictionary) {
        let p = match entry(doc, rule, b"P") {
            None => return,
            Some(Ok(Object::Integer(2))) => 2,
            Some(Ok(Object::Integer(3))) => 3,
            Some(_) => 1,
        };
        self.p = Some(self.p.map_or(p, |old| old.min(p)));
    }

    /// Adds the `/Lock` of a field.
    fn add_lock(&mut self, doc: &Document, field: &Dictionary, budget: &mut Budget) {
        match entry(doc, field, b"Lock") {
            None => {}
            Some(Ok(Object::Dictionary(lock))) => {
                self.add(FieldLock::read(doc, lock, b"SigFieldLock", budget));
                self.add_level(doc, lock);
            }
            Some(_) => self.add(FieldLock::Unclear),
        }
    }

    /// Adds the references of a signature dictionary; `reached` notes which ones were read. Returns
    /// the level of its DocMDP reference.
    fn add_references(
        &mut self,
        doc: &Document,
        signature: &Dictionary,
        reached: &mut HashSet<*const Dictionary>,
        budget: &mut Budget,
    ) -> Option<u8> {
        let references = match entry(doc, signature, b"Reference") {
            None => return None,
            Some(Ok(Object::Array(items))) => items.as_slice(),
            Some(_) => {
                self.add(FieldLock::Unclear);
                return None;
            }
        };
        let mut level = None;
        for item in references {
            if !budget.take(1) {
                self.add(FieldLock::Unclear);
                break;
            }
            let Some(reference) = dict(doc, item) else {
                self.add(FieldLock::Unclear);
                continue;
            };
            reached.insert(std::ptr::from_ref(reference));
            level = level.into_iter().chain(docmdp_level(doc, reference)).min();
            match transform(doc, reference) {
                Transform::Other => {}
                Transform::FieldMdp => match entry(doc, reference, b"TransformParams") {
                    Some(Ok(Object::Dictionary(params))) => {
                        self.add(FieldLock::read(doc, params, b"TransformParams", budget));
                        self.add_level(doc, params);
                    }
                    _ => self.add(FieldLock::Unclear),
                },
                Transform::Unknown => self.add(FieldLock::Unclear),
            }
        }
        level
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

/// Whether a dictionary anywhere in the file speaks of a lock: a `/Lock`, or a reference of a
/// signature that is about fields, of an unknown kind, or allows no changes at all.
fn sign_of_lock(doc: &Document, d: &Dictionary) -> bool {
    entry(doc, d, b"Lock").is_some()
        || (d.has(b"TransformMethod")
            && (!matches!(transform(doc, d), Transform::Other) || docmdp_level(doc, d) == Some(1)))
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

/// The objects the trailer leads to.
fn reachable(doc: &Document) -> HashSet<ObjectId> {
    let mut found = HashSet::new();
    let mut open: Vec<&Object> = doc.trailer.iter().map(|(_, value)| value).collect();
    while let Some(object) = open.pop() {
        match object {
            Object::Reference(id) => {
                if let Some(object) = doc.objects.get(id)
                    && found.insert(*id)
                {
                    open.push(object);
                }
            }
            Object::Array(items) => open.extend(items),
            Object::Dictionary(d) => open.extend(d.iter().map(|(_, value)| value)),
            Object::Stream(s) => open.extend(s.dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    found
}

/// What the `/Lock` of an empty signature field will lock when it is signed.
pub(super) fn own_lock(doc: &Document, field: &Dictionary) -> Restriction {
    let mut restriction = Restriction::default();
    restriction.add_lock(doc, field, &mut Budget(Budget::DOCUMENT));
    restriction
}

/// Whether the `/Lock` of the empty signature field `id` is understood, names and all: they are copied into
/// the signature.
pub(super) fn own_lock_is_clear(source: &Source, id: ObjectId, field: &Dictionary) -> bool {
    let lock = own_lock(source.doc, field);
    !lock.locks.contains(&FieldLock::Unclear)
        && (!lock.has_names()
            || source.is_certain(|| lock_read_from(source.doc, id), Names::OfLocks))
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
    let mut budget = Budget(Budget::DOCUMENT);
    let action = match FieldLock::read(doc, lock, b"SigFieldLock", &mut budget) {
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
