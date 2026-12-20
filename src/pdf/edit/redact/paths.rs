//! The path operators of a content stream (#108). A path without an edge in an area stays: it is
//! outside, or covers the area evenly. What is wholly inside goes, straight lines and rectangles
//! are cut, and any other edge in an area needs a picture of the page.

use super::RasterReason;
use super::geom::{Matrix, Point, Rect, clip_line, meets_any, outlines, steps};
use super::lexer::{Op, number};
use super::walk::{Run, Walked};

/// An edge that runs along the border of an area is not in it.
pub const EDGE: f64 = 0.001;
/// How often a curve is halved to see whether it meets an area.
pub const HALVINGS: usize = 12;
/// More areas than this in one rectangle are not cut out one by one.
pub const MAX_CUTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Line(Point),
    Curve(Point, Point, Point),
}

impl Segment {
    pub fn end(self) -> Point {
        match self {
            Segment::Line(p) | Segment::Curve(_, _, p) => p,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sub {
    pub start: Point,
    pub segments: Vec<Segment>,
    pub closed: bool,
    /// Written with `re`.
    rectangle: bool,
}

/// The path being built, in the coordinates it is written in.
#[derive(Default)]
pub struct Path {
    pub subs: Vec<Sub>,
    /// Its operators as they were read.
    raw: Vec<u8>,
    /// There was a `W`, which waits for the end of the path: how long `raw` was before it, and
    /// whether it was `W*`.
    clip: Option<(usize, bool)>,
    /// The last subpath was closed: the next segment starts a new one.
    ended: bool,
}

/// What happens to the paint of a path.
#[derive(PartialEq)]
pub enum Paint {
    Same,
    /// The new paths, as text.
    New(String),
    Raster(RasterReason),
}

pub fn pair((x, y): Point) -> String {
    format!("{} {}", number(x), number(y))
}

impl Sub {
    pub fn points(&self) -> Vec<Point> {
        let mut list = vec![self.start];
        for segment in &self.segments {
            match *segment {
                Segment::Line(p) => list.push(p),
                Segment::Curve(a, b, p) => list.extend([a, b, p]),
            }
        }
        list
    }

    /// Its segments with their starts; with the side that closes it when `closed`.
    pub fn edges(&self, closed: bool) -> Vec<(Point, Segment)> {
        let mut at = self.start;
        let mut list = Vec::with_capacity(self.segments.len() + 1);
        for &segment in &self.segments {
            list.push((at, segment));
            at = segment.end();
        }
        if closed && at != self.start {
            list.push((at, Segment::Line(self.start)));
        }
        list
    }

    /// The corners when it is a rectangle along the axes of `matrix`.
    fn corners(&self, matrix: Matrix) -> Option<[Point; 4]> {
        let mut points = vec![self.start];
        for segment in &self.segments {
            match segment {
                Segment::Line(p) => points.push(*p),
                Segment::Curve(..) => return None,
            }
        }
        if points.len() == 5 && points[4] == points[0] {
            points.pop();
        }
        let points: [Point; 4] = points.try_into().ok()?;
        let p = points.map(|p| matrix.apply(p));
        let level = |a: Point, b: Point| (a.1 - b.1).abs() < 1e-4;
        let upright = |a: Point, b: Point| (a.0 - b.0).abs() < 1e-4;
        let first = level(p[0], p[1]) && upright(p[1], p[2]) && level(p[2], p[3]);
        let second = upright(p[0], p[1]) && level(p[1], p[2]) && upright(p[2], p[3]);
        let closes = if first {
            upright(p[3], p[0])
        } else {
            level(p[3], p[0])
        };
        ((first || second) && closes).then_some(p)
    }

    /// A closed line through `points`, of which there is at least one.
    fn outline(points: Vec<Point>) -> Self {
        Sub {
            start: points[0],
            segments: points[1..].iter().map(|p| Segment::Line(*p)).collect(),
            closed: true,
            rectangle: false,
        }
    }

    fn has_edge_in(&self, matrix: Matrix, area: &Rect) -> bool {
        self.edges(true).iter().any(|(from, segment)| {
            let (from, segment) = (matrix.apply(*from), mapped(matrix, *segment));
            hits(from, segment, area, HALVINGS)
        })
    }

    pub fn write(&self, out: &mut String) {
        out.push_str(&format!("{} m\n", pair(self.start)));
        for segment in &self.segments {
            write_segment(*segment, out);
        }
        if self.closed {
            out.push_str("h\n");
        }
    }
}

pub fn write_segment(segment: Segment, out: &mut String) {
    match segment {
        Segment::Line(p) => out.push_str(&format!("{} l\n", pair(p))),
        Segment::Curve(a, b, p) => {
            out.push_str(&format!("{} {} {} c\n", pair(a), pair(b), pair(p)));
        }
    }
}

/// Whether a segment (given on the page) meets a rectangle.
pub fn hits(from: Point, segment: Segment, rect: &Rect, depth: usize) -> bool {
    match segment {
        Segment::Line(to) => clip_line(from, to, rect).is_some(),
        Segment::Curve(a, b, to) => {
            let outside = Rect::of(&[from, a, b, to]).is_some_and(|r| {
                r.x1 < rect.x0 || r.x0 > rect.x1 || r.y1 < rect.y0 || r.y0 > rect.y1
            });
            if outside {
                return false;
            }
            if depth == 0 {
                return true;
            }
            let mid = |p: Point, q: Point| ((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
            let (p, q, r) = (mid(from, a), mid(a, b), mid(b, to));
            let (s, t) = (mid(p, q), mid(q, r));
            let m = mid(s, t);
            hits(from, Segment::Curve(p, s, m), rect, depth - 1)
                || hits(m, Segment::Curve(t, r, to), rect, depth - 1)
        }
    }
}

pub fn mapped(matrix: Matrix, segment: Segment) -> Segment {
    match segment {
        Segment::Line(p) => Segment::Line(matrix.apply(p)),
        Segment::Curve(a, b, p) => {
            Segment::Curve(matrix.apply(a), matrix.apply(b), matrix.apply(p))
        }
    }
}

impl Path {
    fn start(&mut self, at: Point) {
        self.subs.push(Sub {
            start: at,
            segments: Vec::new(),
            closed: false,
            rectangle: false,
        });
        self.ended = false;
    }

    fn add(&mut self, make: impl FnOnce(Point) -> Segment) -> Walked {
        // A line without a point to start from.
        let unusual = RasterReason::Unusual;
        if self.ended {
            let start = self.subs.last().ok_or(unusual)?.start;
            self.start(start);
        }
        let last = self.subs.last_mut().ok_or(unusual)?;
        let at = last.segments.last().map_or(last.start, |s| s.end());
        last.segments.push(make(at));
        Ok(())
    }

    fn close(&mut self) {
        if let Some(last) = self.subs.last_mut() {
            last.closed = true;
            self.ended = true;
        }
    }

    pub fn bounds(&self, matrix: Matrix) -> Option<Rect> {
        let points: Vec<Point> = self
            .subs
            .iter()
            .flat_map(Sub::points)
            .map(|p| matrix.apply(p))
            .collect();
        Rect::of(&points)
    }

    /// The clip path without its edges in the areas: what it lets through there tells the shape of
    /// what was painted. `None`: it has none. An area that the path is wholly inside of takes its
    /// place.
    fn clipped(&self, matrix: Matrix, areas: &[Rect]) -> Option<Result<String, RasterReason>> {
        let mut out = String::new();
        let mut around = None;
        for sub in &self.subs {
            let points: Vec<Point> = sub.points().into_iter().map(|p| matrix.apply(p)).collect();
            let Some(bounds) = Rect::of(&points) else {
                continue;
            };
            let near: Vec<Rect> = areas
                .iter()
                .filter(|area| sub.has_edge_in(matrix, &area.grown(-EDGE)))
                .copied()
                .collect();
            if near.is_empty() {
                sub.write(&mut out);
                continue;
            }
            if let Some(area) = near.iter().find(|area| area.holds(&bounds)) {
                around = Some(*area);
                continue;
            }
            let flat = bounds.x0 == bounds.x1 || bounds.y0 == bounds.y1;
            let cut = sub
                .corners(matrix)
                .filter(|_| !flat && near.len() <= MAX_CUTS);
            let Some((corners, inverse)) = cut.zip(matrix.inverse()) else {
                return Some(Err(RasterReason::Clip));
            };
            for piece in pieces(&corners, &bounds, &near, inverse) {
                piece.write(&mut out);
            }
            around = Some(near[0]);
        }
        let area = around?;
        if out.is_empty() {
            let Some(inverse) = matrix.inverse() else {
                return Some(Err(RasterReason::Clip));
            };
            let corners = area.corners().map(|p| inverse.apply(p));
            Sub::outline(corners.to_vec()).write(&mut out);
        }
        Some(Ok(out))
    }

    /// Whether the inside of the path (filled with the rule of its operator) has nothing in `area`.
    fn leaves_out(&self, matrix: Matrix, area: &Rect, even: bool) -> bool {
        let area = area.grown(-EDGE);
        let middle = ((area.x0 + area.x1) / 2.0, (area.y0 + area.y1) / 2.0);
        let mut winding = 0i64;
        for sub in &self.subs {
            if sub.has_edge_in(matrix, &area) {
                return false;
            }
            for (from, segment) in sub.edges(true) {
                // Enough for outlines of straight lines; a curve may go around the area.
                let Segment::Line(to) = segment else {
                    return false;
                };
                let (p, q) = (matrix.apply(from), matrix.apply(to));
                if (p.1 <= middle.1) != (q.1 <= middle.1) {
                    let x = p.0 + (q.0 - p.0) * (middle.1 - p.1) / (q.1 - p.1);
                    if x > middle.0 {
                        winding += if q.1 > p.1 { 1 } else { -1 };
                    }
                }
            }
        }
        if even { winding % 2 == 0 } else { winding == 0 }
    }

    /// The path without its edges in the areas, for filling with the operator `rule`.
    fn filled(&self, matrix: Matrix, areas: &[Rect], pattern: bool, rule: &str) -> Paint {
        let mut out = String::new();
        let mut changed = false;
        for sub in &self.subs {
            let points: Vec<Point> = sub.points().into_iter().map(|p| matrix.apply(p)).collect();
            let Some(bounds) = Rect::of(&points) else {
                continue;
            };
            let near: Vec<Rect> = areas
                .iter()
                .filter(|area| meets_any(&bounds.corners(), &[**area]))
                .copied()
                .collect();
            if near.is_empty() {
                sub.write(&mut out);
                continue;
            }
            if near.iter().any(|area| area.holds(&bounds)) {
                changed = true;
                continue;
            }
            let mut inner = near.iter().map(|area| area.grown(-EDGE));
            if !inner.any(|area| sub.has_edge_in(matrix, &area)) {
                if pattern {
                    return Paint::Raster(RasterReason::Pattern);
                }
                sub.write(&mut out);
                continue;
            }
            let flat = bounds.x0 == bounds.x1 || bounds.y0 == bounds.y1;
            let cut = sub
                .corners(matrix)
                .filter(|_| !flat && near.len() <= MAX_CUTS)
                .zip(matrix.inverse());
            let Some((corners, inverse)) = cut else {
                return Paint::Raster(RasterReason::Path);
            };
            changed = true;
            let list = pieces(&corners, &bounds, &near, inverse);
            // Pieces of a single rectangle are painted one by one: PDFium fits a lone rectangle
            // to the pixels, and it should look the same after it was cut.
            let (alone, count) = (self.subs.len() == 1, list.len());
            for (i, piece) in list.iter().enumerate() {
                piece.write(&mut out);
                if alone && i + 1 < count {
                    out.push_str(&format!("{rule}\n"));
                }
            }
        }
        match (changed, out.is_empty()) {
            (false, _) => Paint::Same,
            (true, true) => Paint::New(out),
            (true, false) => Paint::New(format!("{out}{rule}\n")),
        }
    }
}

/// What is left of a rectangle with these corners, in the coordinates it is written in.
pub fn pieces(corners: &[Point; 4], bounds: &Rect, areas: &[Rect], inverse: Matrix) -> Vec<Sub> {
    let mut pieces = without(bounds, areas);
    // The direction of the outline decides together with the other parts of the path.
    let turn: f64 = (0..4)
        .map(|i| {
            let (p, q) = (corners[i], corners[(i + 1) % 4]);
            p.0 * q.1 - q.0 * p.1
        })
        .sum();
    if turn < 0.0 {
        pieces.iter_mut().for_each(|piece| piece.reverse());
    }
    let pieces = pieces.into_iter().filter(|piece| !piece.is_empty());
    let back = |piece: Vec<Point>| piece.into_iter().map(|p| inverse.apply(p)).collect();
    pieces.map(|piece| Sub::outline(back(piece))).collect()
}

/// A rectangle without the areas, as outlines.
fn without(rect: &Rect, areas: &[Rect]) -> Vec<Vec<Point>> {
    let inner = |v: f64, low: f64, high: f64| v > low && v < high;
    let xs = areas.iter().flat_map(|a| [a.x0, a.x1]);
    let ys = areas.iter().flat_map(|a| [a.y0, a.y1]);
    let xs = steps(
        xs.filter(|&x| inner(x, rect.x0, rect.x1))
            .chain([rect.x0, rect.x1]),
    );
    let ys = steps(
        ys.filter(|&y| inner(y, rect.y0, rect.y1))
            .chain([rect.y0, rect.y1]),
    );
    let kept = |c: usize, r: usize| {
        let (x, y) = ((xs[c] + xs[c + 1]) / 2.0, (ys[r] + ys[r + 1]) / 2.0);
        !areas
            .iter()
            .any(|a| inner(x, a.x0, a.x1) && inner(y, a.y0, a.y1))
    };
    outlines(&xs, &ys, kept)
}

impl Run<'_, '_> {
    /// `true`: `op` was an operator for paths.
    pub fn path_operator(&mut self, op: &Op) -> Walked<bool> {
        let unusual = RasterReason::Unusual;
        let path = &mut self.path;
        match &op.name[..] {
            b"m" => {
                let [x, y] = op.numbers().ok_or(unusual)?;
                path.start((x, y));
            }
            b"l" => {
                let [x, y] = op.numbers().ok_or(unusual)?;
                path.add(|_| Segment::Line((x, y)))?;
            }
            b"c" => {
                let [a, b, c, d, x, y] = op.numbers().ok_or(unusual)?;
                path.add(|_| Segment::Curve((a, b), (c, d), (x, y)))?;
            }
            b"v" => {
                let [c, d, x, y] = op.numbers().ok_or(unusual)?;
                path.add(|at| Segment::Curve(at, (c, d), (x, y)))?;
            }
            b"y" => {
                let [a, b, x, y] = op.numbers().ok_or(unusual)?;
                path.add(|_| Segment::Curve((a, b), (x, y), (x, y)))?;
            }
            b"h" => path.close(),
            b"re" => {
                let [x, y, w, h] = op.numbers().ok_or(unusual)?;
                path.start((x, y));
                for p in [(x + w, y), (x + w, y + h), (x, y + h)] {
                    path.add(|_| Segment::Line(p))?;
                }
                if let Some(sub) = path.subs.last_mut() {
                    sub.rectangle = true;
                }
                path.close();
            }
            b"W" | b"W*" => path.clip = Some((path.raw.len(), op.name == b"W*")),
            b"n" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                self.paint(op)?;
                return Ok(true);
            }
            // The matrix, the state and the text of a path that is not finished: readers differ.
            b"cm" | b"q" | b"Q" | b"BT" | b"Do" | b"sh" if !path.subs.is_empty() => {
                return Err(unusual);
            }
            _ => return Ok(false),
        }
        op.write(self.source(), &mut self.path.raw);
        Ok(true)
    }

    fn paint(&mut self, op: &Op) -> Walked {
        let mut path = std::mem::take(&mut self.path);
        let (matrix, areas) = (self.state.ctm, self.w.areas);
        let name = &op.name[..];
        if matches!(name, b"s" | b"b" | b"b*") {
            path.close();
        }
        let stroked = matches!(name, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*");
        let rule = match name {
            b"f" | b"F" | b"B" | b"b" => Some("f"),
            b"f*" | b"B*" | b"b*" => Some("f*"),
            _ => None,
        };
        let pattern = self.state.fill_pattern.is_some();
        let fill = rule.map(|rule| path.filled(matrix, areas, pattern, rule));
        let stroke = stroked.then(|| self.stroked(&path));

        for paint in [&fill, &stroke].into_iter().flatten() {
            if let Paint::Raster(reason) = paint {
                self.raster(*reason);
            }
        }
        let left = |p: &Option<Paint>| match p {
            Some(Paint::New(text)) => !text.is_empty(),
            other => other.is_some(),
        };
        if left(&fill) {
            self.state.uses_fill();
        }
        if left(&stroke) {
            self.state.uses_stroke();
        }
        let clip = match path.clip.and_then(|_| path.clipped(matrix, areas)) {
            Some(Err(reason)) => {
                self.raster(reason);
                None
            }
            Some(Ok(text)) => Some(text),
            None => None,
        };
        let changed = |p: &Option<Paint>| matches!(p, Some(Paint::New(_)));
        let cut = changed(&fill) || changed(&stroke);
        if cut || clip.is_some() {
            if cut || self.w.verify {
                self.w.removed.drawings += 1;
            }
            if cut {
                self.lose();
            }
            self.change();
            for (paint, operator) in [(fill, rule.unwrap_or("n")), (stroke, "S")] {
                match paint {
                    Some(Paint::New(text)) => self.write(&text),
                    // The other half of "fill and stroke" stays as it is.
                    Some(_) => {
                        let end = path.clip.map_or(path.raw.len(), |(at, _)| at);
                        self.out.extend_from_slice(&path.raw[..end]);
                        if matches!(name, b"s" | b"b" | b"b*") {
                            self.write("h\n");
                        }
                        self.write(operator);
                        self.write("\n");
                    }
                    None => {}
                }
            }
            match (path.clip, clip) {
                (Some((_, even)), Some(text)) => {
                    self.write(&text);
                    self.write(if even { "W*\nn\n" } else { "W\nn\n" });
                }
                // The operators as they were, the `W` among them, without paint.
                (Some(_), None) => {
                    self.out.extend_from_slice(&path.raw);
                    self.write("n\n");
                }
                _ => {}
            }
        } else {
            self.out.extend_from_slice(&path.raw);
            self.keep(op);
        }
        if let Some((_, even)) = path.clip {
            let hidden = &self.state.hidden;
            let hidden = areas.iter().enumerate().map(|(i, area)| {
                hidden.get(i).is_some_and(|h| *h) || path.leaves_out(matrix, area, even)
            });
            self.state.hidden = std::rc::Rc::new(hidden.collect());
            if let Some(bounds) = path.bounds(matrix) {
                let clip = self.state.clip;
                self.state.clip = Some(clip.map_or(bounds, |clip| clip.cut(bounds)));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rectangle_loses_the_area_and_has_no_seam() {
        let rect = Rect::new(0.0, 0.0, 100.0, 50.0);
        // From the side, across, and nothing left.
        let notch = without(&rect, &[Rect::new(40.0, 20.0, 60.0, 80.0)]);
        assert_eq!(notch.len(), 1);
        assert_eq!(notch[0].len(), 8);
        let across = without(&rect, &[Rect::new(40.0, -1.0, 60.0, 80.0)]);
        assert_eq!(across.len(), 2);
        assert!(without(&rect, &[Rect::new(-1.0, -1.0, 200.0, 80.0)]).is_empty());
    }

    #[test]
    fn a_curve_meets_only_what_it_runs_through() {
        let curve = Segment::Curve((0.0, 100.0), (100.0, 100.0), (100.0, 0.0));
        // Its top is at 75; the control points are higher.
        assert!(!hits(
            (0.0, 0.0),
            curve,
            &Rect::new(40.0, 80.0, 60.0, 90.0),
            HALVINGS
        ));
        assert!(hits(
            (0.0, 0.0),
            curve,
            &Rect::new(40.0, 70.0, 60.0, 90.0),
            HALVINGS
        ));
        assert!(!hits(
            (0.0, 0.0),
            curve,
            &Rect::new(40.0, 0.0, 60.0, 60.0),
            HALVINGS
        ));
    }
}
