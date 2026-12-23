//! What changed in a file after a signature was made (#109): the signed revision (the file up to the
//! end of the signed range) is compared with the whole file, object by object, and every change
//! is put into one kind. A change that is not understood is `Other`, which is never allowed.
//!
//! The rules follow the DocMDP levels of ISO 32000: level 1 allows no change except the document
//! security store and time stamps, level 2 also form filling and signing, level 3 also comments.
//! A signature without DocMDP restricts nothing by itself; it gets the rules of level 3 (the
//! changes are still listed, and `Other` is still not allowed).

mod encryption;
mod rules;

pub use encryption::{other_encryption, same_encryption};

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::field_lock::{Restriction, covered_nodes};
use super::signature::{FieldNode, annotation_pages, dict, field_tree};

/// The kinds of change one revision brings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangeKind {
    /// A further signature (or the signing of an empty signature field).
    Signature,
    /// A document time stamp (a signature of type `ETSI.RFC3161`).
    TimeStamp,
    /// The document security store (validation data of PAdES).
    Dss,
    /// Values and appearances of form fields.
    FormFill,
    /// Annotations (comments) added, changed or removed.
    Comment,
    /// The modification date or the producer of the document information.
    Metadata,
    /// A field the signature locks (`/Lock`, FieldMDP; #188) was filled in or signed, a signature
    /// field with a locked name or a visible time stamp was added, or the form was given something
    /// that changes how locked fields are drawn.
    LockedField,
    /// Anything else, or anything not understood: page content, resources, the page tree, the
    /// catalog, a new form field ...
    Other,
}

/// The changes between a signed revision and the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// How many objects (roots of a change) of each kind.
    pub counts: BTreeMap<ChangeKind, usize>,
    /// What the `Other` changes were and which locked fields changed, for the report (the first few).
    pub others: Vec<String>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }

    pub fn kinds(&self) -> impl Iterator<Item = ChangeKind> + '_ {
        self.counts.keys().copied()
    }

    /// Every change is one the signature (with its DocMDP level) allows.
    pub fn all_allowed(&self, docmdp: Option<u8>) -> bool {
        self.kinds().all(|k| allowed(k, docmdp))
    }

    fn bump(&mut self, kind: ChangeKind, detail: impl FnOnce() -> String) {
        *self.counts.entry(kind).or_insert(0) += 1;
        if matches!(kind, ChangeKind::Other | ChangeKind::LockedField)
            && self.others.len() < MAX_DETAILS
        {
            self.others.push(detail());
        }
    }
}

const MAX_DETAILS: usize = 12;

/// Whether a later change of `kind` leaves a signature of DocMDP level `docmdp` (`None`: no
/// DocMDP) intact.
pub fn allowed(kind: ChangeKind, docmdp: Option<u8>) -> bool {
    match kind {
        ChangeKind::Other | ChangeKind::LockedField => false,
        ChangeKind::Dss | ChangeKind::TimeStamp => true,
        ChangeKind::Signature | ChangeKind::FormFill | ChangeKind::Metadata => {
            !matches!(docmdp, Some(1))
        }
        ChangeKind::Comment => matches!(docmdp, None | Some(3)),
    }
}

/// Annotation subtypes of comments; the others (links, widgets, media, ...) are not.
const COMMENT_SUBTYPES: [&str; 16] = [
    "Text",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "Polygon",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Caret",
    "Ink",
    "Popup",
    "FileAttachment",
];

const FIELD_KEYS: [&str; 6] = ["V", "AP", "AS", "I", "M", "RV"];
const MAX_REACH: usize = 200_000;

