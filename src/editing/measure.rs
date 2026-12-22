//! Measuring (#125) as the document keeps it: which scale applies where, the perimeter and area
//! being placed point by point, and the line of a calibration. The shapes themselves (a distance,
//! a perimeter, an area) are ordinary shapes: they are picked, moved, restyled, listed and undone
//! like the others (see `shapes.rs`).

use std::collections::{BTreeMap, HashMap};

use super::{DocEdit, Phase};
use crate::pdf::PageSize;
use crate::pdf::annot::Annot;
use crate::pdf::edit::PageId;
use crate::pdf::measure::{Scale, Unit, Viewport, viewport_scale};
use crate::pdf::shape::{Geometry, Point, Shape, ShapeKind, ShapeStyle, snap_angle};
use crate::pdf::shape_measure;

/// A perimeter or area being placed.
#[derive(Clone, Debug)]
struct Placing {
    kind: ShapeKind,
    page: usize,
    size: (f32, f32),
    points: Vec<Point>,
    /// Where the pointer is now: the end of the segment that is drawn live.
    hover: Option<Point>,
    scale: Scale,
    style: ShapeStyle,
}

/// The line drawn with the Calibrate tool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationLine {
    pub page: usize,
    pub from: Point,
    pub to: Point,
    /// The button went up: the window asks for the real length.
    pub done: bool,
}

/// The line of a calibration that is shorter than this (points) is a slip of the hand.
const MIN_CALIBRATION: f32 = 4.0;

#[derive(Debug, Default)]
pub(super) struct MeasureState {
    /// The unit new measurements are shown in (the setting of the program).
    unit: Unit,
    /// What the user calibrated: by page (slot, so that moving pages does not mix them up) and
    /// for the whole document.
    pages: HashMap<PageId, Scale>,
    document: Option<Scale>,
    /// The `/VP` scales of the file, by page slot.
    viewports: BTreeMap<PageId, Vec<Viewport>>,
    placing: Option<Placing>,
    line: Option<CalibrationLine>,
    /// A press of a measuring tool was ignored because the document cannot be edited.
    denied: bool,
    pub(super) snap: super::snap::SnapState,
}

impl DocEdit {
    pub(super) fn set_viewports(&mut self, viewports: BTreeMap<PageId, Vec<Viewport>>) {
        self.measure.viewports = viewports;
    }

    /// The unit the measurements made from now on are shown in.
    pub fn set_measure_unit(&mut self, unit: Unit) {
        self.measure.unit = unit;
    }

    /// The scale that applies at a point of a page, shown in the unit chosen: the page calibrated
    /// by the user, the document calibrated by the user, the viewport of the file there, the
    /// scale of the newest measurement of the page, then of the document, and 1:1 at last.
    pub fn scale_at(&self, page: usize, x: f32, y: f32) -> Scale {
        let slot = self.slot_of(page);
        let found = self
            .measure
            .pages
            .get(&slot)
            .copied()
            .or(self.measure.document)
            .or_else(|| viewport_scale(self.measure.viewports.get(&slot)?, x, y))
            .or_else(|| self.newest_measure(page));
        found
            .unwrap_or(Scale::paper(self.measure.unit))
            .with_unit(self.measure.unit)
    }

    /// The scale of the newest measurement on the page, else on any page.
    fn newest_measure(&self, page: usize) -> Option<Scale> {
        let measures = || {
            self.notes.iter().rev().filter_map(|(_, n)| match &n.annot {
                Annot::Shape(s) => s.measure.map(|m| (s.page, m)),
                _ => None,
            })
        };
        measures()
            .find(|(p, _)| *p == page)
            .or_else(|| measures().next())
            .map(|(_, scale)| scale)
    }

    /// The user calibrated: one page (view index), or the whole document, which also forgets what
    /// was calibrated for single pages. The measurements that exist keep their own scale.
    pub fn calibrate(&mut self, page: Option<usize>, scale: Scale) {
        match page {
            Some(page) => {
                let slot = self.slot_of(page);
                self.measure.pages.insert(slot, scale);
            }
            None => {
                self.measure.pages.clear();
                self.measure.document = Some(scale);
            }
        }
    }

