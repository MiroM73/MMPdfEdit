//! The geometry of redaction (#108): matrices, rectangles and the tests "does this meet an area".
//! Everything is `f64` in the unrotated user space of the page.

use crate::pdf::annot::UserRect;

pub type Point = (f64, f64);

/// The overlap that does not count, in points: a glyph that only touches the edge of an area
/// stays. For something smaller than a point it is a hundredth of its size.
const TOUCH: f64 = 0.01;

/// A PDF matrix `[a b c d e f]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [f64; 6]);

impl Matrix {
    pub const IDENTITY: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn translate(x: f64, y: f64) -> Self {
        Matrix([1.0, 0.0, 0.0, 1.0, x, y])
    }

    /// `self` first, then `next` (the product `self x next` of the PDF specification).
    pub fn then(self, next: Matrix) -> Matrix {
        let [a, b, c, d, e, f] = self.0;
        let [p, q, r, s, t, u] = next.0;
        Matrix([
            a * p + b * r,
            a * q + b * s,
            c * p + d * r,
            c * q + d * s,
            e * p + f * r + t,
            e * q + f * s + u,
        ])
    }

    pub fn apply(self, (x, y): Point) -> Point {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    pub fn inverse(self) -> Option<Matrix> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if !det.is_finite() || det.abs() < 1e-18 {
            return None;
        }
        let (ia, ib, ic, id) = (d / det, -b / det, -c / det, a / det);
        Some(Matrix([
            ia,
            ib,
            ic,
            id,
            -(e * ia + f * ic),
            -(e * ib + f * id),
        ]))
    }

    /// The most a length grows.
    pub fn scale(self) -> f64 {
        let [a, b, c, d, ..] = self.0;
        let (s, t) = (a * a + b * b + c * c + d * d, a * d - b * c);
        ((s + (s * s - 4.0 * t * t).max(0.0).sqrt()) / 2.0).sqrt()
    }

    /// The four corners of a rectangle.
    pub fn quad(self, r: Rect) -> [Point; 4] {
        [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|p| self.apply(p))
    }

    pub fn is_finite(self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }
}

/// A rectangle with `x0 <= x1` and `y0 <= y1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    pub const UNIT: Rect = Rect {
        x0: 0.0,
        y0: 0.0,
        x1: 1.0,
        y1: 1.0,
    };

    pub fn new(a: f64, b: f64, c: f64, d: f64) -> Self {
        Rect {
            x0: a.min(c),
            y0: b.min(d),
            x1: a.max(c),
            y1: b.max(d),
        }
    }

    pub fn of(points: &[Point]) -> Option<Self> {
        let &(x, y) = points.first()?;
        Some(points.iter().fold(Rect::new(x, y, x, y), |r, p| Rect {
            x0: r.x0.min(p.0),
            y0: r.y0.min(p.1),
            x1: r.x1.max(p.0),
            y1: r.y1.max(p.1),
        }))
    }

    pub fn grown(self, by: f64) -> Self {
        Rect {
            x0: self.x0 - by,
            y0: self.y0 - by,
            x1: self.x1 + by,
            y1: self.y1 + by,
        }
    }

    /// The common part; without one, a point or a line at the edge of `self`.
    pub fn cut(self, other: Rect) -> Self {
        let (x0, y0) = (self.x0.max(other.x0), self.y0.max(other.y0));
        Rect {
            x0,
            y0,
            x1: self.x1.min(other.x1).max(x0),
            y1: self.y1.min(other.y1).max(y0),
        }
    }

    /// Wholly inside `self`, the edges included.
    pub fn holds(&self, inner: &Rect) -> bool {
        const E: f64 = 1e-6;
        inner.x0 >= self.x0 - E
            && inner.y0 >= self.y0 - E
            && inner.x1 <= self.x1 + E
            && inner.y1 <= self.y1 + E
    }

    pub fn corners(&self) -> [Point; 4] {
        Matrix::IDENTITY.quad(*self)
    }
}

impl From<UserRect> for Rect {
    fn from(r: UserRect) -> Self {
        Rect::new(r.x0.into(), r.y0.into(), r.x1.into(), r.y1.into())
    }
}

