//! What changed in a file after a signature was made (#109): the signed revision (the file up to the
//! end of the signed range) is compared with the whole file, object by object, and every change
//! is put into one kind. A change that is not understood is `Other`, which is never allowed.
//!
//! The rules follow the DocMDP levels of ISO 32000: level 1 allows no change except the document
//! security store and time stamps, level 2 also form filling and signing, level 3 also comments.
//! A signature without DocMDP restricts nothing by itself; it gets the rules of level 3 (the
//! changes are still listed, and `Other` is still not allowed).
//!
//! Two principles (#173): a new object is excused only by an allowed change that refers to it, and
//! one the trailer does not lead to changes nothing (`usage.rs`), but then a revision in between has
//! to explain it (`between.rs`). A changed object is excused only as
//! the one thing it is in both revisions: every reference to it comes from a place for that kind of
//! object (`roles.rs`). One that is a script or a part of the page at the same time never is.

mod annotations;
mod between;
mod decrypted;
mod document;
mod encryption;
mod form;
mod held;
mod lost;
mod misread;
mod readers;
mod roles;
mod rules;
mod source;
mod strict;
mod structure;
mod table;
mod taken;
mod usage;
mod value;
mod work;

pub use between::{Between, Rules};
pub use decrypted::is_container_encrypted;
pub use encryption::{other_encryption, same_encryption};
pub use misread::{is_decrypted_otherwise, is_left_encrypted};
pub use readers::{plain_file, read_alike};
pub use source::{Names, Source};
pub use strict::Plain;
pub use table::Table;
pub use usage::Usage;
pub use work::{TOO_MUCH, Work};

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::field_lock::{Restriction, covered_nodes, covering_work};
use super::signature::FieldNode;
use roles::{Role, Roles};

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
    /// The date or the producer of the document information, and the XMP metadata.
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

    /// New objects nothing leads to, and no revision explains.
    pub fn unexplained(&mut self, orphans: &[ObjectId]) {
        for id in orphans {
            self.bump(ChangeKind::Other, || {
                format!("object {} {} is new and nothing uses it", id.0, id.1)
            });
        }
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

/// How many entries of field and annotation lists are looked at. Many pages may share one list.
const MAX_LISTED: usize = 5_000_000;

/// One of the two revisions.
#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub doc: &'a Document,
    pub usage: &'a Usage,
}

struct Compare<'a> {
    p: &'a Document,
    f: &'a Document,
    pu: &'a Usage,
    fu: &'a Usage,
    out: Changes,
    /// New objects reached from a classified change. That says only that they are not lost: a field
    /// or an annotation among them is still looked at itself.
    claimed: HashSet<ObjectId>,
    /// Fields and annotations that were put into a kind themselves.
    classified: HashSet<ObjectId>,
    p_nodes: HashMap<ObjectId, &'a FieldNode>,
    f_nodes: HashMap<ObjectId, &'a FieldNode>,
    /// The names of the fields of the signed revision.
    p_names: HashSet<&'a str>,
    /// Whether all of them are certain, once it was asked.
    names_certain: OnceCell<bool>,
    lock: &'a Restriction,
    /// The nodes of the field tree (of either revision) that `lock` covers.
    locked: HashSet<ObjectId>,
    /// Whether two values (before and now, by where they are in memory) are different ones. Many fields may
    /// share a long one.
    filled: HashMap<(usize, usize), bool>,
    /// The pairs of lists of annotations that were judged, and whether comments came or went. Many pages may
    /// share a list with long entries.
    lists: HashSet<(usize, usize)>,
    comment_lists: HashMap<(usize, usize), bool>,
    /// Entries of lists looked at so far.
    listed: usize,
    /// Changed objects of the structure tree, judged together, and the new elements that are part of a
    /// new comment.
    structure: Vec<structure::Changed<'a>>,
    elements: HashSet<ObjectId>,
    /// New comments the lists of the pages name.
    comments: HashSet<ObjectId>,
}

