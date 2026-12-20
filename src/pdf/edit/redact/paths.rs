//! The path operators of a content stream (#108). A path without an edge in an area stays: it is
//! outside, or covers the area evenly. What is wholly inside goes, straight lines and rectangles
//! are cut, and any other edge in an area needs a picture of the page.

use super::RasterReason;
use super::geom::{Matrix, Point, Rect, clip_line, meets_any, outlines, steps};
use super::lexer::{Op, number};
use super::walk::{Run, Walked};

/// An edge that runs along the border of an area is not in it.
const EDGE: f64 = 0.001;
/// How often a curve is halved to see whether it meets an area.
const HALVINGS: usize = 12;
/// More areas than this in one rectangle are not cut out one by one.
const MAX_CUTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Segment {
    Line(Point),
    Curve(Point, Point, Point),
}

impl Segment {
    fn end(self) -> Point {
        match self {
            Segment::Line(p) | Segment::Curve(_, _, p) => p,
        }
    }
}

#[derive(Clone, Debug)]
struct Sub {
    start: Point,
    segments: Vec<Segment>,
    closed: bool,
    /// Written with `re`.
    rectangle: bool,
}

/// The path being built, in the coordinates it is written in.
#[derive(Default)]
pub struct Path {
    subs: Vec<Sub>,
    /// Its operators as they were read.
    raw: Vec<u8>,
    /// There was a `W`, which waits for the end of the path: how long `raw` was before it.
    clip: Option<usize>,
    /// The last subpath was closed: the next segment starts a new one.
    ended: bool,
}

/// What happens to the paint of a path.
#[derive(PartialEq)]
enum Paint {
    Same,
    /// The new paths, as text.
    New(String),
    Raster(RasterReason),
}

fn pair((x, y): Point) -> String {
    format!("{} {}", number(x), number(y))
}

