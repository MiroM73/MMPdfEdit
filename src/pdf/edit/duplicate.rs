//! Duplicate Pages inside the edit session (#143): a copy of a page shares its content stream, its
//! resources and so its pictures and fonts, and has the comments of its own. Nothing is read from
//! another file and no stream is written again, so a copy of a scanned page costs a few hundred
//! bytes.
//!
//! The copy is a page of the session like an inserted one (`inserted_state`): a new slot, a page
//! dictionary in `inserted`, and a [`Pool`] of the objects it needs. What the copy only refers to
//! (the content, the resources, the appearances of the comments) stays where it is: in the file,
//! or in the sets the original came with, which are now written while the copy is shown too.
//! What the copy owns (the dictionaries of its comments) is a pool of its own, so an undone copy
//! leaves nothing in the update.

use super::import::{ANNOTATION_ONLY_HERE, NOT_CARRIED, own_page};
use super::*;

/// The numbers a copy takes from the session; it takes them for good only when every page was
/// copied.
struct Numbers {
    /// The highest object number taken.
    reserved: u32,
    next_key: AnnotKey,
    /// How many comments were renamed (`/NM`) by this operation.
    names: u32,
}

impl Numbers {
    fn object(&mut self) -> ObjectId {
        self.reserved += 1;
        (self.reserved, 0)
    }

    fn key(&mut self) -> AnnotKey {
        self.next_key += 1;
        self.next_key - 1
    }

    fn name(&mut self, prefix: &str) -> String {
        self.names += 1;
        format!("{prefix}-{}", self.names)
    }
}

/// One page made by the operation, before the session takes it.
struct Copied {
    page: Page,
    dict: Dictionary,
    entries: Vec<(AnnotKey, Entry)>,
    /// The comments of the copy, as the objects they are.
    objects: BTreeMap<ObjectId, Object>,
}

/// A comment of the original that goes along.
struct Carried {
    /// Its object in the original, `None` when it is written into `/Annots`.
    old: Option<ObjectId>,
    new: ObjectId,
    dict: Dictionary,
    /// What the session knows of it.
    key: Option<AnnotKey>,
    new_key: Option<AnnotKey>,
}

impl EditSession {
    /// The object `object` of the page `slot` names: one of the sets the page came with, else of
    /// the file.
    fn page_object<'a>(&'a self, slot: PageId, object: &'a Object) -> Option<&'a Object> {
        let Object::Reference(id) = object else {
            return Some(object);
        };
        let mut pools = self.pools.iter().filter(|p| p.slots.contains(&slot));
        pools
            .find_map(|pool| pool.objects.get(id))
            .or_else(|| self.doc.get_object(*id).ok())
    }

    /// The state of a [`PageOp::Duplicate`]; the copies are taken into the session.
    pub(super) fn duplicated_state(
        &mut self,
        pages: &[PageId],
        at: usize,
        prefix: &str,
    ) -> Option<PageState> {
        if at > self.state.len() {
            return None;
        }
        // In the order they are shown, whatever order they were named in.
        let sources: Vec<PageId> = self
            .state
            .order
            .iter()
            .copied()
            .filter(|slot| pages.contains(slot))
            .collect();
        if sources.is_empty() {
            return None;
        }
        let first = self.pages.len();
        let mut numbers = Numbers {
            reserved: self.reserved,
            next_key: self.next_key,
            names: 0,
        };
        let mut copies = Vec::new();
        for (k, &source) in sources.iter().enumerate() {
            copies.push(self.copy_page(source, first + k, &mut numbers, prefix)?);
        }
        self.reserved = numbers.reserved;
        self.next_key = numbers.next_key;
        let slots: Vec<PageId> = (first..first + copies.len()).collect();
        for ((copy, &source), &slot) in copies.into_iter().zip(&sources).zip(&slots) {
            // What the original needs, the copy needs while it is shown.
            for pool in &mut self.pools {
                if pool.slots.contains(&source) {
                    pool.slots.push(slot);
                }
            }
            self.pages.push(copy.page);
            self.inserted.insert(slot, copy.dict);
            self.entries.extend(copy.entries);
            if !copy.objects.is_empty() {
                self.pools.push(Pool {
                    slots: vec![slot],
                    objects: copy.objects,
                    layers: Default::default(),
                });
            }
        }
        // The copy looks like the page as it is shown now.
        let mut next = self.state.clone();
        next.order.splice(at..at, slots.iter().copied());
        for (&source, &slot) in sources.iter().zip(&slots) {
            if let Some(&turn) = self.state.turn.get(&source) {
                next.turn.insert(slot, turn);
            }
            if let Some(&crop) = self.state.crop.get(&source) {
                next.crop.insert(slot, crop);
            }
            if let Some(marks) = self.state.marks.get(&source) {
                next.marks.insert(slot, marks.clone());
            }
            if let Some(&kinds) = self.state.stripped.get(&source) {
                next.stripped.insert(slot, kinds);
            }
        }
        Some(next)
    }

