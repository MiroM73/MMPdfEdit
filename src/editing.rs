//! What the typewriter does with the pointer and the keys (#12): selecting, moving, resizing and
//! typing text boxes, and undo / redo. Pure: it keeps the UI's picture of the annotations of one
//! document and puts the changes to ask of the PDF worker into an outbox.
//!
//! All positions are view coordinates of a page (points, origin top left, y down).

use std::collections::{BTreeMap, HashSet, VecDeque};

use crate::pdf::PageSize;
use crate::pdf::annot::{FreeText, PADDING};
use crate::pdf::appearance::Font;
use crate::pdf::edit::{AnnotKey, EditError, EditInfo, Edited, Stamp};
use crate::pdf::text::TextRect;
use crate::undo::{Cost, UndoStack};

/// A box is never made smaller than this (points).
const MIN_WIDTH: f32 = 16.0;
const MIN_HEIGHT: f32 = 8.0;

/// The style of new boxes.
#[derive(Clone, Debug)]
pub struct Style {
    pub font: Font,
    pub size: f32,
    pub color: [u8; 3],
}

/// A change of the style chosen in the style bar.
#[derive(Clone, Debug)]
pub enum Restyle {
    Font(Font),
    Size(f32),
    Color([u8; 3]),
}

/// What of a box is dragged: the whole box, or its edges (-1 = left / top, 1 = right / bottom).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle {
    pub x: i8,
    pub y: i8,
}

impl Handle {
    pub const MOVE: Handle = Handle { x: 0, y: 0 };
    /// The eight resize handles.
    pub const RESIZE: [Handle; 8] = [
        Handle { x: -1, y: -1 },
        Handle { x: 0, y: -1 },
        Handle { x: 1, y: -1 },
        Handle { x: -1, y: 0 },
        Handle { x: 1, y: 0 },
        Handle { x: -1, y: 1 },
        Handle { x: 0, y: 1 },
        Handle { x: 1, y: 1 },
    ];

    /// Where the handle sits on a box.
    pub fn at(self, r: TextRect) -> (f32, f32) {
        let pick = |side: i8, a: f32, b: f32| match side {
            -1 => a,
            1 => b,
            _ => (a + b) / 2.0,
        };
        (pick(self.x, r.x0, r.x1), pick(self.y, r.y0, r.y1))
    }

    /// The box after the handle was dragged by (`dx`, `dy`), kept on the page.
    pub fn drag(self, r: TextRect, dx: f32, dy: f32, page: PageSize) -> TextRect {
        if self == Self::MOVE {
            let dx = dx.clamp(-r.x0, (page.width - r.x1).max(-r.x0));
            let dy = dy.clamp(-r.y0, (page.height - r.y1).max(-r.y0));
            return TextRect {
                x0: r.x0 + dx,
                y0: r.y0 + dy,
                x1: r.x1 + dx,
                y1: r.y1 + dy,
            };
        }
        let mut new = r;
        match self.x {
            -1 => new.x0 = (r.x0 + dx).max(0.0).min(r.x1 - MIN_WIDTH),
            1 => new.x1 = (r.x1 + dx).min(page.width).max(r.x0 + MIN_WIDTH),
            _ => {}
        }
        match self.y {
            -1 => new.y0 = (r.y0 + dy).max(0.0).min(r.y1 - MIN_HEIGHT),
            1 => new.y1 = (r.y1 + dy).min(page.height).max(r.y0 + MIN_HEIGHT),
            _ => {}
        }
        new
    }
}

/// A text box being typed.
#[derive(Clone, Debug)]
pub struct Draft {
    /// `None` for a new box.
    pub key: Option<AnnotKey>,
    pub note: FreeText,
    /// The value when typing began.
    before: FreeText,
    /// The font of the text, set by the UI once it is loaded.
    pub font: Option<Font>,
    /// A new box that is cut to the width of its text when it is finished.
    auto_width: bool,
}

impl Draft {
    /// The part of the box the editor takes on the page: a new box reaches to the edge of the
    /// page (that is where its lines wrap), but only the text and some room after it count.
    pub fn visible_rect(&self) -> TextRect {
        let mut r = self.note.rect;
        if let Some(font) = self.font.as_ref().filter(|_| self.auto_width) {
            let note = &self.note;
            let widest = font.widest_line(&note.text, note.size, note.text_width());
            r.x1 =
                r.x1.min(r.x0 + widest + 2.0 * note.inset() + 2.0 * note.size);
        }
        r
    }
}

