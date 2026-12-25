//! The locks of a whole document: which signature locks which node of the field tree. Every name and
//! every way up is worked out once, equal rules are applied once, and the number of rules times
//! fields is bounded: a file with thousands of signatures must not stop the program.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::super::signature::{FieldNode, FieldTree, dict, field_tree};
use super::super::signature_diff::{Names, Source};
use super::super::{edit, form};
use super::{
    Budget, FieldLock, Restriction, Transform, any_dictionary, any_in_document, certain_text,
    entry, reachable, sign_of_lock, transform,
};

/// How far a chain of `/Parent` is followed.
const MAX_DEPTH: usize = 33;
/// How often a rule is held against a field.
const MAX_WORK: usize = 5_000_000;

/// Where a signature value is: an object, or written directly into this field (`None`: into the
/// `/Perms` of the catalog).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Place {
    Object(ObjectId),
    Inside(Option<ObjectId>),
}

fn place(node: &FieldNode) -> Option<Place> {
    let (value, holder) = (node.value.as_deref()?, node.value_holder);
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
    /// The level of its DocMDP reference, also when the catalog does not name it as certification.
    docmdp: Option<u8>,
}

impl Signature {
    fn closes(&self) -> bool {
        self.restriction.p == Some(1) || self.docmdp == Some(1)
    }
}

/// Why something may not be done; `by` is the field of the signature that forbids it (empty: a
/// certification without a field).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// The signature `by` locks the field.
    Field { field: String, by: String },
    /// The signature `by` locks all fields but some, so also a new one.
    NewField { by: String },
    /// The signature `by` allows no change of the document any more (`/P 1` of its lock, or DocMDP
    /// level 1).
    NoChanges { by: String },
    /// What the signatures lock cannot be worked out.
    Unclear,
}

