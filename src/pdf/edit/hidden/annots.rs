//! Annotations that belong to a hidden layer (#184): they go with their popup, and a widget goes with its
//! field when the field has no other one.

use std::collections::HashSet;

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

pub fn find(walker: &mut Walker, pages: &[ObjectId]) -> Gone {
    let doc = walker.doc;
    let mut gone = Gone::default();
    for &page in pages {
        for (id, annot) in of_page(doc, page) {
            match walker.sight_of(annot) {
                Sight::Shown => {}
                Sight::Unsure => walker.refuse(Reason::Layer, Some(page)),
                Sight::Hidden => {
                    if let Ok(value) = annot.get(b"OC") {
                        walker.blame(value);
                    }
                    gone.ids.extend(id);
                    if is(doc, annot, b"Widget") {
                        gone.widgets.extend(id);
                    }
                }
            }
        }
    }
    if gone.ids.is_empty() {
        return gone;
    }
    let mut popups: Vec<ObjectId> = Vec::new();
    for id in &gone.ids {
        let popup = doc.get_dictionary(*id).and_then(|d| d.get(b"Popup"));
        popups.extend(popup.and_then(Object::as_reference));
    }
    for (id, object) in &doc.objects {
        if let Ok(dict) = object.as_dict()
            && is(doc, dict, b"Popup")
            && let Ok(parent) = dict.get(b"Parent").and_then(Object::as_reference)
            && gone.ids.contains(&parent)
        {
            popups.push(*id);
        }
    }
    // What is named as a popup may be anything.
    let popups = popups.into_iter();
    let popups = popups.filter(|id| doc.get_dictionary(*id).is_ok_and(|d| is(doc, d, b"Popup")));
    gone.ids.extend(popups);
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
