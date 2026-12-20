//! Marks for redaction (#108) in the document: drawing one with the Mark Area tool, moving and
//! resizing it, adding the marks of a text and taking all of them away. They are annotations like
//! the others, so undo, saving and the Comments pane need nothing of their own.

use super::comments::Queued;
use super::{DocEdit, Phase};
use crate::pdf::PageSize;
use crate::pdf::annot::{Access, Annot};
use crate::pdf::edit::AnnotKey;
use crate::pdf::redactmark::RedactMark;
use crate::pdf::shape::{Geometry, Grab, Point, ShapeKind, drawn};
use crate::pdf::text::{TextLine, TextRect};

/// A mark drawn smaller than this (points) is a slip of the hand.
const MIN_DRAWN: f32 = 3.0;

/// A mark under the pointer while the button is down.
#[derive(Clone, Debug)]
pub(super) enum Marking {
    Drawing {
        from: Point,
        now: RedactMark,
    },
    Changing {
        key: AnnotKey,
        grab: Grab,
        from: Point,
        before: RedactMark,
        now: RedactMark,
    },
}

fn one(page: usize, rect: TextRect) -> RedactMark {
    RedactMark::new(page, vec![TextLine::from(rect)])
}

impl DocEdit {
    /// The marks of the document as they are now, with what may be done with each.
    pub fn redactions(&self) -> impl Iterator<Item = (AnnotKey, &RedactMark, Access)> {
        self.notes.iter().filter_map(|(&key, note)| {
            let Annot::Redact(mark) = self.latest(key)? else {
                return None;
            };
            Some((key, mark, note.access))
        })
    }

    fn mark_of(&self, key: AnnotKey) -> Option<&RedactMark> {
        let (_, mark, access) = self.redactions().find(|(k, ..)| *k == key)?;
        (access == Access::Full).then_some(mark)
    }

    /// The picked mark when it may be changed: its handles are shown.
    pub fn picked_redaction(&self) -> Option<(AnnotKey, &RedactMark)> {
        let key = self.picked?;
        Some((key, self.mark_of(key)?))
    }

    /// What of which mark is at a point: of the picked one first, within `reach` of its handles.
    pub fn redaction_at(
        &self,
        page: usize,
        x: f32,
        y: f32,
        reach: f32,
    ) -> Option<(AnnotKey, Grab)> {
        if let Some((key, mark)) = self.picked_redaction()
            && mark.page == page
            && let Some(grab) = mark.grab_at(x, y, reach)
        {
            return Some((key, grab));
        }
        let key = self.hit_comment(page, x, y)?;
        self.mark_of(key)?;
        Some((key, Grab::Move))
    }

    /// The button went down with the Mark Area tool: on a mark it starts dragging it, elsewhere a
    /// new one (which waits for the edit session when there is none yet).
    pub fn redact_press(&mut self, page: usize, x: f32, y: f32, reach: f32) {
        self.marking = None;
        if self.phase == Phase::Ready
            && let Some((key, grab)) = self.redaction_at(page, x, y, reach)
        {
            self.pick(Some(key));
            if let Some(before) = self.mark_of(key).cloned() {
                self.marking = Some(Marking::Changing {
                    key,
                    grab,
                    from: (x, y),
                    now: before.clone(),
                    before,
                });
            }
            return;
        }
        let nothing = TextRect {
            x0: x,
            y0: y,
            x1: x,
            y1: y,
        };
        self.marking = Some(Marking::Drawing {
            from: (x, y),
            now: one(page, nothing),
        });
    }

    /// The pointer moved with the button down, over `page` of `size`.
    pub fn redact_drag(&mut self, page: usize, x: f32, y: f32, size: PageSize) {
        let size = (size.width, size.height);
        match &mut self.marking {
            Some(Marking::Drawing { from, now }) if now.page == page => {
                let shape = drawn(ShapeKind::Rectangle, *from, (x, y), size, false);
                if let Geometry::Rectangle(rect) = shape {
                    *now = one(page, rect);
                }
            }
            Some(Marking::Changing {
                grab,
                from,
                before,
                now,
                ..
            }) if before.page == page => {
                *now = before.dragged(*grab, x - from.0, y - from.1, size);
            }
            _ => {}
        }
    }

    /// The button went up after a drag: one change.
    pub fn redact_release(&mut self) {
        match self.marking.take() {
            Some(Marking::Drawing { now, .. }) => {
                let r = now.bounds();
                if r.x1 - r.x0 >= MIN_DRAWN && r.y1 - r.y0 >= MIN_DRAWN {
                    self.pick(None);
                    self.add(vec![Annot::Redact(now)]);
                }
            }
            Some(Marking::Changing {
                key, before, now, ..
            }) if now.quads != before.quads => self.change(Some(key), Some(Annot::Redact(now))),
            _ => {}
        }
    }

    /// A press without a drag, or Escape: nothing is drawn or moved.
    pub fn cancel_redact(&mut self) -> bool {
        self.marking.take().is_some()
    }

    /// The mark being drawn or dragged.
    pub fn redacting(&self) -> Option<&RedactMark> {
        match self.marking.as_ref()? {
            Marking::Drawing { now, .. } | Marking::Changing { now, .. } => Some(now),
        }
    }

    /// Adds marks as one step; queued until the session is ready.
    pub fn add_redactions(&mut self, marks: Vec<RedactMark>) {
        let usable = marks.into_iter().filter(|m| !m.is_empty());
        self.add(usable.map(Annot::Redact).collect());
    }

    /// Takes every mark away that may be deleted, as one step; done once the session is ready.
    pub fn remove_redactions(&mut self) {
        if self.phase != Phase::Ready {
            self.queued.retain(|q| !matches!(q, Queued::NoRedactions));
            self.queued.push(Queued::NoRedactions);
            return;
        }
        self.finish_typing();
        let keys: Vec<AnnotKey> = self.redactions().map(|(key, ..)| key).collect();
        self.delete_comments(&keys);
    }
}
