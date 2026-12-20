//! Stroked lines under an area (#108): they end at its edge. A thick line that only passes stays as
//! it is, behind a clip path without the area, so that nothing is missing next to it.

use super::RasterReason;
use super::geom::{Matrix, Point, Rect, clip_line, meets};
use super::lexer::number;
use super::paths::{
    EDGE, HALVINGS, MAX_CUTS, Paint, Path, Segment, hits, mapped, pair, pieces, write_segment,
};
use super::walk::Run;

/// Half the width of a line (in points) from which on it is not just cut: the gap would be seen
/// next to the area.
const THICK: f64 = 0.75;
/// And up to which it is cut when there is no better way.
const CUTTABLE: f64 = 2.0;
/// The most numbers of dashes that are written again for one path.
const MAX_DASHES: usize = 20_000;

/// What a line paints: `half` its width to both sides, and so far over its ends.
fn painted(from: Point, to: Point, half: f64, before: f64, after: f64) -> [Point; 4] {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx.hypot(dy);
    let (x, y) = if length > 0.0 {
        (dx / length, dy / length)
    } else {
        (1.0, 0.0)
    };
    let at =
        |p: Point, along: f64, side: f64| (p.0 + x * along - y * side, p.1 + y * along + x * side);
    [
        at(from, -before, -half),
        at(to, after, -half),
        at(to, after, half),
        at(from, -before, half),
    ]
}

/// A line of segments that is left of a stroked path, and how far from the start of its subpath
/// it begins (for the dashes).
struct Rest {
    start: Point,
    segments: Vec<Segment>,
    from: f64,
}

