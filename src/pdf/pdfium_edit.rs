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
use crate::pdf::edit::{EditError, EditInfo, EditOp, EditSession, Edited, Loaded, Snapshot};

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
    let size = document.pages().page_size(index).map_err(engine)?;
    let (width, height) = session.view_size(page).ok_or(EditError::NoSuchTarget)?;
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
        let info = |session: &EditSession| EditInfo {
            annots: session.annotations(),
            certified: session.certified(),
        };
        // Asked twice: the first session stays, it may have changes.
        if let Some(editing) = self.edits.get(&doc) {
            return Ok(info(&editing.session));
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
        let answer = info(&session);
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

        // The page the operation is about.
        let target = match op {
            EditOp::Apply { key, after, .. } => after
                .as_ref()
                .map(|n| n.page)
                .or_else(|| key.and_then(|k| session.page_of(k))),
            EditOp::Hide(key) => key.and_then(|k| session.page_of(k)),
        };
        if let Some(page) = target
            && !editing.checked.contains(&page)
        {
            check_page(document, session, page)?;
            editing.checked.insert(page);
        }

        let (applied, hidden_before) = match op {
            EditOp::Apply { key, after, font } => {
                if let Some(font) = font {
                    session.add_font(font.clone());
                }
                let hidden = session.hide(None);
                match session.apply(*key, after.clone()) {
                    Ok(applied) => (Some(applied), hidden),
                    Err(e) => {
                        session.hide(hidden);
                        return Err(e);
                    }
                }
            }
            EditOp::Hide(key) => (None, session.hide(*key)),
        };
        let mut pages: Vec<usize> = target.into_iter().collect();
        if let Some(page) = hidden_before.and_then(|k| session.page_of(k))
            && !pages.contains(&page)
        {
            pages.push(page);
        }

        if let Err(error) = self.rebuild(doc, &pages) {
            // Take the change back: the document on screen was not replaced.
            if let Some(editing) = self.edits.get_mut(&doc) {
                if let Some(applied) = &applied {
                    // Going back to a value the session had cannot fail.
                    let _ = editing
                        .session
                        .apply(Some(applied.key), applied.before.clone());
                }
                editing.session.hide(hidden_before);
            }
            return Err(error);
        }
        let dirty = self.edits.get(&doc).is_some_and(|e| e.session.is_dirty());
        Ok(Edited {
            applied,
            pages,
            dirty,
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