/// The locks of a whole document.
pub struct DocumentLocks {
    tree: Arc<FieldTree>,
    /// Where each node is in the tree.
    index: HashMap<ObjectId, usize>,
    signatures: Vec<Signature>,
    places: HashMap<Place, usize>,
    /// Something is there that was not understood: every field is locked.
    unclear: bool,
    /// The nodes of the field tree that are locked, and by which signature.
    covered: HashMap<ObjectId, usize>,
    /// How often a rule was held against a field.
    pub work: usize,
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

/// The full name of every field node, only when there is no doubt about it: every part decodes, has
/// no dot of its own, and the way up by `/Parent` says the same as the way down by `/Kids`. Each is
/// made from the name of the node above, which comes first in the tree.
fn certain_names(doc: &Document, tree: &FieldTree) -> Vec<Option<Arc<str>>> {
    // Also the empty ones, of nodes without `/T` at the top.
    let mut known: HashMap<ObjectId, Arc<str>> = HashMap::new();
    let mut names = Vec::with_capacity(tree.nodes.len());
    for node in &tree.nodes {
        let sure = is_certain(doc, node, &known);
        if sure {
            known.insert(node.id, node.name.clone());
        }
        names.push((sure && !node.name.is_empty()).then(|| node.name.clone()));
    }
    names
}

/// Whether there is no doubt about the name of any field.
pub(in crate::pdf) fn names_are_certain(doc: &Document, tree: &FieldTree) -> bool {
    tree.complete && !tree.doubled && certain_names(doc, tree).iter().all(Option::is_some)
}

/// The step of [`certain_names`]; `known`: the certain names above.
fn is_certain(doc: &Document, node: &FieldNode, known: &HashMap<ObjectId, Arc<str>>) -> bool {
    let Ok(own) = doc.get_dictionary(node.id) else {
        return false;
    };
    let parent = own.get(b"Parent").ok().filter(|p| !p.is_null());
    let above: &str = match node.parent {
        None if parent.is_none() => "",
        None => return false,
        Some(up) => match (known.get(&up), parent) {
            (Some(name), Some(p)) if p.as_reference().ok() == Some(up) => name,
            // Without the way up the name is the same only when nothing is above.
            (Some(name), None) if name.is_empty() => "",
            _ => return false,
        },
    };
    match entry(doc, own, b"T") {
        None => *node.name == *above,
        Some(Ok(t)) => {
            let part = certain_text(t).filter(|t| !t.contains('.'));
            let rest = node.name.strip_prefix(above);
            let rest = rest.and_then(|r| {
                if above.is_empty() {
                    Some(r)
                } else {
                    r.strip_prefix('.')
                }
            });
            part.is_some() && part.as_deref() == rest
        }
        Some(Err(())) => false,
    }
}

/// Whether a page shows a widget whose `/Parent` is a field that does not name it in `/Kids`. The
/// readers draw the value of the field there, but the widget has no name of its own in the tree.
fn has_stray_widget(doc: &Document, tree: &FieldTree) -> bool {
    let nodes: HashSet<ObjectId> = tree.nodes.iter().map(|n| n.id).collect();
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut strays = |annot: &Object| {
        if let Ok(id) = annot.as_reference()
            && (nodes.contains(&id) || !seen.insert(id))
        {
            return false;
        }
        let Some(widget) = dict(doc, annot).filter(|d| d.has(b"Parent")) else {
            return false;
        };
        let is_widget =
            !matches!(entry(doc, widget, b"Subtype"), Some(Ok(Object::Name(n))) if n != b"Widget");
        is_widget
            && above(doc, widget).is_none_or(|chain| chain.iter().any(|(id, _)| nodes.contains(id)))
    };
    let mut lists = HashSet::new();
    doc.page_iter().any(|page| {
        let Ok(page) = doc.get_dictionary(page) else {
            return false;
        };
        // A list many pages share says nothing new after the first of them.
        let shared = page.get(b"Annots").and_then(Object::as_reference).ok();
        if shared.is_some_and(|id| !lists.insert(id)) {
            return false;
        }
        match entry(doc, page, b"Annots") {
            Some(Ok(Object::Array(annots))) => annots.iter().any(&mut strays),
            _ => false,
        }
    })
}

/// Works out the locked nodes of a field tree: those a rule names, those whose name is not certain,
/// and everything above them (`/V` is inherited, so a change there changes them).
struct Cover<'a> {
    doc: &'a Document,
    tree: &'a FieldTree,
    /// The certain name of every node of the tree.
    names: Vec<Option<Arc<str>>>,
    parents: HashMap<ObjectId, Option<ObjectId>>,
    /// The locked nodes and who locks them. What is above a node in here is in here too.
    covered: HashMap<ObjectId, usize>,
    /// The rules that were applied.
    applied: HashSet<FieldLock>,
    work: usize,
}

impl<'a> Cover<'a> {
    fn new(doc: &'a Document, tree: &'a FieldTree) -> Self {
        Self {
            doc,
            tree,
            names: certain_names(doc, tree),
            parents: tree.nodes.iter().map(|n| (n.id, n.parent)).collect(),
            covered: HashMap::new(),
            applied: HashSet::new(),
            work: 0,
        }
    }

    /// Applies the rules of the signature `by`; `false` when that is too much work.
    fn add(&mut self, restriction: &Restriction, by: usize) -> bool {
        for lock in &restriction.locks {
            if !self.applied.insert(lock.clone()) {
                continue;
            }
            for (node, name) in self.tree.nodes.iter().zip(&self.names) {
                if self.covered.contains_key(&node.id) {
                    continue;
                }
                // (Holding a rule against a long name takes longer.)
                self.work += 1 + node.name.len() / 64;
                if self.work > MAX_WORK {
                    return false;
                }
                if name.as_ref().is_some_and(|name| !lock.covers(name)) {
                    continue;
                }
                // Upwards both ways: the readers inherit by `/Parent`.
                let mut open = vec![node.id];
                while let Some(id) = open.pop() {
                    if self.covered.contains_key(&id) {
                        continue;
                    }
                    self.covered.insert(id, by);
                    open.extend(self.parents.get(&id).copied().flatten());
                    let dict = self.doc.get_dictionary(id).ok();
                    let parent = dict.and_then(|d| d.get(b"Parent").ok()?.as_reference().ok());
                    open.extend(parent);
                }
            }
        }
        true
    }
}