    /// A measuring tool was used and the document cannot be edited (reported once).
    pub fn take_measure_denied(&mut self) -> bool {
        std::mem::take(&mut self.measure.denied)
    }

    /// The measuring tools work once the session is there. Before it, a press is lost (a wrong
    /// scale would be worse); when the file cannot be edited the program says so.
    fn measure_ready(&mut self) -> bool {
        if self.phase == Phase::Ready {
            return true;
        }
        self.measure.denied |= self.failure.is_some();
        false
    }

    /// Whether a press of a measuring tool may start something now.
    pub fn measure_may_start(&mut self) -> bool {
        self.measure_ready()
    }

    // --- Perimeter and Area ---

    /// A perimeter or area is being placed.
    pub fn measuring(&self) -> bool {
        self.measure.placing.is_some()
    }

    /// The kind of what is being placed.
    pub fn placing_kind(&self) -> Option<ShapeKind> {
        self.measure.placing.as_ref().map(|p| p.kind)
    }

    /// A click of the Perimeter or Area tool at a point: the first one starts the shape, each
    /// other one adds a vertex. A click on another page, or nearer than `gap` to the last vertex,
    /// does nothing. `keep` (Shift) turns the segment to a multiple of 45 degrees.
    pub fn measure_click(
        &mut self,
        kind: ShapeKind,
        at: (usize, f32, f32),
        size: PageSize,
        style: ShapeStyle,
        gap: f32,
        keep: bool,
    ) {
        let (page, x, y) = at;
        let size = (size.width, size.height);
        let aimed = self.aimed(page, (x, y));
        if let Some(placing) = &mut self.measure.placing {
            if placing.page != page {
                return;
            }
            let p = next_point(&placing.points, aimed, size, keep);
            if placing
                .points
                .last()
                .is_some_and(|l| (l.0 - p.0).hypot(l.1 - p.1) < gap)
            {
                return;
            }
            placing.points.push(p);
            placing.hover = None;
            return;
        }
        if !self.measure_ready() {
            return;
        }
        let scale = self.scale_at(page, x, y);
        let first = (aimed.0.clamp(0.0, size.0), aimed.1.clamp(0.0, size.1));
        self.measure.placing = Some(Placing {
            kind,
            page,
            size,
            points: vec![first],
            hover: None,
            scale,
            style: ShapeStyle {
                fill: style.fill.filter(|_| kind.fills()),
                ..style
            },
        });
    }

    /// The pointer moved (without a button) over `page`.
    pub fn measure_hover(&mut self, page: usize, x: f32, y: f32, keep: bool) {
        let aimed = self.aimed(page, (x, y));
        if let Some(placing) = &mut self.measure.placing
            && placing.page == page
        {
            placing.hover = Some(next_point(&placing.points, aimed, placing.size, keep));
        }
    }

    /// Enter or a double click: the shape is made when it has enough vertices (two for a
    /// perimeter, three for an area). `false`: nothing was made (and the shape goes on).
    pub fn measure_finish(&mut self) -> bool {
        let Some(placing) = self.measure.placing.take() else {
            return false;
        };
        let shape = shape_of(&placing, false);
        if !shape.worth_keeping() {
            self.measure.placing = Some(placing);
            return false;
        }
        self.pick(None);
        self.add(vec![Annot::Shape(shape)]);
        true
    }

    /// Backspace: the last vertex is taken back; the first one goes with the shape.
    pub fn measure_back(&mut self) {
        if let Some(placing) = &mut self.measure.placing {
            placing.points.pop();
            placing.hover = None;
            if placing.points.is_empty() {
                self.measure.placing = None;
            }
        }
    }

    /// Escape, another tool, another document, a page operation: what was placed is dropped, and
    /// so is a calibration line that is still drawn.
    pub fn cancel_measure(&mut self) -> bool {
        self.measure.snap.marker_off();
        self.drop_calibration_drawing();
        self.measure.placing.take().is_some()
    }

