//! The shapes of the Comment tab: rectangle, oval, line and arrow (#97), and the free-hand
//! drawing of the Pencil (#98). Their data and the
//! geometry the program works with (bounds, hit testing, dragging, drawing with Shift). Pure: no
//! PDF library. What they look like in the file is in `shape_ap.rs`.
//!
//! All positions are view coordinates of a page (points, origin top left, y down).

use serde::{Deserialize, Serialize};

use crate::pdf::measure::Scale;
use crate::pdf::shape_measure;
use crate::pdf::text::TextRect;

/// A point in view coordinates.
pub type Point = (f32, f32);

/// How far (points) from an outline or a line a point still counts as on it.
pub(crate) const HIT_SLOP: f32 = 4.0;
/// A shape drawn smaller than this (points) is taken as a slip of the hand.
const MIN_DRAWN: f32 = 4.0;
/// Points of a free-hand stroke closer than this to the one before are not kept while drawing.
const SAMPLE_STEP: f32 = 0.5;
/// How far (points) a simplified stroke may leave the one that was drawn.
const SIMPLIFY: f32 = 0.4;

/// What a shape tool draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rectangle,
    Oval,
    Line,
    Arrow,
    /// Free-hand drawing (#98).
    Pencil,
    /// The measuring tools (#125): the distance of two points, the length of a polyline and the
    /// area of a polygon, with the value written beside them.
    Distance,
    Perimeter,
    Area,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 8] = [
        Self::Rectangle,
        Self::Oval,
        Self::Line,
        Self::Arrow,
        Self::Pencil,
        Self::Distance,
        Self::Perimeter,
        Self::Area,
    ];

    /// The id of its tool (`tools::Tool::id`, kept in `Config::tool`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Rectangle => "rectangle",
            Self::Oval => "oval",
            Self::Line => "line",
            Self::Arrow => "arrow",
            Self::Pencil => "pencil",
            Self::Distance => "distance",
            Self::Perimeter => "perimeter",
            Self::Area => "area",
        }
    }

    pub fn from_id(id: &str) -> Option<ShapeKind> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    /// A rectangle or an oval: it has an area that can be filled.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Rectangle | Self::Oval)
    }

    /// The shape may be filled (`/IC`): a rectangle, an oval or an area.
    pub fn fills(self) -> bool {
        self.is_closed() || self == Self::Area
    }

    /// A measuring tool (#125).
    pub fn is_measure(self) -> bool {
        matches!(self, Self::Distance | Self::Perimeter | Self::Area)
    }

    /// A measure that is drawn point by point: its tool is not the drag of a line.
    pub fn is_placed(self) -> bool {
        matches!(self, Self::Perimeter | Self::Area)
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
    /// The strokes of a free-hand drawing.
    Ink(Vec<Vec<Point>>),
    /// The vertices of a measured polyline (#125).
    PolyLine(Vec<Point>),
    /// The vertices of a measured area (#125).
    Polygon(Vec<Point>),
}

/// The smallest box that holds all points.
fn tight(strokes: &[Vec<Point>]) -> TextRect {
    let mut points = strokes.iter().flatten();
    let first = points.next().copied().unwrap_or_default();
    let start = TextRect {
        x0: first.0,
        y0: first.1,
        x1: first.0,
        y1: first.1,
    };
    points.fold(start, |r, p| TextRect {
        x0: r.x0.min(p.0),
        y0: r.y0.min(p.1),
        x1: r.x1.max(p.0),
        y1: r.y1.max(p.1),
    })
}

/// The points of a stroke that are needed to draw it (Ramer-Douglas-Peucker): none of the ones
/// left out was farther than `tolerance` from what is drawn without it.
pub fn simplify(points: &[Point], tolerance: f32) -> Vec<Point> {
    let Some(last) = points.len().checked_sub(1) else {
        return Vec::new();
    };
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[last] = true;
    // Spans still to look at (no recursion: a long stroke must not overflow the stack).
    let mut spans = vec![(0, last)];
    while let Some((from, to)) = spans.pop() {
        let farthest = (from + 1..to)
            .map(|i| (i, distance_to_segment(points[i], points[from], points[to])))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, distance)) = farthest
            && distance > tolerance
        {
            keep[i] = true;
            spans.push((from, i));
            spans.push((i, to));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(&p, keep)| keep.then_some(p))
        .collect()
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
    /// The scale a measurement was made with (#125): a line, polyline or polygon that has one
    /// is a measurement; its read-out is computed from it.
    pub measure: Option<Scale>,
}

