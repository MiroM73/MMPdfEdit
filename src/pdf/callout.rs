//! The leader line of a callout (#100): a text box with a line from it over a knee to the point it
//! speaks of. The geometry (pure, view coordinates).

use super::shape::{Point, arrow_head};
use super::text::TextRect;

/// The width of the leader line and of the box of a new callout.
pub const LINE: f32 = 1.0;
/// The width of a new callout box.
pub const BOX_WIDTH: f32 = 150.0;
/// How far from the box the knee of a new callout is.
const KNEE: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Callout {
    /// The point the arrow shows.
    pub end: Point,
    pub knee: Point,
}

impl Callout {
    /// A new one from the box to `end`: the knee a little out of the side that faces it.
    pub fn new(rect: TextRect, end: Point) -> Self {
        let middle = (rect.y0 + rect.y1) / 2.0;
        let knee = if end.0 < (rect.x0 + rect.x1) / 2.0 {
            (rect.x0 - KNEE, middle)
        } else {
            (rect.x1 + KNEE, middle)
        };
        Self { end, knee }
    }

    /// Where the line leaves the box: the middle of the side that faces the knee.
    pub fn start(&self, rect: TextRect) -> Point {
        let (cx, cy) = ((rect.x0 + rect.x1) / 2.0, (rect.y0 + rect.y1) / 2.0);
        let (x, y) = self.knee;
        if x < rect.x0 {
            (rect.x0, cy)
        } else if x > rect.x1 {
            (rect.x1, cy)
        } else if y < cy {
            (cx, rect.y0)
        } else {
            (cx, rect.y1)
        }
    }

    /// The box that holds the text box, the line and the arrow head.
    pub fn bounds(&self, rect: TextRect) -> TextRect {
        let pad = arrow_head(LINE);
        [self.knee, self.end]
            .into_iter()
            .fold(rect, |r, p| TextRect {
                x0: r.x0.min(p.0 - pad),
                y0: r.y0.min(p.1 - pad),
                x1: r.x1.max(p.0 + pad),
                y1: r.y1.max(p.1 + pad),
            })
    }

    /// The two ends of the strokes of the arrow head.
    pub fn head(&self) -> [Point; 2] {
        let (dx, dy) = (self.knee.0 - self.end.0, self.knee.1 - self.end.1);
        let back = dy.atan2(dx);
        let length = arrow_head(LINE);
        let angle = std::f32::consts::FRAC_PI_6;
        [-angle, angle].map(|turn| {
            let (sin, cos) = (back + turn).sin_cos();
            (self.end.0 + length * cos, self.end.1 + length * sin)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_leaves_the_side_that_faces_the_knee() {
        let rect = TextRect {
            x0: 100.0,
            y0: 50.0,
            x1: 200.0,
            y1: 90.0,
        };
        let left = Callout::new(rect, (20.0, 200.0));
        assert_eq!(left.knee, (80.0, 70.0));
        assert_eq!(left.start(rect), (100.0, 70.0));
        let right = Callout::new(rect, (300.0, 10.0));
        assert_eq!(right.start(rect), (200.0, 70.0));
        let above = Callout {
            end: (150.0, 0.0),
            knee: (150.0, 20.0),
        };
        assert_eq!(above.start(rect), (150.0, 50.0));
        let b = left.bounds(rect);
        assert!(b.x0 < 20.0 && b.y1 > 200.0 && b.x1 == 200.0);
    }
}
