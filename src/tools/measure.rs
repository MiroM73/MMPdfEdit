//! The measuring tools of the Comment tab (#125): Perimeter and Area are placed vertex by vertex,
//! Calibrate draws a line of known length. Distance is the Line tool with a scale (`shapes.rs`).
//!
//! Perimeter and Area: a click puts a vertex, the pointer shows the next segment, a double click
//! or Enter finishes, Backspace takes the last vertex back, Escape drops the shape (the keys are
//! the application's, see `app/markup.rs`). Without a placement running, the handles and the
//! outline of a measurement that exists are dragged like those of the other shapes.

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Painter, Rect, Stroke};

use super::shapes::{cursor_of, paint_handles, paint_shape};
use super::{
    CursorContext, Hover, PagePos, PageToScreen, PointerEvent, PointerKind, Tool, ToolAction,
    ToolContext, comments,
};
use crate::editing::{DocEdit, SNAP_REACH};
use crate::pdf::edit::AnnotKey;
use crate::pdf::shape::{Shape, ShapeKind};
use crate::pdf::shape_measure::caption;

/// How close (screen points) the pointer must be to a handle.
const REACH: f32 = 6.0;
/// A vertex nearer than this (screen points) to the one before is not added.
const MIN_GAP: f32 = 3.0;

/// Half the side of the marker of the point the pointer snaps to (screen points).
const MARKER: f32 = 4.5;

/// The marker of the point a click would take (#200): a small square, dark outside and light
/// inside so that it shows on a white page and on a black one.
pub(super) fn paint_snap_marker(painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
    let Some((page, (x, y))) = edit.snap_marker() else {
        return;
    };
    let Some(at) = to_screen(PagePos { page, x, y }) else {
        return;
    };
    let square = Rect::from_center_size(at, egui::Vec2::splat(2.0 * MARKER));
    painter.rect_stroke(
        square,
        0.0,
        Stroke::new(3.0, Color32::from_rgb(20, 20, 20)),
        egui::StrokeKind::Middle,
    );
    painter.rect_stroke(
        square,
        0.0,
        Stroke::new(1.2, Color32::from_rgb(255, 214, 0)),
        egui::StrokeKind::Middle,
    );
}

/// Snapping is off for the moment (Alt or Shift) and how far a point is taken (page points).
pub(super) fn aim(edit: &mut DocEdit, off: bool, scale: f32) {
    edit.set_snap_aim(off, SNAP_REACH / scale.max(f32::MIN_POSITIVE));
}

/// Draws the caption of a measurement over the page: its box and the value.
pub(super) fn paint_caption(painter: &Painter, to_screen: PageToScreen<'_>, shape: &Shape) {
    let Some(caption) = caption(shape) else {
        return;
    };
    let page = shape.page;
    let at = |x: f32, y: f32| to_screen(PagePos { page, x, y });
    let (Some(origin), Some(unit)) = (at(0.0, 0.0), at(1.0, 0.0)) else {
        return;
    };
    let scale = (unit - origin).length();
    let r = caption.rect;
    let (Some(min), Some(max)) = (at(r.x0, r.y0), at(r.x1, r.y1)) else {
        return;
    };
    let rect = Rect::from_two_pos(min, max);
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    let [red, green, blue] = shape.style.color;
    let color = Color32::from_rgb(red, green, blue);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        &caption.text,
        FontId::proportional((caption.size * scale * 0.95).max(6.0)),
        color,
    );
}

/// Perimeter and Area.
pub struct MeasureTool {
    kind: ShapeKind,
    menu_key: Option<AnnotKey>,
}

impl MeasureTool {
    pub fn new(kind: ShapeKind) -> Self {
        Self {
            kind,
            menu_key: None,
        }
    }
}

impl Tool for MeasureTool {
    fn id(&self) -> &'static str {
        self.kind.id()
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn changes_document(&self) -> bool {
        true
    }

    fn wants_hover(&self) -> bool {
        true
    }

    fn hover(&mut self, hover: &Hover, ctx: &mut ToolContext) {
        let at = hover.at;
        aim(ctx.edit, hover.alt || hover.shift, hover.scale);
        ctx.edit.measure_hover(at.page, at.x, at.y, hover.shift);
    }