/// Notes the objects something is read from. One is followed once for each `key` that leads to it.
#[derive(Default)]
struct Trail {
    numbers: HashSet<u32>,
    seen: HashSet<(u32, &'static str)>,
    /// A chain of references was too long to be followed; lopdf goes further.
    lost: bool,
}

impl Trail {
    /// What `object` leads to, unless it was read this way before.
    fn follow<'a>(
        &mut self,
        doc: &'a Document,
        object: &'a Object,
        key: &'static str,
    ) -> Option<&'a Object> {
        let mut at = object;
        for _ in 0..MAX_DEPTH {
            let Object::Reference(id) = at else {
                return Some(at);
            };
            self.numbers.insert(id.0);
            if !self.seen.insert((id.0, key)) {
                return None;
            }
            at = doc.objects.get(id)?;
        }
        self.lost = true;
        None
    }

    fn entry<'a>(
        &mut self,
        doc: &'a Document,
        d: &'a Dictionary,
        key: &'static str,
    ) -> Option<&'a Object> {
        self.follow(doc, d.get(key.as_bytes()).ok()?, key)
    }

    fn dict<'a>(
        &mut self,
        doc: &'a Document,
        d: &'a Dictionary,
        key: &'static str,
    ) -> Option<&'a Dictionary> {
        self.entry(doc, d, key)?.as_dict().ok()
    }

    /// The names in `/Fields`.
    fn names(&mut self, doc: &Document, rule: &Dictionary) {
        let list = self.entry(doc, rule, "Fields");
        for name in list.and_then(|o| o.as_array().ok()).into_iter().flatten() {
            self.follow(doc, name, "name");
        }
    }

    fn finish(self) -> Option<HashSet<u32>> {
        (!self.lost).then_some(self.numbers)
    }

    /// The references of a signature dictionary, as [`Restriction::add_references`] reads them.
    fn signature(&mut self, doc: &Document, signature: &Dictionary) {
        let list = self.entry(doc, signature, "Reference");
        for item in list.and_then(|o| o.as_array().ok()).into_iter().flatten() {
            let reference = self.follow(doc, item, "reference");
            if let Some(Object::Dictionary(reference)) = reference
                && let Some(params) = self.dict(doc, reference, "TransformParams")
            {
                self.names(doc, params);
            }
        }
    }
}

/// The numbers of all objects the names of the fields and the names in locks are read from; `None` when
/// not all are known. An object that is a reference itself is noted, but not what it leads to: whoever reads
/// the objects must refuse it.
pub(in crate::pdf) fn names_read_from(doc: &Document, tree: &FieldTree) -> Option<HashSet<u32>> {
    let mut trail = Trail::default();
    let mut open: Vec<ObjectId> = tree.nodes.iter().map(|n| n.id).collect();
    while let Some(id) = open.pop() {
        trail.numbers.insert(id.0);
        if !trail.seen.insert((id.0, "field")) {
            continue;
        }
        let Ok(field) = doc.get_dictionary(id) else {
            continue;
        };
        open.extend(field.get(b"Parent").and_then(Object::as_reference));
        trail.entry(doc, field, "T");
        if let Some(lock) = trail.dict(doc, field, "Lock") {
            trail.names(doc, lock);
        }
        if let Some(value) = trail.dict(doc, field, "V") {
            trail.signature(doc, value);
        }
    }
    let root = doc.trailer.get(b"Root").and_then(Object::as_reference);
    if let Ok(root) = root
        && let Ok(catalog) = doc.get_dictionary(root)
        && let Some(perms) = trail.dict(doc, catalog, "Perms")
    {
        trail.numbers.insert(root.0);
        if let Some(value) = trail.dict(doc, perms, "DocMDP") {
            trail.signature(doc, value);
        }
    }
    trail.finish()
}