    /// Only the perimeter or area being placed is dropped (the tool or document changed).
    pub fn cancel_placing(&mut self) {
        self.measure.placing = None;
    }

    /// The calibration line that is still being drawn is dropped; one whose window is open stays
    /// until the window closes.
    pub fn drop_calibration_drawing(&mut self) {
        if self.measure.line.is_some_and(|l| !l.done) {
            self.measure.line = None;
        }
    }

    /// The shape as it is now with the pointer where it is, to paint it. An area shows no value
    /// before it has three points.
    pub fn placing_shape(&self) -> Option<Shape> {
        let placing = self.measure.placing.as_ref()?;
        Some(shape_of(placing, true))
    }

    // --- Calibrate ---

    /// The button went down with the Calibrate tool.
    pub fn calibrate_press(&mut self, page: usize, x: f32, y: f32) {
        self.measure.line = None;
        let from = self.aimed(page, (x, y));
        if self.measure_ready() {
            self.measure.line = Some(CalibrationLine {
                page,
                from,
                to: from,
                done: false,
            });
        }
    }

    /// The pointer moved with the button down.
    pub fn calibrate_drag(&mut self, page: usize, x: f32, y: f32, size: PageSize, keep: bool) {
        let aimed = self.aimed(page, (x, y));
        if let Some(line) = &mut self.measure.line
            && line.page == page
            && !line.done
        {
            let to = (
                aimed.0.clamp(0.0, size.width),
                aimed.1.clamp(0.0, size.height),
            );
            line.to = if keep { snap_angle(line.from, to) } else { to };
            line.to = (
                line.to.0.clamp(0.0, size.width),
                line.to.1.clamp(0.0, size.height),
            );
        }
    }

    /// The button went up. `true`: the line has a length, the window asks for the real one.
    pub fn calibrate_release(&mut self) -> bool {
        let Some(line) = &mut self.measure.line else {
            return false;
        };
        let long = (line.to.0 - line.from.0).hypot(line.to.1 - line.from.1) >= MIN_CALIBRATION;
        if long {
            line.done = true;
        } else {
            self.measure.line = None;
        }
        long
    }

    /// The line being drawn or waiting for its length.
    pub fn calibration_line(&self) -> Option<CalibrationLine> {
        self.measure.line
    }

    /// The window closed.
    pub fn clear_calibration_line(&mut self) {
        self.measure.line = None;
    }

    /// The length of the calibration line in points of the page.
    pub fn calibration_points(&self) -> Option<f64> {
        let line = self.measure.line?;
        Some(f64::from(
            (line.to.0 - line.from.0).hypot(line.to.1 - line.from.1),
        ))
    }
}

/// The point a click or the pointer at (`x`, `y`) gives: kept on the page, with `keep` at a
/// multiple of 45 degrees to the last vertex.
fn next_point(points: &[Point], at: Point, size: (f32, f32), keep: bool) -> Point {
    let p = match points.last() {
        Some(&last) if keep => snap_angle(last, at),
        _ => at,
    };
    (p.0.clamp(0.0, size.0), p.1.clamp(0.0, size.1))
}

/// The shape of what is placed; `live` adds the segment to the pointer.
fn shape_of(placing: &Placing, live: bool) -> Shape {
    let mut points = placing.points.clone();
    if live && let Some(hover) = placing.hover {
        points.push(hover);
    }
    let area = placing.kind == ShapeKind::Area;
    // An area has no value to show before it has an inside.
    let measure = (!live || !area || points.len() >= 3).then_some(placing.scale);
    let mut shape = Shape {
        page: placing.page,
        geometry: if area {
            Geometry::Polygon(points)
        } else {
            Geometry::PolyLine(points)
        },
        style: placing.style,
        comment: String::new(),
        measure,
    };
    if !live {
        shape.comment = shape_measure::readout(&shape).unwrap_or_default();
    }
    shape
}
