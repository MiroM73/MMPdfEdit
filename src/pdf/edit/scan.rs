//! Walking the annotations of a file. This is the **only** place that numbers them, so whoever
//! reads a file gets the same keys for the same annotations.

use std::collections::{BTreeMap, HashMap};

use lopdf::{Document, ObjectId};

use super::{AnnotKey, EditError, Entry, Meta, Page, Slot};
use crate::pdf::edit_parse as parse;
use crate::pdf::form;

/// How many replies to replies are followed; more is a damaged file (or a cycle).
const MAX_REPLY_DEPTH: usize = 64;

/// The pages of `doc` and the annotations that get a key.
pub(super) fn scan(doc: &Document) -> Result<(Vec<Page>, BTreeMap<AnnotKey, Entry>), EditError> {
    let mut pages = Vec::new();
    let mut entries = BTreeMap::new();
    // For `/IRT`, which names the object of the annotation replied to.
    let mut keys: HashMap<ObjectId, AnnotKey> = HashMap::new();
    let mut replies = Vec::new();
    let mut next_key = 1;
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
        for (at, object) in annots.iter().enumerate() {
            let Some(dict) = parse::resolve(doc, object).and_then(|o| o.as_dict().ok()) else {
                continue;
            };
            let object_id = object.as_reference().ok();
            let is_widget =
                dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(&b"Widget"[..]);
            let parsed = if is_widget {
                // A widget written directly into `/Annots` has no object to name its field by.
                let fallback = (1 << 40) | ((index as u64) << 20) | at as u64;
                form::widget(doc, dict, object_id, fallback, index, geometry)
                    .map(|(annot, access)| parse::Parsed { annot, access })
            } else {
                parse::annotation(doc, dict, index, geometry)
            };
            let Some(parsed) = parsed else {
                continue;
            };
            if let Some(object_id) = object_id {
                keys.insert(object_id, next_key);
            }
            if let Ok(parent) = dict.get(b"IRT").and_then(|o| o.as_reference()) {
                replies.push((next_key, parent));
            }
            let (author, modified) = parse::author_and_date(doc, dict);
            entries.insert(
                next_key,
                Entry {
                    page: index,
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
                    },
                    name: String::new(),
                    modified: String::new(),
                    turn: 0,
                },
            );
            next_key += 1;
        }
        pages.push(Page {
            id,
            geometry,
            annots,
            array,
        });
    }
    let parents: HashMap<AnnotKey, AnnotKey> = replies
        .into_iter()
        .filter_map(|(key, parent)| Some((key, *keys.get(&parent)?)))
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
        if ends && let Some(entry) = entries.get_mut(&key) {
            entry.meta.parent = parents.get(&key).copied();
        }
    }
    Ok((pages, entries))
}
