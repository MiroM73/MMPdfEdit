//! Annotations that belong to a hidden layer (#184), themselves or by all they look like: they go with
//! their popup and the replies to them, and a widget goes with its field when the field has no other
//! one.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::Reason;
use super::layers::Sight;
use super::walk::Walker;
use crate::pdf::edit::redact::Removed;
use crate::pdf::edit::redact::annots::{self as redacted, Fields, empty_parents};
use crate::pdf::edit_parse::{get, resolve};

/// What goes.
#[derive(Default)]
pub struct Gone {
    /// The annotations, and the fields that have none left.
    pub ids: HashSet<ObjectId>,
    /// Those that are widgets.
    widgets: HashSet<ObjectId>,
}

/// The annotations of a page. Each is an object of its own (`redact/prepare.rs`).
pub fn of_page(doc: &Document, page: ObjectId) -> Vec<(Option<ObjectId>, &Dictionary)> {
    let list = doc.get_dictionary(page).ok();
    let list = list.and_then(|page| get(doc, page, b"Annots")?.as_array().ok());
    let list = list.into_iter().flatten();
    list.filter_map(|o| Some((o.as_reference().ok(), resolve(doc, o)?.as_dict().ok()?)))
        .collect()
}

fn is(doc: &Document, dict: &Dictionary, kind: &[u8]) -> bool {
    get(doc, dict, b"Subtype").and_then(|o| o.as_name().ok()) == Some(kind)
}

/// The layers of the normal appearance of an annotation, when nothing of it is shown: one stream,
/// or one for every state.
fn hidden_look<'a>(walker: &Walker<'a>, annot: &'a Dictionary) -> Option<Vec<&'a Object>> {
    let doc = walker.doc;
    let looks = get(doc, annot, b"AP")?.as_dict().ok()?;
    let streams: Vec<&Dictionary> = match get(doc, looks, b"N")? {
        Object::Stream(stream) => vec![&stream.dict],
        Object::Dictionary(states) => {
            let streams = states.iter().filter_map(|(_, o)| resolve(doc, o));
            let streams = streams.filter_map(|o| o.as_stream().ok());
            streams.map(|stream| &stream.dict).collect()
        }
        _ => return None,
    };
    let hidden = |dict: &&Dictionary| walker.sight_of(dict) == Sight::Hidden;
    let all = !streams.is_empty() && streams.iter().all(hidden);
    let layers = streams.into_iter().filter_map(|dict| dict.get(b"OC").ok());
    all.then(|| layers.collect())
}

/// Whether an annotation is seen on the page by an appearance of its own.
fn is_seen(doc: &Document, annot: &Dictionary) -> bool {
    /// `/F`: Hidden and NoView.
    const UNSEEN: i64 = 1 << 1 | 1 << 5;
    let flags = get(doc, annot, b"F").and_then(|o| o.as_i64().ok());
    let looks = get(doc, annot, b"AP").and_then(|o| o.as_dict().ok());
    flags.unwrap_or(0) & UNSEEN == 0 && looks.is_some_and(|looks| get(doc, looks, b"N").is_some())
}

pub fn find(walker: &mut Walker, pages: &[ObjectId]) -> Gone {
    let doc = walker.doc;
    let mut gone = Gone::default();
    for &page in pages {
        for (id, annot) in of_page(doc, page) {
            let layers = match walker.sight_of(annot) {
                Sight::Shown => hidden_look(walker, annot),
                Sight::Unsure => {
                    walker.refuse(Reason::Layer, Some(page));
                    None
                }
                Sight::Hidden => Some(annot.get(b"OC").into_iter().collect()),
            };
            let Some(layers) = layers else {
                continue;
            };
            walker.work(layers.len());
            layers.into_iter().for_each(|value| walker.blame(value));
            gone.ids.extend(id);
            if is(doc, annot, b"Widget") {
                gone.widgets.extend(id);
            }
        }
    }
    if gone.ids.is_empty() {
        return gone;
    }
    // What belongs to an annotation: its popup, and the replies to it with theirs.
    let mut belongs: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    // Only what is on a page as an annotation: any object may have a key `/IRT`.
    let mut on_pages: HashMap<ObjectId, (ObjectId, &Dictionary)> = HashMap::new();
    for &page in pages {
        for (id, annot) in of_page(doc, page) {
            on_pages.extend(id.map(|id| (id, (page, annot))));
        }
    }
    for (&id, &(_, dict)) in &on_pages {
        let parent = dict.get(b"Parent").ok().filter(|_| is(doc, dict, b"Popup"));
        for to in [dict.get(b"IRT").ok(), parent].into_iter().flatten() {
            if let Ok(to) = to.as_reference() {
                belongs.entry(to).or_default().push(id);
            }
        }
        // What is named as a popup may be anything.
        let popup = dict.get(b"Popup").and_then(Object::as_reference);
        if let Ok(popup) = popup
            && doc
                .get_dictionary(popup)
                .is_ok_and(|d| is(doc, d, b"Popup"))
        {
            belongs.entry(id).or_default().push(popup);
        }
    }
    let hidden = std::mem::take(&mut gone.ids);
    let mut waiting: Vec<ObjectId> = hidden.iter().copied().collect();
    while let Some(id) = waiting.pop() {
        if gone.ids.insert(id) {
            // The other part of one mark (`/RT /Group`: a caret and a line through the text) or a
            // reply with a look of its own would be missed on the page.
            if let Some(&(page, annot)) = on_pages.get(&id)
                && !hidden.contains(&id)
                && !is(doc, annot, b"Popup")
                && is_seen(doc, annot)
            {
                walker.refuse(Reason::Unusual, Some(page));
            }
            waiting.extend(belongs.remove(&id).unwrap_or_default());
        }
    }
    if !gone.widgets.is_empty() {
        let tree = Fields::read(doc);
        empty_parents(doc, &tree, &gone.widgets, &mut gone.ids);
    }
    gone
}

/// Takes them out of the pages and out of the form.
pub fn remove(doc: &mut Document, pages: &[ObjectId], gone: &Gone) {
    if !gone.widgets.is_empty() {
        // The XML form (XFA) repeats the values, so it goes too.
        let all = redacted::Gone {
            ids: gone.ids.clone(),
            removed: Removed {
                fields: gone.widgets.len(),
                ..Removed::default()
            },
        };
        redacted::remove(doc, pages, &all);
        return;
    }
    if gone.ids.is_empty() {
        return;
    }
    for &page in pages {
        let list = doc.get_dictionary(page).ok();
        let list = list.and_then(|page| get(doc, page, b"Annots")?.as_array().ok());
        let Some(list) = list else {
            continue;
        };
        let stays = |o: &&Object| o.as_reference().map_or(true, |id| !gone.ids.contains(&id));
        let kept: Vec<Object> = list.iter().filter(stays).cloned().collect();
        if kept.len() != list.len()
            && let Ok(page) = doc.get_dictionary_mut(page)
        {
            page.set("Annots", kept);
        }
    }
}