#[derive(Debug, Default)]
pub enum Active {
    #[default]
    Idle,
    Selected(AnnotKey),
    Dragging {
        key: AnnotKey,
        handle: Handle,
        from: (f32, f32),
        start: TextRect,
        now: TextRect,
    },
    Typing(Box<Draft>),
}

/// A change to ask of the worker.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Apply {
        key: Option<AnnotKey>,
        after: Option<FreeText>,
    },
    Hide(Option<AnnotKey>),
}

/// One step of the history: the annotation `key` was `before` and became `after`.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub key: AnnotKey,
    pub before: Option<FreeText>,
    pub after: Option<FreeText>,
}

impl Cost for Step {
    fn bytes(&self) -> usize {
        let note = |n: &Option<FreeText>| n.as_ref().map_or(0, |n| n.text.len() + n.font.len());
        std::mem::size_of::<Step>() + note(&self.before) + note(&self.after)
    }
}

/// What an answer of the worker belongs to; the answers arrive in the order of the requests.
#[derive(Debug)]
enum Waiting {
    /// The text that would be lost if the change is refused.
    Change(Option<String>),
    Undo(Step),
    Redo(Step),
    Hide,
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
    note: FreeText,
    editable: bool,
}

pub struct DocEdit {
    pub phase: Phase,
    /// Why the file could not be prepared for editing.
    pub failure: Option<EditError>,
    notes: BTreeMap<AnnotKey, Note>,
    /// Annotations that can only be deleted (also after the deletion was undone).
    locked: HashSet<AnnotKey>,
    pub active: Active,
    history: UndoStack<Step>,
    waiting: VecDeque<Waiting>,
    outbox: Vec<(Out, Waiting)>,
    /// The text boxes as the file on disk has them.
    saved: Saved,
    /// Size and time of that file: a save replaces it only while they are the same.
    pub stamp: Stamp,
    /// A click made before the session was ready: done when it is.
    queued: Option<(usize, f32, f32)>,
    /// The last press closed a box or cleared the selection: its click makes no new box.
    swallow_click: bool,
}

/// The text boxes of a document, as they are written to its file.
pub type Saved = BTreeMap<AnnotKey, FreeText>;

/// How much memory the history of one document may take.
const HISTORY_BYTES: usize = 4 * 1024 * 1024;

impl Default for DocEdit {
    fn default() -> Self {
        Self {
            phase: Phase::Off,
            failure: None,
            notes: BTreeMap::new(),
            locked: HashSet::new(),
            active: Active::Idle,
            history: UndoStack::new(HISTORY_BYTES),
            waiting: VecDeque::new(),
            outbox: Vec::new(),
            saved: Saved::new(),
            stamp: None,
            queued: None,
            swallow_click: false,
        }
    }
}

/// The font a change gets instead of its own (see [`DocEdit::take_outbox`]).
fn replacement(
    waiting: &Waiting,
    note: &FreeText,
    replace: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    matches!(waiting, Waiting::Change(_))
        .then(|| replace(&note.font))
        .flatten()
}

fn contains(r: TextRect, x: f32, y: f32) -> bool {
    (r.x0..=r.x1).contains(&x) && (r.y0..=r.y1).contains(&y)
}

impl DocEdit {
    /// The changes to send to the worker now, in this order. Each one is answered with
    /// [`answered`](Self::answered), in the same order. `replace` names the font to use instead
    /// of one that is not installed (`None`: it is). It is asked for new changes only: undo and
    /// redo go back to values as they were, which may need no font at all.
    pub fn take_outbox(&mut self, replace: impl Fn(&str) -> Option<String>) -> Vec<Out> {
        let mut sent = Vec::new();
        for (mut out, waiting) in std::mem::take(&mut self.outbox) {
            if let Out::Apply {
                after: Some(note), ..
            } = &mut out
                && let Some(font) = replacement(&waiting, note, &replace)
            {
                note.font = font;
            }
            self.waiting.push_back(waiting);
            sent.push(out);
        }
        sent
    }

