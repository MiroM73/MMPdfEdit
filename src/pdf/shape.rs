//! The shapes of the Comment tab (#97): rectangle, oval, line and arrow. Their data and the
//! geometry the program works with (bounds, hit testing, dragging, drawing with Shift). Pure: no
//! PDF library. What they look like in the file is in `shape_ap.rs`.
//!
//! All positions are view coordinates of a page (points, origin top left, y down).

use serde::{Deserialize, Serialize};

use crate::pdf::text::TextRect;

/// A point in view coordinates.
pub type Point = (f32, f32);

/// How far (points) from an outline or a line a point still counts as on it.
const HIT_SLOP: f32 = 4.0;
/// A shape drawn smaller than this (points) is taken as a slip of the hand.
const MIN_DRAWN: f32 = 4.0;

/// What a shape tool draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rectangle,
    Oval,
    Line,
    Arrow,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 4] = [Self::Rectangle, Self::Oval, Self::Line, Self::Arrow];

    /// The id of its tool (`tools::Tool::id`, kept in `Config::tool`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Rectangle => "rectangle",
            Self::Oval => "oval",
            Self::Line => "line",
            Self::Arrow => "arrow",
        }
    }

    pub fn from_id(id: &str) -> Option<ShapeKind> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    /// A rectangle or an oval: it has an area that can be filled.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Rectangle | Self::Oval)
    }
}

/// How a shape is painted.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShapeStyle {
    /// The colour of the outline or line.
    pub color: [u8; 3],
    /// The colour inside a rectangle or oval.
    pub fill: Option<[u8; 3]>,
    /// Width of the line in points.
    pub width: f32,
    pub dashed: bool,
    /// 1 = opaque.
    pub opacity: f32,
}

impl Default for ShapeStyle {
    fn default() -> Self {
        Self {
            color: [230, 40, 40],
            fill: None,
            width: 2.0,
            dashed: false,
            opacity: 1.0,
        }
    }
}

/// Where a shape is.
#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    /// The outline runs inside this rectangle.
    Rectangle(TextRect),
    Oval(TextRect),
    /// `arrow`: an open arrow head at `to`.
    Line {
        from: Point,
        to: Point,
        arrow: bool,
    },
}

/// The length of the two strokes of an arrow head for a line of this width.
pub fn arrow_head(width: f32) -> f32 {
    (width * 4.0).max(8.0)
}

/// A shape on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// 0-based.
    pub page: usize,
    pub geometry: Geometry,
    pub style: ShapeStyle,
    pub comment: String,
}

/// What of a shape is dragged: all of it, an edge or corner of its box (-1 = left / top, 1 =
/// right / bottom), or an end of its line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    Move,
    Side { x: i8, y: i8 },
    From,
    To,
}

/// The smallest a box is resized to (points).
const MIN_SIDE: f32 = 4.0;

impl Shape {
    pub fn kind(&self) -> ShapeKind {
        match self.geometry {
            Geometry::Rectangle(_) => ShapeKind::Rectangle,
            Geometry::Oval(_) => ShapeKind::Oval,
            Geometry::Line { arrow: false, .. } => ShapeKind::Line,
            Geometry::Line { arrow: true, .. } => ShapeKind::Arrow,
        }
    }

    /// Everything it paints (the `/Rect` of its annotation). Never empty for a shape that
    /// [`is_empty`](Self::is_empty) does not refuse, also for a level line.
    pub fn bounds(&self) -> TextRect {
        match self.geometry {
            Geometry::Rectangle(r) | Geometry::Oval(r) => r,
            Geometry::Line { from, to, arrow } => {
                let reach = if arrow {
                    arrow_head(self.style.width)
                } else {
                    0.0
                };
                let pad = reach.max(self.style.width / 2.0) + 1.0;
                TextRect {
                    x0: from.0.min(to.0) - pad,
                    y0: from.1.min(to.1) - pad,
                    x1: from.0.max(to.0) + pad,
                    y1: from.1.max(to.1) + pad,
                }
            }
        }
    }

    /// There is nothing to see.
    pub fn is_empty(&self) -> bool {
        match self.geometry {
            Geometry::Rectangle(r) | Geometry::Oval(r) => r.is_empty(),
            Geometry::Line { from, to, .. } => from == to,
        }
    }

