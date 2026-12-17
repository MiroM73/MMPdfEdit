//! The changes of one document (#12): the UI's picture of its annotations, what was saved, undo /
//! redo, and the outbox of changes to ask of the PDF worker. Pure. What the pointer and the keys do
//! with text boxes is in `editing/textbox.rs`.
//!
//! All positions are view coordinates of a page (points, origin top left, y down).

use crate::pdf::xfdf;
use std::collections::{BTreeMap, HashMap, VecDeque};

use crate::pdf::annot::{Access, Annot, FreeText};
use crate::pdf::attach::AttachedFile;
use crate::pdf::edit::{
    AnnotKey, Applied, Change, EditError, EditInfo, Edited, InfoChange, InfoFields, LabelRange,
    Meta, OutlineChange, OutlineNode, PageChange, PageOp, PageState, Reorganised, Stamp,
};
use crate::pdf::shape::ShapeKind;
use crate::pdf::stamp::StampLook;
use crate::undo::{Cost, UndoStack};

pub mod clipboard;
mod comments;
mod fields;
mod links;
mod shapes;
mod stamps;
mod textbox;
pub use comments::{
    COLORS, CommentDraft, CommentOp, CommentRef, NoteClick, commentable, markups, recolorable,
};
use comments::{Moving, Queued};
pub use fields::{FieldDraft, FieldOp};
pub use textbox::{Active, Handle, Restyle, Style};

/// A change to ask of the worker.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// Done all at once and undone as one step.
    Apply {
        changes: Vec<Change>,
    },
    Hide(Option<AnnotKey>),
    /// An operation on the pages (#16).
    Pages(PageOp),
    /// The document information (#91).
    Info(InfoFields),
    /// The whole outline (#94).
    Outline(Vec<OutlineNode>),
    /// Comments of an XFDF file (#102), undone as one step.
    Import(Vec<crate::pdf::xfdf::Item>),
}

/// One step of the history: what a group of changes did, or what a page operation did (then
/// there are no changes).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub changes: Vec<Applied>,
    pub pages: Option<PageChange>,
    /// A change of the document information (#91).
    pub info: Option<InfoChange>,
    /// A change of the outline (#94).
    pub outline: Option<OutlineChange>,
}

impl Cost for Step {
    fn bytes(&self) -> usize {
        let heap = |a: &Option<Annot>| match a {
            Some(Annot::Text(note)) => note.text.len() + note.font.len(),
            Some(Annot::Markup(m)) => m.comment.len() + std::mem::size_of_val(&m.quads[..]),
            Some(Annot::Note(note)) => note.comment.len(),
            Some(Annot::Stamp(stamp)) => {
                let picture = match &stamp.look {
                    StampLook::Image(image) => image.bytes(),
                    _ => 0,
                };
                // Both values of a change hold the same picture.
                stamp.comment.len() + picture / 2
            }
            Some(Annot::Attachment(file)) => {
                let held = match &file.file {
                    AttachedFile::New { data, .. } => data.len() / 2,
                    AttachedFile::Kept { .. } => 0,
                };
                file.comment.len() + held
            }
            Some(Annot::Shape(shape)) => {
                let points = match &shape.geometry {
                    crate::pdf::shape::Geometry::Ink(strokes) => {
                        strokes.iter().map(|s| std::mem::size_of_val(&s[..])).sum()
                    }
                    _ => 0,
                };
                shape.comment.len() + points
            }
            Some(Annot::Other(other)) => other.comment.len() + other.subtype.len(),
            Some(Annot::Field(field)) => field.value.len() + field.font.len(),
            Some(Annot::Link(link)) => match &link.target {
                crate::pdf::annot::LinkDest::Uri(s) | crate::pdf::annot::LinkDest::File(s) => {
                    s.len()
                }
                _ => 0,
            },
            None => 0,
        };
        let changes: usize = self
            .changes
            .iter()
            .map(|c| std::mem::size_of::<Applied>() + heap(&c.before) + heap(&c.after))
            .sum();
        let pages = self.pages.as_ref().map_or(0, |p| {
            let state = |s: &PageState| {
                let labels = s.labels.as_ref();
                let labels = labels.map_or(0, |l| l.order.len() * 8 + l.ranges.len() * 64);
                let marks = s.marks.values().flat_map(|m| m.iter());
                let marks: usize = marks
                    .map(|m| 64 + m.texts.iter().map(|t| t.1.len() + 32).sum::<usize>())
                    .sum();
                s.order.len() * 8 + s.turn.len() * 16 + labels + marks
            };
            state(&p.before) + state(&p.after)
        });
        let info = self.info.as_ref().map_or(0, |i| {
            let size = |f: &InfoFields| {
                f.title.len() + f.author.len() + f.subject.len() + f.keywords.len()
            };
            size(&i.before) + size(&i.after) + size(&i.base)
        });
        let outline = self.outline.as_ref().map_or(0, |o| {
            tree_bytes(&o.before) + tree_bytes(&o.after) + tree_bytes(&o.base)
        });
        std::mem::size_of::<Step>() + changes + pages + info + outline
    }
}

