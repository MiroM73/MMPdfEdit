//! Placing, moving and resizing stamps on the page (#99). A stamp is dragged here and becomes one
//! change when the button goes up.

use super::{DocEdit, Phase};
use crate::pdf::PageSize;
use crate::pdf::annot::{Access, Annot};
use crate::pdf::edit::AnnotKey;
use crate::pdf::shape::{Grab, Point};
use crate::pdf::stamp::{Stamp, normalised, placed, same_angle};
use crate::tools::stamps::StampChoice;

/// A stamp under the pointer while the button is down.
#[derive(Clone, Debug)]
pub(super) struct Stamping {
    key: AnnotKey,
    grab: Grab,
    from: Point,
    before: Stamp,
    now: Stamp,
}

impl DocEdit {
    /// A stamp and whether it may be moved and resized.
    pub fn stamp(&self, key: AnnotKey) -> Option<(&Stamp, bool)> {
        let Annot::Stamp(stamp) = self.latest(key)? else {
            return None;
        };
        let full = self
            .notes
            .get(&key)
            .is_some_and(|n| n.access == Access::Full);
        Some((stamp, full))
    }

    /// The picked stamp when it may be changed: its handles are shown.
    pub fn picked_stamp(&self) -> Option<(AnnotKey, &Stamp)> {
        let key = self.picked?;
        let (stamp, full) = self.stamp(key)?;
        full.then_some((key, stamp))
    }

    /// A handle of the picked stamp at a point, else a stamp there that may be moved.
    pub fn stamp_grab_at(
        &self,
        page: usize,
        x: f32,
        y: f32,
        reach: f32,
    ) -> Option<(AnnotKey, Grab)> {
        if let Some((key, stamp)) = self.picked_stamp()
            && stamp.page == page
            && let Some(grab) = stamp.handle_at(x, y, reach)
        {
            return Some((key, grab));
        }
        let key = self.hit_comment(page, x, y)?;
        let (_, full) = self.stamp(key)?;
        full.then_some((key, Grab::Move))
    }

    /// The button went down with the Stamp tool: on a handle or a stamp it starts dragging it.
    pub fn stamp_press(&mut self, page: usize, x: f32, y: f32, reach: f32) {
        self.stamping = None;
        if self.phase == Phase::Ready
            && let Some((key, grab)) = self.stamp_grab_at(page, x, y, reach)
        {
            self.pick(Some(key));
            if let Some((stamp, _)) = self.stamp(key) {
                let before = stamp.clone();
                self.stamping = Some(Stamping {
                    key,
                    grab,
                    from: (x, y),
                    now: before.clone(),
                    before,
                });
            }
        }
    }

    pub fn stamp_drag(&mut self, page: usize, x: f32, y: f32, size: PageSize) {
        if let Some(s) = &mut self.stamping
            && s.before.page == page
        {
            let (dx, dy) = (x - s.from.0, y - s.from.1);
            s.now = s.before.dragged(s.grab, dx, dy, (size.width, size.height));
        }
    }

    pub fn stamp_release(&mut self) {
        if let Some(s) = self.stamping.take()
            && s.now != s.before
        {
            self.change(Some(s.key), Some(Annot::Stamp(s.now)));
        }
    }

    pub fn cancel_stamp(&mut self) -> bool {
        self.stamping.take().is_some()
    }

    /// The stamp being dragged, to outline it over the page.
    pub fn stamping(&self) -> Option<&Stamp> {
        self.stamping.as_ref().map(|s| &s.now)
    }

    /// The picked stamp turned to `angle` about its middle, on a page of `size`: one change. The
    /// turned stamp is moved only as far as it takes to keep it on the page.
    pub fn turn_stamp(&mut self, key: AnnotKey, angle: f32, size: PageSize) {
        let Some((stamp, true)) = self.stamp(key) else {
            return;
        };
        if !stamp.can_turn() || same_angle(stamp.angle, angle) {
            return;
        }
        let mut after = stamp.clone();
        after.angle = normalised(angle);
        let b = after.bounds();
        let dx = 0.0f32.min(size.width - b.x1).max(-b.x0);
        let dy = 0.0f32.min(size.height - b.y1).max(-b.y0);
        after.rect.x0 += dx;
        after.rect.x1 += dx;
        after.rect.y0 += dy;
        after.rect.y1 += dy;
        self.change(Some(key), Some(Annot::Stamp(after)));
    }

    /// A new stamp of the chosen kind (of its natural size) centred at a point of a page of `size`.
    pub fn place_stamp(&mut self, page: usize, at: Point, size: PageSize, choice: StampChoice) {
        let angle = normalised(choice.angle);
        self.pick(None);
        self.add(vec![Annot::Stamp(Stamp {
            page,
            rect: placed(choice.natural, angle, at, (size.width, size.height)),
            opacity: choice.opacity,
            comment: String::new(),
            look: choice.look,
            angle,
        })]);
    }
}
