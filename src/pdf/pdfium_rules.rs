//! The straight rules of a page for the tables of the export to Word (#195): thin filled
//! rectangles, stroked lines and the edges of stroked rectangles, horizontal or vertical, also
//! inside form XObjects. They are given in the space of [`PageText`] (points, top left, after
//! the rotation and the crop of the page), so the detection of tables (`textflow_tables.rs`)
//! can compare them with the boxes of the letters.
//!
//! The same walk gives the points the measuring tools snap to (#200): the vertices of what is drawn,
//! in the same space ([`LocalEngine::read_page_snap_points`]).

use super::*;
use crate::pdf::picture_render::{Affine, device_affine};

/// A path or form object counts; a page with more rules than this is a drawing (CAD, a map), and
/// no table is looked for.
const MAX_RULES: usize = 20_000;
/// How many objects inside forms are looked at on one page.
const MAX_OBJECTS: usize = 200_000;
/// How deep forms are followed.
const MAX_DEPTH: usize = 12;
/// A filled rectangle with a side under this is a rule (points).
const THIN: f32 = 3.0;
/// A segment is straight when its other coordinate differs by less than this (points).
const STRAIGHT: f32 = 0.35;
/// A rule shorter than this is no part of a table (points).
const MIN_LENGTH: f32 = 4.0;

/// How many points of a page are kept for snapping; a drawing with more is cut off there.
const MAX_SNAP: usize = crate::pdf::MAX_SNAP_POINTS;
/// Points nearer than this (points) are one.
const SNAP_GRID: f32 = 0.05;

/// A segment in the space of the page before the conversion to the view.
type Seg = ((f32, f32), (f32, f32), f32);

struct Walk {
    forms: Vec<PdfMatrix>,
    /// The segments (from, to, thickness) in page points.
    segments: Vec<Seg>,
    objects: usize,
    /// The walk stops: too many objects or rules.
    overflow: bool,
    /// The walk collects the points to snap to (page points) and not the rules.
    snapping: bool,
    points: Vec<(f32, f32)>,
}

/// A part of a path: its points (the end points of curves among them), whether it is closed, and
/// whether it has a curve.
struct Sub {
    points: Vec<(f32, f32)>,
    closed: bool,
    curved: bool,
}

impl Walk {
    fn new(snapping: bool) -> Self {
        Walk {
            forms: Vec::new(),
            segments: Vec::new(),
            objects: 0,
            overflow: false,
            snapping,
            points: Vec::new(),
        }
    }

