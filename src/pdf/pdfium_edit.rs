//! The PDFium side of editing (#12). PDFium never changes a document: a document with an edit
//! session is opened as the file that was read (`edit/base.rs`) followed by the update of the session.
//! Every change closes it and opens it again, and is checked: if PDFium sees other annotations than
//! the session expects, the change is taken back.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use pdfium_render::prelude::*;

use super::PdfiumBackend;
use crate::pdf::annot::Annot;
use crate::pdf::edit::file_stamp;
use crate::pdf::edit::{
    Base, EditError, EditInfo, EditOp, EditSession, Edited, Listing, Loaded, PageOp, Snapshot,
};
use crate::pdf::{DocId, PdfError, Rights, UnlockError};

/// The edit session of an open document.
pub(super) struct Editing {
    session: Box<EditSession>,
    /// The update the document is shown with.
    tail: Arc<Vec<u8>>,
    /// The pages that were compared with what PDFium sees of the file.
    checked: HashSet<usize>,
    /// What the permissions of the file allow.
    may_annotate: bool,
    /// The permissions allow filling form fields (#15), which the annotation bit also does.
    may_fill: bool,
    may_assemble: bool,
    /// The permissions allow changing what is on the pages (marks, #106).
    may_modify: bool,
}

/// Two parts read as one file, without copying them together.
struct Composite {
    base: Arc<Base>,
    tail: Arc<Vec<u8>>,
    position: u64,
}

/// A read fills the whole buffer, also across the end of the base: `pdfium-render` asks once for
/// the block PDFium wants and does not read the rest.
impl Read for Composite {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let at = usize::try_from(self.position).unwrap_or(usize::MAX / 2);
        let length = self.base.len();
        let mut filled = length.saturating_sub(at).min(buffer.len());
        if filled > 0 {
            self.base.read_exact_at(at, &mut buffer[..filled])?;
        }
        if let Some(rest) = (at + filled)
            .checked_sub(length)
            .and_then(|from| self.tail.get(from..))
        {
            let more = rest.len().min(buffer.len() - filled);
            buffer[filled..filled + more].copy_from_slice(&rest[..more]);
            filled += more;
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

/// What the permissions of a document allow, as far as this program asks.
pub(super) fn rights_of(permissions: &PdfPermissions) -> Rights {
    Rights {
        may_print: permissions.print_bit(),
        may_copy: permissions.copy_bit(),
        may_assemble: permissions.assemble_bit(),
        may_modify: permissions.modify_bit(),
        may_annotate: permissions.annotation_bit(),
        may_fill: permissions.form_fill_bit(),
    }
}

/// How many changed pages one page operation compares with the engine.
const MAX_CHECKED: usize = 32;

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
        base: Arc<Base>,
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

    /// Opens a file that is in memory (#108). It has no source: its caches go when it is closed.
    pub(super) fn load_memory(
        &mut self,
        doc: DocId,
        bytes: &Arc<Vec<u8>>,
        password: Option<&str>,
    ) -> Result<usize, PdfError> {
        let reader = Composite {
            base: Arc::new(Base::Memory(bytes.clone())),
            tail: Arc::default(),
            position: 0,
        };
        let document = self
            .pdfium
            .load_pdf_from_reader(reader, password)
            .map_err(super::map_open_error)?;
        let pages = usize::try_from(document.pages().len()).unwrap_or(0);
        self.docs.insert(doc, document);
        Ok(pages)
    }

    /// The document as it is shown, opened again for printing the form fields without the
    /// comments (#41). From memory when it has an edit session, else from its file.
    #[cfg(windows)]
    pub(super) fn print_copy(&self, doc: DocId) -> Result<PdfDocument<'static>, PdfError> {
        let failed = |e: PdfiumError| PdfError::Failed(e.to_string());
        if let Some(editing) = self.edits.get(&doc) {
            return self
                .load_composite(doc, editing.session.base(), editing.tail.clone())
                .map_err(|e| PdfError::Failed(format!("{e:?}")));
        }
        let source = self.sources.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        self.pdfium
            .load_pdf_from_file(&source.path, source.password.as_deref())
            .map_err(failed)
    }

