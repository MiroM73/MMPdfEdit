//! Comments of an XFDF file into the session (#102): each is read by the code that reads the
//! annotations of a file and added like a new one, all as one change. A comment whose name the
//! document has already is left out, so importing a file twice changes nothing.

use std::collections::HashMap;
use std::sync::Arc;

use lopdf::Document;

use super::{AnnotKey, Applied, EditError, EditSession};
use crate::pdf::annot::{Access, Annot, PageGeometry, Rotation};
use crate::pdf::attach::{AttachedFile, Attachment, Icon};
use crate::pdf::edit_parse as parse;
use crate::pdf::stamp::{Stamp, StampLook};
use crate::pdf::stamp_ap;
use crate::pdf::xfdf::{self, Item, ItemData};

/// What an import did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub added: usize,
    /// Present already.
    pub present: usize,
    /// Of a kind the program cannot make (stamps, files, polygons …), or broken.
    pub unsupported: usize,
}

/// The comments of the file `bytes`, for an export or a summary.
pub fn comments_of(bytes: &[u8], password: Option<&str>) -> Result<Vec<Item>, EditError> {
    let (doc, _) = super::read_document(bytes, password)?;
    Ok(xfdf::collect(&doc))
}

/// [`comments_of`] with the pictures, appearances and files of stamps and attachments, for an XFDF
/// export (#135); the count is that of the comments whose data is left out (too large or too
/// complex).
pub fn comments_with_data(
    bytes: &[u8],
    password: Option<&str>,
) -> Result<(Vec<Item>, usize), EditError> {
    let (doc, _) = super::read_document(bytes, password)?;
    Ok(xfdf::collect_with_data(&doc))
}

/// A stamp or an attached file made of the data an item came with (#135); `None` when it is not
/// one that can be added (hidden, locked, of a kind that does not fit its data).
fn data_annot(
    doc: &Document,
    item: &Item,
    data: &ItemData,
    geometry: PageGeometry,
) -> Option<Annot> {
    let dict = &item.dict;
    let subtype = parse::get(doc, dict, b"Subtype")?.as_name().ok()?;
    let flags = parse::get(doc, dict, b"F")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    // What cannot be edited is no comment to add (as `parse::annotation` has it).
    let refused =
        parse::HIDDEN | parse::NO_VIEW | parse::READ_ONLY | parse::LOCKED | parse::LOCKED_CONTENTS;
    if flags & refused != 0 {
        return None;
    }
    let rect = parse::rectangle(doc, dict.get(b"Rect").ok()?)?;
    let comment = parse::unix_lines(&parse::text(doc, dict, b"Contents").unwrap_or_default());
    match (data, subtype) {
        (ItemData::File { name, bytes }, b"FileAttachment") => {
            let icon = parse::get(doc, dict, b"Name")
                .and_then(|o| o.as_name().ok())
                .map(Icon::from_name)
                .unwrap_or_default();
            let color = dict
                .get(b"C")
                .ok()
                .and_then(|o| parse::numbers(doc, o))
                .and_then(|v| parse::colour(&v))
                .unwrap_or(parse::YELLOW);
            Some(Annot::Attachment(Attachment {
                page: item.page,
                rect: parse::shown_at(geometry, rect, flags),
                icon,
                color,
                comment,
                file: AttachedFile::New {
                    name: name.clone(),
                    data: bytes.clone(),
                },
            }))
        }
        (ItemData::Image(_) | ItemData::Form(_), b"Stamp") => {
            // Where a turned page would draw it elsewhere than it is shown, it is not added.
            if flags & parse::NO_ROTATE != 0 && geometry.rotate != Rotation::default() {
                return None;
            }
            let shown = parse::shown_at(geometry, rect, flags);
            let opacity = dict
                .get(b"CA")
                .ok()
                .and_then(|o| parse::number(doc, o))
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);
            let (look, angle, rect) = match data {
                ItemData::Form(form) => {
                    // A stamp of ours that was turned: the form inside, and the turn it had.
                    let (angle, unturned) = stamp_ap::read_turn(doc, dict, shown);
                    match form.inner().filter(|_| angle != 0.0) {
                        Some(inner) => (StampLook::Form(Arc::new(inner)), angle, unturned),
                        None => (StampLook::Form(form.clone()), 0.0, shown),
                    }
                }
                ItemData::Image(image) => (StampLook::Image(image.clone()), 0.0, shown),
                ItemData::File { .. } => return None,
            };
            Some(Annot::Stamp(Stamp {
                page: item.page,
                rect,
                opacity,
                comment,
                look,
                angle,
            }))
        }
        _ => None,
    }
}

