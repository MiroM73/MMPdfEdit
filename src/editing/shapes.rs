//! Drawing and changing shapes on the page (#97, #98): what the pointer does with the Rectangle,
//! Oval, Line, Arrow, Pencil and Eraser tools. A shape is drawn or dragged here and becomes one change when the button
//! goes up.

use super::{DocEdit, Phase};
use crate::pdf::PageSize;
use crate::pdf::annot::{Access, Annot};
use crate::pdf::edit::AnnotKey;
use crate::pdf::shape::{Grab, Point, Shape, ShapeKind, ShapeStyle, drawn};
use crate::pdf::shape_measure::{is_readout, readout};

/// A shape under the pointer while the button is down.
#[derive(Clone, Debug)]
pub(super) enum Shaping {
    /// A new one, drawn from `from`.
    Drawing {
        kind: ShapeKind,
        from: Point,
        now: Shape,
    },
    /// One that exists, `grab` of it dragged from `from`.
    Changing {
        key: AnnotKey,
        grab: Grab,
        from: Point,
        before: Shape,
        now: Shape,
    },
}

/// The eraser while the button is down.
#[derive(Clone, Debug)]
pub(super) struct Erasing {
    page: usize,
    at: Point,
    keys: Vec<AnnotKey>,
    /// Made before the edit session was there: the places the eraser passed, to be replayed
    /// when it is (#134).
    waiting: Option<Waiting>,
}

/// The path of an eraser drag made while the session was being prepared.
#[derive(Clone, Debug)]
struct Waiting {
    path: Vec<Point>,
    released: bool,
}

/// How far apart (points) the places are that the eraser looks at between two positions of the
/// pointer.
const ERASE_STEP: f32 = 2.0;

impl DocEdit {
    /// A shape and whether it may be drawn again (moved, resized, restyled).
    pub fn shape(&self, key: AnnotKey) -> Option<(&Shape, bool)> {
        let Annot::Shape(shape) = self.latest(key)? else {
            return None;
        };
        let full = self
            .notes
            .get(&key)
            .is_some_and(|n| n.access == Access::Full);
        Some((shape, full))
    }

    /// The picked shape when it may be changed: its handles are shown.
    pub fn picked_shape(&self) -> Option<(AnnotKey, &Shape)> {
        let key = self.picked?;
        let (shape, full) = self.shape(key)?;
        full.then_some((key, shape))
    }

    /// What of which shape is at a point: a handle of the picked one (within `reach`), else a
    /// shape there that may be changed.
    /// The Pencil draws over what is there: only the picked drawing is taken hold of.
    pub fn grab_at(
        &self,
        page: usize,
        x: f32,
        y: f32,
        reach: f32,
        kind: ShapeKind,
    ) -> Option<(AnnotKey, Grab)> {
        if let Some((key, shape)) = self.picked_shape()
            && shape.page == page
        {
            if let Some(grab) = shape.handle_at(x, y, reach) {
                return Some((key, grab));
            }
            if kind == ShapeKind::Pencil && shape.hit(x, y) {
                return Some((key, Grab::Move));
            }
        }
        if kind == ShapeKind::Pencil {
            return None;
        }
        let key = self.hit_comment(page, x, y)?;
        let (_, full) = self.shape(key)?;
        full.then_some((key, Grab::Move))
    }

    /// The button went down with a shape tool: on a handle or a shape it starts dragging it,
    /// elsewhere it starts a new one. Before the edit session is there only new ones are drawn
    /// (they wait for it); a measurement is not: its scale comes from the session.
    pub fn shape_press(
        &mut self,
        page: usize,
        x: f32,
        y: f32,
        reach: f32,
        kind: ShapeKind,
        style: ShapeStyle,
    ) {
        if self.grab_press(page, x, y, reach, kind) {
            return;
        }
        if kind.is_measure() && !self.measure_may_start() {
            return;
        }
        // A distance starts at a point of the page content when one is near.
        let (x, y) = if kind.is_measure() {
            self.aimed(page, (x, y))
        } else {
            (x, y)
        };
        let style = ShapeStyle {
            fill: style.fill.filter(|_| kind.fills()),
            ..style
        };
        let measure = kind.is_measure().then(|| self.scale_at(page, x, y));
        let now = Shape {
            page,
            geometry: drawn(kind, (x, y), (x, y), (f32::MAX, f32::MAX), false),
            style,
            comment: String::new(),
            measure,
        };
        self.shaping = Some(Shaping::Drawing {
            kind,
            from: (x, y),
            now,
        });
    }