/// [`names_read_from`] for the names in the `/Lock` of the field `id`.
pub(in crate::pdf) fn lock_read_from(doc: &Document, id: ObjectId) -> Option<HashSet<u32>> {
    let mut trail = Trail::default();
    trail.numbers.insert(id.0);
    if let Ok(field) = doc.get_dictionary(id)
        && let Some(lock) = trail.dict(doc, field, "Lock")
    {
        trail.names(doc, lock);
    }
    trail.finish()
}

/// How much work [`covered_nodes`] is, about: every rule is held against every name.
pub(in crate::pdf) fn covering_work(tree: &FieldTree, restriction: &Restriction) -> usize {
    let names = tree.nodes.iter().map(|n| 1 + n.name.len() / 64);
    let all = names.sum::<usize>().saturating_mul(restriction.locks.len());
    all.min(MAX_WORK)
}

/// The nodes of `tree` that `restriction` locks; all of them when the tree is not certain.
pub(in crate::pdf) fn covered_nodes(
    doc: &Document,
    tree: &FieldTree,
    restriction: &Restriction,
) -> HashSet<ObjectId> {
    if restriction.locks.is_empty() {
        return HashSet::new();
    }
    let mut cover = Cover::new(doc, tree);
    let certain = tree.complete && !tree.doubled && !has_stray_widget(doc, tree);
    if cover.add(restriction, 0) && certain {
        cover.covered.into_keys().collect()
    } else {
        tree.nodes.iter().map(|n| n.id).collect()
    }
}

impl DocumentLocks {
    /// [`Self::read`] for those who change the document: when a lock goes by names, these have to be
    /// written in the file as they were read (#230). And the document must not hide a lock ([`Source::is_misread`]).
    pub fn read_from(source: &Source) -> Self {
        let mut locks = Self::read(source.doc);
        locks.unclear = locks.unclear || source.is_misread();
        let named = locks.signatures.iter().any(|s| s.restriction.has_names());
        if named && !locks.unclear {
            let numbers = || names_read_from(source.doc, &locks.tree);
            locks.unclear = !source.is_certain(numbers, Names::All);
        }
        locks
    }

