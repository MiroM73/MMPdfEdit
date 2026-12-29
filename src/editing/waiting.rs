//! What was asked for before the edit session was there, and what has to wait for an answer after
//! that: it counts as an unsaved change, Save and closing wait for it (see [`DocEdit::unsaved`]).

use super::comments::{CommentOp, NoteClick};
use super::{DocEdit, Phase};
use crate::panes::bookmarks_edit::BookmarkRequest;
use crate::pdf::OutlineItem;
use crate::pdf::annot::Annot;
use crate::pdf::edit::{InfoFields, PageOp, Stamp};

/// Something done once the session is ready.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Queued {
    /// A click of the typewriter.
    Click(usize, f32, f32),
    /// An action of the pane on the list read from the file `stamp`.
    Op(CommentOp, Stamp),
    /// Annotations to add (marked text) as one step.
    Add(Vec<Annot>),
    /// A click of the Sticky Note tool: picks the comment there or places a note.
    NoteClick(NoteClick),
    /// A click of a markup tool: picks the comment there.
    Pick(usize, f32, f32),
    /// An operation on the pages (#16).
    Pages(PageOp),
    /// Filling a form field (#15), on the list read from the file `stamp`.
    Field(super::FieldOp, Stamp),
    /// Comments of an XFDF file (#102).
    Import(Vec<crate::pdf::xfdf::Item>),
    /// The values of a form data file (#123).
    Fill(super::FormFill),
    /// Reset Form (#123), with the font the values are drawn with.
    Reset(String),
    /// Remove All Marks of the redaction (#108).
    NoRedactions,
    /// Take out the empty signature field with this widget (#187).
    RemoveSignature((u32, u16)),
    /// A change of the outline (#94): the program makes the tree when it is due (`take_outline`).
    Outline(Box<OutlineWait>),
    /// The document information (#91).
    Info(InfoFields),
}

/// A change of the outline that waits.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineWait {
    pub request: BookmarkRequest,
    /// The outline the pane showed.
    pub shown: Vec<OutlineItem>,
    /// The place in view: the page (as shown) and how far down it.
    pub here: (usize, f32),
}

impl Queued {
    /// It changes the document (a click only picks something or starts a new, empty box or note).
    pub(super) fn changes(&self) -> bool {
        match self {
            Self::Op(op, _) => op.changes(),
            Self::Click(..) | Self::NoteClick(_) | Self::Pick(..) => false,
            Self::Add(_)
            | Self::Pages(_)
            | Self::Field(..)
            | Self::Import(_)
            | Self::Fill(_)
            | Self::Reset(_)
            | Self::NoRedactions
            | Self::RemoveSignature(_)
            | Self::Outline(_)
            | Self::Info(_) => true,
        }
    }

    /// The order they are done in. All of them were asked for on the pages as the file has them, so
    /// an operation on the pages goes last. From the outline on each one needs the answer to what
    /// was sent before.
    fn turn(&self) -> u8 {
        match self {
            Self::Outline(_) => 1,
            Self::Info(_) => 2,
            Self::Pages(_) => 3,
            _ => 0,
        }
    }
}

/// What became of the things that waited for the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dropped {
    /// Something was dropped because the session was read from another file than its list.
    pub any: bool,
    /// A change will not be made: nothing may be saved or closed as if it were.
    pub changes: bool,
}

impl DocEdit {
    /// Something to do once the session is there.
    pub(super) fn wait(&mut self, what: Queued) {
        self.requested += u64::from(what.changes());
        self.queued.push(what);
    }

    /// A change was asked for before the session was there: it is not made yet.
    pub fn change_waits(&self) -> bool {
        // Nothing comes of it in a document that must not be changed.
        !self.read_only && self.queued.iter().any(Queued::changes)
    }

    /// Something waits for the session.
    pub fn has_queued(&self) -> bool {
        // A text typed into a field needs the session as much as a click does (#15).
        !self.queued.is_empty() || (self.phase != Phase::Ready && self.field_draft.is_some())
    }

    /// An action of the pane waits for the session.
    pub fn has_queued_op(&self) -> bool {
        self.queued.iter().any(|q| matches!(q, Queued::Op(..)))
    }

    /// Remembers a click for when the session is ready (the last one only).
    pub fn queue(&mut self, page: usize, x: f32, y: f32) {
        self.queued.retain(|q| !matches!(q, Queued::Click(..)));
        self.wait(Queued::Click(page, x, y));
    }

