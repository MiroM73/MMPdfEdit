//! Walking the annotations of a file. This is the **only** place that numbers them, so whoever
//! reads a file gets the same keys for the same annotations.

use std::collections::{BTreeMap, HashMap};

use lopdf::{Document, Object, ObjectId};

use super::{AnnotKey, EditError, Entry, Meta, Page, Slot};
use crate::pdf::annot::{Access, Annot, EmptySignature, PageGeometry};
use crate::pdf::edit_parse as parse;
use crate::pdf::field_lock::DocumentLocks;
use crate::pdf::form;
use crate::pdf::form_sources::Sources;
use crate::pdf::signature_diff::Source;

/// How many replies to replies are followed; more is a damaged file (or a cycle).
const MAX_REPLY_DEPTH: usize = 64;

/// Numbers annotations page by page. A file is walked by [`scan`]; the pages that come with an
/// insertion (#72) by [`Scanner::page`] again, so every annotation is numbered by this code only.
pub(super) struct Scanner {
    entries: BTreeMap<AnnotKey, Entry>,
    /// For `/IRT`, which names the object of the annotation replied to.
    keys: HashMap<ObjectId, AnnotKey>,
    replies: Vec<(AnnotKey, ObjectId)>,
    pub(super) next_key: AnnotKey,
    /// The links of the file (#96), numbered after every other annotation once all pages are
    /// known (their destinations name pages); `None`: links get no key (inserted pages).
    links: Option<Vec<PendingLink>>,
}

/// A link waiting for its key: page slot, place in `/Annots`, object, dictionary, page geometry.
struct PendingLink {
    slot: usize,
    at: usize,
    id: Option<ObjectId>,
    dict: lopdf::Dictionary,
    geometry: PageGeometry,
}

impl Scanner {
    pub(super) fn new(next_key: AnnotKey) -> Self {
        Self {
            entries: BTreeMap::new(),
            keys: HashMap::new(),
            replies: Vec::new(),
            next_key,
            links: None,
        }
    }

    /// Numbers the annotations in `annots` (the `/Annots` of the page `slot`). `ordered`: the page
    /// says its widgets are tabbed in the order of the array (`/Tabs /W` or `/A`), so a field
    /// gets its place in it (#122).
    pub(super) fn page(
        &mut self,
        doc: &Document,
        slot: usize,
        geometry: PageGeometry,
        annots: &[Object],
        ordered: bool,
    ) {
        // Widgets seen so far, also those that are not listed (hidden, signatures).
        let mut widgets = 0u32;
        for (at, object) in annots.iter().enumerate() {
            let Some(dict) = parse::resolve(doc, object).and_then(|o| o.as_dict().ok()) else {
                continue;
            };
            let object_id = object.as_reference().ok();
            if let Some(links) = self.links.as_mut()
                && dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(&b"Link"[..])
            {
                links.push(PendingLink {
                    slot,
                    at,
                    id: object_id,
                    dict: dict.clone(),
                    geometry,
                });
                continue;
            }
            let is_widget =
                dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(&b"Widget"[..]);
            let parsed = if is_widget {
                // A widget written directly into `/Annots` has no object to name its field by.
                let fallback = (1 << 40) | ((slot as u64) << 20) | at as u64;
                let tab = ordered.then_some(widgets);
                widgets += 1;
                form::widget(doc, dict, object_id, fallback, slot, geometry).map(
                    |(mut annot, access)| {
                        if let Annot::Field(field) = &mut annot {
                            field.tab = tab;
                        }
                        parse::Parsed { annot, access }
                    },
                )
            } else {
                parse::annotation(doc, dict, slot, geometry)
            };
            let Some(parsed) = parsed else {
                continue;
            };
            let key = self.next_key;
            if let Some(object_id) = object_id {
                self.keys.insert(object_id, key);
            }
            if let Ok(parent) = dict.get(b"IRT").and_then(|o| o.as_reference()) {
                self.replies.push((key, parent));
            }
            let (author, modified) = parse::author_and_date(doc, dict);
            self.entries.insert(
                key,
                Entry {
                    page: slot,
                    slot: Some(Slot {
                        index: at,
                        id: object_id,
                        dict: dict.clone(),
                    }),
                    original: Some(parsed.annot.clone()),
                    current: Some(parsed.annot),
                    access: parsed.access,
                    meta: Meta {
                        author,
                        modified,
                        parent: None,
                        subject: String::new(),
                    },
                    name: String::new(),
                    modified: String::new(),
                    turn: 0,
                    crop: None,
                },
            );
            self.next_key += 1;
        }
    }

