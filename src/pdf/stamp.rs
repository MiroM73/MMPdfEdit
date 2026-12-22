//! Stamps (#99): a picture or a framed text placed on a page. Their data and the geometry of
//! placing, picking and resizing them (pure; view coordinates as everywhere).

use std::sync::Arc;

use super::appearance::Font;
use super::picture::EncodedImage;
use super::shape::{Grab, HIT_SLOP, Point, drag_box};
use super::stamp_form::StampForm;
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
    /// An appearance that came from another document (XFDF, #135): written as a form of its own.
    Form(Arc<StampForm>),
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
    /// How far it is turned about its middle: degrees clockwise as the page is shown, `0 <= a < 360`
    /// (see [`normalised`]), 0 = upright (#132). `rect` is the box before it is turned.
    pub angle: f32,
}

/// An angle in degrees as `0 <= a < 360`; not a number is 0.
pub fn normalised(angle: f32) -> f32 {
    if !angle.is_finite() {
        return 0.0;
    }
    let a = angle.rem_euclid(360.0);
    if a >= 360.0 { 0.0 } else { a }
}

/// Whether two angles are the same turn (to a thousandth of a degree).
pub fn same_angle(a: f32, b: f32) -> bool {
    let d = (normalised(a) - normalised(b)).abs();
    d < 1e-3 || (360.0 - d) < 1e-3
}

/// The box that holds `rect` turned by `angle` degrees about its middle (axis parallel).
pub fn turned_bounds(rect: TextRect, angle: f32) -> TextRect {
    if angle == 0.0 {
        return rect;
    }
    let (s, c) = angle.to_radians().sin_cos();
    let (w, h) = (rect.x1 - rect.x0, rect.y1 - rect.y0);
    let (hx, hy) = (
        (w * c.abs() + h * s.abs()) / 2.0,
        (w * s.abs() + h * c.abs()) / 2.0,
    );
    let (cx, cy) = ((rect.x0 + rect.x1) / 2.0, (rect.y0 + rect.y1) / 2.0);
    TextRect {
        x0: cx - hx,
        y0: cy - hy,
        x1: cx + hx,
        y1: cy + hy,
    }
}

/// The unturned box whose turn by `angle` has the bounding box `bounds` (width, height of the
/// unturned box given), about the same middle.
pub fn boxed_in(bounds: TextRect, size: (f32, f32)) -> TextRect {
    let (cx, cy) = ((bounds.x0 + bounds.x1) / 2.0, (bounds.y0 + bounds.y1) / 2.0);
    TextRect {
        x0: cx - size.0 / 2.0,
        y0: cy - size.1 / 2.0,
        x1: cx + size.0 / 2.0,
        y1: cy + size.1 / 2.0,
    }
}

impl Stamp {
    /// Whether it can be turned: one that keeps an appearance needs it to be an object of its own.
    pub fn can_turn(&self) -> bool {
        !matches!(self.look, StampLook::Kept(None))
    }

