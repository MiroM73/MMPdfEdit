//! What the Comments pane does with the annotations of a document (#13): the comment picked in it,
//! the comment text being written, deleting with the replies and changing the colour. Actions asked
//! before the edit session is ready wait for it (see [`DocEdit::request`]).

use super::{DocEdit, Phase};
use crate::pdf::PageSize;
use crate::pdf::annot::{Access, Annot, Markup, MarkupKind, StickyNote};
use crate::pdf::edit::{AnnotKey, Change, Listing, Meta, PageOp, Stamp};
use crate::pdf::markup::NOTE_SIZE;
use crate::pdf::stamp::{Stamp as PageStamp, StampLook};
use crate::pdf::text::{TextLine, TextRect};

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
    pages: Vec<(usize, Vec<TextLine>)>,
    kind: MarkupKind,
    color: [u8; 3],
) -> Vec<Markup> {
    pages
        .into_iter()
        .filter_map(|(page, rects)| {
            let quads: Vec<TextLine> = rects.into_iter().filter(|r| !r.rect.is_empty()).collect();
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
    /// A new reply to it, its comment opened in the pane (#69).
    Reply(AnnotKey),
    /// A new reply that sets a review state (one of `REVIEW_STATES`) on it.
    SetState(AnnotKey, &'static str),
}

impl CommentOp {
    /// Not only something to write into is opened.
    fn changes(&self) -> bool {
        !matches!(self, Self::Edit(_) | Self::Type(_))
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
            | Self::RemoveSignature(_) => true,
        }
    }
}

/// A click of the Sticky Note tool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteClick {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub size: PageSize,
    pub color: [u8; 3],
}

/// A sticky note being dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Moving {
    key: AnnotKey,
    /// Where the drag started.
    from: (f32, f32),
    /// Where the note is now.
    now: TextRect,
    moved: bool,
}

/// Whether a point is in a rectangle (edges included).
/// The comment at a point of a page among `items` (key, annotation, parent): a note before marked
/// text before the other kinds, the smallest when several overlap. Replies (shown in the pane only)
/// and text boxes (the typewriter's, picked by `DocEdit::hit`) are never hit.
pub fn hit_in<'a>(
    items: impl Iterator<Item = (AnnotKey, &'a Annot, Option<AnnotKey>)>,
    page: usize,
    x: f32,
    y: f32,
) -> Option<AnnotKey> {
    items
        .filter(|(_, annot, _)| annot.page() == page)
        .filter_map(|(key, annot, parent)| {
            let rank = match annot {
                Annot::Note(note) if parent.is_none() => inside(note.rect, x, y).then_some(0),
                Annot::Markup(m) => m.quads.iter().any(|q| inside(q.rect, x, y)).then_some(1),
                Annot::Shape(s) => s.hit(x, y).then_some(2),
                Annot::Stamp(s) => s.hit(x, y).then_some(2),
                Annot::Attachment(a) => ((a.rect.x0..=a.rect.x1).contains(&x)
                    && (a.rect.y0..=a.rect.y1).contains(&y))
                .then_some(2),
                Annot::Redact(m) => m.hit(x, y).then_some(1),
                Annot::Other(o) => inside(o.rect, x, y).then_some(2),
                Annot::Note(_)
                | Annot::Text(_)
                | Annot::Field(_)
                | Annot::Link(_)
                | Annot::EmptySignature(_) => None,
            }?;
            let b = annot.bounds();
            Some(((rank, (b.x1 - b.x0) * (b.y1 - b.y0)), key))
        })
        .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, key)| key)
}

fn inside(r: TextRect, x: f32, y: f32) -> bool {
    (r.x0..=r.x1).contains(&x) && (r.y0..=r.y1).contains(&y)
}

