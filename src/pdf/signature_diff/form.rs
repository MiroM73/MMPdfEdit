//! The form: its dictionary, the list of fields, the fields and what they look like.

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::super::signature::{FieldNode, dict, value};
use super::roles::Role;
use super::value::Values;
use super::{ChangeKind, Compare, MAX_LISTED, differing_keys, list_changes, rules};

const FIELD_KEYS: [&str; 6] = ["V", "AP", "AS", "I", "M", "RV"];

fn form_of(doc: &Document) -> Option<&Dictionary> {
    dict(doc, doc.catalog().ok()?.get(b"AcroForm").ok()?)
}

/// Whether `new` has every entry of `old` unchanged.
fn only_added(old: &Dictionary, new: &Dictionary) -> bool {
    old.iter().all(|(key, v)| new.get(key).ok() == Some(v))
}

/// Whether the resources differ only by further fonts, and encodings that came with them (Adobe adds
/// both; a font names its encoding itself, nobody looks it up here).
fn only_fonts_added(p: &Document, old: &Dictionary, f: &Document, new: &Dictionary) -> bool {
    let nothing = Dictionary::new();
    let keys = differing_keys(old, new);
    let grew = |key: &[u8]| {
        let before = match old.get(key) {
            Ok(list) => dict(p, list),
            Err(_) => Some(&nothing),
        };
        let after = new.get(key).ok().and_then(|o| dict(f, o));
        before.zip(after).filter(|(a, b)| only_added(a, b))
    };
    let encoding = |o: &Object| {
        dict(f, o)
            .is_some_and(|d| matches!(d.get(b"Type"), Ok(Object::Name(n)) if n == b"Encoding"))
    };
    keys.iter().all(|key| match key.as_str() {
        "Font" => grew(b"Font").is_some(),
        "Encoding" if keys.iter().any(|k| k == "Font") => grew(b"Encoding")
            .is_some_and(|(a, b)| b.iter().all(|(key, v)| a.has(key) || encoding(v))),
        _ => false,
    })
}

/// Whether the field (or the one it belongs to) is a button.
fn is_button(doc: &Document, field: &Dictionary) -> bool {
    let mut at = field;
    for _ in 0..32 {
        if let Some(kind) = value(doc, at, b"FT") {
            return matches!(kind, Object::Name(n) if n == b"Btn");
        }
        let Some(parent) = at.get(b"Parent").ok().and_then(|o| dict(doc, o)) else {
            return false;
        };
        at = parent;
    }
    false
}

impl<'a> Compare<'a> {
    /// The catalog has another `/AcroForm`: a direct one that changed, or another object.
    pub(super) fn form_replaced(&mut self, old: &'a Dictionary, new: &'a Dictionary) {
        const EMPTY: &Object = &Object::Null;
        let resolve = |doc: &'a Document, d: &'a Dictionary| {
            let entry = d.get(b"AcroForm").ok()?;
            Some(doc.dereference(entry).map_or(EMPTY, |(_, o)| o))
        };
        if let Ok(id) = new.get(b"AcroForm").and_then(Object::as_reference) {
            self.claim_id(id);
        }
        let (before, after) = (resolve(self.p, old), resolve(self.f, new));
        match (before, after) {
            (None, Some(Object::Dictionary(new))) => self.form_changed(&Dictionary::new(), new),
            (Some(old), Some(new)) => self.acroform_changed(old, new),
            _ => self.other(|| "the form was removed".into()),
        }
    }

    pub(super) fn acroform_changed(&mut self, old: &'a Object, new: &'a Object) {
        match (old, new) {
            (Object::Dictionary(old), Object::Dictionary(new)) => self.form_changed(old, new),
            _ => self.other(|| "the form is not a dictionary".into()),
        }
    }