    /// The click that waited for the session, if any.
    pub fn take_click(&mut self) -> Option<(usize, f32, f32)> {
        let at = self
            .queued
            .iter()
            .position(|q| matches!(q, Queued::Click(..)))?;
        match self.queued.remove(at) {
            Queued::Click(page, x, y) => Some((page, x, y)),
            _ => None,
        }
    }

    /// Forgets everything that waited for the session (it could not be read). `true`: a change was
    /// among it.
    pub fn drop_queued(&mut self) -> bool {
        let lost = self.change_waits();
        self.queued.clear();
        self.field_draft = None;
        lost
    }

    /// Does what waited for the session. What needs the answer to something else first (an outline,
    /// the document information, an operation on the pages) waits on, until this is called after
    /// that answer; an outline is taken with [`take_outline`](Self::take_outline).
    pub fn run_queued_ops(&mut self) -> Dropped {
        let mut dropped = Dropped::default();
        if self.phase != Phase::Ready {
            return dropped;
        }
        let mut queued = std::mem::take(&mut self.queued);
        queued.sort_by_key(Queued::turn);
        let mut held = false;
        for q in queued {
            held |= matches!(q, Queued::Outline(_));
            if q.turn() > 0 && (held || !self.settled_but_typing()) {
                self.queued.push(q);
                continue;
            }
            // What is being typed into a field goes first, as a change of its own.
            if matches!(
                q,
                Queued::Pages(_) | Queued::Import(_) | Queued::Fill(_) | Queued::Reset(_)
            ) {
                self.finish_field();
            }
            // Counted when it was asked for (a click was not: what it does is new).
            let counted = q.changes().then_some(self.requested);
            match q {
                Queued::Op(op, stamp) if stamp == self.stamp => self.run(op),
                Queued::Op(op, _) => {
                    dropped.any = true;
                    dropped.changes |= op.changes();
                }
                Queued::Add(annots) => self.add(annots),
                Queued::Import(items) => self.import(items),
                Queued::Fill(fill) => self.fill_form(fill),
                Queued::Reset(font) => self.reset_form(&font),
                Queued::NoRedactions => self.remove_redactions(),
                Queued::RemoveSignature(id) => {
                    self.remove_signature_field(id);
                    dropped.changes |= self.signature_refused;
                }
                Queued::NoteClick(click) => self.note_click(click),
                Queued::Pick(page, x, y) => self.pick(self.hit_comment(page, x, y)),
                Queued::Field(op, stamp) if stamp == self.stamp => self.run_field(op),
                Queued::Field(..) => (dropped.any, dropped.changes) = (true, true),
                Queued::Pages(op) => dropped.changes |= !self.request_pages(op),
                Queued::Info(fields) => dropped.changes |= !self.request_info(fields),
                other @ (Queued::Click(..) | Queued::Outline(_)) => self.queued.push(other),
            }
            self.requested = counted.unwrap_or(self.requested);
        }
        dropped
    }

    /// A change of the outline waits. `false`: one waits already, the next one would be made for
    /// an outline that is not there any more.
    pub fn wait_outline(&mut self, wait: OutlineWait) -> bool {
        let free = !self.outline_waits();
        if free {
            self.wait(Queued::Outline(Box::new(wait)));
        }
        free
    }

    /// The change of the outline that waited, when it can be made now.
    pub fn take_outline(&mut self) -> Option<OutlineWait> {
        if self.phase != Phase::Ready || !self.settled_but_typing() {
            return None;
        }
        let outline = |q: &Queued| matches!(q, Queued::Outline(_));
        let at = self.queued.iter().position(outline)?;
        match self.queued.remove(at) {
            Queued::Outline(wait) => Some(*wait),
            _ => None,
        }
    }

    /// The outline that waited was sent: it was counted when it was asked for.
    pub fn waited_outline_sent(&mut self) {
        self.requested = self.requested.saturating_sub(1);
    }

    pub fn outline_waits(&self) -> bool {
        self.queued.iter().any(|q| matches!(q, Queued::Outline(_)))
    }

    /// New document information waits.
    pub fn info_waits(&self) -> bool {
        self.queued.iter().any(|q| matches!(q, Queued::Info(_)))
    }
}