/// About how much memory an outline takes.
fn tree_bytes(tree: &[OutlineNode]) -> usize {
    tree.iter()
        .map(|n| std::mem::size_of::<OutlineNode>() + n.title.len() + tree_bytes(&n.children))
        .sum()
}

/// What an answer of the worker belongs to; the answers arrive in the order of the requests.
#[derive(Debug)]
enum Waiting {
    /// The text that would be lost if the change is refused.
    Change(Option<String>),
    Undo(Step),
    Redo(Step),
    Hide,
    /// An operation on the pages, made by the user.
    Pages,
    /// A change of the document information, made by the user.
    Info,
    /// A change of the outline, made by the user (#94).
    Outline,
    /// A sticky note placed on the page: its comment is opened in the pane when it is there.
    Place,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// The typewriter was not used on the document yet.
    #[default]
    Off,
    /// The file is being read.
    Preparing,
    Ready,
}

#[derive(Debug)]
struct Note {
    annot: Annot,
    access: Access,
    meta: Meta,
}

pub struct DocEdit {
    pub phase: Phase,
    /// Why the file could not be prepared for editing.
    pub failure: Option<EditError>,
    notes: BTreeMap<AnnotKey, Note>,
    /// What may be done with the annotations that do not allow everything (kept while one is
    /// deleted, for undo).
    restricted: HashMap<AnnotKey, Access>,
    pub active: Active,
    history: UndoStack<Step>,
    waiting: VecDeque<Waiting>,
    /// The annotations each request on its way changes (in the order of `waiting`).
    sent_keys: VecDeque<Vec<AnnotKey>>,
    /// The value last asked for an annotation whose change is not answered yet (`None`: deleted).
    /// A change made meanwhile starts from it, not from the older value in `notes`.
    pending: HashMap<AnnotKey, Option<Annot>>,
    outbox: Vec<(Out, Waiting)>,
    /// The text boxes and the pages as the file on disk has them.
    saved: Saved,
    /// The pages as the worker has them (#16).
    pub pages: PageState,
    /// The ranges of the page labels (#107), known once the session is ready.
    pub label_ranges: Vec<LabelRange>,
    /// The document information when it differs from the file's (#91).
    info: Option<InfoFields>,
    /// The outline as the worker has it (#94).
    pub outline: Vec<OutlineNode>,
    /// The last answer changed the outline: the Bookmarks pane reads it again. Taken by
    /// `take_outline_answered`.
    outline_answered: bool,
    /// The permissions of the file allow changing its pages (known once the session is ready).
    pub pages_allowed: bool,
    /// The last answer was the answer to a page operation: the document forgets what it waited
    /// for. Taken by `take_pages_answered`.
    pages_answered: bool,
    /// Size and time of that file: a save replaces it only while they are the same.
    pub stamp: Stamp,
    /// A click of the typewriter and an action of the pane made before the session was ready:
    /// done when it is.
    queued: Vec<Queued>,
    /// The annotation picked in the Comments pane.
    picked: Option<AnnotKey>,
    /// The comment being written in the pane.
    comment: Option<CommentDraft>,
    /// The text being typed into a form field on the page (#15).
    field_draft: Option<FieldDraft>,
    /// The comment field of this annotation is to get the focus (a note was placed, or Edit
    /// comment was chosen on the page): the shell shows the Comments pane, the pane takes it.
    pub focus_comment: Option<AnnotKey>,
    /// A sticky note being dragged to another place.
    moving: Option<Moving>,
    /// A shape being drawn or dragged on the page (#97).
    shaping: Option<shapes::Shaping>,
    /// The drawings the eraser has passed over while the button is down (#98).
    erasing: Option<shapes::Erasing>,
    /// The stamp that is being dragged (#99).
    stamping: Option<stamps::Stamping>,
    /// The annotation added next is picked, whatever it is (a pasted one).
    pick_next: bool,
    /// The next box started by a click is a callout (the Callout tool sets it).
    pub callout_next: bool,
    /// Where the Attach File tool was clicked; the program asks for the file.
    pub attach_at: Option<crate::tools::PagePos>,
    /// The last press of the Sticky Note tool ended writing a comment: its click places no note.
    swallow_note: bool,
    /// The last press closed a box or cleared the selection: its click makes no new box.
    swallow_click: bool,
    /// Answers of the worker that changed the document: a new value means the recovery copy is old (#62).
    pub revision: u64,
    /// The document was recovered (#62): it differs from its file until it is saved, whatever the
    /// session says.
    pub restored: bool,
}

