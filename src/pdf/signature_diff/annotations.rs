//! Pages, their `/Annots` and the annotations: comments may be added, changed and removed.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::roles::Role;
use super::usage::reached_without;
use super::{ChangeKind, Compare, differing_keys, list_changes, pair, references, rules};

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

fn subtype(d: &Dictionary) -> Option<String> {
    match d.get(b"Subtype") {
        Ok(Object::Name(n)) => Some(String::from_utf8_lossy(n).into_owned()),
        _ => None,
    }
}

/// What a click (or opening the page) can start.
const ACTIONS: [&[u8]; 4] = [b"A", b"AA", b"PA", b"Dest"];

/// Whether a widget does something, or is something else than a widget: a click on a new signature
/// field must not run a script or open another file.
pub(super) fn acts(widget: &Dictionary) -> bool {
    ACTIONS.iter().any(|key| widget.has(key))
        || (widget.has(b"Subtype") && subtype(widget).as_deref() != Some("Widget"))
}

fn comment_annotation(d: &Dictionary) -> bool {
    subtype(d).is_some_and(|s| COMMENT_SUBTYPES.contains(&s.as_str()))
}

/// The entries of `/Annots`; `None` when it is something else than a list.
fn listed<'a>(doc: &'a Document, page: &'a Dictionary) -> Option<&'a [Object]> {
    let Ok(entry) = page.get(b"Annots") else {
        return Some(&[]);
    };
    match doc.dereference(entry) {
        Ok((_, Object::Array(items))) => Some(items),
        Ok((_, Object::Null)) | Err(_) => Some(&[]),
        _ => None,
    }
}

impl<'a> Compare<'a> {
    /// Whether the object is a comment of the signed revision and nothing else.
    pub(super) fn was_comment(&self, id: ObjectId) -> bool {
        self.pu.roles(id).only(Role::Annot)
            && !self.p_nodes.contains_key(&id)
            && self.p.get_dictionary(id).is_ok_and(comment_annotation)
    }

    /// Whether it is one in the file now.
    pub(super) fn is_comment(&self, id: ObjectId) -> bool {
        self.fu.roles(id).only(Role::Annot)
            && !self.f_nodes.contains_key(&id)
            && self.f.get_dictionary(id).is_ok_and(comment_annotation)
    }

    pub(super) fn page_changed(&mut self, id: ObjectId, old: &'a Object, new: &'a Object) {
        let (Object::Dictionary(old), Object::Dictionary(new)) = (old, new) else {
            self.other(|| "a page is not a dictionary".into());
            return;
        };
        for key in differing_keys(old, new) {
            // The date some programs write when they add a comment.
            if key == "LastModified" && matches!(new.get(b"LastModified"), Ok(Object::String(..))) {
                self.out.bump(ChangeKind::Metadata, String::new);
                continue;
            }
            // The tab order, which programs write with the first comment.
            if key == "Tabs" && self.is_tab_order(new) && self.comments_differ(old, new) {
                self.out.bump(ChangeKind::Comment, String::new);
                continue;
            }
            if key != "Annots" {
                self.other(|| format!("the page {} {} changed (/{key})", id.0, id.1));
                continue;
            }
            if let Ok(array) = new.get(b"Annots").and_then(Object::as_reference) {
                self.claim_id(array);
            }
            match (listed(self.p, old), listed(self.f, new)) {
                (Some(before), Some(after)) => self.list_changed(before, after),
                _ => self.other(|| "an annotation list is not an array".into()),
            }
        }
    }

    /// Rows, columns, structure, the order of the list, widgets first.
    fn is_tab_order(&self, page: &Dictionary) -> bool {
        const ORDERS: [&[u8]; 5] = [b"R", b"C", b"S", b"A", b"W"];
        matches!(page.get(b"Tabs"), Ok(Object::Name(n)) if ORDERS.contains(&n.as_slice()))
    }

