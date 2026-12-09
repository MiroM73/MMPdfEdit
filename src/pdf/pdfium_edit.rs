//! The PDFium side of editing (#12). PDFium never changes a document: a document with an edit
//! session is opened from memory, as the file that was read followed by the update of the session.
//! Every change closes it and opens it again, and is checked: if PDFium sees other annotations than
//! the session expects, the change is taken back.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use pdfium_render::prelude::*;

use super::PdfiumBackend;
use crate::pdf::DocId;
use crate::pdf::annot::Annot;
use crate::pdf::edit::{
    EditError, EditInfo, EditOp, EditSession, Edited, Listing, Loaded, Snapshot,
};

/// The edit session of an open document.
pub(super) struct Editing {
    session: Box<EditSession>,
    /// The update the document is shown with.
    tail: Arc<Vec<u8>>,
    /// The pages that were compared with what PDFium sees of the file.
    checked: HashSet<usize>,
}

/// Two parts read as one file, without copying them together.
struct Composite {
    base: Arc<Vec<u8>>,
    tail: Arc<Vec<u8>>,
    position: u64,
}

/// A read fills the whole buffer, also across the end of the base: `pdfium-render` asks once for
/// the block PDFium wants and does not read the rest.
impl Read for Composite {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let at = usize::try_from(self.position).unwrap_or(usize::MAX / 2);
        let mut filled = 0;
        for (part, start) in [(&self.base, 0), (&self.tail, self.base.len())] {
            let from = (at + filled).checked_sub(start);
            let Some(rest) = from.and_then(|from| part.get(from..)) else {
                continue;
            };
            let length = rest.len().min(buffer.len() - filled);
            buffer[filled..filled + length].copy_from_slice(&rest[..length]);
            filled += length;
        }
        self.position += filled as u64;
        Ok(filled)
    }
}