    /// The fonts [`take_outbox`](Self::take_outbox) would send changes with. They have to be
    /// read before the outbox is taken.
    pub fn outbox_fonts(&self, replace: impl Fn(&str) -> Option<String>) -> Vec<String> {
        self.outbox
            .iter()
            .filter_map(|(out, waiting)| match out {
                Out::Apply {
                    after: Some(note), ..
                } => Some(replacement(waiting, note, &replace).unwrap_or(note.font.clone())),
                _ => None,
            })
            .collect()
    }

    /// The box that is being typed or is selected (`Some(None)`: a new one being typed).
    pub fn target(&self) -> Option<Option<AnnotKey>> {
        match &self.active {
            Active::Typing(draft) => Some(draft.key),
            Active::Selected(key) => Some(Some(*key)),
            _ => None,
        }
    }

    /// There are changes that were not sent yet.
    pub fn has_outbox(&self) -> bool {
        !self.outbox.is_empty()
    }

    pub fn note(&self, key: AnnotKey) -> Option<&FreeText> {
        self.notes.get(&key).map(|n| &n.note)
    }

    pub fn editable(&self, key: AnnotKey) -> bool {
        self.notes.get(&key).is_some_and(|n| n.editable)
    }

    /// The box on top at a point.
    pub fn hit(&self, page: usize, x: f32, y: f32) -> Option<AnnotKey> {
        self.notes
            .iter()
            .rev()
            .find(|(_, n)| n.note.page == page && contains(n.note.rect, x, y))
            .map(|(&key, _)| key)
    }

    /// The selected box and the resize handle of it within `reach` of a point.
    pub fn handle_at(&self, page: usize, x: f32, y: f32, reach: f32) -> Option<Handle> {
        let Active::Selected(key) = self.active else {
            return None;
        };
        let note = self.note(key).filter(|n| n.page == page)?;
        if !self.editable(key) {
            return None;
        }
        Handle::RESIZE.into_iter().find(|h| {
            let (hx, hy) = h.at(note.rect);
            (hx - x).abs() <= reach && (hy - y).abs() <= reach
        })
    }

    /// The session is there.
    pub fn ready(&mut self, info: EditInfo) {
        self.phase = Phase::Ready;
        self.stamp = info.stamp;
        self.locked = info
            .annots
            .iter()
            .filter(|a| !a.editable)
            .map(|a| a.key)
            .collect();
        self.notes = info
            .annots
            .into_iter()
            .map(|a| {
                let note = Note {
                    note: a.note,
                    editable: a.editable,
                };
                (a.key, note)
            })
            .collect();
        self.saved = self.current();
    }

    /// The text boxes as the worker has them now (as far as it answered).
    pub fn current(&self) -> Saved {
        self.notes
            .iter()
            .map(|(&key, n)| (key, n.note.clone()))
            .collect()
    }

    /// The file on disk has these boxes now.
    pub fn mark_saved(&mut self, saved: Saved, stamp: Stamp) {
        self.saved = saved;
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
        let differs = self.notes.len() != self.saved.len()
            || self
                .notes
                .iter()
                .any(|(key, n)| self.saved.get(key) != Some(&n.note));
        typed || on_its_way || differs
    }

    /// The click that waited for the session, if any.
    pub fn take_queued(&mut self) -> Option<(usize, f32, f32)> {
        self.queued.take()
    }

    pub fn has_queued(&self) -> bool {
        self.queued.is_some()
    }

    /// Remembers a click for when the session is ready.
    pub fn queue(&mut self, page: usize, x: f32, y: f32) {
        self.queued = Some((page, x, y));
    }

