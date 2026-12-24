//! Rules of the comparison that look at more than one changed object (#188): time stamps, what an
//! earlier object was waiting for, the order of the annotations, and fields no other change names.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::super::field_lock::{certain_text, names_are_certain};
use super::super::signature::{FieldNode, dict, value};
use super::annotations::acts;
use super::{ChangeKind, Compare, references};

/// Annotation flags: hidden, not shown on the screen, shown after all when the mouse is over it.
const HIDDEN: i64 = 1 << 1;
const NO_VIEW: i64 = 1 << 5;
const TOGGLE_NO_VIEW: i64 = 1 << 8;

/// Whether the entries of `/Annots` that stay are in another order, or an entry is listed more often
/// than before (more than once when it is new).
pub(super) fn rearranged(old: &[Object], new: &[Object]) -> bool {
    let ids = |list: &[Object]| -> Vec<ObjectId> {
        let ids = list.iter().filter_map(|o| o.as_reference().ok());
        ids.collect()
    };
    let (old, new) = (ids(old), ids(new));
    let was: HashSet<&ObjectId> = old.iter().collect();
    let is: HashSet<&ObjectId> = new.iter().collect();
    let kept = new.iter().filter(|id| was.contains(id));
    let mut fresh = HashSet::new();
    !kept.eq(old.iter().filter(|id| is.contains(id)))
        || new.iter().any(|id| !was.contains(id) && !fresh.insert(id))
}

/// Whether the form asks for its fields to be drawn again.
pub(super) fn needs_appearances(doc: &Document, form: &Dictionary) -> bool {
    !matches!(
        value(doc, form, b"NeedAppearances"),
        None | Some(Object::Boolean(false))
    )
}

impl Compare<'_> {
    pub(super) fn is_time_stamp(&self, node: &FieldNode) -> bool {
        let Some(v) = &node.value else {
            return false;
        };
        dict(self.f, v).is_some_and(|d| {
            matches!(d.get(b"SubFilter"), Ok(Object::Name(n)) if n == b"ETSI.RFC3161")
                || matches!(d.get(b"Type"), Ok(Object::Name(n)) if n == b"DocTimeStamp")
        })
    }

    /// A document time stamp in a new field is allowed whatever is locked, as long as the field is
    /// nothing else: a signature is in it, nothing of it is seen, no fields are below it, and it has
    /// a name no field had and no `Include` lists. The name must be its own, without one above it, and it and
    /// those the fields had must be certain.
    pub(super) fn is_free_time_stamp(&self, id: ObjectId, node: &FieldNode) -> bool {
        let real = node.value.as_deref().and_then(|v| dict(self.f, v));
        real.is_some_and(|d| {
            matches!(d.get(b"SubFilter"), Ok(Object::Name(n)) if n == b"ETSI.RFC3161")
                && matches!(value(self.f, d, b"Contents"), Some(Object::String(s, _)) if !s.is_empty())
                && matches!(value(self.f, d, b"ByteRange"), Some(Object::Array(r)) if r.len() == 4)
        }) && self
            .f
            .get_dictionary(id)
            .is_ok_and(|d| self.is_unseen(d))
            && self.f.get_dictionary(id).is_ok_and(|d| {
                !d.has(b"Parent") && value(self.f, d, b"T").is_none_or(|t| certain_text(t).is_some())
            })
            && *self
                .names_certain
                .get_or_init(|| names_are_certain(self.p, &self.pu.tree))
            && !node.has_field_kids
            && !self.lock.names(&node.name)
            && !self.p_names.contains(&*node.name)
    }

    /// Whether a widget draws nothing: a rectangle without a size (an appearance is scaled into it, so
    /// the empty one some programs write for an invisible field does no harm), or no appearance and hidden.
    fn is_unseen(&self, widget: &Dictionary) -> bool {
        let sizeless = match value(self.f, widget, b"Rect") {
            // Not a widget (its kids are looked at themselves).
            None => !widget.has(b"Rect") && !widget.has(b"AP"),
            Some(Object::Array(rect)) => {
                let n: Vec<f32> = rect
                    .iter()
                    .filter_map(|o| self.f.dereference(o).ok()?.1.as_float().ok())
                    .collect();
                rect.len() == 4 && n.len() == 4 && n[0] == n[2] && n[1] == n[3]
            }
            Some(_) => false,
        };
        if sizeless {
            return true;
        }
        let flags = match value(self.f, widget, b"F") {
            Some(Object::Integer(flags)) => *flags,
            _ => return false,
        };
        value(self.f, widget, b"AP").is_none()
            && (flags & HIDDEN != 0 || flags & (NO_VIEW | TOGGLE_NO_VIEW) == NO_VIEW)
    }

    /// Whether the form with a lock now asks for all its fields to be drawn again.
    pub(super) fn draws_again(&self, form: &Dictionary) -> bool {
        !self.lock.locks.is_empty() && needs_appearances(self.f, form)
    }

    /// The new and changed nodes of the field tree that no list named: a locked one, or a new field
    /// that is no signature, must not get in as part of something else. Neither must a signature field (or
    /// a widget of it) with an action, or an existing object that became part of a new field.
    pub(super) fn rest_of_the_tree(&mut self) {
        let usage = self.fu;
        for node in &usage.tree.nodes {
            if self.p_nodes.contains_key(&node.id) {
                continue;
            }
            if self.p.objects.contains_key(&node.id) {
                self.other(|| format!("an existing object became the field {}", node.name));
            } else if self.f.get_dictionary(node.id).is_ok_and(acts) {
                self.other(|| format!("a new field with an action ({})", node.name));
            }
        }
        let mut rest: Vec<ObjectId> = self
            .f_nodes
            .values()
            .filter(|n| self.locked.contains(&n.id) || !n.signature_field)
            .map(|n| n.id)
            .filter(|id| !self.classified.contains(id))
            .collect();
        rest.sort_unstable();
        for id in rest {
            match self.p.objects.get(&id) {
                None => self.new_object(id),
                Some(old) if self.locked.contains(&id) && Some(old) != self.f.objects.get(&id) => {
                    self.classified.insert(id);
                    let name = self.f_nodes.get(&id).map(|n| n.name.clone());
                    self.out.bump(ChangeKind::LockedField, || {
                        format!("the locked field {} was changed", name.unwrap_or_default())
                    });
                }
                Some(_) => {}
            }
        }
    }

    /// New objects the signed revision already refers to, though they were not there: the value of a
    /// signed object was changed without touching it. Only the number counts, as readers do.
    pub(super) fn awaited_objects(&mut self) {
        let known: HashSet<u32> = self.p.objects.keys().map(|id| id.0).collect();
        let new: HashSet<u32> = self
            .f
            .objects
            .keys()
            .map(|id| id.0)
            .filter(|number| !known.contains(number))
            .collect();
        if new.is_empty() {
            return;
        }
        let mut awaited = HashSet::new();
        let mut found = Vec::new();
        let trailer = self.p.trailer.iter().map(|(_, value)| value);
        // What neither revision leads to does not wait for anything.
        let used = self
            .p
            .objects
            .iter()
            .filter(|(id, _)| self.pu.reached.contains(id) || self.fu.reached.contains(id));
        for object in used.map(|(_, object)| object).chain(trailer) {
            references(object, &mut found);
            awaited.extend(found.drain(..).map(|id| id.0).filter(|n| new.contains(n)));
        }
        let mut awaited: Vec<u32> = awaited.into_iter().collect();
        awaited.sort_unstable();
        for number in awaited {
            self.out.bump(ChangeKind::Other, || {
                format!("object {number}, which the signed document refers to, was added later")
            });
        }
    }
}