impl Sub {
    fn points(&self) -> Vec<Point> {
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
    fn edges(&self, closed: bool) -> Vec<(Point, Segment)> {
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

    fn write(&self, out: &mut String) {
        out.push_str(&format!("{} m\n", pair(self.start)));
        for segment in &self.segments {
            write_segment(*segment, out);
        }
        if self.closed {
            out.push_str("h\n");
        }
    }
}

fn write_segment(segment: Segment, out: &mut String) {
    match segment {
        Segment::Line(p) => out.push_str(&format!("{} l\n", pair(p))),
        Segment::Curve(a, b, p) => {
            out.push_str(&format!("{} {} {} c\n", pair(a), pair(b), pair(p)));
        }
    }
}

/// Whether a segment (given on the page) meets a rectangle.
fn hits(from: Point, segment: Segment, rect: &Rect, depth: usize) -> bool {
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

fn mapped(matrix: Matrix, segment: Segment) -> Segment {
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

    fn bounds(&self, matrix: Matrix) -> Option<Rect> {
        let points: Vec<Point> = self
            .subs
            .iter()
            .flat_map(Sub::points)
            .map(|p| matrix.apply(p))
            .collect();
        Rect::of(&points)
    }

    /// Whether a part that is no rectangle has an edge in an area.
    fn clips_in(&self, matrix: Matrix, areas: &[Rect]) -> bool {
        self.subs
            .iter()
            .filter(|sub| !sub.rectangle && sub.corners(matrix).is_none())
            .any(|sub| {
                sub.edges(true).iter().any(|(from, segment)| {
                    let (from, segment) = (matrix.apply(*from), mapped(matrix, *segment));
                    areas
                        .iter()
                        .any(|area| hits(from, segment, &area.grown(-EDGE), HALVINGS))
                })
            })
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
            let edge = sub.edges(true).iter().any(|(from, segment)| {
                let (from, segment) = (matrix.apply(*from), mapped(matrix, *segment));
                near.iter()
                    .any(|area| hits(from, segment, &area.grown(-EDGE), HALVINGS))
            });
            if !edge {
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
            let mut pieces = without(&bounds, &near);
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
            // Pieces of a single rectangle are painted one by one: PDFium fits a lone rectangle
            // to the pixels, and it should look the same after it was cut.
            let (alone, count) = (self.subs.len() == 1, pieces.len());
            for (i, piece) in pieces.into_iter().enumerate() {
                let mut points = piece.into_iter().map(|p| inverse.apply(p));
                if let Some(start) = points.next() {
                    let sub = Sub {
                        start,
                        segments: points.map(Segment::Line).collect(),
                        closed: true,
                        rectangle: false,
                    };
                    sub.write(&mut out);
                    if alone && i + 1 < count {
                        out.push_str(&format!("{rule}\n"));
                    }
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

/// A line of segments that is left of a stroked path, and how far from the start of its subpath
/// it begins (for the dashes).
struct Rest {
    start: Point,
    segments: Vec<Segment>,
    from: f64,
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
            b"W" | b"W*" => path.clip = Some(path.raw.len()),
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
        let fill = rule.map(|rule| path.filled(matrix, areas, self.state.fill_pattern, rule));
        let stroke = stroked.then(|| self.stroked(&path));

        for paint in [&fill, &stroke].into_iter().flatten() {
            if let Paint::Raster(reason) = paint {
                self.raster(*reason);
            }
        }
        let changed = |p: &Option<Paint>| matches!(p, Some(Paint::New(_)));
        if changed(&fill) || changed(&stroke) {
            self.w.removed.drawings += 1;
            self.lose();
            for (paint, operator) in [(fill, rule.unwrap_or("n")), (stroke, "S")] {
                match paint {
                    Some(Paint::New(text)) => self.write(&text),
                    // The other half of "fill and stroke" stays as it is.
                    Some(_) => {
                        let end = path.clip.unwrap_or(path.raw.len());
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
            if path.clip.is_some() {
                // The operators as they were, the `W` among them, without paint.
                self.out.extend_from_slice(&path.raw);
                self.write("n\n");
            }
        } else {
            self.out.extend_from_slice(&path.raw);
            self.keep(op);
        }
        if path.clip.is_some() {
            if path.clips_in(matrix, areas) {
                self.raster(RasterReason::Clip);
            }
            if let Some(bounds) = path.bounds(matrix) {
                let clip = self.state.clip;
                self.state.clip = Some(clip.map_or(bounds, |clip| clip.cut(bounds)));
            }
        }
        Ok(())
    }

    /// The path without its lines in the areas, for stroking.
    fn stroked(&self, path: &Path) -> Paint {
        let matrix = self.state.ctm;
        let half = self.state.line_width / 2.0 * matrix.scale();
        // A cap goes on by half the width after the end of the line.
        let reach = if self.state.cap == 0.0 {
            half
        } else {
            2.0 * half
        };
        let areas: Vec<Rect> = self
            .w
            .areas
            .iter()
            .map(|area| area.grown(half.max(EDGE) - EDGE))
            .collect();
        let cuts: Vec<Rect> = self.w.areas.iter().map(|a| a.grown(reach)).collect();
        let mut same = true;
        let mut kept: Vec<Rest> = Vec::new();
        for sub in &path.subs {
            let edges = sub.edges(sub.closed);
            let hit = edges.iter().any(|(from, segment)| {
                let (from, segment) = (matrix.apply(*from), mapped(matrix, *segment));
                areas.iter().any(|area| hits(from, segment, area, HALVINGS))
            });
            let bounds = Rect::of(
                &sub.points()
                    .iter()
                    .map(|p| matrix.apply(*p))
                    .collect::<Vec<_>>(),
            );
            let meets = bounds.is_some_and(|b| meets_any(&b.grown(half).corners(), self.w.areas));
            if !hit || !meets {
                kept.push(Rest {
                    start: sub.start,
                    segments: sub.segments.clone(),
                    from: if sub.closed { -1.0 } else { 0.0 },
                });
                continue;
            }
            same = false;
            let inside = |area: &Rect| bounds.is_some_and(|b| area.holds(&b.grown(half)));
            if self.w.areas.iter().any(inside) {
                continue;
            }
            match cut(&edges, matrix, &areas, &cuts) {
                Some(mut list) => {
                    // The line that ends where the subpath starts goes on there.
                    let joined = sub.closed
                        && list.len() > 1
                        && list[0].start == sub.start
                        && list[0].from == 0.0
                        && list
                            .last()
                            .and_then(|l| l.segments.last())
                            .is_some_and(|s| s.end() == sub.start);
                    if joined && let Some(mut last) = list.pop() {
                        let first = list.remove(0);
                        last.segments.extend(first.segments);
                        list.push(last);
                    }
                    kept.extend(list);
                }
                None => return Paint::Raster(RasterReason::Path),
            }
        }
        if same {
            return Paint::Same;
        }
        let dash = std::rc::Rc::clone(&self.state.dash);
        let dashes: Vec<String> = dash.0.iter().map(|v| number(*v)).collect();
        let dashes = dashes.join(" ");
        let mut out = String::new();
        let mut waiting = false;
        for rest in &kept {
            // Every piece of a dashed line has a phase of its own.
            if !dash.0.is_empty() {
                let phase = number(dash.1 + rest.from.max(0.0));
                out.push_str(&format!("[{dashes}] {phase} d\n"));
            }
            out.push_str(&format!("{} m\n", pair(rest.start)));
            for segment in &rest.segments {
                write_segment(*segment, &mut out);
            }
            if rest.from < 0.0 {
                out.push_str("h\n");
            }
            waiting = dash.0.is_empty();
            if !waiting {
                out.push_str("S\n");
            }
        }
        if waiting {
            out.push_str("S\n");
        } else if !kept.is_empty() {
            out.push_str(&format!("[{dashes}] {} d\n", number(dash.1)));
        }
        Paint::New(out)
    }
}

/// The parts of a subpath outside of `cuts`; `None` when a curve meets one of `areas`.
fn cut(
    edges: &[(Point, Segment)],
    matrix: Matrix,
    areas: &[Rect],
    cuts: &[Rect],
) -> Option<Vec<Rest>> {
    let mut list: Vec<Rest> = Vec::new();
    // Whether the next segment goes on with the last piece.
    let mut open = false;
    let mut length = 0.0;
    for &(from, segment) in edges {
        let (a, mapped) = (matrix.apply(from), mapped(matrix, segment));
        let Segment::Line(to) = segment else {
            if areas.iter().any(|area| hits(a, mapped, area, HALVINGS)) {
                return None;
            }
            push(&mut list, open, from, segment, length);
            open = true;
            // The length of a curve is only needed for dashes: a fine polygon is near enough.
            length += curve_length(from, segment);
            continue;
        };
        let b = mapped.end();
        // The parts of the line that go, in order.
        let mut gone: Vec<(f64, f64)> = areas
            .iter()
            .zip(cuts)
            .filter(|(area, _)| clip_line(a, b, area).is_some())
            .filter_map(|(_, cut)| clip_line(a, b, cut))
            .collect();
        gone.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut parts = Vec::new();
        let mut done = 0.0;
        for (start, end) in gone {
            if start > done {
                parts.push((done, start));
            }
            done = f64::max(done, end);
        }
        if done < 1.0 {
            parts.push((done, 1.0));
        }
        let at = |t: f64| (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        let whole = (to.0 - from.0).hypot(to.1 - from.1);
        let before = std::mem::take(&mut open);
        for (start, end) in parts {
            let (goes_on, first) = (before && start == 0.0, at(start));
            let last = if end == 1.0 { to } else { at(end) };
            push(
                &mut list,
                goes_on,
                first,
                Segment::Line(last),
                length + start * whole,
            );
            open = end == 1.0;
        }
        length += whole;
    }
    Some(list)
}

fn push(list: &mut Vec<Rest>, goes_on: bool, start: Point, segment: Segment, from: f64) {
    match list.last_mut() {
        Some(last) if goes_on => last.segments.push(segment),
        _ => list.push(Rest {
            start,
            segments: vec![segment],
            from,
        }),
    }
}

fn curve_length(from: Point, segment: Segment) -> f64 {
    let Segment::Curve(a, b, to) = segment else {
        return 0.0;
    };
    let at = |t: f64| {
        let u = 1.0 - t;
        let mix = |p: f64, q: f64, r: f64, s: f64| {
            u * u * u * p + 3.0 * u * u * t * q + 3.0 * u * t * t * r + t * t * t * s
        };
        (mix(from.0, a.0, b.0, to.0), mix(from.1, a.1, b.1, to.1))
    };
    (0..32)
        .map(|i| {
            let (p, q) = (at(f64::from(i) / 32.0), at(f64::from(i + 1) / 32.0));
            (q.0 - p.0).hypot(q.1 - p.1)
        })
        .sum()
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
