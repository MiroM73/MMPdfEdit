//! Cut, copy, paste and duplicate of comments (#101): which can be copied and where a pasted one
//! goes (pure), and what the document does with them. The clipboard itself is in
//! `app/clipboard.rs`.

use super::DocEdit;
use crate::pdf::PageSize;
use crate::pdf::annot::{Access, Annot};
use crate::pdf::attach::AttachedFile;
use crate::pdf::edit::{AnnotKey, Listing};
use crate::pdf::shape::{Geometry, Point};
use crate::pdf::stamp::StampLook;
use crate::pdf::text::TextRect;

/// How far (points) a duplicate lies from the comment it was made of.
pub const DUPLICATE_SHIFT: f32 = 12.0;

/// Whether a comment can be copied. `same_document`: to be pasted where it comes from. A stamp
/// that keeps the appearance of its file can only stay in that file, and what we cannot write
/// again (a kind we do not draw, a look we only keep) is not copied.
pub fn copyable(annot: &Annot, access: Access, same_document: bool) -> bool {
    access == Access::Full
        && match annot {
            Annot::Text(_) | Annot::Markup(_) | Annot::Note(_) | Annot::Shape(_) => true,
            Annot::Stamp(stamp) => match stamp.look {
                StampLook::Kept(appearance) => same_document && appearance.is_some(),
                StampLook::Image(_) | StampLook::Text { .. } => true,
            },
            Annot::Attachment(file) => match file.file {
                AttachedFile::Kept { .. } => same_document,
                AttachedFile::New { .. } => true,
            },
            Annot::Other(_) | Annot::Field(_) | Annot::Link(_) => false,
        }
}

/// Moves the annotation. A note that was a reply stands on its own.
fn translate(annot: &mut Annot, dx: f32, dy: f32) {
    let rect = |r: &mut TextRect| {
        r.x0 += dx;
        r.x1 += dx;
        r.y0 += dy;
        r.y1 += dy;
    };
    let point = |p: &mut Point| {
        p.0 += dx;
        p.1 += dy;
    };
    match annot {
        Annot::Text(text) => {
            rect(&mut text.rect);
            if let Some(callout) = &mut text.callout {
                point(&mut callout.end);
                point(&mut callout.knee);
            }
        }
        Annot::Attachment(file) => rect(&mut file.rect),
        Annot::Note(note) => {
            note.parent = None;
            rect(&mut note.rect);
        }
        Annot::Markup(markup) => markup.quads.iter_mut().for_each(|q| rect(&mut q.rect)),
        Annot::Shape(shape) => match &mut shape.geometry {
            Geometry::Rectangle(r) | Geometry::Oval(r) => rect(r),
            Geometry::Line { from, to, .. } => {
                point(from);
                point(to);
            }
            Geometry::Ink(strokes) => strokes.iter_mut().flatten().for_each(point),
        },
        Annot::Stamp(stamp) => rect(&mut stamp.rect),
        Annot::Other(_) | Annot::Field(_) | Annot::Link(_) => {}
    }
}

/// The shift that brings `bounds` as near to being moved by `wanted` as the page allows.
fn kept_on_page(bounds: TextRect, wanted: (f32, f32), size: PageSize) -> (f32, f32) {
    let clamp = |d: f32, low: f32, high: f32| d.min(high).max(low);
    (
        clamp(wanted.0, -bounds.x0, size.width - bounds.x1),
        clamp(wanted.1, -bounds.y0, size.height - bounds.y1),
    )
}

/// A copy for `page`, its middle at `at` as far as the page of `size` allows.
pub fn placed_at(annot: &Annot, page: usize, at: Point, size: PageSize) -> Annot {
    let b = annot.bounds();
    let wanted = (at.0 - (b.x0 + b.x1) / 2.0, at.1 - (b.y0 + b.y1) / 2.0);
    let (dx, dy) = kept_on_page(b, wanted, size);
    let mut copy = annot.clone();
    copy.set_page(page);
    translate(&mut copy, dx, dy);
    copy
}

