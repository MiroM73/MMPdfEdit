//! Stamps (#99): a picture or a framed text placed on a page. Their data and the geometry of
//! placing, picking and resizing them (pure; view coordinates as everywhere).

use std::sync::Arc;

use super::appearance::Font;
use super::picture::EncodedImage;
use super::shape::{Grab, HIT_SLOP, Point, drag_box};
use super::text::TextRect;

/// The shortest side a stamp can be made.
const MIN_STAMP: f32 = 8.0;

/// The size of the large letters of a text stamp that was not resized, and of its second line.
pub const LABEL_SIZE: f32 = 24.0;
pub const LINE_SIZE: f32 = 9.0;
const PADDING: f32 = 8.0;
/// How wide the frame of a text stamp is.
pub const FRAME: f32 = 2.5;

#[derive(Clone, Debug, PartialEq)]
pub enum StampLook {
    /// A picture put there in this session.
    Image(Arc<EncodedImage>),
    /// A framed text made in this session.
    Text {
        label: String,
        /// Smaller, under the label (date and name); may be empty.
        line: String,
        color: [u8; 3],
        /// PostScript name.
        font: String,
    },
    /// The appearance the file has (its object): it is kept, and fitted into the box. A copy in
    /// the same file uses it too. `None` when it is not an object of its own.
    Kept(Option<(u32, u16)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stamp {
    pub page: usize,
    pub rect: TextRect,
    /// 0 (not there) to 1.
    pub opacity: f32,
    pub comment: String,
    pub look: StampLook,
}

impl Stamp {
    pub fn hit(&self, x: f32, y: f32) -> bool {
        let r = self.rect;
        x >= r.x0 - HIT_SLOP && x <= r.x1 + HIT_SLOP && y >= r.y0 - HIT_SLOP && y <= r.y1 + HIT_SLOP
    }

    /// The corners it is resized by (the sides keep their ratio, so there are no others).
    pub fn handles(&self) -> [(Grab, Point); 4] {
        let r = self.rect;
        [
            (Grab::Side { x: -1, y: -1 }, (r.x0, r.y0)),
            (Grab::Side { x: 1, y: -1 }, (r.x1, r.y0)),
            (Grab::Side { x: -1, y: 1 }, (r.x0, r.y1)),
            (Grab::Side { x: 1, y: 1 }, (r.x1, r.y1)),
        ]
    }

    /// The handle within `reach` of a point.
    pub fn handle_at(&self, x: f32, y: f32, reach: f32) -> Option<Grab> {
        self.handles()
            .into_iter()
            .find(|(_, at)| (at.0 - x).abs() <= reach && (at.1 - y).abs() <= reach)
            .map(|(grab, _)| grab)
    }

    /// The stamp after `grab` was dragged by (`dx`, `dy`) on a page of `size`.
    pub fn dragged(&self, grab: Grab, dx: f32, dy: f32, size: (f32, f32)) -> Stamp {
        let mut after = self.clone();
        let r = self.rect;
        after.rect = match grab {
            Grab::Side { x, y } => {
                let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
                let wanted = drag_box(r, grab, dx, dy, size);
                // The corner opposite the handle stays where it is.
                let anchor = (
                    if x < 0 { r.x1 } else { r.x0 },
                    if y < 0 { r.y1 } else { r.y0 },
                );
                let room_x = if x < 0 { anchor.0 } else { size.0 - anchor.0 };
                let room_y = if y < 0 { anchor.1 } else { size.1 - anchor.1 };
                let most = (room_x / w).min(room_y / h);
                let least = (MIN_STAMP / w.min(h)).min(most);
                let scale = ((wanted.x1 - wanted.x0) / w)
                    .max((wanted.y1 - wanted.y0) / h)
                    .min(most)
                    .max(least);
                let other = (
                    anchor.0 + f32::from(x) * w * scale,
                    anchor.1 + f32::from(y) * h * scale,
                );
                TextRect {
                    x0: anchor.0.min(other.0),
                    y0: anchor.1.min(other.1),
                    x1: anchor.0.max(other.0),
                    y1: anchor.1.max(other.1),
                }
            }
            _ => drag_box(r, Grab::Move, dx, dy, size),
        };
        after
    }
}

/// The box of a new stamp of `natural` size centred at `at`: on the page, and at most as large
/// as half of it.
pub fn placed(natural: (f32, f32), at: Point, page: (f32, f32)) -> TextRect {
    let (w, h) = (natural.0.max(1.0), natural.1.max(1.0));
    let scale = 1.0f32.min(page.0 / 2.0 / w).min(page.1 / 2.0 / h);
    let (w, h) = (w * scale, h * scale);
    let x0 = (at.0 - w / 2.0).min(page.0 - w).max(0.0);
    let y0 = (at.1 - h / 2.0).min(page.1 - h).max(0.0);
    TextRect {
        x0,
        y0,
        x1: x0 + w,
        y1: y0 + h,
    }
}

/// The size a picture of these pixels has on paper at 96 dots per inch.
pub fn picture_size(pixels: (u32, u32)) -> (f32, f32) {
    (pixels.0 as f32 * 0.75, pixels.1 as f32 * 0.75)
}

/// Where the lines of a text stamp stand, in the size it has when it was not resized; heights are
/// measured from the bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextLayout {
    pub width: f32,
    pub height: f32,
    pub label: Point,
    pub line: Point,
}

pub fn text_layout(font: &Font, label: &str, line: &str) -> TextLayout {
    let wide = |text: &str, size| font.widest_line(text, size, f32::MAX);
    let (label_width, line_width) = (wide(label, LABEL_SIZE), wide(line, LINE_SIZE));
    let width = label_width.max(line_width) + 2.0 * PADDING + 2.0 * FRAME;
    let below = if line.is_empty() {
        0.0
    } else {
        font.line_height(LINE_SIZE)
    };
    let height = font.line_height(LABEL_SIZE) + below + 2.0 * PADDING;
    let face = font.face();
    // The part of the size under the baseline.
    let descent = -f32::from(face.descender()) / f32::from(face.units_per_em());
    TextLayout {
        width,
        height,
        label: (
            (width - label_width) / 2.0,
            PADDING + below + descent * LABEL_SIZE,
        ),
        line: ((width - line_width) / 2.0, PADDING + descent * LINE_SIZE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: (f32, f32) = (200.0, 100.0);

    fn stamp(x0: f32, y0: f32, x1: f32, y1: f32) -> Stamp {
        Stamp {
            page: 0,
            rect: TextRect { x0, y0, x1, y1 },
            opacity: 1.0,
            comment: String::new(),
            look: StampLook::Kept(None),
        }
    }

    #[test]
    fn a_new_stamp_is_on_the_page_and_not_larger_than_half_of_it() {
        let small = placed((40.0, 20.0), (100.0, 50.0), PAGE);
        assert_eq!(small, stamp(80.0, 40.0, 120.0, 60.0).rect);
        let corner = placed((40.0, 20.0), (199.0, 1.0), PAGE);
        assert_eq!(corner, stamp(160.0, 0.0, 200.0, 20.0).rect);
        let huge = placed((1000.0, 1000.0), (0.0, 0.0), PAGE);
        assert_eq!(huge, stamp(0.0, 0.0, 50.0, 50.0).rect);
    }

    #[test]
    fn resizing_keeps_the_ratio_and_the_page() {
        let s = stamp(20.0, 20.0, 60.0, 40.0);
        let corner = Grab::Side { x: 1, y: 1 };
        // The larger of the two movements counts.
        assert_eq!(
            s.dragged(corner, 40.0, 0.0, PAGE).rect,
            stamp(20.0, 20.0, 100.0, 60.0).rect
        );
        // No farther than the page: 80 of height are left under the top side.
        assert_eq!(
            s.dragged(corner, 900.0, 900.0, PAGE).rect,
            stamp(20.0, 20.0, 180.0, 100.0).rect
        );
        // And not to nothing.
        assert_eq!(
            s.dragged(corner, -900.0, -900.0, PAGE).rect,
            stamp(20.0, 20.0, 36.0, 28.0).rect
        );
        let top_left = Grab::Side { x: -1, y: -1 };
        assert_eq!(
            s.dragged(top_left, -20.0, -10.0, PAGE).rect,
            stamp(0.0, 10.0, 60.0, 40.0).rect
        );
        assert_eq!(
            s.dragged(Grab::Move, -900.0, 5.0, PAGE).rect,
            stamp(0.0, 25.0, 40.0, 45.0).rect
        );
        assert_eq!(s.handle_at(61.0, 41.0, 3.0), Some(corner));
        assert!(s.hit(30.0, 30.0) && !s.hit(100.0, 30.0));
    }
}
