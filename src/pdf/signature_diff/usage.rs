//! Who uses an object (#173): the walks over one revision the comparison needs. Each goes over the
//! document once, so a file made to be slow costs no more than its size. References are followed by
//! the **number** of the object, as readers do; lopdf also wants the generation to fit.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lopdf::{Document, Object, ObjectId};

use super::super::signature::FieldTree;
use super::roles::{Role, Roles, roles_of};
use super::strict::Plain;
use super::work::{Work, values};

/// What leads where in one revision.
pub struct Usage {
    pub(super) tree: Arc<FieldTree>,
    /// Everything the trailer leads to.
    pub(super) reached: HashSet<ObjectId>,
    /// What every object is, by number.
    roles: HashMap<u32, Roles>,
    /// The streams `/AP` of a field or an annotation leads to, when nothing else uses them, and its
    /// object.
    pub(super) looks: HashMap<ObjectId, ObjectId>,
    /// How many references of the trailer and of reached objects name a number.
    uses: HashMap<u32, usize>,
    /// Reached objects with a reference that fits an object by its number only.
    pub(super) loose: Vec<ObjectId>,
    /// The values in the objects.
    pub(super) size: usize,
}

/// The objects with this number, normally one.
pub(super) fn numbered(doc: &Document, number: u32) -> impl Iterator<Item = (ObjectId, &Object)> {
    let same = doc.objects.range((number, 0)..=(number, u16::MAX));
    same.map(|(id, object)| (*id, object))
}

/// Follows all references from `open`, not beyond the objects `closed`; `each` gets every reference
/// with the object it is in.
fn walk<'a>(
    doc: &'a Document,
    open: impl IntoIterator<Item = &'a Object>,
    closed: &HashSet<ObjectId>,
    each: &mut dyn FnMut(Option<ObjectId>, ObjectId),
) -> HashSet<ObjectId> {
    let mut found = HashSet::new();
    let mut open: Vec<(&Object, Option<ObjectId>)> = open.into_iter().map(|o| (o, None)).collect();
    while let Some((object, inside)) = open.pop() {
        match object {
            Object::Reference(id) => {
                each(inside, *id);
                for (id, object) in numbered(doc, id.0) {
                    if found.insert(id) && !closed.contains(&id) {
                        open.push((object, Some(id)));
                    }
                }
            }
            Object::Array(items) => open.extend(items.iter().map(|o| (o, inside))),
            Object::Dictionary(d) => open.extend(d.iter().map(|(_, o)| (o, inside))),
            Object::Stream(s) => open.extend(s.dict.iter().map(|(_, o)| (o, inside))),
            _ => {}
        }
    }
    found
}

fn trailer(doc: &Document) -> impl Iterator<Item = &Object> {
    doc.trailer.iter().map(|(_, value)| value)
}

impl Usage {
    /// `tree`: the field tree of `doc`, which the locks were read with.
    pub fn new(doc: &Document, tree: Arc<FieldTree>, work: &mut Work) -> Plain<Self> {
        let pages: HashSet<ObjectId> = doc.page_iter().collect();
        let roles = roles_of(doc, &pages, work)?;
        let mut uses: HashMap<u32, usize> = HashMap::new();
        let mut loose = Vec::new();
        let reached = walk(doc, trailer(doc), &HashSet::new(), &mut |from, to| {
            *uses.entry(to.0).or_insert(0) += 1;
            if let Some(from) = from
                && !doc.objects.contains_key(&to)
                && numbered(doc, to.0).next().is_some()
            {
                loose.push(from);
            }
        });
        let mut looks = HashMap::new();
        let owners = roles
            .iter()
            .filter(|(_, roles)| roles.has(Role::Annot) || roles.has(Role::Field))
            .flat_map(|(number, _)| numbered(doc, *number));
        for (owner, object) in owners {
            let look = object.as_dict().and_then(|d| d.get(b"AP"));
            let mut open: Vec<&Object> = look.into_iter().collect();
            while let Some(object) = open.pop() {
                match object {
                    Object::Reference(id) if uses.get(&id.0) == Some(&1) => {
                        match doc.objects.get(id) {
                            Some(Object::Stream(_)) => {
                                looks.insert(*id, owner);
                            }
                            Some(Object::Dictionary(d)) => open.extend(d.iter().map(|(_, v)| v)),
                            _ => {}
                        }
                    }
                    Object::Dictionary(d) => open.extend(d.iter().map(|(_, v)| v)),
                    _ => {}
                }
            }
        }
        Ok(Self {
            tree,
            reached,
            roles,
            looks,
            uses,
            loose,
            size: values(doc),
        })
    }

    #[cfg(test)]
    pub fn of(doc: &Document) -> Self {
        let tree = Arc::new(super::super::signature::field_tree(doc));
        Self::new(doc, tree, &mut Work::default()).unwrap()
    }

    /// The roles of the object; none when the trailer does not lead to it.
    pub(super) fn roles(&self, id: ObjectId) -> Roles {
        self.roles.get(&id.0).copied().unwrap_or_default()
    }

    /// Whether the trailer leads to an object with this number.
    pub(super) fn reaches(&self, id: ObjectId) -> bool {
        self.uses.contains_key(&id.0)
    }
}

/// What the trailer of `doc` leads to when nothing behind the objects `closed` counts.
pub(super) fn reached_without(doc: &Document, closed: &HashSet<ObjectId>) -> HashSet<ObjectId> {
    walk(doc, trailer(doc), closed, &mut |_, _| {})
}