    fn hover_gone(&mut self, ctx: &mut ToolContext) {
        ctx.edit.snap_gone();
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        if cx.edit.measuring() {
            return self.cursor();
        }
        let (at, scale, edit) = (cx.at, cx.scale, cx.edit);
        let grab = at.and_then(|p| edit.grab_at(p.page, p.x, p.y, REACH / scale, self.kind));
        match grab {
            Some((_, grab)) if edit.shaping().is_none() => Some(cursor_of(grab)),
            _ => self.cursor(),
        }
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        aim(ctx.edit, event.alt || event.shift, event.scale);
        if event.kind == PointerKind::Release {
            ctx.edit.shape_release();
            return;
        }
        let Some(p) = event.at else {
            return;
        };
        let size = ctx.pages.get(p.page).copied();
        match event.kind {
            // A press on a handle or the outline of a measurement drags it, unless a shape is
            // being placed: then its click puts a vertex.
            PointerKind::Press => {
                if !ctx.edit.measuring() {
                    let reach = REACH / event.scale;
                    ctx.edit.grab_press(p.page, p.x, p.y, reach, self.kind);
                    // Before the session is there nothing is started (a lost click is better
                    // than a wrong scale): ask for it, and tell when the file cannot be edited.
                    ctx.edit.measure_may_start();
                }
            }
            PointerKind::Drag => {
                if let Some(size) = size {
                    ctx.edit.shape_drag(p.page, p.x, p.y, size, event.shift);
                }
            }
            PointerKind::Click => {
                if ctx.edit.measuring() {
                    if let Some(size) = size {
                        let gap = MIN_GAP / event.scale;
                        let style = ctx.shape_style;
                        let at = (p.page, p.x, p.y);
                        ctx.edit
                            .measure_click(self.kind, at, size, style, gap, event.shift);
                    }
                    return;
                }
                // A click without a drag: it picks the measurement there, or starts a new one.
                ctx.edit.cancel_shape();
                let reach = REACH / event.scale;
                if ctx
                    .edit
                    .grab_at(p.page, p.x, p.y, reach, self.kind)
                    .is_some()
                {
                    ctx.edit.pick_at(p.page, p.x, p.y);
                } else if let Some(size) = size {
                    ctx.edit.pick(None);
                    let gap = MIN_GAP / event.scale;
                    let style = ctx.shape_style;
                    let at = (p.page, p.x, p.y);
                    ctx.edit
                        .measure_click(self.kind, at, size, style, gap, event.shift);
                }
            }
            PointerKind::DoubleClick => {
                ctx.edit.measure_finish();
            }
            PointerKind::Release => {}
        }
    }

    fn has_menu(&self, _ctx: &ToolContext) -> bool {
        self.menu_key.is_some()
    }

    fn menu_at(&mut self, at: PagePos, ctx: &ToolContext) -> bool {
        self.menu_key = ctx.edit.hit_comment(at.page, at.x, at.y);
        self.menu_key.is_some()
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<ToolAction> {
        let key = self.menu_key?;
        ctx.edit.pick(Some(key));
        comments::comment_menu(ui, ctx, key)
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        if let Some(shape) = edit.placing_shape() {
            paint_shape(painter, to_screen, &shape);
            paint_snap_marker(painter, to_screen, edit);
            return;
        }
        paint_snap_marker(painter, to_screen, edit);
        if let Some(shape) = edit.shaping() {
            paint_shape(painter, to_screen, shape);
        }
        let shown = edit
            .shaping()
            .or_else(|| edit.picked_shape().map(|(_, shape)| shape));
        if let Some(shape) = shown {
            paint_handles(painter, to_screen, shape);
        }
    }
}

/// Calibrate: a line over something of known length; its window asks how long it really is.
#[derive(Default)]
pub struct CalibrateTool;

impl Tool for CalibrateTool {
    fn id(&self) -> &'static str {
        "calibrate"
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn changes_document(&self) -> bool {
        // Nothing is written: the scale is kept with the document and made part of the
        // measurements that are made with it.
        false
    }

    fn wants_hover(&self) -> bool {
        true
    }

    fn hover(&mut self, hover: &Hover, ctx: &mut ToolContext) {
        let at = hover.at;
        aim(ctx.edit, hover.alt || hover.shift, hover.scale);
        ctx.edit.measure_hover(at.page, at.x, at.y, hover.shift);
    }

    fn hover_gone(&mut self, ctx: &mut ToolContext) {
        ctx.edit.snap_gone();
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        aim(ctx.edit, event.alt || event.shift, event.scale);
        if event.kind == PointerKind::Release {
            if ctx.edit.calibrate_release() {
                ctx.action = Some(ToolAction::Calibrate);
            }
            return;
        }
        let Some(p) = event.at else {
            return;
        };
        match event.kind {
            PointerKind::Press => ctx.edit.calibrate_press(p.page, p.x, p.y),
            PointerKind::Drag => {
                if let Some(&size) = ctx.pages.get(p.page) {
                    ctx.edit.calibrate_drag(p.page, p.x, p.y, size, event.shift);
                }
            }
            PointerKind::Click | PointerKind::DoubleClick | PointerKind::Release => {}
        }
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        paint_snap_marker(painter, to_screen, edit);
        let Some(line) = edit.calibration_line() else {
            return;
        };
        let at = |(x, y): (f32, f32)| {
            to_screen(PagePos {
                page: line.page,
                x,
                y,
            })
        };
        let (Some(a), Some(b)) = (at(line.from), at(line.to)) else {
            return;
        };
        let stroke = Stroke::new(2.0, Color32::from_rgb(0, 120, 215));
        painter.line_segment([a, b], stroke);
        for end in [a, b] {
            painter.circle_filled(end, 3.0, stroke.color);
        }
    }
}