    pub fn press(&mut self, page: usize, x: f32, y: f32, reach: f32) {
        self.swallow_click = false;
        if let Active::Typing(draft) = &self.active {
            if draft.note.page == page && contains(draft.visible_rect(), x, y) {
                return;
            }
            self.finish_typing();
            self.swallow_click = true;
        }
        let handle = self.handle_at(page, x, y, reach);
        let selected = match self.active {
            Active::Selected(key) => Some(key),
            _ => None,
        };
        let target = match (handle, selected) {
            (Some(handle), Some(key)) => Some((key, handle)),
            _ => self.hit(page, x, y).map(|key| (key, Handle::MOVE)),
        };
        match target {
            Some((key, handle)) => {
                let Some(rect) = self.note(key).map(|n| n.rect) else {
                    return;
                };
                self.swallow_click = true;
                self.active = Active::Dragging {
                    key,
                    handle,
                    from: (x, y),
                    start: rect,
                    now: rect,
                };
            }
            None => {
                if selected.is_some() {
                    self.swallow_click = true;
                }
                self.active = Active::Idle;
            }
        }
    }

    pub fn drag(&mut self, page: usize, x: f32, y: f32, size: PageSize) {
        let Active::Dragging {
            key,
            handle,
            from,
            start,
            now,
        } = &mut self.active
        else {
            return;
        };
        let same_page = self.notes.get(key).is_some_and(|n| n.note.page == page);
        if same_page && !self.locked.contains(key) {
            *now = handle.drag(*start, x - from.0, y - from.1, size);
        }
    }

    /// The button went up after a drag or a click.
    pub fn release(&mut self) {
        let Active::Dragging {
            key, start, now, ..
        } = self.active
        else {
            return;
        };
        self.active = Active::Selected(key);
        if now != start
            && let Some(note) = self.note(key)
        {
            let after = FreeText {
                rect: now,
                ..note.clone()
            };
            self.change(Some(key), Some(after));
        }
    }

    /// A click (press and release without a drag): on an empty place it starts a new box.
    pub fn click(&mut self, page: usize, x: f32, y: f32, style: &Style, size: PageSize) {
        self.release();
        if self.swallow_click || !matches!(self.active, Active::Idle) {
            return;
        }
        let line = style.font.line_height(style.size);
        let left = (x - PADDING).clamp(0.0, (size.width - MIN_WIDTH).max(0.0));
        let top = (y - line / 2.0 - PADDING).max(0.0);
        let note = FreeText {
            page,
            rect: TextRect {
                x0: left,
                y0: top,
                x1: size.width.max(left + MIN_WIDTH),
                y1: top + line + 2.0 * PADDING,
            },
            text: String::new(),
            font: style.font.name().to_owned(),
            size: style.size,
            color: style.color,
            fill: None,
            border: None,
        };
        self.active = Active::Typing(Box::new(Draft {
            key: None,
            before: note.clone(),
            note,
            font: Some(style.font.clone()),
            auto_width: true,
        }));
    }

    /// A double click on a box starts typing in it.
    pub fn double_click(&mut self, page: usize, x: f32, y: f32) {
        self.release();
        if let Some(key) = self.hit(page, x, y) {
            self.start_typing(key);
        }
    }

    pub fn start_typing(&mut self, key: AnnotKey) {
        if !self.editable(key) {
            self.active = Active::Selected(key);
            return;
        }
        let Some(note) = self.note(key).cloned() else {
            return;
        };
        self.hide(Some(key));
        self.active = Active::Typing(Box::new(Draft {
            key: Some(key),
            before: note.clone(),
            note,
            font: None,
            auto_width: false,
        }));
    }

    /// Ends typing: one change with the whole result. An empty new box is dropped, an emptied one
    /// is deleted.
    pub fn finish_typing(&mut self) {
        if !matches!(self.active, Active::Typing(_)) {
            return;
        }
        let Active::Typing(draft) = std::mem::take(&mut self.active) else {
            return;
        };
        let Draft {
            key,
            mut note,
            before,
            font,
            auto_width,
        } = *draft;
        let empty = note.text.trim().is_empty();
        match key {
            None if empty => {}
            None => {
                if auto_width && let Some(font) = font {
                    let widest = font.widest_line(&note.text, note.size, note.text_width());
                    // A little to spare, or rounding wraps the last word.
                    let width = widest + 2.0 * note.inset() + 1.0;
                    note.rect.x1 = note.rect.x1.min(note.rect.x0 + width.max(MIN_WIDTH));
                }
                self.change(None, Some(note));
            }
            Some(key) if empty => {
                self.change(Some(key), None);
            }
            Some(key) => {
                if note == before {
                    self.hide(None);
                } else {
                    self.change(Some(key), Some(note));
                }
                self.active = Active::Selected(key);
            }
        }
    }