    /// The button went down on a handle or a shape that may be changed: it is dragged from now
    /// on. `false`: there is nothing to take hold of (`shaping` is empty then).
    pub fn grab_press(&mut self, page: usize, x: f32, y: f32, reach: f32, kind: ShapeKind) -> bool {
        self.shaping = None;
        if self.phase == Phase::Ready
            && let Some((key, grab)) = self.grab_at(page, x, y, reach, kind)
        {
            self.pick(Some(key));
            if let Some((shape, _)) = self.shape(key) {
                let before = shape.clone();
                self.shaping = Some(Shaping::Changing {
                    key,
                    grab,
                    from: (x, y),
                    now: before.clone(),
                    before,
                });
            }
            return true;
        }
        false
    }

    /// The pointer moved with the button down, over `page` of `size`; the shape stays on its
    /// page. `keep`: Shift is held.
    pub fn shape_drag(&mut self, page: usize, x: f32, y: f32, size: PageSize, keep: bool) {
        let size = (size.width, size.height);
        let (x, y) = self.aimed_drag(page, x, y);
        match &mut self.shaping {
            Some(Shaping::Drawing { kind, from, now }) if now.page == page => match kind {
                ShapeKind::Pencil => now.extend_stroke((x, y), size),
                _ => now.geometry = drawn(*kind, *from, (x, y), size, keep),
            },
            Some(Shaping::Changing {
                grab,
                from,
                before,
                now,
                ..
            }) if before.page == page => {
                *now = before.dragged(*grab, x - from.0, y - from.1, size, keep);
            }
            _ => {}
        }
    }

    /// Where the pointer is for a drag of a measurement: the end of a new distance, or the handle
    /// of one that is changed, jumps to a point of the page content within reach (#200). Not the
    /// moving of the whole shape, nor another shape tool.
    fn aimed_drag(&mut self, page: usize, x: f32, y: f32) -> (f32, f32) {
        let target = match &self.shaping {
            Some(Shaping::Drawing { kind, now, .. }) if kind.is_measure() && now.page == page => {
                Some(((x, y), None))
            }
            Some(Shaping::Changing {
                grab, from, before, ..
            }) if before.measure.is_some()
                && before.page == page
                && matches!(grab, Grab::From | Grab::To | Grab::Vertex(_)) =>
            {
                let handle = before.handles().into_iter().find(|(g, _)| g == grab);
                handle.map(|(_, h)| ((h.0 + x - from.0, h.1 + y - from.1), Some((h, *from))))
            }
            _ => None,
        };
        let Some((at, changing)) = target else {
            self.measure.snap.marker_off();
            return (x, y);
        };
        let aimed = self.aimed(page, at);
        match changing {
            // The pointer that would put the handle there.
            Some((handle, from)) => (from.0 + aimed.0 - handle.0, from.1 + aimed.1 - handle.1),
            None => aimed,
        }
    }

    /// The button went up after a drag: the new or changed shape is one change.
    pub fn shape_release(&mut self) {
        match self.shaping.take() {
            Some(Shaping::Drawing { mut now, .. }) => {
                now.simplify_strokes();
                if now.worth_keeping() {
                    // The comment of a measurement is its value.
                    if let Some(value) = readout(&now) {
                        now.comment = value;
                    }
                    self.pick(None);
                    self.add(vec![Annot::Shape(now)]);
                }
            }
            Some(Shaping::Changing {
                key,
                before,
                mut now,
                ..
            }) if now != before => {
                // The comment follows the value while it still is the value; one the user wrote
                // stays.
                if let (Some(old), Some(new)) = (readout(&before), readout(&now))
                    && is_readout(&before.comment, &old)
                {
                    now.comment = new;
                }
                self.change(Some(key), Some(Annot::Shape(now)))
            }
            Some(Shaping::Changing { .. }) | None => {}
        }
    }

