//! What the Comments pane does with the annotations of a document (#13): the comment picked in it,
//! the comment text being written, deleting with the replies and changing the colour. Actions asked
//! before the edit session is ready wait for it (see [`DocEdit::request`]).

use super::{DocEdit, Phase};
use crate::pdf::annot::{Access, Annot, Markup, MarkupKind};
use crate::pdf::edit::{AnnotKey, Change, Meta, Stamp};
use crate::pdf::text::TextRect;

/// The colours offered for marked text and notes (the pane and the bar of the markup tools).
pub const COLORS: [[u8; 3]; 8] = [
    [255, 238, 88],  // yellow
    [128, 222, 92],  // green
    [92, 206, 245],  // cyan
    [255, 140, 200], // pink
    [255, 160, 64],  // orange
    [230, 40, 40],   // red
    [40, 90, 230],   // blue
    [140, 140, 140], // grey
];

/// Marked text of a selection: one per page that has lines (a page without text marks nothing,
/// and an empty line rectangle is left out).
pub fn markups(
    pages: Vec<(usize, Vec<TextRect>)>,
    kind: MarkupKind,
    color: [u8; 3],
) -> Vec<Markup> {
    pages
        .into_iter()
        .filter_map(|(page, rects)| {
            let quads: Vec<TextRect> = rects.into_iter().filter(|r| !r.is_empty()).collect();
            (!quads.is_empty()).then(|| Markup {
                page,
                kind,
                quads,
                color,
                comment: String::new(),
            })
        })
        .collect()
}

/// What the pane asks for one annotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentOp {
    /// Write its comment (opens the field of the pane).
    Edit(AnnotKey),
    /// Type into a text box on the page (its comment is its visible text).
    Type(AnnotKey),
    /// Delete it with its replies.
    Delete(AnnotKey),
    Recolor(AnnotKey, [u8; 3]),
}

/// A comment being written in the pane. It becomes one change when the field is left.
#[derive(Clone, Debug, PartialEq)]
pub struct CommentDraft {
    pub key: AnnotKey,
    pub text: String,
    /// What was sent last while the field stayed open (its answer may not be there yet).
    committed: Option<String>,
}

/// Something done once the session is ready.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Queued {
    /// A click of the typewriter.
    Click(usize, f32, f32),
    /// An action of the pane on the list read from the file `stamp`.
    Op(CommentOp, Stamp),
    /// Marked text to add.
    Mark(Vec<Markup>),
}

/// One annotation as the pane shows it.
#[derive(Clone, Copy, Debug)]
pub struct CommentRef<'a> {
    pub key: AnnotKey,
    pub annot: &'a Annot,
    pub access: Access,
    pub meta: &'a Meta,
}

/// Whether the comment of an annotation can be written in the pane (a text box is typed on the
/// page instead).
pub fn commentable(annot: &Annot, access: Access) -> bool {
    matches!(access, Access::Full | Access::Comment) && !matches!(annot, Annot::Text(_))
}

/// Whether the pane offers colours for an annotation: one we draw.
pub fn recolorable(annot: &Annot, access: Access) -> bool {
    access == Access::Full && matches!(annot, Annot::Markup(_) | Annot::Note(_))
}