    pub fn delete_selected(&mut self) {
        if let Active::Selected(key) = self.active {
            self.active = Active::Idle;
            self.change(Some(key), None);
        }
    }

    pub fn deselect(&mut self) {
        if matches!(self.active, Active::Selected(_) | Active::Dragging { .. }) {
            self.active = Active::Idle;
        }
    }

    /// A choice in the style bar changes the box being typed or the selected one.
    pub fn restyle(&mut self, change: &Restyle) {
        let apply = |note: &mut FreeText| match change {
            Restyle::Font(font) => note.font = font.name().to_owned(),
            Restyle::Size(size) => note.size = *size,
            Restyle::Color(color) => note.color = *color,
        };
        match &mut self.active {
            Active::Typing(draft) => {
                apply(&mut draft.note);
                if let Restyle::Font(font) = change {
                    draft.font = Some(font.clone());
                }
            }
            Active::Selected(key) => {
                let key = *key;
                if let Some(old) = self.note(key).filter(|_| self.editable(key)) {
                    let mut new = old.clone();
                    apply(&mut new);
                    if new != *old {
                        self.change(Some(key), Some(new));
                    }
                }
            }
            _ => {}
        }
    }

    fn change(&mut self, key: Option<AnnotKey>, after: Option<FreeText>) {
        let text = after.as_ref().map(|n| n.text.clone());
        self.outbox
            .push((Out::Apply { key, after }, Waiting::Change(text)));
    }

    fn hide(&mut self, key: Option<AnnotKey>) {
        self.outbox.push((Out::Hide(key), Waiting::Hide));
    }

    /// Nothing is on its way: the history is complete.
    fn settled(&self) -> bool {
        self.waiting.is_empty() && self.outbox.is_empty()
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
        if !self.settled() {
            return;
        }
        if let Some(step) = self.history.pop_undo() {
            self.deselect();
            let out = Out::Apply {
                key: Some(step.key),
                after: step.before.clone(),
            };
            self.outbox.push((out, Waiting::Undo(step)));
        }
    }

    pub fn redo(&mut self) {
        self.finish_typing();
        if !self.settled() {
            return;
        }
        if let Some(step) = self.history.pop_redo() {
            self.deselect();
            let out = Out::Apply {
                key: Some(step.key),
                after: step.after.clone(),
            };
            self.outbox.push((out, Waiting::Redo(step)));
        }
    }

    /// The answer to the oldest request. A refused change returns its text, so that it is not
    /// lost.
    pub fn answered(&mut self, result: &Result<Edited, EditError>) -> Option<String> {
        let waiting = self.waiting.pop_front();
        let Ok(edited) = result else {
            match waiting {
                Some(Waiting::Undo(step)) => self.history.push_undo(step),
                Some(Waiting::Redo(step)) => self.history.push_redo(step),
                Some(Waiting::Change(text)) => return text,
                _ => {}
            }
            return None;
        };
        let applied = edited.applied.as_ref()?;
        match &applied.after {
            Some(note) => {
                let editable = !self.locked.contains(&applied.key);
                let note = Note {
                    note: note.clone(),
                    editable,
                };
                self.notes.insert(applied.key, note);
            }
            None => {
                self.notes.remove(&applied.key);
                if matches!(self.active, Active::Selected(k) if k == applied.key) {
                    self.active = Active::Idle;
                }
            }
        }
        match waiting {
            Some(Waiting::Undo(step)) => self.history.push_redo(step),
            Some(Waiting::Redo(step)) => self.history.push_undo(step),
            Some(Waiting::Change(_)) => {
                let step = Step {
                    key: applied.key,
                    before: applied.before.clone(),
                    after: applied.after.clone(),
                };
                if step.before != step.after {
                    self.history.push(step);
                }
                // A new box stays selected, to move or restyle it.
                if applied.before.is_none() && matches!(self.active, Active::Idle) {
                    self.active = Active::Selected(applied.key);
                }
            }
            Some(Waiting::Hide) | None => {}
        }
        None
    }
}

#[cfg(test)]
#[path = "editing_tests.rs"]
mod tests;