struct Compare<'a> {
    p: &'a Document,
    f: &'a Document,
    out: Changes,
    /// New objects reached from a classified change. That says only that they are not lost: a field
    /// or an annotation among them is still looked at itself.
    claimed: HashSet<ObjectId>,
    /// Fields and annotations that were put into a kind themselves.
    classified: HashSet<ObjectId>,
    p_nodes: HashMap<ObjectId, FieldNode>,
    f_nodes: HashMap<ObjectId, FieldNode>,
    lock: &'a Restriction,
    /// The nodes of the field tree (of either revision) that `lock` covers.
    locked: HashSet<ObjectId>,
    p_annots: HashSet<ObjectId>,
    f_annots: HashSet<ObjectId>,
    pages: HashSet<ObjectId>,
    /// `/Annots` arrays that are objects of their own, and the arrays of `/Fields`.
    annot_arrays: HashSet<ObjectId>,
    fields_arrays: HashSet<ObjectId>,
}

/// Compares the signed revision `prefix` with the whole file `full`. `lock`: what the signature locks,
/// read from the signed revision (a later one may say something looser).
pub fn compare(prefix: &Document, full: &Document, lock: &Restriction) -> Changes {
    let (p_tree, f_tree) = (field_tree(prefix), field_tree(full));
    let mut locked = covered_nodes(prefix, &p_tree, lock);
    locked.extend(covered_nodes(full, &f_tree, lock));
    let p_nodes = p_tree
        .nodes
        .into_iter()
        .map(|n| (n.id, n))
        .collect::<HashMap<_, _>>();
    let f_nodes = f_tree
        .nodes
        .into_iter()
        .map(|n| (n.id, n))
        .collect::<HashMap<_, _>>();
    let mut c = Compare {
        p: prefix,
        f: full,
        out: Changes::default(),
        lock,
        locked,
        claimed: HashSet::new(),
        classified: HashSet::new(),
        p_annots: annotation_ids(prefix),
        f_annots: annotation_ids(full),
        pages: full.get_pages().values().copied().collect(),
        annot_arrays: HashSet::new(),
        fields_arrays: HashSet::new(),
        p_nodes,
        f_nodes,
    };
    c.annot_arrays = c.indirect_annot_arrays();
    c.fields_arrays = c.indirect_fields_arrays();
    c.encryption();
    c.run();
    c.out
}

/// The objects of the `/Annots` arrays of all pages, and the pop-ups they point to.
fn annotation_ids(doc: &Document) -> HashSet<ObjectId> {
    let mut ids: HashSet<ObjectId> = annotation_pages(doc).into_keys().collect();
    let popups: Vec<ObjectId> = ids
        .iter()
        .filter_map(|id| doc.get_dictionary(*id).ok())
        .filter_map(|d| d.get(b"Popup").ok()?.as_reference().ok())
        .collect();
    ids.extend(popups);
    ids
}

fn is_ignorable(object: &Object) -> bool {
    match object {
        Object::Stream(s) => {
            matches!(s.dict.get(b"Type"), Ok(Object::Name(n)) if n == b"XRef" || n == b"ObjStm")
        }
        _ => false,
    }
}

fn subtype(d: &Dictionary) -> Option<String> {
    match d.get(b"Subtype") {
        Ok(Object::Name(n)) => Some(String::from_utf8_lossy(n).into_owned()),
        _ => None,
    }
}

fn comment_annotation(d: &Dictionary) -> bool {
    subtype(d).is_some_and(|s| COMMENT_SUBTYPES.contains(&s.as_str()))
}

/// The keys whose values differ between two dictionaries.
fn differing_keys(a: &Dictionary, b: &Dictionary) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for (key, va) in a.iter() {
        if b.get(key).ok() != Some(va) {
            keys.push(String::from_utf8_lossy(key).into_owned());
        }
    }
    for (key, _) in b.iter() {
        if !a.has(key) {
            keys.push(String::from_utf8_lossy(key).into_owned());
        }
    }
    keys.sort();
    keys.dedup();
    keys
}