    /// Numbers the links collected by [`Self::page`] (#96), after all other annotations, so the
    /// keys of comments and fields are those they always had.
    fn number_links(&mut self, doc: &Document, slot_of: &HashMap<ObjectId, usize>, pages: usize) {
        for link in self.links.take().unwrap_or_default() {
            let Some((annot, access)) =
                super::links::read_link(doc, &link.dict, link.slot, link.geometry, slot_of, pages)
            else {
                continue;
            };
            let key = self.next_key;
            self.next_key += 1;
            self.entries.insert(
                key,
                Entry {
                    page: link.slot,
                    slot: Some(Slot {
                        index: link.at,
                        id: link.id,
                        dict: link.dict,
                    }),
                    original: Some(annot.clone()),
                    current: Some(annot),
                    access,
                    meta: Meta::default(),
                    name: String::new(),
                    modified: String::new(),
                    turn: 0,
                    crop: None,
                },
            );
        }
    }

    /// Numbers the empty signature fields that may be taken out (#187), after the links, so the
    /// keys of everything else are those they always had.
    fn number_signatures(&mut self, found: Vec<super::sigfield::Found>) {
        for field in found {
            let key = self.next_key;
            self.next_key += 1;
            let annot = Annot::EmptySignature(EmptySignature {
                page: field.slot,
                rect: field.rect,
                name: field.name,
                id: field.id,
            });
            self.entries.insert(
                key,
                Entry {
                    page: field.slot,
                    slot: Some(Slot {
                        index: field.index,
                        id: Some(field.id),
                        dict: field.dict,
                    }),
                    original: Some(annot.clone()),
                    current: Some(annot),
                    access: Access::Delete,
                    meta: Meta::default(),
                    name: String::new(),
                    modified: String::new(),
                    turn: 0,
                    crop: None,
                },
            );
        }
    }

    /// Links the replies to their parents; the entries.
    pub(super) fn finish(mut self) -> BTreeMap<AnnotKey, Entry> {
        let parents: HashMap<AnnotKey, AnnotKey> = self
            .replies
            .into_iter()
            .filter_map(|(key, parent)| Some((key, *self.keys.get(&parent)?)))
            .collect();
        for &key in parents.keys() {
            // Only a chain that ends is kept.
            let mut at = key;
            let ends = (0..MAX_REPLY_DEPTH).any(|_| match parents.get(&at) {
                Some(&next) => {
                    at = next;
                    false
                }
                None => true,
            });
            if ends && let Some(entry) = self.entries.get_mut(&key) {
                entry.meta.parent = parents.get(&key).copied();
            }
        }
        self.entries
    }
}