/// What the file on disk has of the document: the annotations and the pages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    notes: BTreeMap<AnnotKey, Annot>,
    pages: PageState,
    info: Option<InfoFields>,
    outline: Vec<OutlineNode>,
}

/// How much memory the history of one document may take.
const HISTORY_BYTES: usize = 4 * 1024 * 1024;

impl Default for DocEdit {
    fn default() -> Self {
        Self {
            phase: Phase::Off,
            failure: None,
            notes: BTreeMap::new(),
            restricted: HashMap::new(),
            active: Active::Idle,
            history: UndoStack::new(HISTORY_BYTES),
            waiting: VecDeque::new(),
            sent_keys: VecDeque::new(),
            pending: HashMap::new(),
            outbox: Vec::new(),
            callout_next: false,
            attach_at: None,
            saved: Saved::default(),
            pages: PageState::default(),
            label_ranges: Vec::new(),
            info: None,
            outline: Vec::new(),
            outline_answered: false,
            pages_allowed: true,
            pages_answered: false,
            stamp: None,
            queued: Vec::new(),
            picked: None,
            comment: None,
            field_draft: None,
            focus_comment: None,
            moving: None,
            shaping: None,
            erasing: None,
            stamping: None,
            pick_next: false,
            swallow_note: false,
            swallow_click: false,
            revision: 0,
            restored: false,
        }
    }
}

/// The font a change gets instead of its own (see [`DocEdit::take_outbox`]).
fn replacement(
    waiting: &Waiting,
    font: &str,
    replace: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    matches!(waiting, Waiting::Change(_))
        .then(|| replace(font))
        .flatten()
}

impl DocEdit {
    /// The changes to send to the worker now, in this order. Each one is answered with
    /// [`answered`](Self::answered), in the same order. `replace` names the font to use instead
    /// of one that is not installed (`None`: it is). It is asked for new changes only: undo and
    /// redo go back to values as they were, which may need no font at all.
    pub fn take_outbox(&mut self, replace: impl Fn(&str) -> Option<String>) -> Vec<Out> {
        let mut sent = Vec::new();
        for (mut out, waiting) in std::mem::take(&mut self.outbox) {
            if let Out::Apply { changes } = &mut out {
                for change in changes {
                    if let Some(name) = change.after.as_mut().and_then(Annot::font_mut)
                        && let Some(font) = replacement(&waiting, name, &replace)
                    {
                        *name = font;
                    }
                }
            }
            if let Out::Import(items) = &mut out {
                for item in items {
                    if let Some(name) = xfdf::font_of(item) {
                        let font = replace(&name).unwrap_or(name);
                        xfdf::set_font(item, &font);
                    }
                }
            }
            let keys = match &out {
                Out::Apply { changes } => changes.iter().filter_map(|c| c.key).collect(),
                Out::Hide(_) | Out::Pages(_) | Out::Info(_) | Out::Outline(_) | Out::Import(_) => {
                    Vec::new()
                }
            };
            self.sent_keys.push_back(keys);
            self.waiting.push_back(waiting);
            sent.push(out);
        }
        sent
    }