/// Whether two intervals overlap by more than a touch; something without any extent counts when
/// it is inside.
fn overlap(a: (f64, f64), b: (f64, f64)) -> bool {
    let size = a.1 - a.0;
    let common = a.1.min(b.1) - a.0.max(b.0);
    common > TOUCH * size.min(1.0) || (size <= 1e-9 && common >= 0.0)
}

fn span(points: &[Point], axis: Point) -> (f64, f64) {
    points
        .iter()
        .map(|p| p.0 * axis.0 + p.1 * axis.1)
        .fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(v), h.max(v)))
}

/// Whether a parallelogram and a rectangle overlap (separating axes). Coordinates that are no
/// numbers count as an overlap.
pub fn meets(quad: &[Point; 4], rect: &Rect) -> bool {
    if quad.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return true;
    }
    // The axes of the page first: they tell most pairs apart.
    if !overlap(span(quad, (1.0, 0.0)), (rect.x0, rect.x1))
        || !overlap(span(quad, (0.0, 1.0)), (rect.y0, rect.y1))
    {
        return false;
    }
    let corners = rect.corners();
    [(quad[0], quad[1]), (quad[1], quad[2])]
        .into_iter()
        .all(|(p, q)| {
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            let length = dx.hypot(dy);
            // A side without a length gives no axis of its own.
            let axis = (-dy / length, dx / length);
            length <= 1e-9 || overlap(span(quad, axis), span(&corners, axis))
        })
}

/// Whether a parallelogram meets one of the areas.
pub fn meets_any(quad: &[Point; 4], areas: &[Rect]) -> bool {
    areas.iter().any(|area| meets(quad, area))
}

/// Whether all points lie in one and the same area.
pub fn inside_one(points: &[Point], areas: &[Rect]) -> bool {
    Rect::of(points).is_some_and(|r| areas.iter().any(|area| area.holds(&r)))
}

/// The part of the line from `p` to `q` inside `rect`, as parameters 0..1.
pub fn clip_line(p: Point, q: Point, rect: &Rect) -> Option<(f64, f64)> {
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for (start, delta, low, high) in [
        (p.0, q.0 - p.0, rect.x0, rect.x1),
        (p.1, q.1 - p.1, rect.y0, rect.y1),
    ] {
        if delta.abs() < 1e-12 {
            if start < low || start > high {
                return None;
            }
            continue;
        }
        let (a, b) = ((low - start) / delta, (high - start) / delta);
        from = from.max(a.min(b));
        to = to.min(a.max(b));
    }
    (from <= to).then_some((from, to))
}

/// The outlines (counterclockwise, without inner edges) of the cells of the grid `xs` x `ys` for
/// which `kept(column, row)` holds. Used for "a rectangle without the areas" and for the union of
/// the areas.
pub fn outlines(xs: &[f64], ys: &[f64], kept: impl Fn(usize, usize) -> bool) -> Vec<Vec<Point>> {
    use std::collections::BTreeMap;
    let (columns, rows) = (xs.len().saturating_sub(1), ys.len().saturating_sub(1));
    let is = |c: isize, r: isize| {
        c >= 0
            && r >= 0
            && (c as usize) < columns
            && (r as usize) < rows
            && kept(c as usize, r as usize)
    };
    // The directed edges of the border, by their start.
    let mut edges: BTreeMap<(usize, usize), Vec<(usize, usize)>> = BTreeMap::new();
    for r in 0..rows {
        for c in 0..columns {
            let (i, j) = (c as isize, r as isize);
            if !is(i, j) {
                continue;
            }
            let mut add = |from, to| edges.entry(from).or_default().push(to);
            if !is(i, j - 1) {
                add((c, r), (c + 1, r));
            }
            if !is(i + 1, j) {
                add((c + 1, r), (c + 1, r + 1));
            }
            if !is(i, j + 1) {
                add((c + 1, r + 1), (c, r + 1));
            }
            if !is(i - 1, j) {
                add((c, r + 1), (c, r));
            }
        }
    }
    let mut loops = Vec::new();
    while let Some((&start, _)) = edges.iter().next() {
        let mut path = vec![start];
        let mut at = start;
        while let Some(next) = edges.get_mut(&at).and_then(Vec::pop) {
            if edges.get(&at).is_some_and(Vec::is_empty) {
                edges.remove(&at);
            }
            at = next;
            if at == start {
                break;
            }
            path.push(at);
        }
        // Points in the middle of a straight side say nothing.
        let n = path.len();
        let corners: Vec<Point> = (0..n)
            .filter(|&i| {
                let (a, b, c) = (path[(i + n - 1) % n], path[i], path[(i + 1) % n]);
                !((a.0 == b.0 && b.0 == c.0) || (a.1 == b.1 && b.1 == c.1))
            })
            .map(|i| (xs[path[i].0], ys[path[i].1]))
            .collect();
        loops.push(corners);
    }
    loops
}

