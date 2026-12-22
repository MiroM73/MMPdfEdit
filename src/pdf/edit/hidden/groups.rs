//! The list of layers (`/OCProperties`) without the ones that are gone (#184). It is written again as
//! one object: its lists may be anywhere in the file, and names of layers are in them.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::layers::properties;
use crate::pdf::edit_parse::resolve;

const MAX_DEPTH: usize = 64;
const MAX_ITEMS: usize = 1_000_000;

struct Prune<'a> {
    doc: &'a Document,
    gone: &'a HashSet<ObjectId>,
    left: usize,
}

/// Takes the groups `gone` out of the document's list. `false`: the list cannot be written again.
pub fn remove(doc: &mut Document, gone: &HashSet<ObjectId>) -> bool {
    let Some(all) = properties(doc) else {
        return true;
    };
    let mut prune = Prune {
        doc,
        gone,
        left: MAX_ITEMS,
    };
    let Some(new) = prune.properties(all) else {
        return false;
    };
    let any = new
        .get(b"OCGs")
        .and_then(Object::as_array)
        .is_ok_and(|list| !list.is_empty());
    let Ok(catalog) = doc.catalog_mut() else {
        return false;
    };
    if any {
        catalog.set("OCProperties", new);
    } else {
        catalog.remove(b"OCProperties");
        if catalog.get(b"PageMode").and_then(Object::as_name).ok() == Some(b"UseOC") {
            catalog.set("PageMode", "UseNone");
        }
    }
    true
}

impl Prune<'_> {
    fn is_gone(&self, object: &Object) -> bool {
        matches!(object, Object::Reference(id) if self.gone.contains(id))
    }

    fn properties(&mut self, all: &Dictionary) -> Option<Dictionary> {
        let mut new = all.clone();
        for (key, value) in all {
            match &key[..] {
                b"OCGs" => self.set_list(&mut new, key, value)?,
                b"D" => {
                    if let Some(Object::Dictionary(config)) = resolve(self.doc, value) {
                        new.set(key.clone(), self.config(config)?);
                    }
                }
                b"Configs" => {
                    if let Some(Object::Array(list)) = resolve(self.doc, value) {
                        let mut configs = Vec::new();
                        for config in list {
                            configs.push(match resolve(self.doc, config) {
                                Some(Object::Dictionary(config)) => self.config(config)?.into(),
                                _ => Object::Null,
                            });
                        }
                        new.set(key.clone(), configs);
                    }
                }
                _ => {}
            }
        }
        Some(new)
    }

    fn config(&mut self, config: &Dictionary) -> Option<Dictionary> {
        let mut new = config.clone();
        for (key, value) in config {
            match &key[..] {
                b"ON" | b"OFF" | b"Locked" => self.set_list(&mut new, key, value)?,
                b"Order" => match resolve(self.doc, value) {
                    Some(Object::Array(list)) => new.set("Order", self.order(list, 0)?),
                    _ => {
                        new.remove(b"Order");
                    }
                },
                b"RBGroups" => {
                    let mut groups: Vec<Object> = Vec::new();
                    if let Some(Object::Array(list)) = resolve(self.doc, value) {
                        for group in list {
                            if let Some(Object::Array(group)) = resolve(self.doc, group) {
                                let group = self.list(group)?;
                                if !group.is_empty() {
                                    groups.push(group.into());
                                }
                            }
                        }
                    }
                    if groups.is_empty() {
                        new.remove(b"RBGroups");
                    } else {
                        new.set("RBGroups", groups);
                    }
                }
                b"AS" => {
                    let mut entries: Vec<Object> = Vec::new();
                    if let Some(Object::Array(list)) = resolve(self.doc, value) {
                        for entry in list {
                            let Some(Object::Dictionary(entry)) = resolve(self.doc, entry) else {
                                continue;
                            };
                            let mut kept = entry.clone();
                            if let Ok(groups) = entry.get(b"OCGs") {
                                self.set_list(&mut kept, b"OCGs", groups)?;
                            }
                            if kept.has(b"OCGs") {
                                entries.push(kept.into());
                            }
                        }
                    }
                    if entries.is_empty() {
                        new.remove(b"AS");
                    } else {
                        new.set("AS", entries);
                    }
                }
                _ => {}
            }
        }
        Some(new)
    }

    /// Sets a list of groups without those that are gone; an empty one is left out.
    fn set_list(&mut self, dict: &mut Dictionary, key: &[u8], value: &Object) -> Option<()> {
        let Some(Object::Array(list)) = resolve(self.doc, value) else {
            return Some(());
        };
        let kept = self.list(list)?;
        if kept.is_empty() && key != b"OCGs" {
            dict.remove(key);
        } else {
            dict.set(key.to_vec(), kept);
        }
        // An entry of `/AS` for no group at all does nothing.
        if key == b"OCGs" && dict.has(b"Event") {
            let empty = dict.get(b"OCGs").and_then(Object::as_array);
            if empty.is_ok_and(Vec::is_empty) {
                dict.remove(b"OCGs");
            }
        }
        Some(())
    }

    fn list(&mut self, list: &[Object]) -> Option<Vec<Object>> {
        self.left = self.left.checked_sub(list.len())?;
        Some(list.iter().filter(|o| !self.is_gone(o)).cloned().collect())
    }

    /// The tree of the layers pane. A list after a group is what is below it, one that starts with
    /// a text has that as its heading.
    fn order(&mut self, list: &[Object], depth: usize) -> Option<Vec<Object>> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.left = self.left.checked_sub(list.len() + 1)?;
        let mut kept: Vec<Object> = Vec::new();
        let mut below_gone = false;
        for item in list {
            if self.is_gone(item) {
                below_gone = true;
                continue;
            }
            if let Some(Object::Array(inner)) = resolve(self.doc, item) {
                let headed = matches!(
                    inner.first().and_then(|o| resolve(self.doc, o)),
                    Some(Object::String(..))
                );
                let inner = self.order(inner, depth + 1)?;
                // Its parent is gone: the ones below take its place.
                if below_gone && !headed {
                    kept.extend(inner);
                } else if inner.len() > usize::from(headed) {
                    kept.push(inner.into());
                }
            } else {
                kept.push(item.clone());
            }
            below_gone = false;
        }
        Some(kept)
    }
}

/// The groups in the lists of the actions that switch layers.
pub fn leave_actions(object: &mut Object, gone: &HashSet<ObjectId>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let dict = match object {
        Object::Array(list) => {
            for item in list {
                leave_actions(item, gone, depth + 1);
            }
            return;
        }
        Object::Dictionary(dict) => dict,
        Object::Stream(stream) => &mut stream.dict,
        _ => return,
    };
    let switches = dict.get(b"S").and_then(Object::as_name).ok() == Some(b"SetOCGState");
    if switches && let Ok(Object::Array(list)) = dict.get_mut(b"State") {
        list.retain(|o| !matches!(o, Object::Reference(id) if gone.contains(id)));
    }
    for (_, value) in dict.iter_mut() {
        leave_actions(value, gone, depth + 1);
    }
}