    /// The fonts [`take_outbox`](Self::take_outbox) would send changes with. They have to be
    /// read before the outbox is taken.
    pub fn outbox_fonts(&self, replace: impl Fn(&str) -> Option<String>) -> Vec<String> {
        let mut fonts = Vec::new();
        for (out, waiting) in &self.outbox {
            if let Out::Import(items) = out {
                // The last, empty name stands for the font of the boxes that have none.
                let names = items.iter().filter_map(xfdf::font_of);
                let named = names.chain([String::new()]);
                let replaced = named.map(|n| replace(&n).unwrap_or(n));
                fonts.extend(replaced.filter(|n| !n.is_empty()));
            }
            let Out::Apply { changes } = out else {
                continue;
            };
            for name in changes.iter().filter_map(|c| c.after.as_ref()?.font()) {
                // A field that was never filled has no font.
                if name.is_empty() {
                    continue;
                }
                let replaced = replacement(waiting, name, &replace);
                fonts.push(replaced.unwrap_or_else(|| name.to_owned()));
            }
        }
        fonts
    }

    /// The box that is being typed or is selected (`Some(None)`: a new one being typed).
    pub fn target(&self) -> Option<Option<AnnotKey>> {
        match &self.active {
            Active::Typing(draft) => Some(draft.key),
            Active::Selected(key) => Some(Some(*key)),
            _ => None,
        }
    }

    /// The pages as the worker has them; before the session is there the document has the pages of
    /// its file (`count` of them).
    pub fn pages_or_identity(&self, count: usize) -> PageState {
        if self.pages.len() == count {
            self.pages.clone()
        } else {
            PageState::identity(count)
        }
    }

    /// A box or a comment is picked: the Delete key belongs to it.
    pub fn has_selection(&self) -> bool {
        self.picked.is_some() || !matches!(self.active, Active::Idle)
    }

    /// There are changes that were not sent yet.
    pub fn has_outbox(&self) -> bool {
        !self.outbox.is_empty() || self.field_waits()
    }

    /// A form field was filled before the session was there: its change is not made yet.
    fn field_waits(&self) -> bool {
        self.queued.iter().any(|q| matches!(q, Queued::Field(..)))
    }

    pub fn note(&self, key: AnnotKey) -> Option<&FreeText> {
        self.notes.get(&key).and_then(|n| n.annot.as_text())
    }

    pub fn editable(&self, key: AnnotKey) -> bool {
        self.notes
            .get(&key)
            .is_some_and(|n| n.access == Access::Full)
    }

    /// The session is there.
    pub fn ready(&mut self, info: EditInfo) {
        let waiting = self.erasing.take();
        self.phase = Phase::Ready;
        self.stamp = info.stamp;
        self.pages = info.pages;
        self.label_ranges = info.label_ranges;
        self.pages_allowed = info.pages_allowed;
        self.outline = info.outline;
        self.outline_answered = true;
        self.restricted = info
            .annots
            .iter()
            .filter(|a| a.access != Access::Full)
            .map(|a| (a.key, a.access))
            .collect();
        self.notes = info
            .annots
            .into_iter()
            .map(|a| {
                let note = Note {
                    annot: a.annot,
                    access: a.access,
                    meta: a.meta,
                };
                (a.key, note)
            })
            .collect();
        self.saved = self.current();
        // A drag of the eraser made before the session was there is applied now.
        if let Some(erasing) = waiting {
            self.erase_replay(erasing);
        }
    }

    /// The text boxes as the worker has them now (as far as it answered).
    pub fn current(&self) -> Saved {
        Saved {
            notes: self
                .notes
                .iter()
                .map(|(&key, n)| (key, n.annot.clone()))
                .collect(),
            pages: self.pages.clone(),
            info: self.info.clone(),
            outline: self.outline.clone(),
        }
    }

    /// The file on disk has these boxes now.
    pub fn mark_saved(&mut self, saved: Saved, stamp: Stamp) {
        self.saved = saved;
        self.restored = false;
        self.stamp = stamp;
    }