/// A copy a little below and to the right of the comment (above or left at the edge of the page).
pub fn duplicate(annot: &Annot, size: PageSize) -> Annot {
    let b = annot.bounds();
    let side = |low: f32, high: f32, room: f32| {
        let fits = high + DUPLICATE_SHIFT <= room || low < DUPLICATE_SHIFT;
        if fits {
            DUPLICATE_SHIFT
        } else {
            -DUPLICATE_SHIFT
        }
    };
    let wanted = (side(b.x0, b.x1, size.width), side(b.y0, b.y1, size.height));
    let (dx, dy) = kept_on_page(b, wanted, size);
    let mut copy = annot.clone();
    translate(&mut copy, dx, dy);
    copy
}

impl DocEdit {
    /// The comment (or text box) the clipboard commands work on: the picked one.
    pub fn clipboard_target(&self) -> Option<AnnotKey> {
        self.picked.or(match self.active {
            super::Active::Selected(key) => Some(key),
            _ => None,
        })
    }

    /// The picked comment with what may be done with it, also while only the pane's list of the
    /// file is there.
    pub fn clipboard_annot<'a>(
        &'a self,
        listed: Option<&'a Listing>,
    ) -> Option<(AnnotKey, &'a Annot, Access)> {
        let key = self.clipboard_target()?;
        let (annot, access, _) = self.access_listed(listed, key)?;
        Some((key, annot, access))
    }

    /// Adds a copy; it is picked once it is there.
    pub fn paste(&mut self, annot: Annot) {
        self.deselect();
        self.pick(None);
        self.pick_next = true;
        self.add(vec![annot]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::annot::{Markup, MarkupKind, StickyNote};
    use crate::pdf::shape::{Shape, ShapeStyle};
    use crate::pdf::stamp::Stamp;
    use crate::pdf::text::{TextDir, TextLine};

    const PAGE: PageSize = PageSize {
        width: 200.0,
        height: 100.0,
    };

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
        TextRect { x0, y0, x1, y1 }
    }

    fn stamp(look: StampLook) -> Annot {
        Annot::Stamp(Stamp {
            page: 0,
            rect: rect(10.0, 10.0, 30.0, 20.0),
            opacity: 1.0,
            comment: String::new(),
            look,
        })
    }

    #[test]
    fn what_can_be_copied() {
        let kept = stamp(StampLook::Kept(Some((5, 0))));
        assert!(copyable(&kept, Access::Full, true));
        assert!(!copyable(&kept, Access::Full, false), "not to another file");
        assert!(!copyable(&stamp(StampLook::Kept(None)), Access::Full, true));
        assert!(!copyable(&kept, Access::Comment, true));
    }

    #[test]
    fn a_pasted_comment_is_where_asked_and_on_the_page() {
        let note = Annot::Note(StickyNote {
            page: 3,
            rect: rect(10.0, 10.0, 30.0, 30.0),
            color: [0; 3],
            comment: "c".into(),
            parent: Some(7),
            state: String::new(),
        });
        let Annot::Note(pasted) = placed_at(&note, 1, (100.0, 50.0), PAGE) else {
            panic!("another kind");
        };
        assert_eq!((pasted.page, pasted.parent), (1, None));
        assert_eq!(pasted.rect, rect(90.0, 40.0, 110.0, 60.0));
        let corner = placed_at(&note, 0, (999.0, -5.0), PAGE).bounds();
        assert_eq!(corner, rect(180.0, 0.0, 200.0, 20.0));
    }

    #[test]
    fn a_duplicate_is_beside_its_original() {
        let line = Annot::Shape(Shape {
            page: 0,
            geometry: Geometry::Ink(vec![vec![(50.0, 50.0), (60.0, 60.0)]]),
            style: ShapeStyle::default(),
            comment: String::new(),
        });
        let (a, b) = (line.bounds(), duplicate(&line, PAGE).bounds());
        assert_eq!((b.x0 - a.x0, b.y0 - a.y0), (12.0, 12.0));
        let marked = Annot::Markup(Markup {
            page: 0,
            kind: MarkupKind::Highlight,
            color: [0; 3],
            quads: vec![TextLine {
                rect: rect(150.0, 85.0, 195.0, 98.0),
                dir: TextDir::Right,
            }],
            comment: String::new(),
        });
        // At the edge it goes the other way.
        assert_eq!(
            duplicate(&marked, PAGE).bounds(),
            rect(138.0, 73.0, 183.0, 86.0)
        );
    }
}