    /// Whether it is large enough to be what the user meant to draw.
    pub fn worth_keeping(&self) -> bool {
        match self.geometry {
            Geometry::Rectangle(r) | Geometry::Oval(r) => {
                r.x1 - r.x0 >= MIN_DRAWN && r.y1 - r.y0 >= MIN_DRAWN
            }
            Geometry::Line { from, to, .. } => (to.0 - from.0).hypot(to.1 - from.1) >= MIN_DRAWN,
        }
    }

    /// Whether the pointer at a point is on it: anywhere in a filled box, else near its outline
    /// or line (so that what is inside a frame can still be reached).
    pub fn hit(&self, x: f32, y: f32) -> bool {
        let slop = HIT_SLOP + self.style.width / 2.0;
        let filled = self.style.fill.is_some();
        match self.geometry {
            Geometry::Rectangle(r) => {
                let near = |d: f32, a: f32, b: f32| d >= a - slop && d <= b + slop;
                let in_outer = near(x, r.x0, r.x1) && near(y, r.y0, r.y1);
                let deep = x > r.x0 + slop && x < r.x1 - slop && y > r.y0 + slop && y < r.y1 - slop;
                in_outer && (filled || !deep)
            }
            Geometry::Oval(r) => {
                let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
                let (a, b) = ((r.x1 - r.x0) / 2.0, (r.y1 - r.y0) / 2.0);
                let inside = |a: f32, b: f32| {
                    a > 0.0 && b > 0.0 && ((x - cx) / a).powi(2) + ((y - cy) / b).powi(2) <= 1.0
                };
                inside(a + slop, b + slop) && (filled || !inside(a - slop, b - slop))
            }
            Geometry::Line { from, to, .. } => distance_to_segment((x, y), from, to) <= slop,
        }
    }

    /// The handles of a picked shape: what each drags and where it sits.
    pub fn handles(&self) -> Vec<(Grab, Point)> {
        match self.geometry {
            Geometry::Rectangle(r) | Geometry::Oval(r) => {
                let pick = |side: i8, a: f32, b: f32| match side {
                    -1 => a,
                    1 => b,
                    _ => (a + b) / 2.0,
                };
                [-1i8, 0, 1]
                    .into_iter()
                    .flat_map(|y| [-1i8, 0, 1].into_iter().map(move |x| (x, y)))
                    .filter(|&side| side != (0, 0))
                    .map(|(x, y)| {
                        let at = (pick(x, r.x0, r.x1), pick(y, r.y0, r.y1));
                        (Grab::Side { x, y }, at)
                    })
                    .collect()
            }
            Geometry::Line { from, to, .. } => vec![(Grab::From, from), (Grab::To, to)],
        }
    }

    /// The handle within `reach` of a point.
    pub fn handle_at(&self, x: f32, y: f32, reach: f32) -> Option<Grab> {
        self.handles()
            .into_iter()
            .find(|(_, (hx, hy))| (hx - x).abs() <= reach && (hy - y).abs() <= reach)
            .map(|(grab, _)| grab)
    }

    /// The shape after `grab` was dragged by (`dx`, `dy`), kept on a page of `size`. `keep`
    /// (Shift) keeps a moved end of a line at a multiple of 45 degrees to the other one.
    pub fn dragged(&self, grab: Grab, dx: f32, dy: f32, size: (f32, f32), keep: bool) -> Shape {
        let (w, h) = size;
        let clamp = |p: Point| (p.0.clamp(0.0, w), p.1.clamp(0.0, h));
        let mut after = self.clone();
        after.geometry = match self.geometry {
            Geometry::Rectangle(r) => Geometry::Rectangle(drag_box(r, grab, dx, dy, size)),
            Geometry::Oval(r) => Geometry::Oval(drag_box(r, grab, dx, dy, size)),
            Geometry::Line { from, to, arrow } => {
                let (from, to) = match grab {
                    Grab::From => {
                        let p = (from.0 + dx, from.1 + dy);
                        let p = if keep { snap_angle(to, p) } else { p };
                        (clamp(p), to)
                    }
                    Grab::To => {
                        let p = (to.0 + dx, to.1 + dy);
                        let p = if keep { snap_angle(from, p) } else { p };
                        (from, clamp(p))
                    }
                    Grab::Move | Grab::Side { .. } => {
                        let low = (from.0.min(to.0), from.1.min(to.1));
                        let high = (from.0.max(to.0), from.1.max(to.1));
                        let dx = dx.clamp(-low.0, (w - high.0).max(-low.0));
                        let dy = dy.clamp(-low.1, (h - high.1).max(-low.1));
                        ((from.0 + dx, from.1 + dy), (to.0 + dx, to.1 + dy))
                    }
                };
                Geometry::Line { from, to, arrow }
            }
        };
        after
    }
}

