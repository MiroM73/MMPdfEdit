//! The engine side of editing (#12). PDFium never changes a document: a document with an edit
//! session is opened as the file that was read (`edit/base.rs`) followed by the update of the session.
//! Every change closes it and opens it again, and is checked: if PDFium sees other annotations than
//! the session expects, the change is taken back.

use std::collections::HashSet;
use std::sync::Arc;

use super::Backend;
use crate::pdf::annot::Annot;
use crate::pdf::edit::file_stamp;
use crate::pdf::edit::{
    Base, EditError, EditInfo, EditOp, EditSession, Edited, Listing, Loaded, PageOp, Snapshot,
};
use crate::pdf::engine::{Facts, Origin, RawEngine, Which};
use crate::pdf::{DocId, PdfError, Rights, UnlockError};

/// The edit session of an open document.
pub(super) struct Editing {
    pub(super) session: Box<EditSession>,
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

/// How many changed pages one page operation compares with the engine.
const MAX_CHECKED: usize = 32;

fn engine(e: PdfError) -> EditError {
    EditError::Engine(e.to_string())
}

/// Whether the engine shows `page` as the session reads it from the file.
fn check_page<E: RawEngine>(
    raw: &mut E,
    doc: DocId,
    of: Which,
    session: &EditSession,
    page: usize,
) -> Result<(), EditError> {
    let (width, height) = session.view_size(page).ok_or(EditError::NoSuchTarget)?;
    let facts = raw.page_facts(doc, page, of).map_err(engine)?;
    let same = (facts.width - width).abs() < 0.5
        && (facts.height - height).abs() < 0.5
        && facts.annots == session.annot_count(page);
    if same {
        Ok(())
    } else {
        Err(EditError::Mismatch)
    }
}

impl<E: RawEngine> Backend<E> {
    /// Loads base + update next to the document on screen.
    fn load_parts(
        &mut self,
        doc: DocId,
        base: Arc<Base>,
        tail: Arc<Vec<u8>>,
    ) -> Result<Facts, EditError> {
        let password = self.sources.get(&doc).and_then(|s| s.password.as_deref());
        self.engine
            .load(doc, &Origin::Parts { base, tail }, password)
            .map_err(engine)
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
        if self.engine.is_printing(doc) {
            return Err(UnlockError::Printing);
        }
        let source = self
            .sources
            .get_mut(&doc)
            .ok_or(UnlockError::Other(PdfError::NoSuchTarget))?;
        let origin = if let Some(editing) = self.edits.get(&doc) {
            Origin::Parts {
                base: editing.session.base(),
                tail: editing.tail.clone(),
            }
        } else {
            if file_stamp(&source.path) != source.stamp {
                return Err(UnlockError::Changed);
            }
            Origin::File {
                path: source.path.clone(),
                stamp: source.stamp,
            }
        };
        let facts = self
            .engine
            .load(doc, &origin, Some(password))
            .map_err(|e| match e {
                PdfError::Password => UnlockError::Password,
                other => UnlockError::Other(other),
            })?;
        if facts.pages != source.pages {
            self.engine.discard(doc);
            return Err(UnlockError::Other(PdfError::Failed(
                "the document has another number of pages now".into(),
            )));
        }
        let rights = facts.rights;
        // The user password opens the file with the permissions it has: not the owner's.
        if !rights.all() {
            self.engine.discard(doc);
            return Err(UnlockError::Password);
        }
        self.engine.show(doc).map_err(UnlockError::Other)?;
        source.rights = rights;
        source.password = Some(password.to_owned());
        if let Some(editing) = self.edits.get_mut(&doc) {
            editing.may_annotate = rights.may_annotate;
            editing.may_fill = rights.may_fill;
            editing.may_assemble = rights.may_assemble;
            editing.may_modify = rights.may_modify;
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
        let Rights {
            may_annotate,
            may_assemble,
            may_fill,
            may_modify,
            ..
        } = source.rights;
        if !may_annotate && !may_assemble && !may_fill {
            return Err(EditError::Forbidden);
        }
        let session = loaded.session;
        if source.pages != session.page_count() {
            return Err(EditError::Mismatch);
        }
        // From the base of the session from now on (`edit/base.rs`): its bytes stay as they are
        // when a save or another program replaces the file on disk.
        let tail = Arc::new(Vec::new());
        self.load_parts(doc, session.base(), tail.clone())?;
        self.engine.show(doc).map_err(engine)?;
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
        if self.engine.is_printing(doc) {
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
                check_page(&mut self.engine, doc, Which::Shown, session, page)?;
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
        for &page in &pages {
            self.engine.page_changed(doc, page);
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
        self.engine.pages_changed(doc);
        if let Ok(labels) = self.engine.labels(doc) {
            reorganised.labels = labels;
        }
        if let Some(source) = self.sources.get_mut(&doc) {
            source.pages = pages;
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
        let facts = self.load_parts(doc, base, tail.clone())?;
        let editing = self.edits.get_mut(&doc).ok_or(EditError::NoSuchTarget)?;
        let checked = if facts.pages == editing.session.page_count() {
            pages.iter().try_for_each(|&page| {
                let session = &editing.session;
                check_page(&mut self.engine, doc, Which::Loaded, session, page)
            })
        } else {
            Err(EditError::Mismatch)
        };
        if let Err(error) = checked {
            self.engine.discard(doc);
            return Err(error);
        }
        self.engine.show(doc).map_err(engine)?;
        editing.tail = tail;
        Ok(())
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
        if source.pages != listing.pages {
            return Err(EditError::Mismatch);
        }
        let mut listing = listing;
        // Offered, every change would be refused.
        let Rights {
            may_annotate,
            may_fill,
            may_modify,
            ..
        } = source.rights;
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
                text_readable: false,
            });
        };
        // Not the tail on screen: that one may leave out the annotation being typed.
        let hidden = editing.session.hide(None);
        let tail = editing.session.tail();
        editing.session.hide(hidden);
        let tail = tail?;
        Ok(Snapshot {
            password,
            file: None,
            base: editing.session.base(),
            text_readable: tail.text_readable && !tail.bytes.is_empty(),
            tail: Arc::new(tail.bytes),
        })
    }
}

#[cfg(test)]
#[path = "pdfium_edit_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pdfium_unlock_tests.rs"]
mod unlock_tests;
