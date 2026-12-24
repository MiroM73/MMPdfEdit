//! Whether the program can read all a calculation reads (#78). A name in `AFSimple_Calculate` means
//! a field, or every field below a node; a field the program does not list (hidden, without a
//! widget, on no page, of an unreadable kind) or whose value it cannot read would be left out of the
//! result without a word, so such a calculation is not run. The scan of a document and the notice
//! about scripts ask here, and so give the same answer.
//!
//! Pure: `lopdf` objects in, plain data out.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::pdf::annot::Annot;
use crate::pdf::edit_parse::{self as parse, get, number, text};
use crate::pdf::form;
use crate::pdf::form_script::Calculation;

/// How deep the field tree is followed.
const MAX_DEPTH: usize = 32;

/// The names a calculation may ask for: those of fields and of the nodes above them.
#[derive(Debug, Default)]
pub struct Sources {
    /// At least one field of this name, or below it, is listed.
    found: HashSet<String>,
    /// One of them is not listed, or its value cannot be read.
    unread: HashSet<String>,
}

/// Adds `name` and the names of the nodes above it.
fn with_parents(set: &mut HashSet<String>, name: &str) {
    for (at, _) in name.match_indices('.') {
        set.insert(name[..at].to_owned());
    }
    set.insert(name.to_owned());
}

impl Sources {
    /// Reads the pages and the field tree; linear in their size.
    pub fn read(doc: &Document) -> Self {
        let mut sources = Self::default();
        let listed = sources.pages(doc);
        let fields = form::acro_form(doc)
            .and_then(|acro| get(doc, acro, b"Fields"))
            .and_then(|o| o.as_array().ok());
        let mut seen = HashSet::new();
        for field in fields.into_iter().flatten() {
            sources.node(doc, field, "", None, 0, 0, &listed, &mut seen);
        }
        sources
    }

    /// Whether every name of the calculation finds a field and nothing it means is left out.
    pub fn complete(&self, calculation: &Calculation) -> bool {
        calculation
            .fields
            .iter()
            .all(|name| self.found.contains(name) && !self.unread.contains(name))
    }

    /// The fields the program lists, by their full names: as the scan of the pages takes them.
    fn pages(&mut self, doc: &Document) -> HashSet<String> {
        let mut listed = HashSet::new();
        for (page, id) in doc.get_pages().into_values().enumerate() {
            let Ok(dict) = doc.get_dictionary(id) else {
                continue;
            };
            let geometry = parse::page_geometry(doc, dict);
            let annots = dict
                .get(b"Annots")
                .ok()
                .and_then(|o| parse::resolve(doc, o))
                .and_then(|o| o.as_array().ok());
            for item in annots.into_iter().flatten() {
                let Some(dict) = parse::resolve(doc, item).and_then(|o| o.as_dict().ok()) else {
                    continue;
                };
                if dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Widget") {
                    continue;
                }
                let id = item.as_reference().ok();
                let Some((Annot::Field(field), _)) = form::widget(doc, dict, id, 0, page, geometry)
                else {
                    continue;
                };
                with_parents(&mut self.found, &field.name);
                if field.design.foreign_value {
                    with_parents(&mut self.unread, &field.name);
                }
                listed.insert(field.name);
            }
        }
        listed
    }

    /// A node of the field tree: a field without a widget the program lists is unread.
    #[allow(clippy::too_many_arguments)]
    fn node(
        &mut self,
        doc: &Document,
        object: &Object,
        above: &str,
        kind: Option<&[u8]>,
        flags: i64,
        depth: usize,
        listed: &HashSet<String>,
        seen: &mut HashSet<ObjectId>,
    ) {
        if let Ok(id) = object.as_reference()
            && !seen.insert(id)
        {
            return;
        }
        let Some(dict) = parse::resolve(doc, object).and_then(|o| o.as_dict().ok()) else {
            return;
        };
        let part = text(doc, dict, b"T").filter(|part| !part.is_empty());
        let name = match part {
            Some(part) if above.is_empty() => part,
            Some(part) => format!("{above}.{part}"),
            None => above.to_owned(),
        };
        let kind = get(doc, dict, b"FT")
            .and_then(|o| o.as_name().ok())
            .or(kind);
        let flags = get(doc, dict, b"Ff")
            .and_then(|o| number(doc, o))
            .map_or(flags, |v| v as i64);
        let children: Vec<&Object> = get(doc, dict, b"Kids")
            .and_then(|o| o.as_array().ok())
            .into_iter()
            .flatten()
            .filter(|kid| is_field(doc, kid))
            .collect();
        if children.is_empty() {
            // A push button and a signature have no number to leave out.
            let no_value =
                kind == Some(b"Sig") || (kind == Some(b"Btn") && flags & form::PUSH_BUTTON != 0);
            if !no_value && !listed.contains(&name) {
                with_parents(&mut self.unread, &name);
            }
        } else if depth >= MAX_DEPTH {
            with_parents(&mut self.unread, &name);
        } else {
            for kid in children {
                self.node(doc, kid, &name, kind, flags, depth + 1, listed, seen);
            }
        }
    }
}

/// Whether a kid of a node is a field of its own (it has a name), not only a widget of the node.
fn is_field(doc: &Document, kid: &Object) -> bool {
    parse::resolve(doc, kid)
        .and_then(|o| o.as_dict().ok())
        .is_some_and(|d: &Dictionary| d.has(b"T"))
}