    /// Opens the document again with `password` and shows that from now on, when the password is
    /// the owner password (#172). PDFium checks a non-empty password as the owner password first,
    /// then as the user password, and refuses one that is neither, also for a file that opens
    /// without a password; a user password opens the file with the permissions it had, which is
    /// not the owner's. The edit session, its changes and the view stay as they are: a document
    /// with a session is read again from the session, one without from its file, and only while that
    /// is still the file that was opened. Nothing changes unless everything succeeded.
    pub(super) fn unlock_document(
        &mut self,
        doc: DocId,
        password: &str,
    ) -> Result<Rights, UnlockError> {
        #[cfg(windows)]
        if self.prints.values().any(|p| p.doc == doc) {
            return Err(UnlockError::Printing);
        }
        let no_such = || UnlockError::Other(PdfError::NoSuchTarget);
        let source = self.sources.get(&doc).ok_or_else(no_such)?;
        let shown = self.docs.get(&doc).ok_or_else(no_such)?;
        let loaded = if let Some(editing) = self.edits.get(&doc) {
            let reader = Composite {
                base: editing.session.base(),
                tail: editing.tail.clone(),
                position: 0,
            };
            self.pdfium.load_pdf_from_reader(reader, Some(password))
        } else {
            if file_stamp(&source.path) != source.stamp {
                return Err(UnlockError::Changed);
            }
            self.pdfium.load_pdf_from_file(&source.path, Some(password))
        };
        let document = loaded.map_err(|e| match super::map_open_error(e) {
            PdfError::Password => UnlockError::Password,
            other => UnlockError::Other(other),
        })?;
        if document.pages().len() != shown.pages().len() {
            return Err(UnlockError::Other(PdfError::Failed(
                "the document has another number of pages now".into(),
            )));
        }
        let permissions = document.permissions();
        let rights = rights_of(permissions);
        // The user password opens the file with the permissions it has: not the owner's.
        if !rights.all() {
            return Err(UnlockError::Password);
        }
        self.docs.insert(doc, document);
        self.pictures.forget(doc);
        if let Some(editing) = self.edits.get_mut(&doc) {
            editing.may_annotate = rights.may_annotate;
            editing.may_fill = rights.may_fill;
            editing.may_assemble = rights.may_assemble;
            editing.may_modify = rights.may_modify;
        }
        if let Some(source) = self.sources.get_mut(&doc) {
            source.password = Some(password.to_owned());
            source.touched.clear();
            source.baseline = super::process_memory().unwrap_or(source.baseline);
        }
        Ok(rights)
    }

    pub(super) fn install_session(
        &mut self,
        doc: DocId,
        loaded: Loaded,
    ) -> Result<EditInfo, EditError> {
        let info = |session: &EditSession, stamp, pages_allowed| EditInfo {
            annots: session.annotations(),
            certified: session.certified(),
            pages_allowed,
            pages: session.page_state().clone(),
            stamp,
            outline: session.outline().to_vec(),
            label_ranges: session.label_ranges(),
            viewports: session.viewports(),
        };
        // Asked twice: the first session stays, it may have changes.
        if let Some(editing) = self.edits.get(&doc) {
            return Ok(info(&editing.session, loaded.stamp, editing.may_assemble));
        }
        let source = self.sources.get(&doc).ok_or(EditError::NoSuchTarget)?;
        if loaded.stamp != source.stamp {
            return Err(EditError::Changed);
        }
        let document = self.docs.get(&doc).ok_or(EditError::NoSuchTarget)?;
        let permissions = document.permissions();
        let (may_annotate, may_assemble, may_fill) = (
            permissions.annotation_bit(),
            permissions.assemble_bit(),
            permissions.form_fill_bit(),
        );
        if !may_annotate && !may_assemble && !may_fill {
            return Err(EditError::Forbidden);
        }
        let may_modify = permissions.modify_bit();
        let session = loaded.session;
        if usize::try_from(document.pages().len()).ok() != Some(session.page_count()) {
            return Err(EditError::Mismatch);
        }
        // From the base of the session from now on (`edit/base.rs`): its bytes stay as they are
        // when a save or another program replaces the file on disk.
        let tail = Arc::new(Vec::new());
        let document = self.load_composite(doc, session.base(), tail.clone())?;
        self.docs.insert(doc, document);
        let answer = info(&session, loaded.stamp, may_assemble);
        self.edits.insert(
            doc,
            Editing {
                session,
                tail,
                checked: HashSet::new(),
                may_annotate,
                may_fill,
                may_assemble,
                may_modify,
            },
        );
        Ok(answer)
    }