    /// Closing the document would lose something: a box differs from the file, a change is on
    /// its way, or a box being typed says something new. Undoing everything is clean again.
    pub fn unsaved(&self) -> bool {
        let typed = match &self.active {
            Active::Typing(draft) if draft.key.is_none() => !draft.note.text.trim().is_empty(),
            Active::Typing(draft) => draft.note != draft.before,
            _ => false,
        };
        let on_its_way = self
            .outbox
            .iter()
            .map(|(_, waiting)| waiting)
            .chain(&self.waiting)
            .any(|waiting| !matches!(waiting, Waiting::Hide));
        let differs = self.restored
            || self.notes.len() != self.saved.notes.len()
            || self.pages != self.saved.pages
            || self.info != self.saved.info
            || self.outline != self.saved.outline
            || self
                .notes
                .iter()
                .any(|(key, n)| self.saved.notes.get(key) != Some(&n.annot));
        typed
            || self.comment_unsaved()
            || self.field_unsaved()
            || self.field_waits()
            || on_its_way
            || differs
    }

    /// Sends what is being written (Save, Print, closing): the text box being typed, and the
    /// comment of the pane, which stays open.
    pub fn finish_all(&mut self) {
        self.finish_typing();
        self.finish_field();
        self.commit_comment();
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

    /// Forgets everything that waited for the session (it could not be read).
    pub fn drop_queued(&mut self) {
        self.queued.clear();
        self.field_draft = None;
    }

    /// Something waits for the session.
    pub fn has_queued(&self) -> bool {
        // A text typed into a field needs the session as much as a click does (#15).
        !self.queued.is_empty() || (self.phase != Phase::Ready && self.field_draft.is_some())
    }

    /// Remembers a click for when the session is ready (the last one only).
    pub fn queue(&mut self, page: usize, x: f32, y: f32) {
        self.queued.retain(|q| !matches!(q, Queued::Click(..)));
        self.queued.push(Queued::Click(page, x, y));
    }

    fn change(&mut self, key: Option<AnnotKey>, after: Option<Annot>) {
        self.change_group(vec![Change { key, after }]);
    }

    /// Queues changes the user made as one.
    fn change_group(&mut self, changes: Vec<Change>) {
        // What was typed: the text of a box, a comment that is new.
        let texts: Vec<&str> = changes
            .iter()
            .filter_map(|c| {
                let after = c.after.as_ref()?;
                if let Some(text) = after.as_text() {
                    return Some(text.text.as_str());
                }
                // What was typed into a field.
                if let Annot::Field(field) = after {
                    let old = c.key.and_then(|k| self.latest(k));
                    let new = !matches!(old, Some(Annot::Field(f)) if f.value == field.value);
                    return (new && !field.value.is_empty()).then_some(field.value.as_str());
                }
                let before = c.key.and_then(|k| self.latest(k));
                let new = before.is_none_or(|b| b.comment() != after.comment());
                (new && !after.comment().trim().is_empty()).then_some(after.comment())
            })
            .collect();
        let lost = (!texts.is_empty()).then(|| texts.join("\n"));
        self.push_apply(changes, Waiting::Change(lost));
    }

    /// Queues a request that changes annotations and remembers the values it asks for.
    fn push_apply(&mut self, changes: Vec<Change>, waiting: Waiting) {
        // The pages are about to change: what is asked now names pages as they were.
        if self.pages_pending() && !matches!(waiting, Waiting::Undo(_) | Waiting::Redo(_)) {
            return;
        }
        for change in &changes {
            if let Some(key) = change.key {
                self.pending.insert(key, change.after.clone());
            }
        }
        self.outbox.push((Out::Apply { changes }, waiting));
    }

    /// An annotation as the last change asked for it has it (also before the answer); `None`
    /// when there is none or it is being deleted.
    fn latest(&self, key: AnnotKey) -> Option<&Annot> {
        match self.pending.get(&key) {
            Some(value) => value.as_ref(),
            None => self.notes.get(&key).map(|n| &n.annot),
        }
    }

    /// A request still queued or on its way changes `key`.
    fn changing(&self, key: AnnotKey) -> bool {
        let queued = self.outbox.iter().any(|(out, _)| match out {
            Out::Apply { changes } => changes.iter().any(|c| c.key == Some(key)),
            Out::Hide(_) | Out::Pages(_) | Out::Info(_) | Out::Outline(_) | Out::Import(_) => false,
        });
        queued || self.sent_keys.iter().any(|keys| keys.contains(&key))
    }

    /// Adds the comments of an XFDF file; queued until the session is ready.
    pub fn import(&mut self, items: Vec<crate::pdf::xfdf::Item>) {
        if items.is_empty() {
            return;
        }
        if self.phase != Phase::Ready {
            self.queued.push(comments::Queued::Import(items));
            return;
        }
        self.finish_all();
        self.outbox
            .push((Out::Import(items), Waiting::Change(None)));
    }

    fn hide(&mut self, key: Option<AnnotKey>) {
        self.outbox.push((Out::Hide(key), Waiting::Hide));
    }

    /// An operation on the pages is queued or on its way.
    pub fn pages_pending(&self) -> bool {
        let queued = self
            .outbox
            .iter()
            .any(|(out, _)| matches!(out, Out::Pages(_)));
        let sent = self.waiting.iter().any(|waiting| match waiting {
            Waiting::Pages => true,
            Waiting::Undo(step) | Waiting::Redo(step) => step.pages.is_some(),
            _ => false,
        });
        queued || sent
    }

    /// Asks for an operation on the pages (view indexes). It waits for the session when there is
    /// none yet. `false`: refused, something is on its way (nothing is lost: the user tries
    /// again).
    pub fn request_pages(&mut self, op: PageOp) -> bool {
        if self.phase != Phase::Ready {
            self.queued.retain(|q| !matches!(q, Queued::Pages(_)));
            self.queued.push(Queued::Pages(op));
            return true;
        }
        self.finish_all();
        // A box being typed was sent first; now the pages go.
        if !self.settled_but_typing() {
            return false;
        }
        self.outbox.push((Out::Pages(op), Waiting::Pages));
        true
    }

    /// The slot id of the page at the view index `page`. A document whose session is not there
    /// yet is as the file has it: the slot is the index.
    pub fn slot_of(&self, page: usize) -> crate::pdf::edit::PageId {
        self.pages.order.get(page).copied().unwrap_or(page)
    }

    /// Where the page with the slot id `slot` is now; `None` when it was deleted.
    pub fn view_of_slot(&self, slot: crate::pdf::edit::PageId) -> Option<usize> {
        if self.pages.order.is_empty() {
            return Some(slot);
        }
        self.pages.order.iter().position(|&s| s == slot)
    }

    /// Asks for new document information (#91). `false`: refused, something is on its way.
    pub fn request_info(&mut self, fields: InfoFields) -> bool {
        self.finish_all();
        if self.phase != Phase::Ready || !self.settled_but_typing() {
            return false;
        }
        self.outbox.push((Out::Info(fields), Waiting::Info));
        true
    }

    /// Asks for a new outline (#94). `false`: refused, something is on its way.
    pub fn request_outline(&mut self, tree: Vec<OutlineNode>) -> bool {
        self.finish_all();
        if self.phase != Phase::Ready || !self.settled_but_typing() {
            return false;
        }
        self.outbox.push((Out::Outline(tree), Waiting::Outline));
        true
    }

    /// The last answer changed the outline (or the session became ready): the Bookmarks pane
    /// reads it again. Reading it resets it.
    pub fn take_outline_answered(&mut self) -> bool {
        std::mem::take(&mut self.outline_answered)
    }

    /// The last answer was that of a page operation (also a refused one): the pictures and
    /// requests that named pages are of no use. Reading it resets it.
    pub fn take_pages_answered(&mut self) -> bool {
        std::mem::take(&mut self.pages_answered)
    }

    /// Nothing is on its way except what the finished box and comment put into the outbox.
    fn settled_but_typing(&self) -> bool {
        self.waiting.is_empty()
            && self
                .outbox
                .iter()
                .all(|(out, _)| matches!(out, Out::Apply { .. } | Out::Hide(_)))
    }

    /// Nothing is on its way: the history is complete.
    pub fn settled(&self) -> bool {
        self.waiting.is_empty() && self.outbox.is_empty() && !self.field_waits()
    }

    /// How many bytes the history may keep (`Config::undo_budget_mb`).
    pub fn set_history_budget(&mut self, bytes: usize) {
        self.history.set_budget(bytes);
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo(&mut self) {
        self.finish_typing();
        self.finish_comment();
        if !self.settled() {
            return;
        }
        if let Some(step) = self.history.pop_undo() {
            self.deselect();
            if let Some(change) = &step.info {
                let out = Out::Info(change.before.clone());
                self.outbox.push((out, Waiting::Undo(step)));
                return;
            }
            if let Some(change) = &step.outline {
                let out = Out::Outline(change.before.clone());
                self.outbox.push((out, Waiting::Undo(step)));
                return;
            }
            if let Some(change) = &step.pages {
                let op = PageOp::Set(change.before.clone());
                self.outbox.push((Out::Pages(op), Waiting::Undo(step)));
                return;
            }
            let changes = step.changes.iter().rev();
            let changes = changes
                .map(|c| Change {
                    key: Some(c.key),
                    after: c.before.clone(),
                })
                .collect();
            self.push_apply(changes, Waiting::Undo(step));
        }
    }

    pub fn redo(&mut self) {
        self.finish_typing();
        self.finish_comment();
        if !self.settled() {
            return;
        }
        if let Some(step) = self.history.pop_redo() {
            self.deselect();
            if let Some(change) = &step.info {
                let out = Out::Info(change.after.clone());
                self.outbox.push((out, Waiting::Redo(step)));
                return;
            }
            if let Some(change) = &step.outline {
                let out = Out::Outline(change.after.clone());
                self.outbox.push((out, Waiting::Redo(step)));
                return;
            }
            if let Some(change) = &step.pages {
                let op = PageOp::Set(change.after.clone());
                self.outbox.push((Out::Pages(op), Waiting::Redo(step)));
                return;
            }
            let changes = step
                .changes
                .iter()
                .map(|c| Change {
                    key: Some(c.key),
                    after: c.after.clone(),
                })
                .collect();
            self.push_apply(changes, Waiting::Redo(step));
        }
    }

    /// The answer to the oldest request. A refused change returns its text, so that it is not
    /// lost.
    pub fn answered(&mut self, result: &Result<Edited, EditError>) -> Option<String> {
        let waiting = self.waiting.pop_front();
        let keys = self.sent_keys.pop_front().unwrap_or_default();
        // The values asked for are now in `notes` (or were refused), unless a later request
        // changes them again.
        for key in keys {
            if !self.changing(key) {
                self.pending.remove(&key);
            }
        }
        self.pages_answered |= matches!(&waiting, Some(Waiting::Pages))
            || matches!(&waiting, Some(Waiting::Undo(s) | Waiting::Redo(s)) if s.pages.is_some());
        let Ok(edited) = result else {
            // A refused paste must not pick whatever is added next.
            self.pick_next = false;
            match waiting {
                Some(Waiting::Undo(step)) => self.history.push_undo(step),
                Some(Waiting::Redo(step)) => self.history.push_redo(step),
                Some(Waiting::Change(text)) => {
                    // The comment being written was not taken: it is new again.
                    self.comment_refused();
                    return text;
                }
                _ => {}
            }
            return None;
        };
        self.revision += 1;
        if let Some(change) = &edited.outline {
            self.outline = change.after.clone();
            self.outline_answered = true;
            match waiting {
                Some(Waiting::Undo(step)) => self.history.push_redo(step),
                Some(Waiting::Redo(step)) => self.history.push_undo(step),
                Some(Waiting::Outline) if change.before != change.after => {
                    self.history.push(Step {
                        changes: Vec::new(),
                        pages: None,
                        info: None,
                        outline: Some((**change).clone()),
                    });
                }
                _ => {}
            }
            return None;
        }
        if let Some(change) = &edited.info {
            self.info = (change.after != change.base).then(|| change.after.clone());
            match waiting {
                Some(Waiting::Undo(step)) => self.history.push_redo(step),
                Some(Waiting::Redo(step)) => self.history.push_undo(step),
                Some(Waiting::Info) if change.before != change.after => {
                    self.history.push(Step {
                        changes: Vec::new(),
                        pages: None,
                        info: Some((**change).clone()),
                        outline: None,
                    });
                }
                _ => {}
            }
            return None;
        }
        if let Some(done) = &edited.reorganised {
            self.reorganised(done);
            match waiting {
                Some(Waiting::Undo(step)) => self.history.push_redo(step),
                Some(Waiting::Redo(step)) => self.history.push_undo(step),
                Some(Waiting::Pages) => self.history.push(Step {
                    changes: Vec::new(),
                    pages: Some(done.change.clone()),
                    info: None,
                    outline: None,
                }),
                _ => {}
            }
            return None;
        }
        if edited.applied.is_empty() {
            return None;
        }
        for applied in &edited.applied {
            self.take(applied);
        }
        for (key, meta) in &edited.meta {
            if let Some(note) = self.notes.get_mut(key) {
                note.meta = meta.clone();
            }
        }
        let placed = matches!(waiting, Some(Waiting::Place));
        match waiting {
            Some(Waiting::Undo(step)) => self.history.push_redo(step),
            Some(Waiting::Redo(step)) => self.history.push_undo(step),
            Some(Waiting::Change(_) | Waiting::Place) => {
                let changes: Vec<Applied> = edited
                    .applied
                    .iter()
                    .filter(|c| c.before != c.after)
                    .cloned()
                    .collect();
                if !changes.is_empty() {
                    self.history.push(Step {
                        changes,
                        pages: None,
                        info: None,
                        outline: None,
                    });
                }
                // A new shape stays picked, to move or restyle it. Not a drawing: the next
                // stroke may start on it.
                if let [one] = &edited.applied[..]
                    && one.before.is_none()
                    && (std::mem::take(&mut self.pick_next)
                        || matches!(&one.after, Some(Annot::Shape(s)) if s.kind() != ShapeKind::Pencil)
                        || matches!(one.after, Some(Annot::Stamp(_))))
                    && self.comment.is_none()
                {
                    self.picked = Some(one.key);
                }
                // A new box stays selected, to move or restyle it.
                if let [one] = &edited.applied[..]
                    && one.before.is_none()
                    && one.after.as_ref().and_then(Annot::as_text).is_some()
                    && matches!(self.active, Active::Idle)
                {
                    self.active = Active::Selected(one.key);
                }
            }
            Some(Waiting::Hide | Waiting::Pages | Waiting::Info | Waiting::Outline) | None => {}
        }
        // Not on redo: only a note just placed takes the focus.
        if placed && let [one] = &edited.applied[..] {
            self.begin_comment(one.key);
            self.focus_comment = Some(one.key);
        }
        None
    }

    /// The pages changed: the annotations are those of the pages as they are now.
    fn reorganised(&mut self, done: &Reorganised) {
        self.pages = done.change.after.clone();
        self.label_ranges.clone_from(&done.label_ranges);
        self.restricted = done
            .annots
            .iter()
            .filter(|a| a.access != Access::Full)
            .map(|a| (a.key, a.access))
            .collect();
        self.notes = done
            .annots
            .iter()
            .map(|a| {
                let note = Note {
                    annot: a.annot.clone(),
                    access: a.access,
                    meta: a.meta.clone(),
                };
                (a.key, note)
            })
            .collect();
        self.active = Active::Idle;
        self.shaping = None;
        self.erasing = None;
        self.stamping = None;
        if self
            .picked
            .is_some_and(|key| !self.notes.contains_key(&key))
        {
            self.picked = None;
        }
        if self
            .comment
            .as_ref()
            .is_some_and(|draft| !self.notes.contains_key(&draft.key))
        {
            self.comment = None;
        }
    }

    /// The session could not be prepared: what waited for it is dropped.
    pub fn fail(&mut self, error: EditError) {
        self.erasing = None;
        self.failure = Some(error);
    }

    /// One annotation as the worker has it now.
    fn take(&mut self, applied: &Applied) {
        match &applied.after {
            Some(annot) => {
                let access = self.restricted.get(&applied.key).copied();
                let access = access.unwrap_or(Access::Full);
                // The answer brings the new time (and the parent of a reply that comes back).
                let meta = self
                    .notes
                    .remove(&applied.key)
                    .map(|n| n.meta)
                    .unwrap_or_default();
                let note = Note {
                    annot: annot.clone(),
                    access,
                    meta,
                };
                self.notes.insert(applied.key, note);
            }
            None => {
                self.notes.remove(&applied.key);
                if self.picked == Some(applied.key) {
                    self.picked = None;
                }
                if self.comment.as_ref().is_some_and(|d| d.key == applied.key) {
                    self.comment = None;
                }
                if matches!(self.active, Active::Selected(k) if k == applied.key) {
                    self.active = Active::Idle;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "editing_tests.rs"]
mod tests;
