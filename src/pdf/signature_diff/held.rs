//! Which signed objects were held against something else (#215). A CR written as it is in `(...)` is an
//! LF for lopdf and a CR for PDFium, so two texts that seem to be the same may be different ones. An
//! object that is still where it was cannot differ from itself; it can only have been held against
//! **another** object, and for that something that names it has to say something else now.
//!
//! So the rule is: whatever a replaced object (or the trailer) named in an entry that is another one now
//! counts as compared, and everything behind it, unless its role is one that is only ever looked at by
//! its number ([`BY_NUMBER`]). A new kind of comparison is covered without a change here. What does not
//! go by an entry that changed is added on its own: inherited values, and names a lock is held against.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object};

use super::super::field_lock::{Restriction, names_read_from};
use super::roles::{Role, Roles};
use super::usage::numbered;
use super::{Side, Usage, references};

/// What no comparison looks into when another object takes its place:
/// * fields and annotations: lists, `/Parent`, `/Kids` and `/Popup` are compared by the numbers in them, a
///   new one is judged by itself (the value and the name of a field: [`held`]);
/// * pages, the nodes above them and the catalog: another one is never allowed;
/// * looks: another one belongs to a new value or a comment, and is not compared with the old one. The
///   lists of fonts and encodings of the form, which are compared, have a role of their own;
/// * validation data and XMP metadata: another one is counted and not compared.
const BY_NUMBER: Roles = Roles::of(&[
    Role::Field,
    Role::Annot,
    Role::Page,
    Role::PageTree,
    Role::Catalog,
    Role::Look,
    Role::Dss,
    Role::Metadata,
]);

struct Walk<'a> {
    doc: &'a Document,
    usage: &'a Usage,
    held: HashSet<u32>,
    open: Vec<u32>,
}

fn entries(object: &Object) -> Option<&Dictionary> {
    match object {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

impl Walk<'_> {
    /// Everything `object` names is not there any more, or not in this place.
    fn dropped(&mut self, object: &Object) {
        let mut found = Vec::new();
        references(object, &mut found);
        for id in found {
            if !self.usage.roles(id).within(BY_NUMBER) && self.held.insert(id.0) {
                self.open.push(id.0);
            }
        }
    }

    /// The same as the comparison does: dictionaries by their keys, items of lists by their numbers.
    fn differ(&mut self, old: &Object, new: Option<&Object>) {
        if Some(old) == new {
            return;
        }
        if let (Some(old), Some(new)) = (entries(old), new.and_then(entries)) {
            for (key, value) in old.iter() {
                self.differ(value, new.get(key).ok());
            }
        } else if let (Object::Array(old), Some(Object::Array(new))) = (old, new) {
            let stay: HashSet<_> = new.iter().filter_map(|o| o.as_reference().ok()).collect();
            for item in old {
                if !item.as_reference().is_ok_and(|id| stay.contains(&id)) {
                    self.dropped(item);
                }
            }
        } else {
            self.dropped(old);
        }
    }

    fn finish(mut self) -> HashSet<u32> {
        while let Some(number) = self.open.pop() {
            for (_, object) in numbered(self.doc, number) {
                self.dropped(object);
            }
        }
        self.held
    }
}

/// The numbers of the signed objects, apart from the `replaced` ones themselves, whose text was held against
/// that of another object.
pub(super) fn held(
    signed: Side,
    full: Side,
    lock: &Restriction,
    replaced: &HashSet<u32>,
) -> HashSet<u32> {
    let mut walk = Walk {
        doc: signed.doc,
        usage: signed.usage,
        held: HashSet::new(),
        open: Vec::new(),
    };
    for (key, value) in signed.doc.trailer.iter() {
        walk.differ(value, full.doc.trailer.get(key).ok());
    }
    let changed = signed.doc.objects.iter();
    for (id, object) in changed.filter(|(id, _)| replaced.contains(&id.0)) {
        walk.differ(object, full.doc.objects.get(id));
    }
    // A field may have had the value of one above it, which is still there.
    let mut holders = HashSet::new();
    for node in &signed.usage.tree.nodes {
        if let (Some(holder), Some(value)) = (node.value_holder, node.value.as_deref())
            && replaced.contains(&node.id.0)
            && holders.insert(holder)
        {
            walk.held.insert(holder.0);
            walk.dropped(value);
        }
    }
    let mut held = walk.finish();
    // Names are compared with those of all fields. Without encryption a name with such a character is not
    // certain (`field_lock.rs`); with it, any other character comes out.
    if signed.doc.encryption_state.is_some() && !lock.locks.is_empty() {
        for side in [signed, full] {
            held.extend(names_read_from(side.doc, &side.usage.tree));
        }
    }
    held
}