    fn visit(&mut self, object: &PdfPageObject) {
        if self.overflow {
            return;
        }
        self.objects += 1;
        if self.objects > MAX_OBJECTS
            || self.segments.len() > MAX_RULES
            || self.points.len() >= MAX_SNAP
        {
            self.overflow = true;
            return;
        }
        if let Some(path) = object.as_path_object() {
            self.path(path);
        } else if let Some(form) = object.as_x_object_form_object() {
            if self.forms.len() >= MAX_DEPTH {
                return;
            }
            let Ok(matrix) = form.matrix() else { return };
            self.forms.push(matrix);
            for index in 0..form.len() {
                if let Ok(child) = form.get(index) {
                    self.visit(&child);
                }
            }
            self.forms.pop();
        } else if self.snapping
            && let Some(image) = object.as_image_object()
            && let Ok(own) = image.matrix()
        {
            // The corners of a picture: its unit square through the matrices.
            for (x, y) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                let p = self.to_page(&own, x, y);
                self.points.push(p);
            }
        }
    }

    /// A point of the path object to the space of the page.
    fn to_page(&self, own: &PdfMatrix, x: f32, y: f32) -> (f32, f32) {
        let (mut x, mut y) = own.apply_to_points(PdfPoints::new(x), PdfPoints::new(y));
        for matrix in self.forms.iter().rev() {
            (x, y) = matrix.apply_to_points(x, y);
        }
        (x.value, y.value)
    }

    fn path(&mut self, path: &PdfPagePathObject) {
        let filled = path
            .fill_mode()
            .is_ok_and(|m| m != PdfPathFillMode::None && !is_paper(path.fill_color().ok()));
        let stroked = path.is_stroked().unwrap_or(false) && !is_paper(path.stroke_color().ok());
        if !filled && !stroked {
            return;
        }
        let Ok(own) = path.matrix() else { return };
        let subs = self.subpaths(path, &own);
        if self.snapping {
            for sub in &subs {
                self.snap_subpath(&sub.points, sub.closed, filled, stroked);
            }
            return;
        }
        // The line width goes through the matrices too (a uniform scale is all that is used).
        let scale = |m: &PdfMatrix| (m.a() * m.d() - m.b() * m.c()).abs();
        let mut factor = scale(&own);
        for m in &self.forms {
            factor *= scale(m);
        }
        let width = path.stroke_width().map_or(0.0, |w| w.value) * factor.sqrt();
        // A subpath with a curve is skipped.
        for sub in subs.iter().filter(|s| !s.curved) {
            self.subpath(&sub.points, sub.closed, filled, stroked, width);
        }
    }

    /// The parts of a path in the space of the page.
    fn subpaths(&self, path: &PdfPagePathObject, own: &PdfMatrix) -> Vec<Sub> {
        let mut subs: Vec<Sub> = Vec::new();
        let mut now = Sub {
            points: Vec::new(),
            closed: false,
            curved: false,
        };
        // A curve is three points in PDFium: two controls and its end.
        let mut bezier = 0;
        for segment in path.segments().iter() {
            let (x, y) = segment.point();
            let p = self.to_page(own, x.value, y.value);
            match segment.segment_type() {
                PdfPathSegmentType::MoveTo => {
                    if !now.points.is_empty() {
                        subs.push(std::mem::replace(
                            &mut now,
                            Sub {
                                points: Vec::new(),
                                closed: false,
                                curved: false,
                            },
                        ));
                    }
                    bezier = 0;
                    now.points.push(p);
                }
                PdfPathSegmentType::LineTo => now.points.push(p),
                _ => {
                    now.curved = true;
                    bezier += 1;
                    if bezier % 3 == 0 {
                        now.points.push(p);
                    }
                }
            }
            if segment.is_close() {
                now.closed = true;
            }
        }
        if !now.points.is_empty() {
            subs.push(now);
        }
        subs
    }

    /// The points of a part of a path to snap to: its vertices; a rectangle gives its corners, a
    /// thin filled one (a drawn rule) the two ends of its centre line.
    fn snap_subpath(&mut self, points: &[(f32, f32)], closed: bool, filled: bool, stroked: bool) {
        if let Some((xs, ys)) = axis_rect(points, closed) {
            let (wd, ht) = (xs.1 - xs.0, ys.1 - ys.0);
            if filled && !stroked && (wd <= THIN || ht <= THIN) {
                if wd >= ht {
                    let y = (ys.0 + ys.1) / 2.0;
                    self.points.extend([(xs.0, y), (xs.1, y)]);
                } else {
                    let x = (xs.0 + xs.1) / 2.0;
                    self.points.extend([(x, ys.0), (x, ys.1)]);
                }
            } else {
                self.points
                    .extend([(xs.0, ys.0), (xs.1, ys.0), (xs.1, ys.1), (xs.0, ys.1)]);
            }
            return;
        }
        self.points.extend_from_slice(points);
    }

    fn subpath(
        &mut self,
        points: &[(f32, f32)],
        closed: bool,
        filled: bool,
        stroked: bool,
        w: f32,
    ) {
        // A rectangle: four corners (a fifth that returns to the start is the same corner).
        if let Some((xs, ys)) = axis_rect(points, closed) {
            let (wd, ht) = (xs.1 - xs.0, ys.1 - ys.0);
            if filled && (wd <= THIN || ht <= THIN) {
                // A thin filled rectangle is a rule along its long side.
                if wd >= ht {
                    let y = (ys.0 + ys.1) / 2.0;
                    self.segments.push(((xs.0, y), (xs.1, y), ht));
                } else {
                    let x = (xs.0 + xs.1) / 2.0;
                    self.segments.push(((x, ys.0), (x, ys.1), wd));
                }
            }
            if stroked {
                for seg in [
                    ((xs.0, ys.0), (xs.1, ys.0)),
                    ((xs.0, ys.1), (xs.1, ys.1)),
                    ((xs.0, ys.0), (xs.0, ys.1)),
                    ((xs.1, ys.0), (xs.1, ys.1)),
                ] {
                    self.segments.push((seg.0, seg.1, w));
                }
            }
            return;
        }
        // Lines: each straight piece of a stroked path.
        if stroked {
            for pair in points.windows(2) {
                self.segments.push((pair[0], pair[1], w));
            }
            if closed && points.len() > 2 {
                self.segments.push((points[points.len() - 1], points[0], w));
            }
        }
    }
}

/// The ranges of x and y of a part of a path that is a rectangle along the axes.
fn axis_rect(points: &[(f32, f32)], closed: bool) -> Option<((f32, f32), (f32, f32))> {
    let mut corners = points.to_vec();
    if corners.len() == 5 && near(corners[0], corners[4]) {
        corners.pop();
    }
    if corners.len() != 4 || !(closed || points.len() == 5) {
        return None;
    }
    let xs = range(&corners, |c| c.0);
    let ys = range(&corners, |c| c.1);
    let axis = corners
        .iter()
        .all(|c| (xs.0 - c.0).abs() < STRAIGHT || (xs.1 - c.0).abs() < STRAIGHT)
        && corners
            .iter()
            .all(|c| (ys.0 - c.1).abs() < STRAIGHT || (ys.1 - c.1).abs() < STRAIGHT);
    axis.then_some((xs, ys))
}