impl Seek for Composite {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let end = (self.base.len() + self.tail.len()) as u64;
        let position = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(offset) => end.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or(std::io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

fn engine(e: PdfiumError) -> EditError {
    EditError::Engine(e.to_string())
}

fn annot_count(document: &PdfDocument, page: usize) -> Result<usize, EditError> {
    let index = i32::try_from(page).map_err(|_| EditError::NoSuchTarget)?;
    let page = document.pages().get(index).map_err(engine)?;
    Ok(page.annotations().len())
}

/// Whether PDFium shows `page` as the session reads it from the file.
fn check_page(document: &PdfDocument, session: &EditSession, page: usize) -> Result<(), EditError> {
    let index = i32::try_from(page).map_err(|_| EditError::NoSuchTarget)?;
    let (width, height) = session.view_size(page).ok_or(EditError::NoSuchTarget)?;
    let size = document.pages().page_size(index).map_err(engine)?;
    let same = (size.width().value - width).abs() < 0.5
        && (size.height().value - height).abs() < 0.5
        && annot_count(document, page)? == session.annot_count(page);
    if same {
        Ok(())
    } else {
        Err(EditError::Mismatch)
    }
}

impl PdfiumBackend {
    fn load_composite(
        &self,
        doc: DocId,
        base: Arc<Vec<u8>>,
        tail: Arc<Vec<u8>>,
    ) -> Result<PdfDocument<'static>, EditError> {
        let password = self.sources.get(&doc).and_then(|s| s.password.as_deref());
        let reader = Composite {
            base,
            tail,
            position: 0,
        };
        self.pdfium
            .load_pdf_from_reader(reader, password)
            .map_err(engine)
    }

    pub(super) fn install_session(
        &mut self,
        doc: DocId,
        loaded: Loaded,
    ) -> Result<EditInfo, EditError> {
        let info = |session: &EditSession, stamp| EditInfo {
            annots: session.annotations(),
            certified: session.certified(),
            stamp,
        };
        // Asked twice: the first session stays, it may have changes.
        if let Some(editing) = self.edits.get(&doc) {
            return Ok(info(&editing.session, loaded.stamp));
        }
        let source = self.sources.get(&doc).ok_or(EditError::NoSuchTarget)?;
        if loaded.stamp != source.stamp {
            return Err(EditError::Changed);
        }
        let document = self.docs.get(&doc).ok_or(EditError::NoSuchTarget)?;
        if !document.permissions().annotation_bit() {
            return Err(EditError::Forbidden);
        }
        let session = loaded.session;
        if usize::try_from(document.pages().len()).ok() != Some(session.page_count()) {
            return Err(EditError::Mismatch);
        }
        // From memory from now on: the file on disk may change, and a save may replace it.
        let tail = Arc::new(Vec::new());
        let document = self.load_composite(doc, session.base(), tail.clone())?;
        self.docs.insert(doc, document);
        let answer = info(&session, loaded.stamp);
        self.edits.insert(
            doc,
            Editing {
                session,
                tail,
                checked: HashSet::new(),
            },
        );
        Ok(answer)
    }

    pub(super) fn apply_edit(&mut self, doc: DocId, op: &EditOp) -> Result<Edited, EditError> {
        #[cfg(windows)]
        if self.prints.values().any(|p| p.doc == doc) {
            return Err(EditError::Printing);
        }
        let document = self.docs.get(&doc).ok_or(EditError::NoSuchTarget)?;
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        let session = &mut editing.session;

        // The pages the request is about.
        let mut pages: Vec<usize> = match op {
            EditOp::Apply { changes, .. } => changes
                .iter()
                .filter_map(|c| {
                    let new = c.after.as_ref().map(Annot::page);
                    new.or_else(|| c.key.and_then(|k| session.page_of(k)))
                })
                .collect(),
            EditOp::Hide(key) => key.and_then(|k| session.page_of(k)).into_iter().collect(),
        };
        pages.sort_unstable();
        pages.dedup();
        // All of them are checked before anything is changed.
        for &page in &pages {
            if !editing.checked.contains(&page) {
                check_page(document, session, page)?;
                editing.checked.insert(page);
            }
        }

        let (applied, hidden_before) = match op {
            EditOp::Apply {
                changes,
                fonts,
                author,
            } => {
                for font in fonts {
                    session.add_font(font.clone());
                }
                session.set_author(author);
                let hidden = session.hide(None);
                match session.apply_group(changes) {
                    Ok(applied) => (applied, hidden),
                    Err(e) => {
                        session.hide(hidden);
                        return Err(e);
                    }
                }
            }
            EditOp::Hide(key) => (Vec::new(), session.hide(*key)),
        };
        if let Some(page) = hidden_before.and_then(|k| session.page_of(k))
            && !pages.contains(&page)
        {
            pages.push(page);
        }

        if let Err(error) = self.rebuild(doc, &pages) {
            // Take it all back: the document on screen was not replaced.
            if let Some(editing) = self.edits.get_mut(&doc) {
                editing.session.revert(&applied);
                editing.session.hide(hidden_before);
            }
            return Err(error);
        }
        let session = &self.edits.get(&doc).ok_or(EditError::NoSuchTarget)?.session;
        let meta = applied
            .iter()
            .filter(|a| a.after.is_some())
            .filter_map(|a| Some((a.key, session.meta_of(a.key)?)))
            .collect();
        Ok(Edited {
            applied,
            pages,
            meta,
        })
    }

    /// Shows the document with the current changes of its session.
    fn rebuild(&mut self, doc: DocId, pages: &[usize]) -> Result<(), EditError> {
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        let tail = Arc::new(editing.session.tail()?.bytes);
        let base = editing.session.base();
        let document = self.load_composite(doc, base, tail.clone())?;
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        for &page in pages {
            if annot_count(&document, page)? != editing.session.annot_count(page) {
                return Err(EditError::Mismatch);
            }
        }
        editing.tail = tail;
        self.docs.insert(doc, document);
        self.pictures.forget(doc);
        Ok(())
    }

    /// Opens an edited document again, to drop PDFium's caches (#26).
    pub(super) fn reopen_edited(&mut self, doc: DocId) {
        let Some(editing) = self.edits.get(&doc) else {
            return;
        };
        let (base, tail) = (editing.session.base(), editing.tail.clone());
        if let Ok(document) = self.load_composite(doc, base, tail) {
            self.docs.insert(doc, document);
            #[cfg(test)]
            {
                self.reopens += 1;
            }
            if let Some(source) = self.sources.get_mut(&doc) {
                source.baseline = super::process_memory().unwrap_or(source.baseline);
            }
        }
    }

    /// Checks a list of comments read from the file (#13): it must be the file PDFium shows. A
    /// document with a session answers with the session's list.
    pub(super) fn check_listing(
        &mut self,
        doc: DocId,
        listing: Listing,
    ) -> Result<Listing, EditError> {
        let source = self.sources.get(&doc).ok_or(EditError::NoSuchTarget)?;
        if let Some(editing) = self.edits.get(&doc) {
            return Ok(Listing {
                annots: editing.session.annotations(),
                pages: editing.session.page_count(),
                stamp: source.stamp,
            });
        }
        if listing.stamp != source.stamp {
            return Err(EditError::Changed);
        }
        let document = self.docs.get(&doc).ok_or(EditError::NoSuchTarget)?;
        if usize::try_from(document.pages().len()).ok() != Some(listing.pages) {
            return Err(EditError::Mismatch);
        }
        let mut listing = listing;
        // Offered, every change would be refused.
        if !document.permissions().annotation_bit() {
            for listed in &mut listing.annots {
                listed.access = crate::pdf::annot::Access::View;
            }
        }
        Ok(listing)
    }

    pub(super) fn edit_snapshot(&mut self, doc: DocId) -> Result<Snapshot, EditError> {
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        // Not the tail on screen: that one may leave out the annotation being typed.
        let hidden = editing.session.hide(None);
        let tail = editing.session.tail();
        editing.session.hide(hidden);
        Ok(Snapshot {
            base: editing.session.base(),
            tail: Arc::new(tail?.bytes),
        })
    }
}

#[cfg(test)]
#[path = "pdfium_edit_tests.rs"]
mod tests;