    /// Reads what every signature of the document locks: signed fields (with a value of their own
    /// or an inherited one, good or bad, time stamps too) and the certification of the catalog.
    pub fn read(doc: &Document) -> Self {
        let tree = Arc::new(field_tree(doc));
        let mut signatures: Vec<Signature> = Vec::new();
        let mut places: HashMap<Place, usize> = HashMap::new();
        let mut reached = HashSet::new();
        let mut budget = Budget(Budget::DOCUMENT);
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
                let mut docmdp = None;
                // Read where the document holds it, so that its references are known as reached.
                let value = node
                    .value_holder
                    .and_then(|id| doc.get_dictionary(id).ok())
                    .and_then(|d| dict(doc, d.get(b"V").ok()?));
                match value {
                    Some(value) => {
                        docmdp = restriction.add_references(doc, value, &mut reached, &mut budget);
                    }
                    None => restriction.add(FieldLock::Unclear),
                }
                signatures.push(Signature {
                    field: node.name.to_string(),
                    restriction,
                    docmdp,
                });
                signatures.len() - 1
            });
            let restriction = &mut signatures[index].restriction;
            restriction.add_lock(doc, field, &mut budget);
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
                        let mut docmdp = None;
                        match dict(doc, object) {
                            Some(value) => {
                                docmdp = restriction.add_references(
                                    doc,
                                    value,
                                    &mut reached,
                                    &mut budget,
                                );
                            }
                            None => restriction.add(FieldLock::Unclear),
                        }
                        signatures.push(Signature {
                            field: String::new(),
                            restriction,
                            docmdp,
                        });
                        signatures.len() - 1
                    });
                }
            }
            Some(_) => unclear = true,
        }
        // A part of the tree that was not read may hold another signature or another name, a node
        // with two places may belong to a signature it was not read with. That matters only when
        // the file speaks of a lock at all.
        if (!tree.complete || tree.doubled)
            && (!signatures.is_empty() || edit::has_signature(doc))
            && any_in_document(doc, &mut |d| sign_of_lock(doc, d))
        {
            unclear = true;
        }
        // A FieldMDP reference (or one of an unknown kind) that no signature above led to. One that
        // is only left over in the file (of a signature that was taken out) says nothing.
        let mut lost = |d: &Dictionary| {
            d.has(b"TransformMethod")
                && !matches!(transform(doc, d), Transform::Other)
                && !reached.contains(&std::ptr::from_ref(d))
        };
        if any_in_document(doc, &mut lost) {
            let used = reachable(doc);
            let mut left = super::MAX_VALUES;
            let mut look = |o: &Object| any_dictionary(o, 0, &mut left, &mut lost);
            unclear = unclear
                || doc.trailer.iter().any(|(_, value)| look(value))
                || used
                    .iter()
                    .any(|id| doc.objects.get(id).is_some_and(&mut look));
        }
        let mut covered = HashMap::new();
        let mut work = 0;
        if signatures.iter().any(|s| !s.restriction.locks.is_empty()) {
            let mut cover = Cover::new(doc, &tree);
            for (index, signature) in signatures.iter().enumerate() {
                unclear = unclear || !cover.add(&signature.restriction, index);
            }
            covered = cover.covered;
            unclear = unclear || has_stray_widget(doc, &tree);
            work = cover.work;
        }
        let index = tree.nodes.iter().enumerate();
        Self {
            index: index.map(|(i, n)| (n.id, i)).collect(),
            tree,
            signatures,
            places,
            unclear,
            covered,
            work,
        }
    }

    /// The field tree the locks were read with.
    pub(in crate::pdf) fn nodes(&self) -> &[FieldNode] {
        &self.tree.nodes
    }

    /// The same tree for others who ask about the document.
    pub fn tree(&self) -> Arc<FieldTree> {
        self.tree.clone()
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
    pub(in crate::pdf) fn of_node(&self, node: &FieldNode) -> Option<Restriction> {
        self.of_place(place(node)?)
    }

    /// What the certification written directly into the catalog restricts.
    pub(in crate::pdf) fn of_catalog(&self) -> Option<Restriction> {
        self.of_place(Place::Inside(None))
    }

    /// Nothing is restricted at all (the usual document).
    fn is_free(&self) -> bool {
        let free = |s: &Signature| s.restriction.is_empty() && !s.closes();
        !self.unclear && self.signatures.iter().all(free)
    }

    /// What forbids every change of a field, whichever it is.
    fn everything(&self) -> Option<Blocked> {
        if self.unclear {
            return Some(Blocked::Unclear);
        }
        let closed = self.signatures.iter().find(|s| s.closes())?;
        Some(Blocked::NoChanges {
            by: closed.field.clone(),
        })
    }

    /// Why the field with the widget `id` (its dictionary is `widget`) may not get a value;
    /// `None`: it may. A widget without a name writes the value into its parent, so that one must be
    /// free too. A field the form does not list is not known, so any lock holds for it.
    pub(in crate::pdf) fn field(
        &self,
        id: Option<ObjectId>,
        widget: &Dictionary,
    ) -> Option<Blocked> {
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
            let parent = form::parent_node(widget)?;
            self.covered.get(&parent)
        })?;
        Some(Blocked::Field {
            field: node.name.to_string(),
            by: self.signatures[*by].field.clone(),
        })
    }

    /// Why no new field may be made; `None`: one may, with a name [`Self::allows_name`] accepts.
    pub(in crate::pdf) fn new_field(&self) -> Option<Blocked> {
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
    pub(in crate::pdf) fn allows_name(&self, name: &str) -> bool {
        self.signatures.iter().all(|s| !s.restriction.covers(name))
    }
}