    pub(super) fn apply_edit(&mut self, doc: DocId, op: &EditOp) -> Result<Edited, EditError> {
        #[cfg(windows)]
        if self.prints.values().any(|p| p.doc == doc) {
            return Err(EditError::Printing);
        }
        if let EditOp::Pages(pages) = op {
            return self.apply_page_op(doc, pages);
        }
        if let EditOp::Info(fields) = op {
            return self.apply_info_op(doc, fields);
        }
        if let EditOp::Outline(tree) = op {
            return self.apply_outline_op(doc, tree);
        }
        let document = self.docs.get(&doc).ok_or(EditError::NoSuchTarget)?;
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        // Not even hiding a box: nothing of it is shown that could change.
        // Filling a form is allowed by its own permission, everything else needs the annotation one.
        if matches!(op, EditOp::Import { .. }) && !editing.may_annotate {
            return Err(EditError::Forbidden);
        }
        if let EditOp::Apply { changes, .. } = op {
            let fills = |c: &crate::pdf::edit::Change| matches!(c.after, Some(Annot::Field(_)));
            let allowed = if changes.iter().all(fills) {
                editing.may_fill
            } else {
                editing.may_annotate
            };
            // Taking out an empty signature field changes the form itself: the permission that
            // creates and modifies form fields (annotations, bit 6, together with modifying the
            // contents, bit 4) is needed, filling in forms is not enough (#187).
            // So does creating, changing and deleting a form field (#122).
            let fields = changes.iter().any(|c| {
                c.key.is_some_and(|k| editing.session.is_signature_field(k))
                    || editing.session.designs(c.key, c.after.as_ref())
            });
            if !allowed || (fields && !(editing.may_annotate && editing.may_modify)) {
                return Err(EditError::Forbidden);
            }
        }
        let session = &mut editing.session;

        // The pages the request is about. An annotation is on the page the session says: the page
        // of an old value may be stale after the pages were moved.
        let mut pages: Vec<usize> = match op {
            EditOp::Pages(_) | EditOp::Info(_) | EditOp::Outline(_) => Vec::new(),
            EditOp::Apply { changes, .. } => changes
                .iter()
                .filter_map(|c| {
                    let known = c.key.and_then(|k| session.page_of(k));
                    known.or_else(|| c.after.as_ref().map(Annot::page))
                })
                .collect(),
            EditOp::Hide(key) => key.and_then(|k| session.page_of(k)).into_iter().collect(),
            EditOp::Import { items, .. } => items
                .iter()
                .map(|item| item.page)
                .filter(|&page| session.view_size(page).is_some())
                .collect(),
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

        let mut imported = None;
        let (applied, hidden_before) = match op {
            EditOp::Import {
                items,
                fonts,
                fallback,
                author,
            } => {
                for font in fonts {
                    session.add_font(font.clone());
                }
                session.set_author(author);
                let hidden = session.hide(None);
                let (applied, report) = session.import(items, fallback);
                imported = Some(report);
                (applied, hidden)
            }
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
            EditOp::Pages(_) | EditOp::Info(_) | EditOp::Outline(_) => {
                return Err(EditError::NoSuchTarget);
            }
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
            imported,
            applied,
            reorganised: None,
            pages,
            meta,
            info: None,
            outline: None,
        })
    }

    /// Changes the document information (#91); the engine reads the document again so that its
    /// own answers (properties) show the new values.
    fn apply_info_op(
        &mut self,
        doc: DocId,
        fields: &crate::pdf::edit::InfoFields,
    ) -> Result<Edited, EditError> {
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        if !editing.may_assemble {
            return Err(EditError::PagesForbidden);
        }
        let change = editing.session.apply_info(fields);
        if let Err(error) = self.rebuild(doc, &[]) {
            if let Some(editing) = self.edits.get_mut(&doc) {
                editing.session.apply_info(&change.before);
            }
            return Err(error);
        }
        Ok(Edited {
            imported: None,
            info: Some(Box::new(change)),
            ..Edited::default()
        })
    }

    /// Replaces the outline (#94). Changing it needs the permission to assemble the document, as
    /// the document information does.
    fn apply_outline_op(
        &mut self,
        doc: DocId,
        tree: &[crate::pdf::edit::OutlineNode],
    ) -> Result<Edited, EditError> {
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        if !editing.may_assemble {
            return Err(EditError::PagesForbidden);
        }
        let change = editing.session.apply_outline(tree)?;
        if let Err(error) = self.rebuild(doc, &[]) {
            if let Some(editing) = self.edits.get_mut(&doc) {
                // `before` was accepted once; taking it back cannot fail.
                let _ = editing.session.apply_outline(&change.before);
            }
            return Err(error);
        }
        Ok(Edited {
            imported: None,
            outline: Some(Box::new(change)),
            ..Edited::default()
        })
    }