/// Compares the signed revision with the whole file. `lock`: what the signature locks, read from the
/// signed revision (a later one may say something looser). An error when it is too much work.
pub fn compare_within(
    signed: Side,
    full: Side,
    lock: &Restriction,
    work: &mut Work,
) -> Plain<Changes> {
    let trees = [&signed.usage.tree, &full.usage.tree];
    let locks: usize = trees.iter().map(|tree| covering_work(tree, lock)).sum();
    // (Equal values are held against each other faster than they are read.)
    work.spend((signed.usage.size + full.usage.size) / 4 + locks)?;
    let (changes, listed) = compared(signed, full, lock);
    // Many pages may share a list, but one comparison ends at `MAX_LISTED`. What it found is certain, so
    // only the next one is refused.
    let _ = work.spend(listed.min(MAX_LISTED));
    Ok(changes)
}

#[cfg(test)]
pub fn compare(signed: Side, full: Side, lock: &Restriction) -> Changes {
    compared(signed, full, lock).0
}

/// The changes, and how many entries of lists were looked at.
fn compared<'a>(signed: Side<'a>, full: Side<'a>, lock: &'a Restriction) -> (Changes, usize) {
    let (p_tree, f_tree) = (&signed.usage.tree, &full.usage.tree);
    let mut locked = covered_nodes(signed.doc, p_tree, lock);
    locked.extend(covered_nodes(full.doc, f_tree, lock));
    let mut c = Compare {
        p: signed.doc,
        f: full.doc,
        pu: signed.usage,
        fu: full.usage,
        out: Changes::default(),
        lock,
        locked,
        claimed: HashSet::new(),
        classified: HashSet::new(),
        p_nodes: p_tree.nodes.iter().map(|n| (n.id, n)).collect(),
        f_nodes: f_tree.nodes.iter().map(|n| (n.id, n)).collect(),
        p_names: p_tree.nodes.iter().map(|n| &*n.name).collect(),
        names_certain: OnceCell::new(),
        filled: HashMap::new(),
        lists: HashSet::new(),
        comment_lists: HashMap::new(),
        listed: 0,
        structure: Vec::new(),
        elements: HashSet::new(),
        comments: HashSet::new(),
    };
    c.encryption();
    c.run();
    (c.out, c.listed)
}