/// Sorted values without repeats.
pub fn steps(values: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut list: Vec<f64> = values.collect();
    list.sort_by(f64::total_cmp);
    list.dedup();
    list
}

/// The outline of all areas together.
pub fn union(areas: &[Rect]) -> Vec<Vec<Point>> {
    let xs = steps(areas.iter().flat_map(|r| [r.x0, r.x1]));
    let ys = steps(areas.iter().flat_map(|r| [r.y0, r.y1]));
    // Asked several times for every cell: the answer is kept.
    let (columns, rows) = (xs.len().saturating_sub(1), ys.len().saturating_sub(1));
    let mut inside = vec![false; columns * rows];
    let place = |list: &[f64], v: f64| list.partition_point(|x| *x < v);
    for area in areas {
        let (c0, c1) = (place(&xs, area.x0), place(&xs, area.x1));
        for r in place(&ys, area.y0)..place(&ys, area.y1) {
            inside[r * columns + c0..r * columns + c1].fill(true);
        }
    }
    outlines(&xs, &ys, |c, r| inside[r * columns + c])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_touch_is_no_overlap_but_a_part_is() {
        let area = Rect::new(10.0, 10.0, 20.0, 20.0);
        let cell = |x0, x1| Rect::new(x0, 12.0, x1, 18.0).corners();
        assert!(!meets(&cell(5.0, 10.0), &area));
        assert!(!meets(&cell(5.0, 10.005), &area));
        assert!(meets(&cell(5.0, 10.1), &area));
        // Very small things count as soon as they are in.
        assert!(meets(&cell(10.001, 10.002), &area));
        assert!(meets(&cell(15.0, 15.0), &area));
        // A slanted strip that passes the corner: only its bounds meet the area.
        let strip = [(0.0, 25.0), (25.0, 50.0), (24.0, 51.0), (-1.0, 26.0)];
        assert!(!meets(&strip, &Rect::new(10.0, 10.0, 20.0, 34.0)));
        assert!(meets(&strip, &Rect::new(10.0, 10.0, 20.0, 37.0)));
    }

    #[test]
    fn a_matrix_and_its_inverse() {
        let m = Matrix([2.0, 1.0, -1.0, 3.0, 5.0, 7.0]);
        let p = m.inverse().unwrap().apply(m.apply((3.0, -4.0)));
        assert!((p.0 - 3.0).abs() < 1e-9 && (p.1 + 4.0).abs() < 1e-9);
        assert!((Matrix([0.0, 3.0, -2.0, 0.0, 0.0, 0.0]).scale() - 3.0).abs() < 1e-9);
        assert!(Matrix([1.0, 2.0, 2.0, 4.0, 0.0, 0.0]).inverse().is_none());
    }

    #[test]
    fn the_union_has_no_inner_edges() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 15.0, 15.0);
        let all = union(&[a, b]);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].len(), 8);
        assert_eq!(union(&[a, Rect::new(20.0, 0.0, 30.0, 10.0)]).len(), 2);
        assert_eq!(union(&[a])[0].len(), 4);
        // Two that touch at a corner.
        assert!(!union(&[a, Rect::new(10.0, 10.0, 20.0, 20.0)]).is_empty());
    }
}