/// The box after a handle of it (or all of it) was dragged.
fn drag_box(r: TextRect, grab: Grab, dx: f32, dy: f32, size: (f32, f32)) -> TextRect {
    let (w, h) = size;
    let (side_x, side_y) = match grab {
        Grab::Side { x, y } => (x, y),
        _ => {
            let dx = dx.clamp(-r.x0, (w - r.x1).max(-r.x0));
            let dy = dy.clamp(-r.y0, (h - r.y1).max(-r.y0));
            return TextRect {
                x0: r.x0 + dx,
                y0: r.y0 + dy,
                x1: r.x1 + dx,
                y1: r.y1 + dy,
            };
        }
    };
    let mut new = r;
    match side_x {
        -1 => new.x0 = (r.x0 + dx).max(0.0).min(r.x1 - MIN_SIDE),
        1 => new.x1 = (r.x1 + dx).min(w).max(r.x0 + MIN_SIDE),
        _ => {}
    }
    match side_y {
        -1 => new.y0 = (r.y0 + dy).max(0.0).min(r.y1 - MIN_SIDE),
        1 => new.y1 = (r.y1 + dy).min(h).max(r.y0 + MIN_SIDE),
        _ => {}
    }
    new
}

/// `to` turned around `from` to the nearest multiple of 45 degrees, at the same distance along it.
fn snap_angle(from: Point, to: Point) -> Point {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    let (sin, cos) = angle.sin_cos();
    let length = dx * cos + dy * sin;
    // Level and upright lines exactly so.
    let tidy = |v: f32| if v.abs() < 1e-4 { 0.0 } else { v };
    (from.0 + tidy(cos) * length, from.1 + tidy(sin) * length)
}

/// The geometry drawn from `start` to `end` on a page of `size`. `keep` (Shift): a square, a
/// circle, or a line at a multiple of 45 degrees.
pub fn drawn(kind: ShapeKind, start: Point, end: Point, size: (f32, f32), keep: bool) -> Geometry {
    let (w, h) = size;
    let clamp = |p: Point| (p.0.clamp(0.0, w), p.1.clamp(0.0, h));
    let (from, mut to) = (clamp(start), clamp(end));
    if kind.is_closed() {
        if keep {
            let (dx, dy) = (to.0 - from.0, to.1 - from.1);
            // The longer side, but no more than the page leaves in both directions.
            let room = |d: f32, at: f32, limit: f32| if d < 0.0 { at } else { limit - at };
            let side = dx
                .abs()
                .max(dy.abs())
                .min(room(dx, from.0, w))
                .min(room(dy, from.1, h));
            to = (from.0 + side.copysign(dx), from.1 + side.copysign(dy));
        }
        let r = TextRect {
            x0: from.0.min(to.0),
            y0: from.1.min(to.1),
            x1: from.0.max(to.0),
            y1: from.1.max(to.1),
        };
        return match kind {
            ShapeKind::Oval => Geometry::Oval(r),
            _ => Geometry::Rectangle(r),
        };
    }
    if keep {
        to = clamp(snap_angle(from, to));
    }
    Geometry::Line {
        from,
        to,
        arrow: kind == ShapeKind::Arrow,
    }
}