fn is_structure(object: &Object) -> bool {
    match object {
        Object::Stream(s) => {
            matches!(s.dict.get(b"Type"), Ok(Object::Name(n)) if n == b"XRef" || n == b"ObjStm")
        }
        _ => false,
    }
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

fn root_of(doc: &Document) -> Option<ObjectId> {
    doc.trailer.get(b"Root").ok()?.as_reference().ok()
}

impl<'a> Compare<'a> {
    fn other(&mut self, detail: impl FnOnce() -> String) {
        self.out.bump(ChangeKind::Other, detail);
    }

    fn run(&mut self) {
        let (p, f) = (self.p, self.f);
        let (mut changed, mut added, mut removed) = (Vec::new(), Vec::new(), Vec::new());
        for (id, object) in &f.objects {
            match p.objects.get(id) {
                None => added.push(*id),
                Some(old) if old != object => changed.push((*id, old, object)),
                Some(_) => {}
            }
        }
        for (id, object) in &p.objects {
            // An old cross-reference or object stream that is gone hides nothing (the objects it
            // held are compared one by one), unless it was something else as well.
            let structure = is_structure(object) && !self.pu.reaches(*id);
            if !f.objects.contains_key(id) && !structure {
                removed.push(*id);
            }
        }
        let root = root_of(f);
        if root_of(p) != root || root.is_none() {
            self.other(|| "the catalog was replaced".into());
        }
        self.information();
        self.loose_references();
        for (id, old, new) in changed {
            self.changed(id, old, new);
        }
        self.structure_changed();
        self.rest_of_the_tree();
        self.awaited_objects();
        self.new_objects(added);
        self.removed_objects(removed);
    }

    /// The roles of an object in both revisions together.
    fn roles(&self, id: ObjectId) -> Roles {
        self.pu.roles(id).with(self.fu.roles(id))
    }

    /// A changed object is what its one role says, or it is `Other`.
    fn changed(&mut self, id: ObjectId, old: &'a Object, new: &'a Object) {
        const FIELD: Roles = Roles::of(&[Role::Field, Role::Annot]);
        let roles = self.roles(id);
        let length = matches!((old, new), (Object::Integer(_), Object::Integer(_)));
        if length && !self.pu.reaches(id) && !self.fu.reaches(id) {
            // The `/Length` of a stream (lopdf puts the number into the stream), which
            // `readers::read_alike` checks, or a number nobody uses.
        } else if roles.only(Role::Catalog) {
            self.catalog_changed(old, new);
        } else if roles.only(Role::Info) && self.information_object(id) {
            // Looked at in `information`.
        } else if roles.only(Role::Page) {
            self.page_changed(id, old, new);
        } else if roles.only(Role::AnnotList) {
            self.annots_changed(old, new);
        } else if roles.only(Role::Annot) {
            self.annotation_changed(id, old, new);
        } else if roles.only(Role::Form) {
            self.acroform_changed(old, new);
        } else if roles.only(Role::FieldList) {
            self.fields_changed(old, new);
        } else if roles.within(FIELD)
            && self.p_nodes.contains_key(&id)
            && let Some(node) = self.f_nodes.get(&id)
        {
            self.field_changed(node, old, new);
        } else if roles.only(Role::FormResources) || roles.only(Role::FormFonts) {
            self.font_list_changed(old, new);
        } else if roles.only(Role::Dss) {
            self.out.bump(ChangeKind::Dss, String::new);
        } else if roles.only(Role::Metadata) && self.is_metadata(id) {
            self.out.bump(ChangeKind::Metadata, String::new);
            self.claim(new);
        } else if roles.only(Role::Look)
            && let Some(kind) = self.look_rewritten(id, new)
        {
            self.out.bump(kind, String::new);
            self.claim(new);
        } else if roles.only(Role::Struct) {
            self.structure.push((id, old, new));
        } else {
            self.other(|| format!("object {} {} changed", id.0, id.1));
        }
    }

    /// Whether a new object is one thing only, and one an allowed change may bring. (A font of the
    /// form is often one of a look as well; both only draw what is new.)
    fn is_plain_new(&self, id: ObjectId) -> bool {
        const PARTS: Roles = Roles::of(&[
            Role::Look,
            Role::Value,
            Role::Part,
            Role::FormResources,
            Role::FormFonts,
        ]);
        const LISTS: [Role; 6] = [
            Role::Annot,
            Role::AnnotList,
            Role::Form,
            Role::FieldList,
            Role::Info,
            Role::Metadata,
        ];
        let roles = self.fu.roles(id);
        roles.within(PARTS)
            || roles.only(Role::Dss)
            || LISTS.into_iter().any(|role| roles.only(role))
            || (roles.within(Roles::of(&[Role::Field, Role::Annot]))
                && self.f_nodes.contains_key(&id))
    }

    /// The new objects no change named so far. One the trailer does not lead to changes nothing: a
    /// second save leaves what the first one wrote behind (#212). The cross-reference and object
    /// streams of a revision are among those, and are judged like any other object when they are
    /// used. An object the signed part refers to cannot get here unnoticed
    /// ([`Self::awaited_objects`]).
    fn new_objects(&mut self, added: Vec<ObjectId>) {
        for id in added {
            // Readers go by the number, so this replaces the signed object.
            if usage::numbered(self.p, id.0).next().is_some() {
                self.other(|| format!("the number of object {} was used again", id.0));
            } else if self.fu.reaches(id)
                && !self.elements.contains(&id)
                && !(self.claimed.contains(&id) && self.is_plain_new(id))
            {
                self.other(|| {
                    format!(
                        "object {} {} is new and not part of a known change",
                        id.0, id.1
                    )
                });
            } else if self.fu.roles(id).only(Role::Annot) && self.classified.insert(id) {
                // A pop-up or an answer that no page lists: a part of a comment, whatever names it.
                self.out.bump(ChangeKind::Comment, String::new);
            }
        }
    }

    /// New references that name a number with another generation: readers follow them, but nothing
    /// here would see where they lead.
    fn loose_references(&mut self) {
        let mut seen = HashSet::new();
        for id in &self.fu.loose {
            if seen.insert(*id) && self.p.objects.get(id) != self.f.objects.get(id) {
                self.other(|| {
                    format!(
                        "object {} {} refers to an object by another generation",
                        id.0, id.1
                    )
                });
            }
        }
    }

    /// Notes the new objects `object` leads to: they belong to the change that refers to them.
    fn claim(&mut self, object: &Object) {
        let mut queue = Vec::new();
        references(object, &mut queue);
        while let Some(id) = queue.pop() {
            if self.p.objects.contains_key(&id) || !self.claimed.insert(id) {
                continue;
            }
            if let Some(next) = self.f.objects.get(&id) {
                references(next, &mut queue);
            }
        }
    }

    fn claim_id(&mut self, id: ObjectId) {
        self.claim(&Object::Reference(id));
    }

    /// Counts the entries of two lists; `false` (and a change) when it is too much altogether.
    fn take(&mut self, old: &[Object], new: &[Object]) -> bool {
        self.listed = self.listed.saturating_add(old.len() + new.len());
        if self.listed > MAX_LISTED {
            self.other(|| "too many list entries to compare".into());
        }
        self.listed <= MAX_LISTED
    }

    /// A new object that is a field or an annotation; its kind says what the change is.
    fn new_object(&mut self, id: ObjectId) {
        if !self.classified.insert(id) {
            return;
        }
        self.claimed.insert(id);
        let Some(object) = self.f.objects.get(&id) else {
            self.other(|| format!("object {} {} is missing", id.0, id.1));
            return;
        };
        self.claim(object);
        if let Some(node) = self.f_nodes.get(&id) {
            self.new_field(node);
        } else {
            self.new_annotation(id, object);
        }
    }
}

/// Two lists as a key, by where they are in memory.
fn pair(old: &[Object], new: &[Object]) -> (usize, usize) {
    (old.as_ptr() as usize, new.as_ptr() as usize)
}

/// The entries of `new` that are not in `old`, and those of `old` that are gone. Entries that are no
/// references cannot be told apart: `None` when they differ.
type Differences = Option<(Vec<ObjectId>, Vec<ObjectId>)>;

#[cfg(test)]
thread_local! {
    static LIST_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn list_changes(old: &[Object], new: &[Object]) -> Differences {
    #[cfg(test)]
    LIST_COMPARISONS.set(LIST_COMPARISONS.get() + 1);
    let is_direct = |o: &&Object| o.as_reference().is_err();
    if !old
        .iter()
        .filter(is_direct)
        .eq(new.iter().filter(is_direct))
    {
        return None;
    }
    let ids = |list: &[Object]| -> Vec<ObjectId> {
        list.iter().filter_map(|o| o.as_reference().ok()).collect()
    };
    let (old, new) = (ids(old), ids(new));
    let was: HashSet<ObjectId> = old.iter().copied().collect();
    let is: HashSet<ObjectId> = new.iter().copied().collect();
    let fresh = new.into_iter().filter(|id| !was.contains(id)).collect();
    let gone = old.into_iter().filter(|id| !is.contains(id)).collect();
    Some((fresh, gone))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod role_tests;

#[cfg(test)]
mod strict_tests;

#[cfg(test)]
mod relaxed_tests;

#[cfg(test)]
mod entry_tests;

#[cfg(test)]
mod review_tests;

#[cfg(test)]
mod work_tests;

#[cfg(test)]
mod review2_tests;

#[cfg(test)]
mod review3_tests;

#[cfg(test)]
mod spelling_tests;

#[cfg(test)]
mod names_tests;

#[cfg(test)]
mod misread_tests;

#[cfg(test)]
mod misread_review_tests;

#[cfg(test)]
mod taken_tests;