    pub fn centre(&self) -> Point {
        let r = self.rect;
        ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0)
    }

    /// The box it fills on the page: that of the turned stamp.
    pub fn bounds(&self) -> TextRect {
        turned_bounds(self.rect, self.angle)
    }

    /// A point of the page in the frame of the unturned box (turned back about its middle).
    fn unturned(&self, x: f32, y: f32) -> Point {
        let (cx, cy) = self.centre();
        let (s, c) = self.angle.to_radians().sin_cos();
        let (dx, dy) = (x - cx, y - cy);
        (cx + dx * c + dy * s, cy - dx * s + dy * c)
    }

    pub fn hit(&self, x: f32, y: f32) -> bool {
        let (x, y) = if self.angle == 0.0 {
            (x, y)
        } else {
            self.unturned(x, y)
        };
        let r = self.rect;
        x >= r.x0 - HIT_SLOP && x <= r.x1 + HIT_SLOP && y >= r.y0 - HIT_SLOP && y <= r.y1 + HIT_SLOP
    }

    /// The corners it is resized by (the sides keep their ratio, so there are no others), where
    /// the turned stamp has them.
    pub fn handles(&self) -> [(Grab, Point); 4] {
        let r = self.rect;
        let (cx, cy) = self.centre();
        let (s, c) = self.angle.to_radians().sin_cos();
        let at = |x: f32, y: f32| {
            if self.angle == 0.0 {
                return (x, y);
            }
            let (dx, dy) = (x - cx, y - cy);
            (cx + dx * c - dy * s, cy + dx * s + dy * c)
        };
        [
            (Grab::Side { x: -1, y: -1 }, at(r.x0, r.y0)),
            (Grab::Side { x: 1, y: -1 }, at(r.x1, r.y0)),
            (Grab::Side { x: -1, y: 1 }, at(r.x0, r.y1)),
            (Grab::Side { x: 1, y: 1 }, at(r.x1, r.y1)),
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
        if self.angle != 0.0 {
            after.rect = match grab {
                Grab::Side { x, y } => self.resized_turned(x, y, dx, dy, size),
                _ => {
                    // The turned box stays on the page, not the unturned one.
                    let b = self.bounds();
                    let dx = dx.min(size.0 - b.x1).max(-b.x0);
                    let dy = dy.min(size.1 - b.y1).max(-b.y0);
                    TextRect {
                        x0: r.x0 + dx,
                        y0: r.y0 + dy,
                        x1: r.x1 + dx,
                        y1: r.y1 + dy,
                    }
                }
            };
            return after;
        }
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

    /// The unturned box after the corner (`x`, `y` as in `Grab::Side`) was dragged by (`dx`, `dy`):
    /// the ratio stays, the opposite corner of the turned stamp stays where it is, and the turned
    /// stamp stays on the page.
    fn resized_turned(&self, x: i8, y: i8, dx: f32, dy: f32, size: (f32, f32)) -> TextRect {
        let r = self.rect;
        let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
        let (s, c) = self.angle.to_radians().sin_cos();
        let (fx, fy) = (f32::from(x), f32::from(y));
        let turn = |lx: f32, ly: f32| (lx * c - ly * s, lx * s + ly * c);
        let (cx, cy) = self.centre();
        let away = turn(-fx * w / 2.0, -fy * h / 2.0);
        let anchor = (cx + away.0, cy + away.1);
        // The movement in the frame of the unturned box.
        let (ldx, ldy) = (dx * c + dy * s, -dx * s + dy * c);
        let wanted = ((w + fx * ldx) / w).max((h + fy * ldy) / h);
        // From the anchor to the middle, at the size it has now.
        let v = turn(fx * w / 2.0, fy * h / 2.0);
        let half = (
            (w * c.abs() + h * s.abs()) / 2.0,
            (w * s.abs() + h * c.abs()) / 2.0,
        );
        let mut most = f32::MAX;
        for (a, v, half, room) in [
            (anchor.0, v.0, half.0, size.0),
            (anchor.1, v.1, half.1, size.1),
        ] {
            if half - v > 1e-6 {
                most = most.min(a.max(0.0) / (half - v));
            }
            if half + v > 1e-6 {
                most = most.min((room - a).max(0.0) / (half + v));
            }
        }
        let least = (MIN_STAMP / w.min(h)).min(most);
        let scale = wanted.min(most).max(least);
        let (mx, my) = (anchor.0 + v.0 * scale, anchor.1 + v.1 * scale);
        TextRect {
            x0: mx - w * scale / 2.0,
            y0: my - h * scale / 2.0,
            x1: mx + w * scale / 2.0,
            y1: my + h * scale / 2.0,
        }
    }
}

/// The box of a new stamp of `natural` size turned by `angle`, its middle at `at`: the turned
/// box is on the page, and at most as large as half of it.
pub fn placed(natural: (f32, f32), angle: f32, at: Point, page: (f32, f32)) -> TextRect {
    let (w, h) = (natural.0.max(1.0), natural.1.max(1.0));
    let (s, c) = angle.to_radians().sin_cos();
    let (bw, bh) = (w * c.abs() + h * s.abs(), w * s.abs() + h * c.abs());
    let scale = 1.0f32.min(page.0 / 2.0 / bw).min(page.1 / 2.0 / bh);
    let (w, h, bw, bh) = (w * scale, h * scale, bw * scale, bh * scale);
    let x0 = (at.0 - bw / 2.0).min(page.0 - bw).max(0.0) + (bw - w) / 2.0;
    let y0 = (at.1 - bh / 2.0).min(page.1 - bh).max(0.0) + (bh - h) / 2.0;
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
            angle: 0.0,
        }
    }

    #[test]
    fn a_new_stamp_is_on_the_page_and_not_larger_than_half_of_it() {
        let small = placed((40.0, 20.0), 0.0, (100.0, 50.0), PAGE);
        assert_eq!(small, stamp(80.0, 40.0, 120.0, 60.0).rect);
        let corner = placed((40.0, 20.0), 0.0, (199.0, 1.0), PAGE);
        assert_eq!(corner, stamp(160.0, 0.0, 200.0, 20.0).rect);
        let huge = placed((1000.0, 1000.0), 0.0, (0.0, 0.0), PAGE);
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

    const ANGLES: [f32; 4] = [0.0, 30.0, 90.0, 200.0];

    fn near(a: Point, b: Point) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    fn turned(angle: f32) -> Stamp {
        Stamp {
            angle,
            ..stamp(80.0, 40.0, 120.0, 60.0)
        }
    }

    #[test]
    fn the_bounds_hold_the_turned_corners() {
        for angle in ANGLES {
            let s = turned(angle);
            let b = s.bounds();
            for (_, (x, y)) in s.handles() {
                assert!(x >= b.x0 - 0.01 && x <= b.x1 + 0.01, "{angle}");
                assert!(y >= b.y0 - 0.01 && y <= b.y1 + 0.01, "{angle}");
            }
            // The middle stays and the corners are as far from it as before.
            assert!(near(
                ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0),
                (100.0, 50.0)
            ));
            for (_, (x, y)) in s.handles() {
                let d = ((x - 100.0).powi(2) + (y - 50.0).powi(2)).sqrt();
                assert!((d - 500.0f32.sqrt()).abs() < 0.01, "{angle}");
            }
        }
        let quarter = turned(90.0).bounds();
        assert!(near(
            (quarter.x1 - quarter.x0, quarter.y1 - quarter.y0),
            (20.0, 40.0)
        ));
        // A quarter turn clockwise: the top left corner goes to the top right.
        assert!(near(turned(90.0).handles()[0].1, (110.0, 30.0)));
    }

    #[test]
    fn a_turned_stamp_is_hit_where_it_is() {
        let s = turned(90.0);
        // The unturned box is 40 wide and 20 high; turned it is 20 wide and 40 high.
        assert!(s.hit(100.0, 31.0) && s.hit(100.0, 69.0));
        assert!(!s.hit(85.0, 50.0) && !s.hit(115.0, 50.0));
        let s = turned(30.0);
        assert!(s.hit(100.0, 50.0));
        // The corner of the bounding box is empty.
        let b = s.bounds();
        assert!(!s.hit(b.x0 + 0.5, b.y0 + 0.5) && !s.hit(b.x1 - 0.5, b.y1 - 0.5));
        let corner = s.handles()[3].1;
        assert_eq!(
            s.handle_at(corner.0 + 1.0, corner.1 - 1.0, 3.0),
            Some(Grab::Side { x: 1, y: 1 })
        );
        assert_eq!(s.handle_at(80.0, 40.0, 3.0), None);
    }

    #[test]
    fn resizing_a_turned_stamp_keeps_the_ratio_and_the_opposite_corner() {
        for angle in ANGLES {
            let s = turned(angle);
            for (grab, opposite) in [
                (Grab::Side { x: 1, y: 1 }, 0),
                (Grab::Side { x: -1, y: -1 }, 3),
                (Grab::Side { x: 1, y: -1 }, 2),
                (Grab::Side { x: -1, y: 1 }, 1),
            ] {
                let (_, handle) = s.handles().into_iter().find(|(g, _)| *g == grab).unwrap();
                let (_, anchor) = s.handles()[opposite];
                // Pulled away from the middle along the diagonal.
                let (dx, dy) = ((handle.0 - 100.0) * 0.5, (handle.1 - 50.0) * 0.5);
                let after = s.dragged(grab, dx, dy, (200.0, 100.0));
                let (w, h) = (after.rect.x1 - after.rect.x0, after.rect.y1 - after.rect.y0);
                assert!((w / h - 2.0).abs() < 1e-3, "{angle}: {w} x {h}");
                assert!(w > 40.0, "{angle}: grew");
                assert_eq!(after.angle, angle);
                assert!(
                    near(after.handles()[opposite].1, anchor),
                    "{angle} {grab:?}"
                );
                let b = after.bounds();
                assert!(b.x0 >= -0.01 && b.y0 >= -0.01 && b.x1 <= 200.01 && b.y1 <= 100.01);
            }
            // Never smaller than the least and never off the page.
            let corner = Grab::Side { x: 1, y: 1 };
            let small = s.dragged(corner, -900.0, -900.0, PAGE);
            assert!(small.rect.x1 - small.rect.x0 >= 8.0 - 0.01, "{angle}");
            let big = s.dragged(corner, 900.0, 900.0, PAGE);
            let b = big.bounds();
            assert!(b.x0 >= -0.01 && b.y0 >= -0.01 && b.x1 <= 200.01 && b.y1 <= 100.01);
            // Moving keeps the turned box on the page.
            let moved = s.dragged(Grab::Move, -900.0, 900.0, PAGE);
            let b = moved.bounds();
            assert!(near((b.x0, b.y1), (0.0, 100.0)), "{angle}: {b:?}");
        }
    }

    #[test]
    fn a_new_turned_stamp_is_on_the_page_and_not_larger_than_half_of_it() {
        for angle in ANGLES {
            for at in [(100.0, 50.0), (0.0, 0.0), (199.0, 99.0)] {
                let r = placed((60.0, 30.0), angle, at, PAGE);
                let b = turned_bounds(r, angle);
                assert!(b.x0 >= -0.01 && b.y0 >= -0.01 && b.x1 <= 200.01 && b.y1 <= 100.01);
                assert!(b.x1 - b.x0 <= 100.01 && b.y1 - b.y0 <= 50.01, "{angle}");
            }
            let huge = placed((1000.0, 1000.0), angle, (100.0, 50.0), PAGE);
            let b = turned_bounds(huge, angle);
            assert!(b.x1 - b.x0 <= 100.01 && b.y1 - b.y0 <= 50.01, "{angle}");
        }
        assert!(same_angle(normalised(-30.0), 330.0) && same_angle(360.0, 0.0));
        assert_eq!(normalised(f32::NAN), 0.0);
    }
}
