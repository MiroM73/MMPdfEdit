//! Snapping of the measuring tools (#200): the points of the page content (ends of lines, corners
//! of rectangles and pictures) the pointer jumps to while measuring and calibrating. The points
//! come from the worker (`PdfService::page_snap_points`), once per page; this keeps them, remembers
//! what was asked, and gives the point a pointer position leads to.
//!
//! The points are those of the page objects only, never of the annotations, so a measurement is
//! not a target of itself.

use std::collections::{HashMap, HashSet};

use super::DocEdit;
use crate::pdf::MAX_SNAP_POINTS;
use crate::pdf::shape::Point;

/// How far (screen points) the pointer may be from a point for it to be taken.
pub const SNAP_REACH: f32 = 8.0;

/// The nearest of `points` within `reach` of `at`.
pub fn snap(points: &[Point], at: Point, reach: f32) -> Option<Point> {
    let mut best: Option<(f32, Point)> = None;
    for &p in points {
        let d = (p.0 - at.0).hypot(p.1 - at.1);
        if d <= reach && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, p));
        }
    }
    best.map(|(_, p)| p)
}

#[derive(Debug, Default)]
pub(super) struct SnapState {
    /// The setting `measure_snap` of the program.
    enabled: bool,
    /// Snapping is off for the moment (Alt or Shift is held).
    off: bool,
    /// How far (page points) a point is taken.
    reach: f32,
    pages: HashMap<usize, Vec<Point>>,
    /// Requests sent and not answered, by page.
    asked: HashMap<usize, u32>,
    /// Answers still to come that were asked before the pages changed: they are thrown away.
    stale: HashMap<usize, u32>,
    /// Pages whose points could not be read: they are not asked for again.
    failed: HashSet<usize>,
    wanted: Option<usize>,
    /// The point the pointer would give now: where the marker is drawn.
    marker: Option<(usize, Point)>,
}

impl DocEdit {
    /// The setting of the program.
    pub fn set_measure_snap(&mut self, on: bool) {
        let snap = &mut self.measure.snap;
        snap.enabled = on;
        if !on {
            snap.marker = None;
        }
    }

    /// Before the pointer is used: snapping is off for the moment (`off`), and `reach` is how far
    /// a point is taken, in points of the page.
    pub fn set_snap_aim(&mut self, off: bool, reach: f32) {
        self.measure.snap.off = off;
        self.measure.snap.reach = reach;
    }

    /// A page whose points are needed and not asked for yet.
    pub fn snap_wanted(&self) -> Option<usize> {
        let snap = &self.measure.snap;
        snap.wanted.filter(|page| snap.needs(*page))
    }

    /// The request for the points of `page` was sent.
    pub fn snap_asked(&mut self, page: usize) {
        let snap = &mut self.measure.snap;
        *snap.asked.entry(page).or_insert(0) += 1;
        snap.wanted = None;
    }

    /// The answer: the points, `None` when they could not be read.
    pub fn snap_received(&mut self, page: usize, points: Option<Vec<Point>>) {
        let snap = &mut self.measure.snap;
        if let Some(n) = snap.stale.get_mut(&page).filter(|n| **n > 0) {
            *n -= 1;
            return;
        }
        if let Some(n) = snap.asked.get_mut(&page) {
            *n = n.saturating_sub(1);
        }
        match points {
            Some(mut points) => {
                points.truncate(MAX_SNAP_POINTS);
                snap.pages.insert(page, points);
            }
            None => {
                snap.failed.insert(page);
            }
        }
    }

    /// The pages changed (turned, cropped, moved, undone): what was known and what is on its way
    /// names pages as they were.
    pub(super) fn snap_reset(&mut self) {
        let snap = &mut self.measure.snap;
        for (page, n) in snap.asked.drain() {
            *snap.stale.entry(page).or_insert(0) += n;
        }
        snap.pages.clear();
        snap.failed.clear();
        snap.wanted = None;
        snap.marker = None;
    }

    /// A page looks different now (its content changed).
    pub fn snap_page_changed(&mut self, page: usize) {
        let snap = &mut self.measure.snap;
        snap.pages.remove(&page);
        snap.failed.remove(&page);
        if let Some(n) = snap.asked.remove(&page) {
            *snap.stale.entry(page).or_insert(0) += n;
        }
    }

    /// Where the marker of the point the pointer would give is drawn.
    pub fn snap_marker(&self) -> Option<(usize, Point)> {
        self.measure.snap.marker
    }

    /// The pointer left the pages.
    pub fn snap_gone(&mut self) {
        self.measure.snap.marker = None;
    }

    /// The point `at` of `page` leads to: a point of the page content within reach, else itself.
    /// The marker follows, and the points of the page are asked for when they are not known.
    pub(super) fn aimed(&mut self, page: usize, at: Point) -> Point {
        let snap = &mut self.measure.snap;
        snap.marker = None;
        if !snap.enabled || snap.off {
            return at;
        }
        if snap.needs(page) {
            snap.wanted = Some(page);
        }
        match snap
            .pages
            .get(&page)
            .and_then(|points| self::snap(points, at, snap.reach))
        {
            Some(p) => {
                snap.marker = Some((page, p));
                p
            }
            None => at,
        }
    }
}

impl SnapState {
    /// The points of the page are not known, asked for, or given up.
    fn needs(&self, page: usize) -> bool {
        !self.pages.contains_key(&page)
            && !self.failed.contains(&page)
            && self.asked.get(&page).copied().unwrap_or(0) == 0
    }
}

impl SnapState {
    /// The marker goes (the tool ended or the pointer is on something that does not snap).
    pub(super) fn marker_off(&mut self) {
        self.marker = None;
    }
}
