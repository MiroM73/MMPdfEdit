//! Cropping pages (#104). The crop box of a page is part of [`PageState`], like its turn, so undo,
//! redo and the unsaved mark need nothing of their own; `EditSession::tail` writes `/CropBox` and
//! leaves `/MediaBox` alone. Positions of annotations count from the corner of the visible box, so
//! an entry remembers the box it was made in and is moved by [`EditSession::crop_shift`] when
//! another one is in force.

use lopdf::Object;

use super::{EditSession, Entry, PageId, PageState};
use crate::pdf::annot::{Annot, PageGeometry, UserRect};
use crate::pdf::text::TextRect;

/// A crop box in thousandths of a point of user space (so that states compare exactly).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropRect([i32; 4]);

/// The smallest width and height a page can be cropped to, in points.
pub const MIN_CROP: f32 = 3.0;

impl CropRect {
    pub fn new(r: UserRect) -> Self {
        Self([r.x0, r.y0, r.x1, r.y1].map(|v| (v * 1000.0).round() as i32))
    }

    pub fn rect(self) -> UserRect {
        let [x0, y0, x1, y1] = self.0.map(|v| v as f32 / 1000.0);
        UserRect { x0, y0, x1, y1 }
    }

    /// The array of `/CropBox`.
    pub(super) fn object(self) -> Object {
        let r = self.rect();
        Object::Array([r.x0, r.y0, r.x1, r.y1].map(Object::from).to_vec())
    }

    /// Whether both are the same box, as far as a file can tell.
    fn near(self, other: Self) -> bool {
        self.0.iter().zip(other.0).all(|(a, b)| (a - b).abs() <= 10)
    }
}

impl EditSession {
    /// The state of a [`super::PageOp::SetBox`]; `None` when no page would change.
    pub(super) fn cropped_state(&self, boxes: &[(PageId, Option<TextRect>)]) -> Option<PageState> {
        let mut next = self.state.clone();
        for &(slot, keep) in boxes {
            if self.view_of(slot).is_none() {
                continue;
            }
            let page = &self.pages[slot];
            let rect = match keep {
                Some(view) => {
                    let shown = self.shown_geometry(slot);
                    let (width, height) = shown.view_size();
                    let inside = TextRect {
                        x0: view.x0.max(0.0),
                        y0: view.y0.max(0.0),
                        x1: view.x1.min(width),
                        y1: view.y1.min(height),
                    };
                    if inside.x1 - inside.x0 < MIN_CROP || inside.y1 - inside.y0 < MIN_CROP {
                        continue;
                    }
                    shown.rect_to_user(inside)
                }
                None => page.media,
            };
            let rect = CropRect::new(rect);
            if rect.near(CropRect::new(page.geometry.visible)) {
                next.crop.remove(&slot);
            } else {
                next.crop.insert(slot, rect);
            }
        }
        (next != self.state).then_some(next)
    }

    /// How far the positions of an entry are moved to fit the crop box now in force: 0 when it was
    /// made in that box.
    pub(super) fn crop_shift(&self, entry: &Entry) -> (f32, f32) {
        let now = self.state.crop.get(&entry.page).copied();
        if now == entry.crop {
            return (0.0, 0.0);
        }
        let page = &self.pages[entry.page];
        let then: PageGeometry = page.framed(entry.turn, entry.crop).geometry;
        let shown = page.framed(entry.turn, now).geometry;
        let (x, y) = then.to_user(0.0, 0.0);
        shown.to_view(x, y)
    }
}

/// Brings a value given in the positions of the box now in force back to those of its entry.
/// `have` are the values the entry holds: a value that is one of them moved (the comment may
/// differ) takes its exact positions, which moving back and forth could miss by a rounding.
pub(super) fn unshift(annot: &mut Annot, shift: (f32, f32), have: [Option<&Annot>; 2]) {
    if shift == (0.0, 0.0) {
        return;
    }
    for held in have.into_iter().flatten() {
        let mut moved = held.clone();
        moved.translate(shift.0, shift.1);
        moved.set_page(annot.page());
        let mut same = held.clone();
        same.set_page(annot.page());
        if *annot == moved {
            *annot = same;
            return;
        }
        if moved.same_look(annot) {
            let comment = annot.comment().to_owned();
            same.set_comment(comment);
            *annot = same;
            return;
        }
    }
    annot.translate(-shift.0, -shift.1);
}