    /// Whether the page got a comment or lost one.
    fn comments_differ(&mut self, old: &'a Dictionary, new: &'a Dictionary) -> bool {
        let Some((old, new)) = listed(self.p, old).zip(listed(self.f, new)) else {
            return false;
        };
        if !self.take(old, new) {
            return false;
        }
        if let Some(known) = self.comment_lists.get(&pair(old, new)) {
            return *known;
        }
        let differ = list_changes(old, new).is_some_and(|(fresh, gone)| {
            fresh.iter().any(|id| self.is_comment(*id))
                || gone.iter().any(|id| self.was_comment(*id))
        });
        self.comment_lists.insert(pair(old, new), differ);
        differ
    }

    pub(super) fn annots_changed(&mut self, old: &'a Object, new: &'a Object) {
        match (old, new) {
            (Object::Array(old), Object::Array(new)) => self.list_changed(old, new),
            _ => self.other(|| "an annotation list is not an array".into()),
        }
    }

    fn list_changed(&mut self, old: &[Object], new: &[Object]) {
        if !self.take(old, new) || !self.lists.insert(pair(old, new)) {
            return;
        }
        if rules::rearranged(old, new) {
            self.other(|| {
                "the order of the annotations of a page changed, or one is listed twice".into()
            });
        }
        let Some((fresh, gone)) = list_changes(old, new) else {
            self.other(|| "an annotation written directly into a page changed".into());
            return;
        };
        for id in fresh {
            if self.p.objects.contains_key(&id) {
                self.other(|| "an existing object was added to a page as annotation".into());
            } else {
                self.new_object(id);
            }
        }
        for id in gone {
            if self.was_comment(id) {
                self.out.bump(ChangeKind::Comment, String::new);
            } else {
                self.other(|| "an annotation that is not a comment was removed from a page".into());
            }
        }
    }

    pub(super) fn new_annotation(&mut self, id: ObjectId, object: &Object) {
        let Object::Dictionary(d) = object else {
            self.other(|| format!("a new object {} {}", id.0, id.1));
            return;
        };
        if comment_annotation(d) && !ACTIONS.iter().any(|key| d.has(key)) {
            self.comments.insert(id);
            self.out.bump(ChangeKind::Comment, String::new);
        } else {
            self.other(|| {
                let kind = subtype(d).unwrap_or_else(|| "unknown".into());
                format!("a new {kind} object ({} {})", id.0, id.1)
            });
        }
    }

    pub(super) fn annotation_changed(&mut self, id: ObjectId, old: &Object, new: &Object) {
        let (Object::Dictionary(old), Object::Dictionary(new_dict)) = (old, new) else {
            self.other(|| format!("object {} {} changed", id.0, id.1));
            return;
        };
        let same_type = subtype(old) == subtype(new_dict);
        let actions_unchanged = ACTIONS
            .iter()
            .all(|k| old.get(k).ok() == new_dict.get(k).ok());
        if same_type && comment_annotation(old) && comment_annotation(new_dict) && actions_unchanged
        {
            self.out.bump(ChangeKind::Comment, String::new);
            self.claim(new);
        } else {
            self.other(|| format!("the annotation {} {} changed", id.0, id.1));
        }
    }

    /// Objects the new file no longer has: removed comments and what only they used are fine.
    pub(super) fn removed_objects(&mut self, removed: Vec<ObjectId>) {
        let mut fine: HashSet<ObjectId> = HashSet::new();
        for id in &removed {
            if self.was_comment(*id) {
                fine.insert(*id);
                self.out.bump(ChangeKind::Comment, String::new);
            }
        }
        // What the removed comments referred to (appearances, pop-ups) goes with them, unless
        // something else in the signed revision used it too.
        if !fine.is_empty() {
            let used = reached_without(self.p, &fine);
            let gone: HashSet<ObjectId> = removed.iter().copied().collect();
            let mut queue: Vec<ObjectId> = fine.iter().copied().collect();
            while let Some(id) = queue.pop() {
                let mut next = Vec::new();
                if let Some(object) = self.p.objects.get(&id) {
                    references(object, &mut next);
                }
                for n in next {
                    if gone.contains(&n) && !used.contains(&n) && fine.insert(n) {
                        queue.push(n);
                    }
                }
            }
        }
        for id in removed {
            if !fine.contains(&id) {
                self.other(|| format!("object {} {} was removed", id.0, id.1));
            }
        }
    }
}