/// The pages of `doc`, which was read from `bytes`, and the annotations that get a key.
pub(super) fn scan(
    doc: &Document,
    bytes: &[u8],
) -> Result<(Vec<Page>, BTreeMap<AnnotKey, Entry>), EditError> {
    let mut pages = Vec::new();
    let mut scanner = Scanner::new(1);
    scanner.links = Some(Vec::new());
    for (index, id) in doc.get_pages().into_values().enumerate() {
        let dict = doc
            .get_dictionary(id)
            .map_err(|e| EditError::Unreadable(e.to_string()))?;
        let geometry = parse::page_geometry(doc, dict);
        let array = dict.get(b"Annots").ok().and_then(|o| o.as_reference().ok());
        let annots = dict
            .get(b"Annots")
            .ok()
            .and_then(|o| parse::resolve(doc, o))
            .and_then(|o| o.as_array().ok())
            .cloned()
            .unwrap_or_default();
        scanner.page(doc, index, geometry, &annots, ordered_tabs(doc, dict));
        pages.push(Page {
            id,
            geometry,
            media: parse::media_box(doc, dict),
            annots,
            array,
            viewports: crate::pdf::measure::user_viewports(doc, dict),
        });
    }
    let slot_of: HashMap<ObjectId, usize> = pages
        .iter()
        .enumerate()
        .map(|(slot, p)| (p.id, slot))
        .collect();
    scanner.number_links(doc, &slot_of, pages.len());
    let source = Source::new(doc, bytes);
    scanner.number_signatures(super::sigfield::find(&source, &pages));
    let mut entries = scanner.finish();
    lock_fields(&source, &mut entries);
    order_fields(doc, &mut entries);
    Ok((pages, entries))
}

/// Marks the fields that the signatures of the file lock (#188): they can only be looked at. A
/// document without a form field is not searched.
fn lock_fields(source: &Source, entries: &mut BTreeMap<AnnotKey, Entry>) {
    if !entries
        .values()
        .any(|e| matches!(e.original, Some(Annot::Field(_))))
    {
        return;
    }
    let locks = DocumentLocks::read_from(source);
    for entry in entries.values_mut() {
        let Some(slot) = &entry.slot else {
            continue;
        };
        let Some(Annot::Field(field)) = &mut entry.original else {
            continue;
        };
        if let Some(blocked) = locks.field(slot.id, &slot.dict) {
            std::sync::Arc::make_mut(&mut field.design).locked = Some(blocked);
            entry.access = field.access();
            entry.current.clone_from(&entry.original);
        }
    }
}

/// Tells the fields with a calculation their place in the calculation order (#78).
fn order_fields(doc: &Document, entries: &mut BTreeMap<AnnotKey, Entry>) {
    // Read once for the document, and only when a field has a script.
    let mut order = None;
    let mut sources = None;
    for entry in entries.values_mut() {
        let Some(slot) = &entry.slot else {
            continue;
        };
        let Some(Annot::Field(field)) = &mut entry.original else {
            continue;
        };
        if field.design.scripts.is_none() {
            continue;
        }
        let order = order.get_or_insert_with(|| crate::pdf::form_script::order_map(doc));
        let node = crate::pdf::form::parent_node(&slot.dict).or(slot.id);
        let Some(&at) = node.and_then(|id| order.get(&id)) else {
            continue;
        };
        let design = std::sync::Arc::make_mut(&mut field.design);
        if let Some(scripts) = &mut design.scripts {
            let scripts = std::sync::Arc::make_mut(scripts);
            scripts.order = Some(at);
            if let Some(calculation) = scripts.calculate.known() {
                let sources = sources.get_or_insert_with(|| Sources::read(doc));
                scripts.unread_sources = !sources.complete(calculation);
            }
        }
        entry.current.clone_from(&entry.original);
    }
}

/// Whether the page tabs through its widgets in the order of `/Annots` (`/Tabs /W` or `/A`, #122).
pub(super) fn ordered_tabs(doc: &Document, page: &lopdf::Dictionary) -> bool {
    parse::get(doc, page, b"Tabs")
        .and_then(|o| o.as_name().ok())
        .is_some_and(|name| matches!(name, b"W" | b"A"))
}

impl super::EditSession {
    /// The viewports with a scale the pages have (#125), by page slot, in view points of the pages
    /// as they are shown now (turned and cropped by the session).
    pub fn viewports(
        &self,
    ) -> std::collections::BTreeMap<super::PageId, Vec<crate::pdf::measure::Viewport>> {
        self.state
            .order
            .iter()
            .filter(|&&slot| !self.pages[slot].viewports.is_empty())
            .map(|&slot| {
                let geometry = self.shown_geometry(slot);
                let shown = self.pages[slot]
                    .viewports
                    .iter()
                    .map(|v| v.in_view(geometry))
                    .collect();
                (slot, shown)
            })
            .collect()
    }
}
