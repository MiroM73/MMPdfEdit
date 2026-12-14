//! Links in the edit session (#96): reading a `/Link` annotation of the file into a
//! [`LinkAnnot`], and writing a new or changed one. The destinations are read by the reader of the
//! outline (`outline_io::resolve_dest`), so explicit, named and numbered destinations all work.

use std::collections::HashMap;

use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat, dictionary};

use super::info::decode_text;
use super::outline_io::{resolve_dest, view_objects};
use super::write::{rect_array, start, utf16};
use super::{EditSession, Entry, PageId, PageRef};
use crate::pdf::annot::{Access, Annot, LinkAnnot, LinkDest, PageGeometry};
use crate::pdf::edit_parse::{self as parse, HIDDEN, LOCKED, NO_VIEW, READ_ONLY};

/// The target of a link of the file.
fn target(
    doc: &Document,
    dict: &Dictionary,
    slot_of: &HashMap<ObjectId, PageId>,
    pages: usize,
) -> LinkDest {
    let page = |dest: &Object| {
        resolve_dest(doc, dest, slot_of, pages)
            .map_or(LinkDest::Kept, |(slot, view)| LinkDest::Page { slot, view })
    };
    if let Ok(dest) = dict.get(b"Dest") {
        return page(dest);
    }
    let Some(action) = parse::get(doc, dict, b"A").and_then(|a| a.as_dict().ok()) else {
        return LinkDest::Kept;
    };
    let string = |o: Option<&Object>| match o {
        Some(Object::String(bytes, _)) => Some(decode_text(bytes)),
        _ => None,
    };
    match parse::get(doc, action, b"S").and_then(|s| s.as_name().ok()) {
        Some(b"GoTo") => action.get(b"D").map_or(LinkDest::Kept, page),
        Some(b"URI") => match parse::get(doc, action, b"URI") {
            // A URI is 7-bit ASCII; anything else is taken byte by byte.
            Some(Object::String(bytes, _)) => {
                LinkDest::Uri(bytes.iter().map(|&b| char::from(b)).collect())
            }
            _ => LinkDest::Kept,
        },
        Some(b"GoToR") => {
            let file = parse::get(doc, action, b"F");
            let path = match file {
                Some(Object::Dictionary(spec)) => string(parse::get(doc, spec, b"UF"))
                    .or_else(|| string(parse::get(doc, spec, b"F"))),
                other => string(other),
            };
            path.map_or(LinkDest::Kept, LinkDest::File)
        }
        _ => LinkDest::Kept,
    }
}

/// A `/Link` of the file as an annotation of the session; `None` for a hidden one or one without
/// a rectangle. Links marked with `/QuadPoints` can only be deleted (moving them would leave the
/// quads behind).
pub(super) fn read_link(
    doc: &Document,
    dict: &Dictionary,
    slot: usize,
    geometry: PageGeometry,
    slot_of: &HashMap<ObjectId, PageId>,
    pages: usize,
) -> Option<(Annot, Access)> {
    let flags = parse::get(doc, dict, b"F")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    if flags & (HIDDEN | NO_VIEW) != 0 {
        return None;
    }
    let rect = parse::rectangle(doc, dict.get(b"Rect").ok()?)?;
    let link = LinkAnnot {
        page: slot,
        rect: geometry.rect_to_view(rect),
        target: target(doc, dict, slot_of, pages),
    };
    let access = if flags & (READ_ONLY | LOCKED) != 0 {
        Access::View
    } else if dict.has(b"QuadPoints") {
        Access::Delete
    } else {
        Access::Full
    };
    Some((Annot::Link(link), access))
}

/// A file name as a file specification: a plain string for ASCII, else a dictionary with the
/// Unicode name (`/UF`).
fn file_spec(path: &str) -> Object {
    if path.is_ascii() {
        Object::String(path.as_bytes().to_vec(), StringFormat::Literal)
    } else {
        let ascii: String = path
            .chars()
            .map(|c| if c.is_ascii() { c } else { '_' })
            .collect();
        Object::Dictionary(dictionary! {
            "Type" => "Filespec",
            "F" => Object::String(ascii.into_bytes(), StringFormat::Literal),
            "UF" => utf16(path),
        })
    }
}

impl EditSession {
    /// The dictionary of a new or changed link. What the file had and was not changed stays: an
    /// unchanged target keeps its own `/Dest` or `/A` (a named destination stays named).
    pub(super) fn link_dictionary(
        &self,
        entry: &Entry,
        link: &LinkAnnot,
        page: &PageRef,
    ) -> Dictionary {
        let mut d = start(entry, page);
        let was = match &entry.original {
            Some(Annot::Link(was)) => Some(was),
            _ => None,
        };
        d.set("Type", "Annot");
        d.set("Subtype", "Link");
        if was.is_none_or(|w| w.rect != link.rect) {
            d.set("Rect", rect_array(page.geometry.rect_to_user(link.rect)));
            d.remove(b"QuadPoints");
        }
        // Without it a reader may draw its default black frame.
        if !d.has(b"Border") && !d.has(b"BS") {
            d.set("Border", vec![0.into(), 0.into(), 0.into()]);
        }
        if was.is_some_and(|w| w.target == link.target) {
            return d;
        }
        match &link.target {
            LinkDest::Page { slot, view } => {
                d.remove(b"A");
                match self.slot_shown(*slot) {
                    Some(shown) => {
                        let mut dest = vec![Object::Reference(self.pages[shown].id)];
                        dest.extend(view_objects(view));
                        d.set("Dest", dest);
                    }
                    None => {
                        d.remove(b"Dest");
                    }
                }
            }
            LinkDest::Uri(uri) => {
                d.remove(b"Dest");
                d.set(
                    "A",
                    dictionary! {
                        "S" => "URI",
                        "URI" => Object::String(uri.as_bytes().to_vec(), StringFormat::Literal),
                    },
                );
            }
            LinkDest::File(path) => {
                d.remove(b"Dest");
                d.set(
                    "A",
                    dictionary! {
                        "S" => "GoToR",
                        "F" => file_spec(path),
                        "D" => vec![0.into(), "Fit".into()],
                    },
                );
            }
            // `apply` settles a place; a kept action stays as the file has it.
            LinkDest::At { .. } | LinkDest::Kept => {}
        }
        d
    }
}