    fn form_changed(&mut self, old: &Dictionary, new: &'a Dictionary) {
        for key in differing_keys(old, new) {
            match key.as_str() {
                "Fields" => {
                    let nothing = Object::Array(Vec::new());
                    let list = |doc: &'a Document, d: &Dictionary| match d.get(b"Fields") {
                        Err(_) => nothing.clone(),
                        Ok(o) => doc.dereference(o).map_or(Object::Null, |(_, o)| o.clone()),
                    };
                    let (before, after) = (list(self.p, old), list(self.f, new));
                    if let Ok(id) = new.get(b"Fields").and_then(Object::as_reference) {
                        self.claim_id(id);
                    }
                    self.fields_changed(&before, &after);
                }
                "SigFlags" => self.out.bump(ChangeKind::Signature, String::new),
                "NeedAppearances" if self.draws_again(new) => {
                    self.out.bump(ChangeKind::LockedField, || {
                        "the form asks for its fields to be drawn again (/NeedAppearances)".into()
                    });
                }
                "NeedAppearances" => self.out.bump(ChangeKind::FormFill, String::new),
                "DA" | "DR" if !old.has(key.as_bytes()) => {
                    if self.lock.locks.is_empty() {
                        self.out.bump(ChangeKind::Signature, String::new);
                    } else {
                        self.out.bump(ChangeKind::LockedField, || {
                            format!(
                                "the form entry /{key}, which locked fields are drawn with, was added"
                            )
                        });
                    }
                    if let Ok(v) = new.get(key.as_bytes()) {
                        self.claim(v);
                    }
                }
                "DR" => {
                    let entry = |doc, d: &'_ Dictionary| {
                        d.get(b"DR").ok().and_then(|o| dict(doc, o)).cloned()
                    };
                    match entry(self.p, old).zip(entry(self.f, new)) {
                        Some((a, b)) if only_fonts_added(self.p, &a, self.f, &b) => {
                            self.fonts_added();
                            if let Ok(v) = new.get(b"DR") {
                                self.claim(v);
                            }
                        }
                        _ => self.other(|| "the form entry /DR changed".into()),
                    }
                }
                other => self.other(|| format!("the form entry /{other} changed")),
            }
        }
    }

    /// The `/DR` of the form or its list of fonts changed as an object of its own.
    pub(super) fn font_list_changed(&mut self, old: &Object, new: &Object) {
        let (Object::Dictionary(a), Object::Dictionary(b)) = (old, new) else {
            self.other(|| "the resources of the form changed".into());
            return;
        };
        let resources = a.has(b"Font") && only_fonts_added(self.p, a, self.f, b);
        // The list itself: entries are only references or dictionaries of fonts.
        let fonts = !a.has(b"Font") && !b.has(b"Font") && only_added(a, b) && {
            let font = |o: &Object| {
                dict(self.f, o)
                    .is_some_and(|d| matches!(d.get(b"Type"), Ok(Object::Name(n)) if n == b"Font"))
            };
            b.iter().all(|(key, v)| a.has(key) || font(v))
        };
        if resources || fonts {
            self.fonts_added();
            self.claim(new);
        } else {
            self.other(|| "the resources of the form changed".into());
        }
    }

    /// The form got further fonts, as a second signature brings them. They can change a field that is
    /// drawn anew: when the form asks for it, or when the field has no look of its own.
    fn fonts_added(&mut self) {
        let bare = |id: &ObjectId| {
            let node = self.f_nodes.get(id);
            node.is_some_and(|n| !n.signature_field) && self.is_bare(*id)
        };
        let shows = !self.lock.locks.is_empty()
            && (form_of(self.f).is_none_or(|form| self.draws_again(form))
                || self.locked.iter().any(bare));
        if shows {
            self.out.bump(ChangeKind::LockedField, || {
                "fonts were added to the form, which locked fields are drawn with".into()
            });
        } else {
            self.out.bump(ChangeKind::Signature, String::new);
        }
    }

    /// Whether a node of the field tree is shown, but has no look a reader would use as it is: then the
    /// reader draws one with the fonts of the form.
    fn is_bare(&self, id: ObjectId) -> bool {
        let f = self.f;
        let Ok(d) = f.get_dictionary(id) else {
            return false;
        };
        let above = matches!(value(f, d, b"Kids"), Some(Object::Array(kids)) if !kids.is_empty());
        if above && !self.fu.roles(id).has(Role::Annot) {
            return false;
        }
        let look = value(f, d, b"AP").and_then(|ap| value(f, dict(f, ap)?, b"N"));
        match look {
            Some(Object::Stream(_)) => false,
            // The states of a button; for any other field they are no look.
            Some(Object::Dictionary(states)) => {
                let stream = |(_, o): (&Vec<u8>, &Object)| {
                    matches!(f.dereference(o), Ok((_, Object::Stream(_))))
                };
                !is_button(f, d) || !states.iter().any(stream)
            }
            _ => true,
        }
    }

    /// The `/Fields` array grew (or did not): new fields are classified one by one.
    pub(super) fn fields_changed(&mut self, old: &Object, new: &Object) {
        let (Object::Array(old), Object::Array(new)) = (old, new) else {
            self.other(|| "the field list is not an array".into());
            return;
        };
        if !self.take(old, new) {
            return;
        }
        let Some((fresh, gone)) = list_changes(old, new) else {
            self.other(|| "a field written directly into the list changed".into());
            return;
        };
        if !gone.is_empty() {
            self.other(|| "form fields were removed".into());
        }
        if rules::rearranged(old, new) {
            self.other(|| "the order of the fields changed, or one is listed twice".into());
        }
        for id in fresh {
            if self.p.objects.contains_key(&id) {
                self.other(|| "an existing object became a field".into());
            } else {
                self.new_object(id);
            }
        }
    }

    /// A new node of the field tree; what it refers to is claimed already.
    pub(super) fn new_field(&mut self, node: &FieldNode) {
        if !node.signature_field {
            self.other(|| format!("a new form field ({})", node.name));
            return;
        }
        let locked = self.locked.contains(&node.id);
        let time_stamp = self.is_time_stamp(node);
        let stamp = !self.lock.locks.is_empty() && time_stamp;
        if (locked || stamp) && !self.is_free_time_stamp(node.id, node) {
            let name = &node.name;
            self.out.bump(ChangeKind::LockedField, || {
                if locked {
                    format!("a signature field with the locked name {name} was added")
                } else {
                    format!("a visible or incomplete time stamp ({name}) was added")
                }
            });
        } else if time_stamp {
            self.out.bump(ChangeKind::TimeStamp, String::new);
        } else {
            self.out.bump(ChangeKind::Signature, String::new);
        }
    }

    pub(super) fn field_changed(&mut self, node: &FieldNode, old: &Object, new: &Object) {
        let (Object::Dictionary(old), Object::Dictionary(new_dict)) = (old, new) else {
            self.other(|| "a field is not a dictionary".into());
            return;
        };
        self.classified.insert(node.id);
        let keys = differing_keys(old, new_dict);
        let signed_before = self
            .p_nodes
            .get(&node.id)
            .is_some_and(|n| n.signature_field && n.value.is_some());
        let only_field_keys = keys.iter().all(|k| {
            FIELD_KEYS.contains(&k.as_str()) || self.comes_with_a_value(node, k, old, new_dict)
        });
        let name = &node.name;
        if signed_before {
            self.other(|| format!("the signed field {name} was changed"));
        } else if !only_field_keys {
            self.other(|| format!("the field {name} changed ({})", keys.join(", ")));
        } else if self.locked.contains(&node.id) {
            self.out.bump(ChangeKind::LockedField, || {
                format!("the locked field {name} was changed ({})", keys.join(", "))
            });
        } else if node.signature_field {
            let kind = if self.is_time_stamp(node) {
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

    /// Entries some programs add to a field without them when they fill it in (#215): that it is
    /// printed (nothing else, so it cannot hide), and how its text is written, when the field has a look of
    /// its own, which readers use (`/NeedAppearances` would tell them not to), and nothing below that would
    /// take the entry over.
    fn comes_with_a_value(
        &mut self,
        node: &FieldNode,
        key: &str,
        old: &Dictionary,
        new: &Dictionary,
    ) -> bool {
        const PRINT: i64 = 1 << 2;
        let fits = match (key, new.get(key.as_bytes())) {
            ("F", Ok(Object::Integer(flags))) => *flags == PRINT,
            ("DA", Ok(Object::String(..))) => {
                !new.has(b"Kids") && !self.is_bare(node.id) && self.looks_are_kept()
            }
            _ => false,
        };
        fits && !old.has(key.as_bytes()) && !node.signature_field && self.is_filled(node.id)
    }

    /// Whether readers draw the fields with the looks they have: neither revision asks for new ones, whatever
    /// is locked.
    fn looks_are_kept(&self) -> bool {
        let kept = |doc| form_of(doc).is_some_and(|form| !rules::needs_appearances(doc, form));
        kept(self.p) && kept(self.f)
    }

    /// Whether the field (or the one a widget belongs to) has another value now, one a person reads
    /// differently (#230). Too much to compare is a no.
    fn is_filled(&mut self, id: ObjectId) -> bool {
        let (p, f) = (self.p, self.f);
        let nodes = self.p_nodes.get(&id).zip(self.f_nodes.get(&id));
        let Some((&before, &after)) = nodes else {
            return false;
        };
        let value = |doc: &'a Document, node: &'a FieldNode| {
            doc.dereference(node.value.as_deref()?).ok().map(|(_, o)| o)
        };
        let (before, after) = (value(p, before), value(f, after));
        let place = |o: Option<&Object>| o.map_or(0, |o| std::ptr::from_ref(o) as usize);
        let key = (place(before), place(after));
        if let Some(known) = self.filled.get(&key) {
            return *known;
        }
        let filled = before != after
            && before.zip(after).is_none_or(|(before, after)| {
                let mut values = Values {
                    before: p,
                    after: f,
                    left: MAX_LISTED.saturating_sub(self.listed),
                };
                let differ = values.differ(before, after);
                // (Paid with the entries of lists.)
                self.listed = self.listed.max(MAX_LISTED - values.left);
                differ
            });
        self.filled.insert(key, filled);
        filled
    }

    /// What a changed stream is that was a look and is written over: that of a comment, or that of a
    /// field that got another value. Used by one annotation only, in both revisions the same one, and
    /// not locked. For a field without
    /// another value it could make the field show what it does not hold, and other objects of a look
    /// (its fonts, a dictionary of states) cannot be told from what a forger would change.
    pub(super) fn look_rewritten(&mut self, id: ObjectId, new: &Object) -> Option<ChangeKind> {
        let owner = *self.fu.looks.get(&id)?;
        if !matches!(new, Object::Stream(_)) || self.pu.looks.get(&id) != Some(&owner) {
            return None;
        }
        if self.was_comment(owner) && self.is_comment(owner) {
            return Some(ChangeKind::Comment);
        }
        let (&before, &after) = self.p_nodes.get(&owner).zip(self.f_nodes.get(&owner))?;
        if before.signature_field || after.signature_field || self.locked.contains(&after.id) {
            return None;
        }
        self.is_filled(owner).then_some(ChangeKind::FormFill)
    }
}
