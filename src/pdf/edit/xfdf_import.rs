//! Comments of an XFDF file into the session (#102): each is read by the code that reads the
//! annotations of a file and added like a new one, all as one change. A comment whose name the
//! document has already is left out, so importing a file twice changes nothing.

use std::collections::HashMap;

use super::{AnnotKey, Applied, EditError, EditSession};
use crate::pdf::annot::{Access, Annot};
use crate::pdf::edit_parse as parse;
use crate::pdf::xfdf::{self, Item};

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
        let doc = self.inc.get_prev_documents();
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
        let parsed = parse::annotation(
            self.inc.get_prev_documents(),
            &item.dict,
            item.page,
            self.shown_geometry(slot),
        )?;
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
        let done = self.apply(None, Some(annot)).ok()?;
        let doc = self.inc.get_prev_documents();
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
