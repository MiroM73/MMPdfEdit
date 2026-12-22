//! Taking out an empty signature field (#187) as the editing side sees it: the entry of the session
//! is found by the object of its widget, the removal is an ordinary change of the document (undo,
//! redo, unsaved state).

use crate::editing::DocEdit;
use crate::editing::comments::Queued;
use crate::pdf::annot::{Access, Annot};
use crate::pdf::edit::AnnotKey;

use super::Phase;

impl DocEdit {
    /// The entry of the empty signature field whose widget is `id`, as the session has it (the
    /// session is ready; a removal on its way hides it).
    pub fn signature_key(&self, id: (u32, u16)) -> Option<AnnotKey> {
        self.notes.iter().find_map(|(&key, n)| {
            let Some(Annot::EmptySignature(field)) = self.latest(key) else {
                return None;
            };
            (field.id == id && n.access == Access::Delete).then_some(key)
        })
    }

    /// Whether asking to take the field out may work: the session is not there yet (it will be
    /// asked for), or it knows the field.
    /// Not while a removal of it waits or is on its way.
    pub fn can_remove_signature_field(&self, id: (u32, u16)) -> bool {
        if self.phase == Phase::Ready {
            return self.signature_key(id).is_some();
        }
        !self
            .queued
            .iter()
            .any(|q| matches!(q, Queued::RemoveSignature(queued) if *queued == id))
    }

    /// Takes the empty signature field `id` out of the document as one step; queued until the
    /// session is ready. A field the session does not know (it only knows what is safe to remove)
    /// sets `signature_refused`.
    pub fn remove_signature_field(&mut self, id: (u32, u16)) {
        if self.phase != Phase::Ready {
            self.queued.push(Queued::RemoveSignature(id));
            return;
        }
        // A box being typed is sent first.
        self.finish_typing();
        match self.signature_key(id) {
            // A page operation is on its way: the request would be dropped.
            Some(_) if self.pages_pending() => self.signature_refused = true,
            Some(key) => {
                self.signature_removing = Some(key);
                self.change(Some(key), None);
            }
            None => self.signature_refused = true,
        }
    }

    /// The name of the field whose removal the worker has answered with success (taken).
    pub fn take_signature_removed(&mut self) -> Option<String> {
        self.signature_removed.take()
    }

    /// A removal found nothing to remove since the last call (taken).
    pub fn take_signature_refused(&mut self) -> bool {
        std::mem::take(&mut self.signature_refused)
    }
}