/// The references an object holds, one level.
fn references(object: &Object, out: &mut Vec<ObjectId>) {
    match object {
        Object::Reference(id) => out.push(*id),
        Object::Array(items) => items.iter().for_each(|o| references(o, out)),
        Object::Dictionary(d) => d.iter().for_each(|(_, o)| references(o, out)),
        Object::Stream(s) => s.dict.iter().for_each(|(_, o)| references(o, out)),
        _ => {}
    }
}

impl Compare<'_> {
    fn indirect_annot_arrays(&self) -> HashSet<ObjectId> {
        let mut ids = HashSet::new();
        for doc in [self.p, self.f] {
            for page in doc.get_pages().values() {
                if let Some(Ok(id)) = doc
                    .get_dictionary(*page)
                    .ok()
                    .and_then(|d| d.get(b"Annots").ok())
                    .map(|o| o.as_reference())
                {
                    ids.insert(id);
                }
            }
        }
        ids
    }

    fn indirect_fields_arrays(&self) -> HashSet<ObjectId> {
        [self.p, self.f]
            .iter()
            .filter_map(|doc| {
                let form = doc.catalog().ok()?.get(b"AcroForm").ok()?;
                let form = dict(doc, form)?;
                form.get(b"Fields").ok()?.as_reference().ok()
            })
            .collect()
    }

    fn run(&mut self) {
        let (mut changed, mut added, mut removed) = (Vec::new(), Vec::new(), Vec::new());
        for (id, object) in &self.f.objects {
            match self.p.objects.get(id) {
                // The cross-reference and object streams of a new revision are structure; an
                // object that existed is never excused as one.
                None if is_ignorable(object) => {}
                None => added.push(*id),
                Some(old) if old != object => changed.push(*id),
                Some(_) => {}
            }
        }
        for (id, object) in &self.p.objects {
            // An old cross-reference or object stream that is gone hides nothing: the objects it
            // held are compared one by one.
            if !self.f.objects.contains_key(id) && !is_ignorable(object) {
                removed.push(*id);
            }
        }
        let root_p = self
            .p
            .trailer
            .get(b"Root")
            .ok()
            .and_then(|o| o.as_reference().ok());
        let root_f = self
            .f
            .trailer
            .get(b"Root")
            .ok()
            .and_then(|o| o.as_reference().ok());
        if root_p != root_f || root_f.is_none() {
            self.out
                .bump(ChangeKind::Other, || "the catalog was replaced".into());
        }
        let info_f = self
            .f
            .trailer
            .get(b"Info")
            .ok()
            .and_then(|o| o.as_reference().ok());
        let info_p = self
            .p
            .trailer
            .get(b"Info")
            .ok()
            .and_then(|o| o.as_reference().ok());
        if info_p != info_f {
            self.out.bump(ChangeKind::Other, || {
                "the document information was replaced".into()
            });
        }
        let dss = self.dss_reach();
        for id in changed {
            let (Some(old), Some(new)) = (self.p.objects.get(&id), self.f.objects.get(&id)) else {
                continue;
            };
            let (old, new) = (old.clone(), new.clone());
            if Some(id) == root_f {
                self.catalog_changed(&old, &new);
            } else if Some(id) == info_f {
                self.info_changed(&old, &new);
            } else if self.is_acroform(id) {
                self.acroform_changed(&old, &new);
            } else if self.fields_arrays.contains(&id) {
                self.fields_changed(&old, &new);
            } else if self.f_nodes.contains_key(&id) {
                self.field_changed(id, &old, &new);
            } else if self.pages.contains(&id) {
                self.page_changed(id, &old, &new);
            } else if self.annot_arrays.contains(&id) {
                self.annots_changed(&old, &new);
            } else if self.p_annots.contains(&id) || self.f_annots.contains(&id) {
                self.annotation_changed(id, &old, &new);
            } else if dss.contains(&id) {
                self.out.bump(ChangeKind::Dss, String::new);
            } else {
                self.out.bump(ChangeKind::Other, || {
                    format!("object {} {} changed", id.0, id.1)
                });
            }
        }
        self.rest_of_the_tree();
        self.awaited_objects();
        for id in added {
            if !self.claimed.contains(&id) {
                self.out.bump(ChangeKind::Other, || {
                    format!(
                        "object {} {} is new and not part of a known change",
                        id.0, id.1
                    )
                });
            }
        }
        self.removed_objects(removed);
    }

    /// Objects the catalog's `/DSS` reaches in both revisions.
    fn dss_reach(&self) -> HashSet<ObjectId> {
        let reach = |doc: &Document| -> HashSet<ObjectId> {
            let mut seen = HashSet::new();
            let Some(start) = doc.catalog().ok().and_then(|c| c.get(b"DSS").ok()) else {
                return seen;
            };
            let mut queue = Vec::new();
            references(start, &mut queue);
            while let Some(id) = queue.pop() {
                if seen.len() >= MAX_REACH || !seen.insert(id) {
                    continue;
                }
                if let Some(object) = doc.objects.get(&id) {
                    references(object, &mut queue);
                }
            }
            seen
        };
        let p = reach(self.p);
        reach(self.f).intersection(&p).copied().collect()
    }

    /// Puts the new objects `start` reaches (and `start` itself when new) into `kind`: they belong
    /// to the change that refers to them.
    fn claim(&mut self, object: &Object) {
        let mut queue = Vec::new();
        references(object, &mut queue);
        while let Some(id) = queue.pop() {
            if self.claimed.len() >= MAX_REACH
                || self.p.objects.contains_key(&id)
                || !self.claimed.insert(id)
            {
                continue;
            }
            if let Some(next) = self.f.objects.get(&id) {
                references(next, &mut queue);
            }
        }
    }

    fn claim_id(&mut self, id: ObjectId) {
        if !self.p.objects.contains_key(&id) && self.claimed.insert(id) {
            let object = self.f.objects.get(&id).cloned();
            if let Some(object) = object {
                self.claim(&object);
            }
        }
    }

    fn is_acroform(&self, id: ObjectId) -> bool {
        self.f
            .catalog()
            .ok()
            .and_then(|c| c.get(b"AcroForm").ok())
            .and_then(|o| o.as_reference().ok())
            == Some(id)
    }

    fn catalog_changed(&mut self, old: &Object, new: &Object) {
        let (Object::Dictionary(old), Object::Dictionary(new)) = (old, new) else {
            self.out.bump(ChangeKind::Other, || {
                "the catalog is not a dictionary".into()
            });
            return;
        };
        for key in differing_keys(old, new) {
            match key.as_str() {
                "AcroForm" => {
                    let (a, b) = (old.get(b"AcroForm").ok(), new.get(b"AcroForm").ok());
                    // The same object: its own change is handled as an object.
                    if a.zip(b)
                        .is_some_and(|(a, b)| a.as_reference().is_ok() && a == b)
                    {
                        continue;
                    }
                    let empty = Object::Dictionary(Dictionary::new());
                    let before = a
                        .and_then(|o| self.p.dereference(o).ok().map(|r| r.1))
                        .unwrap_or(&empty)
                        .clone();
                    let after = b
                        .and_then(|o| self.f.dereference(o).ok().map(|r| r.1))
                        .cloned()
                        .unwrap_or(empty);
                    if let Some(id) = b.and_then(|o| o.as_reference().ok()) {
                        self.claim_id(id);
                    }
                    self.acroform_changed(&before, &after);
                }
                "DSS" => {
                    if let Ok(new_dss) = new.get(b"DSS") {
                        self.claim(new_dss);
                    }
                    self.out.bump(ChangeKind::Dss, String::new);
                }
                "Version" | "Extensions" => self.out.bump(ChangeKind::Dss, String::new),
                other => self.out.bump(ChangeKind::Other, || {
                    format!("the catalog entry /{other} changed")
                }),
            }
        }
    }

    fn info_changed(&mut self, old: &Object, new: &Object) {
        let (Object::Dictionary(old), Object::Dictionary(new)) = (old, new) else {
            self.out.bump(ChangeKind::Other, || {
                "the document information changed".into()
            });
            return;
        };
        let keys = differing_keys(old, new);
        if keys
            .iter()
            .all(|k| matches!(k.as_str(), "ModDate" | "Producer" | "Creator"))
        {
            self.out.bump(ChangeKind::Metadata, String::new);
        } else {
            self.out.bump(ChangeKind::Other, || {
                format!("the document information changed ({})", keys.join(", "))
            });
        }
    }

    fn acroform_changed(&mut self, old: &Object, new: &Object) {
        let (Object::Dictionary(old), Object::Dictionary(new)) = (old, new) else {
            self.out
                .bump(ChangeKind::Other, || "the form is not a dictionary".into());
            return;
        };
        for key in differing_keys(old, new) {
            match key.as_str() {
                "Fields" => {
                    let before = old.get(b"Fields").ok().cloned();
                    let after = new.get(b"Fields").ok().cloned();
                    if after.as_ref().is_some_and(|a| a.as_reference().is_ok()) && before == after {
                        continue;
                    }
                    let resolve = |doc: &Document, o: Option<Object>| match o {
                        Some(Object::Reference(id)) => doc.objects.get(&id).cloned(),
                        other => other,
                    };
                    let (before, after) = (resolve(self.p, before), resolve(self.f, after));
                    self.fields_changed(
                        &before.unwrap_or(Object::Array(vec![])),
                        &after.unwrap_or(Object::Array(vec![])),
                    );
                }
                "SigFlags" => self.out.bump(ChangeKind::Signature, String::new),
                "NeedAppearances" if self.draws_again(new) => {
                    self.out.bump(ChangeKind::LockedField, || {
                        "the form asks for its fields to be drawn again (/NeedAppearances)".into()
                    });
                }
                "NeedAppearances" => self.out.bump(ChangeKind::FormFill, String::new),
                "DA" | "DR" if !old.has(key.as_bytes()) && !self.lock.locks.is_empty() => {
                    self.out.bump(ChangeKind::LockedField, || {
                        format!(
                            "the form entry /{key}, which locked fields are drawn with, was added"
                        )
                    });
                    if let Ok(v) = new.get(key.as_bytes()) {
                        self.claim(v);
                    }
                }
                "DA" | "DR" if !old.has(key.as_bytes()) => {
                    self.out.bump(ChangeKind::Signature, String::new);
                    if let Ok(v) = new.get(key.as_bytes()) {
                        self.claim(v);
                    }
                }
                other => self.out.bump(ChangeKind::Other, || {
                    format!("the form entry /{other} changed")
                }),
            }
        }
    }

    /// The `/Fields` array grew (or did not): new fields are classified one by one.
    fn fields_changed(&mut self, old: &Object, new: &Object) {
        let (Object::Array(old), Object::Array(new)) = (old, new) else {
            self.out.bump(ChangeKind::Other, || {
                "the field list is not an array".into()
            });
            return;
        };
        if old.iter().any(|o| !new.contains(o)) {
            self.out
                .bump(ChangeKind::Other, || "form fields were removed".into());
        }
        for item in new.iter().filter(|o| !old.contains(o)) {
            match item.as_reference() {
                Ok(id) if !self.p.objects.contains_key(&id) => self.new_object(id),
                _ => self.out.bump(ChangeKind::Other, || {
                    "an existing object became a field".into()
                }),
            }
        }
    }

    /// A new object that is a field or an annotation; its kind says what the change is.
    fn new_object(&mut self, id: ObjectId) {
        if !self.classified.insert(id) {
            return;
        }
        self.claimed.insert(id);
        let Some(object) = self.f.objects.get(&id).cloned() else {
            self.out.bump(ChangeKind::Other, || {
                format!("object {} {} is missing", id.0, id.1)
            });
            return;
        };
        let kind = if let Some(node) = self.f_nodes.get(&id) {
            if node.signature_field {
                let locked = self.locked.contains(&id);
                let stamp = !self.lock.locks.is_empty() && self.is_time_stamp(node);
                if (locked || stamp) && !self.is_free_time_stamp(id, node) {
                    let name = node.name.clone();
                    self.out.bump(ChangeKind::LockedField, || {
                        if locked {
                            format!("a signature field with the locked name {name} was added")
                        } else {
                            format!("a visible or incomplete time stamp ({name}) was added")
                        }
                    });
                    self.claim(&object);
                    return;
                }
                if self.is_time_stamp(node) {
                    ChangeKind::TimeStamp
                } else {
                    ChangeKind::Signature
                }
            } else {
                self.out.bump(ChangeKind::Other, || {
                    format!("a new form field ({})", node.name)
                });
                self.claim(&object);
                return;
            }
        } else if let Object::Dictionary(d) = &object {
            if comment_annotation(d) && !d.has(b"A") && !d.has(b"AA") {
                ChangeKind::Comment
            } else {
                self.out.bump(ChangeKind::Other, || {
                    format!(
                        "a new {} object ({} {})",
                        subtype(d).unwrap_or_else(|| "unknown".into()),
                        id.0,
                        id.1
                    )
                });
                self.claim(&object);
                return;
            }
        } else {
            self.out.bump(ChangeKind::Other, || {
                format!("a new object {} {}", id.0, id.1)
            });
            return;
        };
        self.out.bump(kind, String::new);
        self.claim(&object);
    }

    fn field_changed(&mut self, id: ObjectId, old: &Object, new: &Object) {
        let (Object::Dictionary(old), Object::Dictionary(new_dict)) = (old, new) else {
            self.out
                .bump(ChangeKind::Other, || "a field is not a dictionary".into());
            return;
        };
        self.classified.insert(id);
        let keys = differing_keys(old, new_dict);
        let Some(node) = self.f_nodes.get(&id).cloned() else {
            return;
        };
        let signed_before = self
            .p_nodes
            .get(&id)
            .is_some_and(|n| n.signature_field && n.value.is_some());
        let only_field_keys = keys.iter().all(|k| FIELD_KEYS.contains(&k.as_str()));
        let name = node.name.clone();
        if signed_before {
            self.out.bump(ChangeKind::Other, || {
                format!("the signed field {name} was changed")
            });
        } else if !only_field_keys {
            self.out.bump(ChangeKind::Other, || {
                format!("the field {name} changed ({})", keys.join(", "))
            });
        } else if self.locked.contains(&id) {
            self.out.bump(ChangeKind::LockedField, || {
                format!("the locked field {name} was changed ({})", keys.join(", "))
            });
        } else if node.signature_field {
            let kind = if self.is_time_stamp(&node) {
                ChangeKind::TimeStamp
            } else {
                ChangeKind::Signature
            };
            self.out.bump(kind, String::new);
        } else {
            self.out.bump(ChangeKind::FormFill, String::new);
        }
        self.claim(new);
    }

    fn page_changed(&mut self, id: ObjectId, old: &Object, new: &Object) {
        let (Object::Dictionary(old), Object::Dictionary(new_dict)) = (old, new) else {
            self.out
                .bump(ChangeKind::Other, || "a page is not a dictionary".into());
            return;
        };
        for key in differing_keys(old, new_dict) {
            if key == "Annots" {
                let (a, b) = (old.get(b"Annots").ok(), new_dict.get(b"Annots").ok());
                // The same array object: it is handled as an object of its own.
                if a.zip(b)
                    .is_some_and(|(a, b)| a.as_reference().is_ok() && a == b)
                {
                    continue;
                }
                let resolve = |doc: &Document, o: Option<&Object>| -> Object {
                    o.and_then(|o| doc.dereference(o).ok())
                        .map(|r| r.1.clone())
                        .unwrap_or(Object::Array(vec![]))
                };
                let (before, after) = (resolve(self.p, a), resolve(self.f, b));
                if let Some(array) = b.and_then(|o| o.as_reference().ok()) {
                    self.claim_id(array);
                }
                self.annots_changed(&before, &after);
            } else {
                self.out.bump(ChangeKind::Other, || {
                    format!("the page {} {} changed (/{key})", id.0, id.1)
                });
            }
        }
    }

    fn annots_changed(&mut self, old: &Object, new: &Object) {
        let (Object::Array(old), Object::Array(new)) = (old, new) else {
            self.out.bump(ChangeKind::Other, || {
                "an annotation list is not an array".into()
            });
            return;
        };
        if rules::rearranged(old, new) {
            self.out.bump(ChangeKind::Other, || {
                "the order of the annotations of a page changed, or one is listed twice".into()
            });
        }
        for item in new.iter().filter(|o| !old.contains(o)) {
            match item.as_reference() {
                Ok(id) if !self.p.objects.contains_key(&id) => self.new_object(id),
                _ => self.out.bump(ChangeKind::Other, || {
                    "an existing object was added to a page as annotation".into()
                }),
            }
        }
        for item in old.iter().filter(|o| !new.contains(o)) {
            let removed_comment = item
                .as_reference()
                .ok()
                .and_then(|id| self.p.get_dictionary(id).ok())
                .is_some_and(comment_annotation);
            if removed_comment {
                self.out.bump(ChangeKind::Comment, String::new);
            } else {
                self.out.bump(ChangeKind::Other, || {
                    "an annotation that is not a comment was removed from a page".into()
                });
            }
        }
    }

    fn annotation_changed(&mut self, id: ObjectId, old: &Object, new: &Object) {
        let (Object::Dictionary(old), Object::Dictionary(new_dict)) = (old, new) else {
            self.out.bump(ChangeKind::Other, || {
                format!("object {} {} changed", id.0, id.1)
            });
            return;
        };
        let same_type = subtype(old) == subtype(new_dict);
        let actions_unchanged = [b"A".as_slice(), b"AA".as_slice()]
            .iter()
            .all(|k| old.get(k).ok() == new_dict.get(k).ok());
        if same_type && comment_annotation(old) && comment_annotation(new_dict) && actions_unchanged
        {
            self.out.bump(ChangeKind::Comment, String::new);
            self.claim(&Object::Dictionary(new_dict.clone()));
        } else {
            self.out.bump(ChangeKind::Other, || {
                format!("the annotation {} {} changed", id.0, id.1)
            });
        }
    }

    /// Objects the new file no longer has: removed comments and what only they used are fine.
    fn removed_objects(&mut self, removed: Vec<ObjectId>) {
        let gone: HashSet<ObjectId> = removed.iter().copied().collect();
        let mut fine: HashSet<ObjectId> = HashSet::new();
        for id in &removed {
            if self
                .p
                .get_dictionary(*id)
                .is_ok_and(|d| comment_annotation(d) && self.p_annots.contains(id))
            {
                fine.insert(*id);
                self.out.bump(ChangeKind::Comment, String::new);
            }
        }
        // What the removed comments referred to (appearances, pop-ups) goes with them.
        let mut queue: Vec<ObjectId> = fine.iter().copied().collect();
        while let Some(id) = queue.pop() {
            let mut next = Vec::new();
            if let Some(object) = self.p.objects.get(&id) {
                references(object, &mut next);
            }
            for n in next {
                if gone.contains(&n) && fine.insert(n) {
                    queue.push(n);
                }
            }
        }
        for id in removed {
            if !fine.contains(&id) {
                self.out.bump(ChangeKind::Other, || {
                    format!("object {} {} was removed", id.0, id.1)
                });
            }
        }
    }
}