impl DocEdit {
    /// The annotations of the document as the worker has them now.
    pub fn comments(&self) -> impl Iterator<Item = CommentRef<'_>> {
        self.notes.iter().map(|(&key, n)| CommentRef {
            key,
            annot: &n.annot,
            access: n.access,
            meta: &n.meta,
        })
    }

    /// Does `op` now, or once the session is ready. `stamp` is the file the key was listed from
    /// (`None` when the list came from the session): a session read from another file has other
    /// keys, and the action is dropped then.
    pub fn request(&mut self, op: CommentOp, stamp: Option<Stamp>) {
        match (self.phase, stamp) {
            (Phase::Ready, None) => self.run(op),
            (Phase::Ready, Some(stamp)) if stamp == self.stamp => self.run(op),
            (Phase::Ready, Some(_)) | (_, None) => {}
            (_, Some(stamp)) => {
                // One action of the pane waits at a time: the last one asked for.
                self.queued.retain(|q| !matches!(q, Queued::Op(..)));
                self.queued.push(Queued::Op(op, stamp));
            }
        }
    }

    /// Does the actions of the pane that waited for the session. Returns how many were dropped
    /// because the session was read from another file than their list.
    pub fn run_queued_ops(&mut self) -> usize {
        if self.phase != Phase::Ready {
            return 0;
        }
        let mut dropped = 0;
        let queued = std::mem::take(&mut self.queued);
        for q in queued {
            match q {
                Queued::Op(op, stamp) if stamp == self.stamp => self.run(op),
                Queued::Op(..) => dropped += 1,
                Queued::Mark(markups) => self.mark(markups),
                click @ Queued::Click(..) => self.queued.push(click),
            }
        }
        dropped
    }

    /// An action of the pane waits for the session.
    pub fn has_queued_op(&self) -> bool {
        self.queued.iter().any(|q| matches!(q, Queued::Op(..)))
    }

    /// Does an action of the pane; nothing when the session is not ready.
    pub fn run(&mut self, op: CommentOp) {
        if self.phase != Phase::Ready {
            return;
        }
        // A box being typed is sent first: ending it later would bring a deleted box back.
        self.finish_typing();
        match op {
            CommentOp::Edit(key) => self.begin_comment(key),
            CommentOp::Type(key) => {
                self.picked = Some(key);
                if self
                    .notes
                    .get(&key)
                    .is_some_and(|n| n.annot.as_text().is_some())
                {
                    self.start_typing(key);
                }
            }
            CommentOp::Delete(key) => self.delete_comment(key),
            CommentOp::Recolor(key, color) => self.recolor(key, color),
        }
    }

    /// Picks an annotation in the pane (`None`: none). A comment being written is finished.
    pub fn pick(&mut self, key: Option<AnnotKey>) {
        if self.picked != key {
            self.finish_comment();
            self.picked = key;
        }
    }

    pub fn picked(&self) -> Option<AnnotKey> {
        self.picked
    }

    /// Opens the comment of an annotation for writing.
    pub fn begin_comment(&mut self, key: AnnotKey) {
        let Some(note) = self.notes.get(&key) else {
            return;
        };
        if !commentable(&note.annot, note.access) {
            return;
        }
        if self.comment.as_ref().is_some_and(|d| d.key == key) {
            return;
        }
        let text = note.annot.comment().to_owned();
        self.finish_comment();
        self.picked = Some(key);
        self.comment = Some(CommentDraft {
            key,
            text,
            committed: None,
        });
    }

    /// The comment being written, to edit in the pane.
    pub fn comment_draft(&mut self) -> Option<&mut CommentDraft> {
        self.comment.as_mut()
    }

    /// Ends writing a comment (the field was left): one change when it says something new.
    pub fn finish_comment(&mut self) {
        self.commit_comment();
        self.comment = None;
    }

    /// Sends what the comment being written says now and keeps it open: Save while the field
    /// has the focus, and the field goes on with its text.
    pub(super) fn commit_comment(&mut self) {
        let Some(draft) = &mut self.comment else {
            return;
        };
        let Some(note) = self.notes.get(&draft.key) else {
            return;
        };
        let sent = draft.committed.as_deref().unwrap_or(note.annot.comment());
        if sent == draft.text {
            return;
        }
        let mut after = note.annot.clone();
        match &mut after {
            Annot::Markup(m) => m.comment.clone_from(&draft.text),
            Annot::Note(n) => n.comment.clone_from(&draft.text),
            Annot::Other(o) => o.comment.clone_from(&draft.text),
            Annot::Text(_) => return,
        }
        draft.committed = Some(draft.text.clone());
        let key = draft.key;
        self.change(Some(key), Some(after));
    }

    pub(super) fn comment_refused(&mut self) {
        if let Some(draft) = &mut self.comment {
            draft.committed = None;
        }
    }

    /// A comment is being written and says something new.
    pub(super) fn comment_unsaved(&self) -> bool {
        self.comment.as_ref().is_some_and(|d| {
            let sent = d.committed.as_deref();
            self.notes
                .get(&d.key)
                .is_some_and(|n| sent.unwrap_or(n.annot.comment()) != d.text)
        })
    }

    /// Deletes an annotation and every reply to it (replies to replies too), as one step.
    pub fn delete_comment(&mut self, key: AnnotKey) {
        let Some(note) = self.notes.get(&key) else {
            return;
        };
        if note.access == Access::View {
            return;
        }
        let mut gone = vec![key];
        // Breadth first: the parents were all found before their children are looked for.
        let mut at = 0;
        while at < gone.len() {
            let parent = gone[at];
            gone.extend(
                self.notes
                    .iter()
                    .filter(|(k, n)| n.meta.parent == Some(parent) && !gone.contains(k))
                    .map(|(&k, _)| k)
                    .collect::<Vec<_>>(),
            );
            at += 1;
        }
        // A read-only reply stays; the others go.
        gone.retain(|k| self.notes.get(k).is_some_and(|n| n.access != Access::View));
        if self.comment.as_ref().is_some_and(|d| gone.contains(&d.key)) {
            self.comment = None;
        }
        if matches!(self.active, super::Active::Selected(k) if gone.contains(&k)) {
            self.active = super::Active::Idle;
        }
        let changes = gone
            .into_iter()
            .map(|key| Change {
                key: Some(key),
                after: None,
            })
            .collect();
        self.change_group(changes);
    }

    /// Adds marked text (one per page), as one step; queued until the session is ready.
    pub fn mark(&mut self, markups: Vec<Markup>) {
        if markups.is_empty() {
            return;
        }
        if self.phase != Phase::Ready {
            self.queued.push(Queued::Mark(markups));
            return;
        }
        // A box being typed is sent first (its change shows it again).
        self.finish_typing();
        let changes = markups
            .into_iter()
            .map(|m| Change {
                key: None,
                after: Some(Annot::Markup(m)),
            })
            .collect();
        self.change_group(changes);
    }

    /// Gives marked text or a note another colour.
    pub fn recolor(&mut self, key: AnnotKey, color: [u8; 3]) {
        let Some(note) = self.notes.get(&key) else {
            return;
        };
        if !recolorable(&note.annot, note.access) {
            return;
        }
        let mut after = note.annot.clone();
        match &mut after {
            Annot::Markup(m) => m.color = color,
            Annot::Note(n) => n.color = color,
            Annot::Text(_) | Annot::Other(_) => return,
        }
        if after != note.annot {
            self.change(Some(key), Some(after));
        }
    }
}