/// `rect` moved by `(dx, dy)`, kept on a page of `size`.
fn moved_on(rect: TextRect, dx: f32, dy: f32, size: PageSize) -> TextRect {
    let (w, h) = (rect.x1 - rect.x0, rect.y1 - rect.y0);
    let x0 = (rect.x0 + dx).clamp(0.0, (size.width - w).max(0.0));
    let y0 = (rect.y0 + dy).clamp(0.0, (size.height - h).max(0.0));
    TextRect {
        x0,
        y0,
        x1: x0 + w,
        y1: y0 + h,
    }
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
    access == Access::Full && matches!(annot, Annot::Markup(_) | Annot::Note(_) | Annot::Shape(_))
        || access == Access::Full && matches!(annot, Annot::Stamp(_)) && annot.color().is_some()
}

/// The box of a comment that is shown as an icon and moved by dragging it.
fn icon_rect(annot: &Annot) -> Option<TextRect> {
    match annot {
        Annot::Note(note) => Some(note.rect),
        Annot::Attachment(file) => Some(file.rect),
        _ => None,
    }
}

impl DocEdit {
    /// The annotations of the document as the worker has them now.
    pub fn comments(&self) -> impl Iterator<Item = CommentRef<'_>> {
        self.notes
            .iter()
            .filter(|(_, n)| n.annot.is_comment())
            .map(|(&key, n)| CommentRef {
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
                self.wait(Queued::Op(op, stamp));
            }
        }
    }

    /// Does what waited for the session. All of it was asked for on the pages as the file has them,
    /// so an operation on the pages goes last; while something else is on its way it waits on, until
    /// this is called after the answer.
    pub fn run_queued_ops(&mut self) -> Dropped {
        let mut dropped = Dropped::default();
        if self.phase != Phase::Ready {
            return dropped;
        }
        let mut queued = std::mem::take(&mut self.queued);
        queued.sort_by_key(|q| matches!(q, Queued::Pages(_)));
        for q in queued {
            if matches!(q, Queued::Pages(_)) && !self.settled_but_typing() {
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
                click @ Queued::Click(..) => self.queued.push(click),
            }
            self.requested = counted.unwrap_or(self.requested);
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
            CommentOp::Reply(key) => self.reply(key, ""),
            CommentOp::SetState(key, state) => self.reply(key, state),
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
        let Some(text) = self.latest(key).map(|a| a.comment().to_owned()) else {
            return;
        };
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
        let Some(key) = self.comment.as_ref().map(|d| d.key) else {
            return;
        };
        let Some(latest) = self.latest(key).cloned() else {
            return;
        };
        let Some(draft) = &mut self.comment else {
            return;
        };
        let sent = draft.committed.as_deref().unwrap_or(latest.comment());
        if sent == draft.text {
            return;
        }
        let mut after = latest;
        match &mut after {
            Annot::Markup(m) => m.comment.clone_from(&draft.text),
            Annot::Note(n) => n.comment.clone_from(&draft.text),
            Annot::Shape(s) => s.comment.clone_from(&draft.text),
            Annot::Stamp(s) => s.comment.clone_from(&draft.text),
            Annot::Attachment(a) => a.comment.clone_from(&draft.text),
            Annot::Redact(m) => m.comment.clone_from(&draft.text),
            Annot::Other(o) => o.comment.clone_from(&draft.text),
            Annot::Text(_) | Annot::Field(_) | Annot::Link(_) | Annot::EmptySignature(_) => return,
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
            self.latest(d.key)
                .is_some_and(|a| sent.unwrap_or(a.comment()) != d.text)
        })
    }

    /// Deletes an annotation and every reply to it (replies to replies too), as one step.
    pub fn delete_comment(&mut self, key: AnnotKey) {
        self.delete_comments(&[key]);
    }

    /// Deletes several annotations and their replies as one step; read-only ones stay.
    pub fn delete_comments(&mut self, keys: &[AnnotKey]) {
        let mut gone: Vec<AnnotKey> = keys
            .iter()
            .copied()
            .filter(|k| self.notes.get(k).is_some_and(|n| n.access != Access::View))
            .collect();
        if gone.is_empty() {
            return;
        }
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
        self.add(markups.into_iter().map(Annot::Markup).collect());
    }

    /// Adds annotations as one step; queued until the session is ready.
    pub(super) fn add(&mut self, annots: Vec<Annot>) {
        if annots.is_empty() {
            return;
        }
        if self.phase != Phase::Ready {
            self.wait(Queued::Add(annots));
            return;
        }
        // A box being typed is sent first (its change shows it again).
        self.finish_typing();
        let changes = annots
            .into_iter()
            .map(|a| Change {
                key: None,
                after: Some(a),
            })
            .collect();
        self.change_group(changes);
    }

    /// The comment the pointer is on at a point (view coordinates): a sticky note before marked
    /// text before other kinds, the smallest of them. Text boxes are the typewriter's, and a
    /// reply is not drawn as a note.
    pub fn hit_comment(&self, page: usize, x: f32, y: f32) -> Option<AnnotKey> {
        let items = self
            .notes
            .iter()
            .filter_map(|(&key, n)| Some((key, self.latest(key)?, n.meta.parent)));
        hit_in(items, page, x, y)
    }

    /// The comment the Hand tool clicked (#68): from the session when it is ready, otherwise from
    /// the list the Comments pane read from the file (`listed`), so a click does not prepare the
    /// file for editing.
    pub fn hit_listed(
        &self,
        listed: Option<&Listing>,
        page: usize,
        x: f32,
        y: f32,
    ) -> Option<AnnotKey> {
        if self.phase == Phase::Ready {
            return self.hit_comment(page, x, y);
        }
        let items = listed?
            .annots
            .iter()
            .map(|l| (l.key, &l.annot, l.meta.parent));
        hit_in(items, page, x, y)
    }

    /// An annotation and what may be done with it, from the session or else from the list of the
    /// pane (#68), with the file of that list (`None`: the session's).
    pub fn access_listed<'a>(
        &'a self,
        listed: Option<&'a Listing>,
        key: AnnotKey,
    ) -> Option<(&'a Annot, Access, Option<Stamp>)> {
        if self.phase == Phase::Ready {
            let (annot, access) = self.access_of(key)?;
            return Some((annot, access, None));
        }
        let listed = listed?;
        let l = listed.annots.iter().find(|l| l.key == key)?;
        Some((&l.annot, l.access, Some(listed.stamp)))
    }

    /// A click of a markup tool that selected no text: picks the comment there (or none).
    pub fn pick_at(&mut self, page: usize, x: f32, y: f32) {
        if self.phase == Phase::Ready {
            self.pick(self.hit_comment(page, x, y));
        } else {
            self.queued.retain(|q| !matches!(q, Queued::Pick(..)));
            self.wait(Queued::Pick(page, x, y));
        }
    }

    /// A click of the Sticky Note tool: picks the comment there, or places a note with its top
    /// left corner at the point (kept on the page) and opens its comment.
    pub fn note_click(&mut self, click: NoteClick) {
        if self.phase != Phase::Ready {
            self.queued.retain(|q| !matches!(q, Queued::NoteClick(_)));
            self.wait(Queued::NoteClick(click));
            return;
        }
        let swallow = std::mem::take(&mut self.swallow_note);
        if let Some(key) = self.hit_comment(click.page, click.x, click.y) {
            self.pick(Some(key));
            return;
        }
        if swallow {
            self.finish_comment();
            return;
        }
        self.finish_typing();
        self.pick(None);
        let (w, h) = NOTE_SIZE;
        let at = TextRect {
            x0: click.x,
            y0: click.y,
            x1: click.x + w,
            y1: click.y + h,
        };
        let note = StickyNote {
            page: click.page,
            rect: moved_on(at, 0.0, 0.0, click.size),
            color: click.color,
            comment: String::new(),
            state: String::new(),
            parent: None,
        };
        let change = Change {
            key: None,
            after: Some(Annot::Note(note)),
        };
        self.push_apply(vec![change], super::Waiting::Place);
    }

    /// A press of the Sticky Note tool: on a note that may be moved it starts dragging it. While a
    /// comment is being written its click only ends the writing (as a click of the typewriter
    /// that closes a box makes no new one).
    pub fn note_press(&mut self, page: usize, x: f32, y: f32) {
        self.swallow_note = self.comment.is_some();
        self.begin_move(page, x, y);
    }

    /// Starts dragging the note at a point, if it may be moved.
    pub fn begin_move(&mut self, page: usize, x: f32, y: f32) {
        self.moving = None;
        if self.phase != Phase::Ready {
            return;
        }
        let Some(key) = self.hit_comment(page, x, y) else {
            return;
        };
        let Some(n) = self.notes.get(&key) else {
            return;
        };
        if let Some(rect) = self.latest(key).and_then(icon_rect)
            && n.access == Access::Full
            && n.meta.parent.is_none()
        {
            self.moving = Some(Moving {
                key,
                from: (x, y),
                now: rect,
                moved: false,
            });
        }
    }

    /// The pointer moved with the button down; the note stays on its page.
    pub fn move_to(&mut self, x: f32, y: f32, size: PageSize) {
        let Some(mut moving) = self.moving else {
            return;
        };
        let Some(rect) = self.latest(moving.key).and_then(icon_rect) else {
            return;
        };
        let (dx, dy) = (x - moving.from.0, y - moving.from.1);
        moving.now = moved_on(rect, dx, dy, size);
        moving.moved |= moving.now != rect;
        self.moving = Some(moving);
    }

    /// The drag ended: one change.
    pub fn end_move(&mut self) {
        let Some(moving) = self.moving.take() else {
            return;
        };
        let Some(mut after) = self.latest(moving.key).cloned() else {
            return;
        };
        if !moving.moved || icon_rect(&after) == Some(moving.now) {
            return;
        }
        match &mut after {
            Annot::Note(note) => note.rect = moving.now,
            Annot::Attachment(file) => file.rect = moving.now,
            _ => return,
        }
        self.pick(Some(moving.key));
        self.change(Some(moving.key), Some(after));
    }

    /// The note being dragged and where it is now.
    pub fn moving(&self) -> Option<(AnnotKey, TextRect)> {
        self.moving.map(|m| (m.key, m.now))
    }

    /// Where an annotation is on its page.
    pub fn bounds_of(&self, key: AnnotKey) -> Option<(usize, TextRect)> {
        let annot = self.latest(key)?;
        Some((annot.page(), annot.bounds()))
    }

    /// An annotation and what may be done with it.
    pub fn access_of(&self, key: AnnotKey) -> Option<(&Annot, Access)> {
        Some((self.latest(key)?, self.notes.get(&key)?.access))
    }

    /// Gives marked text or a note another colour.
    /// Adds a reply to a comment; with a `state` it is a review state (shown, not written out).
    fn reply(&mut self, parent: AnnotKey, state: &str) {
        let Some(latest) = self.latest(parent) else {
            return;
        };
        if matches!(latest, Annot::Field(_)) {
            return;
        }
        let note = StickyNote {
            page: latest.page(),
            rect: latest.bounds(),
            color: latest.color().unwrap_or([255, 220, 0]),
            comment: String::new(),
            state: state.to_owned(),
            parent: Some(parent),
        };
        let change = Change {
            key: None,
            after: Some(Annot::Note(note)),
        };
        if state.is_empty() {
            self.push_apply(vec![change], super::Waiting::Place);
        } else {
            self.change_group(vec![change]);
        }
    }

    pub fn recolor(&mut self, key: AnnotKey, color: [u8; 3]) {
        let Some(access) = self.notes.get(&key).map(|n| n.access) else {
            return;
        };
        let Some(latest) = self.latest(key) else {
            return;
        };
        if !recolorable(latest, access) {
            return;
        }
        let mut after = latest.clone();
        match &mut after {
            Annot::Markup(m) => m.color = color,
            Annot::Note(n) => n.color = color,
            Annot::Shape(s) => s.style.color = color,
            Annot::Stamp(PageStamp {
                look: StampLook::Text { color: now, .. },
                ..
            }) => *now = color,
            Annot::Stamp(_) | Annot::Attachment(_) => return,
            Annot::Text(_)
            | Annot::Redact(_)
            | Annot::Other(_)
            | Annot::Field(_)
            | Annot::Link(_)
            | Annot::EmptySignature(_) => return,
        }
        if Some(&after) != self.latest(key) {
            self.change(Some(key), Some(after));
        }
    }
}