impl Run<'_, '_> {
    /// The path without its lines in the areas, for stroking.
    pub fn stroked(&self, path: &Path) -> Paint {
        let matrix = self.state.ctm;
        let half = self.state.line_width / 2.0 * matrix.scale();
        let flat_ends = self.state.cap == 0.0;
        // A cap goes on by half the width after the end of the line.
        let reach = if flat_ends { half } else { 2.0 * half };
        let areas: Vec<Rect> = self
            .w
            .areas
            .iter()
            .map(|area| area.grown(half.max(EDGE) - EDGE))
            .collect();
        let cuts: Vec<Rect> = self.w.areas.iter().map(|a| a.grown(reach)).collect();
        let mut same = true;
        // The areas to leave out when the lines stay whole.
        let mut around: Vec<Rect> = Vec::new();
        let mut kept: Vec<Rest> = Vec::new();
        for sub in &path.subs {
            let mut edges = sub.edges(sub.closed);
            if edges.is_empty() {
                // A dot, when the line has round ends.
                edges.push((sub.start, Segment::Line(sub.start)));
            }
            let last = edges.len() - 1;
            let hit = |i: usize| {
                let area = &self.w.areas[i];
                edges.iter().enumerate().any(|(k, (start, segment))| {
                    let (from, segment) = (matrix.apply(*start), mapped(matrix, *segment));
                    let Segment::Line(to) = segment else {
                        return hits(from, segment, &areas[i], HALVINGS);
                    };
                    // Over its ends a line goes by its cap or by the corner with the next one.
                    let over = |end: bool| {
                        let lone = end && !sub.closed && from != to;
                        if lone && flat_ends { 0.0 } else { half }
                    };
                    let quad = painted(from, to, half, over(k == 0), over(k == last));
                    meets(&quad, &area.grown(-EDGE))
                })
            };
            let near: Vec<usize> = (0..areas.len()).filter(|&i| hit(i)).collect();
            let whole = |kept: &mut Vec<Rest>| {
                kept.push(Rest {
                    start: sub.start,
                    segments: sub.segments.clone(),
                    from: if sub.closed { -1.0 } else { 0.0 },
                });
            };
            if near.is_empty() {
                whole(&mut kept);
                continue;
            }
            let points = sub.points().into_iter().map(|p| matrix.apply(p));
            let points: Vec<Point> = points.collect();
            let bounds = Rect::of(&points);
            let inside = |area: &Rect| bounds.is_some_and(|b| area.holds(&b.grown(half)));
            if self.w.areas.iter().any(inside) {
                same = false;
                continue;
            }
            // A thick line that only passes: what is left on both sides of the area tells all
            // about it, so it stays as it is, and nothing of it is painted in the area.
            let passes = |i: &usize| {
                let area = self.w.areas[*i].grown(reach);
                let lines = edges.iter().all(|(from, segment)| {
                    let (from, segment) = (matrix.apply(*from), mapped(matrix, *segment));
                    matches!(segment, Segment::Line(_)) || !hits(from, segment, &area, HALVINGS)
                });
                let ends = |p: &Point| meets(&[*p; 4], &area);
                lines && !points.iter().any(ends)
            };
            if half > THICK && near.iter().all(passes) {
                whole(&mut kept);
                let hidden = |i: &usize| self.state.hidden.get(*i).is_some_and(|h| *h);
                if !near.iter().all(hidden) {
                    same = false;
                    around.extend(near.iter().map(|&i| self.w.areas[i]));
                }
                continue;
            }
            same = false;
            // A single line with flat ends can be cut at the edge of an area that covers it.
            let result = if half > THICK && self.ends_at(&edges, &near, half) {
                cut(&edges, matrix, &areas, self.w.areas)
            } else if half > CUTTABLE {
                None
            } else {
                cut(&edges, matrix, &areas, &cuts)
            };
            match result {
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
        // The phase of the dashes that is set; a piece has one of its own.
        let (mut set, mut changes) = (dash.1, 0);
        for rest in &kept {
            let phase = dash.1 + rest.from.max(0.0);
            if !dash.0.is_empty() && phase != set {
                if std::mem::take(&mut waiting) {
                    out.push_str("S\n");
                }
                out.push_str(&format!("[{dashes}] {} d\n", number(phase)));
                set = phase;
                changes += 1;
                if changes * dash.0.len() > MAX_DASHES {
                    return Paint::Raster(RasterReason::Path);
                }
            }
            out.push_str(&format!("{} m\n", pair(rest.start)));
            for segment in &rest.segments {
                write_segment(*segment, &mut out);
            }
            if rest.from < 0.0 {
                out.push_str("h\n");
            }
            waiting = true;
        }
        if waiting {
            out.push_str("S\n");
        }
        if set != dash.1 {
            out.push_str(&format!("[{dashes}] {} d\n", number(dash.1)));
        }
        if !around.is_empty() {
            let Some(clip) = self.all_but(&around, path, half) else {
                return Paint::Raster(RasterReason::Path);
            };
            out = format!("q\n{clip}W\nn\n{out}Q\n");
        }
        Paint::New(out)
    }

    /// Whether the path is one line along an axis with flat ends, and the areas `near` cover its
    /// whole width: it can end at their edges.
    fn ends_at(&self, edges: &[(Point, Segment)], near: &[usize], half: f64) -> bool {
        let &[(from, Segment::Line(to))] = edges else {
            return false;
        };
        let matrix = self.state.ctm;
        let (p, q) = (matrix.apply(from), matrix.apply(to));
        let level = (p.1 - q.1).abs() < 1e-6;
        if self.state.cap != 0.0 || p == q || !(level || (p.0 - q.0).abs() < 1e-6) {
            return false;
        }
        let Some(line) = Rect::of(&painted(p, q, half, 0.0, 0.0)) else {
            return false;
        };
        near.iter().map(|&i| &self.w.areas[i]).all(|area| {
            if level {
                area.y0 <= line.y0 + EDGE && area.y1 >= line.y1 - EDGE
            } else {
                area.x0 <= line.x0 + EDGE && area.x1 >= line.x1 - EDGE
            }
        })
    }

    /// A clip path around everything `path` paints, without `areas`.
    fn all_but(&self, areas: &[Rect], path: &Path, half: f64) -> Option<String> {
        let matrix = self.state.ctm;
        let inverse = matrix.inverse()?;
        let mut bounds = path.bounds(matrix)?;
        for area in areas {
            bounds = Rect {
                x0: bounds.x0.min(area.x0),
                y0: bounds.y0.min(area.y0),
                x1: bounds.x1.max(area.x1),
                y1: bounds.y1.max(area.y1),
            };
        }
        // The corners of a thick line may be pointed.
        let bounds = bounds.grown(12.0 * half + 10.0);
        let size = bounds.x1 - bounds.x0 + bounds.y1 - bounds.y0;
        if areas.len() > MAX_CUTS || !size.is_finite() {
            return None;
        }
        let mut out = String::new();
        for piece in pieces(&bounds.corners(), &bounds, areas, inverse) {
            piece.write(&mut out);
        }
        Some(out)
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