/// The values of the form fields of the file `bytes`, for an export (#123).
pub fn form_data_of(
    bytes: &[u8],
    password: Option<&str>,
) -> Result<crate::pdf::formdata::FormData, EditError> {
    let (doc, _) = super::read_document(bytes, password)?;
    Ok(crate::pdf::formdata::collect(&doc))
}

/// [`form_data_of`] for the command line: a file whose permissions forbid copying is refused
/// (`Forbidden`), as the Export command of the window is disabled for it.
pub fn form_data_for_export(
    bytes: &[u8],
    password: Option<&str>,
) -> Result<crate::pdf::formdata::FormData, EditError> {
    let (doc, _) = super::read_document(bytes, password)?;
    if doc
        .encryption_state
        .as_ref()
        .is_some_and(|state| !state.permissions().contains(lopdf::Permissions::COPYABLE))
    {
        return Err(EditError::Forbidden);
    }
    Ok(crate::pdf::formdata::collect(&doc))
}

impl EditSession {
    /// The names of the comments that are there now.
    fn comment_names(&self) -> HashMap<String, AnnotKey> {
        let doc = &self.doc;
        self.entries
            .iter()
            .filter(|(_, entry)| entry.current.is_some())
            .map(|(&key, entry)| {
                let name = match &entry.slot {
                    Some(slot) if entry.name.is_empty() => xfdf::name_of(doc, slot.id, &slot.dict),
                    _ => entry.name.clone(),
                };
                (name, key)
            })
            .filter(|(name, _)| !name.is_empty())
            .collect()
    }

    /// Whether the document is protected but leaves a stream that names no crypt filter as it is.
    pub(super) fn streams_are_open_by_default(&self) -> bool {
        self.doc.encryption_state.as_ref().is_some_and(|state| {
            state.version() >= 4
                && crate::pdf::stream_filters::is_open(state, state.default_stream_filter())
        })
    }

    /// Adds the comments of `items`. Text boxes whose font the session does not have get
    /// `fallback`.
    pub fn import(&mut self, items: &[Item], fallback: &str) -> (Vec<Applied>, Imported) {
        let mut names = self.comment_names();
        let mut applied = Vec::new();
        let mut report = Imported::default();
        let mut waiting: Vec<&Item> = items.iter().collect();
        // A reply is added once the comment it replies to is there.
        loop {
            let before = waiting.len();
            let mut later = Vec::new();
            for item in waiting {
                if !item.name.is_empty() && names.contains_key(&item.name) {
                    report.present += 1;
                    continue;
                }
                let parent = match &item.reply_to {
                    Some(name) => match names.get(name) {
                        Some(&key) => Some(key),
                        None => {
                            later.push(item);
                            continue;
                        }
                    },
                    None => None,
                };
                match self.import_one(item, parent, fallback) {
                    Some(done) => {
                        if !item.name.is_empty() {
                            names.insert(item.name.clone(), done.key);
                        }
                        applied.push(done);
                        report.added += 1;
                    }
                    None => report.unsupported += 1,
                }
            }
            waiting = later;
            if waiting.is_empty() || waiting.len() == before {
                break;
            }
        }
        report.unsupported += waiting.len();
        (applied, report)
    }

    fn import_one(
        &mut self,
        item: &Item,
        parent: Option<AnnotKey>,
        fallback: &str,
    ) -> Option<Applied> {
        let slot = self.slot_at(item.page)?;
        let geometry = self.shown_geometry(slot);
        // A form that names a protection loses the name when it is added; where streams are
        // readable without one, it is not added.
        if let Some(ItemData::Form(form)) = &item.data
            && self.streams_are_open_by_default()
            && form.names_protection()
        {
            return None;
        }
        let annot = if let Some(data) = &item.data {
            data_annot(&self.doc, item, data, geometry)?
        } else {
            let parsed = parse::annotation(&self.doc, &item.dict, item.page, geometry)?;
            let mut annot = parsed.annot;
            match &mut annot {
                // What is only partly understood would be drawn differently from what was meant.
                _ if parsed.access != Access::Full => return None,
                Annot::Text(note) => {
                    if !self.fonts.contains_key(&note.font) {
                        fallback.clone_into(&mut note.font);
                    }
                }
                Annot::Note(note) => note.parent = parent,
                Annot::Markup(_) | Annot::Shape(_) => {}
                _ => return None,
            }
            annot
        };
        let done = self.apply(None, Some(annot)).ok()?;
        let doc = &self.doc;
        let (author, modified) = parse::author_and_date(doc, &item.dict);
        let entry = self.entries.get_mut(&done.key)?;
        entry.meta.author = author;
        if !modified.is_empty() {
            entry.modified = modified;
        }
        if !item.name.is_empty() {
            item.name.clone_into(&mut entry.name);
        }
        Some(done)
    }
}