    /// A press without a drag, or Escape: nothing is drawn or moved.
    pub fn cancel_shape(&mut self) -> bool {
        self.shaping.take().is_some()
    }

    /// The shape being drawn or dragged, to paint it over the page.
    pub fn shaping(&self) -> Option<&Shape> {
        match self.shaping.as_ref()? {
            Shaping::Drawing { now, .. } | Shaping::Changing { now, .. } => Some(now),
        }
    }

    /// The button went down with the eraser. Before the edit session is there the path of the
    /// drag is kept and applied when it is (the app starts preparing it as soon as the Eraser is
    /// the tool); when it could not be prepared nothing is kept.
    pub fn erase_press(&mut self, page: usize, x: f32, y: f32) {
        self.erasing = None;
        let waiting = self.phase != Phase::Ready;
        if waiting && self.failure.is_some() {
            return;
        }
        if !waiting {
            self.pick(None);
        }
        self.erasing = Some(Erasing {
            page,
            at: (x, y),
            keys: Vec::new(),
            waiting: waiting.then(|| Waiting {
                path: vec![(x, y)],
                released: false,
            }),
        });
        self.erase_to(page, x, y);
    }

    /// The session is there: a drag made before it is applied now.
    pub(super) fn erase_replay(&mut self, erasing: Erasing) {
        let Some(Waiting { path, released }) = erasing.waiting else {
            return;
        };
        let Some(&first) = path.first() else {
            return;
        };
        self.erasing = Some(Erasing {
            page: erasing.page,
            at: first,
            keys: Vec::new(),
            waiting: None,
        });
        self.pick(None);
        for (x, y) in path {
            self.erase_to(erasing.page, x, y);
        }
        if released {
            self.erase_release();
        }
    }

    /// The eraser moved: the drawings between the last place and this one are marked.
    pub fn erase_to(&mut self, page: usize, x: f32, y: f32) {
        let Some(mut erasing) = self.erasing.take() else {
            return;
        };
        if let Some(waiting) = &mut erasing.waiting {
            // Nothing can be marked yet: the places are kept, thinned out.
            if erasing.page == page
                && waiting
                    .path
                    .last()
                    .is_none_or(|l| (x - l.0).hypot(y - l.1) >= ERASE_STEP)
            {
                waiting.path.push((x, y));
            }
        } else if erasing.page == page {
            let (from, to) = (erasing.at, (x, y));
            let steps = ((to.0 - from.0).hypot(to.1 - from.1) / ERASE_STEP).ceil() as usize;
            let drawings: Vec<(AnnotKey, &Shape)> = self
                .notes
                .iter()
                .filter(|(_, n)| n.access != Access::View)
                .filter_map(|(&key, _)| Some((key, self.shape(key)?.0)))
                .filter(|(_, s)| s.kind() == ShapeKind::Pencil && s.page == page)
                .collect();
            for i in 0..=steps {
                let t = i as f32 / steps.max(1) as f32;
                let at = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
                for (key, drawing) in &drawings {
                    if !erasing.keys.contains(key) && drawing.hit(at.0, at.1) {
                        erasing.keys.push(*key);
                    }
                }
            }
            erasing.at = to;
        }
        self.erasing = Some(erasing);
    }

    /// The button went up: what the eraser passed over goes, as one step.
    pub fn erase_release(&mut self) {
        if let Some(mut erasing) = self.erasing.take() {
            if let Some(waiting) = &mut erasing.waiting {
                waiting.released = true;
                self.erasing = Some(erasing);
                return;
            }
            self.delete_comments(&erasing.keys);
        }
    }

    /// The drawings marked by the eraser.
    pub fn erasing(&self) -> &[AnnotKey] {
        self.erasing.as_ref().map_or(&[], |e| &e.keys)
    }

    /// A choice in the style bar changes the picked shape.
    pub fn restyle_shape(&mut self, key: AnnotKey, style: ShapeStyle) {
        let Some((shape, true)) = self.shape(key) else {
            return;
        };
        let mut after = shape.clone();
        after.style = ShapeStyle {
            fill: style.fill.filter(|_| after.kind().fills()),
            ..style
        };
        if &after != shape {
            self.change(Some(key), Some(Annot::Shape(after)));
        }
    }
}