/// What of a shape is dragged: all of it, an edge or corner of its box (-1 = left / top, 1 =
/// right / bottom), an end of its line, or a vertex of a polyline or polygon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    Move,
    Side { x: i8, y: i8 },
    From,
    To,
    Vertex(usize),
}

/// The smallest a box is resized to (points).
const MIN_SIDE: f32 = 4.0;

impl Shape {
    pub fn kind(&self) -> ShapeKind {
        match self.geometry {
            Geometry::Rectangle(_) => ShapeKind::Rectangle,
            Geometry::Oval(_) => ShapeKind::Oval,
            Geometry::Line { .. } if self.measure.is_some() => ShapeKind::Distance,
            Geometry::Line { arrow: false, .. } => ShapeKind::Line,
            Geometry::Line { arrow: true, .. } => ShapeKind::Arrow,
            Geometry::Ink(_) => ShapeKind::Pencil,
            Geometry::PolyLine(_) => ShapeKind::Perimeter,
            Geometry::Polygon(_) => ShapeKind::Area,
        }
    }

    /// Everything it paints (the `/Rect` of its annotation). Never empty for a shape that
    /// [`is_empty`](Self::is_empty) does not refuse, also for a level line. The caption of a
    /// measurement is part of it.
    pub fn bounds(&self) -> TextRect {
        let line = match self.geometry {
            Geometry::Rectangle(r) | Geometry::Oval(r) => return r,
            Geometry::Ink(ref strokes) => {
                let r = tight(strokes);
                let pad = self.ink_pad();
                TextRect {
                    x0: r.x0 - pad,
                    y0: r.y0 - pad,
                    x1: r.x1 + pad,
                    y1: r.y1 + pad,
                }
            }
            Geometry::Line { from, to, arrow } => {
                let reach = if arrow || self.measure.is_some() {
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
            Geometry::PolyLine(ref points) | Geometry::Polygon(ref points) => {
                let r = tight(std::slice::from_ref(points));
                let pad = self.ink_pad();
                TextRect {
                    x0: r.x0 - pad,
                    y0: r.y0 - pad,
                    x1: r.x1 + pad,
                    y1: r.y1 + pad,
                }
            }
        };
        match shape_measure::caption(self) {
            Some(caption) => line.union(&caption.rect),
            None => line,
        }
    }

    /// How far the `/Rect` of a free-hand drawing reaches beyond its points.
    fn ink_pad(&self) -> f32 {
        self.style.width / 2.0 + 1.0
    }

    /// There is nothing to see.
    pub fn is_empty(&self) -> bool {
        match self.geometry {
            Geometry::Ink(ref strokes) => strokes.iter().all(|s| s.len() < 2),
            Geometry::Rectangle(r) | Geometry::Oval(r) => r.is_empty(),
            Geometry::Line { from, to, .. } => from == to,
            Geometry::PolyLine(ref points) => points.len() < 2,
            Geometry::Polygon(ref points) => points.len() < 3,
        }
    }

    /// Whether it is large enough to be what the user meant to draw.
    pub fn worth_keeping(&self) -> bool {
        match self.geometry {
            // A short stroke is meant too: the dot of an i.
            Geometry::Ink(_) => !self.is_empty(),
            Geometry::Rectangle(r) | Geometry::Oval(r) => {
                r.x1 - r.x0 >= MIN_DRAWN && r.y1 - r.y0 >= MIN_DRAWN
            }
            Geometry::Line { from, to, .. } => (to.0 - from.0).hypot(to.1 - from.1) >= MIN_DRAWN,
            Geometry::PolyLine(ref points) => {
                points
                    .windows(2)
                    .map(|w| segment_length(w[0], w[1]))
                    .sum::<f32>()
                    >= MIN_DRAWN
            }
            Geometry::Polygon(ref points) => {
                // Three points on a line enclose nothing.
                points.len() >= 3 && polygon_area(points) >= MIN_DRAWN
            }
        }
    }

    /// Whether the pointer at a point is on it: anywhere in a filled box, else near its outline
    /// or line (so that what is inside a frame can still be reached). The caption of a
    /// measurement counts too.
    pub fn hit(&self, x: f32, y: f32) -> bool {
        let slop = HIT_SLOP + self.style.width / 2.0;
        let filled = self.style.fill.is_some();
        let on_caption = shape_measure::caption(self)
            .is_some_and(|c| x >= c.rect.x0 && x <= c.rect.x1 && y >= c.rect.y0 && y <= c.rect.y1);
        on_caption
            || match self.geometry {
                Geometry::Rectangle(r) => {
                    let near = |d: f32, a: f32, b: f32| d >= a - slop && d <= b + slop;
                    let in_outer = near(x, r.x0, r.x1) && near(y, r.y0, r.y1);
                    let deep =
                        x > r.x0 + slop && x < r.x1 - slop && y > r.y0 + slop && y < r.y1 - slop;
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
                Geometry::Ink(ref strokes) => strokes.iter().any(|s| {
                    s.windows(2)
                        .any(|w| distance_to_segment((x, y), w[0], w[1]) <= slop)
                }),
                Geometry::PolyLine(ref points) => points
                    .windows(2)
                    .any(|w| distance_to_segment((x, y), w[0], w[1]) <= slop),
                Geometry::Polygon(ref points) => {
                    let edge = |i: usize| {
                        let (a, b) = (points[i], points[(i + 1) % points.len()]);
                        distance_to_segment((x, y), a, b) <= slop
                    };
                    (0..points.len()).any(edge) || (filled && inside_polygon(points, x, y))
                }
            }
    }

    /// The handles of a picked shape: what each drags and where it sits.
    pub fn handles(&self) -> Vec<(Grab, Point)> {
        let boxed = match self.geometry {
            Geometry::Ink(_) => Some(self.bounds()),
            Geometry::Rectangle(r) | Geometry::Oval(r) => Some(r),
            Geometry::Line { .. } | Geometry::PolyLine(_) | Geometry::Polygon(_) => None,
        };
        match boxed {
            Some(r) => {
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
            None => match self.geometry {
                Geometry::Line { from, to, .. } => vec![(Grab::From, from), (Grab::To, to)],
                Geometry::PolyLine(ref points) | Geometry::Polygon(ref points) => points
                    .iter()
                    .enumerate()
                    .map(|(i, &p)| (Grab::Vertex(i), p))
                    .collect(),
                _ => Vec::new(),
            },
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
            Geometry::Ink(ref strokes) => {
                Geometry::Ink(self.stretched(strokes, grab, dx, dy, size))
            }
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
                    Grab::Move | Grab::Side { .. } | Grab::Vertex(_) => {
                        let low = (from.0.min(to.0), from.1.min(to.1));
                        let high = (from.0.max(to.0), from.1.max(to.1));
                        let dx = dx.clamp(-low.0, (w - high.0).max(-low.0));
                        let dy = dy.clamp(-low.1, (h - high.1).max(-low.1));
                        ((from.0 + dx, from.1 + dy), (to.0 + dx, to.1 + dy))
                    }
                };
                Geometry::Line { from, to, arrow }
            }
            Geometry::PolyLine(ref points) => {
                Geometry::PolyLine(drag_points(points, grab, (dx, dy), size, keep, false))
            }
            Geometry::Polygon(ref points) => {
                Geometry::Polygon(drag_points(points, grab, (dx, dy), size, keep, true))
            }
        };
        after
    }

    /// The strokes after a handle of their box (or all of it) was dragged: the points keep their
    /// place in the box.
    fn stretched(
        &self,
        strokes: &[Vec<Point>],
        grab: Grab,
        dx: f32,
        dy: f32,
        size: (f32, f32),
    ) -> Vec<Vec<Point>> {
        let pad = self.ink_pad();
        let old = tight(strokes);
        let boxed = drag_box(self.bounds(), grab, dx, dy, size);
        let scale = |new: f32, old: f32| if old > 0.0 { new.max(0.0) / old } else { 1.0 };
        let sx = scale(boxed.x1 - boxed.x0 - 2.0 * pad, old.x1 - old.x0);
        let sy = scale(boxed.y1 - boxed.y0 - 2.0 * pad, old.y1 - old.y0);
        strokes
            .iter()
            .map(|s| {
                s.iter()
                    .map(|&(x, y)| {
                        (
                            boxed.x0 + pad + (x - old.x0) * sx,
                            boxed.y0 + pad + (y - old.y0) * sy,
                        )
                    })
                    .collect()
            })
            .collect()
    }

    /// The pointer went on to `to` while a free-hand stroke is drawn.
    pub fn extend_stroke(&mut self, to: Point, size: (f32, f32)) {
        let Geometry::Ink(strokes) = &mut self.geometry else {
            return;
        };
        let to = (to.0.clamp(0.0, size.0), to.1.clamp(0.0, size.1));
        if let Some(stroke) = strokes.last_mut()
            && stroke
                .last()
                .is_none_or(|p| (p.0 - to.0).hypot(p.1 - to.1) >= SAMPLE_STEP)
        {
            stroke.push(to);
        }
    }

    /// A finished stroke without the points it does not need.
    pub fn simplify_strokes(&mut self) {
        if let Geometry::Ink(strokes) = &mut self.geometry {
            for stroke in strokes {
                *stroke = simplify(stroke, SIMPLIFY);
            }
        }
    }
}

/// The box after a handle of it (or all of it) was dragged.
pub(crate) fn drag_box(r: TextRect, grab: Grab, dx: f32, dy: f32, size: (f32, f32)) -> TextRect {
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
pub(crate) fn snap_angle(from: Point, to: Point) -> Point {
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
    if kind == ShapeKind::Pencil {
        return Geometry::Ink(vec![vec![from]]);
    }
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

fn segment_length(a: Point, b: Point) -> f32 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

/// The area enclosed by a polygon (view points squared), whatever way round it goes.
fn polygon_area(points: &[Point]) -> f32 {
    let mut twice = 0.0;
    for (i, a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        twice += a.0 * b.1 - b.0 * a.1;
    }
    (twice / 2.0).abs()
}

/// Whether a point is inside a polygon (even-odd rule).
fn inside_polygon(points: &[Point], x: f32, y: f32) -> bool {
    let mut inside = false;
    for (i, a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        if (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
    }
    inside
}

/// The vertices after `grab` was dragged by `delta`, kept on a page of `size`: one vertex (turned
/// to a multiple of 45 degrees to the one before it, or after it for the first, with `keep`), or
/// all of them.
fn drag_points(
    points: &[Point],
    grab: Grab,
    delta: (f32, f32),
    size: (f32, f32),
    keep: bool,
    closed: bool,
) -> Vec<Point> {
    let (w, h) = size;
    let (dx, dy) = delta;
    match grab {
        Grab::Vertex(i) if i < points.len() => {
            let mut out = points.to_vec();
            let mut p = (points[i].0 + dx, points[i].1 + dy);
            // The vertex the segment into this one starts at.
            let anchor = if i > 0 {
                Some(points[i - 1])
            } else if closed && points.len() > 1 {
                points.last().copied()
            } else {
                points.get(1).copied()
            };
            if keep && let Some(anchor) = anchor {
                p = snap_angle(anchor, p);
            }
            out[i] = (p.0.clamp(0.0, w), p.1.clamp(0.0, h));
            out
        }
        _ => {
            let low = points
                .iter()
                .fold((f32::MAX, f32::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
            let high = points
                .iter()
                .fold((f32::MIN, f32::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
            let dx = dx.clamp(-low.0, (w - high.0).max(-low.0));
            let dy = dy.clamp(-low.1, (h - high.1).max(-low.1));
            points.iter().map(|p| (p.0 + dx, p.1 + dy)).collect()
        }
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
#[path = "shape_tests.rs"]
mod tests;