    /// The page `source` as page `slot`, with copies of its comments.
    fn copy_page(
        &self,
        source: PageId,
        slot: PageId,
        numbers: &mut Numbers,
        prefix: &str,
    ) -> Option<Copied> {
        let original = self.pages.get(source)?;
        let mut dict = if source >= self.base_pages {
            self.inserted.get(&source)?.clone()
        } else {
            let own = self.doc.get_dictionary(original.id).ok()?;
            own_page(&self.doc, own.clone()).0
        };
        let id = numbers.object();

        // The comments of the file (or the set) that go along, in the order of `/Annots`.
        let by_place: HashMap<usize, AnnotKey> = self
            .entries
            .iter()
            .filter(|(_, e)| e.page == source)
            .filter_map(|(&key, e)| Some((e.slot.as_ref()?.index, key)))
            .collect();
        let mut carried: Vec<Carried> = Vec::new();
        for (place, object) in original.annots.iter().enumerate() {
            let Some(found) = self
                .page_object(source, object)
                .and_then(|o| o.as_dict().ok())
            else {
                continue;
            };
            let kind = found.get(b"Subtype").ok().and_then(|o| o.as_name().ok());
            if kind.is_none_or(|kind| NOT_CARRIED.contains(&kind)) {
                continue;
            }
            let key = by_place.get(&place).copied();
            // A comment that was deleted does not come along.
            if key.is_some_and(|key| self.entries[&key].current.is_none()) {
                continue;
            }
            carried.push(Carried {
                old: object.as_reference().ok(),
                new: numbers.object(),
                dict: found.clone(),
                key,
                new_key: key.map(|_| numbers.key()),
            });
        }
        // Those made in this session, which the update writes.
        let made: Vec<AnnotKey> = self
            .entries
            .iter()
            .filter(|(_, e)| e.page == source && e.slot.is_none())
            .filter(|(_, e)| {
                e.current.as_ref().is_some_and(|a| {
                    !matches!(
                        a,
                        Annot::Link(_) | Annot::Field(_) | Annot::EmptySignature(_)
                    )
                })
            })
            .map(|(&key, _)| key)
            .collect();
        let mut new_keys: HashMap<AnnotKey, AnnotKey> = carried
            .iter()
            .filter_map(|c| Some((c.key?, c.new_key?)))
            .collect();
        for &key in &made {
            new_keys.insert(key, numbers.key());
        }
        let new_objects: HashMap<ObjectId, ObjectId> = carried
            .iter()
            .filter_map(|c| Some((c.old?, c.new)))
            .collect();

        let mut objects = BTreeMap::new();
        let mut entries = Vec::new();
        let mut list = Vec::new();
        for (place, c) in carried.into_iter().enumerate() {
            let mut annot = c.dict;
            // What refers to the page, or to objects of it, is the original's.
            for key in ANNOTATION_ONLY_HERE {
                annot.remove(key);
            }
            // A reply goes to the copy of its comment, or becomes a comment of its own.
            let parent = annot
                .get(b"IRT")
                .ok()
                .and_then(|o| o.as_reference().ok())
                .and_then(|old| new_objects.get(&old).copied());
            match parent {
                Some(parent) => annot.set("IRT", parent),
                None => {
                    annot.remove(b"IRT");
                }
            }
            if annot.has(b"NM") {
                annot.set("NM", Object::string_literal(numbers.name(prefix)));
            }
            if let (Some(key), Some(new_key)) = (c.key, c.new_key) {
                let from = &self.entries[&key];
                let moved = |annot: &Option<Annot>| {
                    annot.clone().map(|mut a| {
                        a.set_page(slot);
                        a
                    })
                };
                let entry = Entry {
                    page: slot,
                    slot: Some(Slot {
                        index: place,
                        id: Some(c.new),
                        dict: annot.clone(),
                    }),
                    original: moved(&from.original),
                    current: moved(&from.current),
                    access: from.access,
                    meta: Meta {
                        parent: from.meta.parent.and_then(|p| new_keys.get(&p).copied()),
                        ..from.meta.clone()
                    },
                    name: from.name.clone(),
                    modified: from.modified.clone(),
                    turn: from.turn,
                    crop: from.crop,
                };
                entries.push((new_key, entry));
            }
            objects.insert(c.new, Object::Dictionary(annot));
            list.push(Object::Reference(c.new));
        }
        for key in made {
            let from = &self.entries[&key];
            let mut current = from.current.clone()?;
            current.set_page(slot);
            let entry = Entry {
                page: slot,
                slot: None,
                original: None,
                current: Some(current),
                access: from.access,
                meta: Meta {
                    parent: from.meta.parent.and_then(|p| new_keys.get(&p).copied()),
                    ..from.meta.clone()
                },
                name: numbers.name(prefix),
                modified: from.modified.clone(),
                turn: from.turn,
                crop: from.crop,
            };
            entries.push((new_keys[&key], entry));
        }
        dict.remove(b"Annots");
        if !list.is_empty() {
            dict.set("Annots", list.clone());
        }
        Some(Copied {
            page: Page {
                id,
                geometry: original.geometry,
                media: original.media,
                annots: list,
                array: None,
                viewports: original.viewports.clone(),
            },
            dict,
            entries,
            objects,
        })
    }
}