fn distance_to_segment(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: (f32, f32) = (200.0, 100.0);

    fn shape(geometry: Geometry) -> Shape {
        Shape {
            page: 0,
            geometry,
            style: ShapeStyle::default(),
            comment: String::new(),
        }
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
        TextRect { x0, y0, x1, y1 }
    }

    #[test]
    fn a_drawn_box_is_the_same_from_any_corner() {
        let kind = ShapeKind::Rectangle;
        let want = Geometry::Rectangle(rect(10.0, 20.0, 50.0, 60.0));
        assert_eq!(drawn(kind, (10.0, 20.0), (50.0, 60.0), PAGE, false), want);
        assert_eq!(drawn(kind, (50.0, 60.0), (10.0, 20.0), PAGE, false), want);
        // Kept on the page.
        assert_eq!(
            drawn(ShapeKind::Oval, (190.0, 90.0), (500.0, 500.0), PAGE, false),
            Geometry::Oval(rect(190.0, 90.0, 200.0, 100.0))
        );
    }

    #[test]
    fn shift_draws_squares_and_angles_of_45_degrees() {
        // The longer side wins, limited by the page.
        assert_eq!(
            drawn(ShapeKind::Rectangle, (10.0, 10.0), (50.0, 20.0), PAGE, true),
            Geometry::Rectangle(rect(10.0, 10.0, 50.0, 50.0))
        );
        assert_eq!(
            drawn(ShapeKind::Oval, (10.0, 80.0), (90.0, 90.0), PAGE, true),
            Geometry::Oval(rect(10.0, 80.0, 30.0, 100.0))
        );
        let Geometry::Line { to, arrow, .. } =
            drawn(ShapeKind::Arrow, (10.0, 10.0), (60.0, 14.0), PAGE, true)
        else {
            panic!("not a line");
        };
        assert!(arrow);
        assert_eq!(to, (60.0, 10.0));
    }

    #[test]
    fn a_click_is_no_shape() {
        let dot = shape(drawn(
            ShapeKind::Line,
            (10.0, 10.0),
            (11.0, 11.0),
            PAGE,
            false,
        ));
        assert!(!dot.worth_keeping());
        let flat = shape(Geometry::Rectangle(rect(10.0, 10.0, 90.0, 11.0)));
        assert!(!flat.worth_keeping() && !flat.is_empty());
    }

    #[test]
    fn a_level_line_still_has_an_area() {
        let line = shape(Geometry::Line {
            from: (10.0, 10.0),
            to: (50.0, 10.0),
            arrow: false,
        });
        assert!(!line.bounds().is_empty() && !line.is_empty());
    }

    #[test]
    fn a_frame_is_hit_on_its_outline_only_unless_filled() {
        let mut frame = shape(Geometry::Rectangle(rect(10.0, 10.0, 100.0, 80.0)));
        assert!(frame.hit(10.0, 40.0) && frame.hit(97.0, 40.0) && frame.hit(8.0, 40.0));
        assert!(!frame.hit(50.0, 40.0) && !frame.hit(200.0, 40.0));
        frame.style.fill = Some([0; 3]);
        assert!(frame.hit(50.0, 40.0));
        let mut oval = shape(Geometry::Oval(rect(10.0, 10.0, 110.0, 70.0)));
        // The corner of the box is outside the oval.
        assert!(oval.hit(10.0, 40.0) && !oval.hit(12.0, 12.0) && !oval.hit(60.0, 40.0));
        oval.style.fill = Some([0; 3]);
        assert!(oval.hit(60.0, 40.0));
        let line = shape(Geometry::Line {
            from: (0.0, 0.0),
            to: (100.0, 100.0),
            arrow: true,
        });
        assert!(line.hit(50.0, 52.0) && !line.hit(50.0, 70.0) && !line.hit(120.0, 120.0));
    }

    #[test]
    fn handles_resize_and_move_within_the_page() {
        let square = shape(Geometry::Rectangle(rect(10.0, 10.0, 50.0, 50.0)));
        assert_eq!(square.handles().len(), 8);
        let corner = square.handle_at(51.0, 49.0, 3.0);
        assert_eq!(corner, Some(Grab::Side { x: 1, y: 1 }));
        let bigger = square.dragged(Grab::Side { x: 1, y: 1 }, 10.0, 500.0, PAGE, false);
        assert_eq!(
            bigger.geometry,
            Geometry::Rectangle(rect(10.0, 10.0, 60.0, 100.0))
        );
        // Never turned inside out.
        let thin = square.dragged(Grab::Side { x: -1, y: 0 }, 500.0, 0.0, PAGE, false);
        assert_eq!(
            thin.geometry,
            Geometry::Rectangle(rect(46.0, 10.0, 50.0, 50.0))
        );
        let moved = square.dragged(Grab::Move, -100.0, 5.0, PAGE, false);
        assert_eq!(
            moved.geometry,
            Geometry::Rectangle(rect(0.0, 15.0, 40.0, 55.0))
        );
        let line = shape(Geometry::Line {
            from: (10.0, 10.0),
            to: (50.0, 30.0),
            arrow: false,
        });
        let turned = line.dragged(Grab::To, 0.0, -18.0, PAGE, true);
        assert_eq!(
            turned.geometry,
            Geometry::Line {
                from: (10.0, 10.0),
                to: (50.0, 10.0),
                arrow: false
            }
        );
        let moved = line.dragged(Grab::Move, 500.0, 0.0, PAGE, false);
        assert_eq!(
            moved.geometry,
            Geometry::Line {
                from: (160.0, 10.0),
                to: (200.0, 30.0),
                arrow: false
            }
        );
    }
}