    /// The outline of an edited document, from its session (#94).
    pub(super) fn edited_outline(&self, doc: DocId) -> Option<Vec<crate::pdf::OutlineItem>> {
        self.edits.get(&doc).map(|e| e.session.outline_items())
    }

    /// Changes the pages of a document (#16) and shows the result. Everything is taken back when
    /// the engine does not show what the session wrote.
    fn apply_page_op(&mut self, doc: DocId, op: &PageOp) -> Result<Edited, EditError> {
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        let allowed = match op {
            PageOp::Mark { .. } | PageOp::Unmark { .. } => editing.may_modify,
            _ => editing.may_assemble,
        };
        if !allowed {
            return Err(EditError::PagesForbidden);
        }
        let change = editing.session.apply_pages(op)?;
        // The pages whose size and annotations are compared with the engine: the ends and those
        // that look different (each page touched costs the engine memory, #26).
        let session = &editing.session;
        let mut check: Vec<usize> = change
            .after
            .same_pictures(&change.before)
            .iter()
            .enumerate()
            .filter_map(|(page, from)| from.is_none().then_some(page))
            .take(MAX_CHECKED)
            .collect();
        check.extend([0, session.page_count().saturating_sub(1)]);
        check.sort_unstable();
        check.dedup();
        if let Err(error) = self.rebuild(doc, &check) {
            if let Some(editing) = self.edits.get_mut(&doc) {
                let _ = editing.session.apply_pages(&PageOp::Set(change.before));
            }
            return Err(error);
        }
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        // The numbers of the pages mean other pages now.
        editing.checked = check.into_iter().collect();
        let pages = editing.session.page_count();
        let mut reorganised = editing.session.reorganised(change);
        if let Some(document) = self.docs.get(&doc) {
            reorganised.labels = crate::pdf::pdfium::page_labels(document);
        }
        if let Some(source) = self.sources.get_mut(&doc) {
            source.pages = pages;
            source.touched.clear();
        }
        Ok(Edited {
            imported: None,
            applied: Vec::new(),
            reorganised: Some(Box::new(reorganised)),
            pages: Vec::new(),
            meta: Vec::new(),
            info: None,
            outline: None,
        })
    }

    /// Shows the document with the current changes of its session.
    fn rebuild(&mut self, doc: DocId, pages: &[usize]) -> Result<(), EditError> {
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        let tail = Arc::new(editing.session.tail()?.bytes);
        let base = editing.session.base();
        let document = self.load_composite(doc, base, tail.clone())?;
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        if usize::try_from(document.pages().len()).ok() != Some(editing.session.page_count()) {
            return Err(EditError::Mismatch);
        }
        for &page in pages {
            check_page(&document, &editing.session, page)?;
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
                scripts: listing.scripts,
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
        let permissions = document.permissions();
        let (may_annotate, may_fill) = (permissions.annotation_bit(), permissions.form_fill_bit());
        let may_modify = permissions.modify_bit();
        for listed in &mut listing.annots {
            let allowed = match listed.annot {
                Annot::Field(_) => may_fill,
                // Taking out a signature field changes the form (#187).
                Annot::EmptySignature(_) => may_annotate && may_modify,
                _ => may_annotate,
            };
            if !allowed {
                listed.access = crate::pdf::annot::Access::View;
            }
        }
        Ok(listing)
    }

    pub(super) fn edit_snapshot(&mut self, doc: DocId) -> Result<Snapshot, EditError> {
        let password = self
            .sources
            .get(&doc)
            .and_then(|s| s.password.clone())
            .map(crate::pdf::edit::Secret);
        let Some(editing) = self.edits.get_mut(&doc) else {
            // Never edited: its file, which the thread that needs it reads (not this one: a share
            // that does not answer would stop every document).
            let source = self.sources.get(&doc).ok_or(EditError::NoSuchTarget)?;
            return Ok(Snapshot {
                password,
                file: Some((source.path.clone(), source.stamp)),
                base: Arc::default(),
                tail: Arc::new(Vec::new()),
            });
        };
        // Not the tail on screen: that one may leave out the annotation being typed.
        let hidden = editing.session.hide(None);
        let tail = editing.session.tail();
        editing.session.hide(hidden);
        Ok(Snapshot {
            password,
            file: None,
            base: editing.session.base(),
            tail: Arc::new(tail?.bytes),
        })
    }
}

#[cfg(test)]
#[path = "pdfium_edit_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pdfium_unlock_tests.rs"]
mod unlock_tests;