fn near(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() < STRAIGHT && (a.1 - b.1).abs() < STRAIGHT
}

/// The range (min, max) of a coordinate of a list of points.
fn range(points: &[(f32, f32)], f: impl Fn(&(f32, f32)) -> f32) -> (f32, f32) {
    points
        .iter()
        .map(f)
        .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

/// White (or without opacity): the paper, which is no rule.
fn is_paper(color: Option<PdfColor>) -> bool {
    color.is_some_and(|c| c.alpha() < 16 || (c.red() >= 245 && c.green() >= 245 && c.blue() >= 245))
}

/// The segments converted to the view: horizontal and vertical ones only, as thin rectangles.
fn to_view(segments: &[Seg], to_view: &Affine) -> Vec<TextRect> {
    let mut out = Vec::new();
    for &(a, b, thickness) in segments {
        let (ax, ay) = to_view.apply(f64::from(a.0), f64::from(a.1));
        let (bx, by) = to_view.apply(f64::from(b.0), f64::from(b.1));
        let (ax, ay, bx, by) = (
            (ax / f64::from(TEXT_SCALE)) as f32,
            (ay / f64::from(TEXT_SCALE)) as f32,
            (bx / f64::from(TEXT_SCALE)) as f32,
            (by / f64::from(TEXT_SCALE)) as f32,
        );
        // Half of the line width on each side; a hairline gets a tiny one so the rectangle is not
        // empty. The width is in points of the page, the same in the view.
        let half = (thickness / 2.0).clamp(0.05, THIN);
        let (dx, dy) = ((ax - bx).abs(), (ay - by).abs());
        if dy < STRAIGHT && dx >= MIN_LENGTH {
            let y = (ay + by) / 2.0;
            out.push(TextRect {
                x0: ax.min(bx),
                y0: y - half,
                x1: ax.max(bx),
                y1: y + half,
            });
        } else if dx < STRAIGHT && dy >= MIN_LENGTH {
            let x = (ax + bx) / 2.0;
            out.push(TextRect {
                x0: x - half,
                y0: ay.min(by),
                x1: x + half,
                y1: ay.max(by),
            });
        }
    }
    out
}

impl LocalEngine {
    pub(super) fn read_page_rules(
        &self,
        doc: DocId,
        page: usize,
    ) -> Result<Vec<TextRect>, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let page = document
            .pages()
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let mut walk = Walk::new(false);
        for object in page.objects().iter() {
            walk.visit(&object);
            if walk.overflow {
                return Ok(Vec::new());
            }
        }
        if walk.segments.is_empty() {
            return Ok(Vec::new());
        }
        let config = PdfRenderConfig::new().set_target_size(
            (page.width().value * TEXT_SCALE).round() as i32,
            (page.height().value * TEXT_SCALE).round() as i32,
        );
        let Some(affine) = device_affine(&page, &config) else {
            return Ok(Vec::new());
        };
        let rules = to_view(&walk.segments, &affine);
        Ok(if rules.len() > MAX_RULES {
            Vec::new()
        } else {
            rules
        })
    }
}

impl LocalEngine {
    /// The points of a page the measuring tools snap to (#200), in the space of the page as shown
    /// (the one of [`Self::read_page_rules`]): the vertices of the visible paths, the corners of
    /// rectangles and pictures, the ends of drawn rules; each place once, none off the page. A page
    /// with too much on it gives what the walk reached.
    pub(super) fn read_page_snap_points(
        &self,
        doc: DocId,
        page: usize,
    ) -> Result<Vec<(f32, f32)>, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let page = document
            .pages()
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let mut walk = Walk::new(true);
        for object in page.objects().iter() {
            walk.visit(&object);
            if walk.overflow {
                break;
            }
        }
        let (width, height) = (page.width().value, page.height().value);
        let config = PdfRenderConfig::new().set_target_size(
            (width * TEXT_SCALE).round() as i32,
            (height * TEXT_SCALE).round() as i32,
        );
        let Some(affine) = device_affine(&page, &config) else {
            return Ok(Vec::new());
        };
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for (x, y) in walk.points {
            let (x, y) = affine.apply(f64::from(x), f64::from(y));
            let (x, y) = (
                (x / f64::from(TEXT_SCALE)) as f32,
                (y / f64::from(TEXT_SCALE)) as f32,
            );
            let inside = x >= -0.5 && y >= -0.5 && x <= width + 0.5 && y <= height + 0.5;
            let cell = (
                (x / SNAP_GRID).round() as i32,
                (y / SNAP_GRID).round() as i32,
            );
            if inside && x.is_finite() && y.is_finite() && seen.insert(cell) {
                out.push((x, y));
            }
        }
        Ok(out)
    }
}
